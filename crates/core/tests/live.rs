//! Gated live smoke tests (REQUIREMENTS.md 33.2). All `#[ignore]`.
//!
//! Run:  cargo test -p core --test live -- --ignored --nocapture
//!
//! Guest tests need only network. Account tests need credentials previously
//! imported with `music-dev import <file>` into the data dir
//! `MUSIC_LIVE_DATA_DIR` (default `.local/dev-data`, gitignored). No
//! credentials are read from argv/env. Without them account tests print
//! BLOCKED and pass vacuously; do not count that as verification.
//! Destructive mutation tests are deliberately absent: they need an explicit
//! disposable test playlist (section 33.2).

#![cfg(windows)]

use music_core::bootstrap::{open_app, App};
use music_core::models::AuthState;
use music_core::remote::SearchKind;
use music_core::secure::DpapiCipher;
use music_core::service::Session;
use std::path::PathBuf;

fn app() -> App {
    let dir = std::env::var("MUSIC_LIVE_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.local/dev-data")
    });
    open_app(&dir, Box::new(DpapiCipher)).expect("open app")
}

#[tokio::test]
#[ignore = "live network"]
async fn live_guest_search_and_suggestions() {
    let app = app();
    let s = Session::GUEST;
    let (t, _) = app.core.search_local(s, "daft punk").unwrap();
    let r = app.core.search_remote(s, t, "daft punk").await.expect("remote search").expect("not superseded");
    assert!(!r.tracks.is_empty(), "no tracks");
    assert!(!r.artists.is_empty() || !r.albums.is_empty());
    let p = app.core.search_category(s, "daft punk", SearchKind::Tracks).await.expect("category");
    assert!(!p.items.is_empty());
    let (t, _) = app.core.search_local(s, "daft p").unwrap();
    let sug = app.core.suggestions(t, "daft p").await.expect("suggestions").expect("not superseded");
    assert!(!sug.is_empty());
}

#[tokio::test]
#[ignore = "live network + imported credentials"]
async fn live_account_auth_and_library() {
    let app = app();
    let st = app.auth.validate().await;
    if st != AuthState::Authenticated {
        println!("BLOCKED: no valid imported session (state={st:?}); import with music-dev first");
        return;
    }
    let s = app.auth.session().unwrap();
    assert!(s.authenticated);
    app.core.refresh_liked(s, true).await.expect("liked");
    app.core.refresh_playlists(s, true).await.expect("playlists");
    app.core.refresh_saved_albums(s, true).await.expect("albums");
    app.core.refresh_history(s, true).await.expect("history");
    // Pagination: pull extra pages if the library has them.
    let mut pages = 1;
    while pages < 5 && app.core.more_liked(s).await.expect("more liked") { pages += 1; }
    println!("liked={} pages={pages} playlists={} albums={} history={}",
        app.core.db.liked_tracks(s.account).unwrap().len(),
        app.core.db.library_playlists(s.account).unwrap().len(),
        app.core.db.saved_albums(s.account).unwrap().len(),
        app.core.db.history(s.account, 10_000).unwrap().len());
}

