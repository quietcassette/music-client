// Fixture-only navigation hook for the CDP driver (docs/v0.3.0-bench). Not bundled in production.
import { go, ui, libView } from "../lib/state.svelte";
(window as any).__fx = {
  go: (v: string, id?: string) => { ui.theater = false; ui.settingsOpen = false; go(v as any, id); },
  library: (tab: string) => { libView.tab = tab as any; go("library"); },
  panels: (queue: boolean, lyrics: boolean) => { ui.queueOpen = queue; ui.lyricsOpen = lyrics; },
  theater: (on: boolean) => { ui.theater = on; },
  settings: (on: boolean) => { ui.settingsOpen = on; },
  loc: () => ui.loc,
};
