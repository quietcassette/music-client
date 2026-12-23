<script lang="ts" generics="T">
  // Fixed-row-height DOM virtualization: only the visible window (+ overscan) is ever rendered,
  // so a 10 000-track playlist costs the same as a 20-track one (spec 21.1).
  // Default: the list scrolls itself. With `outer`, the nearest `.page` scrolls and the list only tracks its own
  // position inside it, so a page header, the list and anything below it share one scrollbar.
  import { onMount, type Snippet } from "svelte";

  let {
    items,
    rowHeight,
    key,
    row,
    overscan = 6,
    outer = false,
    stickyTop = 0,
  }: {
    items: T[];
    rowHeight: number;
    key: (item: T, index: number) => string | number;
    row: Snippet<[T, number]>;
    overscan?: number;
    outer?: boolean;
    /** Height of a sticky header that covers the top of the outer page. */
    stickyTop?: number;
  } = $props();

  let box = $state<HTMLDivElement>();
  let page: HTMLElement | null = null;
  let top = $state(0);
  let height = $state(400);

  const first = $derived(Math.max(0, Math.min(items.length, Math.floor(top / rowHeight)) - overscan));
  const last = $derived(Math.min(items.length, Math.ceil((top + height) / rowHeight) + overscan));
  const slice = $derived(items.slice(first, last));

  /** Distance the list's first row sits above the visible area (negative while it is still below the top). */
  const hidden = () => page!.getBoundingClientRect().top - box!.getBoundingClientRect().top;
  function measure() {
    if (!box) return;
    if (outer && page) { top = Math.max(0, hidden()); height = page.clientHeight; }
    else { top = box.scrollTop; height = box.clientHeight; }
  }

  onMount(() => {
    if (outer) page = box!.closest<HTMLElement>(".page");
    measure();
    const target = outer && page ? page : box!;
    target.addEventListener("scroll", measure, { passive: true });
    // Content above the list can change height (wrapped title, late description), so watch the page's children too.
    const ro = new ResizeObserver(measure);
    ro.observe(target);
    if (outer && page) for (const c of page.children) ro.observe(c);
    return () => { target.removeEventListener("scroll", measure); ro.disconnect(); };
  });

  export function scrollToIndex(i: number) {
    const el = outer && page ? page : box;
    if (!el || !box) return;
    const y = i * rowHeight;
    const above = outer && page ? hidden() + stickyTop : box.scrollTop;
    const below = (outer && page ? hidden() : box.scrollTop) + el.clientHeight;
    if (y < above) el.scrollTop += y - above;
    else if (y + rowHeight > below) el.scrollTop += y + rowHeight - below;
    measure();
  }
  /** Bring the first row back into view if it has been scrolled past (after filtering or sorting). */
  export function toStart() {
    if (outer && page) { const past = hidden() + stickyTop; if (past > 0) page.scrollTop -= past; }
    else if (box) box.scrollTop = 0;
    measure(); // render the new window now instead of waiting for the scroll event
  }
</script>

<div class:vscroll={!outer} bind:this={box}>
  <div style="height:{items.length * rowHeight}px;position:relative">
    <div style="position:absolute;left:0;right:0;top:{first * rowHeight}px">
      {#each slice as item, i (key(item, first + i))}
        <div style="height:{rowHeight}px">{@render row(item, first + i)}</div>
      {/each}
    </div>
  </div>
</div>

<style>
  .vscroll { height: 100%; overflow-y: auto; overflow-x: hidden; }
</style>
