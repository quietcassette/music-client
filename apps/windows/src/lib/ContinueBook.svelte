<script lang="ts">
  // One line on Home for the book to go on with.
  import { art } from "../api";
  import { go } from "./state.svelte";
  import { playBook, stateOf } from "./books.svelte";
  import type { Book } from "../api";
  import Icon from "./Icon.svelte";
  let { b }: { b: Book } = $props();
  const part = $derived(Math.min(100, (b.at_ms / Math.max(1, b.duration_ms)) * 100));
</script>

<div class="cont">
  <button data-slot="raw" class="open" title="Open {b.title}" onclick={() => go("book", b.id)}>
    <span class="cover s"><img src={art(b.cover_url, 64)} alt="" draggable="false" /></span>
    <span class="who"><span class="name cut">{b.title}</span><span class="t4 cut">Continue listening · {stateOf(b)}</span><span class="track"><i style:width="{part}%"></i></span></span>
  </button>
  <button data-slot="raw" class="btn main" onclick={() => playBook(b.id)}><Icon name="play" size={17} /> Continue</button>
</div>

<style>
  .cont { display: flex; align-items: center; gap: 16px; width: min(100%, 620px); margin: 0 0 26px; padding: 10px 14px 10px 10px; border-radius: var(--r); background: var(--tone); }
  .open { display: flex; flex: 1; align-items: center; gap: 14px; min-width: 0; text-align: left; }
  .cover { width: 58px; height: 58px; }
  .who { flex: 1; min-width: 0; }
  .name { display: block; font-size: var(--t3); font-weight: 600; }
  .who .t4 { display: block; }
  .track { display: block; height: 4px; margin-top: 8px; border-radius: 4px; overflow: hidden; background: var(--tone-2); }
  .track i { display: block; height: 100%; border-radius: 4px; background: var(--highlight); }
</style>
