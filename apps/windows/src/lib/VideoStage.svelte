<script lang="ts">
  // Theater's Video mode. Owns no picture: it shapes a frame to the video, reports where that is, and uncovers it once a decoded
  // picture is in place. Until then it shows loading, choice and error states. Theater paints everything around the frame.
  import { onDestroy, onMount, untrack } from "svelte";
  import { api, art, fmt, type Track } from "../api";
  import { player } from "./state.svelte";
  import { chooseAgain, pickVideo, setQuality, startVideo, stopVideo, video } from "./video.svelte";
  import { playhead } from "./clock.svelte";
  import Icon from "./Icon.svelte";
  import LyricCaption from "./LyricCaption.svelte";
  let { track, rechoose, full, captions, raised, onfullscreen }: { track: Track | null; rechoose: number; full: boolean; captions: boolean; raised: boolean; onfullscreen: () => void } = $props();

  let box: HTMLDivElement;
  let below = $state(0); // space under the frame, so captions stay on the picture
  const up = $derived(!!video.status.picture && ["opening", "playing", "switching"].includes(video.status.phase));

  // Videos with baked-in bars show only their picture, and some change shape on the way: the frame follows, at the cut.
  const parts = $derived(video.status.shapes ?? []);
  let nth = $state(0);
  $effect(() => {
    const list = parts;
    if (list.length < 2) { nth = 0; return; }
    const find = () => { const t = playhead() + 15; let i = 0; while (i + 1 < list.length && list[i + 1].at_ms <= t) i++; if (i !== nth) nth = i; };
    find();
    const t = window.setInterval(find, 30);
    return () => clearInterval(t);
  });
  const part = $derived(parts[Math.min(nth, parts.length - 1)]?.part ?? null);
  $effect(() => { video.part = part; });
  const raw = $derived(video.status.width && video.status.height ? video.status.width / video.status.height : 16 / 9);
  const shape = $derived(part ? (raw * part[2]) / part[3] : raw);
  // The lyrics keep their place: the column is as wide as the widest shape needs.
  $effect(() => { video.widest = parts.length ? Math.max(...parts.map((p) => (raw * p.part[2]) / p.part[3])) : raw; });

  /** Fit the frame into the space Theater gives it. What it leaves free shows the backdrop, also in full screen. */
  function layout() {
    const bw = box.clientWidth, bh = box.clientHeight;
    let w = Math.min(bw, bh * shape), h = Math.min(bh, bw / shape);
    // A sliver beside a full-screen picture looks like a mistake: fill it.
    if (full && bw - w < bw * 0.02) w = bw;
    if (full && bh - h < bh * 0.02) h = bh;
    w = Math.round(w); h = Math.round(h);
    let x = Math.round((bw - w) / 2), y = Math.round((bh - h) / 2);
    // Offsets, not getBoundingClientRect: Theater scales while it opens.
    for (let e: HTMLElement | null = box; e && !e.classList.contains("th"); e = e.offsetParent as HTMLElement | null) { x += e.offsetLeft; y += e.offsetTop; }
    below = Math.max(0, (bh - h) / 2);
    video.frame = { x, y, w, h };
  }
  /** The frame in physical pixels of the window, one pixel larger all round: the page covers the excess, a gap would show. */
  const rect = (): [number, number, number, number] => {
    if (!video.frame) layout();
    const p = box.closest(".pane")!.getBoundingClientRect(), d = window.devicePixelRatio || 1, f = video.frame!;
    const x = Math.floor((p.left + f.x) * d) - 1, y = Math.floor((p.top + f.y) * d) - 1;
    return [x, y, Math.ceil((p.left + f.x + f.w) * d) + 1 - x, Math.ceil((p.top + f.y + f.h) * d) + 1 - y];
  };

  // Latest position wins; at most one move is in flight.
  let moving = false, again = false;
  async function place() {
    if (moving) { again = true; return; }
    moving = true;
    do { again = false; try { await api.videoRect(rect(), part); } catch { /* closed meanwhile */ } } while (again);
    moving = false;
  }
  onMount(() => {
    const ro = new ResizeObserver(() => { layout(); if (up) void place(); });
    ro.observe(box); ro.observe(box.closest(".pane")!);
    return () => ro.disconnect();
  });

  let first = true;
  const key = $derived(track ? `${player.ps?.entry_id}:${track.id}` : "");
  $effect(() => {
    if (!key) return;
    untrack(() => { void startVideo(track!, rect, first); first = false; });
  });
  $effect(() => { if (rechoose) untrack(() => { played = false; if (track) chooseAgain(track, rect); }); });
  // The backend closes the picture when its file goes away (repeat one, a stream reload). Same song: put it back.
  let timer: number | undefined;
  $effect(() => {
    if (video.status.phase !== "closed" || video.busy || video.alts || video.error || !key) return;
    if (!untrack(() => played)) return;
    clearTimeout(timer);
    timer = window.setTimeout(() => { played = false; if (track) void startVideo(track, rect, false); }, 700);
  });
  let played = $state(false);
  $effect(() => { if (up) played = true; });

  // Uncover the picture: Theater cuts the frame out of its backdrop and everything behind stops painting (app.css, `data-video`).
  // The native window moves first, so the frame never opens onto the wrong place.
  function uncover(on: boolean) {
    if (on) document.documentElement.dataset.video = ""; else delete document.documentElement.dataset.video;
    video.shown = on;
  }
  let gone = false;
  $effect(() => {
    void [shape, part, full];
    if (!up) { uncover(false); return; }
    untrack(() => { layout(); void place().then(() => { if (up && !gone) uncover(true); }); });
  });
  onDestroy(() => { gone = true; clearTimeout(timer); uncover(false); video.frame = null; stopVideo(); });

  // Automatic quality is chosen for the size of the picture, so ask again when it gets the whole screen.
  let wasFull = false;
  $effect(() => {
    const entered = full && !wasFull;
    wasFull = full;
    if (!entered || !untrack(() => up && video.quality === "auto")) return;
    const t = window.setTimeout(() => { if (video.quality === "auto") void setQuality("auto"); }, 500);
    return () => clearTimeout(t);
  });

  const click = () => { if (up) api.transport("toggle"); };
