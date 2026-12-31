import { expect, it, vi } from 'vitest';
import { applyNetworkQuality } from './networkQuality';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

it('keeps offline mode distinct from metered networks and the prefetch preference', async () => {
  try {
    vi.stubGlobal('navigator', { connection: { type: 'wifi' } });
    await applyNetworkQuality('high', 'medium', true, true);
    await applyNetworkQuality('high', 'medium', false, false);
    await applyNetworkQuality('high', 'medium', true, false);
    vi.stubGlobal('navigator', { connection: { type: 'cellular', saveData: true } });
    await applyNetworkQuality('high', 'medium', true, false);
    expect(invoke.mock.calls.map(([, settings]) => settings)).toEqual([
      { audioQuality: 'high', autoPrefetch: false, offlineOnly: true },
      { audioQuality: 'high', autoPrefetch: false, offlineOnly: false },
      { audioQuality: 'high', autoPrefetch: true, offlineOnly: false },
      { audioQuality: 'saver', autoPrefetch: false, offlineOnly: false }
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});
