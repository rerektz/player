import type { LyricLine } from '../types';

// Measure the original text, excluding translations. All coordinates are
// relative to the list so opening animations cannot move the scroll target.
export function placeLine(view: HTMLElement, rows: HTMLElement, index: number, count: number) {
  const half = view.clientHeight / 2;
  const rect = rows.getBoundingClientRect();
  if (!half || !rect.height || !rows.offsetHeight || !count || index >= count) return;
  const scale = rect.height / rows.offsetHeight;
  const before = parseFloat(rows.style.paddingTop) || 0;
  const after = parseFloat(rows.style.paddingBottom) || 0;
  function center(i: number) {
    const text = rows.children[i]?.firstElementChild?.getBoundingClientRect();
    if (!text) return;
    return (text.top + text.height / 2 - rect.top) / scale - before;
  }
  const first = center(0);
  const last = center(count - 1);
  const active = center(Math.max(0, index));
  if (first == null || last == null || active == null) return;
  const contentHeight = rows.offsetHeight - before - after;
  const top = Math.max(0, Math.ceil(half - first));
  const bottom = Math.max(0, Math.ceil(half - (contentHeight - last)));
  if (top !== before) rows.style.paddingTop = top + 'px';
  if (bottom !== after) rows.style.paddingBottom = bottom + 'px';
  return index < 0 ? 0 : Math.max(0, Math.round(top + active - half));
}

export function lyricSeekTime(line: LyricLine, offset: number) {
  return Math.max(0, (line.start_secs ?? line.start_time ?? 0) - offset);
}

export function createLyricFollow(
  viewport: () => HTMLElement | null | undefined,
  lines: () => LyricLine[] | undefined,
  activeIndex: () => number,
) {
  let paused = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let previous = -1;
  let lastTarget: number | undefined;
  let lastMove = 0;

  function resume() {
    clearTimeout(timer);
    paused = false;
  }

  function pause() {
    clearTimeout(timer);
    paused = true;
    timer = setTimeout(resume, 4000);
  }

  function center(view: HTMLElement, rows: HTMLElement, count: number, resized = false) {
    const index = activeIndex();
    const target = placeLine(view, rows, index, count);
    if (target == null || paused || (resized && lastTarget === target)) return;
    const now = performance.now();
    // Rapid cues and large seeks should not queue a sequence of animations.
    const adjacent = previous >= 0 && index === previous + 1 && now - lastMove >= 350;
    const smooth = adjacent && !resized && !view.closest('.hp-mode') &&
      !window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    view.scrollTo({ top: target, behavior: smooth ? 'smooth' : 'instant' });
    lastMove = now;
    previous = index;
    lastTarget = target;
  }

  $effect(() => {
    const view = viewport();
    const count = lines()?.length;
    previous = -1;
    lastTarget = undefined;
    resume();
    if (!view) return;
    view.scrollTop = 0;
    const rows = view.querySelector<HTMLElement>('[data-lyric-rows]');
    if (!rows || !count) return;
    const observer = new ResizeObserver(() => center(view, rows, count, true));
    observer.observe(view);
    observer.observe(rows);
    // A tap on a line is a seek. Only manual movement suspends following.
    const onScroll = () => { if (paused) pause(); };
    view.addEventListener('wheel', pause, { passive: true });
    view.addEventListener('touchmove', pause, { passive: true });
    view.addEventListener('scroll', onScroll, { passive: true });
    return () => {
      clearTimeout(timer);
      observer.disconnect();
      view.removeEventListener('wheel', pause);
      view.removeEventListener('touchmove', pause);
      view.removeEventListener('scroll', onScroll);
    };
  });

  $effect(() => {
    const view = viewport();
    const count = lines()?.length;
    if (!view || !count || paused) return;
    const rows = view.querySelector<HTMLElement>('[data-lyric-rows]');
    if (rows) center(view, rows, count);
  });

  return {
    get paused() { return paused; },
    resume,
    seek(line: LyricLine, offset: number, onSeek?: (seconds: number) => void) {
      resume();
      onSeek?.(lyricSeekTime(line, offset));
    },
  };
}
