<script lang="ts">
  import { getHighResCoverUrl } from '../utils/audioInfo';

  let { src, small = false }: { src?: string | null; small?: boolean } = $props();
  let preferred = $derived(getHighResCoverUrl(src, small ? 'thumb' : 'full'));
  let failed = $state<string | null>(null);
  let originalFailed = $state<string | null>(null);
</script>

{#if preferred && preferred !== failed}
  <img src={preferred} alt="" decoding="async" class="size-full object-cover" onerror={() => failed = preferred} />
{:else if src && src !== preferred && src !== originalFailed}
  <img {src} alt="" decoding="async" class="size-full object-cover" onerror={() => originalFailed = src} />
{:else}
  <div class="sleeve" aria-hidden="true"><div class="record"></div></div>
{/if}

<style>
  .sleeve {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    background: linear-gradient(140deg, color-mix(in srgb, var(--accent-primary, #2dd4bf) 21%, #22252b), #16171b 88%);
  }
  .record {
    display: grid;
    place-items: center;
    width: 74%;
    aspect-ratio: 1;
    border-radius: 50%;
    background:
      repeating-radial-gradient(circle, transparent 0 2px, #ffffff0b 2.5px 3px),
      conic-gradient(from 38deg, #101113, #383c41 18%, #101113 32%, #0d0e11 51%, #42464a 69%, #101113 82%);
    box-shadow: inset 0 0 0 1px #ffffff16, 0 5px 16px #0005;
  }
  .record::after {
    content: '';
    width: 32%;
    aspect-ratio: 1;
    border-radius: 50%;
    background: radial-gradient(circle, #141519 5%, transparent 6%), var(--accent-primary, #2dd4bf);
  }
</style>
