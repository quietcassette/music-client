// The playback clock as the page sees it. The backend reports the position about once a second; everything that has to move
// with the music in between (seek bars, synced lyrics) reads `playhead()`.
import { api, type PlayerState } from "../api";
import { player, pos } from "./state.svelte";
import { fx, loadFx } from "./fx.svelte";
import { books } from "./books.svelte";

let base = 0;
let at = 0;

/** Take a position report from the backend. */
export function syncClock(s: PlayerState) {
  player.ps = s;
  pos.ms = base = s.position_ms;
  at = performance.now();
  if (!fx.loaded && !asked) { asked = true; void loadFx(); } // the position runs at the chosen playback speed
}
let asked = false;

/** Where the song is right now, in ms. */
export function playhead(): number {
  const ps = player.ps;
  if (!ps) return 0;
  const moved = ps.status === "playing" ? (performance.now() - at) * ((ps.track?.id.startsWith("book:") ? books.speed : fx.v.speed) || 1) : 0;
  return Math.min(ps.duration_ms ?? Infinity, base + moved);
}

/** The same moment on the song's own timeline, which lyrics are written for. null = a video whose timing could not be matched. */
export function songTime(ms: number): number | null {
  const v = player.ps?.version;
  if (!v) return ms;
  if (!v.map.length) return null;
  let i = 0;
  while (i + 1 < v.map.length && v.map[i + 1].video_ms <= ms) i++;
  // In a scene the video adds, the song waits at the place where it goes on.
  return Math.min(ms + v.map[i].song_ms - v.map[i].video_ms, v.map[i + 1]?.song_ms ?? Infinity);
}

/** Jump to a moment of the song, wherever that is in what is playing. */
export function seekSong(ms: number) {
  const m = player.ps?.version?.map;
  if (!m?.length) return seekTo(ms);
  let i = 0;
  while (i + 1 < m.length && m[i + 1].song_ms <= ms) i++;
  seekTo(Math.max(0, ms + m[i].video_ms - m[i].song_ms));
}

/** Seek, and show the new position at once instead of waiting for the next report. */
export function seekTo(ms: number) {
  api.seek(ms);
  pos.ms = base = ms;
  at = performance.now();
}
