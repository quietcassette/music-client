// Sanitized, deterministic benchmark fixtures (v0.3.0 Phase 1). Built ONLY with `vite build --mode fixture`; never part of the
// production bundle. All names are synthetic; artwork is generated gradients served from a loopback server (fixtures/art-server.mjs).
import type { Album, Artist, HistoryEntry, Playlist, PlaylistEntry, Recommendation, SearchResults, StatsSummary, Track, MoodCategory, MoodSection } from "../api";

const ART = "http://127.0.0.1:8765/a";
function rng(seed: number) { let a = seed >>> 0; return () => { a = (a + 0x6d2b79f5) >>> 0; let t = a; t = Math.imul(t ^ (t >>> 15), t | 1); t ^= t + Math.imul(t ^ (t >>> 7), t | 61); return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }; }
const W1 = ["Midnight", "Golden", "Silent", "Electric", "Paper", "Crimson", "Hollow", "Neon", "Velvet", "Distant", "Burning", "Gentle", "Static", "Lunar", "Wild", "Faded", "Rising", "Broken", "Cosmic", "Quiet"];
const W2 = ["Rivers", "Hearts", "Echoes", "Gardens", "Signals", "Shadows", "Engines", "Voices", "Horizons", "Tides", "Letters", "Mirrors", "Streets", "Orchards", "Satellites", "Anthems", "Dreams", "Machines", "Seasons", "Harbors"];
const W3 = ["Ada", "Bram", "Cleo", "Dov", "Esme", "Finn", "Gale", "Hana", "Ivo", "Juno", "Kai", "Lena", "Milo", "Nell", "Orla", "Pax", "Quin", "Rhea", "Sol", "Tove"];
const pick = <T,>(r: () => number, a: T[]) => a[Math.floor(r() * a.length)];
export const cover = (seed: number) => `${ART}/${seed}=w544-h544-l90-rj`;
const title = (r: () => number) => `${pick(r, W1)} ${pick(r, W2)}`;

