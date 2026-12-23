<script lang="ts">
  // Player settings above the control bar: play order, speed and, for a video, its quality. Closes on a click outside or Escape.
  import { onMount } from "svelte";
  import { fade } from "svelte/transition";
  import { fxMs } from "./theme.svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { api } from "../api";
  import { fail, player, ui } from "./state.svelte";
  import { fx, loadFx, setFx } from "./fx.svelte";
  import { setQuality, video } from "./video.svelte";
  import { books, isBook, setBookSpeed, setSleep, sleepLeft } from "./books.svelte";
  import Icon from "./Icon.svelte";
  let { quality, anchor }: { quality: boolean; anchor: HTMLElement | undefined } = $props();
  const onclose = () => (ui.playerMenu = false);
  let el: HTMLDivElement;
  const ps = $derived(player.ps);
  const repeat = $derived(ps?.repeat ?? "off");
  // Nobody picks a blurry picture on purpose, so the smallest sizes only show when there is nothing better.
  const sizes = $derived.by(() => { const all = [...video.status.offered].reverse(), good = all.filter((h) => h >= 360); return good.length ? good : all; });
  const outside = (e: PointerEvent) => { const t = e.target as Node; if (!el.contains(t) && !anchor?.contains(t)) onclose(); };
  onMount(() => { if (!fx.loaded) void loadFx(); window.addEventListener("pointerdown", outside, true); return () => window.removeEventListener("pointerdown", outside, true); });
  const reads = $derived(isBook(ps?.track?.id));
  const speed = $derived(reads ? books.speed : fx.v.speed);
  const pace = (x: number) => { const v = +Math.max(0.5, Math.min(reads ? 3 : 2, x)).toFixed(2); if (reads) setBookSpeed(v); else setFx({ speed: v }, true); };
  // The timer runs in the backend, so it also works with the window closed.
  let picked = $state("");
  const left = $derived(reads ? sleepLeft() : "");
  const sleep = $derived(!left ? "off" : left === "Chapter" ? "chapter" : picked);
  function rest(m: string) { picked = m; setSleep(+m || null, m === "chapter"); }
  function pick(q: string) { void setQuality(q); onclose(); }
</script>

<svelte:window onkeydowncapture={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); onclose(); anchor?.focus(); } }} />

