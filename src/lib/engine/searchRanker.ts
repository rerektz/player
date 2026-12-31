import type { SearchAllResult, TrackInfo } from '../../types';
import { tasteProfile, normalizeArtist, normalizeTitle } from './tasteProfile';

// Fold diacritics and normalize Unicode so "Beyoncé" matches "beyonce" and CJK stays intact.
const CJK_RE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u;

function foldText(s: string): string {
  return s.toLowerCase().normalize('NFKD').replace(/\p{M}+/gu, '');
}

function tokenize(s: string): string[] {
  return foldText(s)
    .split(/[^\p{L}\p{N}]+/u)
    .filter(tok =>
      (tok.length >= 2 || CJK_RE.test(tok)) && tok !== 'feat' && tok !== 'ft' && tok !== 'featuring'
    );
}

// At most one edit on a prefix. Compare Unicode code points without a distance matrix.
function fuzzyTokenMatch(query: string, candidate: string): boolean {
  if (query.length < 3 || query.length > 128 || candidate.length < 2) return false;
  const a = Array.from(query);
  const b = Array.from(candidate.slice(0, query.length + 2));
  if (a.length < 3 || b.length < a.length - 1) return false;
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  if (i === a.length) return true;
  function sameTail(x: number, y: number) {
    while (x < a.length) if (a[x++] !== b[y++]) return false;
    return true;
  }
  return sameTail(i + 1, i + 1) || sameTail(i, i + 1)
    || (b.length === a.length - 1 && sameTail(i + 1, i))
    || (a[i] === b[i + 1] && a[i + 1] === b[i] && sameTail(i + 2, i + 2));
}

const versions = ['remix', 'live', 'karaoke', 'instrumental', 'cover', 'sped up', 'slowed',
  'nightcore', 'backing track', '8d', 'acoustic'];

function versionText(value: string) {
  return ' ' + foldText(value).replace(/[^\p{L}\p{N}]+/gu, ' ').replace(/\bakustik\b/g, 'acoustic') + ' ';
}

export function spellingSuggestion(query: string, options: string[]) {
  const wanted = tokenize(query);
  if (!wanted.length || query.length > 120) return;
  return options.find(text => {
    const words = tokenize(text);
    let edits = 0;
    return words.length === wanted.length && words.every((w,i) => {
      const q = wanted[i];
      if (q === w) return true;
      return ++edits === 1 && Math.abs(w.length - q.length) <= 1 &&
        fuzzyTokenMatch(q, w) && fuzzyTokenMatch(w, q);
    }) && edits === 1;
  });
}

