<script lang="ts">
  import { api, type Track } from "../../api";
  import { go, playList, ui } from "../state.svelte";
  import TrackTable from "../TrackTable.svelte";
  import Lead from "../Lead.svelte";
  import Icon from "../Icon.svelte";

  let tracks = $state<Track[]>([]);
  let loading = $state(true);
  let failed = $state(false);
  let request = 0;
  async function load() {
    const mine = ++request;
    try {
      const data = await api.liked();
      if (mine === request) { tracks = data; failed = false; }
    } catch { if (mine === request) failed = true; }
    finally { if (mine === request) loading = false; }
  }
  $effect(() => { ui.reload; void load(); });
  $effect(() => {
    const listener = api.onLibraryUpdated((k) => { if (k === "liked") void load(); });
    return () => { request++; void listener.then((off) => off()); };
  });
  const rows = $derived(tracks.map((t) => ({ key: t.id, track: t })));
</script>

<div class="page scroll">
  <Lead kind="Playlist" title="Liked songs" icon="heart">
    {#snippet subtitle()}{tracks.length ? tracks.length + " songs" : ""}{/snippet}
    <button data-slot="raw" class="btn main" data-prepare={tracks[0]?.id} disabled={!tracks.length} onclick={() => playList(tracks, 0, "liked")}><Icon name="play" size={17} /> Play</button>
    <button data-slot="raw" class="ib" title="Shuffle" aria-label="Shuffle" disabled={!tracks.length} onclick={() => playList(tracks, 0, "liked", true)}><Icon name="shuffle" /></button>
  </Lead>
  {#if ui.auth !== "authenticated"}<p class="note">Import your session in <button data-slot="raw" class="link" onclick={() => go("settings")}>Settings</button> to see liked songs.</p>{/if}
  {#if failed}<p class="retry" role="alert">Couldn’t refresh liked songs. <button data-slot="raw" onclick={load}>Retry</button></p>{/if}
  {#if loading}<p class="s">Loading…</p>{:else if !failed || rows.length}<TrackTable {rows} context="liked" empty="No liked songs yet." />{/if}
</div>
