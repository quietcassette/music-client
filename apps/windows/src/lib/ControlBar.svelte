<script lang="ts">
  // The one control bar. It stays where it is when Theater opens; only over a full-screen video does it lie on the picture and hide.
  // The controller owns the transport: slider state is local until the listener lets go.
  import { onDestroy } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, art, fmt } from "../api";
  import { go, likes, player, pos, saveUi, toggleLike, togglePanel, ui } from "./state.svelte";
  import { beat, theater } from "./theme.svelte";
  import { seekTo } from "./clock.svelte";
  import { video } from "./video.svelte";
  import { bookPlace, books, chapterAt, goInBook, isBook, lastBook, sleepLeft, toBook } from "./books.svelte";
  import Icon from "./Icon.svelte";
  import SeekBar from "./SeekBar.svelte";
  import PlayerMenu from "./PlayerMenu.svelte";

  const ps = $derived(player.ps);
  const track = $derived(ps?.track ?? null);
  // In a book the bar is the chapter: a whole book is too long to aim at.
  const reads = $derived(isBook(track?.id));
  const book = $derived(reads && books.now && track?.album_id === "book:" + books.now.book.id ? books.now : null);
  const place = $derived(book ? bookPlace() : 0);
  const chapter = $derived(chapterAt(book, place));
  const from = $derived(chapter?.start_ms ?? 0);
  const dur = $derived(chapter ? chapter.end_ms - chapter.start_ms : (ps?.duration_ms ?? 0));
  const now = $derived(chapter ? place - from : pos.ms);
  const playing = $derived(ps?.status === "playing" || ps?.status === "buffering" || ps?.status === "seeking");
  const muted = $derived((ps?.volume ?? 100) === 0);
  const liked = $derived(!!track && likes.has(track.id));
  const canPlay = $derived(!!track || player.queue.length > 0);
  const upcoming = $derived(Math.max(0, player.queue.length - (ps?.current_index ?? -1) - 1));
  const trouble = $derived(ps?.error && (ps.status === "recovering" || ps.status === "failed") ? ps.error : "");
  const inVideo = $derived(ui.theater && theater.mode === "video");
  const over = $derived(inVideo && ui.fullscreen);
  const lyricsOn = $derived(inVideo ? theater.videoLyrics : ui.lyricsOpen);

  let value = $state(0);
  const at = $derived(Math.max(0, Math.min(ui.seeking ? value : now, dur || now)));
  // A song change during a drag drops that song's preview.
  const entry = $derived(ps?.entry_id);
  $effect(() => { void entry; ui.seeking = false; });
  let last = 50, frame = 0;
  const vol = (v: number) => { cancelAnimationFrame(frame); frame = requestAnimationFrame(() => api.setVolume(v)); };
  onDestroy(() => cancelAnimationFrame(frame));

  const rest = $derived(reads ? sleepLeft() : "");
  const unread = $derived(reads ? null : lastBook());
  let gear: HTMLElement | undefined = $state();
  function open(mode: "song" | "video") { theater.mode = mode; ui.theater = true; }
  function lyrics() {
    if (inVideo) { theater.videoLyrics = !theater.videoLyrics; saveUi(); } else togglePanel("lyrics");
  }
  async function fullscreen() {
    try { await getCurrentWindow().setFullscreen(!ui.fullscreen); ui.fullscreen = !ui.fullscreen; } catch { /* stay as we are */ }
  }
</script>

