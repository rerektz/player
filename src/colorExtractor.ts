// Dynamic Chameleon Theme Engine: Extracts vibrant dominant colors from album cover art
// using a 32x32 offscreen <canvas> and injects them into :root as --accent-primary & --ambient-glow.

const DEFAULT_ACCENT = '#2dd4bf'; // RMusic Jade Signal default (bukan Apple crimson)
const DEFAULT_GLOW = 'rgba(45, 212, 191, 0.35)';

const colorCache = new Map<string, { accent: string; glow: string }>();

let currentAccent = DEFAULT_ACCENT;
let currentGlow = DEFAULT_GLOW;

export function getAccentPrimary(): string {
  return currentAccent;
}

export function getAmbientGlow(): string {
  return currentGlow;
}


export const accents = {
  jade: '#2dd4bf', crimson: '#fa233b', violet: '#8b5cf6',
  cyan: '#06b6d4', amber: '#f59e0b', emerald: '#10b981'
};

export function resolveAccent(value?: string): string {
  const key = value?.trim().toLowerCase() ?? '';
  if (/^#[a-f0-9]{6}$/.test(key)) return key;
  return Object.hasOwn(accents, key) ? accents[key as keyof typeof accents] : DEFAULT_ACCENT;
}

let cancelPending: (() => void) | undefined;

export function setCustomAccent(value?: string) {
  cancelPending?.();
  const hex = resolveAccent(value);
  applyThemeColors(hex, hex + '66');
}

function rgbToHex(r: number, g: number, b: number): string {
  return '#' + [r, g, b].map(x => x.toString(16).padStart(2, '0')).join('');
}

function getVibrancyScore(r: number, g: number, b: number): number {
  const max = Math.max(r, g, b);
  const min = Math.min(r, g, b);
  const delta = max - min;
  const luma = 0.299 * r + 0.587 * g + 0.114 * b;

  // Penalize near black, near white, or completely desaturated grays
  if (luma < 30 || luma > 235 || delta < 25) {
    return 0;
  }

  // Favor vibrant, rich midtones
  const saturation = delta / max;
  const lightnessScore = 1 - Math.abs(luma - 128) / 128;
  return saturation * 1.5 + lightnessScore;
}

function accentTextOn(hex: string): string {
  const clean = hex.replace('#', '');
  if (clean.length !== 6) return '#04211d';
  const r = parseInt(clean.slice(0, 2), 16);
  const g = parseInt(clean.slice(2, 4), 16);
  const b = parseInt(clean.slice(4, 6), 16);
  const luma = 0.299 * r + 0.587 * g + 0.114 * b;
  return luma >= 145 ? '#061110' : '#ffffff';
}

function applyThemeColors(accent: string, glow: string) {
  currentAccent = accent;
  currentGlow = glow;
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  root.style.setProperty('--accent-primary', accent);
  root.style.setProperty('--accent-on', accentTextOn(accent));
  root.style.setProperty('--ambient-glow', glow);
}

// Reuse a small cover instead of downloading a full image and a second blob.
export function extractColorsFromCover(imageUrl: string) {
  cancelPending?.();
  const cached = colorCache.get(imageUrl);
  if (cached) {
    applyThemeColors(cached.accent, cached.glow);
    return;
  }

  const img = new Image();
  const cancel = () => {
    if (cancelPending !== cancel) return;
    cancelPending = undefined;
    clearTimeout(timer);
    img.onload = img.onerror = null;
    img.removeAttribute('src');
  };
  const timer = setTimeout(cancel, 3500);
  cancelPending = cancel;
  img.crossOrigin = 'anonymous';
  img.decoding = 'async';
  img.fetchPriority = 'low';
  img.onerror = cancel;
  img.onload = () => {
    if (cancelPending !== cancel) return;
    try {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 24;
      const ctx = canvas.getContext('2d', { willReadFrequently: true });
      if (!ctx) return;
      ctx.drawImage(img, 0, 0, 24, 24);
      const pixels = ctx.getImageData(0, 0, 24, 24).data;
      let best = 0;
      let accent = DEFAULT_ACCENT;
      for (let i = 0; i < pixels.length; i += 4) {
        if (pixels[i + 3] < 128) continue;
        const r = pixels[i], g = pixels[i + 1], b = pixels[i + 2];
        const score = getVibrancyScore(r, g, b);
        if (score > best) {
          best = score;
          accent = rgbToHex(r, g, b);
        }
      }
      const glow = accent + '66';
      if (colorCache.size >= 100) {
        const oldest = colorCache.keys().next().value;
        if (oldest !== undefined) colorCache.delete(oldest);
      }
      colorCache.set(imageUrl, { accent, glow });
      applyThemeColors(accent, glow);
    } catch {
      // A restricted canvas keeps the fallback already applied by the caller.
    } finally {
      cancel();
    }
  };
  img.src = imageUrl;
  return cancel;
}
