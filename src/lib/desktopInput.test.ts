import { describe, expect, it } from 'vitest';
import { macPlatform, macShortcut, seekShortcut, swipeDetector, volumeWheel } from './desktopInput';

const key = (key: string, code = '') => ({
  key, code, metaKey: true, ctrlKey: false, shiftKey: false, altKey: false
});
const wheel = (timeStamp: number, deltaX: number, deltaY = 0) => ({
  timeStamp, deltaX, deltaY, deltaMode: 0, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false
});

describe('Mac shortcuts', () => {
  it('excludes iPad desktop mode and other platforms', () => {
    expect(macPlatform('MacIntel', 0)).toBe(true);
    expect(macPlatform('MacIntel', 5)).toBe(false);
    expect(macPlatform('Win32', 0)).toBe(false);
  });

  it('leaves system and editing keys alone', () => {
    for (const k of ['m', 'n', 'p', 'q', 'w', 'c', 'v']) expect(macShortcut(key(k), false)).toBeUndefined();
    expect(macShortcut(key('ArrowLeft','ArrowLeft'), true)).toBeUndefined();
    expect(macShortcut({ ...key('f'), ctrlKey:true }, false)).toBeUndefined();
    expect(macShortcut({ ...key(','), altKey:true }, false)).toBeUndefined();
    expect(macShortcut({ ...key('f'), metaKey:false }, false)).toBeUndefined();
  });

  it('seeks five seconds within bounds without stealing modified arrows', () => {
    const left = { ...key('ArrowLeft'), metaKey: false };
    const right = { ...left, key: 'ArrowRight' };
    expect(seekShortcut(left, 3, 60)).toBe(0);
    expect(seekShortcut(right, 12, 60)).toBe(17);
    expect(seekShortcut(right, 59, 60)).toBe(60);
    expect(seekShortcut(right, 0, 0)).toBeUndefined();
    expect(seekShortcut({ ...left, isComposing: true }, 20, 60)).toBeUndefined();
    for (const modifier of ['ctrlKey', 'shiftKey', 'altKey', 'metaKey']) {
      expect(seekShortcut({ ...right, [modifier]: true }, 20, 60)).toBeUndefined();
    }
  });

  it('routes app and playback shortcuts', () => {
    expect(macShortcut(key('f'),true)).toBe('search');
    expect(macShortcut(key(','),false)).toBe('settings');
    expect(macShortcut(key('['),false)).toBe('back');
    expect(macShortcut(key(']'),false)).toBe('forward');
    expect(['Left','Right','Up','Down'].map(d => macShortcut(key('Arrow'+d,'Arrow'+d),false)))
      .toEqual(['previous','next','louder','quieter']);
  });
});

describe('trackpad', () => {
  it('fires just once per swipe even during a long momentum tail', () => {
    const swipe = swipeDetector();
    expect(swipe(wheel(1,40),'player')).toBeUndefined();
    expect(swipe(wheel(16,53),'player')).toBe('forward');
    for (let t=32;t<800;t+=16) expect(swipe(wheel(t,70),'player')).toBeUndefined();
    expect(swipe(wheel(1100,-120),'player')).toBe('back');
  });
  it('ignores scrolling shelves, pinches, diagonal scroll, and crossing surfaces', () => {
    const swipe = swipeDetector();
    expect(swipe(wheel(1,120),'ignore')).toBeUndefined();
    expect(swipe(wheel(40,120),'page')).toBeUndefined();
    expect(swipe({ ...wheel(300,150),ctrlKey:true },'page')).toBeUndefined();
    expect(swipe(wheel(600,110,98),'page')).toBeUndefined();
    expect(swipe(wheel(900,60),'page')).toBeUndefined();
    expect(swipe(wheel(940,80),'player')).toBeUndefined();
    expect(swipe(wheel(1200,-110),'page')).toBe('back');
  });
  it('caps line-mode volume changes and suppresses momentum bounce', () => {
    const delta = volumeWheel(true);
    const steps = Array.from({ length: 20 }, (_, i) => delta({ ...wheel(i * 10, 0, 1), deltaMode: 1 }));
    expect(steps.reduce((a,b) => a + b)).toBeCloseTo(-0.1);
    expect(delta(wheel(500, 0, -30))).toBe(0.02);
    expect(delta(wheel(510, 0, 30))).toBe(0);
    expect(delta(wheel(800, 0, 30))).toBe(-0.02);
  });
  it('limits volume changes and ignores horizontal and zoom gestures', () => {
    const delta = volumeWheel(true);
    expect(delta(wheel(1,80,1))).toBe(0);
    expect(delta({ ...wheel(5,0,-100),ctrlKey:true })).toBe(0);
    const steps = Array.from({length:100},(_,i)=>delta(wheel(16+i*16,0,-5)));
    expect(steps.reduce((a,b)=>a+b)).toBeCloseTo(0.10);
    expect(delta(wheel(2000,0,40))).toBe(-0.02);
    expect(volumeWheel(false)(wheel(0,0,-1))).toBe(0.04);
  });
});
