<script lang="ts">
  // Lyrics renderer (layout and behaviour modelled on Limusic LyricsView.svelte / LyricTimeline.svelte, GPL-3.0).
  // Timed lyrics highlight the active line, follow playback and seek on click. The lookup and the clock live in lyrics.svelte.ts.
  import { lyricsPrefs, player, setLyricsSize, ui } from "./state.svelte";
  import { goToLine, lyrics, retryLyrics, useLyrics } from "./lyrics.svelte";

  let { variant = "panel" }: { variant?: "panel" | "theater" } = $props();
  useLyrics();
  const track = $derived(player.ps?.track ?? null);
  const s = $derived(lyrics.s);
  const active = $derived(lyrics.active);

  let box: HTMLDivElement | undefined = $state();
  let follow = $state(true);
  let resumeT: number | undefined;
  let programmatic = 0;
  const reduced = () => document.documentElement.dataset.fx === "reduced";
  function center(i: number, smooth = true) {
    const el = box?.querySelector<HTMLElement>(`[data-i="${i}"]`);
    if (!el || !box) return;
    programmatic = performance.now();
    box.scrollTo({ top: el.offsetTop - box.clientHeight / 2 + el.clientHeight / 2, behavior: smooth && !reduced() ? "smooth" : "auto" });
  }
  $effect(() => { if (follow && active >= 0 && box) center(active); });
  $effect(() => { if (s.kind === "timed" && box) { follow = true; queueMicrotask(() => center(Math.max(0, active), false)); } });
  function onuser() {
    if (performance.now() - programmatic < 700) return; // scroll caused by our own centering
    follow = false;
    clearTimeout(resumeT);
    resumeT = window.setTimeout(() => (follow = true), 5000);
  }
  $effect(() => () => clearTimeout(resumeT));
  const sizes = [0.85, 1, 1.2];
  const sz = $derived(sizes[Math.max(0, Math.min(2, lyricsPrefs.size))] ?? 1);
</script>

<div class="lv" class:theater={variant === "theater"} style="--sz:{sz}">
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="body" bind:this={box} role="region" tabindex="0" aria-label="Lyrics" onwheel={onuser} ontouchmove={onuser} onpointerdown={onuser} onkeydown={(e) => { if (e.key.startsWith("Arrow") || e.key.startsWith("Page")) { e.stopPropagation(); onuser(); } }}>
    {#if !track}
      <p class="msg">Nothing is playing.</p>
    {:else if s.kind === "loading" || s.kind === "idle"}
      <div class="sk" aria-busy="true">{#each [70, 55, 80, 60, 45, 75, 50] as w}<div class="skel" style="width:{w}%"></div>{/each}</div>
    {:else if s.kind === "timed"}
      <div class="pad"></div>
      {#each s.v.lines as l, i (i)}
        <button data-slot="raw" class="ln" class:on={i === active} class:past={i < active} class:gap={!l.text} data-i={i} onclick={() => { goToLine(l.ms); follow = true; }} title="Jump to this line">{l.text || "♪"}</button>
      {/each}
      <div class="pad"></div>
    {:else if s.kind === "plain"}
      <p class="note">Plain lyrics. Not time-synced, so lines don’t follow playback.{#if !lyricsPrefs.lrclib} <button data-slot="raw" class="lk" onclick={() => (ui.settingsTab = "lyrics", ui.settingsOpen = true)}>Turn on synced lyrics</button>{/if}</p>
      <div class="txt">{s.v.text}</div>
    {:else if s.kind === "none"}
      <p class="msg"><b>No lyrics for this song.</b></p>
    {:else if s.kind === "error"}
      <p class="msg"><b>Couldn’t load lyrics.</b> {s.msg}</p>
      <button onclick={retryLyrics}>Retry</button>
    {/if}
  </div>
  <div class="foot">
    <span class="src">{s.kind === "timed" ? `Synced lyrics from ${s.v.source}` : s.kind === "plain" ? (s.v.source || "Lyrics") : ""}</span>
    {#if s.kind === "timed" && !follow}<button data-slot="raw" class="lk" onclick={() => { follow = true; center(active); }}>Back to current line</button>{/if}
    <span class="grow"></span>
    <button data-slot="raw" class="aa" aria-label="Lyrics text size" title="Lyrics text size" onclick={() => setLyricsSize((lyricsPrefs.size + 1) % 3)}>Aa</button>
  </div>
</div>

<style>
  .lv { display: flex; flex-direction: column; height: 100%; min-height: 0; position: relative; z-index: 1; }
  .body { flex: 1; min-height: 0; overflow-y: auto; padding: 0 var(--space-4); scrollbar-width: thin; outline: none; mask-image: linear-gradient(180deg, transparent 0, #000 8%, #000 90%, transparent 100%); }
  .body:focus-visible { outline: 2px solid var(--focus); outline-offset: -2px; }
  .pad { height: 38%; }
  .ln { display: block; width: 100%; text-align: left; background: transparent; border: 0; border-radius: var(--r-s); padding: 8px 10px; margin: 2px 0; cursor: pointer; font: inherit; font-size: calc(22px * var(--sz)); line-height: 1.25; font-weight: 700; letter-spacing: -.032em; color: color-mix(in srgb, var(--text) 61%, transparent); transform-origin: left center; transition: color var(--motion-slow) var(--ease-out), transform var(--motion-slow) var(--ease-out); overflow-wrap: anywhere; }
  .ln:hover { color: color-mix(in srgb, var(--text) 70%, transparent); }
  .ln.past { color: color-mix(in srgb, var(--text) 48%, transparent); }
  .ln.on { color: var(--text); transform: scale(1.04); }
  .ln.gap { opacity: .6; }
  :global(:root[data-fx="reduced"]) .ln { transition: none; transform: none; }
  .txt { white-space: pre-wrap; font-size: calc(18px * var(--sz)); line-height: 1.55; font-weight: 600; color: var(--text); overflow-wrap: anywhere; padding-bottom: var(--space-4); }
  .note { color: var(--text-muted); font-size: var(--t5); margin: var(--space-2) 0 var(--space-3); }
  .msg { color: var(--text-secondary); padding: var(--space-3) 0; }
  .sk { display: grid; gap: 14px; padding: var(--space-3) 0; }
  .sk .skel { height: 20px; }
  .foot { display:flex; flex-wrap:wrap; align-items: center; gap: 12px; padding: 8px var(--space-4); font-size: var(--t5); color: var(--ink-3); }
  .grow { flex: 1; }
  .lk { background: transparent; border: 0; color: var(--highlight); cursor: pointer; font: inherit; padding: 0; text-decoration: underline; }
  .aa { background: transparent; border: 0; color: var(--text-secondary); cursor: pointer; border-radius: var(--r-s); padding: 2px 8px; font-weight: 600; }
  .aa:hover { background: var(--surface-hover); color: var(--text); }
  .theater .ln { font-size: calc(clamp(26px, 3.2cqh + 1.1cqw, 40px) * var(--sz)); }
  .theater .body { padding: 0 var(--space-3); mask-image: linear-gradient(180deg, transparent 0, #000 14%, #000 86%, transparent 100%); scrollbar-width: none; }
  .theater .note { color:var(--text-secondary); }
  .theater .body { padding-block:clamp(24px,8cqh,64px); }

</style>
