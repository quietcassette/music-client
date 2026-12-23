<script lang="ts">
  import { tick } from "svelte";
  import { flip } from "svelte/animate";
  import { fade, fly } from "svelte/transition";
  import { fxMs } from "./theme.svelte";
  import { ui, type MenuItem } from "./state.svelte";
  import Icon from "./Icon.svelte";

  const menu = $derived(ui.menu);
  let child = $state<number | null>(null);
  let parentButton = $state<HTMLButtonElement>();
  let caller: HTMLElement | null = null;
  let submenu = $state<HTMLDivElement>();

  function close(restore = true) {
    ui.menu = null;
    child = null;
    if (restore && caller?.isConnected) caller.focus({ preventScroll: true });
  }

  function position(node: HTMLElement, parent?: HTMLButtonElement) {
    const align = () => {
      if (!menu) return;
      const box = parent?.getBoundingClientRect();
      const w = node.offsetWidth, h = node.offsetHeight;
      const x = box ? (box.right + w + 6 > innerWidth ? box.left - w : box.right) : menu.x;
      node.style.left = Math.max(6, Math.min(x, innerWidth - w - 6)) + "px";
      node.style.top = Math.max(6, Math.min(box?.top ?? menu.y, innerHeight - h - 6)) + "px";
    };
    align();
    if (!parent) {
      caller = document.activeElement as HTMLElement | null;
      node.querySelector<HTMLButtonElement>("button:enabled")?.focus({ preventScroll: true });
    }
    window.addEventListener("resize", align);
    return { destroy: () => window.removeEventListener("resize", align) };
  }
  async function expand(i: number, el: HTMLButtonElement, focus: boolean) {
    parentButton = el;
    child = i;
    await tick();
    if (focus) submenu?.querySelector<HTMLButtonElement>("button:enabled")?.focus();
  }
  function activate(item: MenuItem) {
    if (item.disabled || item.sub) return;
    close();
    item.run?.();
  }
  function keys(e: KeyboardEvent) {
    const item = (e.target as HTMLElement).closest("button");
    if (!item || !menu) return;
    const sub = submenu?.contains(item);
    const list = [...item.parentElement!.querySelectorAll("button:enabled")] as HTMLButtonElement[];
    const idx = list.indexOf(item);
    let next = idx;
    switch (e.key) {
      case "Tab": close(); break;
      case "Escape":
      case "ArrowLeft":
        if (sub || child !== null) { child = null; parentButton?.focus(); }
        else close();
        break;
      case "ArrowRight":
        if (!sub && item.hasAttribute("aria-haspopup")) expand(Number(item.dataset.index), item, true);
        break;
      case "ArrowDown": next++; break;
      case "ArrowUp": next--; break;
      case "Home": next = 0; break;
      case "End": next = list.length - 1; break;
      default: return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (next !== idx) {
      if (!sub) child = null;
      list[(next + list.length) % list.length]?.focus();
    }
  }

  function modal(node: HTMLDialogElement) {
    const opener = document.activeElement as HTMLElement | null;
    function handleKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        ui.confirm = null;
      } else if (e.key === "Tab") {
        const choices = [...node.querySelectorAll("button")];
        const at = choices.indexOf(document.activeElement as HTMLButtonElement);
        e.preventDefault();
        choices[(at + (e.shiftKey ? -1 : 1) + choices.length) % choices.length]?.focus();
      }
    }
    node.addEventListener("keydown", handleKey);
    node.showModal();
    node.querySelector("button")?.focus();
    return { destroy() {
      node.removeEventListener("keydown", handleKey);
      node.close();
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    } };
  }
</script>

{#if menu}
  <div class="scrim" role="presentation" onclick={() => close()} oncontextmenu={(e) => { e.preventDefault(); close(); }}></div>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <div class="menu float" role="menu" tabindex="-1" aria-label="Actions" use:position onkeydown={keys} onscroll={() => (child = null)}>
    {#each menu.items as it, i}
      {#if it.sep}<hr />{:else}
        <button data-slot="raw" class="mi" role="menuitem" data-index={i} disabled={it.disabled}
          aria-haspopup={it.sub ? "menu" : undefined} aria-expanded={it.sub ? child === i : undefined}
          onclick={(e) => it.sub ? expand(i, e.currentTarget, true) : activate(it)}
          onmouseenter={(e) => it.sub && !it.disabled ? expand(i, e.currentTarget, false) : (child = null)}>
          {it.label}{#if it.sub}<Icon name="forward" size={15} />{/if}
        </button>
      {/if}
    {/each}
  </div>
  {#if child !== null && menu.items[child]?.sub}
    {#key child}
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <div class="menu float sub" bind:this={submenu} use:position={parentButton} role="menu" tabindex="-1" aria-label={menu.items[child].label} onkeydown={keys}>
        {#each menu.items[child].sub ?? [] as s}
          <button data-slot="raw" class="mi" role="menuitem" disabled={s.disabled} onclick={() => activate(s)}>{s.label}</button>
        {/each}
      </div>
    {/key}
  {/if}
{/if}

{#if ui.confirm}
  {@const c = ui.confirm}
  <dialog class="float" use:modal aria-labelledby="cd-t" aria-describedby="cd-b" oncancel={() => (ui.confirm = null)}>
    <h2 id="cd-t" class="t2">{c.title}</h2>
    <p id="cd-b">{c.body}</p>
    <footer>
      <button data-slot="raw" class="btn" onclick={() => (ui.confirm = null)}>Cancel</button>
      <button data-slot="raw" class="btn main" onclick={() => { ui.confirm = null; c.run(); }}>{c.action}</button>
    </footer>
  </dialog>
{/if}

<div class="toasts" aria-live="polite">
  {#each ui.toasts as t (t.id)}<div class="toast float" class:error={t.kind === "error"} in:fly={{ y: 14, duration: fxMs(240) }} out:fade={{ duration: fxMs(140) }} animate:flip={{ duration: fxMs(240) }}>{t.text}</div>{/each}
</div>

<style>
  .scrim { position: fixed; inset: 0; z-index: 55; }
  .menu { position: fixed; z-index: 56; width: min(232px, calc(100vw - 12px)); max-height: calc(100dvh - 12px); padding: 6px; overflow: auto; --from: -5px; }
  .sub { z-index: 57; max-height: min(340px, calc(100dvh - 12px)); }
  .mi { display: flex; align-items: center; justify-content: space-between; gap: 8px; width: 100%; padding: 9px 11px; border-radius: var(--r-s); font-size: var(--t4); font-weight: 600; text-align: left; overflow-wrap: anywhere; outline: 0; }
  .mi:is(:hover, :focus-visible, [aria-expanded=true]):enabled { background: var(--tone); }
  .mi:disabled { opacity: .45; }
  hr { margin: 6px 11px; border: 0; border-top: 1px solid var(--hair); }
  dialog { width: min(410px, 92vw); max-height: 90vh; margin: auto; padding: 24px; pointer-events: auto; animation-duration: var(--motion-normal); }
  dialog::backdrop { background: #0b090dad; }
  p { margin: 8px 0 0; font-size: var(--t4); color: var(--ink-2); overflow-wrap: anywhere; }
  footer { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 10px; margin-top: 24px; }
  .toasts { position: fixed; right: var(--gut); bottom: 124px; z-index: 70; display: grid; gap: 8px; max-width: min(360px, 90vw); pointer-events: none; }
  .toast { animation: none; padding: 12px 16px; font-size: var(--t4); font-weight: 600; overflow-wrap: anywhere; }
</style>
