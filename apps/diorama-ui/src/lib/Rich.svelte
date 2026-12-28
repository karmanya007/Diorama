<script>
  // Text with `code` between backticks.
  import { parts } from './i18n.js';

  let { text } = $props();
</script>

{#each parts(text) as p, i (i)}{#if p.code}<code>{p.text}</code>{:else}{p.text}{/if}{/each}
