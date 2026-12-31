import type { TrackInfo } from '../../types';
import { tasteProfile, normalizeTitle, normalizeArtist, sameNormalizedArtist, isSameSong } from './tasteProfile';

interface SessionTrackLog {
  id: string;
  normalizedTitle: string;
  normalizedArtist: string;
  playedAt: number;
}

export class SmartQueueManager {
  private sessionHistory: SessionTrackLog[] = [];
  private completedTracksSession: TrackInfo[] = [];

  public resetSession() {
    this.sessionHistory = [];
    this.completedTracksSession = [];
  }

  public logTrackPlayed(track: TrackInfo): void {
    if (tasteProfile.paused) return;
    if (!track || !track.id) return;
    this.sessionHistory.push({
      id: track.id,
      normalizedTitle: normalizeTitle(track.title),
      normalizedArtist: normalizeArtist(track.artist).toLowerCase(),
      playedAt: Date.now()
    });
    // Keep last 100 entries
    if (this.sessionHistory.length > 100) {
      this.sessionHistory.shift();
    }
  }

  public logTrackCompleted(track: TrackInfo): void {
    if (tasteProfile.paused) return;
    if (!track || !track.id) return;
    this.completedTracksSession.push(track);
    if (this.completedTracksSession.length > 20) {
      this.completedTracksSession.shift();
    }
  }

  public getSessionPlayedIds(): Set<string> {
    return new Set(this.sessionHistory.map(s => s.id));
  }

  public isSameSong(a: TrackInfo, b: TrackInfo): boolean {
    return isSameSong(a, b);
  }

  /**
   * Filter and rank recommendation candidates according to Spotify-grade deduplication,
   * recency, skip penalties, and duration constraints.
   */
  public filterAndDeduplicate(
    candidates: TrackInfo[],
    existingQueue: TrackInfo[]
  ): TrackInfo[] {
    if (!candidates.length) return [];
    const ids = new Set<string>();
    const byTitle = new Map<string, Set<string>>();
    function remember(id: string, title: string, artist: string) {
      if (id) ids.add(id);
      if (!title || !artist || artist === 'unknown artist') return;
      let artists = byTitle.get(title);
      if (!artists) {
        artists = new Set();
        byTitle.set(title, artists);
      }
      artists.add(artist);
    }

    // Index once per batch, without retaining a second queue after ranking.
    for (const item of existingQueue) {
      remember(item.id, normalizeTitle(item.title), normalizeArtist(item.artist).toLowerCase());
    }
    const cutoff = Date.now() - 2 * 60 * 60 * 1000;
    for (const item of this.sessionHistory) {
      if (item.playedAt >= cutoff) remember(item.id, item.normalizedTitle, item.normalizedArtist);
    }

    const result: TrackInfo[] = [];
    candidate: for (const cand of candidates) {
      if (!cand?.id || ids.has(cand.id) || typeof cand.title !== 'string' || !cand.title.trim()
          || typeof cand.artist !== 'string' || cand.duration_secs > 3600 || tasteProfile.isBuried(cand.id)) continue;
      const title = normalizeTitle(cand.title);
      const artist = normalizeArtist(cand.artist).toLowerCase();
      const matches = byTitle.get(title);
      if (matches) {
        for (const other of matches) {
          if (sameNormalizedArtist(other, artist)) continue candidate;
        }
      }
      remember(cand.id, title, artist);
      result.push(cand);
    }
    return result;
  }

