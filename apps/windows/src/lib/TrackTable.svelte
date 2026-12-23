<script lang="ts">
  import { beat } from "./theme.svelte";
  import Icon from "./Icon.svelte";
  import { api, art, fmt, type Track } from "../api";
  import { fail, go, lib, likes, copyLink, player, playList, toast, toggleLike, ui, type MenuItem } from "./state.svelte";
  import VirtualList from "./VirtualList.svelte";
  import { isLocal, local, refreshLists } from "./local.svelte";

  export interface Row { key: string; track: Track; entryId?: number }

  let {
    rows,
    context,
    playlist = null,
    filterable = true,
    albumArtist = null,
    limit = Infinity,
    onremove,
    onmove,
    empty = "Nothing here yet.",
  }: {
    rows: Row[];
    context: string;
    playlist?: { id: string; owned: boolean } | null;
    filterable?: boolean;
    /** Set on album pages: numbers replace the repeated cover, and the album (and a matching artist) column is dropped. */
    albumArtist?: string | null;
    /** Show only the first rows. Playing one still queues the whole list. */
    limit?: number;
    onremove?: (r: Row) => void;
    onmove?: (r: Row, newIndex: number) => void;
    empty?: string;
  } = $props();

  type SortKey = "default" | "title" | "artist" | "album" | "duration";
  let sortKey = $state<SortKey>("default");
  let desc = $state(false);
  let filter = $state("");
  let sel = $state(0);
  let list: VirtualList<Row> | undefined = $state();
  let host: HTMLDivElement | undefined = $state();

  // Sorting/filtering is a view over the rows; it never touches the saved order (16.5).
  const view = $derived.by(() => {
    let v = rows;
    const q = filter.trim().toLowerCase();
    if (q) v = v.filter((r) => (r.track.title + " " + r.track.artist_name + " " + (r.track.album_title ?? "")).toLowerCase().includes(q));
    if (sortKey !== "default") {
      const k = sortKey;
      const val = (r: Row) => (k === "title" ? r.track.title : k === "artist" ? r.track.artist_name : k === "album" ? r.track.album_title ?? "" : r.track.duration_s ?? 0);
      v = [...v].sort((a, b) => {
        const x = val(a), y = val(b);
        const c = typeof x === "number" ? x - (y as number) : String(x).localeCompare(String(y), undefined, { sensitivity: "base" });
        return desc ? -c : c;
      });
    }
    return v;
  });
  const reorderable = $derived(!!playlist?.owned && sortKey === "default" && !filter.trim());
  const tracks = $derived(view.map((r) => r.track));
  const visible = $derived(view.length > limit ? view.slice(0, limit) : view);
  const album = $derived(albumArtist !== null);
  const soloArtist = $derived(album && rows.every((r) => r.track.artist_name === albumArtist));
  // Track numbers follow the album, not the current sort.
  const numbers = $derived(album ? new Map(rows.map((r, i) => [r.key, i + 1])) : null);

  const nowId = $derived(player.ps?.track?.id);
  const playing = $derived(["playing", "buffering", "seeking"].includes(player.ps?.status ?? ""));
  const active = $derived(playing || player.ps?.status === "paused");
  const HEAD = 0; // the column names scroll away with the page

  let dragKey = $state<string | null>(null);
  let overKey = $state<string | null>(null);
  const dragFrom = $derived(dragKey === null ? -1 : view.findIndex((x) => x.key === dragKey));
  function drop(i: number) {
    const r = view.find((x) => x.key === dragKey);
    if (reorderable && r && view[i]?.key !== dragKey) onmove?.(r, i);
    dragKey = overKey = null;
  }

  function setSort(k: SortKey) {
    if (sortKey !== k) { sortKey = k; desc = false; }
    else if (!desc) desc = true;
    else { sortKey = "default"; desc = false; }
    sel = 0;
    list?.toStart();
  }
  const arrow = (k: SortKey) => (sortKey === k ? (desc ? " ▼" : " ▲") : "");

  function playAt(i: number) {
    // One song from a list of results is just that song, with similar ones behind it. Albums and playlists play on.
    if (context === "search" || context === "history") api.playSingle(tracks[i]);
    else playList(tracks, i, context);
  }
  /** Play button on a row: the song already loaded toggles instead of starting over. */
  function press(i: number) {
    if (view[i].track.id === nowId && active) api.transport("toggle");
    else playAt(i);
  }
  function select(e: MouseEvent, i: number) {
    sel = i;
    // Rows are not tab stops, so hand focus to the grid: arrow keys then continue from the clicked row.
    if (!(e.target as HTMLElement).closest("button,a")) host?.focus({ preventScroll: true });
  }

  function onkey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.target !== e.currentTarget) return;
    const n = visible.length;
    if (!n) return;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const d = e.key === "ArrowDown" ? 1 : -1;
      if (e.altKey && reorderable) {
        const r = view[sel];
        const to = sel + d;
        if (r && to >= 0 && to < n) { onmove?.(r, to); sel = to; }
        return;
      }
      sel = Math.max(0, Math.min(n - 1, sel + d));
      list?.scrollToIndex(sel);
    } else if (e.key === "Enter") {
      e.preventDefault();
      playAt(Math.min(sel, n - 1));
    } else if (e.key === "Delete" && playlist?.owned && onremove && view[sel]) {
      onremove(view[sel]);
    }
  }

  async function addToPlaylist(pid: string, t: Track) {
    try {
      await api.playlistAdd(pid, t);
      toast("Added to playlist");
      if (isLocal(pid)) void refreshLists();
    } catch (e) { fail(e); }
  }

  function openMenu(e: MouseEvent, r: Row, i: number) {
    e.stopPropagation();
    const t = r.track;
    // Own files go into playlists of own files; the others live in the YouTube account.
    const mine = isLocal(t.id);
    const owned = (mine ? local.lists : lib.playlists).filter((p) => p.owned && p.id !== playlist?.id);
    const items: MenuItem[] = [
      { label: "Play next", run: () => api.queuePlayNext(t) },
      { label: "Add to queue", run: () => api.queueAdd(t) },
      { label: "Add to playlist", sub: owned.length ? owned.map((p) => ({ label: p.title, run: () => addToPlaylist(p.id, t) })) : [{ label: mine ? "No playlists yet: make one under Local files" : "No editable playlists", disabled: true }] },
      { sep: true, label: "" },
      { label: "Go to artist", disabled: !t.artist_id, run: () => t.artist_id && go("artist", t.artist_id) },
      { label: "Go to album", disabled: !t.album_id, run: () => t.album_id && go("album", t.album_id) },
      mine ? { label: "Show in Explorer", run: () => api.localReveal(t.id).catch(fail) } : { label: "Copy YouTube Music link", run: () => copyLink("track", t.id) },
    ];
    if (reorderable && onmove) items.push(
      { sep: true, label: "" },
      { label: "Move to top", disabled: i === 0, run: () => onmove(r, 0) },
      { label: "Move up", disabled: i === 0, run: () => onmove(r, i - 1) },
      { label: "Move down", disabled: i === view.length - 1, run: () => onmove(r, i + 1) },
    );
    if (playlist?.owned && onremove) items.push({ sep: true, label: "" }, { label: "Remove from playlist", run: () => onremove(r) });
    const b = (e.currentTarget as HTMLElement).getBoundingClientRect();
    ui.menu = { x: b.left, y: b.bottom, items };
    sel = i;
  }
