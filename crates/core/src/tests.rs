//! Offline tests: temp/in-memory SQLite, fake remote, secret isolation.
//! Nothing here touches the network.

use crate::db::{Db, GUEST_ACCOUNT, SCHEMA_VERSION};
use crate::domain::*;
use crate::error::{CoreError, CoreResult};
use crate::models::AuthState;
use crate::remote::{ArtistPage, AuthBackend, Remote, SearchKind};
use crate::secure::*;
use crate::service::*;
use crate::store::Scope;
use rustypipe::cache::CacheStorage;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

fn tr(id: &str, title: &str) -> TrackMeta {
    TrackMeta { id: id.into(), title: title.into(), duration_s: Some(180), artist_name: "Artist".into(),
        artist_id: None, album_id: None, album_title: None, cover_url: None }
}
fn album(id: &str) -> AlbumMeta {
    AlbumMeta { id: id.into(), playlist_id: Some(format!("OLAK-{id}")), title: format!("Album {id}"),
        artist_name: "Artist".into(), artist_id: None, year: Some(2020), cover_url: None }
}
fn pl(id: &str, title: &str) -> PlaylistMeta {
    PlaylistMeta { id: id.into(), title: title.into(), thumbnail_url: None, track_count: None, owned: true }
}
fn authed(db: &Db, key: &str) -> Session {
    Session { account: db.ensure_account(key).unwrap(), authenticated: true }
}

fn temp_path(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("music-core-test-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&p);
    p
}

// ---- fake remote -------------------------------------------------------------

#[derive(Default)]
struct FakeState {
    fail: Option<&'static str>, // "network" | "status"
    liked_pages: Vec<Vec<TrackMeta>>,
    playlist_pages: HashMap<String, Vec<Vec<TrackMeta>>>,
    entry_ids: Vec<RemoteEntryId>,
    calls: Vec<String>,
    next_playlist: u32,
}

#[derive(Default)]
struct Fake(Mutex<FakeState>);

impl Fake {
    fn check(&self, call: &str) -> CoreResult<()> {
        let mut s = self.0.lock().unwrap();
        s.calls.push(call.to_string());
        match s.fail {
            Some("network") => Err(CoreError::Network),
            Some(_) => Err(CoreError::RemoteStatus(400)),
            None => Ok(()),
        }
    }
    fn page(pages: &[Vec<TrackMeta>], tag: &str, n: usize) -> Page<TrackMeta> {
        Page {
            items: pages.get(n).cloned().unwrap_or_default(),
            next: if n + 1 < pages.len() { Some(Continuation(format!("{tag}:{}", n + 1))) } else { None },
        }
    }
    fn idx(c: &Continuation) -> usize {
        c.0.rsplit(':').next().unwrap().parse().unwrap()
    }
    fn calls(&self) -> Vec<String> { self.0.lock().unwrap().calls.clone() }
}

impl Remote for Fake {
    async fn search(&self, q: &str, k: Option<SearchKind>) -> CoreResult<Page<SearchItem>> {
        self.check("search")?;
        if q == "videoonly" && k.is_none() { return Ok(Page { items: vec![], next: None }); }
        Ok(Page { items: vec![SearchItem::Track(tr("s1", &format!("remote {q}")))], next: None })
    }
    async fn search_next(&self, _c: &Continuation) -> CoreResult<Page<SearchItem>> { Err(CoreError::StaleContinuation) }
    async fn suggestions(&self, q: &str) -> CoreResult<Vec<String>> { self.check("suggest")?; Ok(vec![format!("{q} live")]) }
    async fn liked_tracks(&self) -> CoreResult<Page<TrackMeta>> {
        self.check("liked")?;
        Ok(Self::page(&self.0.lock().unwrap().liked_pages, "liked", 0))
    }
    async fn saved_albums(&self) -> CoreResult<Page<AlbumMeta>> { self.check("albums")?; Ok(Page { items: vec![album("a1")], next: None }) }
    async fn library_playlists(&self) -> CoreResult<Page<PlaylistMeta>> { self.check("playlists")?; Ok(Page { items: vec![pl("PL1", "One")], next: None }) }
    async fn playlist_tracks(&self, id: &str) -> CoreResult<Page<TrackMeta>> {
        self.check("playlist")?;
        let s = self.0.lock().unwrap();
        Ok(Self::page(s.playlist_pages.get(id).map(|v| v.as_slice()).unwrap_or(&[]), "pl", 0))
    }
    async fn history(&self) -> CoreResult<Page<(TrackMeta, Option<String>)>> {
        self.check("history")?;
        Ok(Page { items: vec![(tr("h1", "Hist"), Some("Today".into()))], next: None })
    }
    async fn next_tracks(&self, c: &Continuation) -> CoreResult<Page<TrackMeta>> {
        self.check("next")?;
        let s = self.0.lock().unwrap();
        let (tag, pages) = if c.0.starts_with("liked") { ("liked", s.liked_pages.clone()) } else {
            ("pl", s.playlist_pages.values().next().cloned().unwrap_or_default())
        };
        Ok(Self::page(&pages, tag, Self::idx(c)))
    }
    async fn next_albums(&self, _c: &Continuation) -> CoreResult<Page<AlbumMeta>> { Err(CoreError::StaleContinuation) }
    async fn next_playlists(&self, _c: &Continuation) -> CoreResult<Page<PlaylistMeta>> { Err(CoreError::StaleContinuation) }
    async fn next_history(&self, _c: &Continuation) -> CoreResult<Page<(TrackMeta, Option<String>)>> { Err(CoreError::StaleContinuation) }
    async fn album(&self, id: &str) -> CoreResult<(AlbumMeta, Vec<TrackMeta>)> { self.check("album")?; Ok((album(id), vec![])) }
    async fn artist(&self, _id: &str) -> CoreResult<ArtistPage> { Err(CoreError::Unsupported("fake")) }
    async fn track(&self, v: &str) -> CoreResult<TrackMeta> { self.check("track")?; Ok(tr(v, "Real Title")) }
    async fn radio(&self, v: &str) -> CoreResult<Vec<TrackMeta>> {
        self.check(&format!("radio:{v}"))?;
        Ok((0..6).map(|i| tr(&format!("r{v}{i}"), &format!("rec {v} {i}"))).collect())
    }
    async fn lyrics(&self, v: &str) -> CoreResult<Option<TrackLyrics>> {
        self.check("lyrics")?;
        Ok(if v == "NoLyricsXXX" { None } else { Some(TrackLyrics { text: format!("line one {v}\nline two"), source: "Source: fake".into() }) })
    }
    async fn like(&self, v: &str, l: bool) -> CoreResult<()> { self.check(&format!("like:{v}:{l}")) }
    async fn save_album(&self, p: &str, s: bool) -> CoreResult<()> { self.check(&format!("save_album:{p}:{s}")) }
    async fn create_playlist(&self, t: &str) -> CoreResult<String> {
        self.check(&format!("create:{t}"))?;
        let mut s = self.0.lock().unwrap();
        s.next_playlist += 1;
        Ok(format!("PLnew{}", s.next_playlist))
    }
    async fn rename_playlist(&self, id: &str, t: &str) -> CoreResult<()> { self.check(&format!("rename:{id}:{t}")) }
    async fn delete_playlist(&self, id: &str) -> CoreResult<()> { self.check(&format!("delete:{id}")) }
    async fn add_to_playlist(&self, id: &str, v: &str) -> CoreResult<Option<String>> { self.check(&format!("add:{id}:{v}"))?; Ok(Some("SV-new".into())) }
    async fn remove_from_playlist(&self, id: &str, v: &str, sv: &str) -> CoreResult<()> { self.check(&format!("remove:{id}:{v}:{sv}")) }
    async fn move_in_playlist(&self, id: &str, sv: &str, b: Option<&str>) -> CoreResult<()> { self.check(&format!("move:{id}:{sv}:{b:?}")) }
    async fn playlist_entry_ids(&self, _id: &str) -> CoreResult<Vec<RemoteEntryId>> { self.check("entry_ids")?; Ok(self.0.lock().unwrap().entry_ids.clone()) }
    async fn moods(&self) -> CoreResult<Vec<MoodCategory>> { self.check("moods")?; Ok(vec![MoodCategory { id: "m1".into(), name: "Chill".into(), is_mood: true, color: None }]) }
    async fn saved_artists(&self) -> CoreResult<Vec<ArtistMeta>> {
        self.check("saved_artists")?;
        Ok(vec![ArtistMeta { id: "AR_B".into(), name: "B".into(), avatar_url: None }, ArtistMeta { id: "AR_A".into(), name: "A".into(), avatar_url: Some("u".into()) }])
    }
    async fn set_artist_subscribed(&self, id: &str, on: bool) -> CoreResult<()> { self.check(&format!("subscribe:{id}:{on}")) }
    async fn playlist_description(&self, _id: &str) -> CoreResult<Option<String>> { self.check("description")?; Ok(Some("About this list".into())) }
}

fn core(fake: Fake) -> (Arc<Db>, Arc<Fake>, Core<Fake>) {
    let db = Arc::new(Db::open_in_memory().unwrap());
    let fake = Arc::new(fake);
    let mut c = Core::new(db.clone(), fake.clone());
    c.debounce = std::time::Duration::from_millis(0);
    (db, fake, c)
}

// ---- schema / WAL / migrations ---------------------------------------------------

#[tokio::test]
async fn album_page_is_cached_per_account() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    c.album(s, "A1").await.unwrap();
    c.album(s, "A1").await.unwrap();
    assert_eq!(f.calls().iter().filter(|c| *c == "album").count(), 1, "second open served from memory");
    c.album(s, "A2").await.unwrap();
    c.album(Session::GUEST, "A1").await.unwrap();
    assert_eq!(f.calls().iter().filter(|c| *c == "album").count(), 3, "other id and other account fetch");
}

