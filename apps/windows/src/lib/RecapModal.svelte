<script lang="ts">
  import Backdrop from "./Backdrop.svelte";
  // Immersive Annual Recap story modal (adapted from Limusic v1.5.0 Recap.svelte, GPL-3.0).
  import { onMount } from "svelte";
  import { api, art, type StatsSummary } from "../api";
  import { fail, playList, toast, ui } from "./state.svelte";
  import { byHour, listened, listenerType, yearWindowUtc } from "./stats";
  import { HugeiconsIcon } from "@hugeicons/svelte";
  import { ArrowLeft01Icon, ArrowRight01Icon, Cancel01Icon, PlayIcon, PlayListAddIcon } from "@hugeicons/core-free-icons";

  let year = $state(ui.recapYear || new Date().getFullYear());
  let stats = $state.raw<StatsSummary | null>(null);
  let err = $state("");
  let idx = $state(0);
  let creating = $state(false);
  let viewEl: HTMLElement | undefined = $state();

  let request = 0;
  async function loadYear(y: number) {
    const current = ++request;
    year = y;
    idx = 0;
    err = "";
    const [since, until] = yearWindowUtc(y);
    try {
      const data = await api.statsQuery(since, until, 50);
      if (current === request) stats = data;
    } catch (e) {
      if (current === request) err = String(e);
    }
  }

  onMount(() => {
    loadYear(year);
    const opener = document.activeElement as HTMLElement | null;
    viewEl?.focus();
    return () => opener?.focus();
  });

  const years = $derived(stats?.availableYears.length ? stats.availableYears : [year]);
  const [since, until] = $derived(yearWindowUtc(year));
  const nowSec = Math.floor(Date.now() / 1000);
  const partialYear = $derived(nowSec < until || (stats?.firstAt != null && stats.firstAt > since));
  const mins = $derived(Math.round((stats?.secs ?? 0) / 60));
  const topSong = $derived(stats?.topSongs[0] ?? null);
  const topArtist = $derived(stats?.topArtists[0] ?? null);
  const topAlbum = $derived(stats?.topAlbums[0] ?? null);
  const clock = $derived(stats ? byHour(stats.hours) : []);
  const maxClock = $derived(Math.max(1, ...clock));
  const archetype = $derived(
    stats
      ? listenerType({
          secs: stats.secs,
          plays: stats.plays,
          songs: stats.songs,
          topArtistSecs: topArtist?.secs ?? 0,
          topSongPlays: topSong?.plays ?? 0,
        })
      : { title: "The Curator", desc: "" },
  );

  const SLIDES = ["intro", "time", "songs", "artists", "albums", "outro"] as const;
  const slide = $derived(SLIDES[idx] ?? "intro");

  // One look with the rest of the app: white on the cover-coloured backdrop.
  const pal = { bg: "var(--on-white)", ink: "#ffffff", pop: "var(--highlight)" };

  function close() {
    ui.recapOpen = false;
  }
  function next() {
    if (idx < SLIDES.length - 1) idx++;
  }
  function prev() {
    if (idx > 0) idx--;
  }
  function onKey(e: KeyboardEvent) {
    if (e.key === "Tab" && viewEl) {
      const buttons = [...viewEl.querySelectorAll<HTMLButtonElement>("button:enabled")];
      const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (buttons.length && (i < 0 || i === (e.shiftKey ? 0 : buttons.length - 1))) {
        e.preventDefault();
        buttons[e.shiftKey ? buttons.length - 1 : 0].focus();
      }
    }
    if (e.key === "Escape") close();
    else if (e.key === "ArrowRight") next();
    else if (e.key === "ArrowLeft") prev();
  }

  async function createRecapPlaylist() {
    if (!stats?.topSongs.length || creating) return;
    if (ui.auth !== "authenticated") {
      toast("Sign in via Settings > Account to save a YouTube Music playlist.", "error");
      return;
    }
    creating = true;
    try {
      const pid = await api.playlistCreate(`My ${year} Recap`);
      for (const s of stats.topSongs.slice(0, 25)) {
        await api.playlistAdd(pid, s.track);
      }
      toast(`Created playlist "My ${year} Recap"`);
    } catch (e) {
      fail(e);
    }
    creating = false;
  }
</script>

<div
  bind:this={viewEl}
  tabindex="-1"
  role="dialog"
  aria-modal="true"
  aria-label="{year} Listening Recap"
  onkeydown={onKey}
  class="fixed inset-0 z-50 isolate flex flex-col recap justify-between overflow-y-auto p-6 transition-colors duration-300 outline-none sm:p-8"
  style="background:color-mix(in oklab, var(--background) 45%, #0b090d)"
