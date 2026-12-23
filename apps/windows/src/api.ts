import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface AudioFx { eq_enabled: boolean; eq_preset: string; eq_gains: number[]; normalize: boolean; speed: number; pitch: number; gapless: boolean; device: string }
export interface FxReport { eq: boolean; normalize: boolean; pitch: boolean; problems: string[] }
export interface AudioDevice { name: string; description: string }
export interface Track {
  id: string;
  title: string;
  duration_s: number | null;
  artist_name: string;
  artist_id: string | null;
  album_id: string | null;
  album_title: string | null;
  cover_url: string | null;
}
export interface Album { id: string; playlist_id: string | null; title: string; artist_name: string; artist_id: string | null; year: number | null; cover_url: string | null }
export interface Artist { id: string; name: string; avatar_url: string | null }
export interface Playlist { id: string; title: string; thumbnail_url: string | null; track_count: number | null; owned: boolean }
/** One of the channels of the account; `id` is empty for its first one. */
export interface Channel { id: string; name: string; handle: string; photo: string | null; chosen: boolean }
export interface BooksStatus { link: "none" | "connected" | "away" | "expired"; server: string; user: string; books: number }
export interface Book { id: string; title: string; author: string; narrator: string; series: string; authors: string[]; narrators: string[]; in_series: { name: string; number: number | null }[]; duration_ms: number; size: number; added: number; cover_url: string; at_ms: number; finished: boolean; heard: number; kept: boolean; loading: number | null }
export interface BookChapter { title: string; start_ms: number; end_ms: number }
/** `files`: where each of the book's files begins. */
export interface BookView { book: Book; about: string; chapters: BookChapter[]; files: number[] }
export interface BookSleep { until: number | null; place: [string, number] | null }
export interface HistoryEntry { track: Track; played_label: string | null }
export interface AlbumView { album: Album; tracks: Track[]; saved: boolean }
export interface ArtistView { artist: Artist; tracks: Track[]; albums: Album[]; playlists: Playlist[] }
export type Entity = { kind: "track" | "album" | "playlist" | "artist"; id: string };
export interface Settings {
  quality: string; history_sync: boolean; stats_enabled: boolean; similar_enabled: boolean; lrclib_enabled: boolean; discord_enabled: boolean; discord_app_id: string; discord_builtin: boolean; discord_status: string; token_endpoint: string;
}
export interface TopSongStat { track: Track; plays: number; secs: number; skips: number }
export interface TopArtistStat { id: string | null; name: string; thumbnail: string | null; plays: number; secs: number }
export interface TopAlbumStat { id: string | null; title: string; artistName: string; artistId: string | null; thumbnail: string | null; plays: number; secs: number }
export interface FirstSongStat { track: Track; at: number }
export interface StatsSummary {
  secs: number; prevSecs: number | null; plays: number; skips: number; songs: number; newSongs: number;
  artists: number; albums: number; days: [string, number][]; hours: number[];
  topSongs: TopSongStat[]; topArtists: TopArtistStat[]; topAlbums: TopAlbumStat[];
  firstSong: FirstSongStat | null; firstAt: number | null; priorHistoryCount: number;
  availableYears: number[]; streak: number; bestStreak: number;
}
export interface StatsExportResult { path: string; count: number; bytes: number }
export type UpdateStage = "check" | "download" | "verify" | "install";
export type UpdateClass = "network" | "auth" | "rate_limited" | "no_usable_update" | "no_release" | "size" | "host" | "hash" | "disk" | "install";
export type UpdateState =
  | { state: "idle" }
  | { state: "checking" }
  | { state: "up_to_date"; checked_at: number }
  | { state: "available"; version: string; notes: string; size: number; published_at: string | null }
  | { state: "downloading"; received: number; total: number }
  | { state: "verifying" }
  | { state: "ready"; path: string }
  | { state: "failed"; stage: UpdateStage; class: UpdateClass };