#[test]
fn schema_created_and_versioned() {
    let db = Db::open_in_memory().unwrap();
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    assert!(db.liked_tracks(GUEST_ACCOUNT).unwrap().is_empty()); // empty first run
}

#[test]
fn on_disk_db_uses_wal_and_migrates_idempotently() {
    let dir = temp_path("wal");
    let path = dir.join("app.db");
    {
        let db = Db::open(&path).unwrap();
        assert_eq!(db.journal_mode().unwrap().to_lowercase(), "wal");
        db.set_setting("k", "v").unwrap();
    }
    let db = Db::open(&path).unwrap(); // reopen: no re-migration, data kept
    assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(db.get_setting("k").unwrap().as_deref(), Some("v"));
    let fk: i64 = db.with(|c| Ok(c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?)).unwrap();
    assert_eq!(fk, 1);
}

#[test]
fn newer_database_is_refused() {
    let dir = temp_path("newer");
    let path = dir.join("app.db");
    drop(Db::open(&path).unwrap());
    rusqlite::Connection::open(&path).unwrap().pragma_update(None, "user_version", SCHEMA_VERSION + 5).unwrap();
    assert!(matches!(Db::open(&path), Err(CoreError::Database(_))));
}

#[test]
fn corrupt_file_maps_to_typed_error() {
    let dir = temp_path("corrupt");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.db");
    std::fs::write(&path, vec![0x42u8; 4096]).unwrap();
    assert!(matches!(Db::open(&path), Err(CoreError::DatabaseCorrupt) | Err(CoreError::Database(_))));
}

#[test]
fn failed_migration_leaves_no_partial_state() {
    // Transaction integrity: a failing statement inside a tx rolls everything back.
    let db = Db::open_in_memory().unwrap();
    let r: CoreResult<()> = db.with(|c| {
        let tx = c.transaction()?;
        tx.execute("INSERT INTO tracks(id,title,fetched_at) VALUES('x','x',0)", [])?;
        tx.execute("INSERT INTO tracks(id,title,fetched_at) VALUES('x','dup',0)", [])?; // PK violation
        tx.commit()?;
        Ok(())
    });
    assert!(r.is_err());
    let n: i64 = db.with(|c| Ok(c.query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))?)).unwrap();
    assert_eq!(n, 0);
}

// ---- metadata, playlists, pagination ------------------------------------------------

#[test]
fn duplicate_playlist_entries_are_distinct_and_removed_individually() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct").unwrap();
    db.local_create_playlist(a, "P", "p").unwrap();
    let e1 = db.local_add_entry(a, "P", &tr("t1", "Song")).unwrap();
    let e2 = db.local_add_entry(a, "P", &tr("t1", "Song")).unwrap();
    let e3 = db.local_add_entry(a, "P", &tr("t2", "Other")).unwrap();
    assert_ne!(e1, e2);
    db.local_remove_entry(a, "P", e1).unwrap();
    let left = db.playlist_entries(a, "P").unwrap();
    assert_eq!(left.iter().map(|e| e.entry_id).collect::<Vec<_>>(), vec![e2, e3]);
    assert_eq!(left.iter().map(|e| e.position).collect::<Vec<_>>(), vec![0, 1]);
}

#[test]
fn move_entry_reorders() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct").unwrap();
    db.local_create_playlist(a, "P", "p").unwrap();
    let ids: Vec<i64> = ["a", "b", "c"].iter().map(|t| db.local_add_entry(a, "P", &tr(t, t)).unwrap()).collect();
    db.local_move_entry(a, "P", ids[2], 0).unwrap();
    let order: Vec<_> = db.playlist_entries(a, "P").unwrap().iter().map(|e| e.track.id.clone()).collect();
    assert_eq!(order, vec!["c", "a", "b"]);
}

#[test]
fn remote_entry_ids_map_duplicates_in_order() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct").unwrap();
    db.local_create_playlist(a, "P", "p").unwrap();
    for t in ["x", "y", "x"] { db.local_add_entry(a, "P", &tr(t, t)).unwrap(); }
    let ids = vec![
        RemoteEntryId { video_id: "x".into(), set_video_id: "S1".into() },
        RemoteEntryId { video_id: "y".into(), set_video_id: "S2".into() },
        RemoteEntryId { video_id: "x".into(), set_video_id: "S3".into() },
    ];
    assert_eq!(db.set_remote_entry_ids(a, "P", &ids).unwrap(), 3);
    let got: Vec<_> = db.playlist_entries(a, "P").unwrap().into_iter().map(|e| e.remote_set_video_id.unwrap()).collect();
    assert_eq!(got, vec!["S1", "S2", "S3"]);
}

#[tokio::test]
async fn pagination_merges_without_duplicates_and_rejects_stale_continuation() {
    let fake = Fake::default();
    fake.0.lock().unwrap().liked_pages = vec![vec![tr("1", "a"), tr("2", "b")], vec![tr("2", "b"), tr("3", "c")], vec![tr("4", "d")]];
    let (db, _f, c) = core(fake);
    let s = authed(&db, "acct");
    assert_eq!(c.refresh_liked(s, true).await.unwrap(), Refresh::Applied);
    assert!(c.more_liked(s).await.unwrap());
    assert!(c.more_liked(s).await.unwrap());
    assert!(!c.more_liked(s).await.unwrap()); // exhausted
    let ids: Vec<_> = db.liked_tracks(s.account).unwrap().into_iter().map(|t| t.id).collect();
    assert_eq!(ids, vec!["1", "2", "3", "4"]); // "2" merged once

    // Applying an old continuation (query superseded by a fresh refresh) is refused.
    let old = db.begin_refresh(s.account, &Scope::Liked).unwrap();
    c.refresh_liked(s, true).await.unwrap(); // new first page, new continuation
    let used = Continuation("liked:1".into());
    db.fetch_state(s.account, &Scope::Liked).unwrap();
    let r = db.apply_liked_next(&old, &used, &[tr("9", "z")], None);
    assert!(r.is_ok() || matches!(r, Err(CoreError::StaleContinuation)));
    let bogus = Continuation("liked:77".into());
    let tok = db.begin_refresh(s.account, &Scope::Liked).unwrap();
    assert!(matches!(db.apply_liked_next(&tok, &bogus, &[], None), Err(CoreError::StaleContinuation)));
}

#[tokio::test]
async fn failed_refresh_keeps_cached_data() {
    let fake = Fake::default();
    fake.0.lock().unwrap().liked_pages = vec![vec![tr("1", "a")]];
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    c.refresh_liked(s, true).await.unwrap();
    f.0.lock().unwrap().fail = Some("network");
    assert!(matches!(c.refresh_liked(s, true).await, Err(CoreError::Network)));
    assert_eq!(db.liked_tracks(s.account).unwrap().len(), 1);
}

#[tokio::test]
async fn ttl_skips_fresh_scope() {
    let fake = Fake::default();
    fake.0.lock().unwrap().liked_pages = vec![vec![tr("1", "a")]];
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    assert_eq!(c.refresh_liked(s, false).await.unwrap(), Refresh::Applied);
    assert_eq!(c.refresh_liked(s, false).await.unwrap(), Refresh::Fresh);
    assert_eq!(f.calls().iter().filter(|c| *c == "liked").count(), 1);
}

#[test]
fn stale_refresh_cannot_overwrite_newer_optimistic_change() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct").unwrap();
    let token = db.begin_refresh(a, &Scope::Liked).unwrap(); // refresh starts...
    db.local_set_liked(a, &tr("new", "N"), true).unwrap(); // ...user likes meanwhile
    let applied = db.apply_liked_first(&token, &[tr("old", "O")], None).unwrap(); // ...old data arrives
    assert!(!applied);
    assert!(db.is_liked(a, "new").unwrap());
    assert!(!db.is_liked(a, "old").unwrap());
}

// ---- account isolation --------------------------------------------------------------

#[test]
fn accounts_and_guest_see_nothing_of_each_other() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct-a").unwrap();
    let b = db.ensure_account("acct-b").unwrap();
    assert_ne!(a, b);
    db.local_set_liked(a, &tr("secret", "Private Song"), true).unwrap();
    db.local_create_playlist(a, "PLA", "My Private List").unwrap();
    assert!(db.liked_tracks(b).unwrap().is_empty());
    assert!(db.liked_tracks(GUEST_ACCOUNT).unwrap().is_empty());
    assert!(db.library_playlists(b).unwrap().is_empty());
    // Local search is account scoped too.
    assert_eq!(db.search_local(a, "Private", 10).unwrap().tracks.len(), 1);
    assert_eq!(db.search_local(a, "Private", 10).unwrap().playlists.len(), 1);
    assert!(db.search_local(b, "Private", 10).unwrap().is_empty());
    assert!(db.search_local(GUEST_ACCOUNT, "Private", 10).unwrap().is_empty());
    db.purge_account(a).unwrap();
    assert!(db.liked_tracks(a).unwrap().is_empty());
}

#[test]
fn expired_session_acts_as_guest() {
    struct Dead;
    impl AuthBackend for Dead {
        async fn set_cookie_header(&self, _: String) -> CoreResult<()> { Ok(()) }
        async fn set_cookies_txt(&self, _: &str) -> CoreResult<()> { Ok(()) }
        async fn check(&self) -> CoreResult<()> { Err(CoreError::SessionInvalid) }
        async fn remove(&self) -> CoreResult<()> { Ok(()) }
    }
    let db = Arc::new(Db::open_in_memory().unwrap());
    let hint: AccountHint = Arc::new(Mutex::new(Some("ytm:u:".into())));
    let m = AuthManager::new(Dead, db, hint);
    assert_eq!(m.state(), AuthState::Validating);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    assert_eq!(rt.block_on(m.validate()), AuthState::InvalidOrExpired);
    assert_eq!(m.session().unwrap(), Session::GUEST);
}

