<script lang="ts">
  // Audiobooks: the books on the user's own server. `at` is what the page shows: nothing = the books, "series" = all series, "series:Name" = that one.
  import { onMount } from "svelte";
  import { api, type Book } from "../../api";
  import { fail, go, ui, type MenuItem } from "../state.svelte";
  import { allBooks, begun, books, playBook, refreshBooks, showBooks, shownBooks, shownGroups, stateOf, type BookPick } from "../books.svelte";
  import BookSignIn from "../BookSignIn.svelte";
  import Card from "../Card.svelte";
  import Icon from "../Icon.svelte";
  import Lead from "../Lead.svelte";
  import PageHead from "../PageHead.svelte";
  import Tabs from "../Tabs.svelte";

  let { at = "" }: { at?: string } = $props();
  let again = $state(false);
  let page: HTMLDivElement;
  onMount(() => void refreshBooks());
  const tabs = [["all", "All"], ["begun", "In progress"], ["here", "On this PC"], ["finished", "Finished"]] as const;
  const views = [["", "Books"], ["series", "Series"], ["author", "Authors"], ["narrator", "Narrators"]] as const;
  const by = $derived((at.split(":")[0]) as BookPick | "");
  const one = $derived(at.slice(by.length + 1));
  const list = $derived(by && !one ? [] : shownBooks(by, one));
  const groups = $derived(by && !one ? shownGroups(by) : []);
  const many = $derived(views.find(([k]) => k === by)?.[1] ?? "Books");
  const none = $derived(!books.all.length ? "No audiobooks on your server yet." : books.words.trim() ? "Nothing matches." : books.which === "begun" ? "You haven’t started a book yet." : books.which === "here" ? "Download a book to listen without your server."
    : books.which === "finished" ? "No finished books yet." : `Your books have no ${many.toLowerCase()} on the server.`);
  const count = (n: number) => `${n} ${n === 1 ? "book" : "books"}`;
  // Another view begins at its top, without the words typed for the one before.
  $effect(() => { void at; books.words = ""; page?.scrollTo(0, 0); });
  const sorts = [["heard", "Last listened"], ["title", "Title"], ["author", "Author"], ["added", "Newest"]] as const;
  function under(e: MouseEvent, items: MenuItem[]) { const b = (e.currentTarget as HTMLElement).getBoundingClientRect(); ui.menu = { x: b.left, y: b.bottom + 4, items }; }
  /** In a series: which one it is. */
  const numberIn = (b: Book) => { const n = b.in_series.find((s) => by === "series" && s.name === one)?.number; return n == null ? "" : `#${n} · `; };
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

<div class="page scroll" bind:this={page}>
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
    {#if books.which === "all" && !by && !books.words.trim() && last}
      <Lead kind="Continue listening" title={last.title} sub="{last.author}{last.author ? ' · ' : ''}{stateOf(last)}" cover={last.cover_url} icon="book" onopen={() => go("book", last.id)}>
        <button data-slot="raw" class="btn main" onclick={() => playBook(last.id)}><Icon name="play" size={17} /> Continue</button>
      </Lead>
    {/if}
    {#if books.all.length}
      <div class="pick">
        <div class="seg" role="group" aria-label="Show">
          {#each views as [k, label]}<button data-slot="raw" class:on={by === k} aria-pressed={by === k} onclick={() => { if (at !== k) go("books", k || undefined); }}>{label}</button>{/each}
        </div>
        {#if !one}<input class="field find" type="text" placeholder={by ? `Find ${by === "author" ? "an" : "a"} ${by}` : "Title, author, series or narrator"} aria-label="Find" bind:value={books.words} />{/if}
        {#if !by || (one && by !== "series")}<button data-slot="raw" class="btn" aria-haspopup="menu" onclick={(e) => under(e, sorts.map(([k, label]) => ({ label, run: () => { books.sort = k; } })))}>Sort: {sorts.find(([k]) => k === books.sort)?.[1]} <Icon name="chevron" size={15} /></button>{/if}
      </div>
    {/if}
    {#if one}<div class="one"><button data-slot="raw" class="ib" title="All {many.toLowerCase()}" aria-label="All {many.toLowerCase()}" onclick={() => go("books", by)}><Icon name="back" /></button><h2>{one}</h2><span class="s">{count(list.length)}</span></div>{/if}
    <div class="media-grid">
      {#each groups as g (g.name)}
        <div class="book">
          <Card title={g.name} sub={count(g.n)} img={g.cover} icon="book" round={by !== "series"} onclick={() => go("books", `${by}:${g.name}`)} />
          {#if by === "series"}<span class="mark n" aria-hidden="true">{g.n}</span>{/if}
        </div>
      {/each}
      {#each list as b (b.id)}
        <div class="book">
          <Card title={b.title} sub={numberIn(b) + stateOf(b)} img={b.cover_url} icon="book" onclick={() => go("book", b.id)} onplay={() => playBook(b.id)} />
          {#if begun(b)}<div class="bar"><i style:width="{Math.min(100, (b.at_ms / Math.max(1, b.duration_ms)) * 100)}%"></i></div>{/if}
          {#if b.finished || b.kept}<span class="mark" title={b.finished ? "Finished" : "On this PC"}><Icon name={b.finished ? "check" : "kept"} size={15} /></span>{/if}
        </div>
      {/each}
    </div>
    {#if !list.length && !groups.length && !books.busy}<p class="s">{none}</p>{/if}
  {/if}
</div>

<style>
  .pick { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-bottom: 18px; }
  .pick .seg { align-self: center; }
  .one { display: flex; align-items: center; gap: 10px; margin: 0 0 14px -8px; }
  .one h2 { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .one .s { flex: none; margin: 0; }
  .find { width: min(100%, 320px); }
  .book { position: relative; container-type: inline-size; min-width: 0; }
  .bar { position: absolute; left: 8px; right: 8px; top: calc(100cqi - 12px); height: 4px; border-radius: 4px; overflow: hidden; background: #0009; pointer-events: none; }
  .bar i { display: block; height: 100%; border-radius: 4px; background: var(--highlight); }
  .mark.n { width: auto; min-width: 26px; padding: 0 8px; border-radius: 13px; font-size: var(--t5); font-weight: 700; }
  .mark { position: absolute; right: 8px; top: 8px; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; background: #000b; color: #fff; pointer-events: none; }
</style>
