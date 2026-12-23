<script lang="ts">
  import { beat } from "../theme.svelte";
  import ContinueBook from "../ContinueBook.svelte";
  import { lastBook } from "../books.svelte";
  const book = $derived(lastBook());
  import { onMount } from "svelte";
  import { bindingOf } from "../shortcuts.svelte";
  import { api, art, fmt, type Album, type HistoryEntry, type HomeItem, type HomeShelf, type Recommendation, type Track } from "../../api";
  import { avatarCache, fail, go, openPlaylist, playPlaylistMeta, moodNames, lib, libView, likes, pins, player, playEntity, playList, toggleLike, ui } from "../state.svelte";
  import Icon from "../Icon.svelte";
  import TrackTable from "../TrackTable.svelte";
  import Shelf from "../Shelf.svelte";
  import Card from "../Card.svelte";
  import Lead from "../Lead.svelte";
  import PageHead from "../PageHead.svelte";
  import SectionTitle from "../SectionTitle.svelte";
  import Tabs from "../Tabs.svelte";

  type Part<T> = { data: T; loading: boolean; error: string };
  let recent = $state<Part<HistoryEntry[]>>({ data: [], loading: true, error: "" });
  let repeatListens = $state<Track[]>([]);
  let albums = $state<Part<Album[]>>({ data: [], loading: true, error: "" });
  let recs = $state<Part<Recommendation[]>>({ data: [], loading: true, error: "" });
  let feed = $state<HomeShelf[]>([]);
  let plErr = $state("");
  let repeatMode = $state(false);
  let refreshing = $state(false);
  let mounted = false;

  let recTok = 0;
  /** Recommendations load on their own so a slow or failing radio never delays the rest of Home. */
  async function loadRecs(force: boolean) {
    const my = ++recTok;
    recs.loading = true; recs.error = "";
    api.homeFeed(force).then((d) => { if (my === recTok) feed = d; }).catch(() => {}); // extra shelves: nothing is missing without them
    try {
      const d = await api.homeRecommendations(force);
      if (my === recTok) recs.data = d;
    } catch (e) {
      if (my === recTok) recs.error = String(e);
    }
    if (my === recTok) recs.loading = false;
  }

  async function load(force = false) {
    if (refreshing) return;
    refreshing = true;
    recent.loading = albums.loading = true;
    recent.error = albums.error = plErr = "";
    loadRecs(force);
    // Independent shelves: one failing must not blank the others.
    await Promise.all([
      api.recent().then((d) => (recent.data = d)).catch((e) => (recent.error = String(e))),
      api.onRepeatTracks().then((d) => (repeatListens = d)).catch(() => {}),
      api.albums().then((d) => (albums.data = d)).catch((e) => (albums.error = String(e))),
      api.playlists().then((d) => { if (mounted) lib.playlists = d; }).catch((e) => (plErr = String(e))),
    ]);
    recent.loading = albums.loading = refreshing = false;
  }
  onMount(() => {
    mounted = true;
    load().catch(fail);
    return () => { mounted = false; recTok++; };
  });

  const greeting = $derived.by(() => {
    const h = new Date().getHours();
    return h < 5 ? "Good evening" : h < 12 ? "Good morning" : h < 18 ? "Good afternoon" : "Good evening";
  });

  // Deduplicate for shortcuts only; repeated plays stay in the full history table.
  const uniq = $derived.by(() => {
    const seen = new Set<string>(); const out: Track[] = [];
    for (const h of recent.data) if (!seen.has(h.track.id)) { seen.add(h.track.id); out.push(h.track); }
    return out;
  });
  const picks = $derived(uniq.slice(0, 8));
  // On Repeat: prefer true qualified plays from `listens`, falling back to recent history repeats.
  const onRepeat = $derived.by(() => {
    if (repeatListens.length) return repeatListens;
    const m = new Map<string, { t: Track; n: number }>();
    for (const h of recent.data) { const e = m.get(h.track.id); if (e) e.n++; else m.set(h.track.id, { t: h.track, n: 1 }); }
    return [...m.values()].filter((e) => e.n >= 2).sort((a, b) => b.n - a.n).slice(0, 20).map((e) => e.t);
  });
  const recentAlbums = $derived.by(() => {
    const byId = new Map(albums.data.map((a) => [a.id, a]));
    const seen = new Set<string>(); const out: Album[] = [];
    for (const t of uniq) { const a = t.album_id ? byId.get(t.album_id) : undefined; if (a && !seen.has(a.id)) { seen.add(a.id); out.push(a); } }
    return out;
  });
  const forYou = $derived.by(() => {
    const seen = new Set<string>();
    const out: { id: string; title: string; artist_name: string; cover_url: string | null }[] = [];
    const add = (id: string | null | undefined, title: string | null | undefined, artist: string, cover: string | null | undefined) => {
      if (id && title && !seen.has(id)) { seen.add(id); out.push({ id, title, artist_name: artist, cover_url: cover ?? null }); }
    };
    for (const a of [...recentAlbums, ...albums.data]) add(a.id, a.title, a.artist_name, a.cover_url);
    for (const t of uniq) add(t.album_id, t.album_title, t.artist_name, t.cover_url);
    return out.slice(0, 12);
  });
  const rows = $derived(recent.data.map((h, i) => ({ key: h.track.id + ":" + i, track: h.track })));

  type RecordPick = { kind: "album" | "playlist"; id: string; title: string; sub: string; img?: string | null };
  const libraryAlbums = $derived(forYou.map((a): RecordPick => ({
    kind: "album", id: a.id, title: a.title, sub: a.artist_name, img: a.cover_url,
  })));
  const playlists = $derived(lib.playlists.slice(0, 12).map((p): RecordPick => ({
    kind: "playlist", id: p.id, title: p.title, sub: p.track_count == null ? "Playlist" : p.track_count + (p.track_count === 1 ? " song" : " songs"), img: p.thumbnail_url,
  })));
  // Keep navigation manual. Refreshing another shelf must not advance a record under the pointer.
  const records = $derived.by((): RecordPick[] => {
    const result: RecordPick[] = [];
    const add = (p?: RecordPick) => {
      if (p && !result.some((r) => r.kind === p.kind && r.id === p.id)) result.push(p);
    };
    for (const t of uniq) {
      if (t.album_id && t.album_title && t.cover_url) add({ kind: "album", id: t.album_id, title: t.album_title, sub: t.artist_name, img: t.cover_url });
      if (result.length === 3) break;
    }
    for (let i = 0; i < 5; i++) { add(playlists[i]); add(libraryAlbums[i]); }
    return result.slice(0, 5);
  });
  const radio = $derived(recs.data.map((r) => r.track));
  const PICKS = 16;
  /** Shelves of recommendations below the first picks: what each recent song led to, and the provider's own home page. */
  const shelves = $derived.by(() => {
    const by = new Map<string, Track[]>();
    for (const r of recs.data.slice(PICKS)) by.set(r.because, [...(by.get(r.because) ?? []), r.track]);
    const mine = [...by].filter(([, t]) => t.length >= 5).map(([why, t]): HomeShelf => ({ title: `Because you played ${why}`, items: t.slice(0, 14).map((x) => ({ Track: x })) }));
    // Shelves made for the listener before the ones everybody gets.
    const own = /for you|new release|similar|listen again|mixed|forgotten|from your|more like/i;
    const theirs = [...feed.filter((s) => own.test(s.title)), ...feed.filter((s) => !own.test(s.title))];
    const out: HomeShelf[] = [];
    for (let i = 0; i < Math.max(mine.length, theirs.length); i++) { if (mine[i]) out.push(mine[i]); if (theirs[i]) out.push(theirs[i]); }
    return out;
  });
  const featuredTrack = $derived(!records.length ? (uniq[0] ?? recs.data[0]?.track) : null);
  const hero = $derived(records.at(0) ?? (featuredTrack && {
    kind: "song" as const, id: featuredTrack.id, title: featuredTrack.title, sub: featuredTrack.artist_name, img: featuredTrack.cover_url,
  }));
  function openFeature() {
    if (hero?.kind === "song") playFeature(false);
    else if (hero) go(hero.kind, hero.id);
    else ui.quick = true;
  }
  function playFeature(shuffle: boolean) {
    if (hero?.kind === "song") playList(uniq.length ? uniq : radio, 0, uniq.length ? "home:quick" : "home:rec", shuffle);
    else if (hero) playEntity(hero.kind, hero.id, shuffle);
  }
  function library(tab: "albums" | "playlists") { libView.filter = ""; libView.tab = tab; go("library"); }
  // Show the same shelves in isolation, including an explicit empty state.
  type Sel = "all" | "playlists" | "albums" | "history" | "moods";
  let sel = $state<Sel>("all");
  // Provider mood chips ("Chill", "Workout", ...): each opens that mood's real playlist shelves. Hidden when offline.
  let moodChips = $state<{ id: string; name: string }[]>([]);
  $effect(() => {
    api.moods().then((m) => { const l = m.filter((x) => x.is_mood).slice(0, 12); for (const x of l) moodNames[x.id] = x.name; moodChips = l; }).catch(() => {});
  });
  const places = $derived<[Sel, string][]>([["all", "For you"], ["playlists", "Playlists"], ["albums", "Albums"], ["history", "History"], ...(moodChips.length ? [["moods", "Moods"] as [Sel, string]] : [])]);
  const show = (k: Sel) => sel === "all" || sel === k;
  const repeating = $derived((repeatMode || !picks.length) && onRepeat.length > 0);
  const quick = $derived(repeating ? onRepeat : picks);

  const now = $derived(player.ps?.track?.id);
  const playing = $derived(["playing", "buffering", "seeking"].includes(player.ps?.status ?? ""));
  const hasTransport = $derived(playing || player.ps?.status === "paused");
  // Familiar artists: most played in history, ranked; avatars looked up through the artist page (cached, two at a time).
  let avatars = $state<Record<string, string | null>>({});
  const topArtists = $derived.by(() => {
    const m = new Map<string, { id: string; name: string; n: number }>();
    for (const h of recent.data) {
      const t = h.track; if (!t.artist_id) continue;
      const e = m.get(t.artist_id) ?? { id: t.artist_id, name: t.artist_name.split(",")[0].trim(), n: 0 };
      e.n++; m.set(t.artist_id, e);
    }
    return [...m.values()].sort((a, b) => b.n - a.n).slice(0, 6);
  });
  $effect(() => {
    const todo = topArtists.filter((a) => !(a.id in avatarCache));
    for (const a of topArtists) if (a.id in avatarCache) avatars[a.id] = avatarCache[a.id];
    let i = 0;
    let stopped = false;
    const worker = async () => {
      while (!stopped && i < todo.length) {
        const a = todo[i++];
        try { avatarCache[a.id] = (await api.artistView(a.id)).artist.avatar_url; } catch { avatarCache[a.id] = null; }
        avatars[a.id] = avatarCache[a.id];
      }
    };
    worker(); worker();
    return () => { stopped = true; };
  });

  const dur = (t: Track) => (t.duration_s ? fmt(t.duration_s * 1000) : "");
  const empty = $derived(!recent.loading && !recent.error && !uniq.length && !hero && !onRepeat.length && !pins.length);
