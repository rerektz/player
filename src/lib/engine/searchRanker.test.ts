// Search relevance: "artist title" queries must rank the matching track first,
// and unrequested variants (remix/live/karaoke/cover) must sink below the original.
import { describe, it, expect } from 'vitest';
import { SearchRanker } from './searchRanker';
import type { SearchAllResult, TrackInfo } from '../../types';

const track = (over: Partial<TrackInfo> = {}): TrackInfo => ({
  id: 'v1', title: 'Song', artist: 'Artist', duration_secs: 180, thumbnail_url: '', ...over
});
const result = (tracks: TrackInfo[]): SearchAllResult => ({ tracks, albums: [], artists: [], playlists: [] });
const ranker = new SearchRanker();
const ids = (r: SearchAllResult) => r.tracks.map(t => t.id);

describe('search relevance ranking', () => {
  it('ranks the exact artist+title match first for "artist title" queries', () => {
    const r = ranker.reRankSearchResults(result([
      track({ id: 'other', title: 'Yellow Submarine', artist: 'The Beatles' }),
      track({ id: 'karaoke', title: 'Yellow (Karaoke Version)', artist: 'Coldplay Karaoke' }),
      track({ id: 'exact', title: 'Yellow', artist: 'Coldplay' }),
    ]), 'coldplay yellow');
    expect(ids(r)[0]).toBe('exact');
  });

  it('sinks unrequested remix/live variants below the plain original', () => {
    const r = ranker.reRankSearchResults(result([
      track({ id: 'remix', title: 'Midnight City (Remix)', artist: 'M83' }),
      track({ id: 'live', title: 'Midnight City (Live)', artist: 'M83' }),
      track({ id: 'orig', title: 'Midnight City', artist: 'M83' }),
    ]), 'm83 midnight city');
    expect(ids(r)[0]).toBe('orig');
  });

  it('keeps an explicitly requested variant on top', () => {
    const r = ranker.reRankSearchResults(result([
      track({ id: 'orig', title: 'Midnight City', artist: 'M83' }),
      track({ id: 'live', title: 'Midnight City (Live)', artist: 'M83' }),
    ]), 'm83 midnight city live');
    expect(ids(r)[0]).toBe('live');
  });

  it('title-only queries still match by title tokens', () => {
    const r = ranker.reRankSearchResults(result([
      track({ id: 'unrelated', title: 'Something Else', artist: 'Anyone' }),
      track({ id: 'match', title: 'Bohemian Rhapsody', artist: 'Queen' }),
    ]), 'bohemian rhapsody');
    expect(ids(r)[0]).toBe('match');
  });

  it('matches CJK, diacritics, and artist typos accurately', () => {
    const cjk = ranker.reRankSearchResults(result([
      track({ id: 'wrong', title: 'Random Track', artist: 'Other' }),
      track({ id: 'jp', title: 'IRIS OUT', artist: '米津玄師' }),
    ]), '米津玄師');
    expect(ids(cjk)[0]).toBe('jp');

    const diacritic = ranker.reRankSearchResults(result([
      track({ id: 'other', title: 'Halo Glow', artist: 'Someone' }),
      track({ id: 'bey', title: 'Halo', artist: 'Beyoncé' }),
    ]), 'beyonce halo');
    expect(ids(diacritic)[0]).toBe('bey');

    const typo = ranker.reRankSearchResults(result([
      track({ id: 'other', title: 'Another Song', artist: 'Nobody' }),
      track({ id: 'cp', title: 'Yellow', artist: 'Coldplay' }),
    ]), 'colpdlay yellow');
    expect(ids(typo)[0]).toBe('cp');
  });

  it('ranks exact artist/album matches first in secondary sections', () => {
    const r = ranker.reRankSearchResults({
      tracks: [],
      albums: [
        { id: 'a1', name: 'Parachutes Deluxe Live', artist: 'Coldplay', cover_url: '' },
        { id: 'a2', name: 'Parachutes', artist: 'Coldplay', cover_url: '' },
      ],
      artists: [
        { id: 'ar1', name: 'Ado Cover Band', avatar_url: '' },
        { id: 'ar2', name: 'Ado', avatar_url: '' },
      ],
      playlists: [],
    }, 'ado');
    expect(r.artists[0].id).toBe('ar2');
  });
});

it('does not penalize Oliver or Discovery as live or cover versions', () => {
  const rows = [
    track({ id: 'studio', title: 'Discovery', artist: 'Oliver' }),
    track({ id: 'other', title: 'Discovery', artist: 'Other' }),
    track({ id: 'studio', title: 'Discovery', artist: 'Oliver' })
  ];
  expect(ids(ranker.reRankSearchResults(result(rows), 'discovery'))).toEqual(['studio', 'other']);
});

it('understands explicitly requested live and acoustic versions', () => {
  const rows = result([
    track({ id: 'studio', title: 'Yellow', artist: 'Oliver' }),
    track({ id: 'live', title: 'Yellow (Live)' }),
    track({ id: 'acoustic', title: 'Yellow - Acoustic' })
  ]);
  expect(ids(ranker.reRankSearchResults(rows, 'yellow live'))[0]).toBe('live');
  expect(ids(ranker.reRankSearchResults(rows, 'yellow akustik'))[0]).toBe('acoustic');
});

it.each(['coldpaly', 'coldlay', 'coldxplay', 'coldplzy'])('matches the typo %s', query => {
  const rows = result([track({ id: 'other' }), track({ id: 'right', artist: 'Coldplay' })]);
  expect(ids(ranker.reRankSearchResults(rows, query))[0]).toBe('right');
});

it('merges near-identical uploads but retains live and alternate edits', () => {
  const r = ranker.reRankSearchResults(result([
    track({ id: 'a', title: 'Ocean' }),
    track({ id: 'b', title: 'Ocean (Official Audio)', duration_secs: 181 }),
    track({ id: 'c', title: 'Ocean (Live)' }),
    track({ id: 'd', title: 'Ocean', duration_secs: 240 })
  ]), 'ocean');
  expect(r.tracks).toHaveLength(3);
  expect(ids(r)).toEqual(expect.arrayContaining(['c', 'd']));
});
