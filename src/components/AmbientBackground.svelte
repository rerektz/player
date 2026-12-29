<script lang="ts">
  import type { AppSettings } from '../types';
  import { extractColorsFromCover, setCustomAccent } from '../colorExtractor';
  import { getHighResCoverUrl } from '../utils/audioInfo';

  let { settings, coverUrl }: {
    settings: Pick<AppSettings, 'dynamic_theme' | 'accent_preset' | 'ambient_mesh_mode' | 'ui_scale'>;
    coverUrl?: string | null;
  } = $props();

  const mode = $derived(settings.ambient_mesh_mode);
  const scale = $derived(settings.ui_scale || 100);
  const tint = $derived(settings.dynamic_theme ? getHighResCoverUrl(coverUrl, 'thumb') : '');
  const preset = $derived(settings.dynamic_theme ? 'jade' : settings.accent_preset);

  $effect(() => {
    document.documentElement.dataset.ambient = mode === 'oled' || mode === 'vibrant' ? mode : 'fluid';
  });

  $effect(() => {
    document.documentElement.style.fontSize = (Math.min(125, Math.max(80, scale)) * 0.16) + 'px';
  });

  $effect(() => {
    setCustomAccent(preset);
    if (tint) return extractColorsFromCover(tint);
  });
</script>

<div class="theme-surface pointer-events-none absolute inset-0" aria-hidden="true"></div>
