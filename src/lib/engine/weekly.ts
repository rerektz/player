import type { TrackInfo } from '../../types';
import { normalizeArtist, normalizeTitle, tasteProfile } from './tasteProfile';

// Rotate weekly without saving a second copy of the catalogue or requesting more music.
export function discoverWeekly(pool: TrackInfo[], known: TrackInfo[], now = Date.now()) {
  const week = Math.floor((now + 3 * 86400000) / 604800000);
  const seen = new Set(known.map(t => t.id));
  const key = (t: TrackInfo) => normalizeArtist(t.artist).toLowerCase() + '/' + normalizeTitle(t.title);
  const songs = new Set(known.map(key));
  const candidates = [];
  for (const track of pool) {
    if (!track?.id || seen.has(track.id) || track.id.startsWith('local_') || !track.title ||
      tasteProfile.isBuried(track.id) || tasteProfile.getTrackAffinity(track.id)?.playCount) continue;
    seen.add(track.id);
    const recording = key(track);
    if (songs.has(recording)) continue;
    songs.add(recording);
    let hash = 2166136261;
    for (const c of week + ':' + track.id) hash = Math.imul(hash ^ c.charCodeAt(0), 16777619);
    const score = (hash >>> 0) / 4294967296 + Math.max(-0.5, Math.min(0.5, tasteProfile.getAffinityScoreForTrack(track) / 50));
    candidates.push({ track, score });
  }
  const artists = new Set<string>();
  const result = [];
  for (const { track } of candidates.sort((a,b) => b.score - a.score)) {
    const artist = normalizeArtist(track.artist).toLowerCase();
    if (artists.has(artist)) continue;
    artists.add(artist);
    result.push(track);
    if (result.length >= 10) break;
  }
  return result;
}
