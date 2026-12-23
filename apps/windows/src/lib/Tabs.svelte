<script lang="ts" generics="K extends string">
  // Places within a page: underlined words, as in Theater. Arrow keys move between them.
  let { items, value = $bindable(), label, onchange }: { items: readonly (readonly [K, string, number?])[]; value: K; label: string; onchange?: (k: K) => void } = $props();
  let el: HTMLDivElement;
  const pick = (k: K) => { value = k; onchange?.(k); };
  function keys(e: KeyboardEvent) {
    const i = items.findIndex(([k]) => k === value), n = items.length;
    const to = e.key === "ArrowRight" ? (i + 1) % n : e.key === "ArrowLeft" ? (i + n - 1) % n : e.key === "Home" ? 0 : e.key === "End" ? n - 1 : -1;
    if (to < 0) return;
    e.preventDefault();
    pick(items[to][0]);
    el.querySelectorAll("button")[to]?.focus();
  }
</script>

<div class="tabs" role="tablist" aria-label={label} tabindex="-1" bind:this={el} onkeydown={keys}>
  {#each items as [k, name, count] (k)}
    <button data-slot="raw" role="tab" aria-selected={value === k} tabindex={value === k ? 0 : -1} onclick={() => pick(k)}>{name}{#if count}<small>{count}</small>{/if}</button>
  {/each}
</div>

<style>small { margin-left: 6px; font-size: var(--t5); font-weight: 600; color: var(--ink-3); }</style>