</script>

<div class="stagev" class:full bind:this={box}>
  {#if up}
    <!-- Pointer shortcut only: Play/Pause and Full screen are real buttons in the bar. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="hit" onclick={click} ondblclick={onfullscreen}></div>
    {#if video.status.phase === "switching"}<span class="pill" role="status">Changing quality…</span>{/if}
    {#if captions && video.shown}<div class="captions" class:raised style:bottom="calc({below}px + 4%)"><LyricCaption /></div>{/if}
  {:else}
    <div class="card" role="status">
      {#if video.error}
        <h2>No video right now</h2>
        <p>{video.error.charAt(0).toUpperCase() + video.error.slice(1)}</p>
        <button data-slot="raw" class="action" onclick={() => track && startVideo(track, rect, true)}>Try again</button>
      {:else if video.alts?.length}
        <h2>Pick a video</h2>
        <p>YouTube Music doesn’t link a video to this song, but these look like a match. The one you pick plays with its own sound.</p>
        <ul>
          {#each video.alts.slice(0, 6) as a (a.video_id)}
            <li><button data-slot="raw" class="alt" onclick={() => track && pickVideo(track.id, a.video_id, rect)}>
              <span class="thumb">{#if a.thumbnail}<img src={art(a.thumbnail, 160)} alt="" />{/if}</span>
              <span class="txt"><b>{a.title}</b><small>{a.channel}{a.duration_s ? " · " + fmt(a.duration_s * 1000) : ""}</small></span>
              <Icon name="play" size={18} />
            </button></li>
          {/each}
        </ul>
      {:else if video.alts}
        <h2>No video found</h2>
        <p>There’s no matching video for this song.</p>
      {:else if video.busy || played || ["opening", "switching"].includes(video.status.phase)}
        <span class="spin" aria-hidden="true"></span>
        <p>{video.status.phase === "closed" && video.busy ? "Matching the video to the song…" : "Loading video…"}</p>
      {:else}
        <h2>No linked video</h2>
        <p>YouTube Music doesn’t link a video to this song.</p>
        <button data-slot="raw" class="action" disabled={!track} onclick={() => track && startVideo(track, rect, true)}>Look for one</button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .stagev { position: relative; width: 100%; height: 100%; min-width: 0; min-height: 0; display: grid; place-items: center; container-type: inline-size; }
  .hit { position: absolute; inset: 0; }
  .pill { position: absolute; top: 18px; padding: 6px 14px; border-radius: 20px; background: #000b; color: #fff; font-size: var(--t5); }
  .captions { position: absolute; inset: auto 0 4%; display: grid; place-items: center; pointer-events: none; transition: transform var(--motion-normal) var(--ease-out); }
  .full .captions.raised { transform: translateY(-96px); }
  .card { display: flex; flex-direction: column; align-items: center; gap: 10px; max-width: min(560px, 88%); max-height: 100%; text-align: center; }
  h2 { margin: 0; font-size: var(--t2); }
  p { margin: 0; color: var(--ink-2); }
  ul { list-style: none; margin: 8px 0 0; padding: 0; width: 100%; overflow-y: auto; }
  .alt { display: flex; align-items: center; gap: 14px; width: 100%; padding: 8px 14px 8px 8px; border-radius: var(--r-s); text-align: left; }
  .alt:hover { background: var(--tone); }
  .thumb { flex: none; width: 112px; aspect-ratio: 16/9; border-radius: var(--r-s); overflow: hidden; background: #0006; }
  .thumb img { width: 100%; height: 100%; object-fit: cover; }
  .txt { flex: 1; min-width: 0; }
  .txt b, .txt small { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .txt small { color: var(--ink-2); }
  .spin { width: 34px; height: 34px; border-radius: 50%; border: 3px solid #fff3; border-top-color: #fff; animation: spin 900ms linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
</style>
