<script lang="ts">
  import PageHead from "../PageHead.svelte";
  import Places from "../Tabs.svelte";
  // Listening stats page (adapted from Limusic v1.5.0 routes/stats/+page.svelte, GPL-3.0).
  import { untrack } from "svelte";
  import { api, art, type StatsSummary, type TopArtistStat } from "../../api";
  import { avatarCache, fail, go, likes, playEntity, playList, player, toast, toggleLike, ui } from "../state.svelte";
  import { look } from "../theme.svelte";
  import { bigDuration, listened, pctChange, rangeStartUtc, RANGES, toBars, type Range } from "../stats";
  import * as Tabs from "$lib/components/ui/tabs/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Skeleton } from "$lib/components/ui/skeleton/index.js";
  import SectionTitle from "../SectionTitle.svelte";
  import Card from "../Card.svelte";
  import Icon from "../Icon.svelte";
  import ListeningChart from "../ListeningChart.svelte";
  import ListeningWhen from "../ListeningWhen.svelte";
  import { HugeiconsIcon } from "@hugeicons/svelte";
  import {
    Album02Icon,
    ArrowDownRight01Icon,
    ArrowRight01Icon,
    ArrowUpRight01Icon,
    Chart02Icon,
    Clock01Icon,
    FireIcon,
    MusicNote01Icon,
    NextIcon,
    PlayCircleIcon,
    UserIcon,
    UserMultiple02Icon,
    UserStar01Icon,
  } from "@hugeicons/core-free-icons";

  let range = $state<Range>("30d");
  let stats = $state.raw<StatsSummary | null>(null);
  let shown = $state<Range>("30d");
  let statsEnabled = $state(true);
  let error = $state("");
  let pending = $state(false);
  let seq = 0;

  async function load(r: Range) {
    const mine = ++seq;
    range = r;
    pending = true;
    error = "";
    try {
      const [s, cfg] = await Promise.all([api.statsQuery(rangeStartUtc(r), null, 10), api.settings().catch(() => null)]);
      if (mine !== seq) return;
      stats = s;
      shown = r;
      if (cfg) statsEnabled = cfg.stats_enabled;
      error = "";
    } catch (e) {
      if (mine === seq) error = String(e) || "Unavailable";
    } finally {
      if (mine === seq) pending = false;
    }
  }

  const trackId = $derived(player.ps?.track?.id);
  $effect(() => {
    trackId; ui.reload;
    untrack(() => load(range));
  });

  // Load real artist avatars for top artists (bounded session cache)
  let photos = $state<Record<string, string>>({});
  $effect(() => {
    const list = stats?.topArtists ?? [];
    for (const a of list) {
      if (!a.id || photos[a.id]) continue;
      if (avatarCache[a.id]) {
        photos = { ...photos, [a.id]: avatarCache[a.id]! };
        continue;
      }
      if (avatarCache[a.id] === null) continue;
      api
        .artistView(a.id)
        .then((v) => {
          const src = v.artist.avatar_url;
          avatarCache[a.id!] = src ?? null;
          if (src) photos = { ...photos, [a.id!]: src };
        })
        .catch(() => {
          avatarCache[a.id!] = null;
        });
    }
  });

  const artistImg = (a: TopArtistStat) => (a.id ? photos[a.id] : null) || a.thumbnail;
  const chart = $derived(stats ? toBars(stats.days, shown) : []);
  const monthly = $derived(chart[0]?.key.length === 7);
  const average = $derived(chart.length ? (stats?.secs ?? 0) / chart.length : 0);
  const peak = $derived(chart.reduce<(typeof chart)[number] | undefined>((top, b) => (b.secs > (top?.secs ?? 0) ? b : top), undefined));
  const delta = $derived(stats ? pctChange(stats.secs, stats.prevSecs) : null);
  const total = $derived(bigDuration(stats?.secs ?? 0));
  const cover = $derived(stats?.topSongs[0]?.track.cover_url ?? stats?.topArtists[0]?.thumbnail ?? null);
  const skipRate = $derived(stats && stats.plays + stats.skips > 0 ? Math.round((stats.skips / (stats.plays + stats.skips)) * 100) : 0);

  const recapYear = $derived(stats?.availableYears[0] ?? new Date().getFullYear());
  const recapCovers = $derived(stats?.topSongs.slice(0, 3).map((s) => s.track.cover_url).filter((u): u is string => !!u) ?? []);
  const rangeLabel = $derived(
    shown === "7d"
      ? "listened in the last 7 days"
      : shown === "30d"
        ? "listened in the last 30 days"
        : shown === "12m"
          ? "listened in the last 12 months"
          : "listened all time",
  );
  const comparedLabel = $derived(
    shown === "7d" ? "vs. the 7 days before" : shown === "30d" ? "vs. the 30 days before" : "vs. the 12 months before",
  );
  const startDateStr = $derived(
    stats?.firstAt ? new Date(stats.firstAt * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" }) : "",
  );
  const partialHistory = $derived.by(() => {
    if (!stats?.firstAt) return false;
    const s = rangeStartUtc(shown);
    return (s !== null && stats.firstAt > s) || stats.priorHistoryCount > 0;
  });

  async function exportStats() {
    try {
      const res = await api.statsExport();
      toast(`Exported ${res.count} records to ${res.path}`);
    } catch (e) {
      fail(e);
    }
  }

  function clearStatsPrompt() {
    ui.confirm = {
      title: "Clear listening statistics?",
      body: "All locally recorded listening time, play counts, streaks, and skip records for this account will be permanently deleted. Your YouTube Music library and playlists are not affected.",
      action: "Clear stats",
      run: async () => {
        try {
          await api.statsClear();
          toast("Listening statistics cleared");
          await load(range);
        } catch (e) {
          fail(e);
        }
      },
    };
  }
</script>

<div class="page scroll statistics">
  <PageHead title="Stats">
    {#if !statsEnabled}<span class="t4">Recording paused</span>{/if}
    {#if stats?.firstAt}<Places items={RANGES} bind:value={() => shown, (v) => load(v as Range)} label="Time range" />{/if}
  </PageHead>
  <header>
    {#if error}
      <p class="retry" role="alert">Couldn’t load stats for {RANGES.find(([r]) => r === range)?.[1]}. <button data-slot="raw" onclick={() => load(range)}>Retry</button></p>
    {:else if pending && stats}<p role="status" class="mt-4 text-sm text-muted-foreground">Updating stats…</p>{/if}

    {#if stats?.firstAt}
      <div class="sum"><div>
        <p class="total">
          {#each total as part, i (i)}
            <b>{part.n}</b><span>{part.unit}</span>
          {/each}
        </p>
        <p class="mt-3 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted-foreground">
          <span>{rangeLabel}</span>
          {#if delta !== null && shown !== "all"}
            <b>{delta > 0 ? `+${delta}%` : `${delta}%`}</b>
            <span>{comparedLabel}</span>
          {/if}
        </p>
        {#if partialHistory}
          <p class="mt-2 text-xs text-muted-foreground/80">
            Counting since {startDateStr}. Plays from before then aren’t included.
          </p>
        {/if}
      </div>

        {#if stats.plays > 0}
          <button data-slot="raw" class="btn main" onclick={() => { ui.recapYear = recapYear; ui.recapOpen = true; }}>{recapYear} Recap</button>
        {/if}
      </div>
      <div class="metrics">
        <div>
          <div class="t4">Plays</div>
          <div class="n">{stats.plays.toLocaleString()}</div>
        </div>
        <div>
          <div class="t4">Songs</div>
          <div class="n">{stats.songs.toLocaleString()}{#if shown !== "all" && stats.newSongs}<span class="t4">{stats.newSongs} new</span>{/if}</div>
        </div>
        <div>
          <div class="t4">Artists</div>
          <div class="n">{stats.artists.toLocaleString()}</div>
        </div>
        <div>
          <div class="t4">Albums</div>
          <div class="n">{stats.albums.toLocaleString()}</div>
        </div>
        <div>
          <div class="t4">Day streak</div>
          <div class="n">{stats.streak}{#if stats.bestStreak > stats.streak}<span class="t4">Best: {stats.bestStreak}</span>{/if}</div>
        </div>
        <div>
          <div class="t4">Skipped</div>
          <div class="n">{stats.skips.toLocaleString()}{#if stats.skips > 0}<span class="t4">{skipRate}%</span>{/if}</div>
        </div>
      </div>
    {:else if !stats && !error}
      <div class="pt-6" aria-hidden="true">
        <Skeleton class="h-16 w-72 rounded-lg" />
        <Skeleton class="mt-4 h-4 w-56 rounded" />
        <div class="mt-8 grid grid-cols-2 gap-3 lg:grid-cols-4">
          {#each Array(4) as _, i (i)}<Skeleton class="h-[5.25rem] rounded-2xl" />{/each}
        </div>
      </div>
    {/if}
  </header>

  {#if stats && !stats.firstAt}
    <div class="empty">
      <h2>No listening stats yet</h2>
      <p>Play music to build your listening time, streaks, top artists and yearly recap. These stats stay on this PC.{#if stats.priorHistoryCount > 0}{" "}{stats.priorHistoryCount.toLocaleString()} older plays have no listening time, so they aren’t counted.{/if}</p>
    </div>
  {:else if stats}
    <div class="parts">
      <section>
        <SectionTitle title="Listening activity" />
        <div class="mb-4 flex flex-wrap gap-x-10 gap-y-2">
          <div class="flex flex-col gap-0.5"><span class="t4">{monthly ? "Monthly average" : "Daily average"}</span><span class="text-sm font-semibold">{listened(average)}</span></div>
          {#if peak}
            <div class="flex flex-col gap-0.5">
              <span class="t4">{monthly ? "Busiest month" : "Busiest day"}</span>
              <span class="text-sm font-semibold">
                {peak.date.toLocaleDateString(undefined, monthly ? { month: "long", year: "numeric" } : { weekday: "short", month: "short", day: "numeric" })}
                <span class="font-normal text-muted-foreground"> · {listened(peak.secs)}</span>
              </span>
            </div>
          {/if}
        </div>
        <ListeningChart bars={chart} {monthly} peak={peak?.key} />
      </section>

      {#if stats.plays > 0}
        <div class="rankings grid gap-10">
          {#if stats.topArtists.length}
            <section class="min-w-0">
              <SectionTitle title="Top artists" />
              <div class="rows">
                {#each stats.topArtists as a, i (a.name + (a.id ?? i))}
                  <button data-slot="raw" class="row" onclick={() => a.id && go("artist", a.id)}>
                    <span class="rank">{i + 1}</span><span class="cover s round">{#if artistImg(a)}<img src={art(artistImg(a)!, 80)} alt="" />{:else}<span class="none"><Icon name="person" size={20} /></span>{/if}</span>
                    <span class="who"><span class="t cut">{a.name}</span><span class="t4 cut">{a.plays} plays · {listened(a.secs)}</span></span>
                  </button>
                {/each}
              </div>
            </section>
          {/if}

          {#if stats.topSongs.length}
            <section class="min-w-0">
              <SectionTitle title="Top songs" />
              <div class="rows">
                {#each stats.topSongs as s, i (s.track.id)}
                  <button data-slot="raw" class="row" data-prepare={s.track.id} title="Play {s.track.title}" onclick={() => playList(stats!.topSongs.map((x) => x.track), i, "stats:top")}>
                    <span class="rank">{i + 1}</span><span class="cover s">{#if s.track.cover_url}<img src={art(s.track.cover_url, 44)} alt="" />{/if}</span>
                    <span class="who"><span class="t cut">{s.track.title}</span><span class="t4 cut">{s.track.artist_name} · {s.plays} plays · {listened(s.secs)}</span></span>
                  </button>
                {/each}
              </div>
            </section>
          {/if}
        </div>

        {#if stats.topAlbums.length}
          <section>
            <SectionTitle title="Top albums" />
            <div class="media-grid">
              {#each stats.topAlbums as al (al.title + (al.id ?? ""))}
                <Card
                  title={al.title}
                  sub="{al.plays} plays · {listened(al.secs)}"
                  img={al.thumbnail}
                  onclick={() => al.id && go("album", al.id)}
                  onplay={al.id ? () => playEntity("album", al.id!) : undefined}
                />
              {/each}
            </div>
          </section>
        {/if}

        <section>
          <SectionTitle title="When you listen" />
          <ListeningWhen hours={stats.hours} />
        </section>
      {/if}

      <div class="tail">
        <span class="t4">Stored on this PC only.</span>
        <button data-slot="raw" class="link" onclick={exportStats}>Export</button>
        <button data-slot="raw" class="link" onclick={() => { ui.settingsTab = "general"; ui.settingsOpen = true; }}>Privacy</button>
        <button data-slot="raw" class="link" onclick={clearStatsPrompt}>Clear stats</button>
      </div>
    </div>
  {/if}
</div>

<style>
  .sum { display: flex; flex-wrap: wrap; align-items: flex-end; justify-content: space-between; gap: 18px; }
  .total { margin: 0; font-size: var(--t0); line-height: 1.05; letter-spacing: -.045em; }
  .total span { margin: 0 .5em 0 .14em; font-size: .5em; font-weight: 700; letter-spacing: -.02em; color: var(--ink-2); }
  .metrics { display: flex; flex-wrap: wrap; gap: 18px 48px; margin-top: 26px; }
  .n { font-size: var(--t2); font-weight: 700; font-variant-numeric: tabular-nums; }
  .n .t4 { margin-left: 8px; font-weight: 600; }
  .parts { display: flex; flex-direction: column; gap: 40px; padding-top: 34px; }
  .rankings { gap: 40px 48px; }
  .rows { margin: 0 -10px; }
  .row { display: flex; align-items: center; gap: 14px; width: 100%; height: 58px; padding: 0 10px; border-radius: var(--r-s); text-align: left; }
  .row:hover { background: var(--tone); }
  .rank { width: 20px; text-align: right; font-size: var(--t4); font-variant-numeric: tabular-nums; color: var(--ink-3); }
  .row .cover { width: 44px; height: 44px; }
  .who { min-width: 0; }
  .t { display: block; font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .who .t4 { display: block; }
  .tail { display: flex; flex-wrap: wrap; gap: 8px 22px; align-items: center; }
  @container workspace (width >= 930px) { .rankings { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
</style>
