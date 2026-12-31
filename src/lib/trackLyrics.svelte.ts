import { timedLine, rememberLyrics } from './discovery';
import { invoke } from '@tauri-apps/api/core';
import { untrack } from 'svelte';
import type { TrackInfo, TrackLyrics } from '../types';

// Tie each result to its actual owner, including during buffering and remote skips.
export function createTrackLyrics(track: () => TrackInfo | null, streamId: () => string | undefined) {
  const id = $derived(track()?.id);
  // A local sidecar can only be resolved once the player has opened the file.
  const localReady = $derived(id?.startsWith('local_') && streamId() === id);
  let result = $state.raw<TrackLyrics | null>(null);
  let pending = $state(false);

  $effect(() => {
    const owner = id;
    const ready = localReady;
    const selected = untrack(track);
    result = null;
    pending = !!owner;
    if (!owner || !selected) return;
    if (owner.startsWith('local_') && !ready) {
      pending = false;
      return;
    }
    let active = true;
    const timer = setTimeout(async () => {
      try {
        const response = await invoke<TrackLyrics>('fetch_track_lyrics', {
          videoId: owner, title: selected.title, artist: selected.artist,
          durationSecs: selected.duration_secs || 180
        });
        if (active && id === owner && response.video_id === owner) {
          const lines = response.lines.map(timedLine);
          result = { ...response, lines };
          rememberLyrics(selected, lines.map(line => line.text).join(' ') || response.plain_lyrics || '');
        }
      } catch {
        // An unavailable lyric must never leave the previous song on screen.
      } finally {
        if (active) pending = false;
      }
    }, ready ? 0 : 180);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });

  const owned = $derived(result?.video_id === id ? result : null);
  const value = $derived(owned && {
    ...owned,
    lines: owned.synced ? owned.lines : [],
    plain_lyrics: owned.plain_lyrics || owned.lines.map(line => line.text).join('\n'),
    sync_type: owned.synced ? 'synced' as const : 'plain' as const
  });
  return {
    get source() { return owned; },
    get lyrics() { return value; },
    get loading() { return pending; }
  };
}
