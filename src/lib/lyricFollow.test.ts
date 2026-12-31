import { describe, expect, it } from 'vitest';
import { lyricSeekTime, placeLine } from './lyricFollow.svelte';
import { findActiveLyricIndex } from './lyricsTranslate';

// Positions are in unscaled list coordinates. Supply the transformed rectangles
// a WebView reports during the opening animation, including previous padding.
function layout(height = 500, scale = 1) {
  const view = { clientHeight: height } as HTMLElement;
  const text = [{ y: 6, h: 32 }, { y: 250, h: 96 }, { y: 528, h: 36 }];
  const style = { paddingTop: '', paddingBottom: '' };
  const top = () => parseFloat(style.paddingTop) || 0;
  const bottom = () => parseFloat(style.paddingBottom) || 0;
  const total = () => 570 + top() + bottom();
  const rows = {
    style,
    get offsetHeight() { return total(); },
    getBoundingClientRect() { return { top: -75, height: total() * scale }; },
    children: text.map(line => ({
      firstElementChild: {
        getBoundingClientRect: () => ({ top: -75 + (top() + line.y) * scale, height: line.h * scale }),
      },
    })),
  } as unknown as HTMLElement;
  return { view, rows, text, top, bottom, position: (i: number) => placeLine(view, rows, i, text.length) };
}

describe('lyric placement', () => {
  it('centers both ends within the available scroll range', () => {
    const list = layout();
    expect(list.position(0)).toBe(0);
    expect(list.top()).toBe(228);
    expect(list.bottom()).toBe(226);
    expect(list.position(2)).toBe(list.rows.offsetHeight - list.view.clientHeight);
  });

  it('centers wrapped text and avoids accumulating padding across repeated measurements', () => {
    const list = layout(500, 0.86);
    for (let i = 0; i < 10; i++) expect(list.position(1)).toBe(276);
    expect(list.position(-1)).toBe(0);
  });

  it('responds to translations above an unchanged active line and viewport resize', () => {
    const list = layout();
    expect(list.position(1)).toBe(276);
    list.text[1].y += 75;
    expect(list.position(1)).toBe(351);
    const resized = layout(320);
    expect(resized.position(1)).toBe(276);
    expect(resized.top()).toBe(138);
  });

  it('waits for a visible viewport and matching rows', () => {
    expect(layout(0).position(0)).toBeUndefined();
    expect(layout().position(3)).toBeUndefined();
  });

  it('keeps the tapped line active with a positive or negative sync adjustment', () => {
    const lines = [0, 5, 6].map(start_secs => ({ start_secs, text: 'Line' }));
    for (const offset of [-1.5, 0, 1.5]) {
      expect(findActiveLyricIndex(lines, lyricSeekTime(lines[1], offset), offset)).toBe(1);
    }
    expect(lyricSeekTime(lines[0], 1.5)).toBe(0);
  });
});
