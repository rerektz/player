import { describe, it, expect } from 'vitest';
import { readEq, eqWriter, presets, presetValues, customFromStorage } from './equalizer';

describe('equalizer', () => {
  it('keeps all factory presets independent of the previous preamp and sliders', () => {
    expect(new Set(presets.map(p => p.id)).size).toBe(12);
    for (const p of presets) {
      const state = presetValues(p);
      expect(state.bands).toHaveLength(10);
      expect(state.preamp).toBe(0);
      expect(state.bands.every(v => Math.abs(v) <= 12)).toBe(true);
      state.bands[0] = 99;
      expect(p.bands[0]).not.toBe(99);
    }
    expect(presetValues(presets[0]).bands).toEqual(Array(10).fill(0));
  });

  it('falls back to a known curve when stored data is damaged', () => {
    const data: Record<string, string> = {
      rmusic_eq_preset: 'bass', rmusic_eq_bands: '[null]', rmusic_eq_balance: '42',
      rmusic_eq_preamp: 'NaN', rmusic_eq_crossfeed: '-1'
    };
    expect(readEq(key => data[key] ?? null)).toMatchObject({
      activePreset: 'sub_bass', preamp: 0, balance: 1, crossfeed: 0,
      bands: presets.find(p => p.id === 'sub_bass')!.bands
    });
  });

  it('restores a named curve with its own preamp and rejects incomplete presets', () => {
    const p = { name: 'Mine', bands: Array(10).fill(2), preamp: -4 };
    const raw = JSON.stringify([p, { name: 'bad', bands: [] }, null]);
    expect(customFromStorage(raw)).toEqual([p]);
    const data: Record<string, string> = {
      rmusic_eq_preset: 'custom/Mine', rmusic_eq_custom_presets: raw,
      rmusic_eq_bands: JSON.stringify(p.bands), rmusic_eq_preamp: '-4'
    };
    expect(readEq(key => data[key] ?? null)).toMatchObject({ activePreset: 'custom/Mine', preamp: -4 });
  });

  it('sends the last slider position even when the first IPC fails', async () => {
    const sent: number[] = [];
    const write = eqWriter(async value => {
      sent.push(value.bands[0]);
      if (sent.length === 1) throw new Error('busy');
    });
    const value = readEq(() => null);
    const done = write(value);
    for (let i = 1; i <= 10; i++) {
      value.bands[0] = i;
      void write(value);
    }
    value.bands[0] = 11;
    await done;
    expect(sent).toEqual([0, 10]);
  });
});
