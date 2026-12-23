// Minimal shared UI state (spec 21.4). The backend owns playback; this is presentation only.
// Playback position lives in its own object so only the controls that show it re-render.

import { SvelteSet } from "svelte/reactivity";
import { restoreTheme, themeSnapshot } from "./theme.svelte";
import { sc, restoreShortcuts } from "./shortcuts.svelte";
import { isLocal } from "./local.svelte";
import { api, type Entity, type PlayerState, type Playlist, type QueueItem, type SearchResults, type Track } from "../api";

export type View = "home" | "search" | "library" | "stats" | "liked" | "playlists" | "playlist" | "album" | "artist" | "mood" | "local" | "books" | "book" | "settings";
export interface Loc { view: View; id?: string }

export const ui = $state({
  loc: { view: "home" } as Loc,
  left: true,
  rail: false,
  drawerTab: "queue" as "queue" | "lyrics",
  queueOpen: false,
  lyricsOpen: false,
  panelW: 360,
  lyricsW: 400,
  /** Theater shows lyrics itself, so the side panel waits until it closes. */
  get lyricsPanel() { return this.lyricsOpen && !this.theater; },
  get right() { return this.queueOpen || this.lyricsPanel; },
  theater: false,
  fullscreen: false,
  /** The control bar is hidden only over a full-screen Theater while nothing moves. */
  barShown: true,
  playerMenu: false,
  seeking: false,
  /** Counts requests to pick another video. */
  rechoose: 0,
  quick: false,
  settingsOpen: false,
  recapOpen: false,
  recapYear: new Date().getFullYear(),
  reload: 0,
  settingsTab: "general",
  width: typeof window === "undefined" ? 1100 : window.innerWidth,
  auth: "",
  rpc: "disabled",
  confirm: null as null | { title: string; body: string; action: string; run: () => void },
  menu: null as null | { x: number; y: number; items: MenuItem[] },
  toasts: [] as { id: number; text: string; kind: "info" | "error" }[],
});

export interface MenuItem { label: string; run?: () => void; sub?: MenuItem[]; disabled?: boolean; sep?: boolean }

export const player = $state({ ps: null as PlayerState | null, queue: [] as QueueItem[] });
export const pos = $state({ ms: 0 });
export const likes = new SvelteSet<string>();
export const lib = $state({ playlists: [] as Playlist[] });
// Library page state survives navigation (spec 6.1: keep last used tab/filter).
export const libView = $state({ tab: "all" as "all" | "playlists" | "albums" | "artists" | "liked", filter: "" });
export const searchEl = { el: null as HTMLInputElement | null };

// ---- navigation (restored on every window creation, spec 20.2) -----------------------------

const back = $state<Loc[]>([]);
const fwd = $state<Loc[]>([]);

/** Names of mood/genre buttons, so the mood page can show a title for an id. */
export const moodNames: Record<string, string> = {};

/** Open a playlist that may not be in the library (search or mood result): cache a row first so it can load. */
export const publicPlaylists: Record<string, import("../api").Playlist> = {};
export async function openPlaylist(p: import("../api").Playlist) {
  publicPlaylists[p.id] = p;
  try { await api.playlistPrepare(p); } catch { /* the page shows its own error */ }
  go("playlist", p.id);
}

export async function playPlaylistMeta(p: import("../api").Playlist) {
  try { await api.playlistPrepare(p); } catch { /* playEntity reports */ }
  return playEntity("playlist", p.id);
}

export function go(view: View, id?: string, push = true) {
  if (view === "settings") { ui.settingsOpen = true; return; } // Settings is a modal over the current page
  if (push) {
    back.push({ ...ui.loc });
    fwd.length = 0;
    if (back.length > 50) back.shift();
  }
  ui.loc = { view, id };
  saveUi();
}
export function goBack() {
  const p = back.pop();
  if (p) { fwd.push({ ...ui.loc }); ui.loc = p; saveUi(); }
}
export function goForward() {
  const n = fwd.pop();
  if (n) { back.push({ ...ui.loc }); ui.loc = n; saveUi(); }
}
export const canBack = () => back.length > 0;
export const canFwd = () => fwd.length > 0;

// Home Shortcuts: items the user pinned. Stored in the UI state JSON (no schema change); nothing is invented.
export interface Pin { kind: "playlist" | "album" | "artist"; id: string; title: string; sub: string; img: string | null }
export const pins = $state<Pin[]>([]);
export const isPinned = (kind: string, id: string) => pins.some((p) => p.kind === kind && p.id === id);
export function togglePin(p: Pin) {
  const i = pins.findIndex((x) => x.kind === p.kind && x.id === p.id);
  if (i >= 0) pins.splice(i, 1); else pins.push(p);
  saveUi();
}