<footer class="bar" class:over class:hide={!ui.barShown} data-player-bar data-playing={playing} aria-label="Player">
  <div class="seek">
    <span class="tm">{fmt(at)}</span>
    <SeekBar value={at} max={dur || 1} pct={dur ? (at / dur) * 100 : 0} disabled={!dur}
      oninput={(v) => { ui.seeking = true; value = v; }}
      onchange={(v) => { if (ui.seeking) { if (chapter) { goInBook(from + v); pos.ms += v - now; } else seekTo(v); ui.seeking = false; } }} />
    <span class="tm end">{dur ? fmt(dur) : "—"}</span>
  </div>
  <div class="deck">
    <div class="id">
      {#if !ui.theater}
        <button data-slot="raw" class="cover s art" title="Open Theater" aria-label="Open Theater" disabled={!track} onclick={() => open("song")}>
          {#if track?.cover_url}{#key track.cover_url}<img src={art(track.cover_url, 80)} alt="" draggable="false" onerror={(e) => e.currentTarget.setAttribute("hidden", "")} />{/key}{:else}<span class="none"><Icon name="lyrics" size={20} /></span>{/if}
        </button>
      {/if}
      {#key track?.id}<div class="names">
        <div class="title cut" title={track?.title}>{book?.book.title ?? track?.title ?? "Nothing playing"}</div>
        {#if trouble}<div class="sub cut" role="status" title={trouble}>{trouble}</div>
        {:else if book}<button data-slot="raw" class="sub cut to" title={chapter?.title} onclick={() => { ui.theater = false; go("book", book!.book.id); }}>{chapter?.title || book.book.author}</button>
        {:else if track?.artist_id}<button data-slot="raw" class="sub cut to" title={track.artist_name} onclick={() => { ui.theater = false; go("artist", track!.artist_id!); }}>{track.artist_name}</button>
        {:else}<div class="sub cut">{track?.artist_name ?? "Choose a song to start"}</div>{/if}
      </div>{/key}
      {#if track && !reads}<button data-slot="raw" class="ib" class:on={liked} aria-label={liked ? "Unlike" : "Like"} title={liked ? "Unlike" : "Like"} aria-pressed={liked} onclick={(e) => { if (!liked) beat(e); toggleLike(track!); }}><Icon name="heart" filled={liked} /></button>{/if}
    </div>
    <div class="go">
      <button data-slot="raw" class="ib big" aria-label={reads ? "10 seconds back" : "Previous"} title={reads ? "10 seconds back" : "Previous"} disabled={!canPlay} onclick={() => api.transport("previous")}><Icon name={reads ? "back10" : "prev"} size={24} /></button>
      <button data-slot="raw" class="play" data-play-button aria-label={playing ? "Pause" : "Play"} title={playing ? "Pause" : "Play"} disabled={!canPlay} onclick={() => api.transport("toggle")}>{#key playing}<span class="face"><Icon name={playing ? "pause" : "play"} size={25} filled /></span>{/key}</button>
      <button data-slot="raw" class="ib big" aria-label={reads ? "30 seconds on" : "Next"} title={reads ? "30 seconds on" : "Next"} disabled={!canPlay} onclick={() => api.transport("next")}><Icon name={reads ? "on30" : "next"} size={24} /></button>
    </div>
    <div class="tools">
      <div class="vol">
        <button data-slot="raw" class="ib" aria-label={muted ? "Unmute" : "Mute"} title={muted ? "Unmute" : "Mute"} onclick={() => { if (muted) api.setVolume(last || 50); else { last = ps?.volume ?? 50; api.setVolume(0); } }}><Icon name={muted ? "mute" : "volume"} /></button>
        <input type="range" min="0" max="100" aria-label="Volume" style="--p:{ps?.volume ?? 100}" value={ps?.volume ?? 100} oninput={(e) => vol(+e.currentTarget.value)} />
      </div>
      {#if !ui.theater && !reads}<button data-slot="raw" class="ib" disabled={!track} title="Video" aria-label="Watch video" onclick={() => open("video")}><Icon name="video" /></button>{/if}
      {#if (!ui.theater || inVideo) && !reads}<button data-slot="raw" class="ib" class:on={lyricsOn} disabled={!track} aria-pressed={lyricsOn} aria-label="Lyrics" title={lyricsOn ? "Hide lyrics" : "Show lyrics"} onclick={lyrics}><Icon name="lyrics" /></button>{/if}
      <button data-slot="raw" class="ib" class:on={ui.queueOpen} aria-pressed={ui.queueOpen} aria-label="Queue" title="Queue · {upcoming} upcoming" onclick={() => togglePanel("queue")}><Icon name="queue" /></button>
      {#if reads && ps?.parked}<button data-slot="raw" class="btn pill" title="Back to {ps.parked.title}" onclick={() => api.backToMusic()}><Icon name="note" size={16} /><span>Music</span></button>
      {:else if unread && track}<button data-slot="raw" class="ib" title="Back to {unread.title}" aria-label="Back to your book" onclick={toBook}><Icon name="book" /></button>{/if}
      <div class="pop">
        {#if reads}<span class="two" bind:this={gear}>
          <button data-slot="raw" class="btn pill" class:on={ui.playerMenu} aria-expanded={ui.playerMenu} aria-label="Speed" title="Speed" onclick={() => (ui.playerMenu = !ui.playerMenu)}>{+books.speed.toFixed(2)}x</button>
          <button data-slot="raw" class="btn pill" class:on={!!rest} aria-expanded={ui.playerMenu} aria-label="Sleep timer" title="Sleep timer" onclick={() => (ui.playerMenu = !ui.playerMenu)}><Icon name="sleep" size={16} />{#if rest}<span>{rest}</span>{/if}</button>
        </span>{:else}
        <button data-slot="raw" class="ib" class:on={ui.playerMenu} bind:this={gear} aria-expanded={ui.playerMenu} aria-label="Player settings" title="Shuffle, repeat, speed and quality" onclick={() => (ui.playerMenu = !ui.playerMenu)}><Icon name="settings" /></button>{/if}
        {#if ui.playerMenu}<PlayerMenu quality={inVideo && video.shown} anchor={gear} />{/if}
      </div>
      {#if ui.theater}<button data-slot="raw" class="ib" title={ui.fullscreen ? "Exit full screen" : "Full screen"} aria-label={ui.fullscreen ? "Exit full screen" : "Full screen"} onclick={fullscreen}><Icon name={ui.fullscreen ? "shrink" : "theater"} /></button>
      {:else}<button data-slot="raw" class="ib" disabled={!track} title="Theater" aria-label="Expand to Theater" onclick={() => open("song")}><Icon name="expand" /></button>{/if}
    </div>
  </div>
</footer>

<style>
  .bar { position: relative; z-index: 32; flex: none; container: bar / inline-size; padding: 6px var(--gut) 16px; color: #fff; transition: opacity var(--motion-normal); }
  .over { position: absolute; inset: auto 0 0; padding-top: 90px; background: linear-gradient(transparent, #000000b8 58%, #000000e0); }
  .hide { opacity: 0; pointer-events: none; }
  .seek { display: flex; align-items: center; gap: 14px; }
  .tm { min-width: 40px; font-size: var(--t4); font-weight: 600; font-variant-numeric: tabular-nums; color: var(--ink-2); }
  .tm.end { text-align: right; }
  .deck { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); align-items: center; gap: 20px; margin-top: 6px; min-height: 56px; }
  .id { display: flex; align-items: center; gap: 13px; min-width: 0; }
  .art { width: 54px; height: 54px; }
  .art:enabled:hover img { opacity: .8; }
  .art img { animation: show var(--motion-normal) var(--ease-out); }
  .names { min-width: 0; animation: slip var(--motion-normal) var(--ease-out); }
  @keyframes slip { from { opacity: 0; transform: translateX(10px); } }
  .title { font-size: var(--t2); font-weight: 700; line-height: 1.25; letter-spacing: -.03em; }
  .sub { display: block; max-width: 100%; margin-top: 1px; font-size: var(--t3); line-height: 1.35; text-align: left; color: var(--ink-2); }
  .to:hover { color: #fff; text-decoration: underline; }
  .go { display: flex; align-items: center; gap: 14px; }
  .play { display: grid; place-items: center; width: 56px; height: 56px; border-radius: 50%; background: #fff; color: var(--on-white); transition: scale var(--motion-fast) var(--ease-out); }
  .play:enabled:hover { scale: 1.05; }
  .play:enabled:active { scale: .93; }
  .face { display: grid; animation: face var(--motion-normal) var(--ease-out); }
  @keyframes face { from { opacity: 0; transform: scale(.6); } }
  .play:disabled { opacity: .45; }
  .big { width: 46px; height: 46px; color: #fff; }
  .tools { display: flex; align-items: center; justify-content: flex-end; gap: 4px; min-width: 0; }
  .vol { display: flex; align-items: center; margin-right: 6px; }
  .vol input { --fill: #fff; width: 92px; }
  .pop { position: relative; }
  .two { display: flex; gap: 6px; }
  .pill { height: 34px; padding: 0 13px; gap: 6px; font-variant-numeric: tabular-nums; }
  .pill.on { color: var(--highlight); }
  @container bar (max-width: 900px) { .pill > span { display: none; } }
  @container bar (max-width: 960px) { .vol input { display: none; } .vol { margin: 0; } }
  @container bar (max-width: 760px) {
    .deck { grid-template: auto auto / minmax(0, 1fr) auto; gap: 4px 10px; }
    .go { grid-area: 2 / 1 / 3 / 3; justify-self: center; }
    .tools { grid-area: 1 / 2; gap: 0; }
    .art { width: 44px; height: 44px; }
    .title { font-size: var(--t3); }
    .sub { font-size: var(--t4); }
  }
  @container bar (max-width: 520px) { .vol { display: none; } .id > .ib { display: none; } }
  @media (height < 560px) { .bar { padding-bottom: 8px; } .deck { margin-top: 0; } .play { width: 44px; height: 44px; } }
</style>
