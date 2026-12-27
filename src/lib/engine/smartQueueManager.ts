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
    const twoHoursAgo = Date.now() - 2 * 60 * 60 * 1000;
    const recentPlayed = this.sessionHistory.filter(s => s.playedAt >= twoHoursAgo);

    const result: TrackInfo[] = [];

    for (const cand of candidates) {
      if (!cand || !cand.id) continue;

      // 1. Never queue buried or repeatedly skipped tracks
      if (tasteProfile.isBuried(cand.id)) continue;

      // 2. Reject 1-hour+ (3600s) full-album mixes or compilations unless requested
      if (cand.duration_secs && cand.duration_secs > 3600) continue;

      // 3. Reject if already present in upcoming existing queue
      if (existingQueue.some(q => this.isSameSong(q, cand))) continue;

      // 4. Reject if already in our current filtered results
      if (result.some(r => this.isSameSong(r, cand))) continue;

      // 5. Reject if played in the last 2 hours in this session
      const candNormTitle = normalizeTitle(cand.title);
      const candNormArtist = normalizeArtist(cand.artist).toLowerCase();
      const playedRecently = recentPlayed.some(p =>
        p.id === cand.id || (p.normalizedTitle === candNormTitle && sameNormalizedArtist(p.normalizedArtist, candNormArtist))
      );
      if (playedRecently) continue;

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
    currentQueue: TrackInfo[]
  ): Promise<TrackInfo[]> {
    const seeds: TrackInfo[] = [];

    // Seed 1: Current track
    if (currentTrack) seeds.push(currentTrack);

    // Seed 2: Last completed track in session (different from current)
    for (let i = this.completedTracksSession.length - 1; i >= 0; i--) {
      const prev = this.completedTracksSession[i];
      if (prev.id !== currentTrack.id && !seeds.some(s => s.id === prev.id)) {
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

    const fetchedPool: TrackInfo[] = [];
    const firstIndex = new Map<string, number>();
    const seedHits = new Map<string, number>();
    for (const radio of seedResults) {
      const seenInSeed = new Set<string>();
      for (const item of radio) {
        if (!item?.id) continue;
        if (!firstIndex.has(item.id)) firstIndex.set(item.id, fetchedPool.length);
        if (!seenInSeed.has(item.id)) {
          seenInSeed.add(item.id);
          seedHits.set(item.id, (seedHits.get(item.id) ?? 0) + 1);
        }
        fetchedPool.push(item);
      }
    }

    // High-resilience fallback: if radio was empty, query artist tracks
    if (fetchedPool.length === 0 && currentTrack) {
      try {
        const searchFallback = await invokeFn<TrackInfo[]>('search_tracks', { query: currentTrack.artist || currentTrack.title });
        if (Array.isArray(searchFallback)) {
          for (const t of searchFallback) {
            if (t?.id && t.id !== currentTrack.id) {
              if (!firstIndex.has(t.id)) firstIndex.set(t.id, fetchedPool.length);
              fetchedPool.push(t);
            }
          }
        }
      } catch {}
    }

    // Filter, deduplicate, and score
    let cleanList = this.filterAndDeduplicate(fetchedPool, currentQueue);
    if (cleanList.length === 0 && fetchedPool.length > 0) {
      cleanList = fetchedPool.filter(f => !currentQueue.some(q => q.id === f.id));
    }

    // Blend: first (best) source rank + multi-seed consensus + capped affinity.
    const blend = (t: TrackInfo): number => {
      const idx = firstIndex.get(t.id) ?? fetchedPool.length;
      const rankBonus = fetchedPool.length > 0 ? (1 - idx / fetchedPool.length) * 10 : 0;
      const consensusBonus = Math.max(0, (seedHits.get(t.id) ?? 1) - 1) * 4;
      const affinityBonus = Math.min(20, Math.max(-10, tasteProfile.getAffinityScoreForTrack(t))) * 0.5;
      return rankBonus + consensusBonus + affinityBonus;
    };
    cleanList.sort((a, b) => blend(b) - blend(a));

    // Spread artists so autoplay never clumps 4-5 songs by the same artist back-to-back.
    const spaced: TrackInfo[] = [];
    const remaining = [...cleanList];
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
