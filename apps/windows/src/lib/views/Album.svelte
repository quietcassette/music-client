<script lang="ts">
  import { api, art, type AlbumView } from "../../api";
  import { copyLink, fail, go, goBack, isPinned, playList, togglePin, ui } from "../state.svelte";
  import TrackTable from "../TrackTable.svelte";
  import Lead from "../Lead.svelte";
  import Icon from "../Icon.svelte";
  import { isLocal } from "../local.svelte";

  let { id }: { id: string } = $props();
  let v = $state<AlbumView | null>(null);
  let err = $state("");
  let retry = $state(0);
  $effect(() => {
    retry; id;
    v = null; err = "";
    api.albumView(id).then((r) => (v = r)).catch((e) => (err = String(e)));
  });
  // Album tracks carry no per-track cover: they share the album cover (same real artwork, also used by the player).
  const tracks = $derived((v?.tracks ?? []).map((t) => (t.cover_url || !v?.album.cover_url ? t : { ...t, cover_url: v.album.cover_url })));
  const rows = $derived(tracks.map((t, i) => ({ key: t.id + ":" + i, track: t })));
  const total = $derived.by(() => { const s = (v?.tracks ?? []).reduce((n, t) => n + (t.duration_s ?? 0), 0); const m = Math.round(s / 60); return s ? (m >= 60 ? Math.floor(m / 60) + " hr " + (m % 60) + " min" : m + " min") : ""; });
  async function toggleSave() {
    if (!v) return;
    if (ui.auth !== "authenticated") return fail("Import your session in Settings to save albums.");
    const want = !v.saved;
    v.saved = want;
    try { await api.setAlbumSaved(v.album, want); } catch (e) { v.saved = !want; fail(e); }
  }
</script>

<div class="page scroll">
  {#if err}<p class="retry" role="alert">{err} <button data-slot="raw" onclick={() => retry++}>Retry</button></p>{:else if !v}<div class="skel hero-skel" aria-busy="true" aria-label="Loading album"></div>{:else}
    <Lead kind="Album" title={v.album.title} cover={v.album.cover_url}>
      {#snippet subtitle()}
        {#if v!.album.artist_id}<a href="#artist" onclick={(e) => { e.preventDefault(); go("artist", v!.album.artist_id!); }}>{v!.album.artist_name}</a>{:else}{v!.album.artist_name}{/if}
        {v!.album.year ? " · " + v!.album.year : ""} · {v!.tracks.length} {v!.tracks.length === 1 ? "song" : "songs"}{total ? " · " + total : ""}
      {/snippet}
      <button data-slot="raw" class="btn main" data-prepare={tracks[0]?.id} disabled={!tracks.length} onclick={() => playList(tracks, 0, "album:" + id)}><Icon name="play" size={17} /> Play</button>
      <button data-slot="raw" class="ib" title="Shuffle" aria-label="Shuffle" disabled={!tracks.length} onclick={() => playList(tracks, 0, "album:" + id, true)}><Icon name="shuffle" /></button>
      {#if !isLocal(id)}<button data-slot="raw" class="ib" class:on={v.saved} aria-pressed={v.saved} title={v.saved ? "Remove from library" : "Save to library"} aria-label={v.saved ? "Remove from library" : "Save to library"} onclick={toggleSave}><Icon name="heart" filled={v.saved} /></button>{/if}
      <button data-slot="raw" class="ib" aria-label="More actions" title="More" onclick={(e) => { const b = (e.currentTarget as HTMLElement).getBoundingClientRect(); ui.menu = { x: b.left, y: b.bottom + 4, items: [{ label: isPinned("album", id) ? "Remove from Home shortcuts" : "Pin to Home shortcuts", run: () => togglePin({ kind: "album", id, title: v!.album.title, sub: v!.album.artist_name, img: v!.album.cover_url }) }, ...(isLocal(id) ? [] : [{ label: "Copy link", run: () => copyLink("album", id) }])] }; }}><Icon name="more" /></button>
    </Lead>
    <TrackTable {rows} context={"album:" + id} filterable={false} albumArtist={v.album.artist_name} />
  {/if}
</div>
