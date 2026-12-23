<script lang="ts">
  import { api, type ArtistView } from "../../api";
  import { copyLink, go, openPlaylist, playPlaylistMeta, fail, toast, isPinned, playEntity, playList, togglePin, ui } from "../state.svelte";
  import Lead from "../Lead.svelte";
  import Icon from "../Icon.svelte";
  import { isLocal } from "../local.svelte";
  import Card from "../Card.svelte";
  import SectionTitle from "../SectionTitle.svelte";
  import TrackTable from "../TrackTable.svelte";

  let { id }: { id: string } = $props();
  let v = $state<ArtistView | null>(null);
  let err = $state("");
  let retry = $state(0);
  $effect(() => {
    id; retry;
    v = null; err = "";
    api.artistView(id).then((r) => (v = r)).catch((e) => (err = String(e)));
  });
  let saved = $state(false);
  $effect(() => { if (!isLocal(id)) api.artistIsSaved(id).then((x) => (saved = x)).catch(() => {}); });
  async function toggleSub() {
    const next = !saved;
    try { await api.setArtistSaved({ id, name: v!.artist.name, avatar_url: v!.artist.avatar_url }, next); saved = next; toast(next ? "Subscribed" : "Unsubscribed"); } catch (e) { fail(e); }
  }
  const rows = $derived((v?.tracks ?? []).map((t, i) => ({ key: t.id + ":" + i, track: t })));
  const PREVIEW = 5;
  let allSongs = $state(false);
  $effect(() => { id; allSongs = false; });
</script>

<div class="page scroll">
  {#if err}<p class="retry" role="alert">{err} <button data-slot="raw" onclick={() => (retry++)}>Retry</button></p>{:else if !v}<div class="skel hero-skel" aria-busy="true"></div>{:else}
    <Lead kind="Artist" round icon="person" title={v.artist.name} cover={v.artist.avatar_url}>
      {#snippet subtitle()}{v!.tracks.length ? v!.tracks.length + (v!.tracks.length === 1 ? " song" : " songs") : ""}{v!.albums.length ? (v!.tracks.length ? " · " : "") + v!.albums.length + (v!.albums.length === 1 ? " album" : " albums") : ""}{/snippet}
      <button data-slot="raw" class="btn main" data-prepare={v.tracks[0]?.id} disabled={!v.tracks.length} onclick={() => playList(v!.tracks, 0, "artist:" + id)}><Icon name="play" size={17} /> Play</button>
      <button data-slot="raw" class="ib" title="Shuffle" aria-label="Shuffle" disabled={!v.tracks.length} onclick={() => playList(v!.tracks, 0, "artist:" + id, true)}><Icon name="shuffle" /></button>
      {#if ui.auth === "authenticated" && !isLocal(id)}<button data-slot="raw" class="btn" aria-pressed={saved} onclick={toggleSub}>{saved ? "Subscribed" : "Subscribe"}</button>{/if}
      <button data-slot="raw" class="ib" aria-label="More actions" title="More" onclick={(e) => { const b = (e.currentTarget as HTMLElement).getBoundingClientRect(); ui.menu = { x: b.left, y: b.bottom + 4, items: [{ label: isPinned("artist", id) ? "Remove from Home shortcuts" : "Pin to Home shortcuts", run: () => togglePin({ kind: "artist", id, title: v!.artist.name, sub: "Artist", img: v!.artist.avatar_url }) }, ...(isLocal(id) ? [] : [{ label: "Copy link", run: () => copyLink("artist", id) }])] }; }}><Icon name="more" /></button>
    </Lead>
    {#if v.tracks.length}
      <SectionTitle title="Songs">{#if rows.length > PREVIEW}<button data-slot="raw" class="link" aria-expanded={allSongs} onclick={() => (allSongs = !allSongs)}>{allSongs ? "Show fewer" : "Show all " + rows.length}</button>{/if}</SectionTitle>
      <TrackTable {rows} limit={allSongs ? Infinity : PREVIEW} context={"artist:" + id} filterable={false} />
    {/if}
    {#if v.albums.length}
      <SectionTitle title="Albums" />
      <div class="media-grid">{#each v.albums as a (a.id)}<Card title={a.title} sub={a.year ? String(a.year) : a.artist_name} img={a.cover_url} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}</div>
    {/if}
    {#if v.playlists.length}
      <SectionTitle title="Playlists" />
      <div class="media-grid">{#each v.playlists as p (p.id)}<Card title={p.title} img={p.thumbnail_url} onclick={() => openPlaylist(p)} onplay={() => playPlaylistMeta(p)} />{/each}</div>
    {/if}
    {#if !v.tracks.length && !v.albums.length && !v.playlists.length}<p>Nothing to show for this artist yet.</p>{/if}
  {/if}
</div>

