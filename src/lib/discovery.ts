import type { TrackInfo, LyricLine } from '../types';
import { normalizeArtist, normalizeTitle, tasteProfile, getTimeOfDayBucket } from './engine/tasteProfile';
import { accountKey } from './accountScope';
import { loadJSON, saveJSON } from './storage';

export function timedLine(line: LyricLine): LyricLine {
  const pieces = line.text.split(/<(\d{1,3}:\d{1,2}(?:\.\d{1,3})?)>/g);
  if (pieces.length === 1) return line;
  const words = [{ time: line.start_secs, text: pieces[0] }];
  for (let i = 1; i < pieces.length; i += 2) {
    const [m,s] = pieces[i].split(':').map(Number);
    const time = m * 60 + s;
    if (s >= 60 || time < words[words.length - 1].time) {
      return { ...line, text: pieces.filter((_, i) => i % 2 === 0).join('') };
    }
    words.push({ time, text: pieces[i+1] });
  }
  return { ...line, text: words.map(w => w.text).join(''), words: words.filter(w => w.text) };
}

export function fold(s: string) {
  return s.normalize('NFKD').toLowerCase().replace(/\p{M}/gu,'').replace(/[^\p{L}\p{N}]+/gu,' ').trim();
}

type CachedText = { track: TrackInfo; text: string };
const textCache = new Map<string, CachedText>();
export function rememberLyrics(track: TrackInfo, text: string) {
  if (!text || track.id.startsWith('local_')) return;
  const key = accountKey(track.id);
  textCache.delete(key);
  textCache.set(key, { track, text: fold(text.slice(0, 8000)) });
  if (textCache.size > 80) textCache.delete(textCache.keys().next().value!);
}

export function searchIndex(library: TrackInfo[]) {
  const entries = new Map<string, { track: TrackInfo; hay: string }>();
  for (const t of library) {
    if (!t?.id || t.id.startsWith('local_') || entries.has(t.id)) continue;
    entries.set(t.id, { track: t, hay: fold(t.title + ' ' + t.artist) });
  }
  return entries;
}

export function localSearch(query: string, library: ReturnType<typeof searchIndex>, offline = false) {
  const q = fold(query);
  if (!q) return [];
  const tokens = q.split(' ');
  const matches = new Map<string, TrackInfo>();
  for (const { track: t, hay } of library.values()) {
    if (tokens.every(tok => hay.includes(tok))) matches.set(t.id, t);
    if (matches.size >= 40) break;
  }
  if (q.length >= 5) for (const [key, item] of textCache) {
    if (key !== accountKey(item.track.id) || !item.text.includes(q)) continue;
    const local = library.get(item.track.id);
    if (local || !offline) matches.set(item.track.id, local?.track ?? item.track);
  }
  return [...matches.values()];
}

export const editions = ['Original', 'Live', 'Cover', 'Remix', 'Instrumental', 'Acoustic'] as const;
export function matchEdition(title: string, filter: string) {
  const hay = ' ' + fold(title).replace(/\bakustik\b/g,'acoustic') + ' ';
  if (filter === 'Original') return !/\b(live|cover|remix|instrumental|acoustic|karaoke|slowed|sped up|nightcore)\b/.test(hay);
  return !filter || hay.includes(' ' + filter.toLowerCase() + ' ');
}

export function dailySelection(pool: TrackInfo[], favorites: TrackInfo[], now = new Date()) {
  const day = now.toDateString();
  const bucket = getTimeOfDayBucket(now);
  const liked = new Set(favorites.map(t => t.id));
  const seen = new Set<string>();
  const ranked = [];
  for (const t of [...favorites, ...pool]) {
    if (!t?.id || t.id.startsWith('local_') || tasteProfile.isBuried(t.id) || t.duration_secs > 900) continue;
    const artist = normalizeArtist(t.artist).toLowerCase();
    const key = normalizeTitle(t.title) + '\n' + artist;
    if (seen.has(key)) continue;
    seen.add(key);
    const a = tasteProfile.getTrackAffinity(t.id);
    let seed = 2166136261;
    for (const c of day + t.id) seed = Math.imul(seed ^ c.charCodeAt(0), 16777619);
    const age = a ? now.getTime() - a.lastPlayed : Infinity;
    const fatigue = age < 2 * 3600000 ? 16 : age < 86400000 ? 5 : 0;
    const score = Math.min(8, tasteProfile.getAffinityScoreForTrack(t) * .35)
      + Math.min(5, a?.timeBuckets?.[bucket] ?? 0) + (liked.has(t.id) ? 3 : 0)
      - fatigue - Math.min(8, (a?.consecutiveSkips ?? 0) * 3) + (seed >>> 0) / 2 ** 30;
    ranked.push({ t, artist, score, familiar: liked.has(t.id) || !!a?.playCount });
  }
  ranked.sort((a,b) => b.score - a.score);
  const result: TrackInfo[] = [];
  let last = '';
  while (ranked.length && result.length < 20) {
    const familiar = result.length % 3 !== 2;
    let pick = ranked.findIndex(r => r.artist !== last && r.familiar === familiar && r.score > -5);
    if (pick < 0) pick = ranked.findIndex(r => r.artist !== last);
    const [chosen] = ranked.splice(Math.max(pick, 0), 1);
    last = chosen.artist;
    result.push(chosen.t);
  }
  return result;
}

type Period = { plays: number; seconds: number };
export function monthKey(d: Date) {
  return d.getFullYear() + '-' + String(d.getMonth()+1).padStart(2,'0');
}
export function addListening(seconds: number, plays: number, date = new Date()) {
  const key = accountKey('rmusic_listening_v1');
  const log = loadJSON<Record<string, Period>>(key) || {};
  const month = monthKey(date);
  const prev = log[month];
  log[month] = { plays: (prev?.plays || 0) + plays, seconds: (prev?.seconds || 0) + seconds };
  saveJSON(key, log);
}
export function periodTotals(prefix: string, log = loadJSON<Record<string, Period>>(accountKey('rmusic_listening_v1')) || {}) {
  return Object.entries(log).reduce((total, [key, p]) => {
    if (key.startsWith(prefix) && Number.isFinite(p?.seconds) && Number.isFinite(p?.plays)) {
      total.plays += p.plays;
      total.seconds += p.seconds;
    }
    return total;
  }, { plays: 0, seconds: 0 });
}
