<script lang="ts">
  // A cover with its name. The play button appears on hover; artists are round and open their page.
  import Icon from "./Icon.svelte";
  import { art } from "../api";
  let { title, sub = "", img = null, icon = "note", round = false, onclick, onplay }: { title: string; sub?: string; img?: string | null; icon?: string; round?: boolean; onclick: () => void; onplay?: () => void } = $props();
  let failed = $state(false);
  $effect(() => { void img; failed = false; });
</script>

<div class="card" class:round>
  <button data-slot="raw" class="open" title={sub ? `${title} — ${sub}` : title} {onclick}>
    <span class="cover" class:round>
      {#if img && !failed}<img src={art(img, 240)} alt="" loading="lazy" decoding="async" draggable="false" onerror={() => (failed = true)} />
      {:else}<span class="none" class:liked-art={icon === "heart"}><Icon name={round ? "person" : icon} size={38} filled={icon === "heart"} /></span>{/if}
    </span>
    <span class="name cut">{title}</span>
    {#if sub}<span class="t4 cut">{sub}</span>{/if}
  </button>
  {#if onplay && !round}<button data-slot="raw" class="go" aria-label="Play {title}" title="Play" onclick={onplay}><Icon name="play" size={18} /></button>{/if}
</div>

<style>
  .card { position: relative; min-width: 0; }
  .open { display: block; width: 100%; text-align: left; }
  .round .open { text-align: center; }
  .cover { width: 100%; aspect-ratio: 1; margin-bottom: 9px; box-shadow: 0 0 0 1px var(--hair); transition: filter var(--motion-fast), scale var(--motion-fast) var(--ease-out); }
  .open:hover .cover { filter: brightness(1.12); }
  .open:active .cover { scale: .98; }
  .name { display: block; font-size: var(--t3); font-weight: 600; line-height: 1.35; }
  .t4 { display: block; line-height: 1.4; }
  .go { position: absolute; right: 10px; top: calc((100cqi - 52px)); display: grid; place-items: center; width: 42px; height: 42px; border-radius: 50%; background: #fff; color: var(--on-white); box-shadow: var(--shade); opacity: 0; translate: 0 6px; transition: opacity var(--motion-fast), translate var(--motion-normal) var(--ease-out), scale var(--motion-fast) var(--ease-out); }
  .go:hover { scale: 1.06; }
  .go:active { scale: .92; }
  .card { container-type: inline-size; }
  .card:hover .go, .go:focus-visible { opacity: 1; translate: 0; }
</style>
