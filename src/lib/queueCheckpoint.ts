import type { TrackInfo } from '../types';

export type QueueSnapshot = {
  tracks: TrackInfo[];
  queueIndex: number;
  revision?: string;
};

// Only the lightweight checkpoint is rewritten on every progress update.
export function queueWindow(tracks: TrackInfo[], index: number, limit = 100): QueueSnapshot {
  const active = Math.max(0, Math.min(index, tracks.length - 1));
  const start = Math.max(0, Math.min(active - Math.floor(limit / 2), tracks.length - limit));
  return { tracks: tracks.slice(start, start + limit), queueIndex: active - start };
}

export function cloudWindow(snapshot: QueueSnapshot): QueueSnapshot {
  const remote = (track: TrackInfo) => !track.id.startsWith('local_');
  return {
    tracks: snapshot.tracks.filter(remote),
    queueIndex: snapshot.tracks.slice(0, snapshot.queueIndex).filter(remote).length
  };
}

// A queue can contain the same recording at different positions.
export function trackSlot(tracks: TrackInfo[], index: number, id: string) {
  return tracks[index]?.id === id ? index : tracks.findIndex(t => t.id === id);
}

export function validQueueTrack(track: TrackInfo | null | undefined): track is TrackInfo {
  return !!track && typeof track.id === 'string' && !!track.id.trim() &&
    typeof track.title === 'string' && typeof track.artist === 'string';
}

// Preserve the selected occurrence when bounding a transfer or receiving a
// truncated queue from an older client. Device-local tracks cannot be moved.
export function transferQueue(tracks: TrackInfo[], index: number, track: TrackInfo) {
  if (!validQueueTrack(track) || track.id.startsWith('local_')) return null;
  const slot = tracks[index]?.id === track.id ? index : tracks.findIndex(t => t?.id === track.id);
  if (slot < 0) return { queue: [track], queueIndex: 0 };
  const window = queueWindow(tracks, slot, 50);
  window.tracks[window.queueIndex] = track;
  const eligible = (item: TrackInfo) => validQueueTrack(item) && !item.id.startsWith('local_');
  return {
    queue: window.tracks.filter(eligible),
    queueIndex: window.tracks.slice(0, window.queueIndex).filter(eligible).length,
  };
}

export function restoreSelection(
  checkpoint: Partial<QueueSnapshot> & { currentTrack: TrackInfo; absoluteIndex?: number },
  saved: QueueSnapshot | null,
  allowed: (track: TrackInfo) => boolean
): QueueSnapshot {
  const { currentTrack, revision, absoluteIndex } = checkpoint;
  const useFull = revision && saved?.revision === revision && Array.isArray(saved.tracks) &&
    absoluteIndex != null && saved.tracks[absoluteIndex]?.id === currentTrack.id;
  const raw = useFull ? saved.tracks : Array.isArray(checkpoint.tracks) ? checkpoint.tracks : [];
  const index = (useFull ? absoluteIndex : checkpoint.queueIndex) ?? 0;
  const tracks = raw.filter(allowed);
  const queueIndex = raw[index]?.id === currentTrack.id
    ? raw.slice(0, index).filter(allowed).length
    : tracks.findIndex(t => t.id === currentTrack.id);
  // Legacy checkpoints could omit the active track entirely after slot 100.
  if (queueIndex < 0) return { tracks: [currentTrack], queueIndex: 0 };
  return { tracks, queueIndex, revision: useFull && raw.length === tracks.length ? revision : undefined };
}

export function offlineSlot(tracks: TrackInfo[], index: number, step: 1 | -1, wrap: boolean, downloaded: Set<string>) {
  for (let n = 1; n <= tracks.length; n++) {
    const offset = index + n * step;
    if (!wrap && (offset < 0 || offset >= tracks.length)) return null;
    const slot = (offset + tracks.length) % tracks.length;
    const id = tracks[slot].id;
    if (id.startsWith('local_') || downloaded.has(id)) return slot;
  }
  return null;
}
