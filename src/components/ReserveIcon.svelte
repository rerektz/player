<script lang="ts">
  import Icon from './Icon.svelte';

  let { percent, size }: { percent: number; size: number } = $props();
</script>

<span aria-hidden="true" class="relative grid place-items-center w-[84%] aspect-square">
  <svg class="absolute inset-0 w-full h-full -rotate-90" viewBox="0 0 40 40" fill="none" stroke="currentColor" stroke-width="2.5">
    <circle cx="20" cy="20" r="18" opacity="0.18" />
    <circle cx="20" cy="20" r="18" pathLength="100" stroke-dasharray="100"
      stroke-dashoffset={100 - percent} stroke-linecap="round" />
  </svg>
  <Icon name="play" {size} class="text-current" />
</span>
