<script lang="ts">
  // Settings modal. Shell follows Limusic v1.5.0 SettingsDialog.svelte (GPL-3.0, docs/limusic-provenance.md):
  // tab rail with search, header with hint, scrolling content pane. Panes are the existing Settings.svelte
  // sections (settings keys and Updates UI unchanged). Esc clears a search first, then closes.
  import * as Dialog from "$lib/components/ui/dialog/index.js";
  import Settings from "./views/Settings.svelte";
  import ShortcutsEditor from "./ShortcutsEditor.svelte";
  import { sc } from "./shortcuts.svelte";
  import { ui } from "./state.svelte";

  const TABS = [
    { id: "general", label: "General", hint: "History, tray and how the app behaves." },
    { id: "appearance", label: "Appearance", hint: "Colours, text size and effects." },
    { id: "playback", label: "Playback", hint: "Streaming quality and local storage." },
    { id: "sound", label: "Sound", hint: "Output device, equalizer and effects." },
    { id: "local", label: "Local files", hint: "Music folders on this PC." },
    { id: "lyrics", label: "Lyrics", hint: "Choose where lyrics come from." },
    { id: "account", label: "Account", hint: "Sign in and the token provider." },
    { id: "hotkeys", label: "Hotkeys", hint: "Keyboard shortcuts in the app window." },
    { id: "discord", label: "Discord", hint: "Rich Presence." },
    { id: "updates", label: "Updates", hint: "Check for and install new versions." },
    { id: "about", label: "About", hint: "Version and licences." },
  ] as const;
  let scrollPane = $state<HTMLDivElement>();
  $effect(() => { ui.settingsTab; query; scrollPane?.scrollTo(0,0); });
  let query = $state("");
  let searchInput = $state<HTMLInputElement | null>(null);
  const tab = $derived(ui.settingsTab);
  const searching = $derived(query.trim().length > 0);
  const cur = $derived(TABS.find((t) => t.id === tab) ?? TABS[0]);
  const embedded = $derived(!searching && ["hotkeys", "about"].includes(tab) ? tab : "");
  $effect(() => { if (!ui.settingsOpen) query = ""; });
</script>

<Dialog.Root bind:open={ui.settingsOpen}>
  <Dialog.Content
    onEscapeKeydown={(e) => { if (ui.confirm || sc.recording) { e.preventDefault(); return; } if (query) { e.preventDefault(); query = ""; } }}
    onkeydown={(e) => { if (e.key === "/" && !sc.recording && !e.ctrlKey && !e.metaKey && !e.altKey && !(e.target as HTMLElement)?.closest("input,textarea,select,[contenteditable]")) { e.preventDefault(); searchInput?.focus(); } }}
    class="gap-0 overflow-hidden p-0 sm:max-w-[min(56rem,94vw)]"
  >
    <Dialog.Description class="sr-only">Settings</Dialog.Description>
    <div class="layout">
      <nav data-settings-nav>
        <Dialog.Title class="t1">Settings</Dialog.Title>
        <select class="small-tabs" aria-label="Settings section" value={tab} onchange={(e) => { ui.settingsTab = e.currentTarget.value; query = ""; }}>
          {#each TABS as tb}<option value={tb.id}>{tb.label}</option>{/each}
        </select>
        <input data-slot="input" type="text" bind:this={searchInput} bind:value={query} placeholder="Find a setting" aria-label="Search settings" autocomplete="off" spellcheck={false} />
        <div class="names">
          {#each TABS as tb (tb.id)}<button data-slot="raw" aria-current={!searching && tab === tb.id} onclick={() => { ui.settingsTab = tb.id; query = ""; }}>{tb.label}</button>{/each}
        </div>
      </nav>
      <div class="body">
        <header data-settings-header><h2 class="t2">{searching ? "Results" : cur.label}</h2></header>
        <div bind:this={scrollPane} class="pane-s">
          {#if embedded === "hotkeys"}
            <ShortcutsEditor />
          {:else if embedded === "about"}
            <div class="about">
                            <p class="t4">A personal YouTube Music client. UI based on Limusic (GPL-3.0). Third-party licences ship in THIRD_PARTY_NOTICES.md.</p>
            </div>
          {:else}
            <Settings {tab} {query} />
          {/if}
        </div>
      </div>
    </div>
  </Dialog.Content>
</Dialog.Root>

<style>
  .layout { display: flex; height: min(44rem, 86vh); min-width: 0; }
  nav { display: flex; flex: none; flex-direction: column; gap: 14px; width: 224px; padding: 24px 10px 20px 24px; }
  .names { display: flex; flex-direction: column; min-height: 0; overflow-y: auto; scrollbar-width: none; }
  .names button { height: 38px; flex: none; font-size: var(--t3); font-weight: 600; text-align: left; color: var(--ink-2); }
  .names button:is(:hover, [aria-current=true]) { color: var(--ink); }
  .names [aria-current=true] { color: var(--highlight); }
  .body { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; }
  header { display: flex; align-items: center; height: 74px; flex: none; padding: 10px 60px 0 26px; }
  .pane-s { flex: 1; min-width: 0; overflow-y: auto; padding: 6px 26px 28px; }
  .small-tabs { display: none; }
  @media (width < 620px) {
    .layout { flex-direction: column; height: 91vh; }
    nav { flex-direction: row; align-items: center; width: 100%; padding: 14px 52px 8px 14px; }
    nav :global(h2) { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .names { display: none; }
    nav input { flex: 1; min-width: 0; }
    .small-tabs { display: block; width: 46%; }
    header { height: auto; padding: 8px 14px; }
    .pane-s { padding: 6px 14px 20px; }
  }
</style>
