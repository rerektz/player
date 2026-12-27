import type { AlbumInfo, ArtistInfo, TrackInfo } from '../types';
import { library, type LocalPlaylist } from '../library';
import { accountId, accountKey, accountRevision, selectAccount } from './accountScope';
import { drain, enqueue, hasPending, pendingVersion } from './cloudOutbox';
import { loadString, removeKey, saveString } from './storage';
import { emailToUsername, normalizeUsername, supabase, usernameToEmail } from './supabaseClient';

export interface CloudAccountInfo {
  loggedIn: boolean;
  userId: string | null;
  username: string | null;
  lastSyncedAt?: number | null;
}

export interface CloudSyncSummary {
  likedCount: number;
  playlistCount: number;
  historyCount: number;
  userState?: CloudUserStatePayload | null;
}

export interface CloudUserStatePayload {
  settings?: unknown;
  saved_albums?: AlbumInfo[];
  saved_artists?: ArtistInfo[];
  taste_profile?: unknown;
  last_session?: unknown;
}

const DIRTY_KEY = 'rmusic_cloud_dirty';
const LAST_SYNC_KEY = 'rmusic_cloud_last_sync';

let active: { scope: number; promise: Promise<CloudSyncSummary> } | undefined;

export function getLastCloudSyncAt(): number | null {
  const raw = loadString(accountKey(LAST_SYNC_KEY));
  if (!raw) return null;
  const n = Number(raw);
  return Number.isFinite(n) && n > 0 ? n : null;
}

export function translateAuthError(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err || '');
  const lower = msg.toLowerCase();
  if (lower.includes('invalid login credentials')) {
    return 'Username atau password salah.';
  }
  if (lower.includes('user already registered') || lower.includes('already been registered')) {
    return 'Username sudah terdaftar. Silakan masuk atau pilih username lain.';
  }
  if (lower.includes('email not confirmed')) {
    return 'Akun butuh konfirmasi email. Matikan "Confirm email" di Supabase Dashboard -> Authentication -> Providers -> Email.';
  }
  if (lower.includes('signups not allowed')) {
    return 'Pendaftaran baru dinonaktifkan oleh pemilik server. Hubungi admin untuk dibuatkan akun.';
  }
  if (lower.includes('password should be at least')) {
    return 'Password minimal 6 karakter.';
  }
  if (lower.includes('network') || lower.includes('fetch')) {
    return 'Tidak bisa terhubung ke Supabase. Periksa koneksi internet.';
  }
  return msg || 'Terjadi kesalahan autentikasi.';
}

export async function getCloudAccount(): Promise<CloudAccountInfo> {
  try {
    const { data, error } = await supabase.auth.getSession();
    if (error || !data.session?.user) {
      return { loggedIn: false, userId: null, username: null, lastSyncedAt: getLastCloudSyncAt() };
    }
    const user = data.session.user;
    const username =
      (user.user_metadata?.username as string | undefined) || emailToUsername(user.email);
    return {
      loggedIn: true,
      userId: user.id,
      username: username || 'user',
      lastSyncedAt: getLastCloudSyncAt(),
    };
  } catch {
    return { loggedIn: false, userId: null, username: null, lastSyncedAt: getLastCloudSyncAt() };
  }
}

export async function signInWithUsername(
  username: string,
  password: string
): Promise<CloudAccountInfo> {
  const cleanUser = normalizeUsername(username);
  if (!password || password.length < 6) {
    throw new Error('Password minimal 6 karakter.');
  }
  const { data, error } = await supabase.auth.signInWithPassword({
    email: usernameToEmail(cleanUser),
    password,
  });
  if (error) {
    throw new Error(translateAuthError(error));
  }
  const user = data.user;
  selectAccount(user.id);
  return {
    loggedIn: true,
    userId: user.id,
    username: (user.user_metadata?.username as string | undefined) || cleanUser,
    lastSyncedAt: getLastCloudSyncAt(),
  };
}

export async function signUpWithUsername(
  username: string,
  password: string
): Promise<CloudAccountInfo> {
  const cleanUser = normalizeUsername(username);
  if (!password || password.length < 6) {
    throw new Error('Password minimal 6 karakter.');
  }
  const { data, error } = await supabase.auth.signUp({
    email: usernameToEmail(cleanUser),
    password,
    options: {
      data: { username: cleanUser },
    },
  });
  if (error) {
    throw new Error(translateAuthError(error));
  }
  if (!data.session || !data.user) {
    throw new Error(
      'Akun dibuat tetapi belum aktif. Matikan "Confirm email" di Supabase Dashboard -> Authentication -> Providers -> Email.'
    );
  }
  selectAccount(data.user.id);
  return {
    loggedIn: true,
    userId: data.user.id,
    username: cleanUser,
    lastSyncedAt: getLastCloudSyncAt(),
  };
}

export async function signOutCloud(): Promise<void> {
  const { error } = await supabase.auth.signOut({ scope: 'local' });
  if (error) throw new Error(translateAuthError(error));
  selectAccount(null);
}

export function onCloudAuthChange(cb: (account: CloudAccountInfo) => void): () => void {
  const { data } = supabase.auth.onAuthStateChange((_event, session) => {
    selectAccount(session?.user?.id ?? null);
    if (!session?.user) {
      cb({ loggedIn: false, userId: null, username: null, lastSyncedAt: getLastCloudSyncAt() });
      return;
    }
    const username =
      (session.user.user_metadata?.username as string | undefined) ||
      emailToUsername(session.user.email);
    cb({
      loggedIn: true,
      userId: session.user.id,
      username: username || 'user',
      lastSyncedAt: getLastCloudSyncAt(),
    });
  });
  return () => data.subscription.unsubscribe();
}