</script>

{#snippet tracks(list: Track[], count: number)}
  <div class="picks">
    {#each list.slice(0, count) as t, i (t.id + ":" + i)}
      {@const current = t.id === now && hasTransport}
      <div class="pick" class:current data-prepare={current ? undefined : t.id}>
        <button data-slot="raw" class="track" onclick={() => current ? api.transport("toggle") : api.playSingle(t)}
          aria-label="{current && playing ? 'Pause' : 'Play'} {t.title} by {t.artist_name}" title="{t.title} · {t.artist_name}">
          <span class="cover s">{#if t.cover_url}<img src={art(t.cover_url, 44)} alt="" loading="lazy" draggable="false" />{/if}<span class="veil"><Icon name={current && playing ? "pause" : "play"} size={17} /></span></span>
          <span class="who"><span class="t cut">{t.title}</span><span class="t4 cut">{t.artist_name}</span></span>
          <span class="t4 time">{dur(t)}</span>
        </button>
        <button data-slot="raw" class="ib sm like" class:on={likes.has(t.id)} aria-label="{likes.has(t.id) ? 'Unlike' : 'Like'} {t.title}" aria-pressed={likes.has(t.id)} onclick={(e) => { if (!likes.has(t.id)) beat(e); toggleLike(t); }}><Icon name="heart" size={18} filled={likes.has(t.id)} /></button>
      </div>
    {/each}
  </div>
{/snippet}

{#snippet collection(items: RecordPick[], kind: "playlists" | "albums", heading: string)}
  <SectionTitle title={heading}><button data-slot="raw" class="link" onclick={() => library(kind)}>See all</button></SectionTitle>
  {#if sel === "all"}<Shelf label={heading}>{@render releases(items)}</Shelf>{:else}<div class="media-grid">{@render releases(items)}</div>{/if}
{/snippet}

{#snippet releases(items: RecordPick[])}
  {#each items as item (item.id)}<Card title={item.title} sub={item.sub} img={item.img} onclick={() => go(item.kind, item.id)} onplay={() => playEntity(item.kind, item.id)} />{/each}
{/snippet}

{#snippet more(list: HomeShelf[])}
  {#each list as s (s.title)}
    <SectionTitle title={s.title} />
    <Shelf label={s.title}>{#each s.items as i, n (n)}{@render suggestion(i)}{/each}</Shelf>
  {/each}
{/snippet}

{#snippet suggestion(i: HomeItem)}
  {#if "Track" in i}<Card title={i.Track.title} sub={i.Track.artist_name} img={i.Track.cover_url} onclick={() => api.playSingle(i.Track)} onplay={() => api.playSingle(i.Track)} />
  {:else if "Album" in i}<Card title={i.Album.title} sub={i.Album.artist_name} img={i.Album.cover_url} onclick={() => go("album", i.Album.id)} onplay={() => playEntity("album", i.Album.id)} />
  {:else if "Playlist" in i}<Card title={i.Playlist.title} sub="Playlist" img={i.Playlist.thumbnail_url} onclick={() => openPlaylist(i.Playlist)} onplay={() => playPlaylistMeta(i.Playlist)} />
  {:else}<Card round title={i.Artist.name} img={i.Artist.avatar_url} onclick={() => go("artist", i.Artist.id)} />{/if}
{/snippet}

{#snippet notice(message: string, again?: () => void)}
  <p class="notice" role="status">{message}{#if again}<button data-slot="raw" class="btn" onclick={again}>Retry</button>{/if}</p>
{/snippet}

<div class="page scroll">
  <PageHead title={greeting}>
    <Tabs items={places} bind:value={sel} label="Home sections" />
    <button data-slot="raw" class="ib" aria-label="Search music" title="Search{bindingOf('quick') ? ' (' + bindingOf('quick') + ')' : ''}" onclick={() => (ui.quick = true)}><Icon name="search" /></button>
  </PageHead>

  {#if sel === "all"}
    {#if book && !player.ps?.track?.id.startsWith("book:" + book.id)}<ContinueBook b={book} />{/if}
    {#if hero}
      <Lead kind={hero.kind === "song" ? (uniq.length ? "Play again" : "Recommended") : uniq.some((t) => t.album_id === hero.id) ? "Pick up where you left off" : hero.kind === "playlist" ? "From your playlists" : "From your albums"}
        title={hero.title} sub={hero.sub} cover={hero.img} onopen={openFeature}>
        <button data-slot="raw" class="btn main" onclick={() => playFeature(false)}><Icon name="play" size={17} /> Play</button>
        {#if hero.kind !== "song"}<button data-slot="raw" class="ib" aria-label="Shuffle {hero.title}" title="Shuffle" onclick={() => playFeature(true)}><Icon name="shuffle" /></button>{/if}
      </Lead>
    {:else if empty}
      <div class="empty"><h2>Find your first song</h2><p>Your recent music will appear here.</p><button data-slot="raw" class="btn main" onclick={() => (ui.quick = true)}>Search music</button></div>
    {:else if recent.loading}<div class="skel hero-skel" role="status" aria-label="Loading your music"></div>{/if}

    {#if ui.auth && ui.auth !== "authenticated"}<p class="notice">Listening as a guest. <button data-slot="raw" class="btn" onclick={() => go("settings")}>Sign in for your library</button></p>{/if}

    {#if pins.length}
      <SectionTitle title="Pinned" />
      <Shelf label="pinned">
        {#each pins as p (p.kind + p.id)}<Card title={p.title} sub={p.sub} img={p.img} round={p.kind === "artist"} onclick={() => go(p.kind, p.id)} onplay={p.kind === "artist" ? undefined : () => playEntity(p.kind, p.id)} />{/each}
      </Shelf>
    {/if}

    {#if quick.length}
      <SectionTitle title={repeating ? "On repeat" : "Quick picks"}>
        {#if onRepeat.length && picks.length}<button data-slot="raw" class="link" onclick={() => (repeatMode = !repeatMode)}>{repeating ? "Quick picks" : "On repeat"}</button>{/if}
        <button data-slot="raw" class="link" onclick={() => playList(quick, 0, repeating ? "home:onrepeat" : "home:quick")}>Play all</button>
      </SectionTitle>
      {@render tracks(quick, 8)}
    {/if}
  {/if}
  {#if recent.error && (sel === "all" || sel === "history")}{@render notice("Couldn’t load recent plays.", () => load().catch(fail))}{/if}

  {#if sel === "all"}
    {#if radio.length}
      <SectionTitle title="Recommended for you"><button data-slot="raw" class="link" onclick={() => playList(radio, 0, "home:rec")}>Play all</button></SectionTitle>
      {@render tracks(radio, PICKS)}
    {/if}
    {#if recs.error}{@render notice("Couldn’t load recommendations.", () => loadRecs(true))}{/if}

    {@render more(shelves.slice(0, 3))}
  {/if}

  {#if show("albums")}
    {#if libraryAlbums.length}{@render collection(libraryAlbums, "albums", sel === "all" ? "Albums for you" : "Albums")}
    {:else if sel === "albums" && !albums.loading && !albums.error}{@render notice("No albums here yet.")}{/if}
    {#if albums.error}{@render notice("Couldn’t load saved albums.", () => load().catch(fail))}{/if}
  {/if}

  {#if sel === "all"}
    {#if topArtists.length}
      <SectionTitle title="Familiar artists" />
      <Shelf label="familiar artists">{#each topArtists as a (a.id)}<Card round title={a.name} img={avatars[a.id]} onclick={() => go("artist", a.id)} />{/each}</Shelf>
    {/if}
  {/if}

  {#if show("playlists")}
    {#if playlists.length}{@render collection(playlists, "playlists", "Your playlists")}
    {:else if sel === "playlists" && !albums.loading && !plErr}{@render notice("No playlists here yet.")}{/if}
    {#if plErr}{@render notice("Couldn’t load playlists.", () => load().catch(fail))}{/if}
  {/if}

  {#if sel === "all"}{@render more(shelves.slice(3))}{/if}

  {#if sel === "history"}
    {#if rows.length}<TrackTable {rows} context="history" filterable={false} />
    {:else if !recent.loading && !recent.error}{@render notice("No listening history yet.")}{/if}
  {/if}
  {#if sel === "moods"}<div class="tiles">{#each moodChips as m (m.id)}<button data-slot="raw" class="tile" onclick={() => go("mood", m.id)}>{m.name}</button>{/each}</div>{/if}
  {#if sel !== "all" && recent.loading}{@render notice("Loading your music…")}{/if}
</div>

<style>
  .picks { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 380px), 1fr)); gap: 0 28px; margin: 0 -10px; }
  .pick { position: relative; display: flex; align-items: center; min-width: 0; padding: 0 10px; border-radius: var(--r-s); }
  .pick:hover { background: var(--tone); }
  .track { display: flex; flex: 1; align-items: center; gap: 14px; min-width: 0; height: 58px; text-align: left; }
  .track .cover { width: 44px; height: 44px; }
  .who { flex: 1; min-width: 0; }
  .t { display: block; font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .who .t4 { display: block; line-height: 1.4; }
  .current .t { color: var(--highlight); }
  .time { font-variant-numeric: tabular-nums; }
  .like { margin-left: 8px; }
  .veil { position: absolute; inset: 0; display: grid; place-items: center; background: #0a09148c; opacity: 0; }
  .pick:hover .veil, .current .veil, .track:focus-visible .veil { opacity: 1; }
</style>
