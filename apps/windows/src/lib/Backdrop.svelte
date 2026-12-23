<script lang="ts">
  // The one background: a small blurred copy of the current cover behind the whole window. Pages lie on it with a darker veil,
  // Theater without. Around a video it takes the video's own colours. While a framed video plays it has a hole where the native picture shows through.
  import { fade } from "svelte/transition";
  import { art } from "../api";
  import { fxMs, look, theater } from "./theme.svelte";
  import { ui } from "./state.svelte";
  import { video } from "./video.svelte";
  import VideoGlow from "./VideoGlow.svelte";
  let { cover }: { cover: string | null } = $props();
  const ms = $derived(fxMs(500));
  const inVideo = $derived(ui.theater && theater.mode === "video" && video.shown);
  let glows = $state(false);
  const FRAME_RADIUS = 13; // --r
  const hole = $derived.by(() => {
    const f = video.frame, pane = document.querySelector(".pane")?.getBoundingClientRect();
    if (!inVideo || !f || !pane) return undefined;
    const x = pane.left + f.x, y = pane.top + f.y, r = Math.min(ui.fullscreen ? 0 : FRAME_RADIUS, f.w / 2, f.h / 2), arc = (x: number, y: number) => `A${r} ${r} 0 0 1 ${x} ${y}`;
    return `path(evenodd, "M-9999 -9999H99999V99999H-9999Z M${x + r} ${y}H${x + f.w - r}${arc(x + f.w, y + r)}V${y + f.h - r}${arc(x + f.w - r, y + f.h)}H${x + r}${arc(x, y + f.h - r)}V${y + r}${arc(x + r, y)}Z")`;
  });
</script>

<div class="back" class:glows={inVideo && glows} class:cinema={inVideo && ui.fullscreen} aria-hidden="true" style:clip-path={hole}>
  {#if look.ambient}
    {#each [cover] as c (c)}
      <div class="layer" in:fade={{ duration: ms }} out:fade={{ duration: ms }}>{#if c}<img src={art(c, 64)} alt="" />{/if}</div>
    {/each}
    {#if inVideo}<VideoGlow bind:ready={glows} />{/if}
  {/if}
  <div class="scrim"></div>
  <div class="veil" class:off={ui.theater}></div>
</div>

<style>
  .back { position: absolute; inset: 0; z-index: -1; overflow: hidden; background: color-mix(in oklab, var(--background) 45%, #0b090d); }
  .layer, .scrim, .veil { position: absolute; inset: 0; }
  .layer { transition: opacity .9s ease; }
  /* Never the cover beside a full-screen picture. */
  .glows .layer, .cinema .layer { opacity: 0; }
  .cinema { background: #000; }
  .cinema .scrim { background: #0006; }
  img { width: 100%; height: 100%; object-fit: cover; transform: scale(1.5); filter: blur(44px) saturate(1.45); opacity: .62; }
  .scrim { background: linear-gradient(180deg, #0006, #0004 40%, #0009); }
  .veil { background: #0b090d70; transition: opacity var(--motion-slow); }
  .veil.off { opacity: 0; }
</style>