>
  <Backdrop cover={stats?.topSongs[0]?.track.cover_url ?? null} />
  <header class="flex flex-wrap items-center justify-between gap-4">
    <div class="flex flex-1 items-center gap-2">
      {#each SLIDES as _, i}
        <button
          type="button"
          data-slot="raw"
          aria-label="Slide {i + 1}"
          onclick={() => (idx = i)}
          class="h-1.5 flex-1 cursor-pointer rounded-full transition-opacity"
          style="background:{pal.ink};opacity:{i <= idx ? 0.9 : 0.22}"
        ></button>
      {/each}
    </div>

    <div class="flex items-center gap-2">
      {#each years as y (y)}
        <button
          type="button"
          data-slot="raw"
          onclick={() => loadYear(y)}
          class="cursor-pointer rounded-full px-3 py-1 text-xs font-bold transition-colors"
          style={y === year ? `background:${pal.ink};color:${pal.bg}` : `border:1px solid color-mix(in srgb, ${pal.ink} 30%, transparent)`}
        >
          {y}
        </button>
      {/each}
      {#if partialYear}
        <span class="rounded-full px-2.5 py-1 text-[11px] font-semibold" style="background:color-mix(in srgb, {pal.ink} 14%, transparent)">
          Partial year
        </span>
      {/if}
      <button
        type="button"
        data-slot="raw"
        aria-label="Close Recap"
        title="Close (Esc)"
        onclick={close}
        class="grid size-9 cursor-pointer place-items-center rounded-full"
        style="background:color-mix(in srgb, {pal.ink} 12%, transparent)"
      >
        <HugeiconsIcon icon={Cancel01Icon} size={18} />
      </button>
    </div>
  </header>

  <main class="mx-auto flex w-full max-w-4xl flex-1 flex-col justify-center py-5">
    {#if err}
      <p class="text-center text-base font-medium">{err} <button data-slot="raw" class="cursor-pointer underline" onclick={() => loadYear(year)}>Retry</button></p>
    {:else if !stats}
      <p class="text-center text-lg font-medium opacity-80">Loading {year} Recap…</p>
    {:else if stats.plays === 0}
      <div class="text-center">
        <h2 class="font-heading text-4xl font-black">No plays recorded in {year}</h2>
        <p class="mt-3 opacity-80">Select another year above or keep listening to build this year's recap.</p>
      </div>
    {:else if slide === "intro"}
      <div class="flex flex-col items-start gap-6">
        <span class="rounded-full px-3 py-1 text-xs font-bold uppercase tracking-wider" style="background:{pal.ink};color:{pal.bg}">{year} in Music</span>
        <h2 class="font-heading text-5xl font-black tracking-tight sm:text-7xl">Your {year} Recap</h2>
        <p class="max-w-xl text-lg font-medium opacity-85">
          {listened(stats.secs)} across {stats.plays.toLocaleString()} plays, {stats.songs.toLocaleString()} songs, and {stats.artists.toLocaleString()} artists.
          {#if partialYear}Recorded locally from {stats.firstAt ? new Date(stats.firstAt * 1000).toLocaleDateString() : `${year}`}.{/if}
        </p>
        <button
          type="button"
          data-slot="raw"
          onclick={next}
          class="inline-flex cursor-pointer items-center gap-2 rounded-full px-6 py-3 text-base font-bold"
          style="background:{pal.ink};color:{pal.bg}"
        >
          Start Recap <HugeiconsIcon icon={ArrowRight01Icon} size={18} />
        </button>
      </div>
    {:else if slide === "time"}
      <div class="grid gap-8 sm:grid-cols-2 sm:items-center">
        <div>
          <div class="text-sm font-bold uppercase tracking-wider opacity-80">Time listened</div>
          <div class="mt-2 font-heading text-6xl font-black tabular-nums sm:text-8xl">{mins.toLocaleString()}</div>
          <div class="text-2xl font-bold opacity-90">minutes ({listened(stats.secs)})</div>
        </div>
        <div class="grid grid-cols-2 gap-4">
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 12%, transparent)">
            <div class="text-xs opacity-75">Qualifying plays</div>
            <div class="mt-1 font-heading text-3xl font-bold tabular-nums">{stats.plays.toLocaleString()}</div>
          </div>
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 12%, transparent)">
            <div class="text-xs opacity-75">Best streak</div>
            <div class="mt-1 font-heading text-3xl font-bold tabular-nums">{stats.bestStreak} days</div>
          </div>
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 12%, transparent)">
            <div class="text-xs opacity-75">Unique songs</div>
            <div class="mt-1 font-heading text-3xl font-bold tabular-nums">{stats.songs.toLocaleString()}</div>
          </div>
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 12%, transparent)">
            <div class="text-xs opacity-75">Skipped songs</div>
            <div class="mt-1 font-heading text-3xl font-bold tabular-nums">{stats.skips.toLocaleString()}</div>
          </div>
        </div>
      </div>
    {:else if slide === "songs"}
      <div class="grid gap-8 sm:grid-cols-[16rem_1fr] sm:items-center">
        {#if topSong}
          <div class="flex flex-col items-start gap-3">
            {#if topSong.track.cover_url}<img src={art(topSong.track.cover_url, 400)} alt="" class="aspect-square w-56 rounded-2xl object-cover shadow-2xl" />{/if}
            <div class="text-xs font-bold uppercase tracking-wider" style="color:{pal.pop}">#1 Song</div>
            <div class="font-heading text-2xl font-black leading-tight">{topSong.track.title}</div>
            <div class="text-sm opacity-80">{topSong.track.artist_name} · {topSong.plays} plays</div>
          </div>
        {/if}
        <div class="flex flex-col gap-2">
          <div class="mb-1 text-xs font-bold uppercase tracking-wider opacity-75">Top 5 Songs</div>
          {#each stats.topSongs.slice(0, 5) as s, i (s.track.id)}
            <div class="flex items-center gap-3 rounded-xl px-3 py-2" style="background:color-mix(in srgb, {pal.ink} 10%, transparent)">
              <span class="w-5 font-heading font-bold tabular-nums">{i + 1}</span>
              {#if s.track.cover_url}<img src={art(s.track.cover_url, 44)} alt="" class="size-10 rounded-md object-cover" />{/if}
              <div class="min-w-0 flex-1">
                <div class="truncate font-semibold">{s.track.title}</div>
                <div class="truncate text-xs opacity-75">{s.track.artist_name}</div>
              </div>
              <span class="text-xs font-semibold tabular-nums opacity-85">{s.plays} plays</span>
            </div>
          {/each}
        </div>
      </div>
    {:else if slide === "artists"}
      <div class="flex flex-col gap-6">
        <div class="text-xs font-bold uppercase tracking-wider" style="color:{pal.pop}">Top Artists of {year}</div>
        {#if topArtist}
          <div class="flex flex-wrap items-center gap-6">
            {#if topArtist.thumbnail}<img src={art(topArtist.thumbnail, 320)} alt="" class="size-36 rounded-full object-cover shadow-2xl" />{/if}
            <div>
              <div class="font-heading text-4xl font-black sm:text-5xl">{topArtist.name}</div>
              <div class="mt-2 text-lg opacity-80">{topArtist.plays} plays · {listened(topArtist.secs)}</div>
            </div>
          </div>
        {/if}
        <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
          {#each stats.topArtists.slice(1, 5) as a, i (a.name + i)}
            <div class="flex items-center gap-3 rounded-xl p-3" style="background:color-mix(in srgb, {pal.ink} 10%, transparent)">
              {#if a.thumbnail}<img src={art(a.thumbnail, 80)} alt="" class="size-10 rounded-full object-cover" />{/if}
              <div class="min-w-0">
                <div class="truncate text-sm font-bold">{a.name}</div>
                <div class="truncate text-xs opacity-75">{listened(a.secs)}</div>
              </div>
            </div>
          {/each}
        </div>
      </div>
    {:else if slide === "albums"}
      <div class="grid gap-8 sm:grid-cols-2 sm:items-center">
        <div>
          <div class="text-xs font-bold uppercase tracking-wider opacity-75">Listener Archetype</div>
          <h3 class="mt-1 font-heading text-4xl font-black">{archetype.title}</h3>
          <p class="mt-2 text-sm opacity-85">{archetype.desc}</p>
          <div class="mt-6 text-xs font-bold uppercase tracking-wider opacity-75">24-hour listening clock</div>
          <div class="mt-2 flex h-20 items-end gap-1">
            {#each clock as sec, h (h)}
              <div class="flex-1 rounded-t" style="height:{Math.max(6, (sec / maxClock) * 100)}%;background:{pal.ink};opacity:{sec > 0 ? 0.85 : 0.2}" title="{h}:00 · {listened(sec)}"></div>
            {/each}
          </div>
        </div>
        <div>
          {#if topAlbum}
            <div class="rounded-2xl p-5" style="background:color-mix(in srgb, {pal.ink} 10%, transparent)">
              <div class="text-xs font-bold uppercase tracking-wider opacity-75">#1 Album</div>
              <div class="mt-3 flex items-center gap-4">
                {#if topAlbum.thumbnail}<img src={art(topAlbum.thumbnail, 160)} alt="" class="size-24 rounded-xl object-cover shadow-lg" />{/if}
                <div class="min-w-0">
                  <div class="truncate font-heading text-xl font-black">{topAlbum.title}</div>
                  <div class="truncate text-sm opacity-80">{topAlbum.artistName}</div>
                  <div class="mt-1 text-xs opacity-75">{topAlbum.plays} plays · {listened(topAlbum.secs)}</div>
                </div>
              </div>
            </div>
          {/if}
        </div>
      </div>
    {:else}
      <div class="flex flex-col items-start gap-6">
        <div class="text-xs font-bold uppercase tracking-wider" style="color:{pal.pop}">{year} Recap Summary</div>
        <h2 class="font-heading text-4xl font-black sm:text-5xl">{listened(stats.secs)} of music in {year}</h2>
        <div class="grid w-full gap-4 sm:grid-cols-3">
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 8%, transparent)">
            <div class="text-xs opacity-70">Top Artist</div>
            <div class="mt-1 truncate font-heading text-lg font-bold">{topArtist?.name ?? "—"}</div>
          </div>
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 8%, transparent)">
            <div class="text-xs opacity-70">Top Song</div>
            <div class="mt-1 truncate font-heading text-lg font-bold">{topSong?.track.title ?? "—"}</div>
          </div>
          <div class="rounded-2xl p-4" style="background:color-mix(in srgb, {pal.ink} 8%, transparent)">
            <div class="text-xs opacity-70">Top Album</div>
            <div class="mt-1 truncate font-heading text-lg font-bold">{topAlbum?.title ?? "—"}</div>
          </div>
        </div>
        <div class="flex flex-wrap gap-3 pt-2">
          <button
            type="button"
            data-slot="raw"
            onclick={() => {
              playList(stats!.topSongs.map((s) => s.track), 0, `recap:${year}`);
              close();
            }}
            class="inline-flex cursor-pointer items-center gap-2 rounded-full px-5 py-2.5 text-sm font-bold"
            style="background:{pal.pop};color:{pal.bg}"
          >
            <HugeiconsIcon icon={PlayIcon} size={16} /> Play Top Songs
          </button>
          <button
            type="button"
            data-slot="raw"
            disabled={creating}
            onclick={createRecapPlaylist}
            class="inline-flex cursor-pointer items-center gap-2 rounded-full px-5 py-2.5 text-sm font-bold"
            style="border:1px solid color-mix(in srgb, {pal.ink} 35%, transparent)"
          >
            <HugeiconsIcon icon={PlayListAddIcon} size={16} /> {creating ? "Creating…" : `Create ${year} Recap Playlist`}
          </button>
        </div>
      </div>
    {/if}
  </main>

  <footer class="flex items-center justify-between">
    <button
      type="button"
      data-slot="raw"
      disabled={idx === 0}
      onclick={prev}
      class="inline-flex cursor-pointer items-center gap-1.5 rounded-full px-4 py-2 text-sm font-semibold disabled:opacity-30"
      style="background:color-mix(in srgb, {pal.ink} 12%, transparent)"
    >
      <HugeiconsIcon icon={ArrowLeft01Icon} size={16} /> Previous
    </button>
    <span class="text-xs font-semibold opacity-70">{idx + 1} / {SLIDES.length}</span>
    <button
      type="button"
      data-slot="raw"
      disabled={idx === SLIDES.length - 1}
      onclick={next}
      class="inline-flex cursor-pointer items-center gap-1.5 rounded-full px-4 py-2 text-sm font-semibold disabled:opacity-30"
      style="background:color-mix(in srgb, {pal.ink} 12%, transparent)"
    >
      Next <HugeiconsIcon icon={ArrowRight01Icon} size={16} />
    </button>
  </footer>
</div>

<style>
  :global([data-fx="reduced"]) .recap { transition:none; }
  .recap :global(h2) { letter-spacing:-.04em; font-size:clamp(1.8rem,5vh,3.5rem); }
  .recap :global(header), .recap :global(footer) { flex-shrink:0; }
  @media (prefers-reduced-motion:reduce) { .recap { transition:none; } }
</style>