/// Write-mutation checks on a throwaway playlist created here and always
/// deleted at the end. Never touches pre-existing playlists. Needs a session.
#[tokio::test]
#[ignore = "live network + imported credentials + creates/deletes a disposable playlist"]
async fn live_disposable_playlist_mutations() {
    let app = app();
    if app.auth.validate().await != AuthState::Authenticated {
        println!("BLOCKED: no valid imported session");
        return;
    }
    let s = app.auth.session().unwrap();
    let c = &app.core;
    let (t, _) = c.search_local(s, "daft punk").unwrap();
    let r = c.search_remote(s, t, "daft punk").await.unwrap().unwrap();
    let (a, b, d) = (r.tracks[0].clone(), r.tracks[1].clone(), r.tracks[2].clone());

    let id = c.create_playlist(s, "zz-music-app-disposable-test").await.expect("create");
    println!("created disposable playlist");
    let result: Result<(), String> = async {
        let e1 = c.add_to_playlist(s, &id, &a).await.map_err(|e| format!("add1 {e}"))?;
        let _e2 = c.add_to_playlist(s, &id, &b).await.map_err(|e| format!("add2 {e}"))?;
        let e3 = c.add_to_playlist(s, &id, &d).await.map_err(|e| format!("add3 {e}"))?;
        // Duplicate add must be refused cleanly (service drops duplicates) with no phantom entry.
        let dup = c.add_to_playlist(s, &id, &a).await;
        println!("duplicate add -> {}", if dup.is_err() { "refused" } else { "accepted" });
        if c.db.playlist_entries(s.account, &id).unwrap().len() != 3 && dup.is_err() { return Err("phantom entry after refused duplicate".into()); }
        c.refresh_playlist(s, &id, true).await.map_err(|e| format!("pre-refresh {e}"))?;
        println!("remote entries before sync: {}", c.db.playlist_entries(s.account, &id).unwrap().len());
        c.rename_playlist(s, &id, "zz-music-app-disposable-renamed").await.map_err(|e| format!("rename {e}"))?;
        // Reconcile against the remote and check entry identities.
        let n = c.sync_entry_ids(s, &id).await.map_err(|e| format!("sync ids {e}"))?;
        println!("entry ids synced: {n} of 3");
        c.move_entry(s, &id, e3, 0).await.map_err(|e| format!("move {e}"))?;
        c.remove_entry(s, &id, e1).await.map_err(|e| format!("remove one duplicate {e}"))?;
        c.refresh_playlist(s, &id, true).await.map_err(|e| format!("refresh {e}"))?;
        let left = c.db.playlist_entries(s.account, &id).unwrap();
        println!("entries after edits: {} (expected 2)", left.len());
        if left.len() != 2 { return Err(format!("expected 2 entries, got {}", left.len())); }
        Ok(())
    }.await;
    let del = c.delete_playlist(s, &id).await;
    println!("cleanup delete: {}", if del.is_ok() { "ok" } else { "FAILED - remove 'zz-music-app-disposable' playlist manually" });
    result.expect("mutation sequence");
    del.expect("delete");
}

/// Resolve a public track as guest and validate descriptor + a 2-byte ranged GET.
/// Signed URL is never printed.
#[tokio::test]
#[ignore = "live network"]
async fn live_stream_resolution_and_metadata() {
    use music_core::models::QualityPreset;
    use music_core::resolver::ResolveRequest;
    use music_core::stream::{parse_expiry, Expiry};
    let app = app();
    let s = Session::GUEST;
    let (t, _) = app.core.search_local(s, "daft punk").unwrap();
    let r = app.core.search_remote(s, t, "daft punk").await.unwrap().unwrap();
    let track = r.tracks.first().expect("a track").clone();
    for preset in [QualityPreset::Maximum, QualityPreset::DataSaver] {
        let src = app.resolver.resolve(&ResolveRequest::new(&track.id, false, preset)).await.expect("resolve");
        let d = src.descriptor();
        println!("preset={preset:?} client={:?} itag={} codec={:?} container={:?} kbps={} dur_ms={:?} len={:?} expires_in={:?}s",
            d.client, d.itag, d.codec, d.container, d.bitrate_bps / 1000, d.duration_ms, d.content_length,
            d.expires_at.map(|e| e as i64 - d.resolved_at_secs as i64));
        assert!(d.bitrate_bps > 0);
        assert!(d.expires_at.is_some_and(|e| e > d.resolved_at_secs), "expiry in the future");
        let url = src.url().unwrap();
        assert!(matches!(parse_expiry(url), Expiry::At(_)), "googlevideo expire= parsed");
        let resp = reqwest::Client::new().get(url).header("Range", "bytes=0-1").send().await.expect("range request");
        println!("range status={} content-type={:?}", resp.status(), resp.headers().get("content-type").map(|v| v.to_str().unwrap_or("?").to_string()));
        assert!(resp.status().is_success(), "stream URL playable: {}", resp.status());
    }
}

#[tokio::test]
#[ignore = "live network"]
async fn live_track_metadata_by_video_id() {
    let app = app();
    let s = Session::GUEST;
    let (t, _) = app.core.search_local(s, "daft punk").unwrap();
    let r = app.core.search_remote(s, t, "daft punk").await.unwrap().unwrap();
    let want = r.tracks.first().expect("a track").clone();
    let got = app.core.track(s, &want.id).await.expect("track metadata by id");
    println!("track by id: {:?} / {:?} / {:?} / cover={}", got.title, got.artist_name, got.album_title, got.cover_url.is_some());
    assert_eq!(got.id, want.id);
    assert!(!got.title.is_empty() && !got.artist_name.is_empty());
}
