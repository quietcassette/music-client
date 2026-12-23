<script lang="ts">
  // One audiobook: cover, actions, what it is about, chapters.
  import { api, type BookView } from "../../api";
  import { fail, go } from "../state.svelte";
  import { allBooks, begun, books, booksOf, playBook, showBooks, span, stateOf, type BookPick } from "../books.svelte";
  import BookChapters from "../BookChapters.svelte";
  import Icon from "../Icon.svelte";
  import Lead from "../Lead.svelte";
  import SectionTitle from "../SectionTitle.svelte";

  let { id }: { id: string } = $props();
  let v = $state<BookView | null>(null);
  let err = $state("");
  let retry = $state(0);
  let whole = $state(false);
  $effect(() => { void retry; const want = id; v = null; err = ""; api.bookView(want).then((r) => { if (want === id) v = r; }).catch((e) => (err = String(e))); });
  $effect(() => { if (!books.s) void showBooks(); });
  // Its place and download move on while the page is open.
  const b = $derived(books.all.find((x) => x.id === id) ?? v?.book ?? null);
  async function finish() { if (!b) return; try { await api.bookFinished(id, !b.finished); await showBooks(); } catch (e) { fail(e); } }
  async function drop() { try { await api.bookRemove(id); } catch (e) { fail(e); } }
  async function load() { await api.bookDownload(id); await showBooks(); }
</script>

{#snippet names(k: BookPick, all: [string, string][])}{#each all as [v, text], i}{i ? ", " : ""}<button data-slot="raw" class="who" title="All books: {v}" onclick={() => booksOf(k, v)}>{text}</button>{/each}{/snippet}

<div class="page scroll">
  {#if err}<p class="retry" role="alert">{err} <button data-slot="raw" onclick={() => retry++}>Retry</button></p>{:else if !v || !b}<div class="skel hero-skel" aria-busy="true" aria-label="Loading book"></div>{:else}
    <Lead kind="Audiobook" title={b.title} cover={b.cover_url} icon="book">
      {#snippet subtitle()}{@render names("author", b.authors.map((a) => [a, a]))}<p>{#if b.in_series.length}{@render names("series", b.in_series.map((s) => [s.name, s.number === null ? s.name : `${s.name} #${s.number}`]))}{" · "}{/if}{#if b.narrators.length}Read by {@render names("narrator", b.narrators.map((n) => [n, n]))}{" · "}{/if}{span(b.duration_ms)}{begun(b) ? " · " + stateOf(b) : ""}</p>{/snippet}
      <button data-slot="raw" class="btn main" onclick={() => playBook(id)}><Icon name="play" size={17} /> {begun(b) ? "Continue" : b.finished ? "Listen again" : "Play"}</button>
      {#if b.loading !== null}<button data-slot="raw" class="btn" title="Stop" onclick={drop}><Icon name="close" size={16} /> {Math.round(b.loading * 100)} %</button>
      {:else if b.kept}<button data-slot="raw" class="btn" onclick={drop}><Icon name="kept" size={17} /> Remove download</button>
      {:else}<button data-slot="raw" class="btn" onclick={load}><Icon name="download" size={17} /> Download</button>{/if}
      <button data-slot="raw" class="ib" class:on={b.finished} aria-pressed={b.finished} title={b.finished ? "Mark as not finished" : "Mark as finished"} aria-label={b.finished ? "Mark as not finished" : "Mark as finished"} onclick={finish}><Icon name="check" /></button>
      <button data-slot="raw" class="ib" title="All audiobooks" aria-label="All audiobooks" onclick={() => { allBooks(); go("books"); }}><Icon name="book" /></button>
    </Lead>
    {#if v.about}<p class="about" class:whole>{v.about}</p>{#if v.about.length > 320}<button data-slot="raw" class="link" onclick={() => (whole = !whole)}>{whole ? "Less" : "More"}</button>{/if}{/if}
    {#if v.chapters.length}<SectionTitle title="Chapters" /><BookChapters {v} />{/if}
  {/if}
</div>

<style>
  .who { display: inline; font: inherit; color: inherit; text-align: left; }
  .who:hover { color: var(--ink); text-decoration: underline; }
  .about { max-width: 76ch; margin: 0 0 6px; white-space: pre-line; display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 4; line-clamp: 4; }
  .about.whole { display: block; }
</style>
