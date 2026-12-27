// Auto-update check, Mihon-style: poll the GitHub release's latest.json on
// startup (throttled to once/day). Desktop installs in-place via the Tauri
// updater plugin; Android has no updater plugin, so it opens the APK asset
// in the browser and Android's own installer takes it from there.
import { check } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';
import { invoke } from '@tauri-apps/api/core';

const LATEST_URL = 'https://github.com/rerektz/player/releases/latest/download/latest.json';
const GH_API_URL = 'https://api.github.com/repos/rerektz/player/releases/latest';
const CHECK_KEY = 'rmusic_update_check_at';
const CHECK_INTERVAL_MS = 6 * 60 * 60 * 1000;

export interface UpdateInfo {
  version: string;
  notes: string;
  /** True when installation already started automatically (desktop). */
  auto: boolean;
  apply: () => Promise<void>;
  close: () => Promise<void>;
}

function isNewer(remote: string, current: string): boolean {
  const clean = (v: string) => v.trim().replace(/^v/i, '').split('.').map((n) => parseInt(n, 10) || 0);
  const a = clean(remote);
  const b = clean(current);
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] ?? 0) > (b[i] ?? 0)) return true;
    if ((a[i] ?? 0) < (b[i] ?? 0)) return false;
  }
  return false;
}

async function fetchAndroidRelease(): Promise<{ version: string; notes: string; url: string } | null> {
  // 1. Try latest.json first (preferred).
  try {
    const res = await fetch(LATEST_URL, { signal: AbortSignal.timeout(12000) });
    if (res.ok) {
      const data = await res.json();
      const version = String(data.version || '').replace(/^v/i, '');
      const url = String(data.android?.url || '');
      if (version && url) return { version, notes: String(data.notes || ''), url };
    }
  } catch { /* fall through to GitHub Releases API */ }

  // 2. Fallback: GitHub Releases API (works even if a release omitted latest.json).
  const res = await fetch(GH_API_URL, {
    headers: { Accept: 'application/vnd.github+json' },
    signal: AbortSignal.timeout(12000),
  });
  if (!res.ok) return null;
  const rel = await res.json();
  const version = String(rel.tag_name || '').replace(/^v/i, '');
  const apk = Array.isArray(rel.assets)
    ? rel.assets.find((a: any) => typeof a?.name === 'string' && a.name.toLowerCase().endsWith('.apk'))
    : null;
  const url = String(apk?.browser_download_url || rel.html_url || '');
  return version && url ? { version, notes: String(rel.body || ''), url } : null;
}

export async function checkForUpdates(manual = false): Promise<UpdateInfo | null> {
  try {
    const last = Number(localStorage.getItem(CHECK_KEY) || 0);
    if (!manual && Date.now() - last < CHECK_INTERVAL_MS) return null;
  } catch { /* storage unavailable: still check */ }

  try {
    if (/Android/i.test(navigator.userAgent)) {
      const remote = await fetchAndroidRelease();
      // Only throttle after a successful check so transient errors retry next launch.
      try { localStorage.setItem(CHECK_KEY, String(Date.now())); } catch {}
      if (!remote || !isNewer(remote.version, await getVersion())) return null;
      return {
        version: remote.version,
        notes: remote.notes,
        auto: false,
        apply: async () => { await invoke('open_external_url', { url: remote.url }); },
        close: async () => {},
      };
    }

    const update = await check({ timeout: 15000 });
    try { localStorage.setItem(CHECK_KEY, String(Date.now())); } catch {}
    if (!update) return null;
    const info: UpdateInfo = {
      version: update.version,
      notes: update.body || '',
      auto: true,
      apply: async () => {
        await update.downloadAndInstall();
        await relaunch();
      },
      close: async () => { await update.close(); },
    };
    // Desktop: install immediately (quiet NSIS + auto-restart in the plugin);
    // fall back to the manual button if the download/install fails.
    update.downloadAndInstall()
      .then(() => relaunch().catch(() => {}))
      .catch(() => { info.auto = false; });
    return info;
  } catch {
    return null;
  }
}
