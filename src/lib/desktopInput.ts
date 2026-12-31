export function macPlatform(platform: string, touches: number) {
  return /^Mac/i.test(platform) && touches < 2;
}

export const isMac = typeof navigator !== 'undefined' &&
  macPlatform(navigator.platform, navigator.maxTouchPoints || 0);

type Keys = Pick<KeyboardEvent, 'key' | 'code' | 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey'>;

export function macShortcut(e: Keys, editing: boolean) {
  if (!e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
  const key = e.key.toLowerCase();
  if (key === 'f') return 'search';
  if (key === ',') return 'settings';
  if (editing) return;
  if (key === '[') return 'back';
  if (key === ']') return 'forward';
  if (e.code === 'ArrowLeft') return 'previous';
  if (e.code === 'ArrowRight') return 'next';
  if (e.code === 'ArrowUp') return 'louder';
  if (e.code === 'ArrowDown') return 'quieter';
}

export function seekShortcut(e: Keys & { isComposing?: boolean }, position: number, duration: number) {
  if (e.isComposing || modified(e) || !(duration > 0)) return;
  if (e.key === 'ArrowRight') return Math.min(duration, position + 5);
  if (e.key === 'ArrowLeft') return Math.max(0, position - 5);
}

type Wheel = Pick<WheelEvent, 'deltaX' | 'deltaY' | 'deltaMode' | 'timeStamp' | 'altKey' | 'ctrlKey' | 'metaKey' | 'shiftKey'>;
function modified(e: Pick<Wheel, 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey'>) {
  return e.ctrlKey || e.metaKey || e.altKey || e.shiftKey;
}

// Lock the entire momentum tail to one surface and at most one action.
export function swipeDetector() {
  let last = -Infinity;
  let distance = 0;
  let locked = false;
  let surface = '';
  return (e: Wheel, area: 'page' | 'player' | 'ignore') => {
    if (e.timeStamp - last > 200 || e.timeStamp < last) {
      distance = 0;
      locked = false;
      surface = area;
    }
    last = e.timeStamp;
    if (area === 'ignore' || area !== surface || modified(e) || e.deltaMode !== 0) locked = true;
    if (locked) return;
    if (Math.abs(e.deltaX) < Math.abs(e.deltaY) * 1.8) {
      if (Math.abs(e.deltaY) > 3) locked = true;
      return;
    }
    if (distance * e.deltaX < 0) distance = 0;
    distance += e.deltaX;
    if (Math.abs(distance) < 90) return;
    locked = true;
    return distance > 0 ? 'forward' : 'back';
  };
}

export function volumeWheel(mac = isMac) {
  let last = -Infinity;
  let amount = 0;
  let steps = 0;
  let direction = 0;
  return (e: Wheel) => {
    if (modified(e) || !e.deltaY || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return 0;
    if (!mac) return -Math.sign(e.deltaY) * 0.04;
    if (e.timeStamp - last > 200 || e.timeStamp < last) {
      amount = 0;
      steps = 0;
      direction = Math.sign(e.deltaY);
    }
    last = e.timeStamp;
    if (Math.sign(e.deltaY) !== direction) return 0;
    amount += e.deltaMode === 0 ? e.deltaY : 28 * direction;
    if (Math.abs(amount) < 28 || steps >= 5) return 0;
    steps++;
    amount = 0;
    return -Math.sign(e.deltaY) * 0.02;
  };
}

export function wheelArea(target: EventTarget | null, main: HTMLElement | null) {
  if (!(target instanceof Element) || target.closest('input, textarea, select, [contenteditable], [role="slider"], [role="textbox"], [role="dialog"], [role="menu"], [data-volume], [data-input-overlay]')) return 'ignore';
  if (target.closest('[data-trackpad-player]')) return 'player';
  if (!main?.contains(target)) return 'ignore';
  for (let el: Element | null = target; el && el !== main; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth + 1 && /auto|scroll/.test(getComputedStyle(el).overflowX)) return 'ignore';
  }
  return 'page';
}
