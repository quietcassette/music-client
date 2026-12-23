<script lang="ts">
  // Mini-player window (separate small WebView, created only on demand; see lib.rs mini_open). Presentation only:
  // state arrives as player-state events, controls call the same transport/seek/volume commands as the main UI.
  // Layout modelled on Limusic MiniPlayer.svelte (GPL-3.0, docs/limusic-provenance.md).
  import { onMount, onDestroy } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, art, fmt } from "../api";
  import { player, pos, restoreUi } from "./state.svelte";
  import { updateAccent, applyEffects, applyLook, theme, look } from "./theme.svelte";
  import { playhead, seekTo, syncClock } from "./clock.svelte";
  import { lyrics, useLyrics } from "./lyrics.svelte";
  import Icon from "./Icon.svelte";
  import SeekBar from "./SeekBar.svelte";
  import Backdrop from "./Backdrop.svelte";

  let timer: number | undefined;
  let un: (() => void) | undefined;
  let seeking = $state(false);
  let seekValue = $state(0);
  let pinned = $state(true);
  let lastVol = 50;
  let volRaf = 0;
  const vol = (v: number) => { cancelAnimationFrame(volRaf); volRaf = requestAnimationFrame(() => api.setVolume(v)); };
  const apply = syncClock;
  // The line being sung stands in for the artist while the song has synced lyrics.
  useLyrics();
  const line = $derived(lyrics.s.kind === "timed" && lyrics.active >= 0 ? lyrics.s.v.lines[lyrics.active].text || "♪" : "");

  onMount(async () => {
    un = await api.onState(apply);
    apply(await api.state());
    await restoreUi();
    timer = window.setInterval(() => {
      if (player.ps?.status === "playing" && !document.hidden && !seeking) pos.ms = playhead();
    }, 250);
  });
  onDestroy(() => { un?.(); if (timer) clearInterval(timer); cancelAnimationFrame(volRaf); });

  const ps = $derived(player.ps);
  const track = $derived(ps?.track ?? null);
  const dur = $derived(ps?.duration_ms ?? 0);
  const playing = $derived(ps?.status === "playing" || ps?.status === "buffering" || ps?.status === "seeking");
  const muted = $derived((ps?.volume ?? 100) === 0);
  const shown = $derived(seeking ? seekValue : Math.min(pos.ms, dur || pos.ms));
  $effect(() => { theme.mode; theme.fixed; updateAccent(track?.cover_url ?? null); });
  $effect(() => { theme.effects; applyEffects(); });
  $effect(() => { look.preset; look.hue; look.radius; applyLook(); });
  // Closing the last window must not quit the app (the backend prevents exit), so just destroy this one.
  const close = () => invoke("mini_close").catch(() => getCurrentWindow().close());
  const togglePin = async () => {
    const next = !pinned;
    pinned = next;
    try { await getCurrentWindow().setAlwaysOnTop(next); } catch { /* ignore */ }
  };
  const drag = (e: PointerEvent) => { if (e.button === 0 && !(e.target as HTMLElement).closest("button, input, [role=slider]")) getCurrentWindow().startDragging().catch(() => {}); };
</script>

<div class="mini" role="presentation" onpointerdown={drag}>
  <Backdrop cover={track?.cover_url ?? null} />
  <span class="cover s">{#if track?.cover_url}<img src={art(track.cover_url, 128)} alt="" draggable="false" />{:else}<span class="none"><Icon name="note" /></span>{/if}</span>
  <div class="col">
    <div class="top">
      <div class="meta"><div class="t cut">{track?.title ?? "Nothing playing"}</div><div class="a" class:line={!!line} title={line || undefined}>{line || (track?.artist_name ?? "")}</div></div>
      <button data-slot="raw" class="ib sm" class:on={pinned} aria-pressed={pinned} title={pinned ? "Unpin from top" : "Pin on top"} aria-label={pinned ? "Unpin from top" : "Pin on top"} onclick={togglePin}><Icon name={pinned ? "pin" : "pinoff"} size={15} /></button>
      <button data-slot="raw" class="ib sm" title="Open full player" aria-label="Open full player" onclick={() => invoke("mini_expand")}><Icon name="expand" size={16} /></button>
      <button data-slot="raw" class="ib sm" title="Close mini player" aria-label="Close mini player" onclick={close}><Icon name="close" size={16} /></button>
    </div>
    <div class="ctl">
      <button data-slot="raw" class="ib sm" aria-label="Previous" onclick={() => api.transport("previous")}><Icon name="prev" size={19} /></button>
      <button data-slot="raw" class="play" aria-label={playing ? "Pause" : "Play"} onclick={() => api.transport("toggle")}><Icon name={playing ? "pause" : "play"} size={18} filled /></button>
      <button data-slot="raw" class="ib sm" aria-label="Next" onclick={() => api.transport("next")}><Icon name="next" size={19} /></button>
      <span class="grow"></span>
      <button data-slot="raw" class="ib sm" aria-label={muted ? "Unmute" : "Mute"} title={muted ? "Unmute" : "Mute"} onclick={() => { if (muted) api.setVolume(lastVol || 50); else { lastVol = ps?.volume ?? 50; api.setVolume(0); } }}><Icon name={muted ? "mute" : "volume"} size={17} /></button>
      <input class="vol" type="range" min="0" max="100" aria-label="Volume" style="--p:{ps?.volume ?? 100}" value={ps?.volume ?? 100} oninput={(e) => vol(+e.currentTarget.value)} />
    </div>
    <div class="ctl">
      <span class="tm">{fmt(shown)}</span>
      <SeekBar value={shown} max={dur || 1} pct={dur ? (shown / dur) * 100 : 0} disabled={!dur}
        oninput={(v) => { seeking = true; seekValue = v; }} onchange={(v) => { seekTo(v); seeking = false; }} />
      <span class="tm">{dur ? fmt(dur) : "—"}</span>
    </div>
  </div>
</div>

<style>
  .mini { position: relative; isolation: isolate; display: flex; align-items: center; gap: 14px; height: 100vh; padding: 10px 14px; overflow: hidden; user-select: none; }
  .cover { width: 104px; height: 104px; pointer-events: none; }
  .col { display: flex; flex: 1; flex-direction: column; gap: 3px; min-width: 0; }
  .top { display: flex; align-items: flex-start; }
  .meta { flex: 1; min-width: 0; height: 48px; }
  .t { font-size: var(--t3); font-weight: 700; line-height: 1.3; }
  .a { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--t4); color: var(--ink-2); }
  .a.line { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; white-space: normal; font-size: var(--t5); font-weight: 600; line-height: 1.2; color: var(--ink); }
  .ctl { display: flex; align-items: center; gap: 4px; }
  .top .ib { width: 28px; height: 28px; }
  .play { display: grid; place-items: center; width: 34px; height: 34px; border-radius: 50%; background: #fff; color: var(--on-white); }
  .grow { flex: 1; }
  .tm { min-width: 32px; font-size: var(--t5); font-weight: 600; font-variant-numeric: tabular-nums; color: var(--ink-2); }
  .tm:last-child { text-align: right; }
  .vol { --fill: #fff; width: 74px; }
</style>
