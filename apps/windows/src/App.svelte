<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { fade, fly } from "svelte/transition";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { api, type PlayerState } from "./api";
  import { go, goBack, likes, loadSearchHistory, openLink, player, pos, refreshLikes, refreshPlaylists, closePanels, restoreUi, saveUi, search, searchEl, ui, toast } from "./lib/state.svelte";
  import { fxMs, updateAccent, applyEffects, applyLook, look, theater, theme } from "./lib/theme.svelte";
  import { initLocal } from "./lib/local.svelte";
  import { channels, loadChannels } from "./lib/channels.svelte";
  import { followBook, showBooks } from "./lib/books.svelte";
  import { upd, initUpdates, bannerKey } from "./lib/updates.svelte";
  import Titlebar from "./lib/Titlebar.svelte";
  import Sidebar from "./lib/Sidebar.svelte";
  import NowPanel from "./lib/NowPanel.svelte";
  import LyricsPanel from "./lib/LyricsPanel.svelte";
  import { playhead, seekTo, syncClock } from "./lib/clock.svelte";
  import ControlBar from "./lib/ControlBar.svelte";
  import Backdrop from "./lib/Backdrop.svelte";
  import Overlays from "./lib/Overlays.svelte";
  import Home from "./lib/views/Home.svelte";
  import SearchView from "./lib/views/Search.svelte";
  import Library from "./lib/views/Library.svelte";
  import Liked from "./lib/views/Liked.svelte";
  import Playlists from "./lib/views/Playlists.svelte";
  import Playlist from "./lib/views/Playlist.svelte";
  import Album from "./lib/views/Album.svelte";
  import Artist from "./lib/views/Artist.svelte";
  import { sc, comboOf, actionFor } from "./lib/shortcuts.svelte";

  let queueRev = -1;
  const unlisten: (() => void)[] = [];
  let timer: number | undefined;

  function apply(s: PlayerState) {
    syncClock(s);
    if (s.queue_rev !== queueRev) {
      queueRev = s.queue_rev;
      api.queue().then((q) => (player.queue = q));
    }
  }

  onMount(async () => {
    // A new window always starts from a fresh authoritative snapshot (spec 20.2).
    unlisten.push(await api.onState(apply));
    unlisten.push(await api.onDiscord((s) => (ui.rpc = s)));
    unlisten.push(await initUpdates());
    void initLocal();
    unlisten.push(await api.onLink((l) => openLink(l).then((e) => e && toast(e, "error"))));
    apply(await api.state());
    await restoreUi();
    ui.auth = await api.authState();
    ui.rpc = await api.discordStatus();
    refreshLikes();
    refreshPlaylists();
    loadSearchHistory();
    const pending = await api.pendingLink();
    if (pending) openLink(pending).then((e) => e && toast(e, "error"));
    // Interpolate between 1 Hz backend updates; only `pos` changes, so only position readouts re-render.
    timer = window.setInterval(() => {
      if (player.ps?.status === "playing" && !document.hidden) pos.ms = playhead();
    }, 250);
    // The auth state can change while the window is open (startup validation).
    setTimeout(async () => (ui.auth = await api.authState()), 2500);
  });
  // Songs mark themselves with data-prepare. Resting the pointer on one gets its link ready, so the click starts at once.
  let resting = "";
  let rest: number | undefined;
  function prepare(e: PointerEvent) {
    const id = (e.target as Element | null)?.closest?.<HTMLElement>("[data-prepare]")?.dataset.prepare ?? "";
    if (id === resting && e.type !== "pointerdown") return;
    resting = id;
    clearTimeout(rest);
    if (id) rest = window.setTimeout(() => void api.prepareTrack(id).catch(() => {}), e.type === "pointerdown" ? 0 : 70);
  }
  onDestroy(() => {
    unlisten.forEach((u) => u());
    if (timer) clearInterval(timer);
  });

  const typing = (t: EventTarget | null) => {
    const el = t as HTMLElement | null;
    return !!el && (el.tagName === "INPUT" && (el as HTMLInputElement).type !== "range" && (el as HTMLInputElement).type !== "checkbox" || el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable);
  };

  function onkeydown(e: KeyboardEvent) {
    if (e.defaultPrevented || ui.confirm || ui.menu || ui.quick || ui.settingsOpen || ui.recapOpen || sc.helpOpen
        || (e.target as Element)?.closest?.('[role="dialog"],[role="menu"],dialog')) return;
    if (e.key === "Escape" && ui.playerMenu) return; // closes itself
    if (e.key === "Escape" && ui.right && rightOverlay && !typing(e.target)) { closePanels(); return; }
    if (e.key === "Escape" && ui.fullscreen) { ui.fullscreen = false; void getCurrentWindow().setFullscreen(false); return; }
    if (e.key === "Escape" && ui.theater && !ui.menu && !ui.confirm && !typing(e.target)) { ui.theater = false; return; }
    const combo = comboOf(e);
    const act = combo ? actionFor(combo) : null;
    if (!act) return;
    const isTyping = typing(e.target);
    // While typing only the chord-style actions stay live; plain keys (and Ctrl+Arrow word jumps) are never stolen.
    if (isTyping && !["quick", "back", "help"].includes(act)) return;
    if (!isTyping && !/^(Ctrl|Alt)\+/.test(combo!) && (e.ctrlKey || e.metaKey || e.altKey)) return;
    const el = e.target as HTMLElement;
    const inList = !!el.closest?.('[data-keys="list"]');
    const onSlider = el.tagName === "INPUT"; // native range keys keep working for accessibility
    const ps = player.ps;
    switch (act) {
      case "quick": e.preventDefault(); ui.quick = true; break;
      case "back": e.preventDefault(); goBack(); break;
      case "help": e.preventDefault(); sc.helpOpen = !sc.helpOpen; break;
      case "theater": if (ps?.track || ui.theater) { e.preventDefault(); if (!ui.theater) theater.mode = "song"; ui.theater = !ui.theater; } break;
      case "focusSearch": e.preventDefault(); if (searchEl.el) searchEl.el.focus(); else ui.quick = true; break;
      case "toggle":
        if (el.tagName === "BUTTON" || el.tagName === "SUMMARY" || onSlider) return; // native activation
        e.preventDefault(); api.transport("toggle"); break;
      case "next": e.preventDefault(); api.transport("next"); break;
      case "prev": e.preventDefault(); api.transport("previous"); break;
      case "seekBack":
      case "seekFwd":
        if (onSlider || el.getAttribute("role") === "separator") return;
        e.preventDefault();
        if (ps?.track) seekTo(Math.max(0, Math.min((ps.duration_ms ?? Infinity), pos.ms + (act === "seekFwd" ? 5000 : -5000))));
        break;
      case "volUp":
      case "volDown":
        if (onSlider || inList) return; // lists use arrows for row selection
        e.preventDefault();
        if (ps) api.setVolume(Math.max(0, Math.min(100, ps.volume + (act === "volUp" ? 5 : -5))));
        break;
    }
  }

  // The queue sits at the far right, lyrics immediately to its left; each edge resizes its own panel.
  function startResize(e: PointerEvent, which: "queue" | "lyrics") {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const other = dockWidth - (which === "queue" ? ui.panelW : ui.lyricsW);
    const available = w - (ui.theater ? 0 : (rail ? 64 : 240) * fontScale) - 530 * fontScale - other;
    const move = (ev: PointerEvent) => {
      const right = window.innerWidth - ev.clientX - 8;
      if (which === "queue") ui.panelW = Math.max(300, Math.min(520, available, right));
      else ui.lyricsW = Math.max(300, Math.min(560, available, right - (ui.queueOpen ? ui.panelW : 0)));
    };
    const up = () => { el.removeEventListener("pointermove", move); el.removeEventListener("lostpointercapture", up); saveUi(); };
    el.addEventListener("pointermove", move);
    el.addEventListener("lostpointercapture", up);
  }
  // Optional dialogs load their code on first open only (and stay mounted afterwards so closing animates).
  let settingsSeen = $state(false);
  let helpSeen = $state(false);
  $effect(() => { if (ui.settingsOpen) settingsSeen = true; });
  $effect(() => { if (sc.helpOpen) helpSeen = true; });
  const updKey = $derived(bannerKey(upd.s));
  const showUpdBanner = $derived(updKey !== "" && upd.dismissed !== updKey && !ui.theater);
  const w = $derived(ui.width);
  const showRight = $derived(ui.right);
  // UI_SPEC 3.2: below 1100 px the sidebar is an icon rail and the queue is a drawer over the page.
  const rail = $derived(ui.rail || w < 1100);
  // Keep a usable main column even if both saved panels are wide.
  const compactPair = $derived(w < 660 && ui.queueOpen && ui.lyricsPanel);
  const dockWidth = $derived((ui.queueOpen ? ui.panelW : 0) + (ui.lyricsPanel ? ui.lyricsW : 0));
  const fontScale = $derived(look.scale / 100);
  const rightOverlay = $derived(w < 1100 || w - (ui.theater ? 0 : (rail ? 64 : 240) * fontScale) - dockWidth < 530 * fontScale);
  function focusDrawer(node: HTMLElement) {
    const opener = document.activeElement as HTMLElement | null;
    queueMicrotask(() => node.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll:true }));
    return { destroy() {
      queueMicrotask(() => { if (opener?.isConnected && document.activeElement === document.body) opener.focus({ preventScroll:true }); });
    }};
  }
  // Refresh data in place on screens that can retain the previous result during an outage.
  const pageKey = $derived(JSON.stringify([ui.loc.view, ui.loc.id,
    ["library", "liked", "playlist", "playlists", "stats"].includes(ui.loc.view) ? null : ui.reload]));
  $effect(() => followBook(player.ps?.track?.id));
  $effect(() => { if (ui.auth === "authenticated") void loadChannels(); else { channels.all = []; channels.ask = false; } });
  // Places move on while a book plays: look again when it stops or something else begins.
  $effect(() => { void [player.ps?.status, player.ps?.track?.id]; const t = window.setTimeout(() => void showBooks(), 500); return () => clearTimeout(t); });
  const coverUrl = $derived(player.ps?.track?.cover_url ?? null);
  $effect(() => { theme.mode; theme.fixed; updateAccent(coverUrl); });
  $effect(() => { theme.effects; applyEffects(); });
  $effect(() => { look.preset; look.hue; look.radius; applyLook(); });
