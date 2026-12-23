//! Development-only smoke CLI. Not shipped. Prints sanitized summaries only:
//! counts, public catalogue titles, error classes. Never cookies, URLs or
//! private library contents. Credentials are imported from a FILE path (never argv content).

use music_core::bootstrap::{open_app, App};
use music_core::error::CoreError;
use music_core::models::AuthState;
use music_core::domain::{SearchItem, TrackMeta};
use music_core::remote::SearchKind;
use std::path::PathBuf;

fn usage() -> ! {
    eprintln!(
        "music-dev [--data-dir DIR] <command>\n\
         commands:\n  status | import <cookie-file> | sign-out\n  search <q> | suggest <q> | history-search\n  liked [pages] | albums [pages] | playlists | playlist <id> [pages] | history\n  stream <video-id> [preset] | expiry-check <video-id>\n  (preset: data_saver|normal|high|maximum)\n\
         default data dir: .local/dev-data (gitignored)"
    );
    std::process::exit(2)
}

fn class(e: &CoreError) -> String {
    format!("ERROR class={}", match e {
        CoreError::NotAuthenticated => "not_authenticated",
        CoreError::SessionInvalid => "session_invalid",
        CoreError::Network => "network",
        CoreError::RemoteStatus(_) => "remote_status",
        CoreError::RemoteData(_) => "remote_data",
        CoreError::StaleContinuation => "stale_continuation",
        CoreError::Unsupported(_) => "unsupported",
        CoreError::Database(_) | CoreError::DiskFull | CoreError::DatabaseCorrupt => "database",
        CoreError::CredentialKeyInvalid | CoreError::SecureStorage(_) => "secure_storage",
        _ => "other",
    })
}

#[cfg(windows)]
fn cipher() -> Box<dyn music_core::secure::BlobCipher> {
    Box::new(music_core::secure::DpapiCipher)
}
#[cfg(not(windows))]
fn cipher() -> Box<dyn music_core::secure::BlobCipher> {
    eprintln!("dev-cli credential storage is Windows-only (DPAPI)");
    std::process::exit(2)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir = PathBuf::from(".local/dev-data");
    if args.first().map(String::as_str) == Some("--data-dir") {
        if args.len() < 2 { usage() }
        dir = PathBuf::from(args.remove(1));
        args.remove(0);
    }
    let Some(cmd) = args.first().cloned() else { usage() };
    if cmd == "seed-stats-empty" {
        seed_stats_empty(&dir);
        return;
    }
    let app = match open_app(&dir, cipher()) {
        Ok(a) => a,
        Err(e) => { println!("{}", class(&e)); std::process::exit(1) }
    };
    if let Err(e) = run(&app, &cmd, &args[1..]).await {
        println!("{}", class(&e));
        app.auth.observe_error(&e);
        std::process::exit(1);
    }
}

/// Accepts a bare header value or a raw `Cookie: ...` line (any case, optional quotes, one line).
fn normalize_header(text: &str) -> String {
    let t = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let t = match t.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("cookie:") => &t[7..],
        _ => t,
    };
    t.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").trim().to_string()
}

fn pages(a: &[String], i: usize) -> usize {
    a.get(i).and_then(|p| p.parse().ok()).unwrap_or(1)
}

