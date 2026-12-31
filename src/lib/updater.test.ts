import { afterEach, beforeEach, describe, it, expect, vi } from 'vitest';
import { checkForUpdates, isNewerVersion } from './updater';

const api = vi.hoisted(() => ({ check: vi.fn(), relaunch: vi.fn(), invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-updater', () => ({ check: api.check }));
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch: api.relaunch }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: api.invoke }));
vi.mock('@tauri-apps/api/app', () => ({ getVersion: async () => '0.6.11' }));

describe('isNewerVersion', () => {
  it('detects newer semver tags with or without leading v', () => {
    expect(isNewerVersion('v0.6.8', '0.6.7')).toBe(true);
    expect(isNewerVersion('0.7.0', '0.6.9')).toBe(true);
    expect(isNewerVersion('1.0.0', '0.9.9')).toBe(true);
  });

  it('rejects equal or older versions', () => {
    expect(isNewerVersion('v0.6.8', '0.6.8')).toBe(false);
    expect(isNewerVersion('0.6.7', '0.6.8')).toBe(false);
    expect(isNewerVersion('0.6.7', 'v0.6.7')).toBe(false);
  });
});

describe('update flow', () => {
  const release = 'https://github.com/rerektz/player/releases/latest';
  const request = vi.fn();
  const storage = { getItem: vi.fn(), setItem: vi.fn() };
  const json = (data: unknown) => ({ ok: true, json: async () => data });

  beforeEach(() => {
    vi.resetAllMocks();
    vi.stubGlobal('navigator', { platform: 'MacIntel', userAgent: 'Mac OS X', maxTouchPoints: 0 });
    vi.stubGlobal('localStorage', storage);
    vi.stubGlobal('fetch', request);
    api.check.mockRejectedValue(new Error('No signed package'));
  });
  afterEach(() => { vi.unstubAllGlobals(); });

  it('never picks a Windows installer for a Mac', async () => {
    request.mockResolvedValueOnce(json({ version: '0.7.0', windows: { url: release + '/download/RMusic.exe' } }))
      .mockResolvedValueOnce(json({ tag_name: 'v0.7.0', assets: [
        { name: 'RMusic.exe', browser_download_url: release + '/download/RMusic.exe' },
        { name: 'RMusic-macos-arm64.dmg' }, { name: 'RMusic-macos-x64.dmg' }
      ] }));
    const update = await checkForUpdates();
    expect(update?.signed).toBe(false);
    expect(api.invoke).not.toHaveBeenCalled();
    await update?.apply();
    expect(api.invoke).toHaveBeenCalledWith('open_external_url', { url: release });
  });

  it('does not offer a Windows-only release to macOS', async () => {
    request.mockResolvedValueOnce({ ok: false })
      .mockResolvedValueOnce(json({ tag_name: 'v0.7.0', assets: [{ name: 'RMusic.exe' }] }));
    await expect(checkForUpdates(true)).rejects.toThrow('No compatible');
    expect(storage.setItem).not.toHaveBeenCalled();
  });

  it('allows a manual check without installing, and retries restart without reinstalling', async () => {
    const downloadAndInstall = vi.fn().mockResolvedValue(undefined);
    api.check.mockResolvedValue({ version: '0.7.0', downloadAndInstall });
    api.relaunch.mockRejectedValueOnce(new Error('restart failed')).mockResolvedValue(undefined);
    const update = await checkForUpdates(true);
    expect(update?.signed).toBe(true);
    expect(downloadAndInstall).not.toHaveBeenCalled();
    await expect(update?.apply()).rejects.toThrow('restart failed');
    expect(update?.installed?.()).toBe(true);
    await update?.apply();
    expect(downloadAndInstall).toHaveBeenCalledTimes(1);
    expect(api.relaunch).toHaveBeenCalledTimes(2);
  });

  it('does not throttle failed downloads or retry with an unsigned package', async () => {
    const downloadAndInstall = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValue(undefined);
    api.check.mockResolvedValue({ version: '0.7.0', downloadAndInstall });
    const update = await checkForUpdates();
    await expect(update?.apply()).rejects.toThrow('offline');
    expect(storage.setItem).not.toHaveBeenCalled();
    expect(request).not.toHaveBeenCalled();
    await update?.apply();
    expect(downloadAndInstall).toHaveBeenCalledTimes(2);
    expect(api.relaunch).toHaveBeenCalledOnce();
  });

  it('distinguishes failure from already current and lets a manual check bypass the throttle', async () => {
    storage.getItem.mockReturnValue(String(Date.now()));
    await expect(checkForUpdates()).resolves.toBeNull();
    expect(api.check).not.toHaveBeenCalled();
    request.mockRejectedValue(new Error('offline'));
    await expect(checkForUpdates(true)).rejects.toThrow('offline');
    expect(storage.setItem).not.toHaveBeenCalled();
    api.check.mockResolvedValue(null);
    await expect(checkForUpdates(true)).resolves.toBeNull();
    expect(storage.setItem).toHaveBeenCalledOnce();
  });

  it('keeps Android on the APK and ignores download links outside the project', async () => {
    vi.stubGlobal('navigator', { userAgent: 'Android', platform: 'Linux' });
    const openBrowser = vi.fn();
    vi.stubGlobal('window', { AndroidMediaBridge: { openBrowser } });
    const url = release + '/download/RMusic.apk';
    request.mockResolvedValueOnce(json({ version: '0.7.0', android: { url: 'https://example.org/RMusic.apk' } }))
      .mockResolvedValueOnce(json({ tag_name: 'v0.7.0', assets: [{ name: 'RMusic.apk', browser_download_url: url }] }));
    const update = await checkForUpdates(true);
    await update?.apply();
    expect(openBrowser).toHaveBeenCalledWith(url);
    expect(api.check).not.toHaveBeenCalled();
  });
});
