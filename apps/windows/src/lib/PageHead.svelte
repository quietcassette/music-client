<script lang="ts">
  // Every page starts with this: its name, then its places or tools on the right.
  import type { Snippet } from "svelte";
  let { title, children }: { title: string; children?: Snippet } = $props();
</script>

<header class="ph"><h1>{title}</h1>{#if children}<div class="r">{@render children()}</div>{/if}</header>

<style>
  .ph { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px 28px; min-height: 44px; margin-bottom: 22px; }
  .r { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 22px; }
</style>