export const artists: Artist[] = Array.from({ length: 220 }, (_, i) => { const r = rng(1000 + i); return { id: `fx-ar-${i}`, name: `${pick(r, W3)} ${pick(r, W1)} ${i}`, avatar_url: cover(50000 + i) }; });
export const albums: Album[] = Array.from({ length: 320 }, (_, i) => { const r = rng(2000 + i); const a = artists[i % artists.length]; return { id: `fx-al-${i}`, playlist_id: `fx-alp-${i}`, title: `${title(r)} ${i}`, artist_name: a.name, artist_id: a.id, year: 1990 + (i % 35), cover_url: cover(10000 + i) }; });
export function track(i: number): Track { const r = rng(3000 + i); const al = albums[i % albums.length]; return { id: `fx-t-${i}`, title: `${title(r)} ${i}`, duration_s: 120 + Math.floor(r() * 220), artist_name: al.artist_name, artist_id: al.artist_id, album_id: al.id, album_title: al.title, cover_url: al.cover_url }; }
export const tracks = (from: number, n: number) => Array.from({ length: n }, (_, k) => track(from + k));
export const playlists: Playlist[] = Array.from({ length: 64 }, (_, i) => { const big = i === 0 ? 5000 : i === 1 ? 1500 : 20 + (i * 7) % 180; const r = rng(4000 + i); return { id: `fx-pl-${i}`, title: i === 0 ? "Everything (5000 songs)" : i === 1 ? "Long Mix (1500 songs)" : `${title(r)} mix ${i}`, thumbnail_url: cover(20000 + i), track_count: big, owned: i % 3 !== 0 }; });
export function playlistEntries(id: string): PlaylistEntry[] { const pl = playlists.find((p) => p.id === id); const n = pl?.track_count ?? 50; const base = (pl ? Number(id.split("-")[2]) : 0) * 97; return Array.from({ length: n }, (_, k) => ({ entry_id: k + 1, position: k, track: track(base + k), remote_set_video_id: null })); }
export const liked = () => tracks(100, 3000);
export const recent = (): HistoryEntry[] => tracks(7000, 60).map((t, k) => ({ track: t, played_label: k < 8 ? "Today" : k < 30 ? "Yesterday" : "This week" }));
export const recs = (): Recommendation[] => tracks(9000, 36).map((t, k) => ({ track: t, because: k % 2 ? "Because you listened to " + artists[k].name : "Popular with listeners like you" }));
export const searchResults = (q: string): SearchResults => ({
  tracks: tracks(12000 + q.length * 13, 24), albums: albums.slice(10, 22), artists: artists.slice(20, 30), playlists: playlists.slice(8, 20),
  top: { kind: "artist", id: artists[20].id },
});
export const moods: MoodCategory[] = Array.from({ length: 28 }, (_, i) => ({ id: `fx-mood-${i}`, name: `${W1[i % W1.length]} ${i % 2 ? "mood" : "genre"}`, is_mood: i % 2 === 1, color: 0x3a1d2c + i * 4000 }));
export const moodPage = (id: string): MoodSection[] => Array.from({ length: 5 }, (_, s) => ({ name: `${W2[s]} for ${id}`, playlists: playlists.slice(4 + s * 6, 16 + s * 6) }));
export const albumView = (id: string) => { const i = Number(id.split("-")[2]) || 0; const album = albums[i % albums.length]; return { album, tracks: tracks(i * 13, 14).map((t) => ({ ...t, album_id: album.id, album_title: album.title, cover_url: album.cover_url, artist_name: album.artist_name })), saved: i % 2 === 0 }; };
export const artistView = (id: string) => { const i = Number(id.split("-")[2]) || 0; const artist = artists[i % artists.length]; return { artist, tracks: tracks(i * 11, 12), albums: albums.slice(i % 40, (i % 40) + 14), playlists: playlists.slice(6, 12) }; };
export const lyrics = (): { text: string; source: string } => ({ text: Array.from({ length: 60 }, (_, i) => `Synthetic lyric line number ${i + 1} for layout`).join("\n"), source: "Fixture" });
export const timedLyrics = () => ({ lines: Array.from({ length: 60 }, (_, i) => ({ ms: i * 4000, text: `Synthetic timed lyric line ${i + 1}` })), source: "Fixture" });
export function stats(): StatsSummary {
  const days: [string, number][] = Array.from({ length: 365 }, (_, i) => [new Date(Date.UTC(2026, 0, 1 + i)).toISOString().slice(0, 10), 600 + ((i * 37) % 5400)]);
  const top = (n: number) => tracks(300, n).map((t, k) => ({ track: t, plays: 80 - k * 6, secs: 12000 - k * 900, skips: k }));
  return {
    secs: 4_200_000, prevSecs: 3_900_000, plays: 5200, skips: 410, songs: 1800, newSongs: 240, artists: 220, albums: 320, days, hours: Array.from({ length: 24 }, (_, h) => 3000 + ((h * 911) % 9000)),
    topSongs: top(10), topArtists: artists.slice(0, 10).map((a, k) => ({ id: a.id, name: a.name, thumbnail: a.avatar_url, plays: 400 - k * 20, secs: 90000 - k * 5000 })),
    topAlbums: albums.slice(0, 10).map((a, k) => ({ id: a.id, title: a.title, artistName: a.artist_name, artistId: a.artist_id, thumbnail: a.cover_url, plays: 300 - k * 15, secs: 70000 - k * 4000 })),
    firstSong: { track: track(1), at: 1_767_000_000 }, firstAt: 1_767_000_000, priorHistoryCount: 6200, availableYears: [2025, 2026], streak: 21, bestStreak: 64,
  };
}
export const nowPlaying = (t: Track): Track => ({ ...t, title: "Fixture Playback Track", artist_name: artists[3].name, artist_id: artists[3].id, album_id: albums[3].id, album_title: albums[3].title, cover_url: cover(777), duration_s: 900 });
