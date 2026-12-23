use super::*;
use crate::secure::MemoryCredentialStore;
use std::io::Read;

/// A stand-in that answers as Audiobookshelf does, with its rules for places (`applyProgressUpdate`).
#[derive(Default)]
struct Shelf {
    access: String,
    refresh: String,
    renewals: usize,
    logins: usize,
    /// at (s), finished, changed
    place: Option<(f64, bool, i64)>,
    ranges: Vec<String>,
    /// Break the connection after this many bytes of a file, once.
    cut: Option<usize>,
}
const ONE: usize = 40_000;
const TWO: usize = 25_000;
fn sound(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 % 251) as u8).collect()
}

fn serve() -> (String, Arc<Mutex<Shelf>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
    let shelf = Arc::new(Mutex::new(Shelf::default()));
    let s = shelf.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let s = s.clone();
            std::thread::spawn(move || answer(c, &s));
        }
    });
    (at, shelf)
}

fn answer(mut c: std::net::TcpStream, s: &Mutex<Shelf>) {
    let mut buf = vec![];
    let mut b = [0u8; 4096];
    let head = loop {
        let n = c.read(&mut b).unwrap_or(0);
        if n == 0 || (buf.is_empty() && b[0] == 0x16) { return } // closed, or somebody tries TLS
        buf.extend_from_slice(&b[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4 }
    };
    let h = String::from_utf8_lossy(&buf[..head]).to_string();
    let get = |k: &str| h.lines().find_map(|l| l.split_once(':').filter(|(a, _)| a.eq_ignore_ascii_case(k)).map(|(_, v)| v.trim().to_string()));
    let len: usize = get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buf.len() < head + len {
        let n = c.read(&mut b).unwrap_or(0);
        if n == 0 { return }
        buf.extend_from_slice(&b[..n]);
    }
    let body: Value = serde_json::from_slice(&buf[head..]).unwrap_or_default();
    let mut it = h.split_whitespace();
    let (method, path) = (it.next().unwrap(), it.next().unwrap());
    let mut s = s.lock().unwrap();
    let mut say = |code: u16, extra: &str, b: &[u8]| {
        let _ = c.write_all(format!("HTTP/1.1 {code} X\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n", b.len()).as_bytes());
        let _ = c.write_all(b);
    };
    let tokens = |s: &Shelf| json!({ "user": { "username": "sam", "accessToken": s.access, "refreshToken": s.refresh } }).to_string();
    match (method, path) {
        ("GET", "/status") => return say(200, "", br#"{"app":"audiobookshelf","isInit":true}"#),
        ("POST", "/login") => {
            if body["password"] != "open sesame" { return say(401, "", b"Unauthorized") }
            s.logins += 1;
            s.access = "a1".into();
            s.refresh = "r1".into();
            return say(200, "", tokens(&s).as_bytes());
        }
        ("POST", "/auth/refresh") => {
            if get("x-refresh-token").as_deref() != Some(&s.refresh) { return say(401, "", b"{}") }
            s.renewals += 1;
            s.access = format!("a{}", s.renewals + 1);
            s.refresh = format!("r{}", s.renewals + 1);
            return say(200, "", tokens(&s).as_bytes());
        }
        _ => {}
    }
    if get("authorization") != Some(format!("Bearer {}", s.access)) { return say(401, "", b"Unauthorized") }
    let item = json!({ "id": "b-1", "addedAt": 5, "updatedAt": 9, "isMissing": false, "media": { "numTracks": 2, "duration": 100.5, "size": ONE + TWO, "metadata": { "title": "The Long Road", "authorName": "A. Writer", "narratorName": "N. Voice", "description": "<p>One &amp; two.</p><p>Three.</p>" },
        "chapters": [{ "start": 0, "end": 30.25, "title": "Start" }, { "start": 30.25, "end": 100.5, "title": "Rest" }],
        "tracks": [{ "ino": "11", "duration": 60.5, "metadata": { "ext": ".mp3", "size": ONE } }, { "ino": "12", "duration": 40, "metadata": { "ext": ".mp3", "size": TWO } }] } });
    let place = |s: &Shelf| s.place.map(|(t, f, c)| json!({ "libraryItemId": "b-1", "episodeId": null, "currentTime": t, "isFinished": f, "lastUpdate": c }));
    match (method, path) {
        ("GET", "/api/libraries") => say(200, "", br#"{"libraries":[{"id":"l1","mediaType":"book"},{"id":"l2","mediaType":"podcast"}]}"#),
        ("GET", "/api/libraries/l1/items?limit=0&minified=1") => say(200, "", json!({ "results": [item, { "id": "e-1", "media": { "numTracks": 0, "metadata": { "title": "Only text" } } }, { "id": "../x", "media": { "numTracks": 1 } }] }).to_string().as_bytes()),
        ("GET", "/api/items/b-1?expanded=1") => say(200, "", item.to_string().as_bytes()),
        ("GET", "/api/me") => say(200, "", json!({ "mediaProgress": place(&s).into_iter().collect::<Vec<_>>() }).to_string().as_bytes()),
        ("PATCH", "/api/me/progress/b-1") => {
            let old = s.place.unwrap_or((0.0, false, 0));
            let mut new = old;
            let mut time = body["currentTime"].as_f64();
            match body["isFinished"].as_bool() {
                Some(true) => new.1 = true,
                Some(false) => { if old.1 { new.0 = 0.0; time = None } new.1 = false }
                None => {}
            }
            if let Some(t) = time {
                if t != new.0 && new.1 && body["isFinished"].is_null() { new.1 = false }
                new.0 = t;
                if 100.5 - t < 10.0 { new.1 = true }
            }
            new.2 = body["lastUpdate"].as_i64().unwrap();
            s.place = Some(new);
            say(200, "", b"OK")
        }
        ("GET", p) if p.starts_with("/api/items/b-1/file/") => {
            let all = sound(if p.ends_with("11") { ONE } else { TWO });
            let from: usize = get("range").and_then(|r| r.trim_start_matches("bytes=").trim_end_matches('-').parse().ok()).unwrap_or(0);
            if let Some(r) = get("range") { s.ranges.push(r) }
            let extra = if from > 0 { format!("content-range: bytes {from}-{}/{}\r\n", all.len() - 1, all.len()) } else { String::new() };
            if let Some(n) = s.cut.take() {
                let _ = c.write_all(format!("HTTP/1.1 200 X\r\ncontent-length: {}\r\n\r\n", all.len()).as_bytes());
                let _ = c.write_all(&all[..n]);
                return;
            }
            say(if from > 0 { 206 } else { 200 }, &extra, &all[from..])
        }
        _ => say(404, "", b""),
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music-books-{name}-{}-{}", std::process::id(), now_ms()));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn device(name: &str) -> Books {
    Books::open(&dir(name), Box::<MemoryCredentialStore>::default()).unwrap()
}
async fn signed_in(name: &str, at: &str) -> Books {
    let b = device(name);
    b.sign_in(at, "sam", "open sesame", false).await.unwrap();
    b.refresh().await.unwrap();
    b
}

#[test]
fn a_password_is_never_sent_readable_over_the_internet() {
    assert_eq!(addresses("192.168.1.20:13378/").unwrap(), ["http://192.168.1.20:13378", "https://192.168.1.20:13378"]);
    assert_eq!(addresses("nas:13378").unwrap()[0], "http://nas:13378");
    assert_eq!(addresses("100.101.2.3:13378").unwrap()[0], "http://100.101.2.3:13378"); // Tailscale
    assert_eq!(addresses("books.example.com").unwrap(), ["https://books.example.com"]);
    assert_eq!(addresses("8.8.8.8:80").unwrap(), ["https://8.8.8.8:80"]);
    assert_eq!(addresses("https://x.example/audiobookshelf/login").unwrap(), ["https://x.example/audiobookshelf"]);
    for bad in ["", "  ", "file:///etc/passwd", "http://user:pw@host", "ftp://host"] {
        assert!(addresses(bad).is_err(), "{bad}");
    }
}

#[test]
fn ids_are_told_apart_and_descriptions_read_as_text() {
    assert_eq!(parts("book:b-1:3"), Some(("b-1", 3)));
    assert_eq!(parts("book:cover:3"), None);
    assert_eq!(parts("local:x"), None);
    assert!(!safe("../x") && !safe("") && safe("0a-9_Z"));
    assert_eq!(plain("<p>One &amp; <b>two</b>.</p><p>Three.</p>"), "One & two.\n\nThree.");
}

#[tokio::test]
async fn signs_in_and_lists_books_with_chapters() {
    let (at, shelf) = serve();
    let b = device("list");
    assert_eq!(b.status().link, Link::None);
    assert!(matches!(b.sign_in(&at, "sam", "wrong", false).await, Err(CoreError::InvalidInput(_))));
    assert_eq!(shelf.lock().unwrap().logins, 0);
    b.sign_in(&at, " sam ", "open sesame", false).await.unwrap();
    b.refresh().await.unwrap();
    let all = b.all().unwrap();
    // No e-book, no podcast, nothing with an ID that could leave the folder.
    assert_eq!(all.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), ["The Long Road"]);
    let v = b.view("b-1").await.unwrap();
    assert_eq!((v.book.author.as_str(), v.book.duration_ms, v.about.as_str()), ("A. Writer", 100_500, "One & two.\n\nThree."));
    assert_eq!(v.chapters[1], Chapter { title: "Rest".into(), start_ms: 30_250, end_ms: 100_500 });
    // Tokens are nowhere in the database.
    let raw = [std::fs::read(b.dir.join("books.db")).unwrap(), std::fs::read(b.dir.join("books.db-wal")).unwrap_or_default()].concat();
    assert!(!raw.windows(11).any(|w| w == b"open sesame") && !String::from_utf8_lossy(&raw).contains("accessToken"));
}

#[tokio::test]
async fn a_key_that_ran_out_is_renewed_once_for_all() {
    let (at, shelf) = serve();
    let b = signed_in("renew", &at).await;
    shelf.lock().unwrap().access = "other".into();
    let (x, y, z) = tokio::join!(b.get("/api/me"), b.get("/api/libraries"), b.get("/api/me"));
    assert!(x.is_ok() && y.is_ok() && z.is_ok());
    assert_eq!(shelf.lock().unwrap().renewals, 1);
    // When the long-lived one is refused too, only the password helps.
    { let mut s = shelf.lock().unwrap(); s.access = "x".into(); s.refresh = "x".into(); }
    assert!(matches!(b.sync().await, Err(CoreError::SessionInvalid)));
    assert_eq!(b.status().link, Link::Expired);
}

#[tokio::test]
async fn two_devices_meet_at_the_later_place() {
    let (at, shelf) = serve();
    let (phone, pc) = (signed_in("phone", &at).await, signed_in("pc", &at).await);
    phone.view("b-1").await.unwrap();
    phone.note("book:b-1:1", 5_000); // 60.5 s + 5 s
    phone.sync().await.unwrap();
    let s = pc.start("b-1", None).await.unwrap();
    assert_eq!((s.index, s.start_ms, s.tracks.len(), s.tracks[1].id.as_str()), (1, 5_000, 2, "book:b-1:1"));
    // The PC goes on while the phone is away with an older place that was not sent.
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone.note("book:b-1:0", 20_000);
    tokio::time::sleep(Duration::from_millis(5)).await;
    pc.note("book:b-1:0", 50_000);
    pc.sync().await.unwrap();
    phone.sync().await.unwrap();
    assert_eq!(phone.book("b-1").unwrap().at_ms, 50_000);
    assert_eq!(shelf.lock().unwrap().place.unwrap().0, 50.0);
    // And the other way round: heard later without the server, sent afterwards.
    tokio::time::sleep(Duration::from_millis(5)).await;
    phone.note("book:b-1:0", 12_000);
    phone.sync().await.unwrap();
    pc.sync().await.unwrap();
    assert_eq!(pc.book("b-1").unwrap().at_ms, 12_000);
}

#[tokio::test]
async fn finishing_and_beginning_again_reach_the_other_device() {
    let (at, shelf) = serve();
    let b = signed_in("finish", &at).await;
    b.view("b-1").await.unwrap();
    b.note("book:b-1:1", 35_000);
    b.sync().await.unwrap();
    assert!(b.book("b-1").unwrap().finished && shelf.lock().unwrap().place.unwrap().1);
    // A finished book starts from the front.
    assert_eq!(b.start("b-1", None).await.unwrap().start_ms, 0);
    tokio::time::sleep(Duration::from_millis(5)).await;
    b.note("book:b-1:0", 8_000);
    b.sync().await.unwrap();
    let p = shelf.lock().unwrap().place.unwrap();
    assert_eq!((p.0, p.1), (8.0, false));
}

#[tokio::test]
async fn the_first_moment_of_a_file_does_not_move_the_place() {
    let (at, _s) = serve();
    let b = signed_in("first", &at).await;
    b.view("b-1").await.unwrap();
    b.note("book:b-1:1", 9_000);
    b.note("book:b-1:0", 300);
    assert_eq!(b.book("b-1").unwrap().at_ms, 69_500);
}

#[tokio::test]
async fn a_broken_download_goes_on_and_plays_without_the_server() {
    let (at, shelf) = serve();
    let b = signed_in("load", &at).await;
    assert!(matches!(b.source("book:b-1:0").await.unwrap(), BookSource::Server { .. }));
    shelf.lock().unwrap().cut = Some(9_000);
    assert!(b.download("b-1").await.is_err());
    assert!(!b.book("b-1").unwrap().kept);
    b.download("b-1").await.unwrap();
    assert!(shelf.lock().unwrap().ranges.iter().any(|r| r != "bytes=0-"), "began again instead of going on");
    assert!(b.book("b-1").unwrap().kept);
    // The server is gone now: nothing it would accept.
    b.keys.lock().unwrap().as_mut().unwrap().server = "http://127.0.0.1:9".into();
    let BookSource::File(p) = b.source("book:b-1:0").await.unwrap() else { panic!("not from this device") };
    assert_eq!(std::fs::read(p).unwrap(), sound(ONE));
    assert_eq!(b.start("b-1", Some(70_000)).await.unwrap().index, 1);
    b.remove("b-1").unwrap();
    assert!(!b.book("b-1").unwrap().kept && !b.dir.join("files/b-1").exists());
}

#[tokio::test]
async fn signing_out_leaves_nothing_behind() {
    let (at, _s) = serve();
    let b = signed_in("out", &at).await;
    b.download("b-1").await.unwrap();
    b.sign_out().await.unwrap();
    assert_eq!(b.status(), BooksStatus { link: Link::None, server: String::new(), user: String::new(), books: 0 });
    assert!(b.store.load().unwrap().is_none() && !b.dir.join("files").exists());
}

#[tokio::test]
async fn play_after_a_pause_goes_on_where_the_other_device_stopped() {
    let (at, _s) = serve();
    let (phone, pc) = (signed_in("p2", &at).await, signed_in("c2", &at).await);
    phone.view("b-1").await.unwrap();
    pc.view("b-1").await.unwrap();
    phone.note("book:b-1:0", 10_000);
    phone.sync().await.unwrap();
    // Asked a moment ago: nobody asks again.
    assert_eq!(phone.catch_up("book:b-1:0", 10_000).await, None);
    tokio::time::sleep(Duration::from_millis(5)).await;
    pc.note("book:b-1:1", 7_000);
    pc.sync().await.unwrap();
    *phone.synced.lock().unwrap() = None;
    // A stray report of the old place after the pause changes nothing.
    phone.paused("book:b-1:0", 500);
    phone.note("book:b-1:0", 10_200);
    assert_eq!(phone.catch_up("book:b-1:0", 10_000).await, Some((1, 7_000)));
    // Moved here while paused: stays there.
    phone.paused("book:b-1:1", 7_000);
    *phone.synced.lock().unwrap() = None;
    assert_eq!(phone.catch_up("book:b-1:0", 30_000).await, None);
    phone.note("book:b-1:0", 31_000);
    assert_eq!(phone.book("b-1").unwrap().at_ms, 31_000);
    *phone.synced.lock().unwrap() = None;
    assert_eq!(phone.catch_up("book:b-1:1", 7_500).await, None);
    assert_eq!(phone.locate("b-1", 999_999), Some((1, 39_000)));
}

#[tokio::test]
async fn an_unencrypted_server_is_named_and_used_only_when_wanted() {
    let (at, shelf) = serve();
    let b = device("plain");
    let typed = format!("https://{at}");
    assert!(matches!(b.sign_in(&typed, "sam", "open sesame", false).await, Err(CoreError::Unsupported("unencrypted"))));
    assert_eq!(shelf.lock().unwrap().logins, 0, "the password was sent before anybody agreed");
    b.sign_in(&typed, "sam", "open sesame", true).await.unwrap();
    assert_eq!(b.status().server, format!("http://{at}"));
    assert!(b.at_home_only());
    assert!(matches!(b.sign_in("127.0.0.1:9", "sam", "x", false).await, Err(CoreError::Network)));
}

#[tokio::test]
async fn it_is_known_what_was_not_sent() {
    let (at, _s) = serve();
    let b = signed_in("unsent", &at).await;
    b.view("b-1").await.unwrap();
    assert!(!b.unsent());
    b.note("book:b-1:0", 5_000);
    assert!(b.unsent());
    b.sync().await.unwrap();
    assert!(!b.unsent());
}

#[test]
fn music_waits_while_a_book_plays() {
    use crate::queue::*;
    let db = crate::db::Db::open_in_memory().unwrap();
    let song = |n: u32| TrackMeta { id: format!("s{n}"), title: format!("Song {n}"), duration_s: Some(200), artist_name: "A".into(), artist_id: None, album_id: None, album_title: None, cover_url: None };
    let mut q = Queue::new(Rng::new(7));
    q.load_context((0..5).map(song).collect(), 2, PlaybackContext::LikedSongs).unwrap();
    q.set_repeat(crate::models::RepeatMode::All);
    q.set_position_ms(61_000);
    let gen = q.generation_handle();
    park_music(&db, &q);
    q.set_repeat(crate::models::RepeatMode::Off);
    q.load_context(vec![TrackMeta { id: "book:b:0".into(), ..song(9) }], 0, PlaybackContext::Collection("book:b".into())).unwrap();
    park_music(&db, &q); // another book: the music still waits
    assert_eq!(parked_track(&db).unwrap().id, "s2");
    assert!(add_to_parked(&db, &q, &song(7), true));
    let before = gen.current();
    assert!(unpark_music(&db, &mut q));
    assert_eq!((q.current_entry().unwrap().track.id.as_str(), q.position_ms(), q.repeat(), q.len()), ("s2", 61_000, crate::models::RepeatMode::All, 6));
    assert_eq!(q.entry(q.peek_next().unwrap()).unwrap().track.id, "s7");
    assert!(gen.current() > before, "an answer for the book must not be taken for the song");
    assert!(!add_to_parked(&db, &q, &song(8), false) && !unpark_music(&db, &mut q) && parked_track(&db).is_none());
}

#[test]
fn names_and_series_come_apart() {
    assert_eq!(people("Ada Writer, Ben Author, Ada Writer"), ["Ada Writer", "Ben Author"]);
    assert_eq!(people("Lee Speaker, Jr., Kim Reader, PhD"), ["Lee Speaker, Jr.", "Kim Reader, PhD"]);
    assert!(people("").is_empty() && series_parts("").is_empty());
    let parts = |s| series_parts(s).into_iter().map(|p| (p.name, p.number)).collect::<Vec<_>>();
    assert_eq!(parts("Roads #1, The Sea, the Sky #2.5"), [("Roads".into(), Some(1.0)), ("The Sea, the Sky".into(), Some(2.5))]);
    assert_eq!(parts("Before, and After"), [("Before, and After".into(), None)]);
    assert_eq!(parts("Roads #1-3"), [("Roads".into(), Some(1.0))]);
    assert_eq!(parts("The #1 Club"), [("The #1 Club".into(), None)]);
    assert_eq!(parts("Roads #extra"), [("Roads".into(), None)]);
}
