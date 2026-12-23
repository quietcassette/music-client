<script lang="ts">
  import { findBooks, stateOf } from "./books.svelte";
  // Ctrl+K quick search (UI_POLISH_SPEC 6). Mounted only while open, so it makes no requests when closed.
  import { onMount } from "svelte";
  import { api, art, type SearchResults, type Track } from "../api";
  import { openPlaylist, isMusicLink, commitSearch, go, loadSearchHistory, newTicket, onQueryInput, playEntity, search, ui } from "./state.svelte";
  import Icon from "./Icon.svelte";

  type Item = { key: string; label: string; sub: string; img: string | null; round?: boolean; icon?: string; act: () => void; hint: string };

  let q = $state("");
  let r = $state<SearchResults | null>(null);
  let own = $state<Track[]>([]);
  let pending = $state(false);
  let err = $state("");
  let sel = $state(0);
  let input: HTMLInputElement;
  let list: HTMLElement;
  let ticket = 0;
  let timer = 0;
  const opener = document.activeElement as HTMLElement | null;

  onMount(() => {
    input.focus();
    loadSearchHistory();
    return () => { clearTimeout(timer); ticket = 0; opener?.focus?.(); };
  });

  function close() { ui.quick = false; }
  function fullResults(text: string) {
    close();
    if (isMusicLink(text)) go("search");
    onQueryInput(text);
    commitSearch();
  }

  function oninput(e: Event) {
    q = (e.currentTarget as HTMLInputElement).value;
    clearTimeout(timer);
    sel = 0; err = "";
    const t = q.trim();
    r = null; own = []; pending = false; ticket = 0;
    if (!t || isMusicLink(t)) return;
    timer = window.setTimeout(() => run(t), 220);
  }
  function run(t: string) {
    const my = (ticket = newTicket());
    api.searchLocal(t, my).then((x) => { if (my === ticket) r = x; }).catch(() => {});
    api.localSearch(t).then((x) => { if (my === ticket) own = x.tracks; }).catch(() => {});
    pending = true;
    api.searchRemote(t, my)
      .then((x) => { if (my === ticket && x) r = x; })
      .catch((e) => { if (my === ticket) err = String(e); })
      .finally(() => { if (my === ticket) pending = false; });
  }

  const T = 4, A = 3, AL = 3, P = 2;
  const items = $derived.by<Item[]>(() => {
    const t = q.trim();
    const out: Item[] = [];
    if (!t) {
      for (const h of search.history.slice(0, 8)) out.push({ key: "h:" + h, label: h, sub: "Recent search", img: null, icon: "search", hint: "Search", act: () => fullResults(h) });
      return out;
    }
    if (isMusicLink(t)) return [{ key: "link", label: t, sub: "Open music link", img: null, icon: "link", hint: "Enter", act: () => fullResults(t) }];
    out.push({ key: "full", label: `Search for “${t}”`, sub: "Show all results", img: null, icon: "search", hint: "Enter", act: () => fullResults(t) });
    for (const b of findBooks(t, 3)) out.push({ key: "b:" + b.id, label: b.title, sub: "Audiobook · " + stateOf(b), img: b.cover_url, hint: "Open", act: () => { close(); go("book", b.id); } });
    if (!r) return out;
    for (const s of own.slice(0, 3)) out.push({ key: "l:" + s.id, label: s.title, sub: "On this PC · " + s.artist_name, img: s.cover_url, hint: "Play", act: () => { close(); api.playSingle(s); } });
    for (const a of r.artists.slice(0, A)) out.push({ key: "a:" + a.id, label: a.name, sub: "Artist", img: a.avatar_url, round: true, hint: "Open", act: () => { close(); go("artist", a.id); } });
    for (const a of r.albums.slice(0, AL)) out.push({ key: "al:" + a.id, label: a.title, sub: "Album · " + a.artist_name, img: a.cover_url, hint: "Open", act: () => { close(); go("album", a.id); } });
    for (const p of r.playlists.slice(0, P)) out.push({ key: "p:" + p.id, label: p.title, sub: "Playlist", img: p.thumbnail_url, hint: "Open", act: () => { close(); openPlaylist(p); } });
    for (const s of r.tracks.slice(0, T)) out.push({ key: "t:" + s.id, label: s.title, sub: "Song · " + s.artist_name, img: s.cover_url, hint: "Play", act: () => { close(); api.playSingle(s as Track); } });
    return out;
  });

  function onkey(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); close(); return; }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!items.length) return;
      sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
      queueMicrotask(() => list?.querySelector<HTMLElement>(".on")?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "Enter") {
      e.preventDefault();
      items[Math.min(sel, items.length - 1)]?.act();
    } else if (e.key === "Tab") {
      e.preventDefault(); // keep focus in the dialog
    }
  }
  // Enter plays the highlighted song, so have its link ready.
  $effect(() => {
    const k = items[sel]?.key ?? "";
    if (!k.startsWith("t:")) return;
    const t = window.setTimeout(() => void api.prepareTrack(k.slice(2)).catch(() => {}), 250);
    return () => clearTimeout(t);
  });
