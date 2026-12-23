//! Verification scenarios run inside the real app process (feature `selftest`, env `MUSIC_SELFTEST`).
//! They drive the same `PlayerHandle`, window functions and cache the tray/UI use, and append a
//! timestamped log to `<data dir>/selftest.log`. An external PowerShell script observes the OS side
//! (processes, SMTC session, media keys). Never compiled into release builds.

use crate::controller::{Cmd, PlayerHandle, PlayerState, Status};
use crate::{destroy_main_window, exit_app, open_main_window, AppState};
use music_core::domain::TrackMeta;
use music_core::queue::PlaybackContext;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// Unix-ms stamps of every finished page load of the main WebView (filled by `open_main_window`).
static PAGE_DONE: std::sync::Mutex<Vec<u128>> = std::sync::Mutex::new(Vec::new());

pub fn page_finished() {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    PAGE_DONE.lock().unwrap().push(ms);
}

fn pages_done() -> usize {
    PAGE_DONE.lock().unwrap().len()
}

/// Wait for a page load newer than `before`; returns elapsed ms from `t`.
async fn page_after(before: usize, t: Instant, max_ms: u64) -> Option<u128> {
    while t.elapsed().as_millis() < max_ms as u128 {
        if pages_done() > before {
            return Some(t.elapsed().as_millis());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    None
}

struct Log {
    f: std::fs::File,
    t0: Instant,
}
impl Log {
    fn check(&mut self, label: &str, pass: bool) {
        self.line(format!("CHECK {} {label}", if pass { "PASS" } else { "FAIL" }));
    }
    fn line(&mut self, s: impl AsRef<str>) {
        let _ = writeln!(self.f, "[{:>7}ms] {}", self.t0.elapsed().as_millis(), s.as_ref());
        let _ = self.f.flush();
    }
}

fn track(id: &str, title: &str, secs: u32) -> TrackMeta {
    TrackMeta {
        id: id.into(),
        title: title.into(),
        duration_s: Some(secs),
        artist_name: "Selftest Artist".into(),
        artist_id: None,
        album_id: None,
        album_title: Some("Selftest Album".into()),
        cover_url: None,
    }
}

async fn wait(p: &PlayerHandle, secs: u64, f: impl Fn(&PlayerState) -> bool) -> Option<Arc<PlayerState>> {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut rx = p.state.clone();
    loop {
        let s = rx.borrow_and_update().clone();
        if f(&s) {
            return Some(s);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() || tokio::time::timeout(left, rx.changed()).await.is_err() {
            return None;
        }
    }
}

fn partials(dir: &PathBuf) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("audio-cache")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    v.sort();
    v
}

pub fn spawn(app: AppHandle, name: String, dir: PathBuf) {
    tauri::async_runtime::spawn(async move {
        let f = std::fs::File::create(dir.join("selftest.log")).expect("log");
        let mut log = Log { f, t0: Instant::now() };
        let player = app.state::<AppState>().player.clone();
        log.line(format!("scenario={name} pid={}", std::process::id()));
        match name.as_str() {
            "offline" => offline(&app, &player, &mut log, &dir).await,
            "live" => live(&app, &player, &mut log, &dir).await,
            "play" => play(&app, &player, &mut log).await,
            "signin" => signin(&app, &mut log).await,
            "steady" => steady(&app, &player, &mut log, &dir).await,
            "video" => video(&app, &player, &mut log).await,
            "videoreal" => videoreal(&app, &player, &mut log).await,
            _ => log.line("unknown scenario"),
        }
        log.line("DONE");
    });
}

fn snap(p: &PlayerHandle) -> String {
    let s = p.snapshot();
    format!("status={:?} track={:?} pos={}ms dur={:?} cache={} err={:?}", s.status, s.track.as_ref().map(|t| t.title.clone()), s.position_ms, s.duration_ms, s.cache, s.error)
}

/// Seeded cache, no network: transport, gapless, tray destruction, media keys, restore, exit.
async fn offline(app: &AppHandle, p: &PlayerHandle, log: &mut Log, dir: &PathBuf) {
    tokio::time::sleep(Duration::from_secs(2)).await;
    log.line(format!("window_present={} first_page_loaded_unix_ms={:?}", app.get_webview_window("main").is_some(), PAGE_DONE.lock().unwrap().first()));
    let tracks = vec![track("AAAAAAAAAAA", "Tone A", 40), track("BBBBBBBBBBB", "Tone B", 40)];
    p.send(Cmd::PlayTracks { tracks, start: 0, context: PlaybackContext::Collection("selftest".into()) });
    let ok = wait(p, 15, |s| s.status == Status::Playing).await.is_some();
    log.line(format!("play -> playing={ok} {}", snap(p)));
    p.send(Cmd::SetVolume(20));

    p.send(Cmd::Pause);
    log.line(format!("pause -> paused={} {}", wait(p, 5, |s| s.status == Status::Paused).await.is_some(), snap(p)));
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let pos_paused = p.snapshot().position_ms;
    p.send(Cmd::Toggle);
    log.line(format!("resume -> playing={} (pos while paused {pos_paused}ms)", wait(p, 5, |s| s.status == Status::Playing).await.is_some()));

    p.send(Cmd::SeekMs(37_000));
    let seeked = wait(p, 8, |s| s.position_ms >= 37_000 && s.status == Status::Playing).await;
    log.line(format!("seek 37000 -> reached={} {}", seeked.is_some(), snap(p)));

    // Natural EOF of A must advance to B through the queue (gapless append adoption).
    let adv = wait(p, 15, |s| s.track.as_ref().is_some_and(|t| t.id == "BBBBBBBBBBB") && s.status == Status::Playing).await;
    log.line(format!("A ended naturally -> B playing={} {}", adv.is_some(), snap(p)));

    p.send(Cmd::Next);
    let ended = wait(p, 5, |s| s.status == Status::Ended || s.status == Status::Stopped).await;
    log.line(format!("manual Next at queue end (repeat off) -> ended={} {}", ended.is_some(), snap(p)));
    // restart for the tray phase
    p.send(Cmd::Select(p.snapshot().queue.first().map(|q| q.id).unwrap_or(1)));
    wait(p, 10, |s| s.status == Status::Playing).await;
    p.send(Cmd::SeekMs(2_000));

    log.line("MARK before_tray (window present)");
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line("MARK window_visible_playing");
    tokio::time::sleep(Duration::from_secs(3)).await;
    destroy_main_window(app);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    log.line(format!("MARK WEBVIEW_DESTROYED window_present={} {}", app.get_webview_window("main").is_some(), snap(p)));
    let p0 = p.snapshot().position_ms;
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line(format!("tray playback advanced {}ms over 3s (status {:?})", p.snapshot().position_ms.saturating_sub(p0), p.snapshot().status));
    log.line("MARK tray_playing_steady");
    tokio::time::sleep(Duration::from_secs(4)).await;
    log.line("READY_FOR_KEYS");
    tokio::time::sleep(Duration::from_secs(9)).await;
    log.line(format!("after media-key window -> {}", snap(p)));
    tokio::time::sleep(Duration::from_secs(5)).await;
    log.line(format!("READY_FOR_KEYS2 {}", snap(p)));
    tokio::time::sleep(Duration::from_secs(9)).await;
    log.line(format!("after second media-key window -> {}", snap(p)));

    let before = pages_done();
    let t = Instant::now();
    open_main_window(app);
    let loaded = page_after(before, t, 6000).await;
    log.line(format!("restore: tray-click to WebView page loaded = {loaded:?} ms"));
    open_main_window(app);
    open_main_window(app);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let wins = app.webview_windows().len();
    log.line(format!("restore: windows={wins} after 3 rapid opens {}", snap(p)));
    log.line("MARK window_restored");
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line(format!("still playing after restore -> {}", snap(p)));
    log.line(format!("cache dir: {:?}", partials(dir)));
    exit_app(app);
}

/// Real network (guest). Needs MUSIC_SELFTEST_QUERY. Covers native stream-record scenarios 21, 24-28.
async fn live(app: &AppHandle, p: &PlayerHandle, log: &mut Log, dir: &PathBuf) {
    let st = app.state::<AppState>();
    let query = std::env::var("MUSIC_SELFTEST_QUERY").unwrap_or_else(|_| "short instrumental".into());
    let s = music_core::service::Session::GUEST;
    let page = match st.app.core.search_category(s, &query, music_core::remote::SearchKind::Tracks).await {
        Ok(p) => p,
        Err(e) => {
            log.line(format!("search failed: {e}"));
            exit_app(app);
            return;
        }
    };
    let all: Vec<TrackMeta> = page.items.into_iter().filter_map(|i| if let music_core::domain::SearchItem::Track(t) = i { Some(t) } else { None }).collect();
    let mut cands: Vec<TrackMeta> = all.into_iter().filter(|t| t.duration_s.is_some_and(|d| (30..=190).contains(&d))).collect();
    cands.sort_by_key(|t| t.duration_s);
    log.line(format!("candidates: {:?}", cands.iter().map(|t| (t.id.clone(), t.duration_s)).collect::<Vec<_>>()));
    if cands.len() < 2 {
        log.line("not enough short tracks");
        exit_app(app);
        return;
    }
    let (t1, t2) = (cands[0].clone(), cands[1].clone());
    let ctx = || PlaybackContext::Collection("selftest".into());
    destroy_main_window(app); // live scenarios run in tray mode, like real background playback

    // 24: uncached track, beginning to natural EOF -> native stream-record finalisation.
    p.send(Cmd::PlayTracks { tracks: vec![t1.clone()], start: 0, context: ctx() });
    let started = Instant::now();
    let playing = wait(p, 30, |s| s.status == Status::Playing).await;
    log.line(format!("24: uncached play -> playing={} startup={}ms cache={} {}", playing.is_some(), started.elapsed().as_millis(), p.snapshot().cache, snap(p)));
    log.line(format!("24: cache dir while recording: {:?}", partials(dir)));
    let dur = t1.duration_s.unwrap_or(120) as u64;
    let ended = wait(p, dur + 60, |s| s.status == Status::Ended).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    log.line(format!("24: natural EOF -> ended={} {}", ended.is_some(), snap(p)));
    log.line(format!("24: cache dir after EOF: {:?}", partials(dir)));

    // 28: replay -> local file, no remote transfer.
    p.send(Cmd::PlayTracks { tracks: vec![t1.clone()], start: 0, context: ctx() });
    let started = Instant::now();
    let hit = wait(p, 10, |s| s.status == Status::Playing).await;
    log.line(format!("28: replay -> playing={} startup={}ms cache={} {}", hit.is_some(), started.elapsed().as_millis(), p.snapshot().cache, snap(p)));
    p.send(Cmd::SeekMs(10_000));
    tokio::time::sleep(Duration::from_secs(2)).await;
    log.line(format!("28: seek in cached file -> {}", snap(p)));
    p.send(Cmd::Stop);
    tokio::time::sleep(Duration::from_millis(500)).await;

    // 25: seek mid-track on an uncached track -> recording discarded.
    p.send(Cmd::PlayTracks { tracks: vec![t2.clone()], start: 0, context: ctx() });
    let t25 = Instant::now();
    wait(p, 30, |s| s.status == Status::Playing).await;
    log.line(format!("25: second uncached startup={}ms", t25.elapsed().as_millis()));
    wait(p, 30, |s| s.status == Status::Playing && s.position_ms > 3_000).await;
    log.line(format!("25: before seek cache={} dir={:?}", p.snapshot().cache, partials(dir)));
    p.send(Cmd::SeekMs(20_000));
    wait(p, 20, |s| s.position_ms >= 20_000).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    log.line(format!("25: after seek cache={} dir={:?} {}", p.snapshot().cache, partials(dir), snap(p)));
    p.send(Cmd::Stop);
    tokio::time::sleep(Duration::from_millis(600)).await;
    log.line(format!("25: after stop dir={:?}", partials(dir)));

    // 26: skip before EOF -> no cache entry.
    p.send(Cmd::PlayTracks { tracks: vec![t2.clone(), t1.clone()], start: 0, context: ctx() });
    wait(p, 30, |s| s.status == Status::Playing && s.position_ms > 3_000).await;
    log.line(format!("26: before skip dir={:?}", partials(dir)));
    p.send(Cmd::Next);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    log.line(format!("26: after skip (now {}) dir={:?}", snap(p), partials(dir)));

    // 21 + 27: simulated stream failure -> bounded recovery replaces the source; recording discarded.
    p.send(Cmd::PlayTracks { tracks: vec![t2.clone()], start: 0, context: ctx() });
    wait(p, 30, |s| s.status == Status::Playing && s.position_ms > 4_000).await;
    log.line(format!("27: before failure cache={} dir={:?}", p.snapshot().cache, partials(dir)));
    p.send(Cmd::DebugFail);
    let rec = wait(p, 3, |s| s.status == Status::Recovering).await;
    log.line(format!("21: failure -> recovering={} {}", rec.is_some(), snap(p)));
    let back = wait(p, 30, |s| s.status == Status::Playing && s.cache == "none").await;
    log.line(format!("21: recovered -> playing={} {}", back.is_some(), snap(p)));
    let pos = p.snapshot().position_ms;
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line(format!("21: progress after recovery {}ms -> {}ms; 27: dir={:?}", pos, p.snapshot().position_ms, partials(dir)));
    p.send(Cmd::Stop);
    tokio::time::sleep(Duration::from_millis(500)).await;
    log.line(format!("final cache dir: {:?}", partials(dir)));
    exit_app(app);
}

/// Long steady playback for CPU/RAM sampling: one 5-minute tone, visible then tray then restored.
/// Phase lengths: MUSIC_SELFTEST_VISIBLE_S / MUSIC_SELFTEST_TRAY_S (default 60 / 60).
async fn steady(app: &AppHandle, p: &PlayerHandle, log: &mut Log, _dir: &PathBuf) {
    let secs = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(60);
    tokio::time::sleep(Duration::from_secs(2)).await;
    log.line(format!("first_page_loaded_unix_ms={:?}", PAGE_DONE.lock().unwrap().first()));
    p.send(Cmd::PlayTracks { tracks: vec![track("AAAAAAAAAAA", "Tone A", 300)], start: 0, context: PlaybackContext::Collection("selftest".into()) });
    let ok = wait(p, 15, |s| s.status == Status::Playing).await.is_some();
    log.line(format!("play -> playing={ok} {}", snap(p)));
    p.send(Cmd::SetVolume(5));
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line(format!("MARK visible_start window_present={}", app.get_webview_window("main").is_some()));
    tokio::time::sleep(Duration::from_secs(secs("MUSIC_SELFTEST_VISIBLE_S"))).await;
    log.line(format!("MARK visible_end window_present={}", app.get_webview_window("main").is_some()));
    tokio::time::sleep(Duration::from_millis(1500)).await; // lets the external script sample the live tree
    destroy_main_window(app);
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line(format!("MARK tray_start window_present={} {}", app.get_webview_window("main").is_some(), snap(p)));
    tokio::time::sleep(Duration::from_secs(secs("MUSIC_SELFTEST_TRAY_S"))).await;
    log.line(format!("MARK tray_end {}", snap(p)));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    exit_app(app);
}

/// Login window lifecycle: opens the ephemeral window, destroys it as a user would, then checks the
/// InPrivate data folder is wiped. (Real Google sign-in needs a human; cookie harvesting is not exercised.)
async fn signin(app: &AppHandle, log: &mut Log) {
    let dirs = || -> Vec<String> {
        std::fs::read_dir(std::env::temp_dir()).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with("music-login-")).collect()).unwrap_or_default()
    };
    log.line(format!("stale_before={:?}", dirs()));
    let r = crate::signin::sign_in_google(app.clone()).await;
    log.line(format!("open -> {r:?}"));
    tokio::time::sleep(Duration::from_secs(10)).await;
    let w = app.get_webview_window("login");
    log.line(format!("login_window={} url_host={:?} dirs={:?}", w.is_some(), w.as_ref().and_then(|w| w.url().ok()).and_then(|u| u.host_str().map(String::from)), dirs()));
    log.line("MARK login_open");
    tokio::time::sleep(Duration::from_secs(2)).await;
    if let Some(w) = w { let _ = w.destroy(); }
    log.line("MARK login_destroyed");
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(40) && !dirs().is_empty() {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    log.line(format!("dirs_after={:?} after_ms={}", dirs(), t.elapsed().as_millis()));
    tokio::time::sleep(Duration::from_secs(1)).await;
    exit_app(app);
}

/// Plays MUSIC_SELFTEST_TRACK with the stored session and logs state for 25 s.
async fn play(app: &AppHandle, p: &PlayerHandle, log: &mut Log) {
    let id = std::env::var("MUSIC_SELFTEST_TRACK").unwrap_or_default();
    log.line(format!("auth={:?}", app.state::<AppState>().app.auth.state()));
    p.send(Cmd::PlayTracks { tracks: vec![track(&id, "T", 280)], start: 0, context: PlaybackContext::Collection("selftest".into()) });
    for _ in 0..25 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        log.line(snap(p));
    }
    exit_app(app);
}

