import { describe, expect, it, vi, beforeEach } from 'vitest';
import { openTrack, radioForTrack } from './playback';
import type { TrackInfo } from '../types';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
beforeEach(() => { invoke.mockReset(); });

describe('playback network limits', () => {
  it('does not retry when the backend already spent its timeout', async () => {
    invoke.mockRejectedValue(new Error('Stream open timed out for id'));
    const retry = vi.fn();
    await expect(openTrack('id', new AbortController().signal, retry)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(retry).not.toHaveBeenCalled();
  });

  it('does not search for radio suggestions after the user skips', async () => {
    invoke.mockResolvedValue([]);
    expect(await radioForTrack({ id: 'old' } as TrackInfo, () => false)).toEqual([]);
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