</script>

<svelte:window onpointerover={prepare} onpointerdown={prepare} onkeydown={onkeydown} onresize={() => (ui.width = window.innerWidth)} onpaste={(e) => {
  const t = e.clipboardData?.getData("text") ?? "";
  if (!sc.helpOpen && !ui.confirm && !ui.menu && !ui.quick && !ui.settingsOpen && !ui.recapOpen && !typing(e.target) && /^(https?|ytmusic-client):\/\//i.test(t.trim())) openLink(t).then((m) => m && toast(m, "error"));
}} />

<div class="shell" class:in-theater={ui.theater}>
  <Backdrop cover={player.ps?.track?.cover_url ?? null} />
  {#if !ui.fullscreen}<Titlebar />{/if}
  {#if ui.auth === "invalid_or_expired"}
    <div class="banner">Your session expired. <button class="link" onclick={() => go("settings")}>Import a new one</button></div>
  {/if}
  {#if showUpdBanner}
    <div class="banner" role="status">
      {upd.s.state === "ready" ? "An update is downloaded and ready to install." : upd.s.state === "available" ? `Version ${upd.s.version} is available.` : ""}
      <button class="link" onclick={() => go("settings")}>View</button>
      <button class="link" onclick={() => (upd.dismissed = updKey)}>Dismiss</button>
    </div>
  {/if}
  <div class="main">
    <div class="pane" inert={showRight && rightOverlay}>
    <div class="left" inert={ui.theater}><Sidebar {rail} /></div>
    <main class="content" inert={ui.theater}>
      {#key pageKey}
        {#if ui.loc.view === "home"}<Home />
        {:else if ui.loc.view === "search"}<SearchView />
        {:else if ui.loc.view === "library"}<Library />
        {:else if ui.loc.view === "liked"}<Liked />
        {:else if ui.loc.view === "playlists"}<Playlists />
        {:else if ui.loc.view === "playlist"}<Playlist id={ui.loc.id!} />
        {:else if ui.loc.view === "album"}<Album id={ui.loc.id!} />
        {:else if ui.loc.view === "artist"}<Artist id={ui.loc.id!} />
        {:else if ui.loc.view === "mood"}{#await import("./lib/views/Mood.svelte") then m}<m.default id={ui.loc.id!} />{/await}
        {:else if ui.loc.view === "books"}{#await import("./lib/views/Books.svelte") then m}<m.default at={ui.loc.id} />{/await}
        {:else if ui.loc.view === "book"}{#await import("./lib/views/Book.svelte") then m}<m.default id={ui.loc.id!} />{/await}
        {:else if ui.loc.view === "local"}{#await import("./lib/views/Local.svelte") then m}<m.default />{/await}
        {:else if ui.loc.view === "stats"}{#await import("./lib/views/Stats.svelte") then m}<m.default />{/await}
        {/if}
      {/key}
    </main>
    {#if ui.theater}{#await import("./lib/Theater.svelte") then m}<m.default />{/await}{/if}
    </div>
    {#if showRight && rightOverlay}<div class="drawer-scrim" out:fade={{ duration: fxMs(140) }} role="presentation" onclick={closePanels}></div>{/if}
    {#if rightOverlay}
      {#if showRight}
        <div use:focusDrawer transition:fly={{ x: "100%", opacity: 1, duration: fxMs(240) }} class="right-drawer overlay" class:pair={ui.queueOpen && ui.lyricsPanel}>
          {#if compactPair}
            <div class="drawer-tabs" role="group" aria-label="Open panels">
              <button data-slot="raw" aria-pressed={ui.drawerTab === "queue"} onclick={() => ui.drawerTab = "queue"}>Queue</button>
              <button data-slot="raw" aria-pressed={ui.drawerTab === "lyrics"} onclick={() => ui.drawerTab = "lyrics"}>Lyrics</button>
            </div>
          {/if}
          {#if ui.lyricsPanel && (!compactPair || ui.drawerTab === "lyrics")}<LyricsPanel />{/if}
          {#if ui.queueOpen && (!compactPair || ui.drawerTab === "queue")}<NowPanel />{/if}
        </div>
      {/if}
    {:else}
      {#if ui.lyricsPanel}<div class="rightp">
        <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
        <div class="grab" role="separator" aria-orientation="vertical" aria-label="Resize lyrics panel" aria-valuenow={ui.lyricsW} aria-valuemin="300" aria-valuemax="560" tabindex="0" onpointerdown={(e) => startResize(e, "lyrics")} onkeydown={(e) => { if (e.key === "ArrowLeft" || e.key === "ArrowRight") { e.preventDefault(); e.stopPropagation(); ui.lyricsW = Math.max(300, Math.min(560, ui.lyricsW + (e.key === "ArrowLeft" ? 20 : -20))); saveUi(); } }}></div>
        <LyricsPanel />
      </div>{/if}
      {#if ui.queueOpen}<div class="rightp">
        <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
        <div class="grab" role="separator" aria-orientation="vertical" aria-label="Resize queue panel" aria-valuenow={ui.panelW} aria-valuemin="300" aria-valuemax="520" tabindex="0" onpointerdown={(e) => startResize(e, "queue")} onkeydown={(e) => { if (e.key === "ArrowLeft" || e.key === "ArrowRight") { e.preventDefault(); e.stopPropagation(); ui.panelW = Math.max(300, Math.min(520, ui.panelW + (e.key === "ArrowLeft" ? 20 : -20))); saveUi(); } }}></div>
        <NowPanel />
      </div>{/if}
    {/if}
  </div>
  <ControlBar />
</div>
<Overlays />
{#if channels.ask}{#await import("./lib/ChannelAsk.svelte") then m}<m.default />{/await}{/if}
{#if settingsSeen}{#await import("./lib/SettingsModal.svelte") then m}<m.default />{/await}{/if}
{#if ui.quick}{#await import("./lib/QuickSearch.svelte") then m}<m.default />{/await}{/if}
{#if ui.recapOpen}{#await import("./lib/RecapModal.svelte") then m}<m.default />{/await}{/if}
{#if sc.helpOpen || helpSeen}{#await import("./lib/ShortcutsHelp.svelte") then m}<m.default />{/await}{/if}
