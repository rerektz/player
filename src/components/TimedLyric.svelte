<script lang="ts">
  import type { LyricLine } from '../types';
  let { line, position }: { line: LyricLine; position: number | null } = $props();
</script>

{#if line.words?.length && position !== null}
  {#each line.words as word}
    <span style:opacity={position >= word.time ? 1 : 0.48}>{word.text}</span>
  {/each}
{:else}
  {line.text}
{/if}
