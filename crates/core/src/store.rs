//! SQLite data access: metadata cache, library, history, search, optimistic
//! primitives. All private data is scoped by `account_id` (section 6.3).

use crate::db::{now_secs, Db};
use crate::domain::*;
use crate::error::{CoreError, CoreResult};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, VecDeque};

/// Default refresh TTL (section 14.4).
pub const DEFAULT_TTL_SECS: i64 = 15 * 60;
pub const SEARCH_HISTORY_MAX: i64 = 20;
const LOCAL_HISTORY_MAX: i64 = 200;

/// A refreshable/mutable list. Each has its own epoch and continuation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Liked,
    SavedAlbums,
    Playlists,
    History,
    Playlist(String),
}

impl Scope {
    pub fn key(&self) -> String {
        match self {
            Scope::Liked => "liked".into(),
            Scope::SavedAlbums => "albums".into(),
            Scope::Playlists => "playlists".into(),
            Scope::History => "history".into(),
            Scope::Playlist(id) => format!("playlist:{id}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchState {
    pub fetched_at: i64,
    pub epoch: i64,
    pub continuation: Option<String>,
}

/// Captured before a network refresh. Applying it after a newer optimistic
/// mutation (epoch bump) is refused, so stale data never overwrites it.
#[derive(Debug, Clone)]
pub struct RefreshToken {
    pub account: i64,
    pub scope: Scope,
    pub epoch: i64,
}

pub(crate) fn fetch_state(c: &Connection, acct: i64, scope: &str) -> CoreResult<FetchState> {
    Ok(c.query_row(
        "SELECT fetched_at, epoch, continuation FROM fetch_state WHERE account_id=?1 AND scope=?2",
        params![acct, scope],
        |r| Ok(FetchState { fetched_at: r.get(0)?, epoch: r.get(1)?, continuation: r.get(2)? }),
    )
    .optional()?
    .unwrap_or(FetchState { fetched_at: 0, epoch: 0, continuation: None }))
}

pub(crate) fn bump_epoch(c: &Connection, acct: i64, scope: &str) -> CoreResult<()> {
    c.execute(
        "INSERT INTO fetch_state(account_id,scope,epoch) VALUES(?1,?2,1)
         ON CONFLICT(account_id,scope) DO UPDATE SET epoch=epoch+1",
        params![acct, scope],
    )?;
    Ok(())
}

fn set_fetched(c: &Connection, acct: i64, scope: &str, cont: Option<&str>, touch: bool) -> CoreResult<()> {
    let at = if touch { now_secs() } else { 0 };
    c.execute(
        "INSERT INTO fetch_state(account_id,scope,fetched_at,continuation) VALUES(?1,?2,?3,?4)
         ON CONFLICT(account_id,scope) DO UPDATE SET
           fetched_at=CASE WHEN ?5 THEN excluded.fetched_at ELSE fetched_at END,
           continuation=excluded.continuation",
        params![acct, scope, at, cont, touch],
    )?;
    Ok(())
}

fn seen(c: &Connection, acct: i64, kind: &str, id: &str) -> CoreResult<()> {
    c.execute(
        "INSERT OR IGNORE INTO seen(account_id,kind,item_id) VALUES(?1,?2,?3)",
        params![acct, kind, id],
    )?;
    Ok(())
}

pub(crate) fn upsert_track(c: &Connection, acct: i64, t: &TrackMeta) -> CoreResult<()> {
    c.execute(
        "INSERT INTO tracks(id,title,duration_s,artist_name,artist_id,album_id,album_title,cover_url,fetched_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(id) DO UPDATE SET title=excluded.title, duration_s=excluded.duration_s,
           artist_name=excluded.artist_name, artist_id=excluded.artist_id, album_id=excluded.album_id,
           album_title=excluded.album_title, cover_url=excluded.cover_url, fetched_at=excluded.fetched_at",
        params![t.id, t.title, t.duration_s, t.artist_name, t.artist_id, t.album_id, t.album_title, t.cover_url, now_secs()],
    )?;
    seen(c, acct, "t", &t.id)
}

pub(crate) fn upsert_album(c: &Connection, acct: i64, a: &AlbumMeta) -> CoreResult<()> {
    c.execute(
        "INSERT INTO albums(id,playlist_id,title,artist_name,artist_id,year,cover_url,fetched_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(id) DO UPDATE SET playlist_id=COALESCE(excluded.playlist_id, playlist_id),
           title=excluded.title, artist_name=excluded.artist_name, artist_id=excluded.artist_id,
           year=excluded.year, cover_url=excluded.cover_url, fetched_at=excluded.fetched_at",
        params![a.id, a.playlist_id, a.title, a.artist_name, a.artist_id, a.year, a.cover_url, now_secs()],
    )?;
    seen(c, acct, "a", &a.id)
}

pub(crate) fn upsert_artist(c: &Connection, acct: i64, a: &ArtistMeta) -> CoreResult<()> {
    c.execute(
        "INSERT INTO artists(id,name,avatar_url,fetched_at) VALUES(?1,?2,?3,?4)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name, avatar_url=excluded.avatar_url,
           fetched_at=excluded.fetched_at",
        params![a.id, a.name, a.avatar_url, now_secs()],
    )?;
    seen(c, acct, "r", &a.id)
}

fn upsert_playlist(c: &Connection, acct: i64, p: &PlaylistMeta, position: i64) -> CoreResult<()> {
    c.execute(
        "INSERT INTO playlists(account_id,id,title,thumbnail_url,track_count,owned,in_library,position,fetched_at)
         VALUES(?1,?2,?3,?4,?5,?6,1,?7,?8)
         ON CONFLICT(account_id,id) DO UPDATE SET title=excluded.title, thumbnail_url=excluded.thumbnail_url,
           track_count=excluded.track_count, owned=excluded.owned, in_library=1,
           position=excluded.position, fetched_at=excluded.fetched_at",
        params![acct, p.id, p.title, p.thumbnail_url, p.track_count.map(|v| v as i64), p.owned, position, now_secs()],
    )?;
    Ok(())
}

const TRACK_COLS: &str = "t.id,t.title,t.duration_s,t.artist_name,t.artist_id,t.album_id,t.album_title,t.cover_url";

fn row_track(r: &rusqlite::Row, o: usize) -> rusqlite::Result<TrackMeta> {
    Ok(TrackMeta {
        id: r.get(o)?,
        title: r.get(o + 1)?,
        duration_s: r.get(o + 2)?,
        artist_name: r.get(o + 3)?,
        artist_id: r.get(o + 4)?,
        album_id: r.get(o + 5)?,
        album_title: r.get(o + 6)?,
        cover_url: r.get(o + 7)?,
    })
}

fn row_album(r: &rusqlite::Row) -> rusqlite::Result<AlbumMeta> {
    Ok(AlbumMeta {
        id: r.get(0)?, playlist_id: r.get(1)?, title: r.get(2)?, artist_name: r.get(3)?,
        artist_id: r.get(4)?, year: r.get(5)?, cover_url: r.get(6)?,
    })
}

fn row_playlist(r: &rusqlite::Row) -> rusqlite::Result<PlaylistMeta> {
    Ok(PlaylistMeta {
        id: r.get(0)?, title: r.get(1)?, thumbnail_url: r.get(2)?,
        track_count: r.get::<_, Option<i64>>(3)?.map(|v| v as u64), owned: r.get(4)?,
    })
}

fn next_pos(c: &Connection, sql: &str, args: impl rusqlite::Params) -> CoreResult<i64> {
    Ok(c.query_row(sql, args, |r| r.get::<_, Option<i64>>(0))?.map(|v| v + 1).unwrap_or(0))
}

fn min_pos(c: &Connection, sql: &str, args: impl rusqlite::Params) -> CoreResult<i64> {
    Ok(c.query_row(sql, args, |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0))
}

type PlaylistRow = (String, Option<String>, Option<i64>, bool, bool, i64, i64);

/// Everything needed to put a playlist back exactly as it was.
#[derive(Debug, Clone)]
pub struct PlaylistSnapshot {
    pub playlist_id: String,
    row: Option<PlaylistRow>,
    entries: Vec<(i64, i64, String, Option<String>)>,
}

fn check_token(c: &Connection, t: &RefreshToken) -> CoreResult<bool> {
    Ok(fetch_state(c, t.account, &t.scope.key())?.epoch == t.epoch)
}

/// Continuation must match the stored one and the epoch must be unchanged.
fn check_page(c: &Connection, t: &RefreshToken, used: &Continuation) -> CoreResult<()> {
    let s = fetch_state(c, t.account, &t.scope.key())?;
    if s.epoch != t.epoch || s.continuation.as_deref() != Some(used.0.as_str()) {
        return Err(CoreError::StaleContinuation);
    }
    Ok(())
}

fn cont_str(n: Option<&Continuation>) -> Option<&str> {
    n.map(|c| c.0.as_str())
}

impl Db {
    // ---- refresh protocol -------------------------------------------------

    pub fn fetch_state(&self, acct: i64, scope: &Scope) -> CoreResult<FetchState> {
        self.with(|c| fetch_state(c, acct, &scope.key()))
    }

    /// True when the scope was never fetched or is older than `ttl_secs`.
    pub fn is_stale(&self, acct: i64, scope: &Scope, ttl_secs: i64) -> CoreResult<bool> {
        let s = self.fetch_state(acct, scope)?;
        Ok(s.fetched_at == 0 || now_secs() - s.fetched_at >= ttl_secs)
    }

    pub fn begin_refresh(&self, acct: i64, scope: &Scope) -> CoreResult<RefreshToken> {
        let s = self.fetch_state(acct, scope)?;
        Ok(RefreshToken { account: acct, scope: scope.clone(), epoch: s.epoch })
    }

    /// Mark a scope stale (e.g. after an ambiguous mutation) so the next refresh reconciles.
    pub fn invalidate(&self, acct: i64, scope: &Scope) -> CoreResult<()> {
        self.with(|c| {
            bump_epoch(c, acct, &scope.key())?;
            c.execute(
                "UPDATE fetch_state SET fetched_at=0 WHERE account_id=?1 AND scope=?2",
                params![acct, scope.key()],
            )?;
            Ok(())
        })
    }

    // ---- liked tracks -----------------------------------------------------

    pub fn liked_tracks(&self, acct: i64) -> CoreResult<Vec<TrackMeta>> {
        self.with(|c| {
            let mut s = c.prepare(&format!(
                "SELECT {TRACK_COLS} FROM liked_tracks l JOIN tracks t ON t.id=l.track_id
                 WHERE l.account_id=?1 ORDER BY l.position"))?;
            let v = s.query_map([acct], |r| row_track(r, 0))?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    pub fn is_liked(&self, acct: i64, track_id: &str) -> CoreResult<bool> {
        self.with(|c| Ok(c.query_row(
            "SELECT COUNT(*) FROM liked_tracks WHERE account_id=?1 AND track_id=?2",
            params![acct, track_id], |r| r.get::<_, i64>(0))? > 0))
    }

    /// Replace with the first page. Returns false (nothing written) if stale.
    pub fn apply_liked_first(&self, t: &RefreshToken, tracks: &[TrackMeta], next: Option<&Continuation>) -> CoreResult<bool> {
        self.with(|c| {
            let tx = c.transaction()?;
            if !check_token(&tx, t)? { return Ok(false); }
            tx.execute("DELETE FROM liked_tracks WHERE account_id=?1", [t.account])?;
            for (i, tr) in tracks.iter().enumerate() {
                upsert_track(&tx, t.account, tr)?;
                tx.execute("INSERT OR IGNORE INTO liked_tracks(account_id,track_id,position) VALUES(?1,?2,?3)", params![t.account, tr.id, i as i64])?;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), true)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Append a continuation page, merging without duplicates.
    pub fn apply_liked_next(&self, t: &RefreshToken, used: &Continuation, tracks: &[TrackMeta], next: Option<&Continuation>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            check_page(&tx, t, used)?;
            let mut pos = next_pos(&tx, "SELECT MAX(position) FROM liked_tracks WHERE account_id=?1", [t.account])?;
            for tr in tracks {
                upsert_track(&tx, t.account, tr)?;
                pos += tx.execute("INSERT OR IGNORE INTO liked_tracks(account_id,track_id,position) VALUES(?1,?2,?3)", params![t.account, tr.id, pos])? as i64;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), false)?;
            tx.commit()?;
            Ok(())
        })
    }

    // ---- saved albums -----------------------------------------------------

    pub fn saved_albums(&self, acct: i64) -> CoreResult<Vec<AlbumMeta>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT a.id,a.playlist_id,a.title,a.artist_name,a.artist_id,a.year,a.cover_url
                FROM saved_albums l JOIN albums a ON a.id=l.album_id WHERE l.account_id=?1 ORDER BY l.position")?;
            let v = s.query_map([acct], row_album)?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    // ---- saved artists (Phase 7.1) ------------------------------------------

    pub fn saved_artists(&self, acct: i64) -> CoreResult<Vec<ArtistMeta>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT a.id,a.name,a.avatar_url FROM saved_artists l JOIN artists a ON a.id=l.artist_id
                WHERE l.account_id=?1 ORDER BY l.position")?;
            let v = s.query_map([acct], |r| Ok(ArtistMeta { id: r.get(0)?, name: r.get(1)?, avatar_url: r.get(2)? }))?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    pub fn is_artist_saved(&self, acct: i64, artist_id: &str) -> CoreResult<bool> {
        self.with(|c| Ok(c.query_row("SELECT COUNT(*) FROM saved_artists WHERE account_id=?1 AND artist_id=?2",
            params![acct, artist_id], |r| r.get::<_, i64>(0))? > 0))
    }

    pub fn replace_saved_artists(&self, acct: i64, list: &[ArtistMeta]) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM saved_artists WHERE account_id=?1", [acct])?;
            for (i, a) in list.iter().enumerate() {
                upsert_artist(&tx, acct, a)?;
                tx.execute("INSERT OR IGNORE INTO saved_artists(account_id,artist_id,position) VALUES(?1,?2,?3)", params![acct, a.id, i as i64])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn set_artist_saved_local(&self, acct: i64, a: &ArtistMeta, saved: bool) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            if saved {
                upsert_artist(&tx, acct, a)?;
                let min: Option<i64> = tx.query_row("SELECT MIN(position) FROM saved_artists WHERE account_id=?1", [acct], |r| r.get(0))?;
                tx.execute("INSERT OR IGNORE INTO saved_artists(account_id,artist_id,position) VALUES(?1,?2,?3)", params![acct, a.id, min.unwrap_or(1) - 1])?;
            } else {
                tx.execute("DELETE FROM saved_artists WHERE account_id=?1 AND artist_id=?2", params![acct, a.id])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Make a playlist opened from search or a mood page loadable: a cache row outside the library
    /// (`in_library = 0`). An existing row (library or not) is left untouched.
    pub fn ensure_public_playlist(&self, acct: i64, p: &PlaylistMeta) -> CoreResult<()> {
        self.with(|c| {
            c.execute("INSERT OR IGNORE INTO playlists(account_id,id,title,thumbnail_url,track_count,owned,in_library,position,fetched_at)
                VALUES(?1,?2,?3,?4,?5,0,0,0,?6)", params![acct, p.id, p.title, p.thumbnail_url, p.track_count.map(|v| v as i64), now_secs()])?;
            Ok(())
        })
    }

    // ---- playlist descriptions (Phase 7.1) -----------------------------------

    /// `None` = never fetched; `Some("")` = fetched, no description.
    pub fn playlist_description(&self, acct: i64, id: &str) -> CoreResult<Option<String>> {
        self.with(|c| Ok(c.query_row("SELECT description FROM playlists WHERE account_id=?1 AND id=?2", params![acct, id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten()))
    }

    /// Stored only for playlists already cached for this account (no row is created here).
    pub fn set_playlist_description(&self, acct: i64, id: &str, text: &str) -> CoreResult<()> {
        self.with(|c| {
            c.execute("UPDATE playlists SET description=?3 WHERE account_id=?1 AND id=?2", params![acct, id, text])?;
            Ok(())
        })
    }

    pub fn is_album_saved(&self, acct: i64, album_id: &str) -> CoreResult<bool> {
        self.with(|c| Ok(c.query_row("SELECT COUNT(*) FROM saved_albums WHERE account_id=?1 AND album_id=?2",
            params![acct, album_id], |r| r.get::<_, i64>(0))? > 0))
    }

    pub fn apply_albums_first(&self, t: &RefreshToken, albums: &[AlbumMeta], next: Option<&Continuation>) -> CoreResult<bool> {
        self.with(|c| {
            let tx = c.transaction()?;
            if !check_token(&tx, t)? { return Ok(false); }
            tx.execute("DELETE FROM saved_albums WHERE account_id=?1", [t.account])?;
            for (i, a) in albums.iter().enumerate() {
                upsert_album(&tx, t.account, a)?;
                tx.execute("INSERT OR IGNORE INTO saved_albums(account_id,album_id,position) VALUES(?1,?2,?3)", params![t.account, a.id, i as i64])?;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), true)?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub fn apply_albums_next(&self, t: &RefreshToken, used: &Continuation, albums: &[AlbumMeta], next: Option<&Continuation>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            check_page(&tx, t, used)?;
            let mut pos = next_pos(&tx, "SELECT MAX(position) FROM saved_albums WHERE account_id=?1", [t.account])?;
            for a in albums {
                upsert_album(&tx, t.account, a)?;
                pos += tx.execute("INSERT OR IGNORE INTO saved_albums(account_id,album_id,position) VALUES(?1,?2,?3)", params![t.account, a.id, pos])? as i64;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), false)?;
            tx.commit()?;
            Ok(())
        })
    }

    // ---- playlists (library list) -------------------------------------------

    pub fn library_playlists(&self, acct: i64) -> CoreResult<Vec<PlaylistMeta>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT id,title,thumbnail_url,track_count,owned FROM playlists
                WHERE account_id=?1 AND in_library=1 ORDER BY position")?;
            let v = s.query_map([acct], row_playlist)?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    pub fn playlist(&self, acct: i64, id: &str) -> CoreResult<Option<PlaylistMeta>> {
        self.with(|c| Ok(c.query_row("SELECT id,title,thumbnail_url,track_count,owned FROM playlists WHERE account_id=?1 AND id=?2",
            params![acct, id], row_playlist).optional()?))
    }

    /// Entries stay cached when a playlist leaves the library list; only the flag flips.
    pub fn apply_playlists_first(&self, t: &RefreshToken, lists: &[PlaylistMeta], next: Option<&Continuation>) -> CoreResult<bool> {
        self.with(|c| {
            let tx = c.transaction()?;
            if !check_token(&tx, t)? { return Ok(false); }
            tx.execute("UPDATE playlists SET in_library=0 WHERE account_id=?1", [t.account])?;
            for (i, p) in lists.iter().enumerate() { upsert_playlist(&tx, t.account, p, i as i64)?; }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), true)?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub fn apply_playlists_next(&self, t: &RefreshToken, used: &Continuation, lists: &[PlaylistMeta], next: Option<&Continuation>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            check_page(&tx, t, used)?;
            let mut pos = next_pos(&tx, "SELECT MAX(position) FROM playlists WHERE account_id=?1 AND in_library=1", [t.account])?;
            for p in lists { upsert_playlist(&tx, t.account, p, pos)?; pos += 1; }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), false)?;
            tx.commit()?;
            Ok(())
        })
    }

    // ---- playlist entries ---------------------------------------------------

    pub fn playlist_entries(&self, acct: i64, pid: &str) -> CoreResult<Vec<PlaylistEntry>> {
        self.with(|c| {
            let mut s = c.prepare(&format!(
                "SELECT e.entry_id,e.position,e.remote_set_video_id,{TRACK_COLS}
                 FROM playlist_entries e JOIN tracks t ON t.id=e.track_id
                 WHERE e.account_id=?1 AND e.playlist_id=?2 ORDER BY e.position"))?;
            let v = s.query_map(params![acct, pid], |r| Ok(PlaylistEntry {
                entry_id: r.get(0)?, position: r.get(1)?, remote_set_video_id: r.get(2)?, track: row_track(r, 3)?,
            }))?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    /// Replace the entries with the first remote page. Known remote entry ids
    /// are preserved where position and track are unchanged.
    pub fn apply_entries_first(&self, t: &RefreshToken, tracks: &[TrackMeta], next: Option<&Continuation>) -> CoreResult<bool> {
        let Scope::Playlist(pid) = &t.scope else { return Err(CoreError::InvalidInput("scope")) };
        self.with(|c| {
            let tx = c.transaction()?;
            if !check_token(&tx, t)? { return Ok(false); }
            // Keep local entry ids (and known remote ids) where position and track are unchanged,
            // so ids held by a frontend survive a refresh.
            let old: HashMap<(i64, String), (i64, Option<String>)> = {
                let mut s = tx.prepare("SELECT position,track_id,entry_id,remote_set_video_id FROM playlist_entries
                    WHERE account_id=?1 AND playlist_id=?2")?;
                let rows = s.query_map(params![t.account, pid], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))))?
                    .collect::<Result<Vec<_>, _>>()?;
                rows.into_iter().collect()
            };
            tx.execute("DELETE FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2", params![t.account, pid])?;
            for (i, tr) in tracks.iter().enumerate() {
                upsert_track(&tx, t.account, tr)?;
                let keep = old.get(&(i as i64, tr.id.clone()));
                tx.execute("INSERT INTO playlist_entries(entry_id,account_id,playlist_id,position,track_id,remote_set_video_id) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![keep.map(|k| k.0), t.account, pid, i as i64, tr.id, keep.and_then(|k| k.1.clone())])?;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), true)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Append a page. Duplicate songs are distinct entries, so no track-level
    /// dedupe; the continuation check prevents applying a page twice.
    pub fn apply_entries_next(&self, t: &RefreshToken, used: &Continuation, tracks: &[TrackMeta], next: Option<&Continuation>) -> CoreResult<()> {
        let Scope::Playlist(pid) = &t.scope else { return Err(CoreError::InvalidInput("scope")) };
        self.with(|c| {
            let tx = c.transaction()?;
            check_page(&tx, t, used)?;
            let mut pos = next_pos(&tx, "SELECT MAX(position) FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2", params![t.account, pid])?;
            for tr in tracks {
                upsert_track(&tx, t.account, tr)?;
                tx.execute("INSERT INTO playlist_entries(account_id,playlist_id,position,track_id) VALUES(?1,?2,?3,?4)", params![t.account, pid, pos, tr.id])?;
                pos += 1;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), false)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Assign remote entry ids to local entries, matching by video id in
    /// position order (duplicates map one-to-one in order).
    pub fn set_remote_entry_ids(&self, acct: i64, pid: &str, ids: &[RemoteEntryId]) -> CoreResult<usize> {
        self.with(|c| {
            let tx = c.transaction()?;
            let mut q: HashMap<&str, VecDeque<&str>> = HashMap::new();
            for i in ids { q.entry(&i.video_id).or_default().push_back(&i.set_video_id); }
            let rows: Vec<(i64, String)> = {
                let mut s = tx.prepare("SELECT entry_id,track_id FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2 ORDER BY position")?;
                let v = s.query_map(params![acct, pid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<_>, _>>()?;
                v
            };
            let mut n = 0;
            for (eid, vid) in rows {
                if let Some(sv) = q.get_mut(vid.as_str()).and_then(|d| d.pop_front()) {
                    tx.execute("UPDATE playlist_entries SET remote_set_video_id=?1 WHERE entry_id=?2", params![sv, eid])?;
                    n += 1;
                }
            }
            tx.commit()?;
            Ok(n)
        })
    }

    // ---- history ------------------------------------------------------------

    pub fn history(&self, acct: i64, limit: i64) -> CoreResult<Vec<HistoryEntry>> {
        self.with(|c| {
            let mut s = c.prepare(&format!(
                "SELECT h.played_label,{TRACK_COLS} FROM history h JOIN tracks t ON t.id=h.track_id
                 WHERE h.account_id=?1 ORDER BY h.position, h.id LIMIT ?2"))?;
            let v = s.query_map(params![acct, limit], |r| Ok(HistoryEntry { played_label: r.get(0)?, track: row_track(r, 1)? }))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    /// Replace remote-sourced history with the first page; local plays are kept.
    pub fn apply_history_first(&self, t: &RefreshToken, items: &[(TrackMeta, Option<String>)], next: Option<&Continuation>) -> CoreResult<bool> {
        self.with(|c| {
            let tx = c.transaction()?;
            if !check_token(&tx, t)? { return Ok(false); }
            tx.execute("DELETE FROM history WHERE account_id=?1 AND source='remote'", [t.account])?;
            for (i, (tr, label)) in items.iter().enumerate() {
                upsert_track(&tx, t.account, tr)?;
                tx.execute("INSERT INTO history(account_id,track_id,position,played_label,source) VALUES(?1,?2,?3,?4,'remote')",
                    params![t.account, tr.id, i as i64, label])?;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), true)?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub fn apply_history_next(&self, t: &RefreshToken, used: &Continuation, items: &[(TrackMeta, Option<String>)], next: Option<&Continuation>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            check_page(&tx, t, used)?;
            let mut pos = next_pos(&tx, "SELECT MAX(position) FROM history WHERE account_id=?1 AND source='remote'", [t.account])?;
            for (tr, label) in items {
                upsert_track(&tx, t.account, tr)?;
                tx.execute("INSERT INTO history(account_id,track_id,position,played_label,source) VALUES(?1,?2,?3,?4,'remote')",
                    params![t.account, tr.id, pos, label])?;
                pos += 1;
            }
            set_fetched(&tx, t.account, &t.scope.key(), cont_str(next), false)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Record a genuine local play (listening-history metadata). Capped.
    pub fn record_local_play(&self, acct: i64, track: &TrackMeta) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            upsert_track(&tx, acct, track)?;
            let min = min_pos(&tx, "SELECT MIN(position) FROM history WHERE account_id=?1", [acct])?;
            tx.execute("INSERT INTO history(account_id,track_id,position,source,played_at) VALUES(?1,?2,?3,'local',?4)",
                params![acct, track.id, min - 1, now_secs()])?;
            tx.execute("DELETE FROM history WHERE account_id=?1 AND source='local' AND id NOT IN
                (SELECT id FROM history WHERE account_id=?1 AND source='local' ORDER BY id DESC LIMIT ?2)", params![acct, LOCAL_HISTORY_MAX])?;
            tx.commit()?;
            Ok(())
        })
    }

    // ---- search -------------------------------------------------------------

    /// Local-first search over items this account has seen (section 16.1).
    pub fn search_local(&self, acct: i64, query: &str, limit: i64) -> CoreResult<SearchResults> {
        if query.trim().is_empty() { return Ok(SearchResults::default()); }
        let limit = limit.max(0) as usize;
        let all = self.with(|c| {
            let mut out = SearchResults::default();
            let mut s = c.prepare(&format!("SELECT {TRACK_COLS} FROM tracks t JOIN seen s ON s.kind='t' AND s.item_id=t.id AND s.account_id=?1 WHERE t.id NOT LIKE 'local:%' ORDER BY t.title"))?;
            out.tracks = s.query_map(params![acct], |r| row_track(r, 0))?.collect::<Result<_, _>>()?;
            let mut s = c.prepare("SELECT a.id,a.playlist_id,a.title,a.artist_name,a.artist_id,a.year,a.cover_url
                FROM albums a JOIN seen s ON s.kind='a' AND s.item_id=a.id AND s.account_id=?1 ORDER BY a.title")?;
            out.albums = s.query_map(params![acct], row_album)?.collect::<Result<_, _>>()?;
            let mut s = c.prepare("SELECT a.id,a.name,a.avatar_url FROM artists a JOIN seen s ON s.kind='r' AND s.item_id=a.id AND s.account_id=?1 ORDER BY a.name")?;
            out.artists = s.query_map(params![acct], |r| Ok(ArtistMeta { id: r.get(0)?, name: r.get(1)?, avatar_url: r.get(2)? }))?.collect::<Result<_, _>>()?;
            let mut s = c.prepare("SELECT id,title,thumbnail_url,track_count,owned FROM playlists WHERE account_id=?1 AND in_library=1 ORDER BY title")?;
            out.playlists = s.query_map(params![acct], row_playlist)?.collect::<Result<_, _>>()?;
            Ok(out)
        })?;
        use crate::find::best;
        let q = query;
        Ok(SearchResults {
            tracks: best(q, all.tracks, limit, |t: &TrackMeta| vec![&t.title, &t.artist_name, t.album_title.as_deref().unwrap_or("")]),
            albums: best(q, all.albums, limit, |a: &AlbumMeta| vec![&a.title, &a.artist_name]),
            artists: best(q, all.artists, limit, |a: &ArtistMeta| vec![&a.name]),
            playlists: best(q, all.playlists, limit, |p: &PlaylistMeta| vec![&p.title]),
            top: None,
        })
    }

    /// Store remote search results as metadata cache for this account.
    pub fn cache_search_results(&self, acct: i64, r: &SearchResults) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            for t in &r.tracks { upsert_track(&tx, acct, t)?; }
            for a in &r.albums { upsert_album(&tx, acct, a)?; }
            for a in &r.artists { upsert_artist(&tx, acct, a)?; }
            tx.commit()?;
            Ok(())
        })
    }

    // ---- search history (max 20, device-local) --------------------------------

    pub fn add_search_history(&self, query: &str) -> CoreResult<()> {
        let q = query.trim();
        if q.is_empty() { return Ok(()); }
        self.with(|c| {
            let tx = c.transaction()?;
            // Column is COLLATE NOCASE, so this dedupes case-insensitively and re-adding moves it to the front.
            tx.execute("DELETE FROM search_history WHERE query=?1", [q])?;
            tx.execute("INSERT INTO search_history(query) VALUES(?1)", [q])?;
            tx.execute("DELETE FROM search_history WHERE id NOT IN (SELECT id FROM search_history ORDER BY id DESC LIMIT ?1)", [SEARCH_HISTORY_MAX])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn search_history(&self) -> CoreResult<Vec<String>> {
        self.with(|c| {
            let mut s = c.prepare("SELECT query FROM search_history ORDER BY id DESC")?;
            let v = s.query_map([], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
            Ok(v)
        })
    }

    /// Remove one remembered query (case-insensitive, column is NOCASE).
    pub fn remove_search_history(&self, query: &str) -> CoreResult<()> {
        self.with(|c| { c.execute("DELETE FROM search_history WHERE query=?1", [query.trim()])?; Ok(()) })
    }

    pub fn clear_search_history(&self) -> CoreResult<()> {
        self.with(|c| { c.execute("DELETE FROM search_history", [])?; Ok(()) })
    }

    // ---- optimistic primitives (each bumps the scope epoch) --------------------

    /// Returns the previous position (None when it was not liked) for rollback.
    pub fn local_set_liked(&self, acct: i64, track: &TrackMeta, liked: bool) -> CoreResult<Option<i64>> {
        self.with(|c| {
            let tx = c.transaction()?;
            let prev: Option<i64> = tx.query_row("SELECT position FROM liked_tracks WHERE account_id=?1 AND track_id=?2",
                params![acct, track.id], |r| r.get(0)).optional()?;
            if liked {
                upsert_track(&tx, acct, track)?;
                if prev.is_none() {
                    let min = min_pos(&tx, "SELECT MIN(position) FROM liked_tracks WHERE account_id=?1", [acct])?;
                    tx.execute("INSERT INTO liked_tracks(account_id,track_id,position) VALUES(?1,?2,?3)", params![acct, track.id, min - 1])?;
                }
            } else {
                tx.execute("DELETE FROM liked_tracks WHERE account_id=?1 AND track_id=?2", params![acct, track.id])?;
            }
            bump_epoch(&tx, acct, "liked")?;
            tx.commit()?;
            Ok(prev)
        })
    }

    pub fn rollback_liked(&self, acct: i64, track: &TrackMeta, prev: Option<i64>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM liked_tracks WHERE account_id=?1 AND track_id=?2", params![acct, track.id])?;
            if let Some(p) = prev {
                tx.execute("INSERT INTO liked_tracks(account_id,track_id,position) VALUES(?1,?2,?3)", params![acct, track.id, p])?;
            }
            bump_epoch(&tx, acct, "liked")?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn local_set_album_saved(&self, acct: i64, album: &AlbumMeta, saved: bool) -> CoreResult<Option<i64>> {
        self.with(|c| {
            let tx = c.transaction()?;
            let prev: Option<i64> = tx.query_row("SELECT position FROM saved_albums WHERE account_id=?1 AND album_id=?2",
                params![acct, album.id], |r| r.get(0)).optional()?;
            if saved {
                upsert_album(&tx, acct, album)?;
                if prev.is_none() {
                    let min = min_pos(&tx, "SELECT MIN(position) FROM saved_albums WHERE account_id=?1", [acct])?;
                    tx.execute("INSERT INTO saved_albums(account_id,album_id,position) VALUES(?1,?2,?3)", params![acct, album.id, min - 1])?;
                }
            } else {
                tx.execute("DELETE FROM saved_albums WHERE account_id=?1 AND album_id=?2", params![acct, album.id])?;
            }
            bump_epoch(&tx, acct, "albums")?;
            tx.commit()?;
            Ok(prev)
        })
    }

    pub fn rollback_album_saved(&self, acct: i64, album: &AlbumMeta, prev: Option<i64>) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM saved_albums WHERE account_id=?1 AND album_id=?2", params![acct, album.id])?;
            if let Some(p) = prev {
                tx.execute("INSERT INTO saved_albums(account_id,album_id,position) VALUES(?1,?2,?3)", params![acct, album.id, p])?;
            }
            bump_epoch(&tx, acct, "albums")?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn snapshot_playlist(&self, acct: i64, pid: &str) -> CoreResult<PlaylistSnapshot> {
        self.with(|c| {
            let row = c.query_row("SELECT title,thumbnail_url,track_count,owned,in_library,position,fetched_at FROM playlists WHERE account_id=?1 AND id=?2",
                params![acct, pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))).optional()?;
            let mut s = c.prepare("SELECT entry_id,position,track_id,remote_set_video_id FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2 ORDER BY position")?;
            let entries = s.query_map(params![acct, pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<Vec<_>, _>>()?;
            Ok(PlaylistSnapshot { playlist_id: pid.to_string(), row, entries })
        })
    }

    /// Restore exactly the snapshotted playlist (row + entries, original entry ids).
    /// A snapshot of a non-existent playlist removes it (rollback of create).
    pub fn restore_playlist(&self, acct: i64, snap: &PlaylistSnapshot) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM playlists WHERE account_id=?1 AND id=?2", params![acct, snap.playlist_id])?;
            if let Some((title, thumb, count, owned, inlib, pos, fetched)) = &snap.row {
                tx.execute("INSERT INTO playlists(account_id,id,title,thumbnail_url,track_count,owned,in_library,position,fetched_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![acct, snap.playlist_id, title, thumb, count, owned, inlib, pos, fetched])?;
                for (eid, p, tid, sv) in &snap.entries {
                    tx.execute("INSERT INTO playlist_entries(entry_id,account_id,playlist_id,position,track_id,remote_set_video_id) VALUES(?1,?2,?3,?4,?5,?6)",
                        params![eid, acct, snap.playlist_id, p, tid, sv])?;
                }
            }
            bump_epoch(&tx, acct, &Scope::Playlist(snap.playlist_id.clone()).key())?;
            bump_epoch(&tx, acct, "playlists")?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn local_create_playlist(&self, acct: i64, id: &str, title: &str) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            let min = min_pos(&tx, "SELECT MIN(position) FROM playlists WHERE account_id=?1", [acct])?;
            upsert_playlist(&tx, acct, &PlaylistMeta { id: id.into(), title: title.into(), thumbnail_url: None, track_count: Some(0), owned: true }, min - 1)?;
            bump_epoch(&tx, acct, "playlists")?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Swap a provisional local id for the id the service assigned.
    pub fn rename_playlist_id(&self, acct: i64, old: &str, new: &str) -> CoreResult<()> {
        self.with(|c| {
            c.execute("UPDATE playlists SET id=?3 WHERE account_id=?1 AND id=?2", params![acct, old, new])?;
            Ok(())
        })
    }

    pub fn local_rename_playlist(&self, acct: i64, id: &str, title: &str) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            let n = tx.execute("UPDATE playlists SET title=?3 WHERE account_id=?1 AND id=?2", params![acct, id, title])?;
            if n == 0 { return Err(CoreError::NotFound("playlist")); }
            bump_epoch(&tx, acct, "playlists")?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn local_delete_playlist(&self, acct: i64, id: &str) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            tx.execute("DELETE FROM playlists WHERE account_id=?1 AND id=?2", params![acct, id])?;
            bump_epoch(&tx, acct, "playlists")?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Append a track as a new entry. Returns its local entry id.
    pub fn local_add_entry(&self, acct: i64, pid: &str, track: &TrackMeta) -> CoreResult<i64> {
        self.with(|c| {
            let tx = c.transaction()?;
            upsert_track(&tx, acct, track)?;
            let pos = next_pos(&tx, "SELECT MAX(position) FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2", params![acct, pid])?;
            tx.execute("INSERT INTO playlist_entries(account_id,playlist_id,position,track_id) VALUES(?1,?2,?3,?4)", params![acct, pid, pos, track.id])
                .map_err(|_| CoreError::NotFound("playlist"))?;
            let id = tx.last_insert_rowid();
            tx.execute("UPDATE playlists SET track_count=COALESCE(track_count,0)+1 WHERE account_id=?1 AND id=?2", params![acct, pid])?;
            bump_epoch(&tx, acct, &Scope::Playlist(pid.into()).key())?;
            tx.commit()?;
            Ok(id)
        })
    }

    pub fn set_entry_remote_id(&self, entry_id: i64, set_video_id: &str) -> CoreResult<()> {
        self.with(|c| { c.execute("UPDATE playlist_entries SET remote_set_video_id=?2 WHERE entry_id=?1", params![entry_id, set_video_id])?; Ok(()) })
    }

    /// Remove exactly one entry (by local entry id), never other occurrences of the song.
    pub fn local_remove_entry(&self, acct: i64, pid: &str, entry_id: i64) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            let n = tx.execute("DELETE FROM playlist_entries WHERE entry_id=?1 AND account_id=?2 AND playlist_id=?3", params![entry_id, acct, pid])?;
            if n == 0 { return Err(CoreError::NotFound("playlist entry")); }
            renumber(&tx, acct, pid)?;
            tx.execute("UPDATE playlists SET track_count=MAX(COALESCE(track_count,1)-1,0) WHERE account_id=?1 AND id=?2", params![acct, pid])?;
            bump_epoch(&tx, acct, &Scope::Playlist(pid.into()).key())?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Move an entry to `new_index` (0-based, clamped).
    pub fn local_move_entry(&self, acct: i64, pid: &str, entry_id: i64, new_index: usize) -> CoreResult<()> {
        self.with(|c| {
            let tx = c.transaction()?;
            let mut ids = entry_ids(&tx, acct, pid)?;
            let from = ids.iter().position(|&i| i == entry_id).ok_or(CoreError::NotFound("playlist entry"))?;
            ids.remove(from);
            ids.insert(new_index.min(ids.len()), entry_id);
            write_order(&tx, &ids)?;
            bump_epoch(&tx, acct, &Scope::Playlist(pid.into()).key())?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Drop all cached private data for an account (sign-out / account switch).
    pub fn purge_account(&self, acct: i64) -> CoreResult<()> {
        if acct == crate::db::GUEST_ACCOUNT { return Ok(()); }
        self.with(|c| {
            let tx = c.transaction()?;
            for t in ["seen", "playlist_entries", "playlists", "liked_tracks", "saved_albums", "saved_artists", "history", "fetch_state"] {
                tx.execute(&format!("DELETE FROM {t} WHERE account_id=?1"), [acct])?;
            }
            tx.execute("DELETE FROM settings WHERE key=?1", [format!("home:{acct}")])?;
            tx.commit()?;
            Ok(())
        })
    }
}

fn entry_ids(c: &Connection, acct: i64, pid: &str) -> CoreResult<Vec<i64>> {
    let mut s = c.prepare("SELECT entry_id FROM playlist_entries WHERE account_id=?1 AND playlist_id=?2 ORDER BY position")?;
    let v = s.query_map(params![acct, pid], |r| r.get(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(v)
}

fn write_order(c: &Connection, ids: &[i64]) -> CoreResult<()> {
    for (i, id) in ids.iter().enumerate() {
        c.execute("UPDATE playlist_entries SET position=?2 WHERE entry_id=?1", params![id, i as i64])?;
    }
    Ok(())
}

fn renumber(c: &Connection, acct: i64, pid: &str) -> CoreResult<()> {
    let ids = entry_ids(c, acct, pid)?;
    write_order(c, &ids)
}