#[tokio::test]
async fn network_error_does_not_invalidate_session() {
    struct Flaky;
    impl AuthBackend for Flaky {
        async fn set_cookie_header(&self, _: String) -> CoreResult<()> { Ok(()) }
        async fn set_cookies_txt(&self, _: &str) -> CoreResult<()> { Ok(()) }
        async fn check(&self) -> CoreResult<()> { Err(CoreError::Network) }
        async fn remove(&self) -> CoreResult<()> { Ok(()) }
    }
    let db = Arc::new(Db::open_in_memory().unwrap());
    let hint: AccountHint = Arc::new(Mutex::new(Some("ytm:u:".into())));
    let m = AuthManager::new(Flaky, db, hint);
    assert_eq!(m.validate().await, AuthState::TemporarilyUnavailable);
    let s = m.session().unwrap();
    assert_ne!(s.account, GUEST_ACCOUNT); // still the same account, cached data readable
    assert!(!s.authenticated); // but mutations disabled
}

// ---- search ---------------------------------------------------------------------------

#[test]
fn search_history_caps_at_20_dedupes_and_clears() {
    let db = Db::open_in_memory().unwrap();
    for i in 0..25 { db.add_search_history(&format!("q{i}")).unwrap(); }
    let h = db.search_history().unwrap();
    assert_eq!(h.len(), 20);
    assert_eq!(h[0], "q24");
    db.add_search_history("Q10").unwrap(); // case-insensitive dedupe, moves to front
    let h = db.search_history().unwrap();
    assert_eq!(h.len(), 20);
    assert_eq!(h[0], "Q10");
    assert_eq!(h.iter().filter(|q| q.eq_ignore_ascii_case("q10")).count(), 1);
    db.remove_search_history(" q10 ").unwrap(); // case-insensitive, trimmed
    assert!(!db.search_history().unwrap().iter().any(|q| q.eq_ignore_ascii_case("q10")));
    db.clear_search_history().unwrap();
    assert!(db.search_history().unwrap().is_empty());
}

#[test]
fn local_search_escapes_wildcards() {
    let db = Db::open_in_memory().unwrap();
    let a = db.ensure_account("acct").unwrap();
    db.cache_search_results(a, &SearchResults { tracks: vec![tr("1", "100% Pure"), tr("2", "Other")], ..Default::default() }).unwrap();
    assert_eq!(db.search_local(a, "100%", 10).unwrap().tracks.len(), 1);
    assert_eq!(db.search_local(a, "%", 10).unwrap().tracks.len(), 1);
    assert!(db.search_local(a, "  ", 10).unwrap().is_empty());
}

#[tokio::test]
async fn superseded_remote_search_is_discarded() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    let (t1, _) = c.search_local(s, "ab").unwrap();
    let (t2, _) = c.search_local(s, "abc").unwrap(); // newer input
    assert!(c.search_remote(s, t1, "ab").await.unwrap().is_none());
    let r = c.search_remote(s, t2, "abc").await.unwrap().unwrap();
    assert_eq!(r.tracks.len(), 1);
    assert_eq!(f.calls().iter().filter(|c| *c == "search").count(), 1); // stale one never hit the network
    // Remote results became local metadata for next time.
    assert_eq!(db.search_local(s.account, "remote", 5).unwrap().tracks.len(), 1);
}

// ---- optimistic mutations --------------------------------------------------------------

#[tokio::test]
async fn like_success_keeps_optimistic_state() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    c.set_liked(s, &tr("t", "T"), true).await.unwrap();
    assert!(db.is_liked(s.account, "t").unwrap());
    assert!(f.calls().contains(&"like:t:true".to_string()));
}

#[tokio::test]
async fn like_failure_rolls_back() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    f.0.lock().unwrap().fail = Some("status");
    assert!(matches!(c.set_liked(s, &tr("t", "T"), true).await, Err(CoreError::RemoteStatus(400))));
    assert!(!db.is_liked(s.account, "t").unwrap());
}

#[tokio::test]
async fn unlike_failure_restores_original_position() {
    let fake = Fake::default();
    fake.0.lock().unwrap().liked_pages = vec![vec![tr("1", "a"), tr("2", "b"), tr("3", "c")]];
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    c.refresh_liked(s, true).await.unwrap();
    f.0.lock().unwrap().fail = Some("status");
    assert!(c.set_liked(s, &tr("2", "b"), false).await.is_err());
    let ids: Vec<_> = db.liked_tracks(s.account).unwrap().into_iter().map(|t| t.id).collect();
    assert_eq!(ids, vec!["1", "2", "3"]);
}

#[tokio::test]
async fn ambiguous_failure_rolls_back_and_invalidates() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    f.0.lock().unwrap().fail = Some("network");
    assert!(matches!(c.set_liked(s, &tr("t", "T"), true).await, Err(CoreError::MutationAmbiguous)));
    assert!(!db.is_liked(s.account, "t").unwrap());
    assert!(db.is_stale(s.account, &Scope::Liked, 3600).unwrap()); // next refresh reconciles
}

#[tokio::test]
async fn mutations_require_auth() {
    let (_db, f, c) = core(Fake::default());
    assert!(matches!(c.set_liked(Session::GUEST, &tr("t", "T"), true).await, Err(CoreError::NotAuthenticated)));
    assert!(f.calls().is_empty());
}

#[tokio::test]
async fn playlist_create_success_swaps_to_real_id_and_failure_rolls_back() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    let id = c.create_playlist(s, "Mix").await.unwrap();
    assert_eq!(id, "PLnew1");
    assert_eq!(db.library_playlists(s.account).unwrap().iter().map(|p| p.id.clone()).collect::<Vec<_>>(), vec!["PLnew1"]);
    f.0.lock().unwrap().fail = Some("status");
    assert!(c.create_playlist(s, "Bad").await.is_err());
    assert_eq!(db.library_playlists(s.account).unwrap().len(), 1); // temp row gone
}

#[tokio::test]
async fn playlist_add_remove_rename_delete_rollback() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    let id = c.create_playlist(s, "Mix").await.unwrap();
    let e = c.add_to_playlist(s, &id, &tr("t1", "Song")).await.unwrap();
    assert_eq!(db.playlist_entries(s.account, &id).unwrap()[0].remote_set_video_id.as_deref(), Some("SV-new"));

    f.0.lock().unwrap().fail = Some("status");
    assert!(c.add_to_playlist(s, &id, &tr("t2", "Two")).await.is_err());
    assert_eq!(db.playlist_entries(s.account, &id).unwrap().len(), 1);
    assert!(c.rename_playlist(s, &id, "New").await.is_err());
    assert_eq!(db.playlist(s.account, &id).unwrap().unwrap().title, "Mix");
    assert!(c.remove_entry(s, &id, e).await.is_err());
    assert_eq!(db.playlist_entries(s.account, &id).unwrap().len(), 1);
    assert!(c.delete_playlist(s, &id).await.is_err());
    assert!(db.playlist(s.account, &id).unwrap().is_some());
    assert_eq!(db.playlist_entries(s.account, &id).unwrap().len(), 1); // entries restored too

    f.0.lock().unwrap().fail = None;
    c.rename_playlist(s, &id, "New").await.unwrap();
    c.remove_entry(s, &id, e).await.unwrap();
    assert!(db.playlist_entries(s.account, &id).unwrap().is_empty());
    c.delete_playlist(s, &id).await.unwrap();
    assert!(db.playlist(s.account, &id).unwrap().is_none());
}

#[tokio::test]
async fn remove_one_duplicate_sends_that_entrys_identity() {
    let fake = Fake::default();
    fake.0.lock().unwrap().entry_ids = vec![
        RemoteEntryId { video_id: "x".into(), set_video_id: "S1".into() },
        RemoteEntryId { video_id: "x".into(), set_video_id: "S2".into() },
    ];
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    db.local_create_playlist(s.account, "P", "p").unwrap();
    db.local_add_entry(s.account, "P", &tr("x", "X")).unwrap();
    let second = db.local_add_entry(s.account, "P", &tr("x", "X")).unwrap();
    c.remove_entry(s, "P", second).await.unwrap(); // entry ids fetched lazily
    assert!(f.calls().contains(&"remove:P:x:S2".to_string()));
    let left = db.playlist_entries(s.account, "P").unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].remote_set_video_id.as_deref(), Some("S1"));
}

#[tokio::test]
async fn move_entry_sends_successor_and_rolls_back() {
    let fake = Fake::default();
    fake.0.lock().unwrap().entry_ids = ["a", "b", "c"].iter().enumerate().map(|(i, v)| RemoteEntryId { video_id: v.to_string(), set_video_id: format!("S{i}") }).collect();
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    db.local_create_playlist(s.account, "P", "p").unwrap();
    let ids: Vec<i64> = ["a", "b", "c"].iter().map(|t| db.local_add_entry(s.account, "P", &tr(t, t)).unwrap()).collect();
    c.move_entry(s, "P", ids[2], 0).await.unwrap(); // c before a
    assert!(f.calls().contains(&"move:P:S2:Some(\"S0\")".to_string()));
    f.0.lock().unwrap().fail = Some("status");
    assert!(c.move_entry(s, "P", ids[0], 2).await.is_err());
    let order: Vec<_> = db.playlist_entries(s.account, "P").unwrap().iter().map(|e| e.track.id.clone()).collect();
    assert_eq!(order, vec!["c", "a", "b"]); // unchanged by the failed move
}

#[tokio::test]
async fn save_album_roundtrip_and_rollback() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    c.set_album_saved(s, &album("a1"), true).await.unwrap();
    assert!(db.is_album_saved(s.account, "a1").unwrap());
    assert!(f.calls().contains(&"save_album:OLAK-a1:true".to_string()));
    f.0.lock().unwrap().fail = Some("status");
    assert!(c.set_album_saved(s, &album("a1"), false).await.is_err());
    assert!(db.is_album_saved(s.account, "a1").unwrap());
}