export interface UpdateSettings { version: string; repo: string; check_on_launch: boolean; has_token: boolean; last_check: number | null }
export interface VideoStatus {
  phase: "closed" | "opening" | "switching" | "playing" | "needs_confirm" | "error";
  track_id: string | null; video_id: string | null; confirmed: boolean; requested: number | null; height: number | null; width: number | null; /** The picture inside baked-in black bars, from each moment on: x, y, w, h (0 to 1). */ shapes: { at_ms: number; part: Part }[]; /** `videoColors` has an answer. */ colors: boolean;
  offered: number[]; picture: boolean; message: string | null;
}
/** Tiny pictures of the whole video in a few sheets; `map` leads from the song's time to the video's (empty = the same). */
export interface VideoColors { rate: number; cols: number; rows: number; sheets: string[]; map: { start_ms: number; twin_start_ms: number; duration_ms: number }[] }
export type Part = [number, number, number, number];
export interface AltVideo { video_id: string; title: string; channel: string; duration_s: number | null; thumbnail: string | null; likely: boolean; kind: string }
export interface VideoProbe { linked: { video_id: string; thumbnail: string | null; mapped: boolean } | null; alternatives: AltVideo[] }
export interface Recommendation { track: Track; because: string }
export interface LocalStatus { scanning: boolean; done: number; songs: number; albums: number; roots: string[]; missing: string[] }
export interface LocalFolder { path: string; name: string; up: string | null; folders: { path: string; name: string; songs: number }[]; tracks: Track[] }
export type HomeItem = { Track: Track } | { Album: Album } | { Artist: Artist } | { Playlist: Playlist };
export interface HomeShelf { title: string; items: HomeItem[] }
export interface TrackLyrics { text: string; source: string }
export interface TimedLyrics { lines: { ms: number; text: string }[]; source: string }
export interface TopHit { kind: "track" | "album" | "artist" | "playlist"; id: string }
export interface SearchResults { tracks: Track[]; albums: Album[]; artists: Artist[]; playlists: Playlist[]; top?: TopHit | null }
export interface MoodCategory { id: string; name: string; is_mood: boolean; color: number | null }
export interface MoodSection { name: string; playlists: Playlist[] }
export interface PlaylistEntry { entry_id: number; position: number; track: Track; remote_set_video_id: string | null }
export interface QueueItem { id: number; track: Track; /** Added by the app, not by the user. */ similar: boolean }

export type Status = "idle" | "resolving" | "loading" | "buffering" | "playing" | "paused" | "seeking" | "recovering" | "ended" | "failed" | "stopped";
export interface PlayerState {
  status: Status;
  track: Track | null;
  entry_id: number | null;
  current_index: number | null;
  position_ms: number;
  duration_ms: number | null;
  volume: number;
  shuffle: boolean;
  repeat: "off" | "all" | "one";
  queue_rev: number;
  /** The song that waits while a book plays. */
  parked: Track | null;
  cache: "hit" | "recording" | "none";
  error: string | null;
  /** The song is playing with the sound of its video; position and duration are the video's. */
  version: Version | null;
}
export interface Version { video_id: string; /** Where song and video line up; empty = unknown. */ map: { song_ms: number; video_ms: number }[]; song_ms: number | null }

