// The user's own music files. Their pages are the usual ones (album, artist, playlist); this holds what only this library has.
import { api, type LocalStatus, type Playlist } from "../api";

export const isLocal = (id: string | null | undefined) => !!id && id.startsWith("local:");

export const local = $state({
  s: { scanning: false, done: 0, songs: 0, albums: 0, roots: [], missing: [] } as LocalStatus,
  lists: [] as Playlist[],
  tab: "albums" as "albums" | "artists" | "songs" | "folders" | "playlists",
  /** Folder shown in the Folders tab; null = the chosen folders. */
  folder: null as string | null,
  /** Goes up when the files have changed, so pages load again. */
  rev: 0,
});
export async function refreshLists() { try { local.lists = await api.localLists(); } catch { /* keep what is there */ } }

let known = "";
function take(s: LocalStatus) {
  local.s = s;
  const k = `${s.songs}:${s.albums}:${s.roots.join("|")}`;
  if (k !== known || !s.scanning) { known = k; local.rev++; }
}
api.onLocal(take);
export async function initLocal() { try { take(await api.localStatus()); } catch { /* not ready yet */ } void refreshLists(); }

let looked = 0;
/** Look for new files when the page is opened, at most once a minute. */
export function lookAgain() {
  if (Date.now() - looked < 60_000 || !local.s.roots.length) return;
  looked = Date.now();
  void api.localScan();
}
