// Desktop uses signed Tauri updates first. External downloads require a user action.
import { macPlatform } from './desktopInput';
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';
import { invoke } from '@tauri-apps/api/core';

const RELEASE_URL = 'https://github.com/rerektz/player/releases/latest';
const LATEST_URL = RELEASE_URL + '/download/latest.json';
const GH_API_URL = 'https://api.github.com/repos/rerektz/player/releases/latest';
const CHECK_KEY = 'rmusic_update_check_at';
const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;

export interface UpdateInfo {
  version: string;
  notes: string;
  signed: boolean;
  installed?: () => boolean;
  apply: () => Promise<void>;
  close: () => Promise<void>;
}

export function isNewerVersion(remote: string, current: string): boolean {
  const clean = (v: string) => v.trim().replace(/^v/i, '').split('.').map((n) => parseInt(n, 10) || 0);
  const a = clean(remote);
  const b = clean(current);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] ?? 0) > (b[i] ?? 0)) return true;
    if ((a[i] ?? 0) < (b[i] ?? 0)) return false;
  }
  return false;
}

type Platform = 'android' | 'windows' | 'macos' | 'other';

function platform(): Platform {
  if (/Android/i.test(navigator.userAgent)) return 'android';
  if (/^Win/i.test(navigator.platform)) return 'windows';
  if (macPlatform(navigator.platform, navigator.maxTouchPoints || 0)) return 'macos';
  return 'other';
}

function assetUrl(value: unknown, os: Platform) {
  // The WebView cannot reliably distinguish Intel from Apple Silicon.
  if (os === 'macos' || os === 'other') return RELEASE_URL;
  if (typeof value !== 'string' || !value.toLowerCase().endsWith(os === 'android' ? '.apk' : '.exe')) return;
  if (/^https:\/\/github\.com\/rerektz\/player\/releases\/(?:latest\/download|download\/[\w.-]+)\/[\w.%-]+$/i.test(value)) return value;
}

async function fetchReleaseAsset(os: Platform) {
  try {
    const res = await fetch(LATEST_URL, { signal: AbortSignal.timeout(12000) });
    if (res.ok) {
      const data = await res.json();
      const version = String(data.version || '').replace(/^v/i, '');
      const url = assetUrl(data[os]?.url, os);
      const macAvailable = data.platforms?.['darwin-aarch64'] || data.platforms?.['darwin-x86_64'];
      if (version && url && (os !== 'macos' || macAvailable)) {
        return { version, notes: String(data.notes || ''), url };
      }
    }
  } catch { /* Some releases have no latest.json. */ }

  const res = await fetch(GH_API_URL, {
    headers: { Accept: 'application/vnd.github+json' },
    signal: AbortSignal.timeout(12000),
  });
  if (!res.ok) throw new Error('Release check failed');
  const rel = await res.json();
  const version = String(rel.tag_name || '').replace(/^v/i, '');
  if (!version) throw new Error('Missing release version');
  const extensions = { windows: '.exe', android: '.apk', macos: '.dmg', other: '.AppImage' };
  const asset = Array.isArray(rel.assets) && rel.assets.find((a: { name?: string }) =>
    typeof a?.name === 'string' && a.name.toLowerCase().endsWith(extensions[os].toLowerCase()));
  return { version, notes: String(rel.body || ''), url: asset && assetUrl(asset.browser_download_url, os) };
}

function recordCheck() {
  try { localStorage.setItem(CHECK_KEY, String(Date.now())); } catch { /* Storage unavailable. */ }
}

export async function checkForUpdates(manual = false): Promise<UpdateInfo | null> {
  try {
    const last = Number(localStorage.getItem(CHECK_KEY) || 0);
    const elapsed = Date.now() - last;
    if (!manual && last > 0 && elapsed >= 0 && elapsed < CHECK_INTERVAL_MS) return null;
  } catch { /* storage unavailable: still check */ }

  const os = platform();
  if (os !== 'android') {
    try {
      const update = await check({ timeout: 12000 });
      if (!update) {
        recordCheck();
        return null;
      }
      let installed = false;
      return {
        version: update.version,
        notes: update.body || '',
        signed: true,
        installed: () => installed,
        apply: async () => {
          if (!installed) {
            await update.downloadAndInstall();
            installed = true;
            recordCheck();
          }
          await relaunch();
        },
        close: () => update.close(),
      };
    } catch { /* Check the repository for a manual download. */ }
  }

  const remote = await fetchReleaseAsset(os);
  if (!isNewerVersion(remote.version, await getVersion())) {
    recordCheck();
    return null;
  }
  if (!remote.url) throw new Error('No compatible release asset');
  recordCheck();
  return {
    version: remote.version,
    notes: remote.notes,
    signed: false,
    apply: async () => {
      if (os === 'android') {
        const bridge = (window as any).AndroidMediaBridge;
        if (typeof bridge?.openBrowser === 'function') bridge.openBrowser(remote.url);
        else window.open(remote.url, '_blank', 'noopener,noreferrer');
      } else {
        await invoke('open_external_url', { url: remote.url });
      }
    },
    close: async () => {},
  };
}