export const api = {
  state: () => invoke<PlayerState>("player_state"),
  queue: () => invoke<QueueItem[]>("player_queue"),
  playTracks: (tracks: Track[], start: number, context: string) => invoke("play_tracks", { tracks, start, context }),
  playSingle: (track: Track) => invoke("play_single", { track }),
  transport: (action: "play" | "pause" | "toggle" | "stop" | "next" | "previous") => invoke("transport", { action }),
  seek: (ms: number) => invoke("seek", { ms }),
  setVolume: (volume: number) => invoke("set_volume", { volume }),
  setShuffle: (on: boolean) => invoke("set_shuffle", { on }),
  setRepeat: (mode: string) => invoke("set_repeat", { mode }),
  queueSelect: (id: number) => invoke("queue_select", { id }),
  queueRemove: (id: number) => invoke("queue_remove", { id }),
  queuePlayNext: (track: Track) => invoke("queue_play_next", { track }),
  queueAdd: (track: Track) => invoke("queue_add", { track }),
  queueClear: () => invoke("queue_clear"),
  searchLocal: (query: string, seq: number) => invoke<SearchResults>("search_local", { query, seq }),
  searchRemote: (query: string, seq: number) => invoke<SearchResults | null>("search_remote", { query, seq }),
  suggest: (query: string, seq: number) => invoke<string[]>("search_suggest", { query, seq }),
  searchCommit: (query: string) => invoke("search_commit", { query }),
  searchHistory: () => invoke<string[]>("search_history"),
  removeSearchHistory: (query: string) => invoke("search_history_remove", { query }),
  clearSearchHistory: () => invoke("search_history_clear"),
  albums: () => invoke<Album[]>("library_albums"),
  likedIds: () => invoke<string[]>("liked_ids"),
  setLiked: (track: Track, liked: boolean) => invoke("set_liked", { track, liked }),
  setAlbumSaved: (album: Album, saved: boolean) => invoke("set_album_saved", { album, saved }),
  albumView: (id: string) => invoke<AlbumView>("album_view", { id }),
  artistView: (id: string) => invoke<ArtistView>("artist_view", { id }),
  moods: () => invoke<MoodCategory[]>("mood_list"),
  moodPage: (id: string) => invoke<MoodSection[]>("mood_page", { id }),
  savedArtists: () => invoke<Artist[]>("saved_artists_list"),
  artistIsSaved: (id: string) => invoke<boolean>("artist_is_saved", { id }),
  setArtistSaved: (artist: Artist, saved: boolean) => invoke("artist_set_saved", { artist, saved }),
  playlistDescription: (id: string) => invoke<string | null>("playlist_description", { id }),
  playlistPrepare: (playlist: Playlist) => invoke("playlist_prepare", { playlist }),
  playlistCreate: (title: string) => invoke<string>("playlist_create", { title }),
  playlistRename: (id: string, title: string) => invoke("playlist_rename", { id, title }),
  playlistDelete: (id: string) => invoke("playlist_delete", { id }),
  playlistAdd: (playlistId: string, track: Track) => invoke<number>("playlist_add", { playlistId, track }),
  playlistRemove: (playlistId: string, entryId: number) => invoke("playlist_remove", { playlistId, entryId }),
  playlistMove: (playlistId: string, entryId: number, newIndex: number) => invoke("playlist_move", { playlistId, entryId, newIndex }),
  queueClearUpcoming: () => invoke("queue_clear_upcoming"),
  queueMove: (id: number, index: number) => invoke("queue_move", { id, index }),
  recent: () => invoke<HistoryEntry[]>("home_recent"),
  updateState: () => invoke<UpdateState>("update_state"),
  updateCheck: () => invoke<void>("update_check"),
  updateDownload: () => invoke<void>("update_download"),
  updateCancel: () => invoke<void>("update_cancel"),
  updateInstall: () => invoke<void>("update_install"),
  updateTokenSet: (token: string) => invoke<void>("update_token_set", { token }),
  updateTokenClear: () => invoke<void>("update_token_clear"),
  updateSettings: () => invoke<UpdateSettings>("update_settings_get"),
  updateSetSetting: (key: string, value: string) => invoke<void>("update_settings_set", { key, value }),
  onUpdate: (f: (s: UpdateState) => void) => listen<UpdateState>("update-state", (e) => f(e.payload)),
  settings: () => invoke<Settings>("settings_get"),
  setSetting: (key: string, value: string) => invoke("settings_set", { key, value }),
  statsQuery: (sinceUtc: number | null, untilUtc: number | null, topLimit = 10) =>
    invoke<StatsSummary>("stats_query", { sinceUtc, untilUtc, topLimit }),
  statsClear: () => invoke<number>("stats_clear"),
  statsExport: () => invoke<StatsExportResult>("stats_export"),
  onRepeatTracks: () => invoke<Track[]>("on_repeat_tracks"),
  audioFxGet: () => invoke<AudioFx>("audio_fx_get"),
  audioFxSet: (fx: AudioFx) => invoke<FxReport>("audio_fx_set", { fx }),
  audioDevices: () => invoke<AudioDevice[]>("audio_devices"),
  accountChannels: () => invoke<{ channels: Channel[]; ask: boolean }>("account_channels"),
  accountChoose: (id: string) => invoke("account_choose", { id }),
  booksStatus: () => invoke<BooksStatus>("books_status"),
  booksSignIn: (server: string, user: string, password: string, open: boolean) => invoke("books_sign_in", { server, user, password, open }),
  booksSignOut: () => invoke("books_sign_out"),
  booksRefresh: () => invoke("books_refresh"),
  booksAll: () => invoke<Book[]>("books_all"),
  bookView: (id: string) => invoke<BookView>("book_view", { id }),
  bookPlay: (id: string, at: number | null, paused = false) => invoke("book_play", { id, at, paused }),
  backToMusic: () => invoke("back_to_music"),
  bookGo: (at: number) => invoke("book_go", { at }),
  bookSpeed: () => invoke<number>("book_speed"),
  bookSetSpeed: (speed: number) => invoke("book_set_speed", { speed }),
  bookSleep: (minutes: number | null, place: [string, number] | null) => invoke("book_sleep", { minutes, place }),
  bookSleeping: () => invoke<BookSleep>("book_sleeping"),
  bookFinished: (id: string, finished: boolean) => invoke("book_finished", { id, finished }),
  bookDownload: (id: string) => invoke("book_download", { id }),
  bookRemove: (id: string) => invoke("book_remove", { id }),
  onBooks: (f: () => void) => listen("books-changed", () => f()),
  onBooksError: (f: (m: string) => void) => listen<string>("books-error", (e) => f(e.payload)),
  localStatus: () => invoke<LocalStatus>("local_status"),
  localScan: () => invoke("local_scan"),
  localAddFolder: (path: string | null) => invoke<boolean>("local_add_folder", { path }),
  localRemoveFolder: (path: string) => invoke("local_remove_folder", { path }),
  localSuggestion: () => invoke<string | null>("local_suggestion"),
  localAlbums: () => invoke<Album[]>("local_albums"),
  localArtists: () => invoke<Artist[]>("local_artists"),
  localTracks: () => invoke<Track[]>("local_tracks"),
  localLiked: () => invoke<Track[]>("local_liked"),
  localFolder: (path: string | null) => invoke<LocalFolder>("local_folder", { path }),
  localBelow: (path: string) => invoke<Track[]>("local_below", { path }),
  localSearch: (query: string) => invoke<SearchResults>("local_search", { query }),
  localLists: () => invoke<Playlist[]>("local_lists"),
  localListCreate: (title: string) => invoke<string>("local_list_create", { title }),
  localReveal: (id: string) => invoke("local_reveal", { id }),
  onLocal: (f: (s: LocalStatus) => void) => listen<LocalStatus>("local-changed", (e) => f(e.payload)),
  homeFeed: (force: boolean) => invoke<HomeShelf[]>("home_feed", { force }),
  homeRecommendations: (force: boolean) => invoke<Recommendation[]>("home_recommendations", { force }),
  trackLyrics: (id: string) => invoke<TrackLyrics | null>("track_lyrics", { id }),
  trackLyricsTimed: (id: string, title: string, artist: string, album: string | null, durationS: number | null) => invoke<TimedLyrics | null>("track_lyrics_timed", { id, title, artist, album, durationS }),
  prepareTrack: (id: string) => invoke("prepare_track", { id }),
  videoProbe: (track: Track, withAlternatives: boolean) => invoke<VideoProbe>("video_probe", { track, withAlternatives }),
  videoOpen: (trackId: string, videoId: string, quality: string, rect: number[], acceptUnmapped: boolean) => invoke<VideoStatus>("video_open", { trackId, videoId, quality, rect, acceptUnmapped }),
  videoQuality: (quality: string) => invoke<VideoStatus>("video_quality", { quality }),
  videoColors: (videoId: string) => invoke<VideoColors | null>("video_colors", { videoId }),
  videoRect: (rect: number[], part: Part | null) => invoke("video_rect", { rect, part }),
  videoClose: () => invoke("video_close"),
  onVideo: (f: (s: VideoStatus) => void) => listen<VideoStatus>("video-state", (e) => f(e.payload)),
  trackMeta: (id: string) => invoke<Track>("track_meta", { id }),
  linkParse: (text: string) => invoke<Entity>("link_parse", { text }),
  linkPublic: (kind: string, id: string) => invoke<string>("link_public", { kind, id }),
  pendingLink: () => invoke<string | null>("take_pending_link"),
  discordStatus: () => invoke<string>("discord_status"),
  onLink: (f: (l: string) => void) => listen<string>("open-link", (e) => f(e.payload)),
  onLibraryUpdated: (f: (key: string) => void) => listen<string>("library-updated", (e) => f(e.payload)),
  onDiscord: (f: (s: string) => void) => listen<string>("discord-status", (e) => f(e.payload)),
  liked: () => invoke<Track[]>("library_liked"),
  playlists: () => invoke<Playlist[]>("library_playlists"),
  playlist: (id: string) => invoke<PlaylistEntry[]>("library_playlist", { id }),
  authState: () => invoke<string>("auth_state"),
  importCookies: (text: string) => invoke<string>("import_cookies", { text }),
  signInGoogle: () => invoke("sign_in_google"),
  onSignin: (f: (r: { ok: boolean; state?: string; error?: string }) => void) => listen<{ ok: boolean; state?: string; error?: string }>("signin-result", (e) => f(e.payload)),
  signOut: () => invoke("sign_out"),
  cacheInfo: () => invoke<{ usage_bytes: number; cap_bytes: number }>("cache_info"),
  setCacheCapMb: (mb: number) => invoke("set_cache_cap_mb", { mb }),
  clearCache: () => invoke("clear_cache"),
  artPalette: (url: string) => invoke<string | null>("art_palette", { url }),
  uiGet: () => invoke<string | null>("ui_state_get"),
  uiSet: (json: string) => invoke("ui_state_set", { json }),
  onState: (f: (s: PlayerState) => void) => listen<PlayerState>("player-state", (e) => f(e.payload)),
};

export function fmt(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const mm = Math.floor(s / 60), ss = String(s % 60).padStart(2, "0");
  return mm < 60 ? `${mm}:${ss}` : `${Math.floor(mm / 60)}:${String(mm % 60).padStart(2, "0")}:${ss}`;
}

/** Artwork URLs sized for their display target (spec 21.4): `=w{px}-h{px}` thumbnails get re-sized. */
export function art(url: string | null | undefined, px: number): string {
  if (!url) return "";
  // Covers of own files come from the app itself (local_files.rs).
  if (url.startsWith("local:") || url.startsWith("book:")) return `http://cover.localhost/${url}?s=${px * Math.min(2, Math.ceil(window.devicePixelRatio || 1))}`;
  const dpr = Math.min(2, Math.ceil(window.devicePixelRatio || 1));
  const n = px * dpr;
  return url.replace(/=w\d+-h\d+[^/?#]*$/, `=w${n}-h${n}-l90-rj`);
}
