import { accountKey } from './accountScope';
import { loadJSON, loadString, saveJSON } from './storage';
import { readEq, writeEq } from './equalizer';

const audioKeys = ['preset', 'bands', 'bass', 'mid', 'treble', 'preamp', 'enabled', 'auto_headroom', 'crossfeed', 'balance'].map(k => 'rmusic_eq_' + k);
const profileKey = 'rmusic_output_eq_v1';
const deviceKeys = [...audioKeys, profileKey, 'rmusic_eq_custom_presets', 'rmusic_eq_norm',
  'rmusic_crossfade', 'rmusic_speed', 'rmusic_zen_scale', 'rmusic_display_name', 'rmusic_lyrics_translate_enabled', 'rmusic_lyrics_translate_lang',
  'rmusic_lyrics_romanize_enabled', 'rmusic_lyrics_offset_v1'];
const userKeys = ['rmusic_local_library', 'rmusic_listening_v1', 'rmusic_taste_profile', 'rmusic_recent_searches'];
type RecordSet = Record<string, string>;

function collect(keys: string[], scoped = false) {
  const result: RecordSet = {};
  for (const k of keys) {
    const value = loadString(scoped ? accountKey(k) : k);
    if (value !== null) result[k] = value;
  }
  return result;
}

export function deviceProfiles() {
  const raw = loadJSON<[string, RecordSet][]>(profileKey);
  return new Map(Array.isArray(raw) ? raw.filter(p => Array.isArray(p) && typeof p[0] === 'string' && !!p[1]) : []);
}
export function setProfile(name: string, remove = false) {
  const profiles = deviceProfiles();
  if (remove) profiles.delete(name);
  else profiles.set(name, collect(audioKeys));
  return saveJSON(profileKey, [...profiles]);
}

export async function applyProfile(name: string) {
  const values = deviceProfiles().get(name);
  if (!values) return;
  const { activePreset, ...eq } = readEq(k => typeof values[k] === 'string' ? values[k] : null);
  await writeEq(eq);
  for (const key of audioKeys) {
    if (typeof values[key] === 'string') localStorage.setItem(key, values[key]);
    else localStorage.removeItem(key);
  }
  return (eq.eqEnabled && (eq.preamp !== 0 || eq.bands.some(v => v !== 0))) || !!eq.crossfeed || !!eq.balance;
}

export function packBackup(json: string) {
  return JSON.stringify({ ...JSON.parse(json), rmusicPreferences: {
    version: 1, device: collect(deviceKeys), user: collect(userKeys, true)
  } });
}

// Stage allowlisted keys only. Never restore auth, cloud jobs or another account's keys.
export function prepareRestore(text: string) {
  const { rmusicPreferences: prefs, ...native } = JSON.parse(text);
  const entries = new Map<string, string>();
  if (prefs !== undefined) {
    if (prefs?.version !== 1) throw Error('Unknown backup version');
    for (const [keys, source, scoped] of [[deviceKeys, prefs.device, false], [userKeys, prefs.user, true]] as const) {
      for (const k of keys) {
        const v = source?.[k];
        if (v === undefined) continue;
        if (typeof v !== 'string') throw Error('Invalid preference');
        if (scoped) {
          const obj = JSON.parse(v);
          if (!obj || typeof obj !== 'object') throw Error('Invalid profile');
          if (k === 'rmusic_local_library' && (!Array.isArray(obj.playlists) ||
            !obj.playlists.every((p: any) => p && typeof p.name === 'string' && Array.isArray(p.tracks)) ||
            !Array.isArray(obj.liked_tracks) || !Array.isArray(obj.recently_played))) throw Error('Invalid library');
          if (k === 'rmusic_recent_searches' && (!Array.isArray(obj) || !obj.every(q => typeof q === 'string'))) throw Error('Invalid searches');
          if (k === 'rmusic_taste_profile' && (!obj.tracks || !obj.artists)) throw Error('Invalid taste data');
        }
        entries.set(scoped ? accountKey(k) : k, v);
      }
    }
  }
  return { native: JSON.stringify(native), entries };
}

export async function restoreBackup(text: string, restoreNative: (s: string) => Promise<unknown>) {
  const { native, entries } = prepareRestore(text);
  const previous = new Map<string, string | null>();
  try {
    for (const [key, value] of entries) {
      previous.set(key, localStorage.getItem(key));
      localStorage.setItem(key, value);
    }
    await restoreNative(native);
  } catch (err) {
    for (const [key, value] of [...previous].reverse()) {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, value);
    }
    throw err;
  }
}
