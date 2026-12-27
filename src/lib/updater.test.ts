import { describe, it, expect } from 'vitest';
import { isNewerVersion } from './updater';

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
