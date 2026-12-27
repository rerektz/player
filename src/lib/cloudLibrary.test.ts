import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { library } from '../library';
import type { TrackInfo } from '../types';
import { accountId, selectAccount } from './accountScope';
import { drain, hasPending } from './cloudOutbox';
import { syncCloudLibrary, signOutCloud, syncLikeToCloud, syncUserStateToCloud,
  getLastCloudSyncAt, deletePlaylistFromCloud, syncHistoryToCloud, syncPlaylistToCloud } from './cloudSync';

const db = vi.hoisted(() => ({
  from: vi.fn(), auth: { getSession: vi.fn(), signOut: vi.fn() }
}));
vi.mock('./supabaseClient', () => ({ supabase: db }));

const track = (id: string) => ({ id, title: id, artist: 'Test' } as TrackInfo);
const write = vi.fn();
const remove = vi.fn();
const update = vi.fn();
const rows: Record<string, unknown[]> = {};
const store = new Map<string, string>();

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  store.clear();
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
    removeItem: (key: string) => store.delete(key)
  });
  selectAccount('A');
  for (const table of ['liked_tracks', 'playlists', 'play_history', 'user_state']) rows[table] = [];
  db.auth.getSession.mockImplementation(async () => ({ data: { session: { user: { id: accountId() } } } }));
  write.mockResolvedValue({ error: null });
  remove.mockReturnValue({ error: null });
  db.from.mockImplementation((table: string) => ({
    select() { return this; }, order() { return this; }, eq() { return this; },
    limit() { return { data: rows[table] }; },
    range() { return { data: rows[table] }; },
    maybeSingle() { return { data: rows[table][0] ?? null }; },
    upsert: write,
    update(data: unknown) { update(data); return this; },
    delete: () => ({ eq: () => ({ eq: remove }) })
  }));
});
afterEach(() => {
  selectAccount(null);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe('account isolation and reconciliation', () => {
  it('preserves legacy guest data without uploading it to either account', async () => {
    selectAccount(null);
    library.toggleLike(track('guest'));
    selectAccount('A');
    library.toggleLike(track('private'));
    syncLikeToCloud(track('private'), true);
    selectAccount('B');
    await syncCloudLibrary();
    expect(library.get().liked_tracks).toEqual([]);
    expect(write).not.toHaveBeenCalled();
    selectAccount(null);
    expect(library.isLiked('guest')).toBe(true);
    selectAccount('A');
    await drain();
    expect(write).toHaveBeenCalledWith(expect.objectContaining({ user_id: 'A', video_id: 'private' }), expect.anything());
  });

  it('accepts remote deletions, renames, track order and distinct playlists sharing a name', async () => {
    library.toggleLike(track('removed'));
    const list = library.createPlaylist('Old');
    rows.playlists = [list.id, 'another'].map(id => ({
      id, name: 'Rock', tracks_data: [track('b'), track('a')]
    }));
    library.recordRecentlyPlayed(track('older'));
    rows.play_history = ['latest', 'older'].map(id => ({ track_data: track(id) }));
    await syncCloudLibrary();
    const data = library.get();
    expect(data.liked_tracks).toEqual([]);
    expect(data.playlists.map(p => p.id)).toEqual(['favs', list.id, 'another']);
    expect(data.playlists[1].name).toBe('Rock');
    expect(data.playlists[1].tracks.map(t => t.id)).toEqual(['b', 'a']);
    expect(data.recently_played.map(t => t.id)).toEqual(['latest', 'older']);
    expect(write).not.toHaveBeenCalled();
  });

  it('sends only edited playlist fields and merges offline edits with a queued create', async () => {
    const playlist = library.createPlaylist('First');
    syncPlaylistToCloud(playlist);
    syncPlaylistToCloud({ ...playlist, name: 'New' }, 'name');
    await drain();
    expect(write).toHaveBeenCalledWith(expect.objectContaining({ name: 'New', tracks_data: [] }), expect.anything());
    syncPlaylistToCloud({ ...playlist, tracks: [track('b')] }, 'tracks');
    await drain();
    expect(update.mock.calls[0][0]).not.toHaveProperty('name');
    expect(update.mock.calls[0][0].tracks_data[0].id).toBe('b');
  });

  it('keeps an offline unlike and playlist deletion until acknowledged', async () => {
    syncLikeToCloud(track('x'), false);
    deletePlaylistFromCloud('p');
    remove.mockReturnValueOnce({ error: { message: 'offline' } });
    await expect(syncCloudLibrary()).rejects.toThrow('offline');
    expect(getLastCloudSyncAt()).toBeNull();
    expect(hasPending()).toBe(true);
    await syncCloudLibrary();
    expect(remove).toHaveBeenCalledWith('video_id', 'x');
    expect(remove).toHaveBeenCalledWith('id', 'p');
    expect(hasPending()).toBe(false);
    expect(getLastCloudSyncAt()).toBeGreaterThan(0);
  });

  it('does not mark failed uploads as synchronized', async () => {
    syncUserStateToCloud({ settings: { volume: 1 } });
    write.mockResolvedValueOnce({ error: { message: 'failed' } });
    await expect(syncCloudLibrary()).rejects.toThrow('failed');
    expect(getLastCloudSyncAt()).toBeNull();
    expect(hasPending()).toBe(true);
  });

  it('rejects a pull overtaken by account switch', async () => {
    const old = syncCloudLibrary();
    selectAccount('B');
    library.toggleLike(track('B-only'));
    await expect(old).rejects.toThrow();
    expect(library.isLiked('B-only')).toBe(true);
  });

  it('keeps the logged-in profile on logout failure', async () => {
    db.auth.signOut.mockResolvedValueOnce({ error: new Error('offline') });
    await expect(signOutCloud()).rejects.toThrow('offline');
    expect(accountId()).toBe('A');
  });

  it('does not overwrite more recent history with an older offline play', async () => {
    rows.play_history = [{ played_at: new Date(Date.now() + 60000).toISOString() }];
    syncHistoryToCloud(track('song'));
    await drain();
    expect(write).not.toHaveBeenCalled();
  });
});