</script>

<div class="table" class:album class:solo={soloArtist} bind:this={host} role="grid" tabindex="0" data-keys="list" onkeydown={onkey}>
  {#if filterable && rows.length}
    <div class="thead trow">
      <span></span>
      <span class="sorts"><button data-slot="raw" class="th" onclick={() => setSort("title")}>Title{arrow("title")}</button><button data-slot="raw" class="th" onclick={() => setSort("artist")}>Artist{arrow("artist")}</button></span>
      <button data-slot="raw" class="th c-album" onclick={() => setSort("album")}>Album{arrow("album")}</button>
      <button data-slot="raw" class="th c-dur" onclick={() => setSort("duration")}>Time{arrow("duration")}</button>
      <span class="c-act"><input data-slot="input" class="filter" type="text" placeholder="Filter" aria-label="Filter songs" bind:value={filter} oninput={() => { sel = 0; list?.toStart(); }} /></span>
    </div>
  {/if}
  {#if !rows.length}
    <p class="s pad">{empty}</p>
  {:else if !view.length}
    <p class="s pad">No songs match the filter.</p>
  {:else}
    <div class="body">
      <VirtualList bind:this={list} items={visible} rowHeight={58} key={(r) => r.key} outer stickyTop={HEAD}>
        {#snippet row(r: Row, i: number)}
          {@const current = r.track.id === nowId}
          {@const liked = likes.has(r.track.id)}
          <!-- Keyboard use is handled by the grid itself (arrows/Enter on the focused table); rows are pointer shortcuts. -->
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div
            class="trow"
            data-prepare={current ? undefined : r.track.id}
            class:current
            class:sel={i === sel}
            role="row"
            tabindex="-1"
            class:over={overKey === r.key && dragKey !== r.key}
            class:below={dragFrom < i}
            draggable={reorderable}
            ondragstart={(e) => { dragKey = r.key; e.dataTransfer?.setData("text/plain", r.track.title); }}
            ondragover={(e) => { if (dragKey) { e.preventDefault(); overKey = r.key; } }}
            ondrop={(e) => { e.preventDefault(); drop(i); }}
            ondragend={() => { dragKey = overKey = null; }}
            onclick={(e) => select(e, i)}
            ondblclick={(e) => { if (!(e.target as HTMLElement).closest("button,a")) playAt(i); }}
          >
            <button data-slot="raw" class="thumb" class:num={album} title={current && playing ? "Pause" : "Play"} aria-label="{current && playing ? 'Pause' : 'Play'} {r.track.title}" onclick={() => press(i)}>
              {#if numbers}<span class="no">{numbers.get(r.key)}</span>
              {:else}<span class="cover s">{#if r.track.cover_url}<img src={art(r.track.cover_url, 44)} alt="" loading="lazy" decoding="async" draggable="false" />{/if}</span>{/if}
              <span class="veil"><Icon name={current && playing ? "pause" : "play"} size={17} /></span>
            </button>
            <span class="who">
              <span class="t cut">{r.track.title}</span>
              <span class="s cut c-artist">{#if r.track.artist_id}<a href="#artist" onclick={(e) => { e.preventDefault(); go("artist", r.track.artist_id!); }}>{r.track.artist_name}</a>{:else}{r.track.artist_name}{/if}</span>
            </span>
            <span class="c-album s">
              {#if r.track.album_id}<a href="#album" onclick={(e) => { e.preventDefault(); go("album", r.track.album_id!); }}>{r.track.album_title ?? ""}</a>{:else}{r.track.album_title ?? ""}{/if}
            </span>
            <span class="c-dur s">{r.track.duration_s ? fmt(r.track.duration_s * 1000) : ""}</span>
            <span class="c-act acts">
              <button data-slot="raw" class="ib sm ghost" class:liked title={liked ? "Unlike" : "Like"} aria-label="{liked ? 'Unlike' : 'Like'} {r.track.title}" aria-pressed={liked} onclick={(e) => { if (!liked) beat(e); toggleLike(r.track); }}><Icon name="heart" size={18} filled={liked} /></button>
              <button data-slot="raw" class="ib sm ghost" title="Play next" aria-label="Play next" onclick={() => api.queuePlayNext(r.track)}><Icon name="playnext" size={18} /></button>
              <button data-slot="raw" class="ib sm ghost" title="Add to queue" aria-label="Add to queue" onclick={() => api.queueAdd(r.track)}><Icon name="plus" size={18} /></button>
              <button data-slot="raw" class="ib sm ghost" title="More" aria-label="More actions" onclick={(e) => openMenu(e, r, i)}><Icon name="more" size={18} /></button>
            </span>
          </div>
        {/snippet}
      </VirtualList>
    </div>
    {#if playlist?.owned && !reorderable}<p class="s hint">Clear the filter or sort to reorder this playlist.</p>{/if}
  {/if}
</div>

<style>
  .table { display: block; container-type: inline-size; margin: 0 -10px; outline: none; }
  .table:focus-visible .trow.sel { box-shadow: inset 0 0 0 2px var(--highlight); }
  .pad { padding: 14px 10px; }
  .hint { padding: 6px 10px; }
  .trow { display: grid; grid-template-columns: 44px minmax(100px, 5fr) minmax(70px, 3fr) 52px 140px; align-items: center; gap: 14px; height: 100%; padding: 0 10px; border-radius: var(--r-s); user-select: none; transition: background var(--motion-fast); }
  .trow:not(.thead):hover, .table:focus .trow.sel { background: var(--tone); }
  .trow.over { box-shadow: inset 0 2px 0 var(--highlight); }
  .trow.over.below { box-shadow: inset 0 -2px 0 var(--highlight); } /* moving down lands after this row */
  .trow.current .t { color: var(--highlight); }
  .thead { height: 40px; margin-bottom: 4px; }
  .sorts { display: flex; gap: 18px; }
  .th { font-size: var(--t4); font-weight: 600; text-align: left; color: var(--ink-3); }
  .th:hover { color: var(--ink); }
  .filter { width: 100%; height: 32px; }
  .who { min-width: 0; }
  .t { display: block; font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .s { font-size: var(--t4); line-height: 1.4; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .c-artist { display: block; }
  .s a { color: inherit; text-decoration: none; }
  .s a:hover { color: var(--ink); text-decoration: underline; }
  .c-dur { text-align: right; font-variant-numeric: tabular-nums; }
  .thumb, .thumb .cover { position: relative; width: 44px; height: 44px; }
  .veil { position: absolute; inset: 0; display: grid; place-items: center; border-radius: var(--r-s); color: #fff; background: #0a09148c; opacity: 0; transition: opacity var(--motion-fast); }
  .trow:hover .veil, .trow.current .veil, .thumb:focus-visible .veil { opacity: 1; }
  .no { display: block; line-height: 44px; text-align: center; font-size: var(--t3); font-variant-numeric: tabular-nums; color: var(--ink-2); }
  .num .veil { background: none; }
  .current .num .veil { color: var(--highlight); }
  .trow:hover .no, .trow.current .no, .num:focus-visible .no { visibility: hidden; }
  .acts { display: flex; justify-content: flex-end; }
  .acts .ghost { opacity: 0; transition: opacity var(--motion-fast), background var(--motion-fast), color var(--motion-fast), scale var(--motion-fast) var(--ease-out); }
  /* A like is information, not only an action, so it stays visible at rest. */
  .trow:hover .ghost, .table:focus .trow.sel .ghost, .trow:focus-within .ghost, .acts .ghost.liked { opacity: 1; }
  .ghost.liked { color: var(--highlight); }
  /* An album page says the album, and the artist unless a song has another one. */
  .album .trow { grid-template-columns: 44px minmax(100px, 1fr) 52px 140px; }
  .album .c-album, .solo .c-artist { display: none; }
  @container (max-width: 700px) {
    .trow { grid-template-columns: 44px minmax(80px, 1fr) 52px 140px; }
    .c-album { display: none; }
  }
  @container (max-width: 520px) {
    .trow, .album .trow { grid-template-columns: 44px minmax(0, 1fr) 72px; gap: 10px; }
    .c-dur { display: none; }
    .acts [title="Play next"], .acts [title="Add to queue"] { display: none; }
  }
</style>
