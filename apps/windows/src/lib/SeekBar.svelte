<script lang="ts">
  // Seek slider: the shared range style (app.css), with the thumb always shown so the position is easy to grab.
  let { value, max, pct, disabled, oninput, onchange }: {
    value: number; max: number; pct: number; disabled: boolean;
    oninput: (v: number) => void; onchange: (v: number) => void;
  } = $props();
</script>

<input class="seek" type="range" min="0" {max} step="1000" aria-label="Seek" style="--p:{pct}" {value} {disabled}
  oninput={(e) => oninput(+e.currentTarget.value)} onchange={(e) => onchange(+e.currentTarget.value)} />

<style>
  .seek { flex: 1; min-width: 0; width: 100%; }
  .seek:enabled::-webkit-slider-thumb { opacity: 1; }
</style>
