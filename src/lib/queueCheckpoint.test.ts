import { describe, expect, it } from 'vitest';
import type { TrackInfo } from '../types';
import { queueWindow, restoreSelection, cloudWindow, trackSlot, transferQueue, offlineSlot } from './queueCheckpoint';

const track = (id: string) => ({ id, title: id, artist: 'Test' } as TrackInfo);
const tracks = Array.from({ length: 1000 }, (_, i) => track(String(i)));
const allowed = (t: TrackInfo) => !!t.id;

describe('playback checkpoints', () => {
  it.each([0, 99, 100, 499, 999])('restores index %i and a bounded backup', index => {
    const currentTrack = tracks[index];
    const local = { tracks, queueIndex: index, revision: 'q1' };
    const session = { ...queueWindow(tracks, index), currentTrack, absoluteIndex: index, revision: 'q1' };
    const full = restoreSelection(session, local, allowed);
    expect(full.queueIndex).toBe(index);
    expect(full.tracks.length).toBe(1000);
    expect(full.revision).toBe(local.revision);
    for (const fallback of [null, { ...local, revision: 'q2' }]) {
      const window = restoreSelection(session, fallback, allowed);
      expect(window.revision).toBeUndefined();
      expect(window.tracks.length).toBe(100);
      expect(window.tracks[window.queueIndex]).toBe(currentTrack);
    }
  });

  it('keeps the selected occurrence after filtering and local-only cloud exclusions', () => {
    const list = [track('local_A'), track('B'), track('local_C'), track('B'), track('D')];
    const window = queueWindow(list, 3);
    const cloud = cloudWindow(window);
    expect(cloud.tracks.map(t => t.id)).toEqual(['B', 'B', 'D']);
    expect(cloud.queueIndex).toBe(1);
    const result = restoreSelection({ ...window, currentTrack: list[3] }, null, t => !t.id.startsWith('local_'));
    expect(result.queueIndex).toBe(1);
    expect(result.tracks[1]).toBe(list[3]);
  });

  it('does not resume an unrelated entry from a truncated legacy queue', () => {
    const result = restoreSelection({ currentTrack: tracks[499], tracks: tracks.slice(0,100), queueIndex: 99 }, null, allowed);
    expect(result.tracks[result.queueIndex].id).toBe('499');
  });
});

describe('queue continuity', () => {
  it('keeps the selected duplicate in a bounded remote queue', () => {
    const list = tracks.slice();
    list[783] = track('800');
    list[795] = track('local_A');
    expect(trackSlot(list, 800, '800')).toBe(800);
    const result = transferQueue(list, 800, list[800])!;
    expect(result.queue).toHaveLength(49);
    expect(result.queue[result.queueIndex]).toBe(list[800]);
    expect(result.queue.some(t => t.id.startsWith('local_'))).toBe(false);
  });

  it('handles truncated and incomplete lists from older clients', () => {
    expect(transferQueue(tracks.slice(0, 50), 800, tracks[800])).toEqual({ queue: [tracks[800]], queueIndex: 0 });
    expect(transferQueue([{ id: '1' } as TrackInfo], 0, tracks[1])?.queue).toEqual([tracks[1]]);
    expect(transferQueue([], 0, track('local_x'))).toBeNull();
  });

  it('skips unavailable songs offline and wraps only when requested', () => {
    const list = [track('local_a'), track('b'), track('c'), track('d')];
    const saved = new Set(['c']);
    expect(offlineSlot(list, 0, 1, false, saved)).toBe(2);
    expect(offlineSlot(list, 2, 1, false, saved)).toBeNull();
    expect(offlineSlot(list, 2, 1, true, saved)).toBe(0);
    expect(offlineSlot(list, 2, -1, true, saved)).toBe(0);
    expect(offlineSlot(tracks, 500, 1, true, saved)).toBeNull();
  });
});
