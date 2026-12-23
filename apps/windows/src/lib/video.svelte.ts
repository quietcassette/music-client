// Music video session as the page sees it. The backend owns the picture and its lifetime; this only mirrors its status and
// decides when the page may leave a hole for it (the picture is a native window under the WebView, see src-tauri/src/video.rs).
import { api, type AltVideo, type Part, type Track, type VideoStatus } from "../api";
import { player } from "./state.svelte";

export const video = $state({
  status: { phase: "closed" } as VideoStatus,
  /** Vetted versions to choose from when the provider links none. null = not looked up. */
  alts: null as AltVideo[] | null,
  busy: false,
  error: "",
  quality: "auto",
  /** The page is currently leaving a hole. */
  shown: false,
  /** The part of the picture inside baked-in bars, right now. */
  part: null as Part | null,
  /** Width by height of the widest picture in this video, without baked-in bars. */
  widest: 16 / 9,
  /** Where the picture sits inside Theater, in CSS px. */
  frame: null as null | { x: number; y: number; w: number; h: number },
});
api.onVideo((s) => (video.status = s));

let run = 0;
let owner: string | null = null;
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The window area the picture may use, in physical pixels. */
export type Rect = () => [number, number, number, number];

async function open(mine: number, trackId: string, videoId: string, rect: Rect, accepted: boolean) {
  // Right after a song change the backend has no loaded file yet and refuses; the song starts within a few seconds.
  for (let i = 0; mine === run; i++) {
    try {
      const s = await api.videoOpen(trackId, videoId, video.quality, rect(), accepted);
      if (mine !== run) return;
      video.status = s;
      if (s.phase === "error") video.error = s.message ?? "This video could not be shown.";
      return;
    } catch (e) {
      if (mine !== run) return;
      if (i >= 30 || !String(e).includes("not ready")) { video.error = "This video could not be shown."; return; }
      await wait(400);
    }
  }
}

/** Songs carry square album art, also in search results, which name no album. Their own "video" is just that still image. */
const isVideoItem = (t: Track) => !t.album_id && !/googleusercontent\.com|ggpht\.com/.test(t.cover_url ?? "");

/** Search results have no length, and versions are matched by length: use the player's once the song has loaded. */
async function withLength(t: Track, mine: number): Promise<Track> {
  for (let i = 0; !t.duration_s && i < 20 && mine === run; i++) {
    const ms = player.ps?.track?.id === t.id ? player.ps.duration_ms : 0;
    if (ms) return { ...t, duration_s: Math.round(ms / 1000) };
    await wait(250);
  }
  return t;
}

/**
 * Show the video of `track`. `search` also looks for other versions when the provider links none. That lookup is rate limited,
 * so it only runs when the listener asked for it, never because the next song started.
 */
export async function startVideo(track: Track, rect: Rect, search: boolean) {
  const mine = ++run;
  owner = track.id;
  video.alts = null; video.error = ""; video.busy = true;
  // The video already playing (the song started over), or the one the listener picked for this song before.
  const again = (player.ps?.track?.id === track.id && player.ps.version?.video_id) || picks()[track.id];
  if (again) {
    await open(mine, track.id, again, rect, true);
    if (mine === run) video.busy = false;
    return;
  }
  try {
    // A video item shows itself. A song needs the provider's own link to its video.
    let id = isVideoItem(track) ? track.id : null;
    if (!id) {
      const p = await api.videoProbe(track, false);
      if (mine !== run) return;
      id = p.linked?.video_id ?? null;
    }
    if (id) await open(mine, track.id, id, rect, false);
    else if (search) {
      const p = await api.videoProbe(await withLength(track, mine), true);
      if (mine === run) video.alts = p.alternatives;
    }
  } catch { if (mine === run) video.error = "Couldn’t look up this video."; }
  if (mine === run) video.busy = false;
}

/** The listener picked one of the listed versions, which is the explicit OK the backend asks for. */
export async function pickVideo(trackId: string, videoId: string, rect: Rect) {
  const mine = ++run;
  video.error = ""; video.busy = true;
  await open(mine, trackId, videoId, rect, true);
  if (mine !== run) return;
  video.busy = false;
  if (!video.error) savePick(trackId, videoId);
}

// Chosen videos by song, so a song asks once.
const picks = (): Record<string, string> => { try { return JSON.parse(localStorage.getItem("video.picks") ?? "{}"); } catch { return {}; } };
function savePick(trackId: string, videoId: string | null) {
  const p = picks();
  delete p[trackId];
  if (videoId) p[trackId] = videoId;
  try { localStorage.setItem("video.picks", JSON.stringify(Object.fromEntries(Object.entries(p).slice(-300)))); } catch { /* not remembered */ }
}
/** Forget the choice and show the list again. */
export function chooseAgain(track: Track, rect: Rect) {
  savePick(track.id, null);
  const mine = ++run;
  video.status = { phase: "closed" } as VideoStatus;
  video.error = ""; video.busy = true; video.alts = null;
  void api.videoClose().catch(() => {}).then(async () => {
    try { const p = await api.videoProbe(await withLength(track, mine), true); if (mine === run) video.alts = p.alternatives; }
    catch { if (mine === run) video.error = "Couldn’t look up this video."; }
    if (mine === run) video.busy = false;
  });
}

export function stopVideo() {
  run++;
  owner = null;
  video.busy = false; video.alts = null; video.error = "";
  video.status = { phase: "closed" } as VideoStatus;
  api.videoClose().catch(() => {});
}
export const videoOwner = () => owner;

export async function setQuality(q: string) {
  video.quality = q;
  if (video.status.phase === "playing") try { video.status = await api.videoQuality(q); } catch { /* the backend keeps the current picture */ }
}
