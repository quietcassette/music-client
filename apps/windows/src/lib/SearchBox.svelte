<script lang="ts">
  import { tick } from "svelte";
  import Icon from "./Icon.svelte";
  import { commitSearch, go, onQueryInput, search, searchEl, ui } from "./state.svelte";
  let { class: cls = "" }: { class?: string } = $props();
  let active = $state(-1);
  const options = $derived(search.focused ? (search.query.trim() ? search.suggestions : search.history.slice(0,8)) : []);
  function dismiss() { active = -1; search.focused = false; searchEl.el?.blur(); }
  function pick(q?: string) {
    if (q) onQueryInput(q);
    void commitSearch();
    dismiss();
  }
  async function keys(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (e.key === "Enter") pick(options[active]);
    else if (e.key === "Escape") dismiss();
    else if (options.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      active = e.key === "ArrowDown" ? (active + 1) % options.length : (active <= 0 ? options.length : active) - 1;
    } else return;
    e.preventDefault();
    e.stopPropagation();
    await tick();
    document.getElementById("suggestion-" + active)?.scrollIntoView({block:"nearest"});
  }
</script>

<div class="sb {cls}">
  <span class="i"><Icon name="search" size={18} /></span>
  <input
    bind:this={searchEl.el}
    data-slot="input" type="text" role="combobox" aria-autocomplete="list" aria-expanded={!!options.length} aria-controls="suggestions" aria-activedescendant={options[active] ? "suggestion-" + active : undefined} aria-label="Search" autocomplete="off" spellcheck="false"
    placeholder="Search music or paste a link"
    value={search.query}
    oninput={(e) => { active = -1; onQueryInput(e.currentTarget.value); }}
    onfocus={() => { search.focused = true; if (ui.loc.view !== "search" && !search.query.trim()) go("search"); }}
    onblur={() => { search.focused = false; active = -1; }}
    onkeydown={keys}
  />
  {#if options.length}
    <ul id="suggestions" class="float" role="listbox">
      {#each options as q, i}
        <li role="presentation"><button data-slot="raw" id={"suggestion-" + i} tabindex="-1" class="cut" role="option" aria-selected={active === i} onmousedown={(e) => e.preventDefault()} onclick={() => pick(q)}>{q}</button></li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .sb { position: relative; width: min(460px, 60vw); }
  .i { position: absolute; left: 15px; top: 0; display: grid; place-items: center; height: 100%; color: var(--ink-2); pointer-events: none; }
  input { width: 100%; height: 44px; padding-left: 43px; border-radius: 22px; font-size: var(--t3); }
  ul { position: absolute; inset: calc(100% + 8px) 0 auto; z-index: 40; margin: 0; padding: 6px; max-height: 44vh; overflow: auto; list-style: none; }
  ul button { display: block; width: 100%; padding: 9px 12px; border-radius: var(--r-s); font-size: var(--t4); font-weight: 600; text-align: left; }
  ul button:is(:hover, [aria-selected=true]) { background: var(--tone); }
</style>