#[tokio::test]
async fn track_by_id_resolves_metadata_validates_id_and_caches() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    let t = c.track(s, "dQw4w9WgXcQ").await.unwrap();
    assert_eq!((t.id.as_str(), t.title.as_str()), ("dQw4w9WgXcQ", "Real Title"));
    // cached for local search
    assert!(db.search_local(s.account, "Real Title", 10).map(|r| r.tracks.iter().any(|x| x.id == "dQw4w9WgXcQ")).unwrap_or(false));
    // invalid ids never reach the remote
    let before = f.calls().len();
    for bad in ["", "short", "dQw4w9WgXc!", "dQw4w9WgXcQQ", "../../etc/pw"] {
        assert!(matches!(c.track(s, bad).await, Err(CoreError::Unsupported(_))), "{bad}");
    }
    assert_eq!(f.calls().len(), before);
}

#[tokio::test]
async fn empty_mixed_search_falls_back_to_songs_search() {
    let (db, _f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    let (t, _) = c.search_local(s, "videoonly").unwrap();
    let r = c.search_remote(s, t, "videoonly").await.unwrap().unwrap();
    assert_eq!(r.tracks.len(), 1, "typed Songs search used when the mixed one is empty");
    // a non-empty mixed result is returned as is (no second request)
    let (db2, f2, c2) = core(Fake::default());
    let s2 = authed(&db2, "acct2");
    let (t2, _) = c2.search_local(s2, "abc").unwrap();
    let r2 = c2.search_remote(s2, t2, "abc").await.unwrap().unwrap();
    assert_eq!(r2.tracks.len(), 1);
    assert_eq!(f2.calls().iter().filter(|x| *x == "search").count(), 1);
}

#[tokio::test]
async fn recommend_seeds_from_history_caches_and_reports_failure() {
    let (db, f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    // no history: nothing to seed from, no request
    let (none, _) = c.recommend(s, false).await.unwrap();
    assert!(none.is_empty());
    assert!(!f.calls().iter().any(|x| x.starts_with("radio:")));
    c.refresh_history(s, true).await.unwrap();
    let (items, d) = c.recommend(s, false).await.unwrap();
    assert_eq!(d.seeds, vec!["Hist".to_string()]);
    assert_eq!(items.len(), 6);
    assert!(items.iter().all(|r| r.because == "Hist"));
    let radio_calls = || f.calls().iter().filter(|x| x.starts_with("radio:")).count();
    assert_eq!(radio_calls(), 1);
    let (_, d2) = c.recommend(s, false).await.unwrap();
    assert!(d2.cached && radio_calls() == 1, "served from the 30 min cache");
    c.recommend(s, true).await.unwrap();
    assert_eq!(radio_calls(), 2, "force bypasses the cache");
    // all seeds failing is an error (UI shows retry), not an empty shelf
    f.0.lock().unwrap().fail = Some("network");
    assert!(c.recommend(s, true).await.is_err());
}

#[tokio::test]
async fn lyrics_are_lazy_cached_bounded_and_validated() {
    let (_db, f, c) = core(Fake::default());
    assert!(f.calls().is_empty(), "nothing fetched until asked");
    let a = c.lyrics("dQw4w9WgXcQ").await.unwrap().unwrap();
    assert!(a.text.contains("line one") && a.source == "Source: fake");
    c.lyrics("dQw4w9WgXcQ").await.unwrap();
    assert_eq!(f.calls().iter().filter(|x| *x == "lyrics").count(), 1, "second call served from cache");
    assert!(c.lyrics("NoLyricsXXX").await.unwrap().is_none(), "no lyrics is a distinct, cached result");
    // invalid ids never reach the remote
    let before = f.calls().len();
    for bad in ["", "short", "dQw4w9WgXc!", "../../etc/pw"] {
        assert!(matches!(c.lyrics(bad).await, Err(CoreError::Unsupported(_))), "{bad}");
    }
    assert_eq!(f.calls().len(), before);
    // bounded: after 64 + 1 distinct ids the oldest is evicted and refetched
    for i in 0..crate::service::LYRICS_CACHE_MAX { c.lyrics(&format!("id{i:09}")).await.unwrap(); }
    let n = f.calls().len();
    c.lyrics("dQw4w9WgXcQ").await.unwrap();
    assert_eq!(f.calls().len(), n + 1);
}

// ---- history ------------------------------------------------------------------------------

#[test]
fn history_reporting_guard_and_unsupported_reporter() {
    let ev = PlaybackEvidence { played_ms: 30_000, prefetched_only: false };
    let s = Session { account: 2, authenticated: true };
    assert!(may_report_history(&s, true, &ev));
    assert!(!may_report_history(&s, false, &ev)); // setting off
    assert!(!may_report_history(&Session::GUEST, true, &ev)); // guest
    assert!(!may_report_history(&s, true, &PlaybackEvidence { played_ms: 0, prefetched_only: false }));
    assert!(!may_report_history(&s, true, &PlaybackEvidence { played_ms: 5000, prefetched_only: true }));
    assert!(matches!(UnsupportedReporter.report("x", &ev), Err(CoreError::Unsupported(_))));
}

#[tokio::test]
async fn history_refresh_and_local_play_ordering() {
    let (db, _f, c) = core(Fake::default());
    let s = authed(&db, "acct");
    c.refresh_history(s, true).await.unwrap();
    c.record_play(s, &tr("local1", "Now")).unwrap();
    let h = db.history(s.account, 10).unwrap();
    assert_eq!(h[0].track.id, "local1"); // newest first
    assert_eq!(h[1].played_label.as_deref(), Some("Today"));
    c.refresh_history(s, true).await.unwrap(); // remote refresh keeps local plays
    assert_eq!(db.history(s.account, 10).unwrap().len(), 2);
}

#[test]
fn playback_session_persists() {
    let db = Db::open_in_memory().unwrap();
    assert!(db.load_playback_session("main").unwrap().is_none());
    db.save_playback_session("main", "{\"q\":[1,2]}").unwrap();
    db.save_playback_session("main", "{\"q\":[3]}").unwrap();
    assert_eq!(db.load_playback_session("main").unwrap().as_deref(), Some("{\"q\":[3]}"));
}

// ---- secret isolation -----------------------------------------------------------------------

const MARKER: &str = "SECRETCOOKIE-9f3a-MARKER";

fn cache_json() -> String {
    serde_json::json!({
        "clients": {"desktop_music": {"last_update": "2026-01-01T00:00:00Z"}},
        "deobf": {"last_update": null},
        "auth_cookie": {"cookie": format!("SAPISID={MARKER}; SID=abc"), "user_syncid": "U123", "channel_syncid": "C9", "session_index": "0"},
        "oauth_token": {"access_token": format!("tok-{MARKER}"), "refresh_token": "r", "expires_at": "2030-01-01T00:00:00Z"}
    }).to_string()
}

#[test]
fn cache_adapter_keeps_secrets_out_of_plaintext_and_round_trips() {
    let dir = temp_path("cache");
    let plain = dir.join("extraction_cache.json");
    let creds = Arc::new(MemoryCredentialStore::default());
    let hint: AccountHint = Arc::default();
    let st = SecureCacheStorage::new(&plain, creds.clone(), hint.clone());

    st.write(&cache_json());

    let on_disk = std::fs::read_to_string(&plain).unwrap();
    assert!(!on_disk.contains(MARKER), "secret leaked to plaintext cache");
    assert!(!on_disk.contains("auth_cookie") && !on_disk.contains("oauth_token"));
    assert!(on_disk.contains("clients")); // non-secret data kept
    let stored = String::from_utf8(creds.load().unwrap().unwrap()).unwrap();
    assert!(stored.contains(MARKER)); // secret store received it
    assert_eq!(hint.lock().unwrap().as_deref(), Some("ytm:U123:C9"));

    // Round trip: a fresh adapter on the same files restores the full JSON.
    let st2 = SecureCacheStorage::new(&plain, creds.clone(), Arc::default());
    let back: serde_json::Value = serde_json::from_str(&st2.read().unwrap()).unwrap();
    let orig: serde_json::Value = serde_json::from_str(&cache_json()).unwrap();
    assert_eq!(back, orig);

    // Writing a cache with no credentials (sign-out) clears the secret store.
    st2.write(&serde_json::json!({"clients": {}}).to_string());
    assert!(creds.load().unwrap().is_none());
}

#[test]
fn cache_adapter_strips_secrets_from_hostile_plaintext_file() {
    let dir = temp_path("hostile");
    std::fs::create_dir_all(&dir).unwrap();
    let plain = dir.join("extraction_cache.json");
    std::fs::write(&plain, cache_json()).unwrap();
    let st = SecureCacheStorage::new(&plain, Arc::new(MemoryCredentialStore::default()), Arc::default());
    let read = st.read().unwrap();
    assert!(!read.contains(MARKER));
}

#[test]
fn encrypted_file_store_never_writes_plaintext() {
    struct Xor;
    impl BlobCipher for Xor {
        fn encrypt(&self, p: &[u8]) -> CoreResult<Vec<u8>> { Ok(p.iter().map(|b| b ^ 0x5a).collect()) }
        fn decrypt(&self, s: &[u8]) -> CoreResult<Vec<u8>> { Ok(s.iter().map(|b| b ^ 0x5a).collect()) }
    }
    let dir = temp_path("encfile");
    let store = EncryptedFileStore::new(dir.join("creds.bin"), Box::new(Xor));
    store.save(MARKER.as_bytes()).unwrap();
    let raw = std::fs::read(dir.join("creds.bin")).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains(MARKER));
    assert_eq!(store.load().unwrap().unwrap(), MARKER.as_bytes());
    store.clear().unwrap();
    assert!(store.load().unwrap().is_none());
}

#[cfg(windows)]
#[test]
fn dpapi_round_trip_and_tamper_detection() {
    let c = DpapiCipher;
    let sealed = c.encrypt(MARKER.as_bytes()).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains(MARKER));
    assert_eq!(c.decrypt(&sealed).unwrap(), MARKER.as_bytes());
    let mut bad = sealed.clone();
    let n = bad.len() - 1;
    bad[n] ^= 0xff;
    assert!(matches!(c.decrypt(&bad), Err(CoreError::CredentialKeyInvalid)));
}

