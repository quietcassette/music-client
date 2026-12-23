<script lang="ts">
  // Settings > Hotkeys: click a binding, press the new keys. Conflicts are refused with the owner named.
  import { ACTIONS, bindingOf, comboOf, isCustom, pretty, resetAll, resetBinding, sc, setBinding } from "./shortcuts.svelte";
  import { saveUi } from "./state.svelte";
  let affected = $state("");
  let msg = $state("");
  function onkey(e: KeyboardEvent, id: string) {
    if (sc.recording !== id) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === "Escape") { sc.recording = ""; msg = ""; return; }
    const combo = comboOf(e);
    if (!combo) return;
    affected = id;
    msg = setBinding(id, combo);
    if (!msg) { sc.recording = ""; saveUi(); }
  }
</script>

<div class="space-y-4">
  {#each ["Playback", "Navigation"] as g (g)}
    <section>
      <h3>{g}</h3>
      <ul>
        {#each ACTIONS.filter((a) => a.group === g) as a (a.id)}
          <li>
            <span>{a.label}</span>
            <span class="flex items-center gap-2">
              {#if isCustom(a.id)}<button data-slot="raw" class="link" onclick={() => { affected = a.id; msg = resetBinding(a.id); if (!msg) saveUi(); }}>Reset</button>{/if}
              <button data-slot="raw" aria-label="Change shortcut for {a.label}"
                class="btn key" class:rec={sc.recording === a.id}
                onclick={() => { sc.recording = a.id; msg = ""; }} onkeydown={(e) => onkey(e, a.id)} onblur={() => { if (sc.recording === a.id) sc.recording = ""; }}>
                {sc.recording === a.id ? "Press keys…" : pretty(bindingOf(a.id))}
              </button>
            </span>
            {#if msg && affected === a.id}<span role="alert" class="w-full text-xs text-primary">{msg}</span>{/if}
          </li>
        {/each}
      </ul>
    </section>
  {/each}
  <p class="t4" role="status" aria-live="polite">Esc cancels recording. Tab and Enter are reserved. Ctrl+/ opens shortcut help.</p>
  <button data-slot="raw" class="btn" onclick={() => { resetAll(); saveUi(); msg = ""; }}>Reset all to defaults</button>
</div>

<style>
  h3 { margin: 0 0 4px; font-size: var(--t3); font-weight: 700; }
  ul { margin: 0 0 18px; padding: 0; list-style: none; }
  li { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; min-height: 42px; font-size: var(--t4); font-weight: 600; }
  .key { min-width: 104px; height: 32px; }
  .rec { box-shadow: 0 0 0 2px var(--highlight); }
</style>