export class SearchRanker {
  /**
   * Cleans YouTube channel noise and re-ranks search results using Unicode-aware relevance,
   * studio preference, and capped user affinity.
   */
  public reRankSearchResults(
    rawResult: SearchAllResult,
    query: string
  ): SearchAllResult {
    const cleanQuery = foldText(query.trim());

    // 1. Clean track metadata
    const cleanTracks: TrackInfo[] = (rawResult.tracks || []).map(t => ({
      ...t,
      artist: normalizeArtist(t.artist),
      title: t.title.replace(/\s*[\(\[](Official\s*(Music\s*Video|Video|Audio|MV))\s*[\)\]]/gi, '').trim()
    }));

    const qTokens = tokenize(cleanQuery);
    const qTokenSet = new Set(qTokens);
    const queryWords = versionText(cleanQuery);
    const wantedVariants = new Set(versions.filter(v => queryWords.includes(' ' + v + ' ')));
    const normalizedQuery = foldText(normalizeTitle(cleanQuery));

    const scoredTracks = cleanTracks.map((t, index) => {
      let score = 0;
      const tNormTitle = foldText(normalizeTitle(t.title));
      const tNormArtist = foldText(normalizeArtist(t.artist));
      const titleWords = tokenize(tNormTitle);
      const artistWords = tokenize(tNormArtist);
      const rawTitle = versionText(t.title);

      if (/\b(official audio|official music video|official video)\b/i.test(rawResult.tracks[index].title)) score += 3;

      // Per-token coverage: exact word > word prefix > substring > fuzzy typo (title & artist).
      let covered = 0;
      for (const tok of qTokens) {
        if (titleWords.includes(tok)) { score += 16; covered++; }
        else if (artistWords.includes(tok)) { score += 14; covered++; }
        else if (titleWords.some(w => w.startsWith(tok))) { score += 12; covered++; }
        else if (artistWords.some(w => w.startsWith(tok))) { score += 10; covered++; }
        else if (tNormTitle.includes(tok)) { score += 8; covered++; }
        else if (tNormArtist.includes(tok)) { score += 6; covered++; }
        else if (rawTitle.includes(' ' + tok + ' ')) { score += 14; covered++; }
        else if (titleWords.some(w => fuzzyTokenMatch(tok, w)) || artistWords.some(w => fuzzyTokenMatch(tok, w))) {
          score += 5;
          covered++;
        }
      }
      if (qTokens.length > 0 && covered === qTokens.length) score += 30; // every query token found

      // Exact / phrase bonuses (kept bounded below full coverage)
      if (tNormTitle === cleanQuery || tNormTitle === normalizedQuery) score += 30;
      else if (cleanQuery.length >= 2 && tNormTitle.startsWith(cleanQuery)) score += 18;
      else if (cleanQuery.length >= 2 && tNormTitle.includes(cleanQuery)) score += 10;

      // The whole artist name appears inside the query (e.g. "coldplay yellow").
      if (artistWords.length > 0 && artistWords.every(tok => qTokenSet.has(tok))) score += 25;
      else if (tNormArtist === cleanQuery) score += 25;

      // Unrequested variants (remix/live/karaoke/...) sink below the plain original.
      let penalty = 0;
      for (const v of versions) {
        if (!rawTitle.includes(' ' + v + ' ')) continue;
        if (wantedVariants.has(v)) score += 16;
        else penalty += 18;
      }
      score -= Math.min(36, penalty);

      // Prefer studio/album tracks over bare uploads, and push out clips/long compilations.
      if (t.album && penalty === 0) score += 4;
      if (t.duration_secs > 0 && t.duration_secs < 30) score -= 8;
      else if (t.duration_secs > 900) score -= 10;

      // Affinity is a tiebreak nudge only; it must never outrank text relevance.
      const affinity = tasteProfile.getAffinityScoreForTrack(t);
      score += Math.max(-6, Math.min(6, affinity * 0.3));

      if (tasteProfile.isBuried(t.id)) score -= 100;

      // Stable, source-order tiebreak: YouTube's own ranking wins ties.
      return { track: t, score: score - index * 0.01 };
    });

    scoredTracks.sort((a, b) => b.score - a.score);

    const recordings = new Map<string, number[]>();
    const unique = new Map<string, TrackInfo>();
    for (const { track } of scoredTracks) {
      if (!track.id || unique.has(track.id)) continue;
      const artist = foldText(normalizeArtist(track.artist));
      const title = foldText(normalizeTitle(track.title));
      const raw = versionText(track.title);
      const variant = versions.filter(v => raw.includes(' ' + v + ' ')).join(',');
      const key = JSON.stringify([artist, title, variant]);
      const duration = track.duration_secs;
      if (artist && artist !== 'unknown artist' && title && duration > 0 && !track.id.startsWith('local_')) {
        const lengths = recordings.get(key) ?? [];
        if (lengths.some(n => Math.abs(n - duration) <= 2)) continue;
        lengths.push(duration);
        recordings.set(key, lengths);
      }
      unique.set(track.id, track);
    }

    // 3. Clean artists
    const cleanArtists = (rawResult.artists || []).map(a => ({
      ...a,
      name: normalizeArtist(a.name)
    }));

    // Same Unicode-aware coverage + exact/prefix boost for albums, artists, and playlists.
    const byCoverage = <T,>(items: T[], primary: (item: T) => string, extra?: (item: T) => string): T[] => {
      if (qTokens.length === 0 && cleanQuery.length === 0) return items;
      return items
        .map((item, index) => {
          const p = foldText(primary(item));
          const hay = extra ? `${p} ${foldText(extra(item))}` : p;
          let s = 0;
          if (cleanQuery.length > 0 && p === cleanQuery) s += 30;
          else if (cleanQuery.length >= 2 && p.startsWith(cleanQuery)) s += 15;
          const hits = qTokens.filter(tok => hay.includes(tok)).length;
          s += hits * 10;
          if (qTokens.length > 0 && hits === qTokens.length) s += 20;
          return { item, score: s - index * 0.01 };
        })
        .sort((a, b) => b.score - a.score)
        .map(s => s.item);
    };

    return {
      tracks: [...unique.values()],
      albums: byCoverage(rawResult.albums || [], a => a.name, a => a.artist),
      artists: byCoverage(cleanArtists, a => a.name),
      playlists: byCoverage(rawResult.playlists || [], p => p.name, p => p.author ?? '')
    };
  }
}

export const searchRanker = new SearchRanker();
