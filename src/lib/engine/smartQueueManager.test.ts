// Queue dedup + taste bounds: unknown-artist false positives and unbounded scores.
import { describe, it, expect } from 'vitest';
import { SmartQueueManager } from './smartQueueManager';
import { TasteProfileManager } from './tasteProfile';
import type { TrackInfo } from '../../types';

const track = (over: Partial<TrackInfo> = {}): TrackInfo => ({
  id: 'v1', title: 'Song', artist: 'Artist', duration_secs: 180, thumbnail_url: '', ...over
});

describe('isSameSong', () => {
  const mgr = new SmartQueueManager();

  it('matches same title + overlapping artist across uploads', () => {
    expect(mgr.isSameSong(
      track({ id: 'a', title: 'Yellow (Official Video)', artist: 'Coldplay' }),
      track({ id: 'b', title: 'Yellow', artist: 'Coldplay' })
    )).toBe(true);
  });

  it('does not match different artists on title alone', () => {
    expect(mgr.isSameSong(
      track({ id: 'a', title: 'Intro', artist: 'Artist One' }),
      track({ id: 'b', title: 'Intro', artist: 'Artist Two' })
    )).toBe(false);
  });

  it('does not match two unknown-artist tracks by placeholder name', () => {
    expect(mgr.isSameSong(
      track({ id: 'a', title: 'Intro', artist: '' }),
      track({ id: 'b', title: 'Intro', artist: '' })
    )).toBe(false);
  });
});

describe('taste score bounds', () => {
  it('caps track and artist scores after endless repeat loops', () => {
    const tp = new TasteProfileManager();
    const t = track({ id: 'loop1', title: 'Loop Me', artist: 'Looper' });
    for (let i = 0; i < 40; i++) tp.recordTrackEvent(t, 'loop');
    const stored = tp.getTrackAffinity('loop1');
    expect(stored).toBeTruthy();
    expect(stored!.score).toBeLessThanOrEqual(120);
    expect(tp.getArtistAffinity('Looper')!.score).toBeLessThanOrEqual(120);
  });

  it('floors scores on repeated fast skips', () => {
    const tp = new TasteProfileManager();
    const t = track({ id: 'skip1', title: 'Hate It', artist: 'Skipper' });
    tp.recordTrackEvent(t, 'play_start');
    for (let i = 0; i < 15; i++) tp.recordTrackEvent(t, 'skip_fast');
    expect(tp.getTrackAffinity('skip1')!.score).toBeGreaterThanOrEqual(-20);
    expect(tp.isBuried('skip1')).toBe(true);
  });

  it('lifts the bury once the 7-day window has passed', () => {
    const tp = new TasteProfileManager();
    const t = track({ id: 'bury1', title: 'Buried', artist: 'Skipper' });
    for (let i = 0; i < 3; i++) tp.recordTrackEvent(t, 'skip_fast');
    expect(tp.isBuried('bury1')).toBe(true);
    tp.getTrackAffinity('bury1')!.buriedUntil = Date.now() - 1;
    expect(tp.isBuried('bury1')).toBe(false);
  });

  it('does not count fast skips toward time-of-day top artists', () => {
    const tp = new TasteProfileManager();
    tp.recordTrackEvent(track({ id: 's', title: 'Skipped', artist: 'Rejected Artist' }), 'skip_fast');
    tp.recordTrackEvent(track({ id: 'l', title: 'Loved', artist: 'Loved Artist' }), 'completion');
    const { topArtists } = tp.getTimeOfDayPreferences();
    expect(topArtists).not.toContain('Rejected Artist');
    expect(topArtists).toContain('Loved Artist');
  });
});

describe('multi-seed radio blending & artist spread', () => {
  it('boosts consensus tracks across seeds and prevents same-artist clumping', async () => {
    const mgr = new SmartQueueManager();
    const current = track({ id: 's1', title: 'Seed 1', artist: 'Artist A' });
    const prev = track({ id: 's2', title: 'Seed 2', artist: 'Artist B' });
    mgr.logTrackCompleted(prev);

    const invoke = async <T>(_cmd: string, args?: any): Promise<T> => {
      if (args?.videoId === 's1') {
        return [
          track({ id: 'a1', title: 'Track A1', artist: 'Artist A' }),
          track({ id: 'a2', title: 'Track A2', artist: 'Artist A' }),
          track({ id: 'shared', title: 'Shared Bridge', artist: 'Artist C' }),
        ] as T;
      }
      return [
        track({ id: 'd1', title: 'Track D1', artist: 'Artist D' }),
        track({ id: 'shared', title: 'Shared Bridge', artist: 'Artist C' }),
      ] as T;
    };

    const next = await mgr.getNextMultiSeedRadio(invoke, current, [current]);
    expect(next[0].id).toBe('shared');
    // Artist A must not appear back-to-back right after current track (also Artist A).
    expect(next[1].artist).not.toBe('Artist A');
  });
});
