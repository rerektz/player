import { constrainedNetwork } from './networkQuality';
import { invoke } from '@tauri-apps/api/core';
import type { TrackInfo, TrackLyrics, ResolvedStream, ScannedAudioTrack, DownloadedTrackInfo } from '../types';
import { humanizeError, withRetry } from './errors';
import { smartQueueManager } from './engine/smartQueueManager';
import { accountKey } from './accountScope';
import { loadString, saveString } from './storage';

// Match play_local_file's native FNV-1a identifier. The path stays on this
// device and is only registered from the local scanner.
export function localTrackId(path: string) {
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(path)) hash = Math.imul(hash ^ byte, 0x01000193);
  return 'local_' + (hash >>> 0).toString(16);
}

const localFiles = new Map<string, string>();
export function scannedTrack(file: ScannedAudioTrack): TrackInfo {
  const id = localTrackId(file.file_path);
  const key = accountKey('rmusic_path_' + id);
  localFiles.set(key, file.file_path);
  saveString(key, file.file_path);
  return { id, title: file.title, artist: file.artist, album: file.album,
    duration_secs: file.duration_secs || 0, thumbnail_url: '' };
}

// The native download directory may also contain manually copied files.
export function indexDownloads(files: DownloadedTrackInfo[]) {
  const byId = new Map<string, DownloadedTrackInfo>();
  for (const file of files) {
    let id = file.video_id;
    if (!id || id.startsWith('local_')) {
      if (!file.path) continue;
      id = scannedTrack({
        file_path: file.path, title: file.title, artist: file.artist, album: file.album,
        duration_secs: file.duration_secs || 0, file_size_bytes: file.size_bytes,
        format: file.filename.split('.').pop() || ''
      }).id;
    }
    if (!byId.has(id)) byId.set(id, id === file.video_id ? file : { ...file, video_id: id });
  }
  return [...byId.values()];
}

export async function openLocalTrack(track: TrackInfo, startSecs: number) {
  const key = accountKey('rmusic_path_' + track.id);
  const filePath = localFiles.get(key) ?? loadString(key);
  if (!filePath || localTrackId(filePath) !== track.id) {
    throw new Error('Pilih ulang lagu dari Musik Lokal untuk menghubungkan file di perangkat ini.');
  }
  return invoke<ResolvedStream>('play_local_file', {
    filePath, title: track.title, artist: track.artist, album: track.album ?? null,
    durationSecs: track.duration_secs || null, startSecs
  });
}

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
  if (nextTrack.id.startsWith('local_')) return;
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

export function radioForTrack(track: TrackInfo, isCurrent: () => boolean) {
  return smartQueueManager.getNextMultiSeedRadio(invoke, track, [track], !constrainedNetwork(), isCurrent);
}
