<script lang="ts">
  // Library. Layout follows Limusic's Library page: title + actions, tab pill, square playlist/album covers,
  // circular artist portraits. "Artists" = your YouTube Music subscriptions (when signed in) plus the artists of
  // your liked songs (with song counts).
  import { api, type Album, type Track } from "../../api";
  import { avatarCache, go, lib, playEntity, ui, libView } from "../state.svelte";
  import Card from "../Card.svelte";
  import TrackTable from "../TrackTable.svelte";
  import PageHead from "../PageHead.svelte";
  import SectionTitle from "../SectionTitle.svelte";
  import Tabs from "../Tabs.svelte";
  import Icon from "../Icon.svelte";

  let albums = $state<Album[]>([]);
  let subs = $state<{ id: string; name: string; avatar_url: string | null }[]>([]);
  let liked = $state<Track[]>([]);
  let loading = $state(true);
  let avatars = $state<Record<string, string | null>>({});
  let failed = $state<string[]>([]);
  let request = 0;
  async function load() {
    const mine = ++request;
    loading = true;
    const results = await Promise.allSettled([api.albums(), api.liked(), api.savedArtists(), api.playlists()]);
    if (request !== mine) return;
    const [records, songs, people, lists] = results;
    if (records.status === "fulfilled") albums = records.value;
    if (songs.status === "fulfilled") liked = songs.value;
    if (people.status === "fulfilled") {
      subs = people.value;
      for (const artist of people.value) if (artist.avatar_url) avatarCache[artist.id] = artist.avatar_url;
    }
    if (lists.status === "fulfilled") lib.playlists = lists.value;
    failed = ["albums", "liked songs", "artists", "playlists"].filter((_, i) => results[i].status === "rejected");
    loading = false;
  }
  $effect(() => { ui.reload; void load(); return () => { request++; }; });

  const q = $derived(libView.filter.trim().toLowerCase());
  const fAlbums = $derived(q ? albums.filter((a) => (a.title + " " + a.artist_name).toLowerCase().includes(q)) : albums);
  const fLists = $derived(q ? lib.playlists.filter((p) => p.title.toLowerCase().includes(q)) : lib.playlists);
  const artists = $derived.by(() => {
    const m = new Map<string, { id: string; name: string; n: number; sub?: boolean }>();
    for (const a of subs) m.set(a.id, { id: a.id, name: a.name, n: 0, sub: true });
    for (const t of liked) {
      if (!t.artist_id) continue;
      const e = m.get(t.artist_id) ?? { id: t.artist_id, name: t.artist_name.split(",")[0].trim(), n: 0 };
      e.n++; m.set(t.artist_id, e);
    }
    // Subscribed artists first (provider order), then artists of liked songs by play count.
    return [...m.values()].sort((a, b) => Number(!!b.sub) - Number(!!a.sub) || b.n - a.n || a.name.localeCompare(b.name));
  });
  const fArtists = $derived(q ? artists.filter((a) => a.name.toLowerCase().includes(q)) : artists);
  let sort = $state<"default" | "az">("default");
  const az = <T,>(a: T[], k: (x: T) => string) => (sort === "az" ? [...a].sort((x, y) => k(x).localeCompare(k(y))) : a);

  // Artist portraits resolve through the artist page (cached for the session, two at a time, only for the visible tab).
  const wantAvatars = $derived(libView.tab === "artists" || libView.tab === "all");
  $effect(() => {
    if (!wantAvatars) return;
    const list = fArtists.slice(0, 40);
    for (const a of list) if (a.id in avatarCache) avatars[a.id] = avatarCache[a.id];
    const todo = list.filter((a) => !(a.id in avatarCache));
    let i = 0, live = true;
    const worker = async () => {
      while (live && i < todo.length) {
        const a = todo[i++];
        try { avatarCache[a.id] = (await api.artistView(a.id)).artist.avatar_url; } catch { avatarCache[a.id] = null; }
        avatars[a.id] = avatarCache[a.id];
      }
    };
    worker(); worker();
    return () => { live = false; };
  });

  const tabs: [typeof libView.tab, string][] = [["all", "All"], ["playlists", "Playlists"], ["albums", "Albums"], ["artists", "Artists"], ["liked", "Songs"]];
  const songRows = $derived(liked.map((t) => ({ key: t.id, track: t })));
  const show = (k: string) => libView.tab === "all" || libView.tab === k;