async fn run(app: &App, cmd: &str, a: &[String]) -> Result<(), CoreError> {
    let core = &app.core;
    match cmd {
        "status" => {
            let st = app.auth.validate().await;
            println!("auth_state={st:?}");
        }
        "import" => {
            let path = a.first().ok_or(CoreError::InvalidInput("cookie file path"))?;
            let text = std::fs::read_to_string(path).map_err(|_| CoreError::InvalidInput("cannot read file"))?;
            let is_txt = text.lines().any(|l| l.split('\t').count() >= 7);
            let st = if is_txt { app.auth.import_cookies_txt(&text).await? } else { app.auth.import_cookie_header(normalize_header(&text)).await? };
            println!("auth_state={st:?} (credentials now stored encrypted; delete the source file)");
        }
        "sign-out" => { app.auth.sign_out().await?; println!("signed out"); }
        "search" => {
            let q = a.join(" ");
            let s = app.auth.session()?;
            let (t, local) = core.search_local(s, &q)?;
            println!("local: tracks={} albums={} artists={} playlists={}", local.tracks.len(), local.albums.len(), local.artists.len(), local.playlists.len());
            if let Some(r) = core.search_remote(s, t, &q).await? {
                println!("remote: tracks={} albums={} artists={} playlists={}", r.tracks.len(), r.albums.len(), r.artists.len(), r.playlists.len());
                for t in r.tracks.iter().take(3) { println!("  track: {} - {}", t.title, t.artist_name); }
            }
            let p = core.search_category(s, &q, SearchKind::Tracks).await?;
            println!("tracks page1={} has_next={}", p.items.len(), p.next.is_some());
            if let Some(c) = p.next {
                let p2 = core.search_more(s, &c).await?;
                println!("tracks page2={} has_next={}", p2.items.len(), p2.next.is_some());
            }
            core.commit_search(&q)?;
        }
        "find" => {
            // Every category for one query: public catalogue titles only.
            let q = a.join(" ");
            let s = app.auth.session()?;
            for k in [SearchKind::Tracks, SearchKind::Albums, SearchKind::Artists, SearchKind::Playlists] {
                let t = std::time::Instant::now();
                match core.search_category(s, &q, k).await {
                    Ok(p) => println!("  {k:?} n={} {}ms: {}", p.items.len(), t.elapsed().as_millis(), p.items.iter().take(6).map(|i| match i {
                        SearchItem::Track(t) => format!("{} - {}", t.title, t.artist_name),
                        SearchItem::Album(a) => format!("{} - {}", a.title, a.artist_name),
                        SearchItem::Artist(a) => a.name.clone(),
                        SearchItem::Playlist(p) => p.title.clone(),
                    }).collect::<Vec<_>>().join(" | ")),
                    Err(e) => println!("  {k:?} {}", class(&e)),
                }
            }
        }
        "videos" => {
            // videos <artist> | <title> [| seconds]: public titles only.
            let q = a.join(" ");
            let p: Vec<&str> = q.split('|').map(str::trim).collect();
            for v in core.video_alternatives(p[1], p[0], p.get(2).and_then(|s| s.parse().ok())).await? {
                println!("  {} | {} | {:?}s | {:?} {}", v.title, v.channel, v.duration_s, v.confidence, v.kind);
            }
        }
        "home2" => {
            let t = std::time::Instant::now();
            let h = core.home(app.auth.session()?, a.first().is_some()).await?;
            println!("{} ms", t.elapsed().as_millis());
            let l = |v: &[TrackMeta]| v.iter().map(|t| format!("{} - {}", t.artist_name, t.title)).collect::<Vec<_>>().join(" | ");
            println!("PICKS {}\nAGAIN {}", l(&h.picks), l(&h.again));
            for m in &h.mixes { println!("MIX {} ({}) {}: {}", m.title, m.tracks.len(), m.sub, l(&m.tracks[..8.min(m.tracks.len())])); }
            for s in &h.shelves { println!("SHELF {}: {}", s.title, s.items.iter().take(8).map(|i| match i { SearchItem::Track(t) => format!("{} - {}", t.artist_name, t.title), SearchItem::Album(a) => format!("[{} {} {:?}]", a.artist_name, a.title, a.year), SearchItem::Artist(a) => a.name.clone(), SearchItem::Playlist(p) => format!("<{}>", p.title) }).collect::<Vec<_>>().join(" | ")); }
        }
        "home" => {
            // Shelf titles and counts by kind; no item titles.
            for h in core.home_feed(app.auth.session()?, true).await? {
                let n = |f: fn(&SearchItem) -> bool| h.items.iter().filter(|i| f(i)).count();
                println!("{} | songs {} albums {} artists {} playlists {}", h.title, n(|i| matches!(i, SearchItem::Track(_))), n(|i| matches!(i, SearchItem::Album(_))), n(|i| matches!(i, SearchItem::Artist(_))), n(|i| matches!(i, SearchItem::Playlist(_))));
            }
        }
        "suggest" => {
            let q = a.join(" ");
            let (t, _) = core.search_local(app.auth.session()?, &q)?;
            let r = core.suggestions(t, &q).await?.unwrap_or_default();
            println!("suggestions={}", r.len());
            for s in r.iter().take(5) { println!("  {s}"); }
        }
        "recommend" => {
            // Redacted diagnostics: counts and titles of the user's own plays only.
            let s = app.auth.session()?;
            let (items, d) = core.recommend(s, true).await?;
            println!("diag: {d:?}");
            for r in &items { println!("  {} - {}  [because: {}]", r.track.artist_name, r.track.title, r.because); }
        }
        "lyrics" => {
            let id = a.first().cloned().unwrap_or_default();
            match core.lyrics(&id).await? {
                Some(l) => println!("lyrics_chars={} lines={} source={:?}", l.text.len(), l.text.lines().count(), l.source),
                None => println!("lyrics=none"),
            }
        }
        "history-search" => println!("search_history_entries={}", core.db.search_history()?.len()),
        // Guest-readable live probe of the Phase 7.1 browse parsers (prints counts and public mood names only).
        "moods-live" => {
            let m = core.moods().await?;
            println!("categories={} moods={}", m.len(), m.iter().filter(|x| x.is_mood).count());
            if let Some(first) = m.first() {
                let sec = core.mood_playlists(&first.id).await?;
                println!("first='{}' sections={} playlists={}", first.name, sec.len(), sec.iter().map(|x| x.playlists.len()).sum::<usize>());
            }
            if let Some(id) = a.first() {
                let d = core.playlist_description(music_core::service::Session::GUEST, id).await?;
                println!("description_chars={}", d.map(|x| x.chars().count()).unwrap_or(0));
            }
        }
        // Channels of the account, or change to one: `channels [id]` ("first" = the account's own).
        "channels" => {
            app.auth.validate().await;
            if let Some(id) = a.first() { app.auth.choose_channel(if id == "first" { "" } else { id }).await?; }
            for c in app.auth.channels().await? { println!("{} {} {} id={}", if c.chosen { "*" } else { " " }, c.name, c.handle, c.id); }
        }
        "playlist-diag" => {
            let s = app.auth.validate().await;
            if s != AuthState::Authenticated { println!("auth_state={s:?}"); return Err(CoreError::NotAuthenticated); }
            let id = a.first().ok_or(CoreError::InvalidInput("playlist id"))?;
            print!("{}", core.playlist_diag(id).await?);
        }
        "liked" | "albums" | "playlists" | "history" | "playlist" => {
            let s = app.auth.validate().await;
            if s != AuthState::Authenticated { println!("auth_state={s:?}"); return Err(CoreError::NotAuthenticated); }
            let s = app.auth.session()?;
            let (n, extra) = match cmd {
                "liked" => { core.refresh_liked(s, true).await?; let mut p = 1; while p < pages(a, 0) && core.more_liked(s).await? { p += 1; } (core.db.liked_tracks(s.account)?.len(), p) }
                "albums" => { core.refresh_saved_albums(s, true).await?; let mut p = 1; while p < pages(a, 0) && core.more_saved_albums(s).await? { p += 1; } (core.db.saved_albums(s.account)?.len(), p) }
                "playlists" => { core.refresh_playlists(s, true).await?; (core.db.library_playlists(s.account)?.len(), 1) }
                "history" => { core.refresh_history(s, true).await?; (core.db.history(s.account, 10_000)?.len(), 1) }
                _ => {
                    let id = a.first().ok_or(CoreError::InvalidInput("playlist id"))?;
                    core.refresh_playlist(s, id, true).await?;
                    let mut p = 1; while p < pages(a, 1) && core.more_playlist(s, id).await? { p += 1; }
                    (core.db.playlist_entries(s.account, id)?.len(), p)
                }
            };
            println!("{cmd}: items={n} pages_loaded={extra}");
        }
        "stream" | "expiry-check" => stream_cmd(app, cmd, a).await?,
        "seed-stats-demo" => seed_stats_demo(app)?,
        _ => usage(),
    }
    Ok(())
}