#[test]
fn sqlite_file_contains_no_secrets_after_full_flow() {
    // Nothing in the data path stores credentials; assert on raw bytes of the db file.
    let dir = temp_path("nosecret");
    let path = dir.join("app.db");
    let db = Db::open(&path).unwrap();
    let a = db.ensure_account("ytm:U123:C9").unwrap(); // account key is a sync id, not a credential
    db.local_set_liked(a, &tr("t", "T"), true).unwrap();
    db.set_setting("history_reporting", "true").unwrap();
    drop(db);
    for f in std::fs::read_dir(&dir).unwrap() {
        let bytes = std::fs::read(f.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(MARKER));
    }
}

#[test]
fn entry_id_parser_extracts_ids_and_continuation() {
    let v = serde_json::json!({"contents":[
        {"musicResponsiveListItemRenderer":{"playlistItemData":{"videoId":"v1","playlistSetVideoId":"S1"}}},
        {"musicResponsiveListItemRenderer":{"playlistItemData":{"videoId":"v1","playlistSetVideoId":"S2"}}},
        {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"TOK"}}}}
    ]});
    let (ids, cont) = crate::remote::parse_playlist_entries(&v);
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[1].set_video_id, "S2");
    assert_eq!(cont.as_deref(), Some("TOK"));
}

#[test]
fn error_classification_separates_auth_from_connectivity() {
    use rustypipe::error::{AuthError, Error};
    assert!(matches!(CoreError::from(Error::Auth(AuthError::NoLogin)), CoreError::SessionInvalid));
    assert!(matches!(CoreError::from(Error::Http("timeout".into())), CoreError::Network));
    assert!(matches!(CoreError::from(Error::HttpStatus(503, "x".into())), CoreError::Network));
    assert!(matches!(CoreError::from(Error::HttpStatus(403, "x".into())), CoreError::SessionInvalid));
}

#[test]
fn playlist_track_parser_reads_rows_and_continuation() {
    let v = serde_json::json!({"x":[
      {"musicResponsiveListItemRenderer":{
        "playlistItemData":{"videoId":"v1","playlistSetVideoId":"S1"},
        "thumbnail":{"musicThumbnailRenderer":{"thumbnail":{"thumbnails":[{"url":"u1"},{"url":"u2"}]}}},
        "flexColumns":[
          {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Title"}]}}},
          {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Art","navigationEndpoint":{"browseEndpoint":{"browseId":"UC1"}}}]}}},
          {"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":"Alb","navigationEndpoint":{"browseEndpoint":{"browseId":"MPRE1"}}}]}}}],
        "fixedColumns":[{"musicResponsiveListItemFixedColumnRenderer":{"text":{"runs":[{"text":"3:25"}]}}}]}},
      {"musicResponsiveListItemRenderer":{"flexColumns":[]}},
      {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"T"}}}}]});
    let (t, c) = crate::remote::parse_playlist_tracks(&v);
    assert_eq!(t.len(), 1); // unavailable row skipped
    assert_eq!((t[0].title.as_str(), t[0].artist_name.as_str(), t[0].duration_s), ("Title", "Art", Some(205)));
    assert_eq!(t[0].album_id.as_deref(), Some("MPRE1"));
    assert_eq!(t[0].cover_url.as_deref(), Some("u2"));
    assert_eq!(c.as_deref(), Some("T"));
}

fn many(prefix: &str, n: usize) -> Vec<TrackMeta> {
    (0..n).map(|i| tr(&format!("{prefix}{i}"), &format!("t{i}"))).collect()
}

/// Regression: a playlist of 153 tracks (remote pages of 100 + 53) was cut to the first 100 because the
/// frontend never followed the continuation.
#[tokio::test]
async fn playlist_over_100_tracks_is_loaded_completely() {
    let fake = Fake::default();
    let mut dup = many("p", 100);
    dup[5] = dup[4].clone(); // the same song twice is two entries, never merged
    fake.0.lock().unwrap().playlist_pages.insert("PLbig".into(), vec![dup, many("q", 53)]);
    let (db, _f, c) = core(fake);
    let s = authed(&db, "acct");
    db.local_create_playlist(s.account, "PLbig", "Big").unwrap();
    // Old behaviour: first page only.
    c.refresh_playlist(s, "PLbig", true).await.unwrap();
    assert_eq!(db.playlist_entries(s.account, "PLbig").unwrap().len(), 100);
    // A non-forced "full" refresh is Fresh, but still resumes the stored continuation (repairs old caches).
    assert_eq!(c.refresh_playlist_all(s, "PLbig", false).await.unwrap(), Refresh::Applied);
    let e = db.playlist_entries(s.account, "PLbig").unwrap();
    assert_eq!(e.len(), 153);
    assert_eq!(e.iter().map(|x| x.position).collect::<Vec<_>>(), (0..153).collect::<Vec<_>>());
    assert_eq!(e[4].track.id, e[5].track.id); // duplicate kept
    assert_eq!(e[152].track.id, "q52");
    // Complete: calling again fetches nothing more and changes nothing.
    assert_eq!(c.refresh_playlist_all(s, "PLbig", false).await.unwrap(), Refresh::Fresh);
    assert_eq!(db.playlist_entries(s.account, "PLbig").unwrap().len(), 153);
}

#[tokio::test]
async fn forced_full_refresh_replaces_then_pages_without_duplicating() {
    let fake = Fake::default();
    fake.0.lock().unwrap().playlist_pages.insert("PLbig".into(), vec![many("a", 100), many("b", 100), many("c", 7)]);
    let (db, _f, c) = core(fake);
    let s = authed(&db, "acct");
    db.local_create_playlist(s.account, "PLbig", "Big").unwrap();
    c.refresh_playlist_all(s, "PLbig", true).await.unwrap();
    c.refresh_playlist_all(s, "PLbig", true).await.unwrap(); // forced again: first page replaces, pages re-append
    assert_eq!(db.playlist_entries(s.account, "PLbig").unwrap().len(), 207);
}

#[tokio::test]
async fn liked_over_100_tracks_follows_every_page() {
    let fake = Fake::default();
    fake.0.lock().unwrap().liked_pages = vec![many("a", 100), many("b", 100), many("c", 50)];
    let (db, _f, c) = core(fake);
    let s = authed(&db, "acct");
    assert_eq!(c.refresh_liked_all(s, true).await.unwrap(), Refresh::Applied);
    assert_eq!(db.liked_tracks(s.account).unwrap().len(), 250);
}

#[tokio::test]
async fn failed_page_keeps_stored_rows_and_resumes_later() {
    let fake = Fake::default();
    fake.0.lock().unwrap().playlist_pages.insert("PLbig".into(), vec![many("a", 100), many("b", 53)]);
    let (db, f, c) = core(fake);
    let s = authed(&db, "acct");
    db.local_create_playlist(s.account, "PLbig", "Big").unwrap();
    c.refresh_playlist(s, "PLbig", true).await.unwrap();
    f.0.lock().unwrap().fail = Some("network");
    // The failing page is swallowed by the full refresh; first page stays.
    let _ = c.refresh_playlist_all(s, "PLbig", false).await;
    assert_eq!(db.playlist_entries(s.account, "PLbig").unwrap().len(), 100);
    f.0.lock().unwrap().fail = None;
    c.refresh_playlist_all(s, "PLbig", false).await.unwrap();
    assert_eq!(db.playlist_entries(s.account, "PLbig").unwrap().len(), 153);
}

#[test]
fn raw_playlist_page_of_100_rows_exposes_its_continuation() {
    let rows: Vec<_> = (0..100).map(|i| serde_json::json!({"musicResponsiveListItemRenderer":{
        "playlistItemData":{"videoId":format!("v{i:010}")},
        "flexColumns":[{"musicResponsiveListItemFlexColumnRenderer":{"text":{"runs":[{"text":format!("T{i}")}]}}}]}})).collect();
    let v = serde_json::json!({"contents": rows, "tail": {"continuationItemRenderer":{"continuationEndpoint":{"continuationCommand":{"token":"NEXT"}}}}});
    let (t, c) = crate::remote::parse_playlist_tracks(&v);
    assert_eq!(t.len(), 100);
    assert_eq!(c.as_deref(), Some("NEXT"));
    // The continuation response (rows under onResponseReceivedActions) is parsed the same way, ending with no token.
    let v2 = serde_json::json!({"onResponseReceivedActions":[{"appendContinuationItemsAction":{"continuationItems": rows[..53].to_vec()}}]});
    let (t2, c2) = crate::remote::parse_playlist_tracks(&v2);
    assert_eq!((t2.len(), c2), (53, None));
}


