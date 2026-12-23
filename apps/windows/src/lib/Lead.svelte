<script lang="ts">
  // The thing a page is about: its cover beside its name and actions. Home, albums, playlists, artists, liked songs and the top
  // search result all use it.
  import type { Snippet } from "svelte";
  import { art } from "../api";
  import Icon from "./Icon.svelte";
  let { kind, title, sub = "", cover = null, icon = "note", round = false, small = false, onopen, titleSlot, subtitle, children }: {
    kind: string; title: string; sub?: string; cover?: string | null; icon?: string; round?: boolean; small?: boolean;
    onopen?: () => void; titleSlot?: Snippet; subtitle?: Snippet; children?: Snippet;
  } = $props();
  let failed = $state(false);
  $effect(() => { void cover; failed = false; });
</script>

{#snippet picture()}
  {#if cover && !failed}<img src={art(cover, 420)} alt="" draggable="false" onerror={() => (failed = true)} />{:else}<span class="none" class:liked-art={icon === "heart"}><Icon name={icon} size={52} filled={icon === "heart"} /></span>{/if}
{/snippet}

<header class="lead" class:small>
  {#if onopen}<button data-slot="raw" class="cover" class:round tabindex="-1" aria-label="Open {title}" onclick={onopen}>{@render picture()}</button>
  {:else}<div class="cover" class:round>{@render picture()}</div>{/if}
  <div class="about">
    <div class="t4">{kind}</div>
    {#if titleSlot}{@render titleSlot()}{:else if onopen}<h2 class="name" {title}><button data-slot="raw" onclick={onopen}>{title}</button></h2>{:else}<h1 class="name" {title}>{title}</h1>{/if}
    {#if subtitle}<div class="sub">{@render subtitle()}</div>{:else if sub}<div class="sub">{sub}</div>{/if}
    {#if children}<div class="acts">{@render children()}</div>{/if}
  </div>
</header>

<style>
  .lead { display: flex; align-items: center; gap: clamp(18px, 2.6cqi, 36px); margin: 4px 0 26px; }
  .lead > .cover { width: clamp(120px, 18cqi, 232px); aspect-ratio: 1; box-shadow: 0 0 0 1px var(--hair), var(--shade); }
  .small > .cover { width: clamp(96px, 12cqi, 148px); }
  .about { min-width: 0; }
  .lead :global(.name) { display: -webkit-box; margin: 3px 0 5px; padding-bottom: .06em; font-size: var(--t0); font-weight: 700; line-height: 1.07; letter-spacing: -.045em; overflow: hidden; overflow-wrap: anywhere; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; }
  .small :global(.name) { font-size: var(--t1); }
  .name button { font: inherit; letter-spacing: inherit; text-align: left; }
  .sub { font-size: var(--t3); color: var(--ink-2); }
  .sub :global(a) { color: var(--ink); font-weight: 600; text-decoration: none; }
  .sub :global(a:hover) { text-decoration: underline; }
  .sub :global(p) { margin: 4px 0 0; max-width: 60ch; display: -webkit-box; overflow: hidden; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; }
  .acts { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-top: 16px; }
  .acts > :global(.btn.main) { height: 44px; padding: 0 24px; margin-right: 8px; font-size: var(--t3); }
  @container workspace (width < 520px) { .lead { flex-direction: column; align-items: flex-start; } }
</style>