/// v0.3.0 Phase 3 prototype check. MUSIC_SELFTEST_VIDEO_A / _B = local files or URLs (first and second quality). Plays the tone,
/// opens a video surface on demand, swaps quality, then closes it and checks the audio-only configuration is restored.
async fn video(app: &AppHandle, p: &PlayerHandle, log: &mut Log) {
    let a = std::env::var("MUSIC_SELFTEST_VIDEO_A").unwrap_or_default();
    let b = std::env::var("MUSIC_SELFTEST_VIDEO_B").unwrap_or_default();
    let hold = std::env::var("MUSIC_SELFTEST_HOLD_S").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(8);
    let info = |i: crate::engine::VideoInfo| format!("vo={} configured={} hwdec={} codec={} {}x{} fps={:.0} drops={} avsync={:.3}", i.vo, i.configured, i.hwdec, i.codec, i.width, i.height, i.fps, i.drops, i.sync);
    tokio::time::sleep(Duration::from_secs(2)).await;
    p.send(Cmd::PlayTracks { tracks: vec![track("AAAAAAAAAAA", "Tone A", 300)], start: 0, context: PlaybackContext::Collection("selftest".into()) });
    let ok = wait(p, 15, |s| s.status == Status::Playing).await.is_some();
    log.line(format!("play -> playing={ok} {}", snap(p)));
    p.send(Cmd::SetVolume(5));
    tokio::time::sleep(Duration::from_secs(4)).await;
    log.line("MARK audio_only");
    log.line(format!("audio-only video state: {}", info(p.video_info().await)));
    tokio::time::sleep(Duration::from_secs(hold)).await;
    // Surface opens: window first, then engine.
    let wid = crate::video::surface::show(app, [40, 80, 960, 540]).await;
    log.line(format!("surface show -> {:?}", wid.as_ref().map(|_| "ok")));
    let Ok(wid) = wid else { return };
    let t_start = Instant::now();
    let r = p.video_start(p.snapshot().video_epoch.unwrap(), wid, a).await;
    log.line(format!("video_start({} ms) -> {:?}", t_start.elapsed().as_millis(), r));
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line("MARK video_a");
    log.line(format!("A: {} | {}", info(p.video_info().await), snap(p)));
    tokio::time::sleep(Duration::from_secs(hold)).await;
    log.line(format!("A later: {}", info(p.video_info().await)));
    if !b.is_empty() {
        let r = p.video_swap(p.snapshot().video_epoch.unwrap(), b).await;
        log.line(format!("video_swap -> {r:?}"));
        tokio::time::sleep(Duration::from_secs(3)).await;
        log.line("MARK video_b");
        log.line(format!("B: {} | {}", info(p.video_info().await), snap(p)));
        tokio::time::sleep(Duration::from_secs(hold)).await;
        log.line(format!("B later: {}", info(p.video_info().await)));
    }
    p.video_stop().await;
    crate::video::surface::hide(app).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line("MARK video_closed");
    log.line(format!("closed: {} | surface_open={} | {}", info(p.video_info().await), crate::video::surface::is_open(), snap(p)));
    tokio::time::sleep(Duration::from_secs(hold)).await;
    log.line(format!("MARK end {}", snap(p)));
    exit_app(app);
}

