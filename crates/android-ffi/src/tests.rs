//! Offline tests of the FFI layer: no network. Exercises the same public surface Kotlin calls.
use super::*;

struct XorCipher;
impl CredentialCipher for XorCipher {
    fn encrypt(&self, plain: Vec<u8>) -> Result<Vec<u8>, FfiError> {
        Ok(plain.into_iter().map(|b| b ^ 0x5a).collect())
    }
    fn decrypt(&self, sealed: Vec<u8>) -> Result<Vec<u8>, FfiError> {
        Ok(sealed.into_iter().map(|b| b ^ 0x5a).collect())
    }
}

fn dir(name: &str) -> String {
    let p = std::env::temp_dir().join(format!("music-ffi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p.to_string_lossy().into_owned()
}

fn track(id: &str) -> Track {
    Track { id: id.into(), title: format!("T {id}"), duration_s: Some(200), artist_name: "A".into(), artist_id: None, album_id: None, album_title: None, cover_url: None }
}

fn open(d: &str) -> Arc<MusicCore> {
    MusicCore::open(d.into(), Arc::new(XorCipher)).unwrap()
}

#[test]
fn queue_ops_and_previous_rule() {
    let d = dir("queue");
    let c = open(&d);
    assert!(!c.was_session_restored());
    let cur = c.play_tracks(vec![track("a"), track("b"), track("c")], 1, PlaybackCtx::Standalone).unwrap().unwrap();
    let v = c.queue_view();
    assert_eq!(v.items.len(), 3);
    assert_eq!(v.current_entry, Some(cur));
    assert_eq!(c.next(), AdvanceResult::Play { entry_id: v.items[2].entry_id });
    // previous after >3 s restarts the track, within 3 s goes back
    assert_eq!(c.previous(5_000), PreviousResult::SeekToStart);
    assert!(matches!(c.previous(1_000), PreviousResult::Play { .. }));
    // duplicates are distinct entries
    let a = c.add_to_queue(track("a"));
    let b = c.add_to_queue(track("a"));
    assert_ne!(a, b);
    assert_eq!(c.queue_view().items.len(), 5);
    c.set_repeat(RepeatKind::All);
    assert_eq!(c.queue_view().repeat, RepeatKind::All);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn session_restores_paused_with_position_and_no_url() {
    let d = dir("session");
    {
        let c = open(&d);
        c.play_tracks(vec![track("x"), track("y")], 1, PlaybackCtx::Album { id: "al".into() }).unwrap();
        c.set_shuffle(false);
        c.save_session(42_000).unwrap();
    }
    let c = open(&d);
    assert!(c.was_session_restored());
    let v = c.queue_view();
    assert_eq!(v.items.len(), 2);
    assert_eq!(v.position_ms, 42_000);
    assert_eq!(v.items[1].track.id, "y");
    assert_eq!(v.current_entry, Some(v.items[1].entry_id));
    // the raw db holds no stream URL
    let db = std::fs::read(std::path::Path::new(&d).join("app.db")).unwrap();
    assert!(!String::from_utf8_lossy(&db).contains("googlevideo"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn settings_and_quality_roundtrip() {
    let d = dir("settings");
    let c = open(&d);
    assert_eq!(c.quality().unwrap(), QualitySettings { wifi: Preset::Maximum, cellular: Preset::High });
    c.set_quality(QualitySettings { wifi: Preset::Normal, cellular: Preset::DataSaver }).unwrap();
    c.set_setting("cache.mb".into(), "256".into()).unwrap();
    drop(c);
    let c = open(&d);
    assert_eq!(c.quality().unwrap().cellular, Preset::DataSaver);
    assert_eq!(c.get_setting("cache.mb".into()).unwrap().as_deref(), Some("256"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn unauthenticated_mutation_fails_typed_offline() {
    let d = dir("cred");
    let c = open(&d);
    assert_eq!(c.auth_status(), AuthStatus::NoSession);
    // unauthenticated actions fail typed, offline
    assert!(matches!(c.create_playlist("x".into()), Err(FfiError::NotAuthenticated)));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn header_normalization() {
    assert_eq!(normalize_header("Cookie: a=1; b=2\n"), "a=1; b=2");
    assert_eq!(normalize_header("\"a=1\""), "a=1");
}

#[test]
fn failure_with_stale_generation_is_ignored_and_remove_current_advances() {
    let d = dir("fail");
    let c = open(&d);
    c.play_tracks(vec![track("a"), track("b")], 0, PlaybackCtx::Standalone).unwrap();
    let cur = c.queue_view().current_entry.unwrap();
    let r = c.report_failure(cur, 9_999, 0, FailureClass::Http403, None, None).unwrap();
    assert!(matches!(r, RecoveryAction::Ignore));
    match c.remove_from_queue(cur) {
        RemoveResult::CurrentRemoved { advance: AdvanceResult::Play { .. } } => {}
        o => panic!("unexpected {o:?}"),
    }
    assert_eq!(c.queue_view().items.len(), 1);
    let _ = std::fs::remove_dir_all(&d);
}

/// Live: guest resolve of a public track through rustls (the Android TLS stack) and the StreamSource mapping.
/// `cargo test -p music-android-ffi -- --ignored --nocapture`
#[test]
#[ignore]
fn live_guest_start_entry_resolves_stream() {
    let d = dir("live");
    let c = open(&d);
    // Any public track id works; this one is a long-lived official upload.
    let cur = c.play_single(track("dQw4w9WgXcQ")).unwrap();
    match c.start_entry(cur, false).unwrap() {
        StartResult::Source { source, generation } => {
            assert!(source.url.starts_with("https://"));
            assert!(source.cache_key.starts_with("a1-dQw4w9WgXcQ:"), "key {}", source.cache_key);
            assert!(!source.cache_key.contains("googlevideo"));
            assert_eq!(source.generation, generation);
            assert!(source.itag > 0);
            println!("resolved itag={} mime={} client={} bitrate={}", source.itag, source.mime, source.client, source.bitrate_bps);
        }
        StartResult::Failed { kind, .. } => panic!("resolve failed: {kind:?}"),
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The whole way of a song on the phone, with a real account: `MUSIC_TEST_DATA` is a folder with a copy of the Windows app's sign-in.
#[cfg(windows)]
#[test]
#[ignore = "live network + an account"]
fn live_signed_in_song_starts_and_similar_ones_follow() {
    struct Dpapi;
    impl CredentialCipher for Dpapi {
        fn encrypt(&self, plain: Vec<u8>) -> Result<Vec<u8>, FfiError> {
            Ok(BlobCipher::encrypt(&music_core::secure::DpapiCipher, &plain)?)
        }
        fn decrypt(&self, sealed: Vec<u8>) -> Result<Vec<u8>, FfiError> {
            Ok(BlobCipher::decrypt(&music_core::secure::DpapiCipher, &sealed)?)
        }
    }
    let c = MusicCore::open(std::env::var("MUSIC_TEST_DATA").unwrap(), Arc::new(Dpapi)).unwrap();
    println!("account {:?}", c.validate_session());
    let t = std::time::Instant::now();
    let r = c.search("styx lonely".into()).unwrap().unwrap();
    println!("search {:?}: songs {} albums {} artists {} lists {}, top {:?}", t.elapsed(), r.tracks.len(), r.albums.len(), r.artists.len(), r.playlists.len(), matches!(&r.top, Some(Item::Song { track }) if track.title == "Lonely People"));
    let go = |id: u64| {
        let t = std::time::Instant::now();
        match c.start_entry(id, false).unwrap() {
            StartResult::Source { source, .. } => { println!("link in {:?}: {} itag {} {} {:?} bytes", t.elapsed(), source.client, source.itag, source.mime, source.content_length); source }
            StartResult::Failed { kind, .. } => panic!("{kind:?}"),
        }
    };
    let s = go(c.play_single(r.tracks[0].clone()).unwrap());
    assert_eq!(s.client, "desktop", "the account's own streams");
    // What ExoPlayer will do: the beginning, a stretch from the middle, and the last bytes.
    let len = s.content_length.unwrap();
    c.rt.block_on(async {
        let h = reqwest::Client::new();
        for (a, b) in [(0, 393_215), (len / 2, len / 2 + 1_048_575), (len - 1000, len - 1)] {
            let t = std::time::Instant::now();
            let r = h.get(&s.url).header("Range", format!("bytes={a}-{b}")).send().await.unwrap();
            let (st, n) = (r.status(), r.bytes().await.unwrap().len());
            println!("bytes {a}-{b}: {st} {n} in {:?}", t.elapsed());
            assert!(st.as_u16() == 206 && n as u64 == b - a + 1);
        }
    });
    assert!(c.fill_similar());
    let v = c.queue_view();
    println!("queue: {} songs, {} similar, then {}", v.items.len(), v.items.iter().filter(|i| i.similar).count(), v.items[1].track.title);
    let t = std::time::Instant::now();
    assert!(c.prepare(c.next_track_id().unwrap()).is_some());
    println!("next prepared in {:?}", t.elapsed());
    let AdvanceResult::Play { entry_id } = c.next() else { panic!() };
    go(entry_id);
    let l = c.lyrics(r.tracks[0].clone(), s.duration_ms.map(|d| (d / 1000) as u32)).unwrap().unwrap();
    println!("lyrics: {} lines from {}, timed {}", l.lines.len(), l.source, l.lines[0].ms.is_some());
    for (q, own) in [("tame impala lost in yesterday", true), ("genesis behind the lines", false)] {
        let mut x = c.search(q.into()).unwrap().unwrap().tracks[0].clone();
        x.duration_s = x.duration_s.or(Some(250));
        let o = c.video_options(x.clone()).unwrap();
        let id = o.linked.clone().or(o.choices.first().map(|c| c.video_id.clone())).unwrap();
        let v = c.video_source(entry_id, x.id.clone(), id, 1080).unwrap();
        println!("video of {}: linked {}, {} choices, {}x{} {} sound {} map {:?}", x.title, o.linked.is_some(), o.choices.len(), v.width, v.height, v.picture_mime, v.sound.mime, v.map.as_ref().map(|m| m.len()));
        assert_eq!(o.linked.is_some(), own);
    }
    let h = c.home(false).unwrap();
    println!("home: {} picks, {} new, {} mixes, {} shelves, {} moods", h.picks.len(), h.fresh.len(), h.mixes.len(), h.shelves.len(), c.moods().unwrap().len());
    assert!(!c.playlist_entries(h.mixes[0].id.clone(), false).unwrap().is_empty());
}

#[test]
fn own_files_play_through_the_same_calls() {
    let d = dir("own");
    let c = open(&d);
    let music = std::path::Path::new(&d).join("Music/Styx/Equinox (1975)");
    std::fs::create_dir_all(&music).unwrap();
    for n in ["01 - Light Up.mp3", "02 - Lorelei.mp3"] {
        std::fs::write(music.join(n), [0u8; 64]).unwrap();
    }
    c.local_set_folders(vec![std::path::Path::new(&d).join("Music").to_string_lossy().into()]).unwrap();
    let a = c.local_albums();
    let v = c.album(a[0].id.clone()).unwrap();
    assert_eq!((a[0].title.as_str(), a[0].artist_name.as_str(), v.tracks.len()), ("Equinox", "Styx", 2));
    let e = c.play_tracks(v.tracks.clone(), 0, PlaybackCtx::Album { id: a[0].id.clone() }).unwrap().unwrap();
    let StartResult::Source { source, generation } = c.start_entry(e, false).unwrap() else { panic!() };
    assert!(source.url.starts_with("file:///") && source.url.ends_with("01%20-%20Light%20Up.mp3") && source.client == "local", "{}", source.url);
    assert_eq!(c.prefetch_next(e).unwrap().unwrap().track_id, v.tracks[1].id);
    // A file that is gone is passed over; at the end of the list playback stops instead of going round.
    let RecoveryAction::Skip { advance: AdvanceResult::Play { entry_id } } = c.report_failure(e, generation, 0, FailureClass::DecoderFailure, None, None).unwrap() else { panic!() };
    std::fs::remove_file(music.join("02 - Lorelei.mp3")).unwrap();
    let StartResult::Failed { kind, generation } = c.start_entry(entry_id, false).unwrap() else { panic!() };
    assert!(matches!(c.report_failure(entry_id, generation, 0, kind, None, None).unwrap(), RecoveryAction::Stop { .. }));
    let l = c.local_create_playlist("Mine".into()).unwrap();
    c.add_to_playlist(l.clone(), v.tracks[0].clone()).unwrap();
    c.set_liked(v.tracks[0].clone(), true).unwrap();
    assert!(c.playlist_entries(l, false).unwrap().len() == 1 && c.local_liked().unwrap().len() == 1);
    assert!(c.add_to_playlist("PLx".into(), v.tracks[0].clone()).is_err());
    let _ = std::fs::remove_dir_all(&d);
}
