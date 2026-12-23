<script lang="ts">
  import { api, art, fmt, type QueueItem } from "../api";
  import { go, player, saveUi, toast, ui } from "./state.svelte";
  import Icon from "./Icon.svelte";
  import VirtualList from "./VirtualList.svelte";

  let tab = $state<"up" | "history">("up");
  let list: VirtualList<QueueItem> | undefined = $state();
  let selId = $state<number | null>(null);
  let dragId = $state<number | null>(null);
  let overId = $state<number | null>(null);

  const ps = $derived(player.ps);
  const cur = $derived(ps?.current_index ?? -1);
  const now = $derived(cur >= 0 ? (player.queue[cur] ?? null) : null);
  // Upcoming = after the playing entry in playback order; history = entries already passed (nearest first).
  const upcoming = $derived(player.queue.slice(cur + 1));
  const history = $derived(cur > 0 ? player.queue.slice(0, cur).reverse() : []);
  // The app's own additions stand under a heading, which takes one row of the list.
  const cut = $derived(tab === "up" ? upcoming.findIndex((q) => q.similar) : -1);
  const HEAD = { id: -1 } as QueueItem;
  const items = $derived(tab !== "up" ? history : cut < 0 ? upcoming : [...upcoming.slice(0, cut), HEAD, ...upcoming.slice(cut)]);
  const rowOf = (i: number) => (cut >= 0 && i >= cut ? i + 1 : i);
  const playing = $derived(ps?.status === "playing");

  const idxOf = (id: number) => upcoming.findIndex((q) => q.id === id);
  /** Backend index (absolute, playback order) of upcoming position `i`. */
  const abs = (i: number) => cur + 1 + i;

  function moveBy(id: number, d: number) {
    const i = idxOf(id);
    const j = i + d;
    if (i < 0 || j < 0 || j >= upcoming.length) return;
    api.queueMove(id, abs(j));
    selId = id;
    queueMicrotask(() => list?.scrollToIndex(rowOf(j)));
  }
  function clearUpcoming() {
    if (!upcoming.length) return;
    ui.confirm = {
      title: "Clear up next?",
      body: `${upcoming.length} upcoming song${upcoming.length === 1 ? "" : "s"} will be removed from the queue. The current song keeps playing.`,
      action: "Clear",
      run: () => api.queueClearUpcoming(),
    };
  }
  function tabKeys(e: KeyboardEvent) {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    tab = tab === "up" ? "history" : "up";
    (e.currentTarget as HTMLElement).parentElement?.querySelectorAll("button")[tab === "up" ? 0 : 1]?.focus();
  }
  function onkey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.target !== e.currentTarget) return;
    if (tab !== "up" || !upcoming.length) return;
    let i = selId === null ? -1 : idxOf(selId);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const d = e.key === "ArrowDown" ? 1 : -1;
      if (e.altKey && i >= 0) return moveBy(selId!, d);
      const to = Math.max(0, Math.min(upcoming.length - 1, (i < 0 ? (d > 0 ? -1 : upcoming.length) : i) + d));
      selId = upcoming[to].id;
      list?.scrollToIndex(rowOf(to));
    } else if (e.key === "Enter" && selId !== null) api.queueSelect(selId);
    else if (e.key === "Delete" && selId !== null) {
      const next = upcoming[i + 1] ?? upcoming[i - 1];
      api.queueRemove(selId);
      selId = next?.id ?? null;
    }
  }
  function drop(i: number) {
    const from = dragId === null ? -1 : idxOf(dragId);
    if (from >= 0 && from !== i) api.queueMove(dragId!, abs(i));
    dragId = overId = null;
  }
  function addAgain(q: QueueItem) {
    api.queueAdd(q.track);
    toast("Added to the end of the queue");
  }
</script>

