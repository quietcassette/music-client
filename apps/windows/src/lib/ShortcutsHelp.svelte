<script lang="ts">
  // Keyboard reference (opens with ? or Ctrl+/). Lists the live bindings, so customised keys show correctly.
  import * as Dialog from "$lib/components/ui/dialog/index.js";
  import { ACTIONS, bindingOf, pretty, sc, HELP_ALIAS } from "./shortcuts.svelte";
  import { ui } from "./state.svelte";
  const groups = ["Playback", "Navigation"] as const;
  const fixed: [string, string][] = [["Esc", "Close panel, dialog or Theater"], [HELP_ALIAS, "Show shortcuts (always)"]];
</script>

<Dialog.Root bind:open={sc.helpOpen}>
  <Dialog.Content class="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
    <Dialog.Header>
      <Dialog.Title>Keyboard shortcuts</Dialog.Title>
      <Dialog.Description>Shortcuts work inside the app window. <button data-slot="raw" class="link" onclick={() => { sc.helpOpen = false; ui.settingsTab = "hotkeys"; ui.settingsOpen = true; }}>Customize</button></Dialog.Description>
    </Dialog.Header>
    <div class="grid gap-x-8 gap-y-4 sm:grid-cols-2">
      {#each groups as g (g)}
        <section>
          <h3 style="margin:0 0 4px;font-size:var(--t3)">{g}</h3>
          <dl>
            {#each ACTIONS.filter((a) => a.group === g) as a (a.id)}
              <div class="flex items-center justify-between gap-3 py-1.5 text-sm"><dt class="text-muted-foreground">{a.label}</dt><dd><kbd class="rounded-md bg-muted px-2 py-0.5 font-sans text-xs font-semibold">{pretty(bindingOf(a.id))}</kbd></dd></div>
            {/each}
            {#if g === "Navigation"}
              {#each fixed as [k, d] (k)}
                <div class="flex items-center justify-between gap-3 py-1.5 text-sm"><dt class="text-muted-foreground">{d}</dt><dd><kbd class="rounded-md bg-muted px-2 py-0.5 font-sans text-xs font-semibold">{k}</kbd></dd></div>
              {/each}
            {/if}
          </dl>
        </section>
      {/each}
    </div>
  </Dialog.Content>
</Dialog.Root>
