<script lang="ts">
  // Audiobooks: the books on the user's own server.
  import { onMount } from "svelte";
  import { api, type Book } from "../../api";
  import { fail, go, ui, type MenuItem } from "../state.svelte";
  import { allBooks, begun, books, choicesOf, playBook, refreshBooks, showBooks, shownBooks, stateOf, type BookPick } from "../books.svelte";
  import BookSignIn from "../BookSignIn.svelte";
  import Card from "../Card.svelte";
  import Icon from "../Icon.svelte";
  import Lead from "../Lead.svelte";
  import PageHead from "../PageHead.svelte";
  import Tabs from "../Tabs.svelte";

  let again = $state(false);
  onMount(() => void refreshBooks());
  const tabs = [["all", "All"], ["begun", "In progress"], ["here", "On this PC"], ["finished", "Finished"]] as const;
  const list = $derived(shownBooks());
  const picked = $derived(!!(books.pick.author || books.pick.series || books.pick.narrator));
  const narrowed = $derived(picked || !!books.words.trim());
  const picks = [["author", "Author", "All authors"], ["series", "Series", "All series"], ["narrator", "Narrator", "All narrators"]] as const;
  const sorts = [["heard", "Last listened"], ["title", "Title"], ["author", "Author"], ["added", "Newest"]] as const;
  function under(e: MouseEvent, items: MenuItem[]) { const b = (e.currentTarget as HTMLElement).getBoundingClientRect(); ui.menu = { x: b.left, y: b.bottom + 4, items }; }
  function choose(e: MouseEvent, k: BookPick, all: string) {
    under(e, [...(books.pick[k] ? [{ label: all, run: () => { books.pick[k] = ""; } }, { label: "", sep: true }] : []),
      ...choicesOf(k).map(([v, n]) => ({ label: `${v} (${n})`, run: () => { books.pick[k] = v; } }))]);
  }
  /** In a series: which one it is. */
  const numberIn = (b: Book) => { const n = b.in_series.find((s) => s.name === books.pick.series)?.number; return n == null ? "" : `#${n} · `; };
  const last = $derived(books.all.find(begun));
  const link = $derived(books.s?.link);
  const name = $derived((books.s?.server ?? "").replace(/^https?:\/\//, ""));
  function server(e: MouseEvent) {
    under(e, [
      { label: "Look for new books", run: () => void refreshBooks(true) },
      { label: "Sign out", run: () => { ui.confirm = { title: "Sign out of Audiobookshelf?", body: "Downloaded books are removed from this PC. Your books and places stay on the server.", action: "Sign out", run: () => { api.booksSignOut().then(allBooks).then(showBooks).catch(fail); } }; } },
    ]);
  }
</script>

<div class="page scroll">
  <PageHead title="Audiobooks">
    {#if link && link !== "none"}
      <Tabs items={tabs} bind:value={books.which} label="Audiobooks" />
      <button data-slot="raw" class="btn" aria-label="Server" title="{books.s?.user} on {name}" onclick={server}>{books.busy ? "Looking…" : name}</button>
    {/if}
  </PageHead>

  {#if link === "none" || again || (link === "expired" && !books.all.length)}<BookSignIn onclose={again ? () => (again = false) : undefined} />
  {:else if link}
    {#if link === "expired"}<p class="notice" role="status">Your server wants you to sign in again. <button data-slot="raw" class="btn main" onclick={() => (again = true)}>Sign in</button></p>
    {:else if link === "away"}<p class="s" role="status">Your server can’t be reached from here. Downloaded books still play, and your place is sent later.</p>{/if}
    {#if books.which === "all" && !narrowed && last}
      <Lead kind="Continue listening" title={last.title} sub="{last.author}{last.author ? ' · ' : ''}{stateOf(last)}" cover={last.cover_url} icon="book" onopen={() => go("book", last.id)}>
        <button data-slot="raw" class="btn main" onclick={() => playBook(last.id)}><Icon name="play" size={17} /> Continue</button>
      </Lead>
    {/if}
    {#if books.all.length > 1}
      <div class="pick">
        <input class="field find" type="text" placeholder="Title, author, series or narrator" aria-label="Find a book" bind:value={books.words} />
        {#each picks as [k, name, all]}
          {#if books.pick[k] || choicesOf(k).length}<button data-slot="raw" class="btn" class:main={!!books.pick[k]} aria-haspopup="menu" aria-label="{name}: {books.pick[k] || 'all'}" onclick={(e) => choose(e, k, all)}><span>{books.pick[k] || name}</span> <Icon name="chevron" size={15} /></button>{/if}
        {/each}
        {#if !books.pick.series}<button data-slot="raw" class="btn" aria-haspopup="menu" onclick={(e) => under(e, sorts.map(([k, label]) => ({ label, run: () => { books.sort = k; } })))}>Sort: {sorts.find(([k]) => k === books.sort)?.[1]} <Icon name="chevron" size={15} /></button>{/if}
        {#if picked}<button data-slot="raw" class="ib" title="Show all" aria-label="Show all" onclick={allBooks}><Icon name="close" size={18} /></button>{/if}
      </div>
    {/if}
    <div class="media-grid">
      {#each list as b (b.id)}
        <div class="book">
          <Card title={b.title} sub={numberIn(b) + stateOf(b)} img={b.cover_url} icon="book" onclick={() => go("book", b.id)} onplay={() => playBook(b.id)} />
          {#if begun(b)}<div class="bar"><i style:width="{Math.min(100, (b.at_ms / Math.max(1, b.duration_ms)) * 100)}%"></i></div>{/if}
          {#if b.finished || b.kept}<span class="mark" title={b.finished ? "Finished" : "On this PC"}><Icon name={b.finished ? "check" : "kept"} size={15} /></span>{/if}
        </div>
      {/each}
    </div>
    {#if !list.length && !books.busy}<p class="s">{!books.all.length ? "No audiobooks on your server yet." : narrowed ? "No book matches." : books.which === "begun" ? "You haven’t started a book yet." : books.which === "here" ? "Download a book to listen without your server." : "No finished books yet."}</p>{/if}
  {/if}
</div>

<style>
  .pick { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-bottom: 18px; }
  .pick .btn { max-width: 260px; }
  .pick span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .find { width: min(100%, 320px); }
  .book { position: relative; container-type: inline-size; min-width: 0; }
  .bar { position: absolute; left: 8px; right: 8px; top: calc(100cqi - 12px); height: 4px; border-radius: 4px; overflow: hidden; background: #0009; pointer-events: none; }
  .bar i { display: block; height: 100%; border-radius: 4px; background: var(--highlight); }
  .mark { position: absolute; right: 8px; top: 8px; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; background: #000b; color: #fff; pointer-events: none; }
</style>
