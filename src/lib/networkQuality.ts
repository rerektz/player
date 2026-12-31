// Per-network streaming quality ceiling (Wi-Fi vs cellular), resolved in the
// WebView so Android's Network Information API drives the switch automatically.
import { invoke } from '@tauri-apps/api/core';

export interface ConnectionInfo {
  type?: string;
  effectiveType?: string;
  saveData?: boolean;
  downlink?: number;
  rtt?: number;
}
function connection(): ConnectionInfo {
  return typeof navigator === 'undefined' ? {} : (navigator as Navigator & { connection?: ConnectionInfo }).connection ?? {};
}

export function constrainedNetwork(c = connection()) {
  return !!c.saveData || c.type === 'cellular' || ['slow-2g','2g','3g'].includes(c.effectiveType ?? '')
    || (!!c.downlink && c.downlink < 1);
}

export function isCellularNetwork(): boolean {
  return connection().type === 'cellular';
}

export function resolveStreamingQuality(wifi: string, mobile: string, c = connection()): string {
  const selected = c.type === 'cellular' || (!c.type && constrainedNetwork(c)) ? mobile : wifi;
  if (c.saveData || c.effectiveType === 'slow-2g' || c.effectiveType === '2g' ||
      (c.downlink && c.downlink < 0.35)) return 'saver';
  if (selected === 'high' && (c.effectiveType === '3g' || (c.rtt ?? 0) >= 650 ||
      (c.downlink && c.downlink < 1))) return 'medium';
  return selected;
}

// Applies the currently active quality ceiling to the Rust player.
export async function applyNetworkQuality(wifi: string, mobile: string, prefetch: boolean, offlineOnly: boolean) {
  await invoke('sync_player_settings', {
    audioQuality: resolveStreamingQuality(wifi, mobile),
    offlineOnly,
    autoPrefetch: prefetch && !offlineOnly && !constrainedNetwork()
  });
}
