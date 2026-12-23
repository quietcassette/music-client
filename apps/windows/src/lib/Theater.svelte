<script lang="ts">
  // Theater (UI_SPEC 8): presentation-only layer over the shared player state. It owns no audio, no queue and no polling. Two views:
  // Song (artwork beside lyrics) and Video (the picture in a frame, or the whole screen). Backdrop and control bar are the app's own.
  import { onDestroy } from "svelte";
  import { fade } from "svelte/transition";
  import { api, art } from "../api";
  import { player, ui } from "./state.svelte";
  import { fxMs, theater, type TheaterMode } from "./theme.svelte";
  import Icon from "./Icon.svelte";
  import LyricsView from "./LyricsView.svelte";
  import BookChapters from "./BookChapters.svelte";
  import { books, isBook, lastBook, toBook } from "./books.svelte";
  import VideoStage from "./VideoStage.svelte";
  import { video } from "./video.svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";

  const ps = $derived(player.ps);
  const track = $derived(ps?.track ?? null);
  const cover = $derived(track?.cover_url ?? null);
  const playing = $derived(ps?.status === "playing" || ps?.status === "buffering" || ps?.status === "seeking");
  const reads = $derived(isBook(track?.id));
  const isVideo = $derived(theater.mode === "video" && !reads);
  /** The picture has the whole screen and the controls lie over it. */
  const full = $derived(isVideo && ui.fullscreen);
  let width = $state(0);
  const wide = $derived(width >= 900);
  // Next to the picture when there is room, else as captions on it.
  const side = $derived(!isVideo || (theater.videoLyrics && !full && wide));
  const captions = $derived(isVideo && theater.videoLyrics && !side);

  // Controls hide in full screen only, while playing; never while focused (keyboard), dragging, or a menu or the queue is open.
  let timer: number | undefined;
  const busy = () => ui.seeking || ui.playerMenu || !!ui.menu || !!ui.confirm || ui.right || !!document.querySelector(".bar :focus-visible, .top :focus-visible");
  const canHide = () => theater.autohide && playing && !busy() && ui.fullscreen;
  function poke() {
    ui.barShown = true;
    clearTimeout(timer);
    if (canHide()) timer = window.setTimeout(() => { if (canHide()) ui.barShown = false; else poke(); }, 3000);
  }
  $effect(() => { void [playing, theater.autohide, ui.right, ui.seeking, ui.playerMenu, isVideo, ui.fullscreen]; poke(); });
  onDestroy(() => { clearTimeout(timer); ui.barShown = true; });

  // Song and Video belong to the music, Book to the book. Each goes on where it was left.
  const modes = $derived<[TheaterMode | "book", string][]>([["song", "Song"], ["video", "Video"], ...(reads || lastBook() ? [["book", "Book"] as [TheaterMode | "book", string]] : [])]);
  const place = $derived(reads ? "book" : theater.mode);
  function turn(m: TheaterMode | "book") {
    if (m === place) return;
    if (m === "book") { theater.mode = "song"; toBook(); return; }
    if (reads) void api.backToMusic();
    theater.mode = m;
  }
  let head: HTMLDivElement | undefined = $state();
  function tabKeys(e: KeyboardEvent) {
    if (e.key !== "ArrowRight" && e.key !== "ArrowLeft") return;
    e.preventDefault();
    const i = (modes.findIndex(([m]) => m === place) + (e.key === "ArrowRight" ? 1 : modes.length - 1)) % modes.length;
    turn(modes[i][0]);
    head?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[i]?.focus();
  }
  const ms = $derived(fxMs(380));

  async function fullscreen(on: boolean) {
    if (on === ui.fullscreen) return;
    try { await getCurrentWindow().setFullscreen(on); ui.fullscreen = on; } catch { /* stay as we are */ }
  }
  // Leaving Theater gives the window back.
  onDestroy(() => void fullscreen(false));
  const pickerUp = $derived(isVideo && !video.shown && (!!video.alts || !!video.error));
</script>

<svelte:window onpointermove={poke} onpointerdown={poke} onkeydown={poke} />

