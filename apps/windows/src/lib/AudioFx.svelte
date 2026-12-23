<script lang="ts">
  // Equalizer, normalisation, speed/pitch, gapless and output device (Phase 6). All state lives in the backend
  // (audio_fx.rs); a default profile adds no mpv filter at all.
  import { onMount } from "svelte";
  import { BANDS, EQ_PRESETS, applyPreset, bandLabel, fx, fxIsDefault, loadDevices, loadFx, setBand, setFx, DEFAULT_FX } from "./fx.svelte";
  import { Switch } from "$lib/components/ui/switch/index.js";
  onMount(() => { if (!fx.loaded) void loadFx(); void loadDevices(); });
  const v = $derived(fx.v);
  const pre = $derived(-Math.max(0, ...v.eq_gains));
  const devMissing = $derived(v.device !== "auto" && !fx.devices.some((d) => d.name === v.device));
</script>

{#if !fx.loaded}
  {#if fx.loadFailed}<p class="retry" role="alert">Couldn’t load audio effects. <button data-slot="raw" onclick={loadFx}>Retry</button></p>
  {:else}<p class="s">Loading audio effects…</p>{/if}
{:else}
  <h3>Output device</h3>
  <div class="row">
    <select class="dev" aria-label="Audio output device" value={v.device} onchange={(e) => setFx({ device: e.currentTarget.value }, true)}>
      <option value="auto">System default</option>
      {#if devMissing}<option value={v.device}>{v.device} (saved)</option>{/if}
      {#each fx.devices.filter(d => d.name !== "auto") as d (d.name)}<option value={d.name}>{d.description}</option>{/each}
    </select>
    <button disabled={fx.scanning} onclick={loadDevices}>Refresh</button>
  </div>
  {#if fx.deviceError}<p class="warn" role="alert">Couldn’t list output devices. Refresh to try again.</p>
  {:else if devMissing && !fx.scanning}<p class="warn" role="status">Saved device unavailable. Reconnect it or choose another output.</p>
  {:else if !fx.devices.length && !fx.scanning}<p class="s">Only the system default is available.</p>{/if}
  {#if fx.problems.length}<p class="warn" role="alert">{fx.problems.join(" ")}</p>{/if}
  {#if fx.saveFailed}<p class="retry" role="alert">Changes couldn’t be saved. <button data-slot="raw" onclick={() => setFx({},true)}>Retry</button></p>{/if}
<h3 class="mt">Equalizer</h3>
<label class="row"><span>Enable equalizer</span><Switch checked={v.eq_enabled} onCheckedChange={(c) => setFx({ eq_enabled: c }, true)} aria-label="Enable equalizer" /></label>
<div class="eq" class:off={!v.eq_enabled} role="group" aria-label="Equalizer bands">
  {#each BANDS as f, i (f)}
    <label class="band">
      <span class="db">{v.eq_gains[i] > 0 ? "+" : ""}{v.eq_gains[i]}</span>
      <input type="range" min="-12" max="12" step="0.5" value={v.eq_gains[i]} style="--p:{(v.eq_gains[i] + 12) / 24 * 100}" aria-label="{bandLabel(f)} Hz gain" oninput={(e) => setBand(i, Number(e.currentTarget.value))} ondblclick={() => setBand(i, 0)} />
      <span class="hz">{bandLabel(f)}</span>
    </label>
  {/each}
</div>
<div class="seg" role="group" aria-label="Equalizer preset">
  {#each EQ_PRESETS as p (p.id)}<button class:on={v.eq_preset === p.id} onclick={() => applyPreset(p.id)}>{p.label}</button>{/each}
  <button class:on={v.eq_preset === "custom"} disabled>Custom</button>
</div>
<p class="s">Anti-clipping preamp: {pre.toFixed(1)} dB. Double-click a band to zero it.</p>

<h3 class="mt">Volume</h3>
<label class="row"><span>Normalize loudness</span><Switch checked={v.normalize} onCheckedChange={(c) => setFx({ normalize: c }, true)} aria-label="Normalize loudness" /></label>
<label class="row"><span>Gapless playback</span><Switch checked={v.gapless} onCheckedChange={(c) => setFx({ gapless: c }, true)} aria-label="Gapless playback" /></label>
<p class="s">Crossfade isn’t available.</p>

<h3 class="mt">Speed and pitch</h3>
<label class="row"><span>Speed {v.speed.toFixed(2)}x</span><input type="range" min="0.5" max="2" step="0.05" value={v.speed} style="--p:{(v.speed - 0.5) / 1.5 * 100}" aria-label="Playback speed" oninput={(e) => setFx({ speed: Number(e.currentTarget.value) })} /></label>
<label class="row"><span>Pitch {v.pitch > 0 ? "+" : ""}{v.pitch} semitones</span><input type="range" min="-12" max="12" step="1" value={v.pitch} style="--p:{(v.pitch + 12) / 24 * 100}" aria-label="Pitch in semitones" oninput={(e) => setFx({ pitch: Number(e.currentTarget.value) })} /></label>
<p><button onclick={() => setFx({ speed: 1, pitch: 0 }, true)} disabled={v.speed === 1 && v.pitch === 0}>Reset speed and pitch</button></p>

<p><button onclick={() => { setFx({ ...DEFAULT_FX, device: v.device }, true); }} disabled={fxIsDefault()}>Reset all audio effects</button></p>

{/if}

<style>
  h3.mt { margin-top: 22px; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 16px; width: 100%; min-height: 38px; padding: 0; font-size: var(--t4); font-weight: 600; }
  .row input[type="range"] { width: min(45%, 200px); }
  .eq { display: flex; justify-content: space-between; gap: 4px; width: 100%; padding: 6px 3px; overflow-x: auto; }
  .eq.off { opacity: .45; }
  .band { display: flex; flex-direction: column; align-items: center; gap: 4px; font-size: var(--t5); color: var(--ink-2); }
  .band input { width: 22px; height: 110px; writing-mode: vertical-lr; direction: rtl; }
  .band input::-webkit-slider-runnable-track { width: 4px; height: auto; background: linear-gradient(to top, var(--highlight) calc(var(--p) * 1%), #ffffff3d 0); }
  .band input::-webkit-slider-thumb { margin-top: 0; margin-left: -4.5px; opacity: 1; }
  .db { min-width: 28px; text-align: center; font-variant-numeric: tabular-nums; }
  .warn { font-size: var(--t4); color: var(--highlight); }
</style>
