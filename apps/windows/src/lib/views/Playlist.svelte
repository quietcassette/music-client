<script lang="ts">
  import { untrack } from "svelte";
  import { api, type PlaylistEntry } from "../../api";
  import { publicPlaylists, copyLink, fail, go, isPinned, lib, playList, refreshPlaylists, toast, togglePin, ui, type MenuItem } from "../state.svelte";
  import TrackTable, { type Row } from "../TrackTable.svelte";
  import Lead from "../Lead.svelte";
  import Icon from "../Icon.svelte";
  import { isLocal, local, refreshLists } from "../local.svelte";

  let { id }: { id: string } = $props();
  let entries = $state<PlaylistEntry[]>([]);
  let loading = $state(true);
  let renaming = $state(false);
  let renameInput = $state<HTMLInputElement>();
  $effect(() => { if (renaming) renameInput?.focus(); });
  let name = $state("");

  let desc = $state<string | null>(null);
  $effect(() => {
    ui.reload;
    let live = true;
    if (isLocal(id)) { desc = null; void refreshLists(); return; }
    api.playlistDescription(id).then(d => { if (live) desc = d; }).catch(() => {});
    return () => { live = false; };
  });
  const refresh = () => (isLocal(id) ? refreshLists() : refreshPlaylists());
  const meta = $derived(id === "local:pl:liked" ? { id, title: "Liked songs", owned: false, thumbnail_url: entries[0]?.track.cover_url ?? null, track_count: null } : (isLocal(id) ? local.lists : lib.playlists).find((p) => p.id === id) ?? publicPlaylists[id]);
  const owned = $derived(meta?.owned ?? false);
  const rows = $derived<Row[]>(entries.map((e) => ({ key: "e" + e.entry_id, track: e.track, entryId: e.entry_id })));
  const tracks = $derived(entries.map((e) => e.track));

  let failed = $state(false);
  let request = 0;
  async function load() {
    const mine = ++request;
    try {
      const data = await api.playlist(id);
      if (mine === request) { entries = data; failed = false; }
    } catch { if (mine === request) failed = true; }
    finally { if (mine === request) loading = false; }
  }
  $effect(() => {
    ui.reload;
    if (ui.auth === "authenticated" && untrack(() => !lib.playlists.length)) void refreshPlaylists();
    void load();
  });
  $effect(() => {
    const key = "playlist:" + id;
    const listener = api.onLibraryUpdated((k) => { if (k === key) void load(); });
    return () => { request++; void listener.then((off) => off()); };
  });

  async function remove(r: Row) {
    if (r.entryId === undefined) return;
    const before = entries;
    entries = entries.filter((e) => e.entry_id !== r.entryId); // exactly this entry, not every copy
    try { await api.playlistRemove(id, r.entryId); } catch (e) { entries = before; fail(e); }
  }
  async function move(r: Row, to: number) {
    if (r.entryId === undefined) return;
    const before = entries;
    const from = entries.findIndex((e) => e.entry_id === r.entryId);
    if (from < 0 || to < 0 || to >= entries.length) return;
    const next = [...entries];
    const [it] = next.splice(from, 1);
    next.splice(to, 0, it);
    entries = next;
    try { await api.playlistMove(id, r.entryId, to); } catch (e) { entries = before; fail(e); }
  }
  async function rename() {
    if (!renaming) return;
    const t = name.trim();
    renaming = false;
    if (!t || t === meta?.title) return;
    try { await api.playlistRename(id, t); await refresh(); toast("Renamed"); } catch (e) { fail(e); }
  }
  function moreMenu(e: MouseEvent) {
    const b = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const items: MenuItem[] = [{ label: isPinned("playlist", id) ? "Remove from Home shortcuts" : "Pin to Home shortcuts", run: () => togglePin({ kind: "playlist", id, title: meta?.title ?? "Playlist", sub: entries.length ? entries.length + " songs" : "Playlist", img: meta?.thumbnail_url ?? null }) }, ...(isLocal(id) ? [] : [{ label: "Copy link", run: () => copyLink("playlist", id) }])];
    if (owned) items.push({ sep: true, label: "" }, { label: "Rename", run: () => { name = meta?.title ?? ""; renaming = true; } }, { label: "Delete playlist", run: del });
    ui.menu = { x: b.left, y: b.bottom + 4, items };
  }
  function del() {
    ui.confirm = {
      title: "Delete playlist?",
      body: `“${meta?.title ?? "This playlist"}” will be permanently deleted${isLocal(id) ? "" : " from your YouTube Music account"}. This cannot be undone.${isLocal(id) ? " Your files stay." : ""}`,
      action: "Delete",
      run: async () => {
        try { await api.playlistDelete(id); await refresh(); toast("Playlist deleted"); if (isLocal(id)) local.tab = "playlists"; go(isLocal(id) ? "local" : "playlists", undefined, false); } catch (e) { fail(e); }
      },
    };
  }
</script>

<div class="page scroll">
  <Lead kind="Playlist" title={meta?.title ?? "Playlist"} cover={meta?.thumbnail_url ?? null} >
    {#snippet titleSlot()}
      {#if renaming}
        <input bind:this={renameInput} type="text" class="rn" aria-label="Playlist name" bind:value={name} onkeydown={(e) => { if (e.key === "Enter") rename(); if (e.key === "Escape") renaming = false; }} onblur={rename} />
      {:else}<h1 class="name" title={meta?.title}>{meta?.title ?? "Playlist"}</h1>{/if}
    {/snippet}
    {#snippet subtitle()}{entries.length ? entries.length + (entries.length === 1 ? " song" : " songs") : ""}{#if desc}<p title={desc}>{desc}</p>{/if}{/snippet}
    <button data-slot="raw" class="btn main" data-prepare={tracks[0]?.id} disabled={!entries.length} onclick={() => playList(tracks, 0, "playlist:" + id)}><Icon name="play" size={17} /> Play</button>
    <button data-slot="raw" class="ib" title="Shuffle" aria-label="Shuffle" disabled={!entries.length} onclick={() => playList(tracks, 0, "playlist:" + id, true)}><Icon name="shuffle" /></button>
    <button data-slot="raw" class="ib" aria-label="More actions" title="More" onclick={moreMenu}><Icon name="more" /></button>
  </Lead>
  {#if failed}<p class="retry" role="alert">Couldn’t refresh this playlist. <button data-slot="raw" onclick={load}>Retry</button></p>{/if}
  {#if loading}<p class="s">Loading…</p>{:else if !failed || rows.length}
      <TrackTable {rows} context={"playlist:" + id} playlist={{ id, owned }} onremove={remove} onmove={move} empty={meta ? "This playlist is empty." : "Nothing to show: this playlist could not be loaded."} />
  {/if}
</div>

<style>.rn { width: min(100%, 520px); height: 52px; margin: 6px 0; font-size: var(--t2); font-weight: 700; }</style>
