// Lyrics of the playing song, shared by every place that shows them (side panel, Theater, video captions, mini player), so they
// are looked up once and all highlight the same line. Timed lyrics come from LRCLIB; when no entry matches this recording the
// plain text is shown as plain. No timing is ever made up.
import { isLocal } from "./local.svelte";
import { api, type TimedLyrics, type TrackLyrics } from "../api";
import { player } from "./state.svelte";
import { lyricsPrefs } from "./state.svelte";
import { playhead, seekSong, seekTo, songTime } from "./clock.svelte";

type S = { kind: "idle" } | { kind: "loading" } | { kind: "timed"; v: TimedLyrics } | { kind: "plain"; v: TrackLyrics } | { kind: "none" } | { kind: "error"; msg: string };
export const lyrics = $state({ s: { kind: "idle" } as S, /** Index of the line being sung; -1 before the first. */ active: -1 });

let key = "";
/** The loaded lines are timed for the video that is playing, not for the song. */
let onVideo = false;
let run = 0;
const LEAD_MS = 150; // a line lights as it starts, not after

export function activeLine(lines: { ms: number }[], ms: number): number {
  let lo = 0, hi = lines.length - 1, r = -1;
  while (lo <= hi) { const m = (lo + hi) >> 1; if (lines[m].ms <= ms) { r = m; lo = m + 1; } else hi = m - 1; }
  return r;
}
function follow() {
  if (lyrics.s.kind !== "timed") return;
  // Lyrics found by the video's own length are already on its timeline.
  const now = playhead(), i = activeLine(lyrics.s.v.lines, (onVideo ? now : songTime(now) ?? now) + LEAD_MS);
  if (i !== lyrics.active) lyrics.active = i;
}

async function load(force = false) {
  const ps = player.ps, t = ps?.track;
  if (!t) { key = ""; run++; lyrics.s = { kind: "idle" }; lyrics.active = -1; return; }
  if (!lyricsPrefs.loaded) {
    try { lyricsPrefs.lrclib = (await api.settings()).lrclib_enabled; } catch { /* keep the default */ }
    lyricsPrefs.loaded = true;
    return load(force);
  }
  // Timing is matched by length. Songs from search carry none, so use the file's once it is known.
  // A video that could not be lined up with the song needs lyrics timed for its own length, or none.
  const v = ps.version, unmatched = !!v && !v.map.length;
  const own = unmatched ? ps.duration_ms : t.duration_s ? t.duration_s * 1000 : v ? v.song_ms : ps.duration_ms;
  const len = own ? Math.round(own / 1000) : null;
  const k = `${t.id}|${lyricsPrefs.lrclib}|${len}|${unmatched}`;
  if (k === key && !force) return;
  const same = key.startsWith(t.id + "|") && !force;
  key = k;
  const my = ++run;
  if (!same) { lyrics.s = { kind: "loading" }; lyrics.active = -1; }
  if (lyricsPrefs.lrclib && len === null && ["resolving", "loading", "buffering", "recovering"].includes(ps.status)) { key = ""; return; }
  try {
    const timed = lyricsPrefs.lrclib || isLocal(t.id) ? await api.trackLyricsTimed(t.id, t.title, t.artist_name, t.album_title, len).catch(() => null) : null;
    if (my !== run) return;
    const plain = timed ? null : await api.trackLyrics(t.id);
    if (my !== run) return;
    onVideo = unmatched;
    lyrics.s = timed ? { kind: "timed", v: timed } : plain ? { kind: "plain", v: plain } : { kind: "none" };
    lyrics.active = -1;
    follow();
  } catch (e) {
    if (my === run) lyrics.s = { kind: "error", msg: String(e) };
  }
}
export const retryLyrics = () => load(true);

let users = 0;
let timer: number | undefined;
/** Jump to a line. */
export const goToLine = (ms: number) => (onVideo ? seekTo(ms) : seekSong(ms));

/** Call while a component that shows lyrics is being created. Nothing is looked up or ticking when none is on screen. */
export function useLyrics() {
  $effect(() => {
    const ps = player.ps;
    void [ps?.track?.id, ps?.track?.duration_s, ps?.duration_ms, ps?.status, ps?.version?.video_id, lyricsPrefs.lrclib];
    void load();
  });
  $effect(() => {
    if (++users === 1) timer = window.setInterval(() => { if (!document.hidden) follow(); }, 80);
    return () => { if (--users === 0) clearInterval(timer); };
  });
}
