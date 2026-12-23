<script lang="ts">
  // "When you listen": 7x24 weekday x hour heatmap + pure SVG dayparts donut (adapted from Limusic, GPL-3.0).
  import { DAYPARTS, dayparts, heat, listened, type Daypart } from "./stats";

  let { hours }: { hours: number[] } = $props();

  const max = $derived(Math.max(0, ...hours));
  const ROWS = [1, 2, 3, 4, 5, 6, 0]; // Mon..Sun
  const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
  const SHADES = ["bg-foreground/[0.06]", "bg-primary/25", "bg-primary/50", "bg-primary/75", "bg-primary"];
  const COLORS: Record<Daypart, string> = {
    morning: "var(--primary)",
    afternoon: "color-mix(in srgb, var(--primary) 72%, white)",
    evening: "color-mix(in srgb, var(--primary) 55%, black)",
    night: "color-mix(in srgb, var(--primary) 30%, var(--muted-foreground))",
  };

  const parts = $derived(dayparts(hours));
  const total = $derived(Object.values(parts).reduce((a, b) => a + b, 0));
  const top = $derived(DAYPARTS.reduce((a, b) => (parts[b.key] > parts[a.key] ? b : a)));
  const share = (k: Daypart) => `${Math.round(total ? (parts[k] / total) * 100 : 0)}%`;

  // Pure SVG donut segments (r=40, circumference ~251.327)
  const C = 2 * Math.PI * 40;
  const segments = $derived.by(() => {
    let offset = 0;
    return DAYPARTS.map((p) => {
      const frac = total ? parts[p.key] / total : 0.25;
      const len = Math.max(0, frac * C - 3);
      const seg = { ...p, len, offset, color: COLORS[p.key], secs: parts[p.key] };
      offset += frac * C;
      return seg;
    });
  });

  const fmtHour = (h: number) => (h === 0 ? "12 AM" : h < 12 ? `${h} AM` : h === 12 ? "12 PM" : `${h - 12} PM`);
</script>

<div class="grid gap-6 xl:grid-cols-[minmax(0,1fr)_18rem]">
  <div>
    <div class="grid grid-cols-[auto_repeat(24,minmax(0,1fr))] items-center gap-1">
      {#each ROWS as d (d)}
        <span class="pr-2 text-xs text-muted-foreground">{DAYS[d]}</span>
        {#each { length: 24 } as _, h (h)}
          {@const secs = hours[d * 24 + h] ?? 0}
          <div
            class="aspect-square rounded-[3px] {SHADES[heat(secs, max)]}"
            title="{DAYS[d]}, {fmtHour(h)} · {listened(secs)}"
          ></div>
        {/each}
      {/each}
      <span></span>
      {#each [0, 6, 12, 18] as h (h)}
        <span class="col-span-6 pt-1 text-xs text-muted-foreground">{fmtHour(h)}</span>
      {/each}
    </div>
    <div class="mt-3 flex items-center justify-end gap-1.5 text-xs text-muted-foreground">
      <span>Less</span>
      {#each SHADES as shade (shade)}
        <span class="h-3 w-3 rounded-[3px] {shade}"></span>
      {/each}
      <span>More</span>
    </div>
  </div>

  <div class="flex flex-col justify-center ">
    <div class="relative mx-auto size-40">
      <svg viewBox="0 0 100 100" class="size-full -rotate-90">
        {#each segments as seg (seg.key)}
          <circle
            cx="50"
            cy="50"
            r="40"
            fill="none"
            stroke={seg.color}
            stroke-width="14"
            stroke-linecap="round"
            stroke-dasharray="{seg.len} {C}"
            stroke-dashoffset={-seg.offset}
          />
        {/each}
      </svg>
      <div class="absolute inset-0 flex flex-col items-center justify-center text-center">
        <span class="font-heading text-2xl font-bold tabular-nums">{share(top.key)}</span>
        <span class="text-xs text-muted-foreground">{top.label}</span>
      </div>
    </div>

    <div class="mt-4 grid grid-cols-2 gap-x-4 gap-y-2">
      {#each DAYPARTS as p (p.key)}
        <div class="flex min-w-0 items-center gap-2 text-xs" title="{fmtHour(p.from)}–{fmtHour(p.to)}">
          <span class="h-2.5 w-2.5 shrink-0 rounded-[3px]" style="background:{COLORS[p.key]}"></span>
          <span class="truncate text-muted-foreground">{p.label}</span>
          <span class="ml-auto font-medium tabular-nums">{share(p.key)}</span>
        </div>
      {/each}
    </div>

    <div class="mt-4 text-xs">
      <div class="font-semibold text-foreground">{top.persona}</div>
      <p class="mt-0.5 text-muted-foreground">Most listening between {fmtHour(top.from)} and {fmtHour(top.to)}.</p>
    </div>
  </div>
</div>