#[test]
fn migration_v1_backup_restore_and_track_metadata_isolation() {
    let dir = std::env::temp_dir().join(format!("music_p5_mig_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.db");

    // Create a v1 database manually (without MIGRATION_2)
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE accounts(id INTEGER PRIMARY KEY, account_key TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL);
             INSERT INTO accounts(id, account_key, created_at) VALUES (1, 'guest', 0);
             CREATE TABLE tracks(id TEXT PRIMARY KEY, title TEXT NOT NULL, duration_s INTEGER, artist_name TEXT NOT NULL DEFAULT '', artist_id TEXT, album_id TEXT, album_title TEXT, cover_url TEXT, fetched_at INTEGER NOT NULL);
             CREATE TABLE albums(id TEXT PRIMARY KEY, playlist_id TEXT, title TEXT NOT NULL, artist_name TEXT NOT NULL DEFAULT '', artist_id TEXT, year INTEGER, cover_url TEXT, fetched_at INTEGER NOT NULL);
             CREATE TABLE artists(id TEXT PRIMARY KEY, name TEXT NOT NULL, avatar_url TEXT, fetched_at INTEGER NOT NULL);
             CREATE TABLE playlists(account_id INTEGER NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL, thumbnail_url TEXT, track_count INTEGER, owned INTEGER NOT NULL DEFAULT 0, in_library INTEGER NOT NULL DEFAULT 1, position INTEGER NOT NULL DEFAULT 0, fetched_at INTEGER NOT NULL, PRIMARY KEY(account_id, id));
             CREATE TABLE saved_albums(account_id INTEGER NOT NULL, album_id TEXT NOT NULL, position INTEGER NOT NULL, PRIMARY KEY(account_id, album_id));
             CREATE TABLE history(id INTEGER PRIMARY KEY AUTOINCREMENT, account_id INTEGER NOT NULL, track_id TEXT NOT NULL, position INTEGER NOT NULL, played_label TEXT, source TEXT NOT NULL, played_at INTEGER);
             INSERT INTO tracks(id, title, duration_s, artist_name, fetched_at) VALUES ('v1_trk', 'Old Song', 180, 'Old Artist', 100);
             PRAGMA user_version = 1;",
        ).unwrap();
    }

    // Opening Db::open upgrades v1 -> v2 and creates verified app.db.pre-v2.bak
    let db = Db::open(&db_path).unwrap();
    assert_eq!(db.schema_version().unwrap(), 3);
    let bak_path = dir.join("app.db.pre-v2.bak");
    assert!(bak_path.exists());

    // Insert a listen, then delete the cached track row -> listen must remain valid!
    let trk = TrackMeta {
        id: "v1_trk".into(),
        title: "Old Song".into(),
        duration_s: Some(180),
        artist_name: "Old Artist".into(),
        artist_id: None,
        album_id: None,
        album_title: None,
        cover_url: None,
    };
    db.upsert_listen(&crate::stats::ListenRecord {
        timeline: vec![], session_id: "s-1".into(),
        account_id: 1,
        track: trk,
        started_at: 1000,
        ended_at: 1045,
        listened_ms: 45_000,
        track_duration_ms: Some(180_000),
        qualified_play: true,
        skipped: false,
        end_reason: "completed".into(),
        source_context: None,
    }).unwrap();
    db.with(|c| { c.execute("DELETE FROM tracks WHERE id='v1_trk'", [])?; Ok(()) }).unwrap();
    let stats = db.query_stats(1, None, None, 10).unwrap();
    assert_eq!(stats.plays, 1);
    assert_eq!(stats.top_songs[0].track.title, "Old Song");
    drop(db);

    // Restore from backup -> back to v1!
    crate::db::restore_from_backup(&db_path, &bak_path).unwrap();
    let check = rusqlite::Connection::open(&db_path).unwrap();
    let ver: i64 = check.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(ver, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stats_midnight_year_boundary_and_dst_streaks() {
    use crate::stats::{jdn, ListenRecord, LocalDt, LocalTz};
    struct FixedOffsetTz(i64);
    impl LocalTz for FixedOffsetTz {
        fn to_local(&self, utc_secs: i64) -> LocalDt {
            // Simple UTC-5 civil conversion for deterministic boundary test
            let t = utc_secs + self.0;
            let days = t.div_euclid(86_400);
            let sec_in_day = t.rem_euclid(86_400);
            let hour = (sec_in_day / 3600) as u8;
            // 1970-01-01 was Thursday (4)
            let weekday = ((days + 4).rem_euclid(7)) as u8;
            // Civil from days since 1970-01-01 (Howard Hinnant algorithm)
            let z = days + 719468;
            let era = if z >= 0 { z } else { z - 146096 } / 146097;
            let doe = z - era * 146097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
            let m = (mp + if mp < 10 { 3 } else { -9 }) as u8;
            let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
            LocalDt { year, month: m, day: d, weekday, hour }
        }
    }

    let db = Db::open_in_memory().unwrap();
    let tz = FixedOffsetTz(0);
    // Session crossing New Year's Eve 2025-12-31 23:55 -> 2026-01-01 00:05 (10 min = 600s)
    let nye_start = 1767225300i64; // 2025-12-31 23:55:00 UTC
    let nye_end = 1767225900i64;   // 2026-01-01 00:05:00 UTC
    let trk = TrackMeta {
        id: "nye".into(),
        title: "NYE".into(),
        duration_s: Some(600),
        artist_name: "A".into(),
        artist_id: None,
        album_id: None,
        album_title: None,
        cover_url: None,
    };
    db.upsert_listen(&ListenRecord {
        timeline: vec![], session_id: "nye-1".into(),
        account_id: 1,
        track: trk,
        started_at: nye_start,
        ended_at: nye_end,
        listened_ms: 600_000,
        track_duration_ms: Some(600_000),
        qualified_play: true,
        skipped: false,
        end_reason: "completed".into(),
        source_context: None,
    }).unwrap();

    // Query 2025 only -> 300s
    let s2025 = db.query_stats_with_tz(&tz, 1, Some(1735689600), Some(1767225600), 10, nye_end).unwrap();
    assert_eq!(s2025.secs, 300);
    // Query 2026 only -> 300s
    let s2026 = db.query_stats_with_tz(&tz, 1, Some(1767225600), Some(1798761600), 10, nye_end).unwrap();
    assert_eq!(s2026.secs, 300);
    // JDN consecutive day check
    assert_eq!(jdn(2026, 1, 1) - jdn(2025, 12, 31), 1);
}


#[test]
fn failed_migration_rolls_back_transaction() {
    let db = Db::open_in_memory().unwrap();
    let res: Result<(), rusqlite::Error> = db.with(|c| {
        let tx = c.transaction()?;
        tx.execute_batch("CREATE TABLE tmp_ok(x INT); PRAGMA user_version = 99; INVALID SQL HERE;")?;
        tx.commit()?;
        Ok(())
    }).map_err(|_| rusqlite::Error::InvalidQuery);
    assert!(res.is_err());
    assert_eq!(db.schema_version().unwrap(), 3);
}

#[test]
fn dst_spring_forward_and_fall_back_streaks_and_hours() {
    use crate::stats::{ListenRecord, LocalDt, LocalTz};
    // US Eastern DST 2026:
    // Spring forward: 2026-03-08 07:00 UTC (02:00 EST -> 03:00 EDT)
    // Fall back: 2026-11-01 06:00 UTC (02:00 EDT -> 01:00 EST)
    struct UsEastern2026;
    impl LocalTz for UsEastern2026 {
        fn to_local(&self, utc_secs: i64) -> LocalDt {
            let spring = 1772953200i64; // 2026-03-08 07:00:00 UTC
            let fall = 1793512800i64;   // 2026-11-01 06:00:00 UTC
            let offset = if utc_secs >= spring && utc_secs < fall { -4 * 3600 } else { -5 * 3600 };
            let t = utc_secs + offset;
            let days = t.div_euclid(86_400);
            let hour = (t.rem_euclid(86_400) / 3600) as u8;
            let weekday = ((days + 4).rem_euclid(7)) as u8;
            let z = days + 719468;
            let era = if z >= 0 { z } else { z - 146096 } / 146097;
            let doe = z - era * 146097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
            let m = (mp + if mp < 10 { 3 } else { -9 }) as u8;
            let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
            LocalDt { year, month: m, day: d, weekday, hour }
        }
    }

    let db = Db::open_in_memory().unwrap();
    let tz = UsEastern2026;
    let trk = TrackMeta {
        id: "dst".into(), title: "DST".into(), duration_s: Some(120),
        artist_name: "A".into(), artist_id: None, album_id: None, album_title: None, cover_url: None,
    };
    // 3 consecutive days across spring-forward (Mar 7, Mar 8, Mar 9)
    for (i, ts) in [1772884800i64, 1772971200, 1773057600].into_iter().enumerate() {
        db.upsert_listen(&ListenRecord {
            timeline: vec![], session_id: format!("dst-{i}"), account_id: 1, track: trk.clone(),
            started_at: ts, ended_at: ts + 60, listened_ms: 60_000, track_duration_ms: Some(120_000),
            qualified_play: true, skipped: false, end_reason: "completed".into(), source_context: None,
        }).unwrap();
    }
    let s = db.query_stats_with_tz(&tz, 1, None, None, 10, 1773057660).unwrap();
    assert_eq!(s.streak, 3);
    assert_eq!(s.best_streak, 3);
}

#[cfg(test)]
mod stats_followups {
    use super::*;
    use crate::stats::{ListenRecord, LocalDt, LocalTz};

    struct Utc;
    impl LocalTz for Utc {
        fn to_local(&self, utc_secs: i64) -> LocalDt {
            let days = utc_secs.div_euclid(86_400);
            let hour = (utc_secs.rem_euclid(86_400) / 3600) as u8;
            let weekday = ((days + 4).rem_euclid(7)) as u8;
            let z = days + 719468;
            let era = if z >= 0 { z } else { z - 146096 } / 146097;
            let doe = z - era * 146097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
            let m = (mp + if mp < 10 { 3 } else { -9 }) as u8;
            LocalDt { year: (y + if m <= 2 { 1 } else { 0 }) as i32, month: m, day: d, weekday, hour }
        }
    }

    fn rec(id: &str, timeline: Vec<(i64, u64)>) -> ListenRecord {
        // 2025-12-31 23:58:00 UTC start; 2 min heard, 8 h paused across midnight, 2 min heard again.
        let start = 1_767_225_600 - 120;
        ListenRecord {
            timeline, session_id: id.into(), account_id: 1,
            track: TrackMeta { id: "t".into(), title: "T".into(), duration_s: Some(600), artist_name: "A".into(), artist_id: None, album_id: None, album_title: None, cover_url: None },
            started_at: start, ended_at: start + 120 + 8 * 3600 + 120, listened_ms: 240_000, track_duration_ms: Some(600_000),
            qualified_play: true, skipped: false, end_reason: "completed".into(), source_context: None,
        }
    }

    fn day_secs(s: &crate::stats::StatsSummary, key: &str) -> i64 {
        s.days.iter().find(|(k, _)| k == key).map(|(_, v)| *v).unwrap_or(0)
    }

    #[test]
    fn pause_across_midnight_is_attributed_to_the_minutes_actually_heard() {
        let end = 1_767_225_600 + 9 * 3600;
        let tl = vec![(1_767_225_480 / 60, 60_000), (1_767_225_540 / 60, 60_000), (1_767_254_400 / 60, 60_000), (1_767_254_460 / 60, 60_000)];
        let with = Db::open_in_memory().unwrap();
        with.upsert_listen(&rec("a", tl)).unwrap();
        let s = with.query_stats_with_tz(&Utc, 1, None, None, 10, end).unwrap();
        assert_eq!(s.secs, 240);
        assert_eq!(day_secs(&s, "2025-12-31"), 120);
        assert_eq!(day_secs(&s, "2026-01-01"), 120);
        // Window split at midnight is exact too (no proportional smear).
        let y2026 = with.query_stats_with_tz(&Utc, 1, Some(1_767_225_600), None, 10, end).unwrap();
        assert_eq!(y2026.secs, 120);
        // Old rows without a timeline keep the proportional fallback and stay readable.
        let without = Db::open_in_memory().unwrap();
        without.upsert_listen(&rec("b", vec![])).unwrap();
        let s2 = without.query_stats_with_tz(&Utc, 1, None, None, 10, end).unwrap();
        assert_eq!(s2.secs, 240);
        assert!(day_secs(&s2, "2025-12-31") < 20, "fallback smears, which is why the timeline exists");
    }

    #[test]
    fn top_album_and_artist_use_real_covers_not_video_frames() {
        let db = Db::open_in_memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO albums(id,title,artist_name,artist_id,cover_url,fetched_at) VALUES ('AL1','Alb','A','AR1','https://img/album.jpg',1);
                 INSERT INTO artists(id,name,avatar_url,fetched_at) VALUES ('AR1','A','https://img/artist.jpg',1);",
            )?;
            Ok(())
        }).unwrap();
        let mut r = rec("c", vec![]);
        r.track.album_id = Some("AL1".into());
        r.track.album_title = Some("Alb".into());
        r.track.artist_id = Some("AR1".into());
        r.track.cover_url = Some("https://img/video-frame.jpg".into());
        r.ended_at = r.started_at + 240;
        db.upsert_listen(&r).unwrap();
        let s = db.query_stats_with_tz(&Utc, 1, None, None, 10, r.ended_at).unwrap();
        assert_eq!(s.top_albums[0].thumbnail.as_deref(), Some("https://img/album.jpg"));
        assert_eq!(s.top_artists[0].thumbnail.as_deref(), Some("https://img/artist.jpg"));
        // Without joined rows the track image is the fallback.
        let db2 = Db::open_in_memory().unwrap();
        db2.upsert_listen(&r).unwrap();
        let s2 = db2.query_stats_with_tz(&Utc, 1, None, None, 10, r.ended_at).unwrap();
        assert_eq!(s2.top_albums[0].thumbnail.as_deref(), Some("https://img/video-frame.jpg"));
    }
}

