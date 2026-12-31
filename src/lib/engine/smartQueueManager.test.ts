// Queue dedup + taste bounds: unknown-artist false positives and unbounded scores.
import { describe, it, expect } from 'vitest';
import { SmartQueueManager } from './smartQueueManager';
import { discoverWeekly } from './weekly';
import { tasteProfile, TasteProfileManager } from './tasteProfile';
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
  it('counts separate play and skip cycles and respects a later like', () => {
    const tp = new TasteProfileManager();
    const t = track({ id: 'real-skip' });
    for (let n = 1; n <= 3; n++) {
      tp.recordPlayStart(t);
      tp.recordTrackEvent(t, 'skip_fast', 4, 180);
      expect(tp.isBuried(t.id)).toBe(n === 3);
    }
    tp.recordPlayStart(t);
    expect(tp.isBuried(t.id)).toBe(true);
    tp.recordTrackEvent(t, 'explicit_like');
    expect(tp.isBuried(t.id)).toBe(false);
  });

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
    tp.recordPlayStart(t);
    tp.recordTrackEvent(t, 'skip_fast');
    expect(tp.isBuried(t.id)).toBe(false);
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

it('filters the fallback too when all radio picks are ineligible', async () => {
  const mgr = new SmartQueueManager();
  const seed = track({ id: 'seed', title: 'Seed' });
  const recent = track({ id: 'recent', title: 'Recent' });
  mgr.logTrackPlayed(recent);
  const invalid = [seed, recent, track({ id: 'long', title: 'Mix', duration_secs: 7200 })];
  const good = track({ id: 'good', title: 'Fresh' });
  const invoke = async <T>(cmd: string) =>
    (cmd === 'fetch_radio' ? invalid : [...invalid, good, good]) as T;
  expect(await mgr.getNextMultiSeedRadio(invoke, seed, [])).toEqual([good]);
  expect(await mgr.getNextMultiSeedRadio(async <T>() => invalid as T, seed, [])).toEqual([]);
});

it('compares source positions equally and counts each seed only once', async () => {
  const mgr = new SmartQueueManager();
  mgr.logTrackCompleted(track({ id: 'previous', title: 'Previous' }));
  const seed = track({ id: 'now', title: 'Now' });
  const rows = ['a', 'b', 'c'].map(id => track({ id, title: id, artist: id }));
  const invoke = async <T>(_cmd: string, args?: any) =>
    (args.videoId === 'now' ? [rows[0], rows[1], rows[1]] : [rows[2]]) as T;
  expect((await mgr.getNextMultiSeedRadio(invoke, seed, [])).map(t => t.id)).toEqual(['a', 'c', 'b']);
});

it('filters large queues by id, overlapping artist, history and alternate uploads', () => {
  const mgr = new SmartQueueManager();
  const existing = Array.from({ length: 10000 }, (_, i) => track({ id: String(i), title: 'Song ' + i }));
  const recent = track({ id: 'recent', title: 'Earlier', artist: 'Artist' });
  mgr.logTrackPlayed(recent);
  const ok = track({ id: 'other', title: 'Song 9999', artist: 'Someone Else' });
  const candidates = [
    track({ id: '9999', title: 'Renamed' }),
    track({ id: 'duplicate', title: 'Song 9999 (Official Video)', artist: 'Artist & Friend' }),
    track({ id: 'older', title: 'Earlier (Official Audio)' }),
    ok,
    { ...ok, id: 'alternate' },
    track({ id: 'unknown1', title: 'Same', artist: 'Unknown Artist' }),
    track({ id: 'unknown2', title: 'Same', artist: 'Unknown Artist' })
  ];
  expect(mgr.filterAndDeduplicate(candidates, existing).map(t => t.id))
    .toEqual(['other', 'unknown1', 'unknown2']);
  expect(mgr.filterAndDeduplicate([candidates[0]], [])).toEqual([candidates[0]]);
});

it('weekly choices are stable, spread artists, and omit known and hidden tracks', () => {
  const pool = Array.from({ length: 20 }, (_, i) => track({ id: 'w'+i, title: 'Song '+i, artist: 'A'+(i%10) }));
  const known = [pool[0]];
  tasteProfile.setHidden('w1', true);
  try {
    const picks = discoverWeekly(pool, known, 1711972800000);
    expect(picks.length).toBe(10);
    expect(picks.map(t=>t.id)).not.toContain('w1');
    expect(picks.map(t=>t.id)).not.toContain('w0');
    expect(new Set(picks.map(t => t.artist)).size).toBe(10);
    expect(discoverWeekly(pool, known, 1711972801000)).toEqual(picks);
    expect(discoverWeekly(pool, known, 1711972800000 + 604800000)).not.toEqual(picks);
  } finally { tasteProfile.resetHidden(); }
});

it('pauses taste updates and decays history before a new play', () => {
  const tp = new TasteProfileManager();
  const t = track({ id: 'rewind' });
  tp.recordTrackEvent(t, 'completion');
  tp.getTrackAffinity(t.id)!.lastPlayed -= 20 * 86400000;
  expect(tp.rewind().map(t => t.videoId)).toContain(t.id);
  tp.paused = true;
  tp.recordPlayStart(t);
  expect(tp.getTrackAffinity(t.id)?.score).toBe(4);
  tp.paused = false;
  tp.recordPlayStart(t);
  expect(tp.getTrackAffinity(t.id)!.score).toBeLessThan(3);
  expect(tp.rewind()).toHaveLength(0);
});
