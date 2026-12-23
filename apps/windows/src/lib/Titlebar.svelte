<script lang="ts">
  // Custom titlebar (window is undecorated). Layout and classes follow Limusic v1.5.0 Titlebar.svelte
  // (GPL-3.0, see docs/limusic-provenance.md): h-9 bar, back/forward/refresh left,
  // integration icons and window controls right. Everything except buttons is a drag region.
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { HugeiconsIcon } from "@hugeicons/svelte";
  import { UserGroup02Icon, ArrowLeft01Icon, ArrowRight01Icon, MinusSignIcon, SquareIcon, CopyIcon, Cancel01Icon, Link04Icon, Refresh03Icon } from "@hugeicons/core-free-icons";
  import { api } from "../api";
  import { canBack, canFwd, goBack, goForward, ui } from "./state.svelte";

  const w = getCurrentWindow();
  let maximized = $state(false);
  onMount(() => {
    let off: (() => void) | undefined;
    const sync = () => w.isMaximized().then((m) => (maximized = m)).catch(() => {});
    sync();
    w.onResized(sync).then((u) => (off = u));
    return () => off?.();
  });

  const discordOn = $derived(ui.rpc !== "disabled");
  async function toggleDiscord() {
    try { await api.setSetting("discord.enabled", discordOn ? "0" : "1"); ui.rpc = await api.discordStatus(); } catch {}
  }
  const discordTitle = $derived(ui.rpc === "connected" ? "Discord Rich Presence connected (click to turn off)" : discordOn ? "Discord Rich Presence on, waiting for Discord (click to turn off)" : "Discord Rich Presence off (click to turn on)");
</script>

<!-- pointer-events-auto: an open dialog sets pointer-events:none on <body>; data-window-control marks buttons a dialog must not dismiss on. -->
<header data-tauri-drag-region class="tb">
  <div>
    <button data-slot="raw" onclick={goBack} disabled={!canBack()} title="Back (Alt+Left)" aria-label="Back"><HugeiconsIcon icon={ArrowLeft01Icon} strokeWidth={2} size={19} /></button>
    <button data-slot="raw" onclick={goForward} disabled={!canFwd()} title="Forward" aria-label="Forward"><HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} size={19} /></button>
    <button data-slot="raw" onclick={() => ui.reload++} title="Refresh" aria-label="Refresh"><HugeiconsIcon icon={Refresh03Icon} strokeWidth={2} size={16} /></button>
  </div>
  <div>
    <button data-slot="raw" onclick={() => (ui.quick = true)} title="Search or paste a link (Ctrl+K)" aria-label="Search or paste a link"><HugeiconsIcon icon={Link04Icon} strokeWidth={2} size={16} /></button>
    <button data-slot="raw" class:lit={ui.rpc === "connected"} class:off={!discordOn} onclick={toggleDiscord} title={discordTitle} aria-label="Discord Rich Presence"><HugeiconsIcon icon={UserGroup02Icon} strokeWidth={2} size={16} /></button>
    <span class="gap"></span>
    <button data-slot="raw" class="win" data-window-control onclick={() => w.minimize()} aria-label="Minimize"><HugeiconsIcon icon={MinusSignIcon} strokeWidth={2} size={16} /></button>
    <button data-slot="raw" class="win" data-window-control onclick={() => w.toggleMaximize()} aria-label={maximized ? "Restore" : "Maximize"}><HugeiconsIcon icon={SquareIcon} altIcon={CopyIcon} showAlt={maximized} strokeWidth={2} size={14} /></button>
    <button data-slot="raw" class="win" data-window-control onclick={() => w.close()} aria-label="Close"><HugeiconsIcon icon={Cancel01Icon} strokeWidth={2} size={17} /></button>
  </div>
</header>

<style>
  .tb { position: relative; z-index: 50; display: flex; flex: none; align-items: center; justify-content: space-between; height: 38px; padding-left: calc(var(--gut) - 10px); user-select: none; pointer-events: auto; }
  .tb > div { display: flex; align-items: center; height: 100%; }
  button { display: grid; place-items: center; width: 36px; height: 100%; color: var(--ink-2); transition: color var(--motion-fast); }
  button:hover:enabled { color: var(--ink); }
  button:disabled, .off { opacity: .4; }
  .lit { color: var(--highlight); }
  .gap { width: 10px; }
  .win { width: 46px; }
  .win:hover { background: var(--tone); }
  @media (width < 400px) { button { width: 30px; } .win { width: 34px; } }
</style>
