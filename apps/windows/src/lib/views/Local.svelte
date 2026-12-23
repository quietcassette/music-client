<script lang="ts">
  // Local files: the music on this PC. A place of its own; albums, artists, playlists and the player are the same as everywhere.
  import { onMount } from "svelte";
  import { api, type Album, type Artist, type LocalFolder, type Track } from "../../api";
  import { fail, go, playEntity, playList, toast, ui } from "../state.svelte";
  import { initLocal, local, lookAgain, refreshLists } from "../local.svelte";
  import Card from "../Card.svelte";
  import Icon from "../Icon.svelte";
  import PageHead from "../PageHead.svelte";
  import Tabs from "../Tabs.svelte";
  import TrackTable from "../TrackTable.svelte";

  let albums = $state<Album[]>([]);
  let artists = $state<Artist[]>([]);
  let songs = $state<Track[]>([]);
  let folder = $state<LocalFolder | null>(null);
  let filter = $state("");
  let suggestion = $state<string | null>(null);
  let naming = $state(false);
  let name = $state("");
  let ready = $state(false);

  onMount(() => { void initLocal().then(() => (ready = true)); lookAgain(); api.localSuggestion().then((s) => (suggestion = s)).catch(() => {}); });

  let run = 0;
  $effect(() => {
    void local.rev;
    const tab = local.tab, path = local.folder, mine = ++run;
    const put = <T,>(p: Promise<T>, f: (v: T) => void) => p.then((v) => { if (mine === run) f(v); }).catch(() => { if (mine === run && tab === "folders" && path) local.folder = null; });
    if (tab === "albums") put(api.localAlbums(), (v) => (albums = v));
    else if (tab === "artists") put(api.localArtists(), (v) => (artists = v));
    else if (tab === "songs") put(api.localTracks(), (v) => (songs = v));
    else if (tab === "folders") put(api.localFolder(path), (v) => (folder = v));
    else void refreshLists();
  });

  const f = $derived(filter.trim().toLowerCase());
  const has = (...t: (string | null)[]) => !f || f.split(/\s+/).every((w) => t.some((x) => x?.toLowerCase().includes(w)));
  const shownAlbums = $derived(albums.filter((a) => has(a.title, a.artist_name, a.year ? String(a.year) : null)));
  const shownArtists = $derived(artists.filter((a) => has(a.name)));
  const rows = (t: Track[]) => t.map((x, i) => ({ key: x.id + ":" + i, track: x }));
  /** Large collections are drawn in portions as the page is scrolled. */
  let limit = $state(120);
  $effect(() => { void [local.tab, f]; limit = 120; });
  function more(el: HTMLElement) {
    const o = new IntersectionObserver((e) => { if (e[0].isIntersecting) limit += 180; }, { rootMargin: "900px" });
    o.observe(el);
    return { destroy: () => o.disconnect() };
  }

  async function add(path: string | null) { try { if (await api.localAddFolder(path)) toast("Reading your files…"); } catch (e) { fail(e); } }
  async function shuffleAll() { const t = songs.length ? songs : await api.localTracks(); if (t.length) playList(t, Math.floor(Math.random() * t.length), "local", true); }
  async function playFolder(path: string, shuffle = false) { playList(await api.localBelow(path), 0, "local", shuffle); }
  async function create() {
    const t = name.trim(); naming = false; name = "";
    if (!t) return;
    try { const id = await api.localListCreate(t); await refreshLists(); go("playlist", id); } catch (e) { fail(e); }
  }
  const tabs = [["albums", "Albums"], ["artists", "Artists"], ["songs", "Songs"], ["folders", "Folders"], ["playlists", "Playlists"]] as const;
  const none = $derived(ready && !local.s.roots.length);
</script>