<aside class="panel" aria-label="Queue" style="width:min({ui.panelW}px, 100vw)">
  <div class="qtop">
    <div class="tabs" role="tablist" aria-label="Queue view">
      <button data-slot="raw" role="tab" onkeydown={tabKeys} tabindex={tab === "up" ? 0 : -1} aria-selected={tab === "up"} onclick={() => (tab = "up")}>Up next</button>
      <button data-slot="raw" role="tab" onkeydown={tabKeys} tabindex={tab === "history" ? 0 : -1} aria-selected={tab === "history"} onclick={() => (tab = "history")}>History</button>
    </div>
    <span class="grow"></span>
    {#if tab === "up" && upcoming.length}<button data-slot="raw" class="link" onclick={clearUpcoming}>Clear</button>{/if}
    <button data-slot="raw" class="ib" title="Close queue" aria-label="Close queue" onclick={() => { ui.queueOpen = false; saveUi(); }}><Icon name="close" size={18} /></button>
  </div>

  {#if now && tab === "up"}
    {#key now.id}<div class="qr np"><span class="cover s">{#if now.track.cover_url}<img src={art(now.track.cover_url, 44)} alt="" />{/if}</span>
      <div class="qt"><div class="t cut cur">{now.track.title}</div><div class="t4 cut">{now.track.artist_name}</div></div>
      <span class="eq" class:paused={!playing} aria-label={playing ? "Playing" : "Paused"} role="img"><i></i><i></i><i></i></span>
    </div>{/key}
  {/if}

  <div class="q" role="listbox" tabindex="0" data-keys="list" aria-label={tab === "up" ? "Up next" : "History"} onkeydown={onkey}>
    {#if !items.length}
      <div class="empty">
        {#if tab === "up"}
          <p>{now ? "Nothing is queued after this song." : "Your queue is empty."}</p>
          <button data-slot="raw" class="btn" onclick={() => go("search")}>Search music</button>
        {:else}
          <p>No songs have been played from this queue yet.</p>
        {/if}
      </div>
    {:else}
      {#key tab}
      <VirtualList bind:this={list} {items} rowHeight={58} key={(q) => q.id}>
        {#snippet row(q: QueueItem, at: number)}
          {@const i = cut >= 0 && at > cut ? at - 1 : at}
          {#if q.id === -1}
            <h3 class="head">Similar songs</h3>
          {:else if tab === "up"}
            <div
              class="qr" class:sel={q.id === selId} class:over={overId === q.id && dragId !== q.id}
              data-prepare={q.track.id}
              role="option" aria-selected={q.id === selId} tabindex="-1" draggable="true"
              ondragstart={(e) => { dragId = q.id; e.dataTransfer?.setData("text/plain", String(q.id)); }}
              ondragover={(e) => { e.preventDefault(); overId = q.id; }}
              ondrop={(e) => { e.preventDefault(); drop(i); }}
              ondragend={() => { dragId = overId = null; }}
              onclick={() => (selId = q.id)}
              ondblclick={(e) => { if (!(e.target as HTMLElement).closest("button")) api.queueSelect(q.id); }}
              onkeydown={() => {}}
            >
              <span class="cover s">{#if q.track.cover_url}<img src={art(q.track.cover_url, 44)} alt="" loading="lazy" decoding="async" />{/if}</span>
              <div class="qt"><div class="t cut">{q.track.title}</div><div class="t4 cut">{q.track.artist_name}</div></div>
              <span class="acts">
                <button data-slot="raw" class="ib sm" title="Move up" aria-label="Move {q.track.title} up" disabled={i === 0} onclick={(e) => { e.stopPropagation(); moveBy(q.id, -1); }}><Icon name="up" size={14} /></button>
                <button data-slot="raw" class="ib sm" title="Move down" aria-label="Move {q.track.title} down" disabled={i === upcoming.length - 1} onclick={(e) => { e.stopPropagation(); moveBy(q.id, 1); }}><Icon name="chevron" size={14} /></button>
                <button data-slot="raw" class="ib sm" title="Play now" aria-label="Play {q.track.title}" onclick={(e) => { e.stopPropagation(); api.queueSelect(q.id); }}><Icon name="play" size={14} /></button>
                <button data-slot="raw" class="ib sm" title="Remove from queue" aria-label="Remove {q.track.title}" onclick={(e) => { e.stopPropagation(); api.queueRemove(q.id); }}><Icon name="close" size={14} /></button>
              </span>
              {#if q.track.duration_s}<span class="t4 tm">{fmt(q.track.duration_s * 1000)}</span>{/if}
            </div>
          {:else}
            <div class="qr hist" data-prepare={q.track.id} role="option" aria-selected="false" tabindex="-1" ondblclick={(e) => { if (!(e.target as HTMLElement).closest("button")) api.queueSelect(q.id); }}>
              <span class="cover s">{#if q.track.cover_url}<img src={art(q.track.cover_url, 44)} alt="" loading="lazy" decoding="async" />{/if}</span>
              <div class="qt"><div class="t cut">{q.track.title}</div><div class="t4 cut">{q.track.artist_name}</div></div>
              <span class="acts">
                <button data-slot="raw" class="ib sm" title="Play again" aria-label="Play {q.track.title}" onclick={() => api.queueSelect(q.id)}><Icon name="play" size={14} /></button>
                <button data-slot="raw" class="ib sm" title="Add to end of queue" aria-label="Add {q.track.title} to queue" onclick={() => addAgain(q)}><Icon name="plus" size={14} /></button>
              </span>
              {#if q.track.duration_s}<span class="t4 tm">{fmt(q.track.duration_s * 1000)}</span>{/if}
            </div>
          {/if}
        {/snippet}
      </VirtualList>
      {/key}
    {/if}
  </div>
</aside>

<style>
  .panel { display: flex; flex-direction: column; min-height: 0; max-width: 100vw; }
  .qtop { display: flex; align-items: center; gap: 14px; padding: 12px 10px 10px 20px; }
  .grow { flex: 1; }
  .q { flex: 1; min-height: 0; padding: 0 10px; outline: none; }
  .q:focus-visible { outline: 2px solid var(--highlight); outline-offset: -2px; }
  .empty { padding: 14px 10px; }
  .empty p { margin: 0; font-size: var(--t4); color: var(--ink-2); }
  .qr { position: relative; display: flex; align-items: center; gap: 13px; height: 100%; padding: 0 10px; border-radius: var(--r-s); transition: background var(--motion-fast); }
  .qr:not(.np):hover, .qr.sel { background: var(--tone); }
  .qr.over { box-shadow: inset 0 2px 0 var(--highlight); }
  .head { display: flex; align-items: flex-end; height: 100%; margin: 0; padding: 0 10px 8px; font-size: var(--t3); font-weight: 700; }
  .np { flex: none; height: 58px; margin: 0 10px 6px; animation: arrive var(--motion-normal) var(--ease-out); }
  .cover { width: 44px; height: 44px; }
  .qt { flex: 1; min-width: 0; }
  .t { font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .t4 { line-height: 1.4; }
  .cur { color: var(--highlight); }
  .tm { flex: none; font-variant-numeric: tabular-nums; }
  .eq { display: inline-flex; flex: none; align-items: flex-end; gap: 2px; height: 14px; }
  .eq i { width: 3px; height: 100%; border-radius: 1px; background: var(--highlight); transform-origin: bottom; transition: transform var(--motion-normal); animation: eq 900ms ease-in-out infinite; }
  .eq i:nth-child(2) { animation-delay: -300ms; }
  .eq i:nth-child(3) { animation-delay: -600ms; }
  .eq.paused i { animation: none; transform: scaleY(.3); }
  :global(:root[data-fx="reduced"]) .eq i { animation: none; transform: scaleY(.6); }
  @keyframes eq { 0%, 100% { transform: scaleY(.25); } 50% { transform: scaleY(1); } }
  /* Actions take the place of the length on hover, so the row never shifts. */
  .acts { display: none; }
  .qr:is(:hover, .sel, :focus-within) .acts { display: flex; }
  .qr:is(:hover, .sel, :focus-within) .tm { display: none; }
</style>
