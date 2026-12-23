<script lang="ts">
  // Heading of a section, with an optional action on the right.
  import type { Snippet } from "svelte";
  let { title, children }: { title: string; children?: Snippet } = $props();
</script>

<div class="st"><h2>{title}</h2>{#if children}<div class="r">{@render children()}</div>{/if}</div>

<style>
  .st { display: flex; align-items: center; justify-content: space-between; gap: 16px; min-height: 32px; margin: 34px 0 10px; }
  .st:first-child { margin-top: 0; }
  .r { display: flex; align-items: center; gap: 18px; }
</style>