/// Real synchronized music video: the app's own resolver supplies the audio and the video-only streams of one provider video id
/// (same timeline), driven through `VideoManager` exactly as the UI commands will. Checks first frame, hardware decode, pause, seek,
/// quality changes (incl. optional 4K), a track change, a soak, and that every video resource is released afterwards.
/// MUSIC_SELFTEST_TRACK = video id, MUSIC_SELFTEST_SOAK_S = soak seconds, MUSIC_SELFTEST_ID2 = second track for the track change.
async fn videoreal(app: &AppHandle, p: &PlayerHandle, log: &mut Log) {
    use crate::video::QualityChoice as Q;
    let id = std::env::var("MUSIC_SELFTEST_TRACK").unwrap_or_else(|_| "dQw4w9WgXcQ".into());
    let id2 = std::env::var("MUSIC_SELFTEST_ID2").unwrap_or_default();
    let hold_q = std::env::var("MUSIC_SELFTEST_HOLD_Q").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(14);
    let soak = std::env::var("MUSIC_SELFTEST_SOAK_S").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(30);
    let st = app.state::<AppState>();
    let info = |i: crate::engine::VideoInfo| format!("vo={} cfg={} hwdec={} {}x{} fps={:.0} drops={} avsync={:.3} frame={} t={:.2}", i.vo, i.configured, i.hwdec, i.width, i.height, i.fps, i.drops, i.sync, i.frame, i.time_pos);
    tokio::time::sleep(Duration::from_secs(2)).await;
    p.send(Cmd::SetVolume(0));
    p.send(Cmd::PlayTracks { tracks: vec![track(&id, "Real", 213)], start: 0, context: PlaybackContext::Collection("selftest".into()) });
    let ok = wait(p, 40, |s| s.status == Status::Playing && s.position_ms > 1500).await.is_some();
    log.line(format!("play real -> playing={ok} {}", snap(p)));
    if !ok { exit_app(app); return; }
    tokio::time::sleep(Duration::from_secs(1)).await;
    log.line("MARK audio_only");
    tokio::time::sleep(Duration::from_secs(4)).await;
    let open = |q: Q, allow: bool| crate::video_mgr::OpenRequest { track_id: id.clone(), video_id: id.clone(), confirmed: true, segments: vec![], quality: q, allow_4k: allow, rect: [40, 80, 960, 540], accept_unmapped: false };
    let before = p.video_info().await.audio_pts;
    let start = Instant::now();
    let r = match crate::commands::video_open(app.state::<AppState>(), app.clone(), id.clone(), id.clone(), "auto".into(), [40,80,960,540], false).await {
        Ok(r) => r,
        Err(_) => { log.check("open command", false); exit_app(app); return; }
    };
    log.line(format!("open elapsed={}ms audio advance={:.3}s ready={:?}ms resync={}", start.elapsed().as_millis(), p.video_info().await.audio_pts - before, r.ready_ms, r.resynced));
    let audio_elapsed = p.video_info().await.audio_pts - before;
    log.check("audio runs through video open", (audio_elapsed - start.elapsed().as_secs_f64()).abs() <= 0.5);
    log.check("automatic quality <= 1080 and 4K opt-in off", r.height.is_some_and(|h| h <= 1080)
        && r.offered.iter().all(|h| *h <= 1080));
    log.line(format!("open auto -> phase={} h={:?} codec={:?} hw={:?} ttff={:?}ms params={:?}ms offered={:?} msg={:?}", r.phase, r.height, r.codec, r.hwdec, r.first_frame_ms, r.params_ms, r.offered, r.message));
    if r.phase != "playing" { exit_app(app); return; }
    tokio::time::sleep(Duration::from_secs(6)).await;
    log.line("MARK video_auto");
    log.line(format!("auto: {} | {}", info(p.video_info().await), snap(p)));
    if std::env::var_os("MUSIC_TEST_STRESS").is_some() {
        let was = p.snapshot();
        p.send(Cmd::Pause);
        let _ = wait(p, 5, |s| s.status == Status::Paused).await;
        let paused = p.video_info().await.time_pos;
        let capped = st.video.set_quality(&st, app, Q::Manual(2160), false).await;
        log.check("4K disabled while paused", capped.phase == "playing" && capped.height.is_some_and(|h| h <= 1080)
            && capped.offered.iter().all(|&h| h <= 1080) && p.snapshot().status == Status::Paused
            && (p.video_info().await.time_pos - paused).abs() < 0.15);
        p.send(Cmd::Play);
        let _ = wait(p, 5, |s| s.status == Status::Playing).await;
        let high = st.video.set_quality(&st, app, Q::Manual(2160), true).await;
        let actual = p.video_info().await;
        log.line(format!("stress high quality {high:?}, actual {actual:?}"));
        log.check("software fallback matches output", high.phase == "playing" && high.height == Some(actual.height as u32)
            && actual.height <= 1080 && (actual.hwdec.is_empty() || actual.hwdec == "no") && high.message.is_some());
        st.video.close(&st, app).await;
        let opening = st.video.open(&st, app, open(Q::Manual(720), false));
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            st.video.close(&st, app).await;
        };
        tokio::join!(opening, cancel);
        log.check("cancel in flight", st.video.status().phase == "closed" && !crate::video::surface::is_open()
            && p.video_info().await.external_tracks == 0 && p.snapshot().entry_id == was.entry_id);
        let slow = st.video.open(&st, app, open(Q::Manual(720), false));
        let replace = async {
            tokio::time::sleep(Duration::from_millis(70)).await;
            st.video.open(&st, app, open(Q::Manual(480), false)).await
        };
        let (_, newer) = tokio::join!(slow, replace);
        log.check("last open wins", newer.phase == "playing" && newer.height == Some(480) && p.video_info().await.external_tracks == 1);
        let late = st.video.reserve(&st, &id);
        p.send(Cmd::AddToQueue(track(&id, "Duplicate", 213)));
        p.send(Cmd::Next);
        let next = wait(p, 30, |s| s.entry_id != was.entry_id && s.status == Status::Playing).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Some(t) = late { st.video.open_reserved(&st, app, open(Q::Manual(720), false), t).await; }
        log.check("same ID different entry", next.is_some() && st.video.status().phase == "closed"
            && !crate::video::surface::is_open() && p.video_info().await.external_tracks == 0);
        let mut invalid = open(Q::Manual(720), false);
        invalid.segments = vec![crate::video::Segment { start_ms: 5000, twin_start_ms: 1000, duration_ms: 1000 }];
        let failed = st.video.open(&st, app, invalid).await;
        log.check("bad map leaves audio playing", failed.phase == "error" && p.snapshot().status == Status::Playing && !crate::video::surface::is_open());
        exit_app(app);
        return;
    }
    if std::env::var_os("MUSIC_TEST_QUICK").is_some() {
        st.video.close(&st, app).await;
        exit_app(app);
        return;
    }
    if let Ok(d) = std::env::var("MUSIC_SELFTEST_SHOTDIR") { p.send(Cmd::VideoShot(format!("{d}\\auto.png"))); tokio::time::sleep(Duration::from_secs(2)).await; }
    let mut alt = open(Q::Manual(720), false);
    alt.confirmed = false;
    let confirm = st.video.open(&st, app, alt).await;
    log.check("confirmation leaves active session intact", confirm.phase == "needs_confirm" && st.video.status().phase == "playing" && p.video_info().await.external_tracks == 1);
    // pause: position and frame must hold
    p.send(Cmd::Pause);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let a = p.video_info().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let b = p.video_info().await;
    log.check("paused picture holds", a.rendered && b.rendered && (a.time_pos - b.time_pos).abs() < 0.05 && a.frame == b.frame);
    log.line(format!("pause: t {:.2}->{:.2} frame {}->{} (hold={})", a.time_pos, b.time_pos, a.frame, b.frame, (a.time_pos - b.time_pos).abs() < 0.05 && a.frame == b.frame));
    p.send(Cmd::Play);
    tokio::time::sleep(Duration::from_secs(2)).await;
    // seek: both clocks follow
    p.send(Cmd::SeekMs(30_000));
    tokio::time::sleep(Duration::from_secs(4)).await;
    let c = p.video_info().await;
    log.check("seek and sync", c.rendered && (30.0..36.0).contains(&c.time_pos) && c.sync.abs() < 0.15);
    log.line(format!("seek 30s: {} | {}", info(c.clone()), snap(p)));
    // Validate the original ladder. A failed decoder must not make a requested
    // hardware rendition silently disappear from the assertions.
    let mut initial_ladder = vec![];
    for (label, q) in [("480", Q::Manual(480)), ("720", Q::Manual(720)), ("1080", Q::Manual(1080)), ("1440", Q::Manual(1440)), ("2160", Q::Manual(2160)), ("auto", Q::Auto { ceiling: 1080 })] {
        let before = p.video_info().await.audio_pts;
        let t0 = Instant::now();
        log.line(format!("MARK switching_{label}"));
        let r = st.video.set_quality(&st, app, q, true).await;
        let elapsed = t0.elapsed().as_secs_f64();
        let after = p.video_info().await;
        let delta = after.audio_pts - before;
        log.line(format!("MARK video_{label}"));
        log.line(format!("quality {label}: actual={:?} codec={:?} elapsed={elapsed:.3}s audio_advance={delta:.3}s resync={} message={:?}", r.height, r.codec, r.resynced, r.message));
        if initial_ladder.is_empty() { initial_ladder = r.offered.clone(); }
        let offered = label.parse::<u32>().ok().filter(|h| initial_ladder.contains(h));
        log.check("quality state", r.phase == "playing" && offered.is_none_or(|h| r.height == Some(h)) && r.height == Some(after.height as u32)
            && r.hwdec.as_deref() == Some(after.hwdec.as_str()) && after.external_tracks == 1 && after.rendered
            && (after.height <= 1080 || (!after.hwdec.is_empty() && after.hwdec != "no" && label != "auto")));
        if std::env::var("MUSIC_MPV_VIDEO_OPTS").as_deref() == Ok("hwdec=no") {
            log.check("software cap", after.height <= 1080 && (after.hwdec.is_empty() || after.hwdec == "no"));
        }
        log.check("audio runs through quality change", delta.is_finite() && (delta - elapsed).abs() <= 0.5);
        tokio::time::sleep(Duration::from_secs(hold_q)).await;
        let settled = p.video_info().await;
        log.line(format!("quality {label} settled {}", info(settled.clone())));
        log.check("settled sync", settled.rendered && settled.sync.abs() < 0.15);
        if settled.height == 2160 {
            if let Ok(d) = std::env::var("MUSIC_SELFTEST_SHOTDIR") { p.send(Cmd::VideoShot(format!("{d}\\q2160.png"))); }
        }
    }
    if st.video.status().phase != "playing" {
        log.check("quality ladder completed", false);
        exit_app(app);
        return;
    }
    // Ensure the requested soak fits before EOF and exercise seeking back.
    p.send(Cmd::SeekMs(5_000));
    tokio::time::sleep(Duration::from_secs(5)).await;
    log.line("MARK soak_start");
    let d0 = p.video_info().await.drops;
    let mut stalls = 0;
    let mut worst = 0.0_f64;
    for _ in 0..soak {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let i = p.video_info().await;
        if !i.rendered || i.buffering || !i.sync.is_finite() { stalls += 1; }
        worst = worst.max(i.sync.abs());
    }
    log.line(format!("soak stalls={stalls} peak_abs_sync={worst:.3}s"));
    log.check("sustained playback", stalls == 0 && worst < 0.2 && p.snapshot().status == Status::Playing);
    let d1 = p.video_info().await;
    log.line(format!("soak {soak}s: drops {}->{} {} | {}", d0, d1.drops, info(d1.clone()), snap(p)));
    log.line("MARK soak_end");
    st.video.close(&st, app).await;
    let off = p.video_info().await;
    log.check("close restores audio only", !off.configured && off.external_tracks == 0 && !crate::video::surface::is_open() && p.snapshot().status == Status::Playing);
    let Some(stale) = st.video.reserve(&st, &id) else {
        log.check("audio still loaded", false);
        exit_app(app);
        return;
    };
    st.video.close(&st, app).await;
    let delayed = st.video.open_reserved(&st, app, open(Q::Manual(720), false), stale).await;
    log.check("late lookup after close", delayed.phase == "closed" && !crate::video::surface::is_open());
    let mut mapped = open(Q::Manual(720), false);
    mapped.segments = vec![crate::video::Segment { start_ms: 0, twin_start_ms: 1000, duration_ms: 10000 },
        crate::video::Segment { start_ms: 10000, twin_start_ms: 12000, duration_ms: 190000 }];
    p.send(Cmd::SeekMs(5000));
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mapped_status = st.video.open(&st, app, mapped).await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    let m = p.video_info().await;
    log.check("synthetic map across cut", mapped_status.phase == "playing" && m.time_pos > 10.0 && m.rendered && m.audio_delay == 0.0 && m.sync.abs() < 0.15);
    st.video.close(&st, app).await;
    let reopened = st.video.open(&st, app, open(Q::Manual(1080), false)).await;
    log.check("reopen", reopened.phase == "playing" && p.video_info().await.external_tracks == 1);
    if !id2.is_empty() {
        p.send(Cmd::AddToQueue(track(&id2, "Second", 200)));
        p.send(Cmd::Next);
        tokio::time::sleep(Duration::from_secs(6)).await;
        let s = st.video.status();
        log.check("track change closes video", s.phase == "closed" && !crate::video::surface::is_open() && p.video_info().await.external_tracks == 0);
        log.line(format!("track change: video phase={} ({}) | surface_open={} | {}", s.phase, info(p.video_info().await), crate::video::surface::is_open(), snap(p)));
    }
    st.video.close(&st, app).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    log.line("MARK video_closed");
    log.line(format!("closed: {} | surface_open={} | {}", info(p.video_info().await), crate::video::surface::is_open(), snap(p)));
    tokio::time::sleep(Duration::from_secs(8)).await;
    log.line("MARK end");
    exit_app(app);
}