<div class="page scroll">
  <PageHead title="Local files">
    {#if !none}
      <Tabs items={tabs} bind:value={local.tab} label="Local files" />
      <button data-slot="raw" class="btn" disabled={!local.s.songs} onclick={shuffleAll}><Icon name="shuffle" size={17} /> Shuffle all</button>
    {/if}
  </PageHead>

  {#if none}
    <div class="empty">
      <h2>Play the music on this PC</h2>
      <p>Choose the folder it is in. Albums, artists and covers are sorted out by themselves. Your files are only read, never changed.</p>
      <div class="row2">
        {#if suggestion}<button data-slot="raw" class="btn main" onclick={() => add(suggestion)}>Use my Music folder</button>{/if}
        <button data-slot="raw" class="btn" class:main={!suggestion} onclick={() => add(null)}>Choose a folder</button>
      </div>
    </div>
  {:else}
    {#if local.s.scanning}<p class="s" role="status">Reading your files… {local.s.done.toLocaleString()}</p>
    {:else if local.s.missing.length}<p class="s" role="status">Not connected right now: {local.s.missing.join(", ")}</p>{/if}

    {#if local.tab === "albums" || local.tab === "artists"}
      {#if (local.tab === "albums" ? albums : artists).length > 12}<input class="field find" type="text" placeholder="Find {local.tab === 'albums' ? 'an album' : 'an artist'}" aria-label="Filter" bind:value={filter} />{/if}
      <div class="media-grid">
        {#if local.tab === "albums"}
          {#each shownAlbums.slice(0, limit) as a (a.id)}<Card title={a.title} sub={a.artist_name + (a.year ? " · " + a.year : "")} img={a.cover_url} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}
        {:else}
          {#each shownArtists.slice(0, limit) as a (a.id)}<Card round title={a.name} img={a.avatar_url} onclick={() => go("artist", a.id)} />{/each}
        {/if}
      </div>
      {#if (local.tab === "albums" ? shownAlbums : shownArtists).length > limit}<div use:more></div>{/if}
      {#if !local.s.scanning && !(local.tab === "albums" ? shownAlbums : shownArtists).length}<p class="s">{f ? "Nothing found." : local.s.songs ? "Your songs do not belong to albums. They are under Songs." : "No music was found in the folders you chose."}</p>{/if}
    {:else if local.tab === "songs"}
      <TrackTable rows={rows(songs)} context="local" empty={local.s.scanning ? "" : "No music was found in the folders you chose."} />
    {:else if local.tab === "folders" && folder}
      {#if folder.path}
        <div class="here">
          <button data-slot="raw" class="ib" aria-label="Up one folder" title="Up" onclick={() => (local.folder = folder!.up)}><Icon name="back" /></button>
          <h2 class="cut" title={folder.path}>{folder.name}</h2>
          <button data-slot="raw" class="btn main" onclick={() => playFolder(folder!.path)}><Icon name="play" size={17} /> Play</button>
          <button data-slot="raw" class="ib" aria-label="Shuffle" title="Shuffle" onclick={() => playFolder(folder!.path, true)}><Icon name="shuffle" /></button>
        </div>
      {/if}
      {#each folder.folders as d (d.path)}
        <div class="dir">
          <button data-slot="raw" class="open" onclick={() => (local.folder = d.path)}><span class="cover s"><span class="none"><Icon name="folder" size={20} /></span></span><span class="cut">{folder.path ? d.name : d.path}</span><span class="t4">{d.songs} {d.songs === 1 ? "song" : "songs"}</span></button>
          <button data-slot="raw" class="ib" aria-label="Play {d.name}" title="Play" onclick={() => playFolder(d.path)}><Icon name="play" size={17} /></button>
        </div>
      {/each}
      {#if folder.tracks.length}<div class="files"><TrackTable rows={rows(folder.tracks)} context="local" filterable={false} /></div>{/if}
    {:else if local.tab === "playlists"}
      <div class="row2">
        {#if naming}
          <!-- svelte-ignore a11y_autofocus -->
          <input class="field" type="text" autofocus placeholder="Name" aria-label="Playlist name" bind:value={name} onkeydown={(e) => { if (e.key === "Enter") create(); if (e.key === "Escape") naming = false; }} />
          <button data-slot="raw" class="btn main" onclick={create}>Create</button>
        {:else}<button data-slot="raw" class="btn" onclick={() => (naming = true)}><Icon name="plus" size={17} /> New playlist</button>{/if}
      </div>
      <div class="media-grid"><Card title="Liked songs" sub="On this PC" icon="heart" onclick={() => go("playlist", "local:pl:liked")} onplay={() => playEntity("playlist", "local:pl:liked")} />{#each local.lists as p (p.id)}<Card title={p.title} sub="{p.track_count ?? 0} {p.track_count === 1 ? 'song' : 'songs'}" img={p.thumbnail_url} onclick={() => go("playlist", p.id)} onplay={p.track_count ? () => playEntity("playlist", p.id) : undefined} />{/each}</div>
      {#if !local.lists.length}<p class="s">Playlists of your own files stay on this PC. Add songs from their menu.</p>{/if}
    {/if}

    {#if !local.s.scanning}<p class="foot2">{local.s.songs.toLocaleString()} songs, {local.s.albums.toLocaleString()} albums · <button data-slot="raw" class="link" onclick={() => { ui.settingsTab = "local"; ui.settingsOpen = true; }}>Folders and settings</button></p>{/if}
  {/if}
</div>

<style>
  .find { width: min(100%, 320px); margin-bottom: 18px; }
  .row2 { display: flex; flex-wrap: wrap; gap: 8px; margin: 4px 0 18px; }
  .here { display: flex; align-items: center; gap: 10px; margin: 0 0 12px -8px; }
  .here h2 { flex: 0 1 auto; margin: 0 10px 0 0; }
  .dir { display: flex; align-items: center; margin: 0 -10px; padding: 0 10px; border-radius: var(--r-s); }
  .dir:hover { background: var(--tone); }
  .open { display: flex; flex: 1; align-items: center; gap: 14px; min-width: 0; height: 56px; font-size: var(--t3); font-weight: 600; text-align: left; }
  .open .cover { width: 40px; height: 40px; }
  .open .t4 { margin-left: auto; font-weight: 400; white-space: nowrap; }
  .files { margin-top: 14px; }
  .foot2 { margin: 26px 0 0; }
</style>
