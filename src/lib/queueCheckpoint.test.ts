import { describe, expect, it } from 'vitest';
import type { TrackInfo } from '../types';
import { queueWindow, restoreSelection, cloudWindow } from './queueCheckpoint';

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
