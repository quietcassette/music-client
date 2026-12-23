<script lang="ts">
  import { api } from "../../api";
  import { fail, go, lib, playEntity, toast, ui } from "../state.svelte";
  import Card from "../Card.svelte";
  import PageHead from "../PageHead.svelte";

  let creating = $state(false);
  let title = $state("");
  let busy = $state(false);
  let failed = $state(false);
  let loading = $state(true);
  let request = 0;
  async function load() {
    const mine = ++request;
    loading = true;
    try {
      const lists = await api.playlists();
      if (mine === request) { lib.playlists = lists; failed = false; }
    } catch { if (mine === request) failed = true; }
    finally { if (mine === request) loading = false; }
  }
  $effect(() => { ui.reload; void load(); return () => { request++; }; });

  function focusName(node: HTMLInputElement) { node.focus(); }
  async function create() {
    const t = title.trim();
    if (!t || busy) return;
    busy = true;
    try {
      const id = await api.playlistCreate(t);
      title = ""; creating = false;
      await load();
      toast("Playlist created");
      go("playlist", id);
    } catch (e) { fail(e); }
    busy = false;
  }
</script>

<div class="page scroll">
  <PageHead title="Playlists">
    {#if creating}
      <input type="text" class="name" use:focusName placeholder="Playlist name" aria-label="Playlist name" bind:value={title} onkeydown={(e) => { if (e.key === "Enter") create(); if (e.key === "Escape") creating = false; }} />
      <button data-slot="raw" class="btn main" disabled={!title.trim() || busy} onclick={create}>Create</button>
    {:else}<button data-slot="raw" class="btn main" disabled={ui.auth !== "authenticated"} onclick={() => (creating = true)}>New playlist</button>{/if}
  </PageHead>
  {#if ui.auth !== "authenticated"}<p class="notice">Sign in to manage playlists. <button data-slot="raw" class="btn" onclick={() => go("settings")}>Open settings</button></p>{/if}
  {#if failed}<p class="retry" role="alert">Couldn’t refresh playlists. <button data-slot="raw" disabled={loading} onclick={load}>Retry</button></p>
  {:else if !lib.playlists.length}<p>{loading ? "Loading playlists…" : "No playlists yet."}</p>{/if}
  <div class="media-grid">
    {#each lib.playlists as p (p.id)}<Card title={p.title} onplay={() => playEntity("playlist", p.id)} sub={p.track_count == null ? "Playlist" : p.track_count.toLocaleString() + (p.track_count === 1 ? " song" : " songs")} img={p.thumbnail_url} onclick={() => go("playlist", p.id)} />{/each}
  </div>
</div>

<style>.name { width: 240px; }</style>
