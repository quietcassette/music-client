<script lang="ts">
  // The chapters of a book. The one being read is bright; a click goes there.
  import { fmt, type BookView } from "../api";
  import { bookPlace, books, chapterAt, goInBook, playBook } from "./books.svelte";
  let { v, large = false }: { v: BookView; large?: boolean } = $props();
  const playing = $derived(books.now?.book.id === v.book.id);
  const at = $derived(playing ? bookPlace() : v.book.at_ms);
  const now = $derived(playing || (v.book.at_ms > 0 && !v.book.finished) ? chapterAt(v, at) : null);
  let box: HTMLOListElement | undefined = $state();
  // Opens at the chapter being read.
  $effect(() => { if (large && box) queueMicrotask(() => { const el = box?.querySelector<HTMLElement>("[aria-current]"); if (el && box) box.scrollTop = el.offsetTop - box.clientHeight * 0.3; }); });
</script>

<ol class:large bind:this={box}>
  {#each v.chapters as c, i (i)}
    <li><button data-slot="raw" class="ch" aria-current={c === now ? "true" : undefined} onclick={() => (playing ? goInBook(c.start_ms) : playBook(v.book.id, c.start_ms))}><span>{c.title || `Chapter ${i + 1}`}</span><span class="t4">{fmt(c.end_ms - c.start_ms)}</span></button></li>
  {/each}
</ol>

<style>
  ol { margin: 0 -10px; padding: 0; list-style: none; }
  .ch { display: flex; align-items: baseline; gap: 20px; width: 100%; padding: 11px 10px; border-radius: var(--r-s); font-size: var(--t3); font-weight: 600; text-align: left; transition: background var(--motion-fast), color var(--motion-normal); }
  .ch > span:first-child { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .ch:hover { background: var(--tone); }
  .ch[aria-current] { color: var(--highlight); }
  .t4 { font-variant-numeric: tabular-nums; }
  .large { height: 100%; margin: 0; padding: 6cqh 12px; overflow-y: auto; scrollbar-width: none; mask-image: linear-gradient(180deg, transparent 0, #000 10%, #000 88%, transparent 100%); }
  .large .ch { font-size: clamp(18px, 1.4cqh + 0.9cqw, 26px); font-weight: 700; letter-spacing: -.025em; color: var(--ink-3); }
  .large .ch:hover { color: var(--ink-2); }
  .large .ch[aria-current] { color: var(--ink); }
</style>