</script>

<div class="scrim" role="presentation" onmousedown={(e) => { if (e.target === e.currentTarget) close(); }}>
  <div class="dlg float" role="dialog" aria-modal="true" aria-label="Quick search">
    <div class="ask">
      <Icon name="search" size={20} />
      <input data-slot="input" bind:this={input} value={q} {oninput} onkeydown={onkey} type="text" role="combobox" aria-expanded="true" aria-controls="qs-list" aria-activedescendant={items[sel] ? "qs-" + sel : undefined} autocomplete="off" spellcheck="false" placeholder="Search music or paste a link" aria-label="Quick search" />
    </div>
    <ul id="qs-list" role="listbox" bind:this={list}>
      {#if !q.trim()}<li class="h" role="presentation">{items.length ? "Recent searches" : "Type to search. Your recent searches will show here."}</li>{/if}
      {#each items as it, i (it.key)}
        <li role="option" id="qs-{i}" aria-selected={i === sel} data-prepare={it.key.startsWith("t:") ? it.key.slice(2) : undefined}>
          <button data-slot="raw" class="it" class:on={i === sel} tabindex="-1" onmousemove={() => (sel = i)} onclick={it.act}>
            {#if it.icon}<span class="ic"><Icon name={it.icon} size={18} /></span>
            {:else}<span class="cover s" class:round={it.round}>{#if it.img}<img src={art(it.img, 44)} alt="" />{/if}</span>{/if}
            <span class="tx"><span class="t cut">{it.label}</span><span class="t4 cut">{it.sub}</span></span>
            <span class="t4 hint">{it.hint}</span>
          </button>
        </li>
      {/each}
      {#if q.trim() && pending && !r}<li class="h" role="presentation">Searching…</li>{/if}
      {#if q.trim() && err && !r}<li class="h err" role="presentation">Search failed. Enter still opens the full results page.</li>{/if}
      {#if q.trim() && r && !pending && !err && items.length === 1}<li class="h" role="presentation">No quick results.</li>{/if}
    </ul>
  </div>
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 60; display: flex; align-items: flex-start; justify-content: center; padding-top: 12vh; background: #0b090dad; animation: show var(--motion-normal) var(--ease-out); }
  .dlg { display: flex; flex-direction: column; width: min(620px, calc(100vw - 32px)); max-height: 70vh; overflow: hidden; }
  .ask { display: flex; align-items: center; gap: 13px; height: 62px; padding: 0 21px; color: var(--ink-2); }
  .ask input { flex: 1; height: 100%; padding: 0; border-radius: 0; background: none; font-size: var(--t2); font-weight: 600; letter-spacing: -.02em; }
  ul { flex: 1; min-height: 0; margin: 0; padding: 0 10px 10px; overflow-y: auto; list-style: none; }
  .h { padding: 8px 11px 14px; font-size: var(--t4); color: var(--ink-2); }
  .it { display: flex; align-items: center; gap: 13px; width: 100%; height: 58px; padding: 0 11px; border-radius: var(--r-s); text-align: left; }
  .it.on { background: var(--tone); }
  .cover, .ic { flex: none; width: 44px; height: 44px; }
  .ic { display: grid; place-items: center; color: var(--ink-2); }
  .tx { flex: 1; min-width: 0; }
  .t, .tx .t4 { display: block; }
  .t { font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .hint { opacity: 0; }
  .it.on .hint { opacity: 1; }
</style>