<div class="menu float" out:fade={{ duration: fxMs(120) }} bind:this={el} role="group" aria-label="Player settings">
  {#if !reads}
  <button data-slot="raw" class="row" role="switch" aria-checked={!!ps?.shuffle} onclick={() => api.setShuffle(!ps?.shuffle)}>
    <Icon name="shuffle" size={18} /><span>Shuffle</span><i class="sw" class:on={ps?.shuffle}></i>
  </button>
  <div class="row still">
    <Icon name={repeat === "one" ? "repeat1" : "repeat"} size={18} /><span>Repeat</span>
    <div class="seg" role="group" aria-label="Repeat">
      {#each [["off", "Off"], ["all", "All"], ["one", "One"]] as const as [m, label] (m)}
        <button data-slot="raw" class:on={repeat === m} aria-pressed={repeat === m} onclick={() => api.setRepeat(m)}>{label}</button>
      {/each}
    </div>
  </div>
  {/if}
  <div class="row still">
    <Icon name="speed" size={18} /><span>Speed</span>
    <div class="step">
      <button data-slot="raw" class="ib sm" aria-label="Slower" disabled={speed <= 0.5} onclick={() => pace(speed - (reads ? 0.1 : 0.25))}><Icon name="minus" size={16} /></button>
      <button data-slot="raw" class="now" title="Back to normal" onclick={() => pace(1)}>{+speed.toFixed(2)}x</button>
      <button data-slot="raw" class="ib sm" aria-label="Faster" disabled={speed >= (reads ? 3 : 2)} onclick={() => pace(speed + (reads ? 0.1 : 0.25))}><Icon name="plus" size={16} /></button>
    </div>
  </div>
  {#if reads}
    <hr />
    <div class="head">Stop playing{left && left !== "Chapter" ? ` in ${left}` : ""}</div>
    <div role="radiogroup" aria-label="Sleep timer">
      {#each [["off", "Never"], ["15", "In 15 minutes"], ["30", "In 30 minutes"], ["60", "In an hour"], ["chapter", "At the end of this chapter"]] as [k, label] (k)}
        <button data-slot="raw" class="row q" role="radio" aria-checked={sleep === k} onclick={() => rest(k)}><span>{label}</span><i class="dot"></i></button>
      {/each}
    </div>
  {/if}
  {#if !ui.theater && ps?.track && !reads}
    <button data-slot="raw" class="row" onclick={() => { onclose(); invoke("mini_open").catch(fail); }}><Icon name="mini" size={18} /><span>Mini player</span></button>
  {/if}
  {#if ui.theater && ps?.version}
    <button data-slot="raw" class="row" onclick={() => { onclose(); ui.rechoose++; }}><Icon name="video" size={18} /><span>Choose another video</span></button>
  {/if}
  {#if quality && sizes.length}
    <hr />
    <div class="head">Quality</div>
    <div role="radiogroup" aria-label="Video quality">
      <button data-slot="raw" class="row q" role="radio" aria-checked={video.quality === "auto"} onclick={() => pick("auto")}>
        <span>Auto{#if video.quality === "auto" && video.status.height}<small>{video.status.height}p</small>{/if}</span><i class="dot"></i>
      </button>
      {#each sizes as h (h)}
        <button data-slot="raw" class="row q" role="radio" aria-checked={video.quality === String(h)} onclick={() => pick(String(h))}><span>{h}p{#if h >= 2160}<small>4K</small>{:else if h >= 1080}<small>HD</small>{/if}</span><i class="dot"></i></button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .menu { position: absolute; right: 0; bottom: calc(100% + 14px); z-index: 5; width: 272px; padding: 8px; transform-origin: bottom right; }
  .row { display: flex; align-items: center; gap: 11px; width: 100%; min-height: 40px; padding: 0 11px; border-radius: var(--r-s); font-size: var(--t4); font-weight: 600; text-align: left; }
  .row > span { flex: 1; }
  button.row:hover { background: var(--tone); }
  .q { min-height: 34px; font-variant-numeric: tabular-nums; }
  small { margin-left: 8px; font-size: var(--t5); font-weight: 600; color: var(--ink-3); }
  .head { padding: 2px 11px 4px; font-size: var(--t5); font-weight: 600; color: var(--ink-3); }
  hr { margin: 7px 11px; border: 0; border-top: 1px solid var(--hair); }
  .step { display: flex; align-items: center; margin-right: -6px; }
  .now { min-width: 42px; font-size: var(--t4); font-weight: 600; font-variant-numeric: tabular-nums; text-align: center; }
  .sw { position: relative; width: 34px; height: 20px; border-radius: 20px; background: var(--tone-2); transition: background var(--motion-fast); }
  .sw::after { content: ""; position: absolute; top: 3px; left: 3px; width: 14px; height: 14px; border-radius: 50%; background: #fff; transition: transform var(--motion-normal) var(--ease-out), background var(--motion-fast); }
  .sw.on { background: var(--highlight); }
  .sw.on::after { transform: translateX(14px); background: var(--on-white); }
  .seg { flex-wrap: nowrap; margin-right: -4px; }
  .seg button { height: 26px; padding: 0 10px; }
  .dot { width: 16px; height: 16px; border-radius: 50%; box-shadow: inset 0 0 0 2px #ffffff40; transition: box-shadow var(--motion-fast); }
  [aria-checked=true] > .dot { box-shadow: inset 0 0 0 5px var(--highlight); }
  [aria-checked=true].q { color: var(--highlight); }
</style>