</script>

<div class="page scroll">
  <PageHead title="Library">
    <Tabs items={tabs} bind:value={libView.tab} label="Library sections" />
    <input data-slot="input" type="text" class="find" placeholder="Filter" aria-label="Filter library" bind:value={libView.filter} />
    <button data-slot="raw" class="link" title="Change the order" onclick={() => (sort = sort === "az" ? "default" : "az")}>{sort === "az" ? "A to Z" : "Recent"}</button>
    <button data-slot="raw" class="ib" title="New playlist" aria-label="New playlist" onclick={() => go("playlists")}><Icon name="plus" /></button>
  </PageHead>
  {#if ui.auth !== "authenticated"}<p class="notice">Sign in to see your library. <button data-slot="raw" class="btn" onclick={() => go("settings")}>Open settings</button></p>{/if}
  {#if failed.length}<p class="retry" role="alert">Couldn’t refresh {failed.join(", ")}. <button data-slot="raw" disabled={loading} onclick={load}>Retry</button></p>{/if}

  {#if show("playlists")}
    {#if libView.tab === "all" && (!q || fLists.length)}<SectionTitle title="Playlists" />{/if}
    <div class="media-grid">
      {#if !q}<Card title="Liked songs" sub={liked.length ? liked.length + " songs" : "Your favorites"} icon="heart" onclick={() => go("liked")} />{/if}
      {#each az(fLists, (p) => p.title) as p (p.id)}<Card title={p.title} sub={p.track_count != null ? p.track_count.toLocaleString() + (p.track_count === 1 ? " song" : " songs") : "Playlist"} img={p.thumbnail_url} onclick={() => go("playlist", p.id)} onplay={() => playEntity("playlist", p.id)} />{/each}
    </div>
    {#if q && !loading && libView.tab === "playlists" && !fLists.length}<p>No playlists match “{libView.filter}”.</p>{/if}
  {/if}

  {#if show("albums")}
    {#if loading && !albums.length}<p class="notice">Loading…</p>
    {:else if fAlbums.length}
      {#if libView.tab === "all"}<SectionTitle title="Albums" />{/if}
      <div class="media-grid">{#each az(fAlbums, (a) => a.title) as a (a.id)}<Card title={a.title} sub={a.artist_name + (a.year ? " · " + a.year : "")} img={a.cover_url} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}</div>
    {:else if libView.tab === "albums" && !failed.includes("albums")}<p>{albums.length ? `No albums match “${libView.filter}”.` : "No saved albums yet."}</p>{/if}
  {/if}

  {#if show("artists")}
    {#if fArtists.length}
      {#if libView.tab === "all"}<SectionTitle title="Artists" />{/if}
      <div class="media-grid">{#each az(fArtists, (a) => a.name) as a (a.id)}<Card round title={a.name} sub={a.n ? a.n + (a.n === 1 ? " song" : " songs") : "Subscribed"} img={avatars[a.id]} onclick={() => go("artist", a.id)} />{/each}</div>
    {:else if libView.tab === "artists" && !failed.includes("artists") && !failed.includes("liked songs")}<p>{loading ? "Loading…" : "Subscribed artists and artists of your liked songs appear here."}</p>{/if}
  {/if}

  {#if libView.tab === "liked"}
    {#if songRows.length}<TrackTable rows={songRows} context="liked" />{:else}<p>{loading ? "Loading…" : "No liked songs yet."}</p>{/if}
  {/if}
</div>

<style>.find { width: 170px; }</style>
