import { accountId, accountKey, accountRevision } from './accountScope';
import { supabase } from './supabaseClient';
import { loadJSON } from './storage';

type Table = 'liked_tracks' | 'playlists' | 'play_history' | 'user_state';
type Entry = { table: Table; id: string; data: Record<string, unknown> | null };
type Pending = Record<string, Entry>;
const key = () => accountKey('rmusic_pending_v1');
let revision = -1;
let pending: Pending = {};
let timer: ReturnType<typeof setTimeout> | undefined;
let writing: Promise<void> | undefined;
let version = 0;

function init() {
  if (revision === accountRevision()) return;
  revision = accountRevision();
  clearTimeout(timer);
  writing = undefined;
  pending = loadJSON<Pending>(key()) ?? {};
  version++;
}

function persist() {
  try {
    if (Object.keys(pending).length) localStorage.setItem(key(), JSON.stringify(pending));
    else localStorage.removeItem(key());
  } catch (e) {
    console.warn('Gagal menyimpan antrean sinkronisasi', e);
  }
}

export function pendingVersion() { init(); return version; }
export function hasPending() { init(); return Object.keys(pending).length > 0; }

export function enqueue(table: Table, id: string, data: Entry['data']) {
  if (!accountId()) return;
  init();
  const k = table + ':' + id;
  if (table === 'user_state' || (table === 'playlists' && data)) data = { ...pending[k]?.data, ...data };
  pending[k] = { table, id, data: JSON.parse(JSON.stringify(data)) };
  version++;
  persist();
  clearTimeout(timer);
  const scope = revision;
  timer = setTimeout(() => {
    if (scope === accountRevision()) {
      void drain().catch(e => console.warn('Sinkronisasi tertunda', e));
    }
  }, table === 'user_state' ? 2000 : 100);
}

async function send(user_id: string, username: string, { table, id, data }: Entry) {
  const column = table === 'playlists' ? 'id' : 'video_id';
  if (!data) return supabase.from(table).delete().eq('user_id', user_id).eq(column, id);
  if (table === 'user_state') {
    return supabase.from(table).upsert({ ...data, user_id, username }, { onConflict: 'user_id' });
  }
  // New playlists include created_at. Edits must not recreate deleted rows
  // or overwrite unrelated fields changed on a second device.
  if (table === 'playlists' && !('created_at' in data)) {
    return supabase.from(table).update(data).eq('user_id', user_id).eq('id', id);
  }
  if (table === 'play_history') {
    const latest = await supabase.from(table).select('played_at')
      .eq('user_id', user_id).eq(column, id).maybeSingle();
    if (latest.error || Date.parse(latest.data?.played_at) >= Date.parse(String(data.played_at))) return latest;
  }
  return supabase.from(table).upsert({ ...data, user_id, [column]: id }, { onConflict: 'user_id,' + column });
}

export function drain(): Promise<void> {
  init();
  if (writing) return writing;
  const scope = revision;
  const owner = accountId();
  if (!owner || !hasPending()) return Promise.resolve();
  clearTimeout(timer);
  writing = (async () => {
    const { data, error } = await supabase.auth.getSession();
    const user = data.session?.user;
    if (error || user?.id !== owner) throw new Error('Sesi cloud berubah.');
    const username = user.user_metadata?.username || user.email?.split('@')[0] || 'user';
    while (scope === accountRevision()) {
      const id = Object.keys(pending)[0];
      if (!id) return;
      const entry = pending[id];
      const result = await send(owner, username, entry);
      if (result.error) throw new Error(result.error.message);
      if (scope !== accountRevision()) break;
      if (pending[id] === entry) {
        delete pending[id];
        persist();
      }
    }
    throw new Error('Akun berubah saat sinkronisasi.');
  })().finally(() => { if (scope === revision) writing = undefined; });
  return writing;
}