/** Queue and lyrics panels open independently, including side-by-side when wide or switched in narrow drawers. */
export function togglePanel(which: "queue" | "lyrics") {
  const k = which === "queue" ? "queueOpen" : "lyricsOpen";
  ui[k] = !ui[k];
  if (ui[k]) ui.drawerTab = which;
  saveUi();
}
export function closePanels() { ui.queueOpen = false; ui.lyricsOpen = false; saveUi(); }

/** Lyrics preferences shared by every lyrics view (panel + Theater). */
export const lyricsPrefs = $state({ lrclib: true, loaded: false, size: (typeof localStorage !== "undefined" ? Number(localStorage.getItem("lyr.size")) : 1) || 1 });
export function setLyricsSize(n: number) { lyricsPrefs.size = n; try { localStorage.setItem("lyr.size", String(n)); } catch { /* ignore */ } }

export function saveUi() {
  api.uiSet(JSON.stringify({ loc: ui.loc, left: ui.left, rail: ui.rail, queueOpen: ui.queueOpen, lyricsOpen: ui.lyricsOpen, panelW: ui.panelW, lyricsW: ui.lyricsW, query: search.query, pins: $state.snapshot(pins), shortcuts: $state.snapshot(sc.over), theme: themeSnapshot() })).catch(() => {});
}

export async function restoreUi() {
  try {
    const raw = await api.uiGet();
    if (!raw) return;
    const u = JSON.parse(raw);
    if (u.loc?.view && u.loc.view !== "settings") ui.loc = u.loc;
    if (typeof u.left === "boolean") ui.left = u.left;
    if (typeof u.queueOpen === "boolean") ui.queueOpen = u.queueOpen;
    if (typeof u.lyricsOpen === "boolean") ui.lyricsOpen = u.lyricsOpen;
    if (u.right === true && u.queueOpen === undefined) { ui.queueOpen = u.panel !== "lyrics"; ui.lyricsOpen = u.panel === "lyrics"; } // older saved layout
    if (typeof u.lyricsW === "number") ui.lyricsW = Math.max(300, Math.min(560, u.lyricsW));
    if (typeof u.panelW === "number") ui.panelW = Math.max(300, Math.min(520, u.panelW));
    if (typeof u.rail === "boolean") ui.rail = u.rail;
    if (Array.isArray(u.pins)) {
      pins.splice(0, pins.length, ...u.pins.filter((p: Pin) => p && ["playlist", "album", "artist"].includes(p.kind) && typeof p.id === "string" && typeof p.title === "string").slice(0, 12).map((p: Pin) => ({ kind: p.kind, id: p.id, title: p.title, sub: String(p.sub ?? ""), img: typeof p.img === "string" ? p.img : null })));
    }
    restoreShortcuts(u.shortcuts);
    restoreTheme(u.theme);
    if (typeof u.query === "string") search.query = u.query;
  } catch {}
}

// ---- toasts: non-blocking, never repeated for the same text within 5 s ---------------------

const recent = new Map<string, number>();
export function toast(text: string, kind: "info" | "error" = "info") {
  const now = Date.now();
  if ((recent.get(text) ?? 0) > now - 5000) return;
  recent.set(text, now);
  const id = now + Math.random();
  ui.toasts.push({ id, text, kind });
  if (ui.toasts.length > 4) ui.toasts.shift();
  setTimeout(() => { ui.toasts = ui.toasts.filter((t) => t.id !== id); }, kind === "error" ? 7000 : 3500);
}
export function fail(e: unknown) {
  toast(String(e).replace(/^Error:\s*/, ""), "error");
}

// ---- likes (optimistic, rolled back on failure) --------------------------------------------

export async function refreshLikes() {
  try {
    const ids = await api.likedIds();
    likes.clear();
    ids.forEach((i) => likes.add(i));
  } catch {}
}

export async function toggleLike(t: Track) {
  if (ui.auth !== "authenticated" && !isLocal(t.id)) return toast("Import your session in Settings to like songs.");
  const want = !likes.has(t.id);
  if (want) likes.add(t.id); else likes.delete(t.id);
  try {
    await api.setLiked(t, want);
  } catch (e) {
    if (want) likes.delete(t.id); else likes.add(t.id);
    fail(e);
  }
}

