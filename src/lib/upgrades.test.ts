import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { dailySelection, localSearch, searchIndex, rememberLyrics, matchEdition, timedLine, periodTotals, monthKey } from './discovery';
import { transitionSeconds } from './playback';
import { spellingSuggestion } from './engine/searchRanker';
import { selectAccount } from './accountScope';
import { constrainedNetwork, resolveStreamingQuality } from './networkQuality';
import { deviceProfiles, packBackup, prepareRestore, restoreBackup, setProfile } from './preferences';

const db = new Map<string,string>();
const song = (id: string, artist = 'Artist') => ({ id, title: 'Song ' + id, artist, duration_secs: 180, thumbnail_url: '' });
beforeEach(() => {
  db.clear();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => db.get(key) ?? null,
    setItem: (key: string, v: string) => db.set(key,v),
    removeItem: (key: string) => db.delete(key)
  });
});
afterEach(() => { selectAccount(null); vi.unstubAllGlobals(); });

it('limits overlap to the shorter song, excluding one album, repeats and clips', () => {
  const a = { ...song('a'), album_id: 'album' };
  expect(transitionSeconds(10,a,{...song('b'),duration_secs:60})).toBe(3);
  expect(transitionSeconds(10,a,{...song('b'),duration_secs:20})).toBe(0);
  expect(transitionSeconds(10,a,{...song('b'),album_id:'album'})).toBe(0);
  expect(transitionSeconds(10,a,a)).toBe(0);
  expect(transitionSeconds(0,a,song('b'))).toBe(0);
});
it('adapts to throughput and saver mode without raising a low ceiling', () => {
  expect(resolveStreamingQuality('high','medium',{downlink:.3})).toBe('saver');
  expect(resolveStreamingQuality('high','high',{saveData:true})).toBe('saver');
  expect(resolveStreamingQuality('high','medium',{type:'wifi',rtt:900})).toBe('medium');
  expect(resolveStreamingQuality('high','low',{type:'cellular'})).toBe('low');
  expect(constrainedNetwork({type:'cellular'})).toBe(true);
});
it('retains actual word timestamps and falls back to clean text on invalid ordering', () => {
  const line = timedLine({start_secs:4,text:'<00:04.00>blue <00:04.55>sky'});
  expect(line.text).toBe('blue sky');
  expect(line.words?.[1].time).toBe(4.55);
  expect(timedLine({start_secs:4,text:'<00:04.00>blue <00:02.00>sky'})).toEqual({start_secs:4,text:'blue sky'});
});
it('finds cached lyrics only in the active account', () => {
  selectAccount('a');
  rememberLyrics(song('a'),'Starlight over water');
  expect(localSearch('over water',searchIndex([]))).toHaveLength(1);
  expect(localSearch('over water',searchIndex([]),true)).toHaveLength(0);
  selectAccount('b');
  expect(localSearch('over water',searchIndex([]))).toHaveLength(0);
});
it('matches artist and title across accents and removes duplicate ids', () => {
  const track = song('A','Beyoncé');
  expect(localSearch('beyonce song',searchIndex([track,track]))).toEqual([track]);
});
it('filters whole version labels including Indonesian acoustic titles', () => {
  expect(matchEdition('Alive','Live')).toBe(false);
  expect(matchEdition('Ocean (Akustik)','Acoustic')).toBe(true);
  expect(matchEdition('Ocean (Remix)','Original')).toBe(false);
});
it('only corrects a close spelling, never a new query', () => {
  expect(spellingSuggestion('colpdlay yellow',['coldplay yellow remix','coldplay yellow'])).toBe('coldplay yellow');
  expect(spellingSuggestion('colpdlay yellow',['coldplay violet'])).toBeUndefined();
});
it('mixes discoveries and favorites deterministically within a day', () => {
  const date = new Date(2026, 6, 4, 11);
  const rows = Array.from({length:32}, (_,i)=>song(String(i),'Artist '+(i%4)));
  const mix = dailySelection(rows, rows.slice(0,8), date);
  expect(mix).toHaveLength(20);
  expect(mix).toEqual(dailySelection(rows, rows.slice(0,8), date));
  expect(new Set(mix.map(t=>t.id)).size).toBe(20);
  expect(mix[0].artist).not.toBe(mix[1].artist);
  expect(Number(mix[2].id)).toBeGreaterThanOrEqual(8);
});
it('counts real listening time by local month and year', () => {
  const data = {'2026-03':{plays:2,seconds:160},'2026-04':{plays:4,seconds:240},'2025-03':{plays:1,seconds:4}};
  expect(periodTotals(monthKey(new Date(2026,2,12)),data).seconds).toBe(160);
  expect(periodTotals('2026',data)).toEqual({plays:6, seconds:400});
});
it('backs up only allowed keys of this account and supports legacy JSON', () => {
  selectAccount('a');
  db.set('token','secret');
  db.set('rmusic_recent_searches:a','["ocean"]');
  db.set('rmusic_recent_searches:b','["private"]');
  const packed = packBackup('{"playlists":[]}');
  expect(packed).not.toMatch(/secret|private/);
  expect(prepareRestore(packed).entries.get('rmusic_recent_searches:a')).toBe('["ocean"]');
  expect(prepareRestore('{"playlists":[]}').entries.size).toBe(0);
});
it('rolls back local preferences when the native backup is rejected', async () => {
  db.set('rmusic_eq_preamp','3');
  const packed = packBackup('{}');
  db.set('rmusic_eq_preamp','-2');
  await expect(restoreBackup(packed,async()=>{throw Error('invalid')})).rejects.toThrow();
  expect(db.get('rmusic_eq_preamp')).toBe('-2');
});
it('keeps independent device EQ settings and removes a single profile', () => {
  db.set('rmusic_eq_preamp','1');
  setProfile('Speaker');
  db.set('rmusic_eq_preamp','-2');
  setProfile('Headset');
  expect(deviceProfiles().get('Speaker')?.rmusic_eq_preamp).toBe('1');
  setProfile('Speaker',true);
  expect([...deviceProfiles().keys()]).toEqual(['Headset']);
});
