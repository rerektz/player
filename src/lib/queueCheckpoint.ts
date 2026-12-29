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
