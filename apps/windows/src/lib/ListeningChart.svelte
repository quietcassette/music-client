<script lang="ts">
  // Lightweight SVG activity bar chart (adapted from Limusic ListeningChart.svelte, GPL-3.0; no layerchart/d3).
  import { listened, type Bar } from "./stats";

  let { bars, monthly, peak }: { bars: Bar[]; monthly: boolean; peak?: string } = $props();

  const max = $derived(Math.max(1, ...bars.map((b) => b.secs)));
  const step = $derived(Math.max(1, Math.ceil(bars.length / (monthly ? 12 : 7))));
  const spansYears = $derived(bars.length > 1 && bars[0].date.getFullYear() !== bars[bars.length - 1].date.getFullYear());
  const fmtTick = (d: Date) =>
    monthly
      ? d.toLocaleDateString(undefined, spansYears ? { month: "short", year: "2-digit" } : { month: "short" })
      : bars.length <= 7
        ? d.toLocaleDateString(undefined, { weekday: "short" })
        : d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
  const fmtTip = (d: Date) =>
    monthly
      ? d.toLocaleDateString(undefined, { month: "long", year: "numeric" })
      : d.toLocaleDateString(undefined, { weekday: "long", month: "long", day: "numeric" });

  let hovered = $state<number | null>(null);
  const activeBar = $derived(hovered !== null ? bars[hovered] ?? null : null);
</script>

<div class="relative w-full select-none" onmouseleave={() => (hovered = null)} role="img" aria-label="Listening activity chart">
  {#if activeBar && hovered !== null}
    {@const pctLeft = Math.min(82, Math.max(8, ((hovered + 0.5) / Math.max(1, bars.length)) * 100))}
    <div
      class="pointer-events-none absolute top-2 z-10 -translate-x-1/2 float px-3 py-2 text-xs"
      style="left:{pctLeft}%"
    >
      <div class="font-medium text-muted-foreground">{fmtTip(activeBar.date)}</div>
      <div class="mt-0.5 flex items-center gap-1.5 font-semibold tabular-nums text-foreground">
        <span class="h-2.5 w-2.5 shrink-0 rounded-[2px] bg-[var(--highlight)]"></span>
        <span>{listened(activeBar.secs)}</span>
      </div>
    </div>
  {/if}

  <svg class="h-52 w-full overflow-visible" viewBox="0 0 {Math.max(1, bars.length) * 16} 180" preserveAspectRatio="none">
    {#each bars as b, i (b.key)}
      {@const h = b.secs > 0 ? Math.max(4, (b.secs / max) * 164) : 0}
      {@const x = i * 16 + 2}
      {@const w = 12}
      <g
        onmouseenter={() => (hovered = i)}
        onfocus={() => (hovered = i)}
        tabindex="0"
        role="button"
        aria-label="{fmtTip(b.date)}: {listened(b.secs)}"
        class="cursor-pointer outline-none"
      >
        <rect x={i * 16} y="0" width="16" height="180" fill={hovered === i ? "rgba(255,255,255,0.04)" : "transparent"} />
        {#if h > 0}
          <rect
            {x}
            y={176 - h}
            width={w}
            height={h}
            rx={bars.length > 40 ? 2 : 4}
            fill="var(--highlight)"
            opacity={!peak || b.key === peak || hovered === i ? 1 : 0.68}
          />
        {:else}
          <rect {x} y="174" width={w} height="2" rx="1" fill="rgba(255,255,255,0.08)" />
        {/if}
      </g>
    {/each}
  </svg>

  <div class="mt-1.5 flex justify-between text-[11px] text-muted-foreground">
    {#each bars as b, i (b.key)}
      {#if (bars.length - 1 - i) % step === 0}
        <span class="truncate">{fmtTick(b.date)}</span>
      {/if}
    {/each}
  </div>
</div>
