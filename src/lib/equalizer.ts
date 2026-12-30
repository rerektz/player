import { invoke } from '@tauri-apps/api/core';

export const presets = [
    { id: 'flat', name: 'Flat', desc: 'Neutral EQ and 0 dB preamp', bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
    { id: 'instrument_clarity', name: 'Instrument Clarity', desc: 'Cuts 250Hz mud & lifts 2–16kHz string pluck, attack & micro-detail', bands: [0.5, 1, -0.5, -1.5, 0.5, 1, 2.5, 4, 3.5, 3] },
    { id: 'vocal', name: 'Vocal Clarity', desc: 'Focused midrange & crisp presence', bands: [-1, -0.5, 0, 0.5, 1.5, 2.5, 3, 2, 1, 0.5] },
    { id: 'harman_iem', name: 'Harman IEM', desc: 'Clean sub-bass & clear upper-mid target', bands: [3.5, 2.5, 0.5, -1, 0, 0.5, 2, 3, 1.5, 0.5] },
    { id: 'harman_oe', name: 'Harman Over-Ear', desc: 'Balanced studio headphone curve', bands: [4, 3, 1, -0.5, 0, 0.5, 1.5, 2.5, 1, 0] },
    { id: 'sub_bass', name: 'Sub-Bass Tight', desc: 'Deep 31-62Hz punch with zero mud', bands: [5.5, 4, 1.5, -0.5, 0, 0, 0.5, 1, 1.5, 1] },
    { id: 'warm', name: 'Warm Analog', desc: 'Full low-mids & relaxed top end', bands: [2.5, 2, 1.5, 1, 0.5, 0, -0.5, -1, -1.5, -2] },
    { id: 'acoustic', name: 'Acoustic', desc: 'Natural timbre & airy detail', bands: [1.5, 1, 0.5, 0, 0.5, 1, 1.5, 2.5, 2, 1.5] },
    { id: 'rock_stage', name: 'Rock', desc: 'Kick and guitar presence with controlled low mids', bands: [1, 2.5, 2, -1, -0.5, 0.5, 2, 1.5, 0.5, 0] },
    { id: 'dance', name: 'Electronic', desc: 'Deep bass with a light lift in the highs', bands: [4, 3, 1, -1, -1, 0, 0.5, 1, 2, 1.5] },
    { id: 'soft', name: 'Soft Treble', desc: 'Tames sharp consonants and bright cymbals', bands: [0, 0, 0, 0, 0, 0, -0.5, -1.5, -3, -2] },
    { id: 'night', name: 'Night', desc: 'Reduced sub rumble & soft peaks', bands: [-3, -2, -0.5, 0.5, 1, 1, 0.5, -1, -2, -3] }
  ] as const;

export type CustomPreset = { name: string; bands: number[]; preamp: number };

function bounded(value: unknown, low = -12, high = 12) {
  const n = typeof value === 'string' || typeof value === 'number' ? Number(value) : 0;
  return Number.isFinite(n) ? Math.max(low, Math.min(high, n)) : 0;
}

function parse(raw: string | null) {
  try { return raw ? JSON.parse(raw) : null; } catch { return null; }
}

function validBands(value: unknown): value is number[] {
  return Array.isArray(value) && value.length === 10 && value.every(Number.isFinite);
}

export function customFromStorage(raw: string | null): CustomPreset[] {
  const values = parse(raw);
  if (!Array.isArray(values)) return [];
  return values.filter(p => typeof p?.name === 'string' && p.name.trim() && validBands(p.bands))
    .map(p => ({ name: p.name.trim(), bands: p.bands.map((v: number) => bounded(v)), preamp: bounded(p.preamp) }));
}

export function presetValues(p: { bands: readonly number[]; preamp?: number }) {
  return { bands: [...p.bands], preamp: bounded(p.preamp) };
}

export function readEq(get: (key: string) => string | null) {
  const legacy: Record<string, string> = {
    normal: 'flat', bass: 'sub_bass', electronic: 'harman_iem', rock: 'harman_oe', instrumental: 'acoustic'
  };
  const saved = get('rmusic_eq_preset') || 'flat';
  const preset = presets.find(p => p.id === (legacy[saved] || saved)) ?? presets[0];
  const raw = parse(get('rmusic_eq_bands'));
  const bands = validBands(raw) ? raw.map(v => bounded(v)) : [...preset.bands];
  const preamp = bounded(get('rmusic_eq_preamp'));
  const custom = customFromStorage(get('rmusic_eq_custom_presets')).find(p =>
    saved === 'custom/' + p.name && p.preamp === preamp && p.bands.every((v, i) => v === bands[i]));
  const matches = preamp === 0 && preset.bands.every((v, i) => v === bands[i]);
  return {
    activePreset: custom ? saved : matches ? preset.id : 'custom',
    bands, preamp,
    eqEnabled: get('rmusic_eq_enabled') !== 'false',
    autoHeadroom: get('rmusic_eq_auto_headroom') !== 'false',
    crossfeed: bounded(get('rmusic_eq_crossfeed'), 0, 1),
    balance: bounded(get('rmusic_eq_balance'), -1, 1),
    bass: bounded(get('rmusic_eq_bass')),
    mid: bounded(get('rmusic_eq_mid')),
    treble: bounded(get('rmusic_eq_treble'))
  };
}

type EqPayload = Omit<ReturnType<typeof readEq>, 'activePreset'>;

// Keep at most one IPC call in flight and one pending slider position.
export function eqWriter(send: (payload: EqPayload) => Promise<unknown>) {
  let pending: EqPayload | undefined;
  let running = false;
  return async (value: EqPayload) => {
    pending = { ...value, bands: [...value.bands] };
    if (running) return;
    running = true;
    try {
      while (pending) {
        const next = pending;
        pending = undefined;
        try { await send(next); } catch (error) { if (!pending) throw error; }
      }
    } finally {
      running = false;
    }
  };
}

export const writeEq = eqWriter(value => invoke('set_equalizer', value));
