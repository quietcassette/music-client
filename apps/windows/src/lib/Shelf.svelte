<script lang="ts">
  // Horizontal shelf: arrows page through it and a soft edge shows there is more. Wheel, touch and Tab still scroll it.
  import { onMount, type Snippet } from "svelte";
  import Icon from "./Icon.svelte";
  import { fxMs } from "./theme.svelte";
  let { label, children }: { label: string; children: Snippet } = $props();

  let rail = $state<HTMLDivElement>();
  let before = $state(false);
  let after = $state(false);
  function measure() {
    if (!rail) return; // a late scroll event can arrive while the page is being replaced
    before = rail.scrollLeft > 4;
    after = rail.scrollLeft + rail.clientWidth < rail.scrollWidth - 4;
  }
  onMount(() => {
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(rail!);
    const mo = new MutationObserver(measure);
    mo.observe(rail!, { childList: true });
    return () => { ro.disconnect(); mo.disconnect(); };
  });
  const page = (d: number) => rail?.scrollBy({ left: d * (rail?.clientWidth ?? 0) * 0.85, behavior: fxMs(1) ? "smooth" : "auto" });
</script>

<div class="shelf-wrap">
  <div class="rail" class:before class:after bind:this={rail} onscroll={measure}>{@render children()}</div>
  {#if before}<button data-slot="raw" class="nudge prev" aria-label="Scroll {label} back" onclick={() => page(-1)}><Icon name="back" size={20} /></button>{/if}
  {#if after}<button data-slot="raw" class="nudge next" aria-label="Scroll {label} forward" onclick={() => page(1)}><Icon name="forward" size={20} /></button>{/if}
</div>

<style>
  .shelf-wrap { --gap: 18px; position: relative; }
  .rail { display: grid; gap: var(--gap); grid-auto-flow: column; grid-auto-columns: clamp(9rem, calc((100% - 5 * var(--gap)) / 6), 13rem); overflow: auto hidden; padding: 4px; margin: 0 -4px; scrollbar-width: none; scroll-snap-type: x proximity; --l: 0px; --e: 0px;
    mask-image: linear-gradient(to right, transparent, #000 var(--l), #000 calc(100% - var(--e)), transparent); }
  .rail.before { --l: 40px; }
  .rail.after { --e: 40px; }
  .rail::-webkit-scrollbar { display: none; }
  .nudge { position: absolute; top: calc(50% - 46px); z-index: 2; display: grid; place-items: center; width: 42px; height: 42px; border-radius: 50%; background: #fff; color: var(--on-white); box-shadow: var(--shade); opacity: 0; transition: opacity var(--motion-fast), scale var(--motion-fast) var(--ease-out); }
  .nudge:hover { scale: 1.06; }
  .nudge:active { scale: .92; }
  .shelf-wrap:hover .nudge, .nudge:focus-visible { opacity: 1; }
  .prev { left: -8px; }
  .next { right: -8px; }
</style>
