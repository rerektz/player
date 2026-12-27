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

// Damerau-Levenshtein distance (add/remove/substitute + one adjacent transposition).
function damerauLevenshtein(a: string, b: string): number {
  const m = a.length;
  const n = b.length;
  const d: number[][] = Array.from({ length: m + 1 }, (_, i) => {
    const row = new Array(n + 1).fill(0);
    row[0] = i;
    return row;
  });
  for (let j = 0; j <= n; j++) d[0][j] = j;
  for (let i = 1; i <= m; i++) {
    for (let j = 1; j <= n; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1;
      d[i][j] = Math.min(
        d[i - 1][j] + 1,
        d[i][j - 1] + 1,
        d[i - 1][j - 1] + cost
      );
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) {
        d[i][j] = Math.min(d[i][j], d[i - 2][j - 2] + 1);
      }
    }
  }
  return d[m][n];
}

// Bounded single-typo match over token prefixes (handles transpositions and first-letter typos).
function fuzzyTokenMatch(query: string, candidate: string): boolean {
  if (query.length < 3 || candidate.length < 2) return false;
  const slice = candidate.slice(0, Math.max(query.length, Math.min(candidate.length, query.length + 1)));
  return damerauLevenshtein(query, slice.slice(0, query.length)) <= 1
    || (Math.abs(candidate.length - query.length) <= 1 && damerauLevenshtein(query, candidate) <= 1);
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
    // Variants the user did not ask for sink; asked-for variants stay neutral.
    const UNWANTED = ['remix', 'live', 'karaoke', 'instrumental', 'cover', 'sped up', 'slowed', 'nightcore', 'backing track', '8d'];
    const wantedVariants = UNWANTED.filter(v => cleanQuery.includes(v));

    const scoredTracks = cleanTracks.map((t, index) => {
      let score = 0;
      const tNormTitle = foldText(normalizeTitle(t.title));
      const tNormArtist = foldText(normalizeArtist(t.artist));
      const titleWords = tokenize(tNormTitle);
      const artistWords = tokenize(tNormArtist);
      const haystackRaw = foldText(`${t.title} ${t.artist}`);

      // Per-token coverage: exact word > word prefix > substring > fuzzy typo (title & artist).
      let covered = 0;
      for (const tok of qTokens) {
        if (titleWords.includes(tok)) { score += 16; covered++; }
        else if (artistWords.includes(tok)) { score += 14; covered++; }
        else if (titleWords.some(w => w.startsWith(tok))) { score += 12; covered++; }
        else if (artistWords.some(w => w.startsWith(tok))) { score += 10; covered++; }
        else if (tNormTitle.includes(tok)) { score += 8; covered++; }
        else if (tNormArtist.includes(tok)) { score += 6; covered++; }
        else if (wantedVariants.includes(tok) && haystackRaw.includes(tok)) { score += 14; covered++; }
        else if (titleWords.some(w => fuzzyTokenMatch(tok, w)) || artistWords.some(w => fuzzyTokenMatch(tok, w))) {
          score += 5;
          covered++;
        }
      }
      if (qTokens.length > 0 && covered === qTokens.length) score += 30; // every query token found

      // Exact / phrase bonuses (kept bounded below full coverage)
      if (tNormTitle === cleanQuery || tNormTitle === foldText(normalizeTitle(cleanQuery))) score += 30;
      else if (cleanQuery.length >= 2 && tNormTitle.startsWith(cleanQuery)) score += 18;
      else if (cleanQuery.length >= 2 && tNormTitle.includes(cleanQuery)) score += 10;

      // The whole artist name appears inside the query (e.g. "coldplay yellow").
      if (artistWords.length > 0 && artistWords.every(tok => qTokenSet.has(tok))) score += 25;
      else if (tNormArtist === cleanQuery) score += 25;

      // Unrequested variants (remix/live/karaoke/...) sink below the plain original.
      let penalty = 0;
      for (const v of UNWANTED) {
        if (!wantedVariants.includes(v) && haystackRaw.includes(v)) penalty += 18;
      }
      score -= Math.min(36, penalty);

      // Prefer studio/album tracks over bare uploads, and push out clips/long compilations.
      if (t.album && penalty === 0) score += 4;
      if (t.duration_secs > 0 && t.duration_secs < 30) score -= 8;
      else if (t.duration_secs > 900) score -= 10;

      // Affinity is a tiebreak nudge only; it must never outrank text relevance.
      const affinity = tasteProfile.getAffinityScoreForTrack(t);
      score += Math.min(6, affinity * 0.3);

      if (tasteProfile.isBuried(t.id)) score -= 100;

      // Stable, source-order tiebreak: YouTube's own ranking wins ties.
      return { track: t, score: score - index * 0.01 };
    });

    scoredTracks.sort((a, b) => b.score - a.score);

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
      tracks: scoredTracks.map(s => s.track),
      albums: byCoverage(rawResult.albums || [], a => a.name, a => a.artist),
      artists: byCoverage(cleanArtists, a => a.name),
      playlists: byCoverage(rawResult.playlists || [], p => p.name, p => p.author ?? '')
    };
  }
}

export const searchRanker = new SearchRanker();