<div class="th" class:idle={!ui.barShown} class:full style:--shape={video.widest} bind:clientWidth={width}>
  {#if isVideo && !full && video.frame && !pickerUp}
    {@const f = video.frame}
    <div class="frame" class:empty={!video.shown} aria-hidden="true" style="left:{f.x}px;top:{f.y}px;width:{f.w}px;height:{f.h}px"></div>
  {/if}

  {#if !full}
    <header class="top" class:hide={!ui.barShown}>
      <button data-slot="raw" class="ib" aria-label="Close Theater" title="Close (Esc)" onclick={() => (ui.theater = false)}><Icon name="chevron" size={22} /></button>
      {#if reads && !ps?.parked}<span class="what">Audiobook</span>{:else}<div class="tabs" role="tablist" aria-label="Theater view" tabindex="-1" bind:this={head} onkeydown={tabKeys}>
        {#each modes as [m, label] (m)}
          <button data-slot="raw" role="tab" aria-selected={place === m} tabindex={place === m ? 0 : -1} onclick={() => turn(m)}>{label}</button>
        {/each}
      </div>{/if}
      <span class="sp"></span>
    </header>
  {/if}

  <section class="stage" class:side class:song={!isVideo}>
    {#if isVideo}
      <VideoStage {track} rechoose={ui.rechoose} {full} {captions} raised={ui.barShown} onfullscreen={() => fullscreen(!ui.fullscreen)} />
    {:else}
      <div class="sleeve">
        <div class="plate">
          {#each [cover] as c (c)}
            <div class="cover" in:fade={{ duration: ms }} out:fade={{ duration: ms }}>
              {#if c}<img src={art(c, 640)} alt="Cover art for {track?.title ?? 'current track'}" />{:else}<span class="none"><Icon name="note" size={56} /></span>{/if}
            </div>
          {/each}
        </div>
      </div>
    {/if}
    {#if side}<div class="words">{#if reads}{#if books.now}<BookChapters v={books.now} large />{/if}{:else}<LyricsView variant="theater" />{/if}</div>{/if}
  </section>
</div>

<style>
  .th { container: theater / size; position: absolute; inset: 0; z-index: 20; display: flex; flex-direction: column; color: #fff; overflow: hidden; animation: show var(--motion-slow) var(--ease-out); }
  .th.idle { cursor: none; }
  /* The frame of the video must not move: the native picture behind the page would not follow. */
  .sleeve, .words { animation: arrive var(--motion-slow) var(--ease-out); }

  /* Edge and shadow around the picture; the picture itself is the native window behind the page. */
  .frame { position: absolute; border-radius: var(--r); pointer-events: none; box-shadow: 0 0 0 1px var(--hair), var(--shade); }
  .frame.empty { background: #0007; }

  .top, .stage { position: relative; z-index: 1; }
  .top { display: flex; align-items: center; justify-content: space-between; padding: 10px var(--gut) 0; transition: opacity var(--motion-normal); }
  .top.hide { opacity: 0; pointer-events: none; }
  .sp { width: 40px; }
  .what { padding: 8px 0; font-size: var(--t3); font-weight: 600; }

  .stage { flex: 1; min-height: 0; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); gap: clamp(20px, 3.4cqw, 60px); padding: 14px var(--gut) 18px; }
  /* The picture takes the width its shape needs; a tall or narrow one stands next to the lyrics, not in an empty half. */
  .stage.side { grid-template-columns: minmax(0, min(62cqw, (100cqh - 86px) * var(--shape))) minmax(280px, 1fr); }
  .stage.song { grid-template-columns: minmax(0, 1fr) minmax(0, 1.1fr); }
  .full .stage { position: absolute; inset: 0; padding: 0; }
  .words { min-width: 0; min-height: 0; overflow: hidden; }

  .sleeve { container-type: size; display: grid; place-items: center end; min-width: 0; min-height: 0; }
  .plate { position: relative; width: min(100cqw, 92cqh, 620px); aspect-ratio: 1; }
  .plate .cover { position: absolute; inset: 0; box-shadow: 0 0 0 1px var(--hair), 0 26px 80px #0009; }

  @container theater (max-width: 760px) {
    /* Artwork stays with the lyrics: above them instead of beside them. */
    .stage.song { grid-template: 30% minmax(0, 1fr) / minmax(0, 1fr); gap: 14px; }
    .sleeve { place-items: center; }
  }
  @media (height < 510px) { .top { padding-top: 4px; } .stage { padding-block: 6px; } }
</style>