async function fetchRows(table: 'liked_tracks' | 'playlists', order: string) {
  const owner = accountId();
  const rows = [];
  const page = 500;
  for (;;) {
    const { data, error } = await supabase.from(table).select('*').eq('user_id', owner)
      .order(order, { ascending: false }).order(table === 'playlists' ? 'id' : 'video_id')
      .range(rows.length, rows.length + page - 1);
    if (error) throw new Error(error.message);
    rows.push(...data);
    if (data.length < page) return rows;
  }
}

async function synchronize(owner: string, scope: number): Promise<CloudSyncSummary> {
  const assertCurrent = () => {
    if (scope !== accountRevision()) throw new Error('Akun berubah saat sinkronisasi.');
  };
  const { data, error } = await supabase.auth.getSession();
  if (error || data.session?.user.id !== owner) throw new Error('Sesi cloud berubah.');
  for (let attempt = 0; attempt < 3; attempt++) {
    assertCurrent();
    await drain();
    assertCurrent();
    const version = pendingVersion();
    const [likes, playlists, history, state] = await Promise.all([
      fetchRows('liked_tracks', 'liked_at'),
      fetchRows('playlists', 'updated_at'),
      supabase.from('play_history').select('track_data, played_at').eq('user_id', owner)
        .order('played_at', { ascending: false }).limit(50),
      supabase.from('user_state').select('settings, saved_albums, saved_artists, taste_profile, last_session')
        .eq('user_id', owner).maybeSingle(),
    ]);
    assertCurrent();
    if (history.error || state.error) throw new Error(history.error?.message || state.error?.message);
    // An edit while the snapshot was in flight must survive this refresh.
    if (version !== pendingVersion() || hasPending()) continue;
    const userState = state.data as CloudUserStatePayload | null;
    const tracks = (rows: { track_data: TrackInfo }[]) =>
      rows.map(row => row.track_data).filter(t => t?.id);
    const merged = library.applyCloudSnapshot({
      liked_tracks: tracks(likes),
      playlists: playlists.map(p => ({
        id: p.id, name: p.name, description: p.description ?? undefined,
        created_at: Number(p.created_at) || Date.now(),
        tracks: Array.isArray(p.tracks_data) ? p.tracks_data : []
      })),
      recently_played: tracks(history.data ?? []),
      saved_albums: Array.isArray(userState?.saved_albums) ? userState.saved_albums : undefined,
      saved_artists: Array.isArray(userState?.saved_artists) ? userState.saved_artists : undefined,
    });
    removeKey(accountKey(DIRTY_KEY));
    saveString(accountKey(LAST_SYNC_KEY), String(Date.now()));
    return { likedCount: merged.liked_tracks.length, playlistCount: merged.playlists.length - 1,
      historyCount: merged.recently_played.length, userState };
  }
  throw new Error('Koleksi berubah saat sinkronisasi. Coba lagi.');
}

export async function syncCloudLibrary(onPull?: (state: CloudUserStatePayload) => void) {
  const owner = accountId();
  if (!owner) return null;
  const scope = accountRevision();
  if (active?.scope !== scope) {
    const dirty = accountKey(DIRTY_KEY);
    const promise = synchronize(owner, scope).catch(err => {
      saveString(dirty, '1');
      throw err;
    }).finally(() => { if (active?.scope === scope) active = undefined; });
    active = { scope, promise };
  }
  const result = await active.promise;
  if (scope !== accountRevision()) return null;
  if (result.userState) onPull?.(result.userState);
  return result;
}

export function syncLikeToCloud(track: TrackInfo, liked: boolean) {
  if (track?.id) enqueue('liked_tracks', track.id, liked ?
    { track_data: track, liked_at: new Date().toISOString() } : null);
}

export function syncPlaylistToCloud(p: LocalPlaylist, field?: 'name' | 'tracks') {
  if (!p?.id || p.id === 'favs') return;
  if (field) {
    const patch = field === 'name' ? { name: p.name } : { tracks_data: p.tracks };
    enqueue('playlists', p.id, { ...patch, updated_at: new Date().toISOString() });
    return;
  }
  enqueue('playlists', p.id, {
    name: p.name, description: p.description ?? null, tracks_data: p.tracks,
    created_at: p.created_at, updated_at: new Date().toISOString()
  });
}

export function deletePlaylistFromCloud(id: string) {
  if (id && id !== 'favs') enqueue('playlists', id, null);
}

export function syncHistoryToCloud(track: TrackInfo) {
  if (track?.id && !track.id.startsWith('local_')) enqueue('play_history', track.id,
    { track_data: track, played_at: new Date().toISOString() });
}

export function syncUserStateToCloud(partial: CloudUserStatePayload) {
  if (partial.settings && typeof partial.settings === 'object') {
    const { custom_download_dir, ...settings } = partial.settings as Record<string, unknown>;
    partial = { ...partial, settings };
  }
  enqueue('user_state', 'state', { ...partial, updated_at: new Date().toISOString() });
}

export async function flushCloudSyncIfDirty() {
  if (hasPending() || loadString(accountKey(DIRTY_KEY)) === '1') return syncCloudLibrary();
}
