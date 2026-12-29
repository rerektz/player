import { afterEach, expect, it, vi } from 'vitest';
import { accents, extractColorsFromCover, getAccentPrimary, getAmbientGlow, resolveAccent, setCustomAccent } from './colorExtractor';

afterEach(() => {
  setCustomAccent('jade');
  vi.unstubAllGlobals();
});

it('resolves named, saved hex and unknown accents to valid colors', () => {
  for (const [key, color] of Object.entries(accents)) {
    setCustomAccent(key.toUpperCase());
    expect(getAccentPrimary()).toBe(color);
    expect(getAmbientGlow()).toBe(color + '66');
  }
  expect(resolveAccent('#ABBCCD')).toBe('#abbccd');
  expect(resolveAccent('unknown')).toBe(accents.jade);
  expect(resolveAccent('constructor')).toBe(accents.jade);
});

it('ignores artwork callbacks arriving after switching to a manual color', () => {
  let late!: () => void;
  vi.stubGlobal('Image', class {
    onload!: () => void;
    set src(_url: string) { late = this.onload; }
    removeAttribute() {}
  });
  const createElement = vi.fn();
  vi.stubGlobal('document', { createElement, documentElement: { style: { setProperty: vi.fn() } } });
  extractColorsFromCover('previous-cover');
  setCustomAccent('violet');
  late();
  expect(createElement).not.toHaveBeenCalled();
  expect(getAccentPrimary()).toBe(accents.violet);
});
