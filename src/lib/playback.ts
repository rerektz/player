import { invoke } from '@tauri-apps/api/core';
import type { TrackInfo, TrackLyrics, ResolvedStream } from '../types';
import { humanizeError, withRetry } from './errors';

// Keep intros and short clips intact. Use the user's duration as a ceiling.
export function transitionSeconds(max: number, current?: TrackInfo | null, next?: TrackInfo | null) {
  if (!Number.isFinite(max) || max <= 0 || !current || !next || current.id === next.id) return 0;
  if (current.album_id && current.album_id === next.album_id) return 0;
  const length = Math.min(current.duration_secs || 180, next.duration_secs || 180);
  if (length < 30) return 0;
  return Math.min(15, max, Math.floor(length / 20));
}

export function openTrack(videoId: string, signal: AbortSignal, onRetry: () => void, startSecs = 0, fadeSecs = 0) {
  return withRetry<ResolvedStream>(
    () => invoke<ResolvedStream>('play_track', { videoId, startSecs, fadeSecs }),
    {
      attempts: 2,
      baseDelayMs: 350,
      signal,
      shouldRetry: err => !signal.aborted && humanizeError(err).recoverable,
      onRetry
    }
  );
}

// The Rust queue owns audio prefetch. Only warm the UI here.
export function prefetchNextTrack(nextTrack: TrackInfo) {
  invoke<TrackLyrics>('fetch_track_lyrics', {
    videoId: nextTrack.id,
    title: nextTrack.title,
    artist: nextTrack.artist,
    durationSecs: nextTrack.duration_secs || 0
  }).catch(() => {});
  if (nextTrack.thumbnail_url) {
    const img = new Image();
    img.src = nextTrack.thumbnail_url;
  }
}

export async function radioForTrack(track: TrackInfo, isCurrent: () => boolean) {
  const radio = await invoke<TrackInfo[]>('fetch_radio', { videoId: track.id })
    .catch(err => { console.warn('Radio unavailable', err); return []; });
  if (!isCurrent()) return [];
  if (radio.some(t => t.id !== track.id)) return radio;
  return invoke<TrackInfo[]>('search_tracks', { query: track.artist })
    .catch(err => { console.warn('Artist fallback unavailable', err); return []; });
}
