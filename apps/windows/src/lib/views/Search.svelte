<script lang="ts">
  import { findBooks, playBook, stateOf } from "../books.svelte";
  import SearchBox from "../SearchBox.svelte";
  import { api, type SearchResults, type Track, type MoodCategory } from "../../api";
  import { local } from "../local.svelte";
  import type { HistoryEntry } from "../../api";
  import { fail, go, openPlaylist, playPlaylistMeta, moodNames, loadSearchHistory, onQueryInput, commitSearch, player, search, ui, avatarCache } from "../state.svelte";
  import { playEntity } from "../state.svelte";
  import Card from "../Card.svelte";
  import Icon from "../Icon.svelte";
  import Lead from "../Lead.svelte";
  import PageHead from "../PageHead.svelte";
  import Shelf from "../Shelf.svelte";
  import Tabs from "../Tabs.svelte";
  import SectionTitle from "../SectionTitle.svelte";
  import TrackTable from "../TrackTable.svelte";

  $effect(() => { loadSearchHistory(); });

  // Landing data: only the user's own listening. Artists = most-played artists in history; avatars come from the
  // artist page lookup (at most 5, two at a time, cached for the session). No listener counts exist in the data.
  let hist = $state<HistoryEntry[]>([]);
  let avatars = $state<Record<string, string | null>>({});
  $effect(() => {
    if (q) return;
    let live = true;
    api.recent().then((d) => { if (live) hist = d; }).catch(() => {});
    return () => { live = false; };
  });
  const topArtists = $derived.by(() => {
    const m = new Map<string, { id: string; name: string; n: number }>();
    for (const h of hist) {
      const t = h.track; if (!t.artist_id) continue;
      const e = m.get(t.artist_id) ?? { id: t.artist_id, name: t.artist_name.split(",")[0].trim(), n: 0 };
      e.n++; m.set(t.artist_id, e);
    }
    return [...m.values()].sort((a, b) => b.n - a.n).slice(0, 5);
  });
  $effect(() => {
    const todo = topArtists.filter((a) => !(a.id in avatarCache));
    for (const a of topArtists) if (a.id in avatarCache) avatars[a.id] = avatarCache[a.id];
    let i = 0;
    const worker = async () => {
      while (i < todo.length) {
        const a = todo[i++];
        try { avatarCache[a.id] = (await api.artistView(a.id)).artist.avatar_url; } catch { avatarCache[a.id] = null; }
        avatars[a.id] = avatarCache[a.id];
      }
    };
    worker(); worker();
  });
  const albumsFromListening = $derived.by(() => {
    const seen = new Set<string>(); const out: { id: string; title: string; artist: string; cover: string }[] = [];
    for (const h of hist) { const t = h.track; if (t.album_id && t.album_title && t.cover_url && !seen.has(t.album_id)) { seen.add(t.album_id); out.push({ id: t.album_id, title: t.album_title, artist: t.artist_name, cover: t.cover_url }); } }
    return out.slice(0, 8);
  });
  // Search shortcuts, not a catalogue: each just runs a search for its name.
  const genres = ["Alternative", "Classic Rock", "Psychedelic", "Progressive Rock", "Chill", "Electronic"];
  // Provider mood and genre buttons (live); when offline the static shortcuts below still run a search.
  let moods = $state<MoodCategory[]>([]);
  $effect(() => {
    if (q || moods.length) return;
    api.moods().then((m) => { moods = m; for (const x of m) moodNames[x.id] = x.name; }).catch(() => {});
  });
  // A query restored from saved UI state has no results yet: run it once instead of showing a false "no results".
  let restored = false;
  $effect(() => {
    if (restored) return;
    restored = true;
    if (search.query.trim() && !search.results && !search.remotePending) onQueryInput(search.query);
  });

  // Own files, in a section of their own.
  let mine = $state<SearchResults | null>(null);
  $effect(() => {
    const query = q; void local.rev;
    if (!query || !local.s.songs) { mine = null; return; }
    let live = true;
    api.localSearch(query).then((x) => { if (live) mine = x; }).catch(() => {});
    return () => { live = false; };
  });
  // The user's audiobooks.
  const read = $derived(search.filter === "all" ? findBooks(search.query, 6) : []);
  const nMine = $derived((mine?.tracks.length ?? 0) + (mine?.albums.length ?? 0) + (mine?.artists.length ?? 0));

  const r = $derived(search.results);
  const q = $derived(search.query.trim());
  const nSongs = $derived(r?.tracks.length ?? 0);
  const nAlbums = $derived(r?.albums.length ?? 0);
  const nArtists = $derived(r?.artists.length ?? 0);
  const nLists = $derived(r?.playlists.length ?? 0);
  const total = $derived(nSongs + nAlbums + nArtists + nLists);
  const f = $derived(search.filter);
  const offline = $derived(typeof navigator !== "undefined" && !navigator.onLine);

  const filters: [typeof search.filter, string, number][] = $derived([
    ["all", "All", total], ["songs", "Songs", nSongs], ["albums", "Albums", nAlbums],
    ["artists", "Artists", nArtists], ["playlists", "Playlists", nLists],
    ...(nMine ? [["local", "On this PC", nMine] as [typeof search.filter, string, number]] : []),
  ]);

  const PREVIEW_SONGS = 5;
  const PREVIEW_CARDS = 8;
  const songRows = (ts: Track[]) => ts.map((t, i) => ({ key: t.id + ":" + i, track: t }));

  /** Top result = the provider's own first-ranked item (`top`), so a partial name still finds it. */
  const best = $derived.by(() => {
    if (!r || !q || f !== "all" || !r.top) return null;
    const { kind, id } = r.top;
    if (kind === "artist") { const a = r.artists.find((x) => x.id === id); return a ? { kind, id, title: a.name, sub: "Artist", img: a.avatar_url, round: true } : null; }
    if (kind === "album") { const al = r.albums.find((x) => x.id === id); return al ? { kind, id, title: al.title, sub: "Album · " + al.artist_name, img: al.cover_url, round: false } : null; }
    if (kind === "playlist") { const p = r.playlists.find((x) => x.id === id); return p ? { kind, id, title: p.title, sub: "Playlist", img: p.thumbnail_url, round: false, playlist: p } : null; }
    const t = r.tracks.find((x) => x.id === id);
    return t ? { kind: "track" as const, id, title: t.title, sub: "Song · " + t.artist_name, img: t.cover_url, round: false, track: t } : null;
  });

  function openBest() { if (!best || best.kind === "track") return; if (best.kind === "playlist" && best.playlist) openPlaylist(best.playlist); else go(best.kind, best.id); }
  function playBest() {
    if (!best) return;
    if (best.kind === "track") api.playSingle(best.track);
    else if (best.kind === "playlist" && best.playlist) playPlaylistMeta(best.playlist);
    else playEntity(best.kind, best.id);
  }

  async function clearAll() { try { await api.clearSearchHistory(); search.history = []; } catch (e) { fail(e); } }
  async function removeOne(h: string) {
    try { await api.removeSearchHistory(h); search.history = search.history.filter((x) => x !== h); } catch (e) { fail(e); }
  }
  function run(h: string) { onQueryInput(h); commitSearch(); }
