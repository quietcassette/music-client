// Customizable in-app keyboard shortcuts (Phase 6). Window-level only: no global OS hooks. One binding per action;
// only overrides are persisted (ui.state "shortcuts"), so new defaults reach existing users.

export interface Action { id: string; label: string; group: "Playback" | "Navigation"; def: string }
export const ACTIONS: Action[] = [
  { id: "toggle", label: "Play / pause", group: "Playback", def: "Space" },
  { id: "next", label: "Next track", group: "Playback", def: "Ctrl+ArrowRight" },
  { id: "prev", label: "Previous track", group: "Playback", def: "Ctrl+ArrowLeft" },
  { id: "seekBack", label: "Seek back 5 s", group: "Playback", def: "ArrowLeft" },
  { id: "seekFwd", label: "Seek forward 5 s", group: "Playback", def: "ArrowRight" },
  { id: "volUp", label: "Volume up", group: "Playback", def: "ArrowUp" },
  { id: "volDown", label: "Volume down", group: "Playback", def: "ArrowDown" },
  { id: "theater", label: "Theater", group: "Navigation", def: "T" },
  { id: "quick", label: "Search or paste a link", group: "Navigation", def: "Ctrl+K" },
  { id: "focusSearch", label: "Focus search", group: "Navigation", def: "/" },
  { id: "back", label: "Back", group: "Navigation", def: "Alt+ArrowLeft" },
  { id: "help", label: "Show shortcuts", group: "Navigation", def: "?" },
];
/** Always works in addition to the configurable binding. */
export const HELP_ALIAS = "Ctrl+/";
export const RESERVED = new Set(["Escape", "Tab", "Enter", "Shift", "Ctrl", "Alt", "Meta"]);

export const sc = $state({ over: {} as Record<string, string>, helpOpen: false, recording: "" });

export const bindingOf = (id: string) => sc.over[id] ?? ACTIONS.find((a) => a.id === id)!.def;
export const isCustom = (id: string) => id in sc.over;

/** Normalised combo for a key event, e.g. "Ctrl+K", "Space", "?", "Alt+ArrowLeft". Null for a bare modifier. */
export function comboOf(e: KeyboardEvent): string | null {
  let k = e.key;
  if (k === "Control" || k === "Shift" || k === "Alt" || k === "Meta") return null;
  if (k === " ") k = "Space";
  const single = k.length === 1;
  if (single) k = k.toUpperCase();
  const mods = [(e.ctrlKey || e.metaKey) && "Ctrl", e.altKey && "Alt", e.shiftKey && !single && "Shift"].filter(Boolean) as string[];
  return [...mods, k].join("+");
}
export function actionFor(combo: string): string | null {
  for (const a of ACTIONS) if (bindingOf(a.id) === combo) return a.id;
  return combo === HELP_ALIAS ? "help" : null;
}
/** The action that already uses `combo` (other than `except`), or null. */
export function conflict(combo: string, except: string): Action | null {
  const hit = ACTIONS.find((a) => a.id !== except && bindingOf(a.id) === combo);
  return hit ?? (combo === HELP_ALIAS && except !== "help" ? ACTIONS.find((a) => a.id === "help")! : null);
}
/** Returns an error message, or "" when the binding was set. */
export function setBinding(id: string, combo: string): string {
  const last = combo.split("+").pop()!;
  if (RESERVED.has(last)) return `${last} is reserved.`;
  const c = conflict(combo, id);
  if (c) return `Already used by "${c.label}".`;
  const a = ACTIONS.find((x) => x.id === id)!;
  if (combo === a.def) delete sc.over[id]; else sc.over[id] = combo;
  return "";
}
export function resetBinding(id: string) { return setBinding(id, ACTIONS.find((a) => a.id === id)!.def); }
export function resetAll() { for (const k of Object.keys(sc.over)) delete sc.over[k]; }
export function restoreShortcuts(raw: unknown) {
  if (!raw || typeof raw !== "object") return;
  for (const [id, v] of Object.entries(raw as Record<string, unknown>)) {
    if (typeof v === "string" && v.length < 40 && ACTIONS.some((a) => a.id === id)) sc.over[id] = v;
  }
  // A stored set that now collides (hand-edited file) is dropped rather than left ambiguous.
  const seen = new Set<string>();
  for (const a of ACTIONS) { const b = bindingOf(a.id); if (seen.has(b)) delete sc.over[a.id]; seen.add(b); }
}
export const pretty = (combo: string) => combo.replace("Arrow", "");