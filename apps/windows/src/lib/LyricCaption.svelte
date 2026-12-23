<script lang="ts">
  // Synced lyrics as captions over the video: the line being sung, and nothing between lines.
  import { lyrics, useLyrics } from "./lyrics.svelte";
  useLyrics();
  const lines = $derived(lyrics.s.kind === "timed" ? lyrics.s.v.lines : []);
  const now = $derived(lines[lyrics.active]?.text ?? "");
</script>

{#if now}
  <div class="cap" aria-live="off">
    {#key lyrics.active}<p class="now">{now}</p>{/key}
  </div>
{/if}

<style>
  .cap { max-width: min(1000px, 88%); text-align: center; color: #fff; text-wrap: balance; text-shadow: 0 1px 3px #000c, 0 2px 22px #000b; }
  p { margin: 0; overflow-wrap: anywhere; }
  .now { font-size: clamp(20px, 2.7cqw, 42px); line-height: 1.2; font-weight: 700; letter-spacing: -.03em; animation: in var(--motion-normal) var(--ease-out); }
  @keyframes in { from { opacity: .3; transform: translateY(5px); } }
  :global(:root[data-fx="reduced"]) .now { animation: none; }
</style>