</script>

<div class="page scroll">
  <PageHead title="Search"><SearchBox /></PageHead>
  {#if search.linkError}<p role="alert">{search.linkError}</p>{/if}

  {#snippet more(label: string, fn: () => void)}<button data-slot="raw" class="link" onclick={fn}>{label}</button>{/snippet}

  {#if !q}
    {#if search.history.length}
      <SectionTitle title="Recent searches">{@render more("Clear", clearAll)}</SectionTitle>
      <ul class="recent">
        {#each search.history.slice(0, 8) as h (h)}
          <li><button data-slot="raw" class="btn cut" onclick={() => run(h)}>{h}</button><button data-slot="raw" class="ib sm" aria-label="Remove {h} from recent searches" title="Remove" onclick={() => removeOne(h)}><Icon name="close" size={15} /></button></li>
        {/each}
      </ul>
    {/if}

    {#if topArtists.length}
      <SectionTitle title="Artists you play" />
      <Shelf label="artists you play">{#each topArtists as a (a.id)}<Card round title={a.name} sub="{a.n} recent {a.n === 1 ? 'play' : 'plays'}" img={avatars[a.id]} onclick={() => go("artist", a.id)} />{/each}</Shelf>
    {/if}

    {#if moods.length}
      {#each [[true, "Moods"], [false, "Genres"]] as [flag, label] (label)}
        {@const list = moods.filter((m) => m.is_mood === flag)}
        {#if list.length}
          <SectionTitle title={label as string} />
          <div class="tiles">{#each list as m (m.id)}<button data-slot="raw" class="tile" onclick={() => go("mood", m.id)}>{m.name}</button>{/each}</div>
        {/if}
      {/each}
    {:else}
      <SectionTitle title="Genres" />
      <div class="tiles">{#each genres as name (name)}<button data-slot="raw" class="tile" onclick={() => run(name)}>{name}</button>{/each}</div>
    {/if}

    {#if albumsFromListening.length}
      <SectionTitle title="Albums from your listening" />
      <Shelf label="albums from your listening">{#each albumsFromListening as a (a.id)}<Card title={a.title} sub={a.artist} img={a.cover} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}</Shelf>
    {/if}
  {:else}
    <div class="places"><Tabs items={filters.map(([k, label, n]) => [k, label, k === "all" ? 0 : n] as const)} bind:value={search.filter} label="Result type" /></div>

    {#if search.error && !total}
      <p class="retry" role="alert"><span><b>{offline ? "You look offline." : "Search failed."}</b> {offline ? "Local results only." : search.error}</span><button data-slot="raw" onclick={() => onQueryInput(search.query)}>Retry</button></p>
    {:else}
      {#if search.error && total}<p class="retry" role="alert">YouTube Music search failed; showing saved results. <button data-slot="raw" onclick={() => onQueryInput(search.query)}>Retry</button></p>{/if}
      {#if search.remotePending && !total}<p class="notice" role="status">Searching…</p>{/if}

      {#if best}
        <Lead small kind={best.kind === "track" ? "Top result · Song" : "Top result · " + best.kind[0].toUpperCase() + best.kind.slice(1)} title={best.title} sub={best.sub.replace(/^(Artist|Song · |Album · |Playlist)/, "")} cover={best.img} round={best.round} icon={best.round ? "person" : "note"} onopen={best.kind === "track" ? playBest : openBest}>
          <button data-slot="raw" class="btn main" onclick={playBest}><Icon name="play" size={17} /> Play</button>
        </Lead>
      {/if}

      {#if mine && nMine && (f === "all" || f === "local")}
        {@const all = f === "local"}
        <SectionTitle title="On this PC">{#if !all && (mine.tracks.length > 3 || mine.albums.length)}{@render more("See all", () => (search.filter = "local"))}{/if}</SectionTitle>
        {#if mine.tracks.length}<TrackTable rows={songRows(all ? mine.tracks : mine.tracks.slice(0, 3))} context="search" filterable={false} />{/if}
        {#if all && (mine.albums.length || mine.artists.length)}
          <div class="media-grid own">
            {#each mine.artists as a (a.id)}<Card round title={a.name} img={a.avatar_url} onclick={() => go("artist", a.id)} />{/each}
            {#each mine.albums as a (a.id)}<Card title={a.title} sub={a.artist_name + (a.year ? " · " + a.year : "")} img={a.cover_url} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}
          </div>
        {/if}
      {/if}

      {#if read.length}
        <SectionTitle title="Audiobooks" />
        <div class="media-grid own">{#each read as b (b.id)}<Card title={b.title} sub={stateOf(b)} img={b.cover_url} icon="book" onclick={() => go("book", b.id)} onplay={() => playBook(b.id)} />{/each}</div>
      {/if}

      {#if r && nSongs && (f === "all" || f === "songs")}
        {@const shown = f === "all" ? r.tracks.slice(0, PREVIEW_SONGS) : r.tracks}
        <SectionTitle title="Songs">{#if f === "all" && nSongs > PREVIEW_SONGS}{@render more("See all", () => (search.filter = "songs"))}{/if}</SectionTitle>
        <TrackTable rows={songRows(shown)} context="search" filterable={false} />
      {/if}
      {#if r && nArtists && (f === "all" || f === "artists")}
        <SectionTitle title="Artists">{#if f === "all" && nArtists > PREVIEW_CARDS}{@render more("See all", () => (search.filter = "artists"))}{/if}</SectionTitle>
        <div class="media-grid">{#each (f === "all" ? r.artists.slice(0, PREVIEW_CARDS) : r.artists) as a (a.id)}<Card round title={a.name} img={a.avatar_url} onclick={() => go("artist", a.id)} />{/each}</div>
      {/if}
      {#if r && nAlbums && (f === "all" || f === "albums")}
        <SectionTitle title="Albums">{#if f === "all" && nAlbums > PREVIEW_CARDS}{@render more("See all", () => (search.filter = "albums"))}{/if}</SectionTitle>
        <div class="media-grid">{#each (f === "all" ? r.albums.slice(0, PREVIEW_CARDS) : r.albums) as a (a.id)}<Card title={a.title} sub={a.artist_name + (a.year ? " · " + a.year : "")} img={a.cover_url} onclick={() => go("album", a.id)} onplay={() => playEntity("album", a.id)} />{/each}</div>
      {/if}
      {#if r && nLists && (f === "all" || f === "playlists")}
        <SectionTitle title="Playlists">{#if f === "all" && nLists > PREVIEW_CARDS}{@render more("See all", () => (search.filter = "playlists"))}{/if}</SectionTitle>
        <div class="media-grid">{#each (f === "all" ? r.playlists.slice(0, PREVIEW_CARDS) : r.playlists) as p (p.id)}<Card title={p.title} sub={p.track_count ? p.track_count + " songs" : "Playlist"} img={p.thumbnail_url} onclick={() => openPlaylist(p)} onplay={() => playPlaylistMeta(p)} />{/each}</div>
      {/if}

      {#if r && !search.remotePending && !search.error}
        {#if !total && read.length}<!-- the books above are the answer -->{:else if !total}<p class="notice"><b>No results for “{q}”.</b> Check the spelling or try fewer words.</p>
        {:else if f !== "all" && ((f === "songs" && !nSongs) || (f === "albums" && !nAlbums) || (f === "artists" && !nArtists) || (f === "playlists" && !nLists))}
          <p class="notice">No {f} for “{q}”. <button data-slot="raw" class="btn" onclick={() => (search.filter = "all")}>Show all results</button></p>
        {/if}
      {/if}
    {/if}
  {/if}
</div>

<style>
  .places { margin: -6px 0 22px; }
  .recent { display: flex; flex-wrap: wrap; gap: 8px; margin: 0; padding: 0; list-style: none; }
  .recent li { position: relative; }
  .recent .btn { display: block; max-width: 260px; padding-right: 38px; }
  .recent .ib { position: absolute; top: 3px; right: 3px; }
</style>
