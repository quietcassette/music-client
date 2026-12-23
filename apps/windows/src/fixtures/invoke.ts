// Fixture-mode replacement for `@tauri-apps/api/core` (see vite.config.ts). Data commands answer from synthetic fixtures;
// everything else (playback, settings, window, tray) goes to the real Rust backend.
import { invoke as real } from "@tauri-apps/api/core";
import * as d from "./data";
export { Channel, transformCallback, convertFileSrc } from "@tauri-apps/api/core";

type Args = Record<string, unknown> | undefined;
const fake: Record<string, (a: any) => unknown> = {
  auth_state: () => "authenticated",
  home_recommendations: () => d.recs(),
  home_feed: () => [],
  home_recent: () => d.recent(),
  on_repeat_tracks: () => d.tracks(5000, 30),
  library_albums: () => d.albums,
  local_status: () => ({ scanning: false, done: 0, songs: 0, albums: 0, roots: [], missing: [] }),
  local_lists: () => [],
  library_liked: () => d.liked(),
  library_playlists: () => d.playlists,
  library_playlist: (a) => d.playlistEntries(a.id),
  liked_ids: () => d.liked().map((t) => t.id),
  saved_artists_list: () => d.artists.slice(0, 160),
  album_view: (a) => d.albumView(a.id),
  artist_view: (a) => d.artistView(a.id),
  artist_is_saved: () => true,
  artist_set_saved: () => null,
  set_liked: () => null,
  set_album_saved: () => null,
  playlist_prepare: () => null,
  playlist_description: () => "Synthetic playlist description used for layout in fixture builds.",
  search_local: (a) => d.searchResults(String(a.query)),
  search_remote: (a) => d.searchResults(String(a.query)),
  search_suggest: (a) => ["synthetic", "synthetic mix", "synthetic live", String(a.query)].slice(0, 4),
  search_commit: () => null,
  search_history: () => ["midnight rivers", "golden echoes", "paper hearts"],
  mood_list: () => d.moods,
  mood_page: (a) => d.moodPage(String(a.id)),
  stats_query: () => d.stats(),
  track_lyrics: () => d.lyrics(),
  track_lyrics_timed: () => d.timedLyrics(),
  art_palette: () => "#7a1f3d",
};
export async function invoke<T = unknown>(cmd: string, args?: Args, opts?: unknown): Promise<T> {
  const f = fake[cmd];
  if (f) return (await Promise.resolve(f(args ?? {}))) as T;
  const r = await (real as any)(cmd, args, opts);
  if (cmd === "player_state" && r?.track) r.track = d.nowPlaying(r.track);
  return r as T;
}