/// Sanitized stream smoke output: no URLs, no tokens.
async fn stream_cmd(app: &App, cmd: &str, a: &[String]) -> Result<(), CoreError> {
    use music_core::resolver::{FailureKind, ResolveRequest};
    use music_core::stream::{parse_expiry, preset_from_str, Expiry};
    let id = a.first().ok_or(CoreError::InvalidInput("video id"))?;
    let preset = a.get(1).and_then(|p| preset_from_str(p)).unwrap_or(music_core::models::QualityPreset::Maximum);
    let authed = app.auth.session().map(|s| s.authenticated).unwrap_or(false);
    let req = ResolveRequest::new(id, authed, preset);
    let src = app.resolver.resolve(&req).await.map_err(|e| {
        println!("ERROR class=resolve kind={:?}", e.kind);
        match e.kind {
            FailureKind::Network | FailureKind::Timeout => CoreError::Network,
            FailureKind::SessionInvalid => CoreError::SessionInvalid,
            _ => CoreError::RemoteData("stream resolution failed"),
        }
    })?;
    let d = src.descriptor();
    let now = app.resolver.clock().now_secs();
    match cmd {
        "expiry-check" => {
            let e = parse_expiry(src.url().unwrap_or(""));
            let label = match e { Expiry::At(t) => format!("at (in {}s)", t as i64 - now as i64), other => format!("{other:?}") };
            println!("expiry={label} needs_refresh={} freshness={:?}", src.needs_refresh(app.resolver.clock().as_ref()), d.freshness(app.resolver.clock().as_ref()));
        }
        _ => println!(
            "client={:?} itag={} codec={:?} container={:?} kbps={} duration_ms={:?} content_length={:?} expires_in_s={:?} cache_key={}",
            d.client, d.itag, d.codec, d.container, d.bitrate_bps / 1000, d.duration_ms, d.content_length,
            d.expires_at.map(|e| e as i64 - now as i64), d.cache_key
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalize_header;
    #[test]
    fn header_forms() {
        assert_eq!(normalize_header("Cookie: a=1; b=2\n"), "a=1; b=2");
        assert_eq!(normalize_header("cookie:a=1; b=2"), "a=1; b=2");
        assert_eq!(normalize_header("\"a=1; b=2\""), "a=1; b=2");
        assert_eq!(normalize_header("a=1; b=2"), "a=1; b=2");
    }
}


fn seed_stats_empty(dir: &std::path::Path) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let db_path = dir.join("app.db");
    let db = music_core::db::Db::open(&db_path).unwrap();
    db.with(|c| {
        c.execute_batch(
            "INSERT INTO tracks(id, title, duration_s, artist_name, fetched_at) VALUES ('h1', 'Prior Track', 200, 'Prior Artist', 100);
             INSERT INTO history(account_id, track_id, position, source, played_at) VALUES (1, 'h1', 0, 'local', 100), (1, 'h1', 1, 'local', 200), (1, 'h1', 2, 'local', 300);",
        )?;
        Ok(())
    }).unwrap();
    println!("seed-stats-empty: schema_version={}", db.schema_version().unwrap());
}

fn seed_stats_demo(app: &App) -> Result<(), CoreError> {
    use music_core::stats::ListenRecord;
    let db = &app.core.db;
    let now = music_core::db::now_secs();
    let tracks = [
        ("wycjnCCgUes", "Let It Happen", 467, "Tame Impala", "UCdI8evZgYsQguO2t8c0d6ig", "MPREb_C1", "Currents"),
        ("2SUwOgmvzK4", "The Less I Know The Better", 216, "Tame Impala", "UCdI8evZgYsQguO2t8c0d6ig", "MPREb_C1", "Currents"),
        ("5NV6Rdv1a3I", "Get Lucky", 369, "Daft Punk", "UC_kRDKYrUlrbtrSiyu5Tflg", "MPREb_RAM", "Random Access Memories"),
        ("FGBhQbmPwH8", "One More Time", 320, "Daft Punk", "UC_kRDKYrUlrbtrSiyu5Tflg", "MPREb_DC", "Discovery"),
        ("K2cYWfq--Nw", "Harder, Better, Faster, Stronger", 224, "Daft Punk", "UC_kRDKYrUlrbtrSiyu5Tflg", "MPREb_DC", "Discovery"),
        ("pXRviuL6vMY", "Stressed Out", 202, "Twenty One Pilots", "UCBQZwaNPFfJ1gZ1fLZpAEGw", "MPREb_BF", "Blurryface"),
    ];
    // Real `albums` / `artists` rows so Stats exercises the same joins as a live profile. Demo covers: one
    // distinct, valid YouTube thumbnail per album / artist (dev data only, never shipped).
    let covers = [("MPREb_C1", "wycjnCCgUes"), ("MPREb_RAM", "5NV6Rdv1a3I"), ("MPREb_DC", "FGBhQbmPwH8"), ("MPREb_BF", "pXRviuL6vMY")];
    let avatars = [("UCdI8evZgYsQguO2t8c0d6ig", "2SUwOgmvzK4"), ("UC_kRDKYrUlrbtrSiyu5Tflg", "K2cYWfq--Nw"), ("UCBQZwaNPFfJ1gZ1fLZpAEGw", "pXRviuL6vMY")];
    db.with(|c| {
        for (alid, vid) in covers {
            let t = tracks.iter().find(|t| t.5 == alid).unwrap();
            c.execute_batch(&format!("INSERT OR REPLACE INTO albums(id, title, artist_name, artist_id, cover_url, fetched_at) VALUES ('{alid}','{}','{}','{}','https://i.ytimg.com/vi/{vid}/hqdefault.jpg',{now})", t.6, t.3, t.4))?;
        }
        for (aid, vid) in avatars {
            let t = tracks.iter().find(|t| t.4 == aid).unwrap();
            c.execute_batch(&format!("INSERT OR REPLACE INTO artists(id, name, avatar_url, fetched_at) VALUES ('{aid}','{}','https://i.ytimg.com/vi/{vid}/hqdefault.jpg',{now})", t.3))?;
        }
        Ok(())
    })?;
    let mut seq = 1u64;
    // Seed 2026 last 45 days + 2025 year
    for day_off in 0..45i64 {
        if day_off % 7 == 5 && day_off > 4 { continue; } // keep a 4-day current streak + 6-day best streak
        let plays_today = if day_off == 3 { 8 } else { 2 + (day_off % 4) };
        for p in 0..plays_today {
            let (id, title, dur, artist, aid, alid, altitle) = tracks[((day_off + p) as usize) % tracks.len()];
            let ts = now - day_off * 86_400 - (p * 1800) - 3600;
            let skipped = (day_off + p) % 9 == 0;
            let listened_ms = if skipped { 12_000 } else { (dur as u64) * 1000 };
            db.upsert_listen(&ListenRecord {
                timeline: vec![], session_id: format!("demo-{seq}"),
                account_id: 1,
                track: TrackMeta {
                    id: id.into(), title: title.into(), duration_s: Some(dur),
                    artist_name: artist.into(), artist_id: Some(aid.into()),
                    album_id: Some(alid.into()), album_title: Some(altitle.into()),
                    cover_url: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
                },
                started_at: ts,
                ended_at: ts + (listened_ms / 1000) as i64,
                listened_ms,
                track_duration_ms: Some((dur as u64) * 1000),
                qualified_play: !skipped,
                skipped,
                end_reason: if skipped { "skipped" } else { "completed" }.into(),
                source_context: Some("demo".into()),
            })?;
            seq += 1;
        }
    }
    // Seed 2025 entries
    for m in 0..6i64 {
        let (id, title, dur, artist, aid, alid, altitle) = tracks[(m as usize) % tracks.len()];
        let ts = 1750000000i64 + m * 86_400 * 10;
        db.upsert_listen(&ListenRecord {
            timeline: vec![], session_id: format!("demo-2025-{seq}"),
            account_id: 1,
            track: TrackMeta {
                id: id.into(), title: title.into(), duration_s: Some(dur),
                artist_name: artist.into(), artist_id: Some(aid.into()),
                album_id: Some(alid.into()), album_title: Some(altitle.into()),
                cover_url: Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")),
            },
            started_at: ts, ended_at: ts + dur as i64,
            listened_ms: (dur as u64) * 1000, track_duration_ms: Some((dur as u64) * 1000),
            qualified_play: true, skipped: false, end_reason: "completed".into(), source_context: Some("demo".into()),
        })?;
        seq += 1;
    }
    println!("seed-stats-demo: seeded {} sessions", seq - 1);
    Ok(())
}
