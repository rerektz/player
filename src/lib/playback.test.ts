import { describe, expect, it, vi, beforeEach } from 'vitest';
import { selectAccount } from './accountScope';
import { openTrack, radioForTrack, scannedTrack, openLocalTrack, indexDownloads } from './playback';
import type { TrackInfo, ScannedAudioTrack } from '../types';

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
    let current = true;
    const pending = radioForTrack({ id: 'old' } as TrackInfo, () => current);
    current = false;
    expect(await pending).toEqual([]);
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});

it('skips cancelled and local radio queries', async () => {
  await radioForTrack({ id: 'old' } as TrackInfo, () => false);
  await radioForTrack({ id: 'local_A' } as TrackInfo, () => true);
  expect(invoke).not.toHaveBeenCalled();
});

it('resumes a registered local file with its native id only in its original account', async () => {
  selectAccount('A');
  try {
    const track = scannedTrack({ file_path: 'hello', title: 'Song', artist: 'Test' } as ScannedAudioTrack);
    expect(track.id).toBe('local_4f9f2cab');
    expect(track).not.toHaveProperty('file_path');
    await openLocalTrack(track, 12);
    expect(invoke).toHaveBeenCalledWith('play_local_file', expect.objectContaining({ filePath: 'hello', startSecs: 12 }));
    await expect(openLocalTrack({ ...track, id: 'local_/fake.mp3' }, 0)).rejects.toThrow();
    selectAccount('B');
    await expect(openLocalTrack(track, 0)).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  } finally {
    selectAccount(null);
  }
});

it('gives manual downloads distinct playable ids and keeps the first registered copy', async () => {
  const file = { title: 'Tune', artist: 'A', video_id: '', size_bytes: 100, filename: 'a.mp3', path: '/a.mp3' };
  const saved = { ...file, video_id: 'stream' };
  const indexed = indexDownloads([file, { ...file, path: '/b.mp3' }, saved, { ...saved, title: 'duplicate' }]);
  expect(indexed).toHaveLength(3);
  expect(indexed[2]).toBe(saved);
  expect(indexed[0].video_id).not.toBe(indexed[1].video_id);
  await openLocalTrack({ id: indexed[1].video_id, artist: 'A', title: 'Tune' } as TrackInfo, 0);
  expect(invoke).toHaveBeenCalledWith('play_local_file', expect.objectContaining({ filePath: '/b.mp3' }));
});