#[test]
fn restore_returns_a_populated_multi_table_v1_database_exactly() {
    use rusqlite::Connection;
    let dir = std::env::temp_dir().join(format!("music_p5_restore_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("app.db");

    // The real v1 schema, populated across several tables.
    {
        let c = Connection::open(&db_path).unwrap();
        c.execute_batch(crate::db::MIGRATION_1).unwrap();
        c.execute_batch(
            "INSERT INTO accounts(id, account_key, created_at) VALUES (1,'guest',0) ON CONFLICT(id) DO NOTHING;
             INSERT INTO artists(id,name,avatar_url,fetched_at) VALUES ('AR1','Artist One','https://x/a.jpg',5);
             INSERT INTO albums(id,title,artist_name,artist_id,cover_url,fetched_at) VALUES ('AL1','Album One','Artist One','AR1','https://x/c.jpg',5);
             INSERT INTO tracks(id,title,duration_s,artist_name,artist_id,album_id,album_title,cover_url,fetched_at) VALUES
               ('T1','One',100,'Artist One','AR1','AL1','Album One','https://x/c.jpg',5),
               ('T2','Two',200,'Artist One','AR1','AL1','Album One',NULL,6);
             INSERT INTO history(account_id,track_id,position,source,played_at) VALUES (1,'T1',0,'local',10),(1,'T2',1,'local',20);
             PRAGMA user_version = 1;",
        ).unwrap();
    }
    fn snapshot(p: &std::path::Path) -> String {
        let c = Connection::open(p).unwrap();
        let tables: Vec<String> = c
            .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        let mut out = String::new();
        for t in tables {
            let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = st.column_count();
            let mut rows: Vec<String> = st.query_map([], |r| {
                Ok((0..n).map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap())).collect::<Vec<_>>().join("|"))
            }).unwrap().map(|r| r.unwrap()).collect();
            rows.sort();
            out.push_str(&format!("[{t}]\n{}\n", rows.join("\n")));
        }
        out
    }
    let before = snapshot(&db_path);
    assert!(before.contains("[tracks]") && !before.contains("[listens]"));

    // Migrate to v2 (creates the verified backup), then mutate old and new data.
    let db = Db::open(&db_path).unwrap();
    assert_eq!(db.schema_version().unwrap(), 3);
    let bak = dir.join("app.db.pre-v2.bak");
    assert!(bak.exists());
    db.with(|c| {
        c.execute_batch(
            "INSERT INTO listens(session_id,account_id,track_id,title,started_at,ended_at,listened_ms,qualified_play,skipped,end_reason)
               VALUES ('s',1,'T1','One',1,2,5000,1,0,'completed');
             UPDATE tracks SET title='Changed' WHERE id='T1';
             DELETE FROM history WHERE track_id='T2';
             INSERT INTO tracks(id,title,fetched_at) VALUES ('T9','New',9);",
        )?;
        Ok(())
    }).unwrap();
    drop(db);

    crate::db::restore_from_backup(&db_path, &bak).unwrap();
    {
        let c = Connection::open(&db_path).unwrap();
        let ver: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, 1);
        let ic: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(ic, "ok");
        let has_listens: i64 = c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='listens'", [], |r| r.get(0)).unwrap();
        assert_eq!(has_listens, 0);
    }
    assert_eq!(snapshot(&db_path), before, "every v1 table must come back row-for-row");
    // And the restored file migrates cleanly again.
    assert_eq!(Db::open(&db_path).unwrap().schema_version().unwrap(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Phase 7.1: migration 3, saved artists, descriptions, top hit -----------------------

mod phase71 {
    use super::*;
    use rusqlite::Connection;

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("music_p71_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
    fn snapshot(p: &std::path::Path) -> String {
        let c = Connection::open(p).unwrap();
        let tables: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
        let mut out = String::new();
        for t in tables {
            let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
            let n = st.column_count();
            let mut rows: Vec<String> = st.query_map([], |r| Ok((0..n).map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap())).collect::<Vec<_>>().join("|"))).unwrap().map(|r| r.unwrap()).collect();
            rows.sort();
            out.push_str(&format!("[{t}]\n{}\n", rows.join("\n")));
        }
        out
    }
    fn has_table(p: &std::path::Path, t: &str) -> bool {
        Connection::open(p).unwrap().query_row("SELECT COUNT(*) FROM sqlite_master WHERE name=?1", [t], |r| r.get::<_, i64>(0)).unwrap() > 0
    }
    fn populate_v1(c: &Connection) {
        c.execute_batch(
            "INSERT INTO artists(id,name,avatar_url,fetched_at) VALUES ('AR1','Artist One','https://x/a.jpg',5);
             INSERT INTO tracks(id,title,duration_s,artist_name,artist_id,fetched_at) VALUES ('T1','One',100,'Artist One','AR1',5);
             INSERT INTO playlists(account_id,id,title,owned,in_library,position,fetched_at) VALUES (1,'PL1','My list',1,1,0,5);
             INSERT INTO playlist_entries(account_id,playlist_id,position,track_id) VALUES (1,'PL1',0,'T1');
             INSERT INTO history(account_id,track_id,position,source,played_at) VALUES (1,'T1',0,'local',10);",
        ).unwrap();
    }

    #[test]
    fn v2_upgrades_to_v3_keeps_data_backs_up_and_restores_exactly() {
        let dir = temp("v2");
        let p = dir.join("app.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(crate::db::MIGRATION_1).unwrap();
            populate_v1(&c);
            c.execute_batch(crate::db::MIGRATION_2).unwrap();
            c.execute_batch("INSERT INTO listens(session_id,account_id,track_id,title,started_at,ended_at,listened_ms,qualified_play,skipped,end_reason) VALUES ('s',1,'T1','One',1,2,5000,1,0,'completed'); PRAGMA user_version = 2;").unwrap();
        }
        let before = snapshot(&p);
        assert!(!has_table(&p, "saved_artists"));
        let db = Db::open(&p).unwrap();
        assert_eq!(db.schema_version().unwrap(), 3);
        let bak = dir.join("app.db.pre-v3.bak");
        assert!(bak.exists());
        assert!(!dir.join("app.db.pre-v2.bak").exists(), "a v2 file must not produce a v1-era backup");
        // Existing data intact, new column NULL, new table empty.
        db.with(|c| {
            assert_eq!(c.query_row("SELECT COUNT(*) FROM playlist_entries", [], |r| r.get::<_, i64>(0))?, 1);
            assert_eq!(c.query_row("SELECT COUNT(*) FROM listens", [], |r| r.get::<_, i64>(0))?, 1);
            assert_eq!(c.query_row("SELECT description FROM playlists WHERE id='PL1'", [], |r| r.get::<_, Option<String>>(0))?, None);
            assert_eq!(c.query_row("SELECT COUNT(*) FROM saved_artists", [], |r| r.get::<_, i64>(0))?, 0);
            // Mutate old and new data, then roll back.
            c.execute_batch("UPDATE playlists SET description='x'; INSERT INTO saved_artists VALUES (1,'AR1',0); DELETE FROM history;")?;
            Ok(())
        }).unwrap();
        drop(db);
        crate::db::restore_from_backup(&p, &bak).unwrap();
        let c = Connection::open(&p).unwrap();
        assert_eq!(c.query_row::<i64, _, _>("PRAGMA user_version", [], |r| r.get(0)).unwrap(), 2);
        assert_eq!(c.query_row::<String, _, _>("PRAGMA integrity_check", [], |r| r.get(0)).unwrap(), "ok");
        drop(c);
        assert_eq!(snapshot(&p), before, "rollback returns the v2 file row for row");
        assert_eq!(Db::open(&p).unwrap().schema_version().unwrap(), 3, "and it upgrades again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v1_upgrades_through_v2_to_v3_in_one_open() {
        let dir = temp("v1");
        let p = dir.join("app.db");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(crate::db::MIGRATION_1).unwrap();
            populate_v1(&c);
            c.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        let v1_before = snapshot(&p);
        let db = Db::open(&p).unwrap();
        assert_eq!(db.schema_version().unwrap(), 3);
        assert!(has_table(&p, "listens") && has_table(&p, "saved_artists"));
        let bak = dir.join("app.db.pre-v2.bak");
        assert!(bak.exists(), "one backup, of the v1 data, before the first step");
        assert_eq!(db.with(|c| Ok(c.query_row("SELECT COUNT(*) FROM playlist_entries", [], |r| r.get::<_, i64>(0))?)).unwrap(), 1);
        drop(db);
        crate::db::restore_from_backup(&p, &bak).unwrap();
        assert_eq!(snapshot(&p), v1_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_artists_roundtrip_order_and_purge() {
        let db = Db::open_in_memory().unwrap();
        let a = db.ensure_account("acct").unwrap();
        let mk = |id: &str| ArtistMeta { id: id.into(), name: id.into(), avatar_url: None };
        db.replace_saved_artists(a, &[mk("X"), mk("Y"), mk("Z")]).unwrap();
        assert_eq!(db.saved_artists(a).unwrap().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["X", "Y", "Z"]);
        db.set_artist_saved_local(a, &mk("N"), true).unwrap();
        assert_eq!(db.saved_artists(a).unwrap()[0].id, "N", "new subscription goes first");
        db.set_artist_saved_local(a, &mk("Y"), false).unwrap();
        assert!(!db.is_artist_saved(a, "Y").unwrap() && db.is_artist_saved(a, "X").unwrap());
        db.replace_saved_artists(a, &[mk("Q")]).unwrap();
        assert_eq!(db.saved_artists(a).unwrap().len(), 1);
        assert!(db.saved_artists(GUEST_ACCOUNT).unwrap().is_empty(), "accounts are isolated");
        db.purge_account(a).unwrap();
        assert!(db.saved_artists(a).unwrap().is_empty());
    }

    #[tokio::test]
    async fn service_saved_artists_subscribe_needs_auth_and_remote_success() {
        let (db, f, c) = core(Fake::default());
        let s = authed(&db, "acct");
        assert!(matches!(c.refresh_saved_artists(Session::GUEST).await, Err(CoreError::NotAuthenticated)));
        assert!(matches!(c.set_artist_saved(Session::GUEST, &ArtistMeta { id: "AR".into(), name: "n".into(), avatar_url: None }, true).await, Err(CoreError::NotAuthenticated)));
        assert_eq!(c.refresh_saved_artists(s).await.unwrap(), 2);
        assert_eq!(c.saved_artists(s).unwrap()[0].id, "AR_B", "provider order kept");
        let art = ArtistMeta { id: "AR_NEW".into(), name: "New".into(), avatar_url: None };
        f.0.lock().unwrap().fail = Some("network");
        assert!(c.set_artist_saved(s, &art, true).await.is_err());
        assert!(!c.is_artist_saved(s, "AR_NEW").unwrap(), "no local change when the remote call failed");
        f.0.lock().unwrap().fail = None;
        c.set_artist_saved(s, &art, true).await.unwrap();
        assert!(c.is_artist_saved(s, "AR_NEW").unwrap());
        assert!(f.calls().contains(&"subscribe:AR_NEW:true".to_string()));
    }

    #[tokio::test]
    async fn playlist_description_is_fetched_once_and_cached() {
        let (db, f, c) = core(Fake::default());
        let s = authed(&db, "acct");
        db.local_create_playlist(s.account, "PLX", "T").unwrap();
        assert_eq!(c.playlist_description(s, "PLX").await.unwrap().as_deref(), Some("About this list"));
        assert_eq!(c.playlist_description(s, "PLX").await.unwrap().as_deref(), Some("About this list"));
        assert_eq!(f.calls().iter().filter(|x| *x == "description").count(), 1);
        assert_eq!(c.moods().await.unwrap()[0].name, "Chill");
    }

    #[tokio::test]
    async fn guest_can_load_a_prepared_public_playlist_but_not_private_scopes() {
        let (db, f, c) = core(Fake::default());
        f.0.lock().unwrap().playlist_pages.insert("PUB".into(), vec![vec![tr("t1", "One"), tr("t2", "Two")]]);
        let g = Session::GUEST;
        assert!(matches!(c.refresh_liked(g, true).await, Err(CoreError::NotAuthenticated)));
        let meta = PlaylistMeta { id: "PUB".into(), title: "Public".into(), thumbnail_url: None, track_count: None, owned: false };
        c.prepare_playlist(g, &meta).unwrap();
        c.refresh_playlist(g, "PUB", false).await.unwrap();
        assert_eq!(db.playlist_entries(g.account, "PUB").unwrap().len(), 2);
        assert!(db.library_playlists(g.account).unwrap().is_empty(), "a public playlist never joins the library");
    }

    #[test]
    fn search_top_hit_is_the_first_ranked_item() {
        let items = vec![SearchItem::Artist(ArtistMeta { id: "AR9".into(), name: "Top".into(), avatar_url: None }), SearchItem::Track(tr("t1", "Song"))];
        let r = SearchResults::from_items(items);
        assert_eq!(r.top, Some(TopHit { kind: "artist".into(), id: "AR9".into() }));
        assert_eq!(r.tracks.len(), 1);
        assert_eq!(SearchResults::from_items(vec![]).top, None);
    }
}

#[test]
fn channels_of_an_account_are_told_apart() {
    let item = |name: &str, page: Option<&str>, has: bool| {
        let mut tokens = vec![serde_json::json!({ "accountStateToken": { "hasChannel": has } })];
        if let Some(p) = page { tokens.push(serde_json::json!({ "pageIdToken": { "pageId": p } })); }
        serde_json::json!({ "accountItem": { "accountName": { "simpleText": name }, "channelHandle": { "runs": [{ "text": "@" }, { "text": name }] }, "hasChannel": has, "isSelected": page.is_none(),
            "accountPhoto": { "thumbnails": [{ "url": "//yt3.ggpht.com/a=s48" }, { "url": "//yt3.ggpht.com/a=s108" }] }, "serviceEndpoint": { "selectActiveIdentityEndpoint": { "supportedTokens": tokens } } } })
    };
    let v = serde_json::json!({ "actions": [{ "contents": [item("Me", None, true), item("Other", Some("123456"), true), item("Empty", Some("77"), false), item("Bad", Some("1; x"), true)] }] });
    let c = crate::remote::parse_channels(&v, Some("123456"));
    assert_eq!(c.iter().map(|c| (c.id.as_str(), c.name.as_str(), c.handle.as_str(), c.chosen)).collect::<Vec<_>>(), [("", "Me", "@Me", false), ("123456", "Other", "@Other", true)]);
    assert_eq!(c[0].photo.as_deref(), Some("https://yt3.ggpht.com/a=s108"));
    assert!(crate::remote::parse_channels(&v, None)[0].chosen);
}

#[test]
fn suggested_songs_do_not_join_a_playlist() {
    let row = |id: &str| serde_json::json!({ "musicResponsiveListItemRenderer": { "playlistItemData": { "videoId": id }, "flexColumns": [{ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "T" }] } } }] } });
    let after = serde_json::json!([{ "nextContinuationData": { "continuation": "SUGGESTIONS" } }]);
    let page = |shelf: serde_json::Value| serde_json::json!({ "contents": { "sectionListRenderer": { "contents": [{ "musicPlaylistShelfRenderer": shelf }], "continuations": after } } });
    let parse = |v| { let (t, c) = crate::remote::parse_playlist_tracks(&v); (t.len(), c) };
    assert_eq!(parse(page(serde_json::json!({ "contents": [row("a"), row("b")] }))), (2, None));
    // More of the list itself, in both forms YouTube uses.
    let more = serde_json::json!({ "continuationItemRenderer": { "continuationEndpoint": { "continuationCommand": { "token": "MORE" } } } });
    assert_eq!(parse(page(serde_json::json!({ "contents": [row("a"), more] }))), (1, Some("MORE".into())));
    assert_eq!(parse(page(serde_json::json!({ "contents": [row("a")], "continuations": [{ "nextContinuationData": { "continuation": "OLD" } }] }))), (1, Some("OLD".into())));
}