export async function refreshPlaylists() {
  try { lib.playlists = await api.playlists(); } catch {}
}
api.onLibraryUpdated((k) => { if (k === "playlists") refreshPlaylists(); if (k === "liked") refreshLikes(); });

// ---- playback helpers ----------------------------------------------------------------------

export function playList(tracks: Track[], start: number, ctx: string, shuffle = false) {
  if (!tracks.length) return;
  if (shuffle) api.setShuffle(true);
  api.playTracks(tracks, start, ctx);
}

/** Play an album / playlist / artist's songs from its real track list (no navigation side effect). */
export async function playEntity(kind: "album" | "playlist" | "artist", id: string, shuffle = false) {
  try {
    let tracks: Track[] = [];
    if (kind === "album") tracks = (await api.albumView(id)).tracks;
    else if (kind === "artist") tracks = (await api.artistView(id)).tracks;
    else tracks = (await api.playlist(id)).map((e) => e.track);
    if (!tracks.length) return toast("Nothing playable here.");
    playList(tracks, 0, `${kind}:${id}`, shuffle);
  } catch (e) {
    fail(e);
  }
}

export async function copyLink(kind: string, id: string) {
  try {
    const link = await api.linkPublic(kind, id);
    await navigator.clipboard.writeText(link);
    toast("Link copied");
  } catch (e) {
    fail(e);
  }
}

/** Open a pasted / launched YouTube or YouTube Music link (spec 17). Returns an error text or "". */
export async function openLink(text: string): Promise<string> {
  let e: Entity;
  try {
    e = await api.linkParse(text);
  } catch (err) {
    return String(err);
  }
  if (e.kind === "track") {
    // Resolve real title/artist/album/artwork first; if the lookup fails (offline, removed track) still
    // try to play by id with a neutral title so stream resolution can report the real error.
    let t: Track;
    try {
      t = await api.trackMeta(e.id);
    } catch {
      t = { id: e.id, title: "YouTube Music track", duration_s: null, artist_name: "", artist_id: null, album_id: null, album_title: null, cover_url: null };
    }
    api.playSingle(t);
    toast("Playing linked track");
  } else {
    go(e.kind, e.id);
  }
  return "";
}

// ---- search: local first, remote debounced in the core (spec 16.1) -------------------------

export const search = $state({
  query: "",
  results: null as SearchResults | null,
  remotePending: false,
  error: "",
  suggestions: [] as string[],
  history: [] as string[],
  focused: false,
  linkError: "",
  filter: "all" as "all" | "songs" | "albums" | "artists" | "playlists" | "local",
});

let seq = 0;
/** Shared monotonic search ticket so the Ctrl+K overlay and the Search page never accept each other's stale results. */
export function newTicket() { return ++seq; }

export const isMusicLink = (text: string) => /^(https?|ytmusic-client):\/\//i.test(text.trim());

export function onQueryInput(q: string) {
  search.query = q;
  search.suggestions = [];
  search.error = "";
  search.linkError = "";
  const t = q.trim();
  if (!t) {
    search.results = null;
    search.suggestions = [];
    search.remotePending = false;
    seq++;
    return;
  }
  if (isMusicLink(t)) {
    const linkTicket = ++seq;
    search.remotePending = false;
    // A pasted link: validate and open it instead of searching for the text.
    openLink(t).then((err) => {
      if (seq !== linkTicket) return;
      if (err) search.linkError = err;
      else { search.query = ""; search.results = null; }
    });
    return;
  }
  if (ui.loc.view !== "search") go("search");
  const my = ++seq;
  api.searchLocal(t, my).then((r) => { if (my === seq) search.results = r; }).catch(() => {});
  search.remotePending = true;
  api.searchRemote(t, my)
    .then((r) => { if (my === seq && r) { search.results = r; } })
    .catch((e) => { if (my === seq) search.error = String(e); })
    .finally(() => { if (my === seq) search.remotePending = false; });
  api.suggest(t, my).then((s) => { if (my === seq) search.suggestions = s.slice(0, 6); }).catch(() => {});
}

export async function commitSearch() {
  const t = search.query.trim();
  if (!t || isMusicLink(t)) return;
  search.suggestions = [];
  try {
    await api.searchCommit(t);
    search.history = await api.searchHistory();
  } catch { toast("Couldn’t save this search.", "error"); }
}

export async function loadSearchHistory() {
  try { search.history = await api.searchHistory(); } catch {}
}

/** Session cache of artist avatar URLs (looked up via the artist page), shared by Search and Home. */
export const avatarCache: Record<string, string | null> = {};