  /**
   * Multi-Seed Blending: Fetches next radio queue using the last 2 completed songs
   * to keep autoplay fresh and representative of the user's ongoing listening journey.
   */
  public async getNextMultiSeedRadio(
    invokeFn: <T>(cmd: string, args?: any) => Promise<T>,
    currentTrack: TrackInfo,
    currentQueue: TrackInfo[],
    includeHistory = true,
    isCurrent: () => boolean = () => true
  ): Promise<TrackInfo[]> {
    if (!currentTrack?.id || currentTrack.id.startsWith('local_') || !isCurrent()) return [];
    const seeds: TrackInfo[] = [];

    // Seed 1: Current track
    if (currentTrack) seeds.push(currentTrack);

    // Seed 2: Last completed track in session (different from current)
    for (let i = this.completedTracksSession.length - 1; includeHistory && i >= 0; i--) {
      const prev = this.completedTracksSession[i];
      if (!prev.id.startsWith('local_') && !tasteProfile.isBuried(prev.id) && prev.id !== currentTrack.id && !seeds.some(s => s.id === prev.id)) {
        seeds.push(prev);
        break;
      }
    }

    // Fetch seeds in parallel so multi-seed autoplay resolves faster.
    const seedResults = await Promise.all(
      seeds.map(async (seed) => {
        try {
          const radio = await invokeFn<TrackInfo[]>('fetch_radio', { videoId: seed.id });
          return Array.isArray(radio) ? radio : [];
        } catch {
          return [];
        }
      })
    );

    if (!isCurrent()) return [];
    const fetchedPool: TrackInfo[] = [];
    // Compare positions within each source, independent of response size or order.
    const bestRank = new Map<string, number>();
    const seedHits = new Map<string, number>();
    function collect(radio: TrackInfo[]) {
      const seen = new Set<string>();
      for (const item of radio) {
        if (!item?.id || seen.has(item.id) || typeof item.title !== 'string' || !item.title.trim() || typeof item.artist !== 'string') continue;
        const rank = seen.size;
        seen.add(item.id);
        if (!bestRank.has(item.id)) fetchedPool.push(item);
        bestRank.set(item.id, Math.min(rank, bestRank.get(item.id) ?? Infinity));
        seedHits.set(item.id, (seedHits.get(item.id) ?? 0) + 1);
      }
    }
    seedResults.forEach(collect);
    const excluded = [...currentQueue, ...seeds];
    let cleanList = this.filterAndDeduplicate(fetchedPool, excluded);
    if (!cleanList.length && currentTrack) {
      try {
        const fallback = await invokeFn<TrackInfo[]>('search_tracks', { query: currentTrack.artist || currentTrack.title });
        if (!isCurrent()) return [];
        if (Array.isArray(fallback)) {
          fetchedPool.length = 0;
          bestRank.clear();
          seedHits.clear();
          collect(fallback);
          cleanList = this.filterAndDeduplicate(fetchedPool, excluded);
        }
      } catch {
        return [];
      }
    }

    const sessionArtists = new Set(this.completedTracksSession.slice(-4).map(t => normalizeArtist(t.artist)));
    const contextual = new Set(tasteProfile.getTimeOfDayPreferences().topArtists);
    const now = Date.now();
    const scored = cleanList.map(track => {
      const rank = bestRank.get(track.id) ?? 0;
      const consensus = ((seedHits.get(track.id) ?? 1) - 1) * 4;
      const affinity = Math.min(20, Math.max(-10, tasteProfile.getAffinityScoreForTrack(track)));
      const artist = normalizeArtist(track.artist);
      const prior = tasteProfile.getTrackAffinity(track.id);
      const ageDays = prior ? Math.max(0, now - prior.lastPlayed) / 86400000 : 0;
      const session = (sessionArtists.has(artist) ? 0.65 : 0) + (contextual.has(artist) ? 0.35 : 0);
      const discovery = !prior?.playCount ? 1 : 0;
      const rewind = prior?.completionCount && ageDays >= 14 ? 1 : 0;
      const fatigue = prior ? Math.min(6, prior.consecutiveSkips * 2 + (ageDays < 1 ? 2 : 0)) : 0;
      const personal = 0.5 * affinity + 0.25 * session * 10 + 0.15 * discovery * 10 + 0.1 * rewind * 10;
      return { track, score: 10 / (1 + rank / 8) + consensus + personal - fatigue };
    });
    scored.sort((a, b) => b.score - a.score);

    // Spread artists so autoplay never clumps 4-5 songs by the same artist back-to-back.
    const spaced: TrackInfo[] = [];
    const remaining = scored.map(item => item.track);
    const recentArtists: string[] = currentTrack
      ? [normalizeArtist(currentTrack.artist).toLowerCase()]
      : [];
    while (spaced.length < 15 && remaining.length > 0) {
      let pickIdx = remaining.findIndex(t => {
        const a = normalizeArtist(t.artist).toLowerCase();
        return !a || !recentArtists.includes(a);
      });
      if (pickIdx < 0) pickIdx = 0;
      const [picked] = remaining.splice(pickIdx, 1);
      spaced.push(picked);
      const pickedArtist = normalizeArtist(picked.artist).toLowerCase();
      if (pickedArtist) {
        recentArtists.push(pickedArtist);
        if (recentArtists.length > 2) recentArtists.shift();
      }
    }

    return spaced;
  }

  /**
   * Enhanced AI Shuffle: Injects 1 recommended similar song every 3 playlist tracks.
   */
  public async applyEnhancedAiShuffle(
    invokeFn: <T>(cmd: string, args?: any) => Promise<T>,
    baseShuffledTracks: TrackInfo[]
  ): Promise<TrackInfo[]> {
    if (baseShuffledTracks.length < 3) return baseShuffledTracks;

    // Pick top seed track from base tracks to get smart recommendations
    const seed = baseShuffledTracks[0];
    let recommendations: TrackInfo[] = [];

    try {
      const radio = await invokeFn<TrackInfo[]>('fetch_radio', { videoId: seed.id });
      if (Array.isArray(radio)) {
        recommendations = this.filterAndDeduplicate(radio, baseShuffledTracks);
      }
    } catch {
      return baseShuffledTracks;
    }

    if (recommendations.length === 0) {
      return baseShuffledTracks;
    }

    const result: TrackInfo[] = [];
    let recIdx = 0;

    for (let i = 0; i < baseShuffledTracks.length; i++) {
      result.push(baseShuffledTracks[i]);
      // Every 3 tracks, inject 1 recommendation
      if ((i + 1) % 3 === 0 && recIdx < recommendations.length) {
        result.push(recommendations[recIdx++]);
      }
    }

    return result;
  }
}

export const smartQueueManager = new SmartQueueManager();
