//! Windows application backend. The Rust process owns playback (libmpv), the shared queue, the
//! cache, SMTC and the tray; the WebView is a disposable presentation layer (spec 3.2, 20).

pub mod align;
pub mod audio_fx;
pub mod bars;
pub mod books;
pub mod cache;
pub mod commands;
pub mod controller;
pub mod discord;
pub mod engine;
pub mod links;
pub mod local_files;
pub mod feed;
pub use music_core::{lyrics_sync, player_js};
pub mod ready;
pub mod palette;
pub mod signin;
pub mod stats_recorder;
pub mod update;
pub mod update_cmds;
pub mod video;
pub mod version;
pub mod video_mgr;
#[cfg(feature = "selftest")]
mod selftest;
#[cfg(windows)]
pub mod smtc;

use cache::AudioCache;
use controller::{Cmd, Deps, PlayerHandle, PlayerState, QueueItem, Status};
use music_core::bootstrap::{open_app, App};
use music_core::domain::{HistoryEntry, PlaylistEntry, PlaylistMeta, TrackMeta};
use music_core::models::{AuthState, RepeatMode};
use music_core::queue::PlaybackContext;
use music_core::service::Session;
use std::path::{Path, PathBuf};
use music_core::service::SearchTicket;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub(crate) const MAIN: &str = "main";

pub struct AppState {
    /// Music files on this PC.
    pub local: Arc<music_core::local::Local>,
    /// Audiobooks on the user's own server.
    pub books: Arc<music_core::books::Books>,
    pub ready: Arc<ready::Ready>,
    pub matches: version::Matches,
    pub app: Arc<App>,
    pub player: PlayerHandle,
    pub cache: Arc<AudioCache>,
    #[cfg(windows)]
    pub smtc: Mutex<Option<Arc<smtc::Smtc>>>,
    pub exiting: std::sync::atomic::AtomicBool,
    pub discord: discord::DiscordHandle,
    /// Core search tickets keyed by the frontend's input sequence number.
    pub tickets: Mutex<HashMap<u64, SearchTicket>>,
    /// A link that launched the app before a window existed (custom URI protocol).
    pub pending_link: Mutex<Option<String>>,
    /// On-demand video surface (nothing allocated until a surface opens).
    pub video: Arc<video_mgr::VideoManager>,
}

pub(crate) fn session_of(app: &App) -> Session {
    app.auth.session().unwrap_or(Session::GUEST)
}

pub(crate) fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------------------
// IPC commands (frontend -> backend). The frontend never owns playback state.
// ---------------------------------------------------------------------------------------

#[tauri::command]
fn player_state(st: tauri::State<AppState>) -> Arc<PlayerState> {
    st.player.snapshot()
}

#[tauri::command]
fn player_queue(st: tauri::State<AppState>) -> Vec<QueueItem> {
    st.player.snapshot().queue.as_ref().clone()
}

#[tauri::command]
fn play_tracks(st: tauri::State<AppState>, tracks: Vec<TrackMeta>, start: usize, context: String) {
    let ctx = match context.split_once(':') {
        Some(("playlist", id)) => PlaybackContext::Playlist(id.into()),
        Some(("album", id)) => PlaybackContext::Album(id.into()),
        Some(("artist", id)) => PlaybackContext::Artist(id.into()),
        _ if context == "liked" => PlaybackContext::LikedSongs,
        _ => PlaybackContext::Collection(context),
    };
    st.player.send(Cmd::PlayTracks { tracks, start, context: ctx });
}

#[tauri::command]
fn play_single(st: tauri::State<AppState>, track: TrackMeta) {
    st.player.send(Cmd::PlaySingle(track));
}

#[tauri::command]
fn transport(st: tauri::State<AppState>, action: String) {
    let c = match action.as_str() {
        "play" => Cmd::Play,
        "pause" => Cmd::Pause,
        "toggle" => Cmd::Toggle,
        "stop" => Cmd::Stop,
        "next" => Cmd::Next,
        "previous" => Cmd::Previous,
        _ => return,
    };
    st.player.send(c);
}

#[tauri::command]
fn seek(st: tauri::State<AppState>, ms: u64) {
    st.player.send(Cmd::SeekMs(ms));
}

#[tauri::command]
fn set_volume(st: tauri::State<AppState>, volume: u8) {
    st.player.send(Cmd::SetVolume(volume));
}

#[tauri::command]
fn set_shuffle(st: tauri::State<AppState>, on: bool) {
    st.player.send(Cmd::SetShuffle(on));
}

#[tauri::command]
fn set_repeat(st: tauri::State<AppState>, mode: String) {
    st.player.send(Cmd::SetRepeat(match mode.as_str() {
        "all" => RepeatMode::All,
        "one" => RepeatMode::One,
        _ => RepeatMode::Off,
    }));
}

#[tauri::command]
fn queue_select(st: tauri::State<AppState>, id: u64) {
    st.player.send(Cmd::Select(id));
}

#[tauri::command]
fn queue_remove(st: tauri::State<AppState>, id: u64) {
    st.player.send(Cmd::Remove(id));
}

#[tauri::command]
fn queue_play_next(st: tauri::State<AppState>, track: TrackMeta) {
    st.player.send(Cmd::PlayNext(track));
}

#[tauri::command]
fn queue_add(st: tauri::State<AppState>, track: TrackMeta) {
    st.player.send(Cmd::AddToQueue(track));
}

#[tauri::command]
fn queue_clear_upcoming(st: tauri::State<AppState>) {
    st.player.send(Cmd::ClearUpcoming);
}

#[tauri::command]
fn queue_clear(st: tauri::State<AppState>) {
    st.player.send(Cmd::ClearQueue);
}

/// Local-first library reads (14.4): cached rows return at once and a stale scope refreshes in the
/// background, announcing `library-updated` (payload = scope key) when new data was applied. With
/// nothing cached yet, the first read waits for the network.
fn spawn_refresh<F>(app: AppHandle, key: String, f: F)
where
    F: std::future::Future<Output = music_core::error::CoreResult<music_core::service::Refresh>> + Send + 'static,
{
    tauri::async_runtime::spawn(async move {
        if let Ok(music_core::service::Refresh::Applied) = f.await {
            let _ = app.emit("library-updated", key);
        }
    });
}

#[tauri::command]
async fn library_liked(app: AppHandle, st: tauri::State<'_, AppState>) -> Result<Vec<TrackMeta>, String> {
    let s = session_of(&st.app);
    let local = st.app.core.db.liked_tracks(s.account).map_err(err)?;
    if s.authenticated {
        if local.is_empty() {
            let _ = st.app.core.refresh_liked_all(s, false).await;
            return st.app.core.db.liked_tracks(s.account).map_err(err);
        }
        let a = st.app.clone();
        spawn_refresh(app, "liked".into(), async move { a.core.refresh_liked_all(s, false).await });
    }
    Ok(local)
}

#[tauri::command]
async fn library_playlists(app: AppHandle, st: tauri::State<'_, AppState>) -> Result<Vec<PlaylistMeta>, String> {
    let s = session_of(&st.app);
    let local = st.app.core.db.library_playlists(s.account).map_err(err)?;
    if s.authenticated {
        if local.is_empty() {
            let _ = st.app.core.refresh_playlists_all(s, false).await;
            return st.app.core.db.library_playlists(s.account).map_err(err);
        }
        let a = st.app.clone();
        spawn_refresh(app, "playlists".into(), async move { a.core.refresh_playlists_all(s, false).await });
    }
    Ok(local)
}

#[tauri::command]
async fn library_playlist(app: AppHandle, st: tauri::State<'_, AppState>, id: String) -> Result<Vec<PlaylistEntry>, String> {
    if music_core::local::is_local(&id) {
        let l = st.local.list(&id).map_err(err)?;
        return Ok(l.into_iter().enumerate().map(|(i, (entry_id, track))| PlaylistEntry { entry_id, position: i as i64, track, remote_set_video_id: None }).collect());
    }
    let s = session_of(&st.app);
    let local = st.app.core.db.playlist_entries(s.account, &id).map_err(err)?;
    // Guests too: public playlists (mood and search results) load anonymously; the cache row comes from `playlist_prepare`.
    if local.is_empty() {
        let _ = st.app.core.refresh_playlist_all(s, &id, false).await;
        return st.app.core.db.playlist_entries(s.account, &id).map_err(err);
    }
    let a = st.app.clone();
    let pid = id.clone();
    spawn_refresh(app, format!("playlist:{id}"), async move { a.core.refresh_playlist_all(s, &pid, false).await });
    Ok(local)
}

#[tauri::command]
async fn library_history(st: tauri::State<'_, AppState>) -> Result<Vec<HistoryEntry>, String> {
    let s = session_of(&st.app);
    if s.authenticated {
        let _ = st.app.core.refresh_history(s, false).await;
    }
    st.app.core.db.history(s.account, 100).map_err(err)
}

pub(crate) fn auth_label(s: AuthState) -> &'static str {
    match s {
        AuthState::NoSession => "no_session",
        AuthState::Validating => "validating",
        AuthState::Authenticated => "authenticated",
        AuthState::TemporarilyUnavailable => "temporarily_unavailable",
        AuthState::InvalidOrExpired => "invalid_or_expired",
        AuthState::Guest => "guest",
    }
}

#[tauri::command]
fn auth_state(st: tauri::State<AppState>) -> &'static str {
    auth_label(st.app.auth.state())
}

/// Cookie import (6.1): accepts a raw `Cookie:` header value or a Netscape cookies.txt body.
/// The text is handed straight to the core, which stores it only as a DPAPI blob.
#[tauri::command]
async fn import_cookies(st: tauri::State<'_, AppState>, text: String) -> Result<&'static str, String> {
    let t = text.trim();
    let is_netscape = t.lines().any(|l| l.split('\t').count() >= 7);
    let r = if is_netscape {
        st.app.auth.import_cookies_txt(t).await
    } else {
        let header = t.strip_prefix("Cookie:").or_else(|| t.strip_prefix("cookie:")).unwrap_or(t).trim().to_string();
        st.app.auth.import_cookie_header(header).await
    };
    r.map(auth_label).map_err(err)
}

#[tauri::command]
async fn sign_out(st: tauri::State<'_, AppState>, app: AppHandle) -> Result<(), String> {
    st.video.close(&st, &app).await;
    st.app.auth.sign_out().await.map_err(err)
}

#[derive(serde::Serialize)]
struct Channels {
    channels: Vec<music_core::domain::Channel>,
    /// There is a choice, and it has not been made yet.
    ask: bool,
}
/// The channels of the signed-in account; each has its own library.
#[tauri::command]
async fn account_channels(st: tauri::State<'_, AppState>) -> Result<Channels, String> {
    let channels = st.app.auth.channels().await.map_err(err)?;
    Ok(Channels { ask: channels.len() > 1 && !st.app.auth.channel_asked(), channels })
}
#[tauri::command]
async fn account_choose(app: AppHandle, st: tauri::State<'_, AppState>, id: String) -> Result<(), String> {
    st.app.auth.choose_channel(&id).await.map_err(err)?;
    // Hearts and the library of the other channel are not on this PC yet.
    let s = session_of(&st.app);
    let (a, b) = (st.app.clone(), st.app.clone());
    spawn_refresh(app.clone(), "liked".into(), async move { a.core.refresh_liked_all(s, false).await });
    spawn_refresh(app, "albums".into(), async move { b.core.refresh_saved_albums_all(s, false).await });
    Ok(())
}

#[derive(serde::Serialize)]
struct CacheInfo {
    usage_bytes: u64,
    cap_bytes: u64,
}

#[tauri::command]
fn cache_info(st: tauri::State<AppState>) -> CacheInfo {
    CacheInfo { usage_bytes: st.cache.usage(), cap_bytes: st.cache.cap() }
}

/// Presets (11.2) in decimal MB: 0 disables.
#[tauri::command]
fn set_cache_cap_mb(st: tauri::State<AppState>, mb: u64) {
    let bytes = mb * 1_000_000;
    let _ = st.app.core.db.set_setting("cache_cap_bytes", &bytes.to_string());
    st.player.send(Cmd::SetCacheCap(bytes));
}

#[tauri::command]
fn clear_cache(st: tauri::State<AppState>) {
    st.player.send(Cmd::ClearCache);
}

/// Accent colour `#rrggbb` of an allow-listed artwork URL, or null (neutral/unavailable).
#[tauri::command]
async fn art_palette(cache: tauri::State<'_, palette::PaletteCache>, url: String) -> Result<Option<String>, ()> {
    Ok(cache.color(&url).await.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")))
}

#[tauri::command]
fn ui_state_get(st: tauri::State<AppState>) -> Option<String> {
    st.app.core.db.get_setting("ui.state").ok().flatten()
}

#[tauri::command]
fn ui_state_set(st: tauri::State<AppState>, json: String) {
    if json.len() < 16_384 {
        let _ = st.app.core.db.set_setting("ui.state", &json);
    }
}

// ---------------------------------------------------------------------------------------
// Mini-player: a small always-on-top window created on demand (own WebView, own narrow capability).
// Opening it frees the main WebView (same as close-to-tray); expanding recreates the main window.
// ---------------------------------------------------------------------------------------

const MINI: &str = "mini";

fn save_mini_geometry(app: &AppHandle, w: &tauri::WebviewWindow) {
    if let (Ok(pos), Some(st)) = (w.outer_position(), app.try_state::<AppState>()) {
        let json = format!("{{\"x\":{},\"y\":{}}}", pos.x, pos.y);
        let _ = st.app.core.db.set_setting("ui.mini", &json);
    }
}

fn saved_mini_position(app: &AppHandle) -> Option<(i32, i32)> {
    let st = app.try_state::<AppState>()?;
    let v: serde_json::Value = serde_json::from_str(&st.app.core.db.get_setting("ui.mini").ok()??).ok()?;
    Some((v["x"].as_i64()? as i32, v["y"].as_i64()? as i32))
}

#[tauri::command]
async fn mini_open(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(MINI) {
        let _ = w.set_focus();
        return Ok(());
    }
    let mut b = WebviewWindowBuilder::new(&app, MINI, WebviewUrl::App("index.html".into()))
        .title("Marlow mini player")
        .inner_size(380.0, 136.0)
        .resizable(false)
        .maximizable(false)
        .decorations(false)
        .always_on_top(true);
    if let Some((x, y)) = saved_mini_position(&app).filter(|(x, _)| *x > -10_000) {
        b = b.position(x as f64, y as f64);
    } else if let Ok(Some(m)) = app.primary_monitor() {
        let sf = m.scale_factor();
        let (mw, mh) = (m.size().width as f64 / sf, m.size().height as f64 / sf);
        b = b.position((m.position().x as f64 / sf + mw - 412.0).max(0.0), (m.position().y as f64 / sf + mh - 208.0).max(0.0));
    }
    if let Some((x, y)) = test_position() {
        b = b.position(x, y).focused(false);
    }
    let w = b.build().map_err(|e| e.to_string())?;
    let h = app.clone();
    w.on_window_event(move |ev| {
        if let WindowEvent::CloseRequested { .. } = ev {
            if let Some(mw) = h.get_webview_window(MINI) {
                save_mini_geometry(&h, &mw);
            }
        }
    });
    destroy_main_window(&app);
    Ok(())
}

#[tauri::command]
fn mini_close(app: AppHandle) {
    if let Some(w) = app.get_webview_window(MINI) {
        save_mini_geometry(&app, &w);
        tauri::async_runtime::spawn(async move {
            let _ = w.destroy();
        });
    }
}

#[tauri::command]
async fn mini_expand(app: AppHandle) {
    open_main_window(&app);
    mini_close(app);
}

// ---------------------------------------------------------------------------------------
// Window lifecycle: the WebViewWindow is destroyed on close/minimize and recreated on demand.
// ---------------------------------------------------------------------------------------

fn save_window_geometry(app: &AppHandle, w: &tauri::WebviewWindow) {
    // A fullscreen video must not become the size the window reopens at.
    if w.is_minimized().unwrap_or(false) || w.is_fullscreen().unwrap_or(false) {
        return;
    }
    if let (Ok(size), Ok(pos), Some(st)) = (w.inner_size(), w.outer_position(), app.try_state::<AppState>()) {
        let json = format!("{{\"w\":{},\"h\":{},\"x\":{},\"y\":{}}}", size.width, size.height, pos.x, pos.y);
        let _ = st.app.core.db.set_setting("ui.window", &json);
    }
}

fn saved_geometry(app: &AppHandle) -> Option<(u32, u32, i32, i32)> {
    let st = app.try_state::<AppState>()?;
    let v: serde_json::Value = serde_json::from_str(&st.app.core.db.get_setting("ui.window").ok()??).ok()?;
    Some((v["w"].as_u64()? as u32, v["h"].as_u64()? as u32, v["x"].as_i64()? as i32, v["y"].as_i64()? as i32))
}

/// Test builds only: MUSIC_TEST_WINDOW="x,y" opens windows there without taking focus, so tests can run on another monitor.
fn test_position() -> Option<(f64, f64)> {
    #[cfg(feature = "selftest")]
    return std::env::var("MUSIC_TEST_WINDOW").ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
    });
    #[cfg(not(feature = "selftest"))]
    None
}

/// Create the main window, or surface the existing one. Repeated tray clicks never make a second window.
pub fn open_main_window(app: &AppHandle) {
    mini_close(app.clone());
    if let Some(w) = app.get_webview_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // Tauri's own drop handler swallows HTML5 drag and drop on Windows, which queue and playlist reordering use.
    let mut b = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into())).title("Marlow").min_inner_size(300.0, 340.0).decorations(false).visible(false).disable_drag_drop_handler();
    b = match saved_geometry(app) {
        Some((w, h, x, y)) if w >= 300 && h >= 340 && x > -10_000 => b.inner_size(w as f64, h as f64).position(x as f64, y as f64),
        _ => b.inner_size(1100.0, 720.0).center(),
    };
    let placed = test_position();
    if let Some((x, y)) = placed {
        b = b.inner_size(1100.0, 720.0).position(x, y).focused(false);
    }
    #[cfg(feature = "selftest")]
    {
        b = b.on_page_load(|_, p| {
            if matches!(p.event(), tauri::webview::PageLoadEvent::Finished) {
                selftest::page_finished();
            }
        });
    }
    match b.build() {
        Ok(w) => {
            let h = app.clone();
            w.on_window_event(move |ev| match ev {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    destroy_main_window(&h);
                }
                WindowEvent::Resized(_) => {
                    if h.get_webview_window(MAIN).is_some_and(|w| w.is_minimized().unwrap_or(false)) {
                        destroy_main_window(&h);
                    }
                }
                _ => {}
            });
            let _ = w.show();
            if placed.is_none() {
                let _ = w.set_focus();
            }
        }
        Err(_) => {}
    }
}

/// Close/minimize to tray: persist window state, then destroy the WebViewWindow entirely.
pub(crate) fn destroy_main_window(app: &AppHandle) {
    let Some(w) = app.get_webview_window(MAIN) else { return };
    save_window_geometry(app, &w);
    // Deferred: destroying a window from inside its own event handler is not safe. Video resources go first: closing to the tray
    // or the mini-player is audio-only, so decoder, output and child window are released before the WebView is destroyed.
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(st) = app2.try_state::<AppState>() {
            st.video.close(&st, &app2).await;
        }
        let _ = w.destroy();
    });
}

pub(crate) fn exit_app(app: &AppHandle) {
    exit_app_inner(app, None);
}

/// Clean shutdown (queue persisted by the player), then launch the verified NSIS installer
/// (`/S` silent, `/UPDATE` update mode, `/R` relaunch the app afterwards) and exit.
/// If the installer cannot be started the app keeps running (playback engine already stopped).
pub(crate) fn exit_app_for_update(app: &AppHandle, installer: PathBuf) {
    exit_app_inner(app, Some(installer));
}

fn exit_app_inner(app: &AppHandle, installer: Option<PathBuf>) {
    let Some(st) = app.try_state::<AppState>() else {
        app.exit(0);
        return;
    };
    if st.exiting.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let (app, player) = (app.clone(), st.player.clone());
    tauri::async_runtime::spawn(async move {
        // Stops playback, persists the session, releases libmpv (and any recording file).
        if let Some(st) = app.try_state::<AppState>() {
            st.video.close(&st, &app).await;
        }
        player.shutdown().await;
        if let Some(st) = app.try_state::<AppState>() {
            st.discord.shutdown();
        }
        #[cfg(windows)]
        if let Some(st) = app.try_state::<AppState>() {
            if let Some(s) = st.smtc.lock().unwrap().take() {
                s.shutdown();
            }
        }
        if let Some(path) = installer {
            if launch_installer(&path).is_err() {
                if let Some(st) = app.try_state::<AppState>() {
                    st.exiting.store(false, std::sync::atomic::Ordering::SeqCst);
                }
                app.state::<update_cmds::Updater>().mark_install_failed(&app);
                return;
            }
        }
        app.exit(0);
    });
}

#[cfg(windows)]
fn launch_installer(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    std::process::Command::new(path).args(["/S", "/UPDATE", "/R"]).creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn().map(|_| ())
}

#[cfg(not(windows))]
fn launch_installer(_: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("Windows only"))
}

// ---------------------------------------------------------------------------------------
// OS integration forwarding: everything derives from the controller's real playback state.
// ---------------------------------------------------------------------------------------

#[cfg(windows)]
fn smtc_status(s: Status) -> smtc::SmtcStatus {
    match s {
        Status::Playing => smtc::SmtcStatus::Playing,
        Status::Paused => smtc::SmtcStatus::Paused,
        Status::Idle | Status::Ended | Status::Stopped | Status::Failed => smtc::SmtcStatus::Stopped,
        Status::Resolving | Status::Loading | Status::Buffering | Status::Seeking | Status::Recovering => smtc::SmtcStatus::Changing,
    }
}

fn spawn_forwarder(app: AppHandle, player: PlayerHandle, discord: discord::DiscordHandle) {
    tauri::async_runtime::spawn(async move {
        let mut rx = player.state.clone();
        let mut last_emit = Instant::now() - Duration::from_secs(10);
        let mut last_sig = String::new();
        let (mut last_entry, mut last_status, mut last_tl) = (None::<u64>, None::<Status>, Instant::now() - Duration::from_secs(60));
        let mut seq = 0u64;
        while rx.changed().await.is_ok() {
            let st = rx.borrow_and_update().clone();

            // Discord reads the same libmpv-derived state and keeps working with no window (tray).
            // Dedupe/coalescing happens inside the presence machine; this is just a channel send.
            seq += 1;
            discord.state(seq, discord::input_from_state(seq, &st));

            #[cfg(windows)]
            if let Some(state) = app.try_state::<AppState>() {
                if let Some(s) = state.smtc.lock().unwrap().clone() {
                    if st.entry_id != last_entry {
                        match &st.track {
                            Some(t) => s.set_track(&t.title, &t.artist_name, t.album_title.as_deref().unwrap_or(""), t.cover_url.as_deref()),
                            None => s.clear(),
                        }
                        last_entry = st.entry_id;
                        last_tl = Instant::now() - Duration::from_secs(60);
                    }
                    if Some(st.status) != last_status {
                        s.set_status(smtc_status(st.status));
                        last_status = Some(st.status);
                        last_tl = Instant::now() - Duration::from_secs(60);
                    }
                    if st.track.is_some() && last_tl.elapsed() >= Duration::from_secs(5) {
                        s.set_timeline(st.position_ms, st.duration_ms.unwrap_or(0));
                        last_tl = Instant::now();
                    }
                }
            }

            // Frontend: nothing is serialised while no window exists (tray mode). Position-only
            // changes are coalesced to 1/s; the UI interpolates between them.
            let has_main = app.get_webview_window(MAIN).is_some();
            let has_mini = app.get_webview_window(MINI).is_some();
            if has_main || has_mini {
                let sig = format!("{:?}|{:?}|{}|{}|{}|{}|{}|{}|{:?}", st.status, st.entry_id, st.volume, st.shuffle, st.repeat, st.queue_rev, st.cache, st.duration_ms.unwrap_or(0), st.error);
                if sig != last_sig || last_emit.elapsed() >= Duration::from_secs(1) {
                    last_sig = sig;
                    last_emit = Instant::now();
                    if has_main { let _ = app.emit_to(MAIN, "player-state", &*st); }
                    if has_mini { let _ = app.emit_to(MINI, "player-state", &*st); }
                }
            }
        }
    });
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Marlow", true, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Play / Pause", true, None::<&str>)?;
    let next = MenuItem::with_id(app, "next", "Next", true, None::<&str>)?;
    let prev = MenuItem::with_id(app, "prev", "Previous", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "Exit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &toggle, &next, &prev, &PredefinedMenuItem::separator(app)?, &exit])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png"))?;
    TrayIconBuilder::with_id("tray")
        .icon(icon)
        .tooltip("Marlow")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| {
            let player = app.state::<AppState>().player.clone();
            match ev.id().as_ref() {
                "open" => open_main_window(app),
                "toggle" => player.send(Cmd::Toggle),
                "next" => player.send(Cmd::Next),
                "prev" => player.send(Cmd::Previous),
                "exit" => exit_app(app),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                open_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn data_dir(app: &AppHandle) -> PathBuf {
    std::env::var_os("MUSIC_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| app.path().app_local_data_dir().expect("app data dir"))
}

/// A YouTube link or custom-URI launch argument (spec 17). Validation happens in `links::parse`.
fn link_arg(args: &[String]) -> Option<String> {
    args.iter().skip(1).find(|a| a.starts_with(&format!("{}://", links::SCHEME)) || a.starts_with("https://")).cloned()
}

/// Hand a link to the frontend: queued for a window that does not exist yet, emitted to one that does.
fn deliver_link(app: &AppHandle, link: String) {
    if let Some(st) = app.try_state::<AppState>() {
        *st.pending_link.lock().unwrap() = Some(link.clone());
    }
    let _ = app.emit_to(MAIN, "open-link", link);
}

/// Per-user custom URI protocol (HKCU only; never touches browser defaults or https associations).
/// Only a normal (release, default-profile) run may claim the link handler. Debug builds and any run with an
/// overridden data folder (`MUSIC_DATA_DIR`: preview, tests, isolated profiles) must never repoint the installed app's handler.
fn may_register_protocol(data_dir_overridden: bool, debug_build: bool) -> bool {
    !data_dir_overridden && !debug_build
}

#[cfg(windows)]
fn register_protocol() {
    use std::os::windows::process::CommandExt;
    if !may_register_protocol(std::env::var_os("MUSIC_DATA_DIR").is_some(), cfg!(debug_assertions)) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let key = format!(r"HKCU\Software\Classes\{}", links::SCHEME);
    let cmd = format!("\"{}\" \"%1\"", exe.display());
    let reg = |args: &[&str]| {
        let _ = std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
    };
    // Only (re)write when the stored command differs, so normal launches do no registry work.
    let current = std::process::Command::new("reg")
        .args(["query", &format!(r"{key}\shell\open\command"), "/ve"])
        .creation_flags(0x0800_0000)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if current.contains(&cmd) {
        return;
    }
    reg(&["add", &key, "/ve", "/d", "URL:YouTube Music Client", "/f"]);
    reg(&["add", &key, "/v", "URL Protocol", "/d", "", "/f"]);
    reg(&["add", &format!(r"{key}\shell\open\command"), "/ve", "/d", &cmd, "/f"]);
}

pub fn run() {
    let mut builder = tauri::Builder::default().register_asynchronous_uri_scheme_protocol("cover", |_, req, answer| {
        let uri = req.uri().to_string();
        tauri::async_runtime::spawn_blocking(move || answer.respond(local_files::serve(&uri)));
    });
    // A test build with its own data folder runs beside the installed app instead of handing over to it.
    if !(cfg!(feature = "selftest") && std::env::var_os("MUSIC_DATA_DIR").is_some()) {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(l) = link_arg(&args) {
                deliver_link(app, l);
            }
            open_main_window(app)
        }));
    }
    let builder = builder
        .invoke_handler(tauri::generate_handler![
            player_state,
            player_queue,
            play_tracks,
            play_single,
            transport,
            seek,
            set_volume,
            set_shuffle,
            set_repeat,
            queue_select,
            queue_remove,
            queue_play_next,
            queue_add,
            queue_clear,
            queue_clear_upcoming,
            library_liked,
            library_playlists,
            library_playlist,
            library_history,
            auth_state,
            import_cookies,
            signin::sign_in_google,
            sign_out,
            account_channels,
            account_choose,
            cache_info,
            set_cache_cap_mb,
            clear_cache,
            ui_state_get,
            ui_state_set,
            commands::search_local,
            commands::search_remote,
            commands::search_suggest,
            commands::search_commit,
            commands::search_history,
            commands::home_recommendations,
            commands::home_feed,
            books::books_status, books::books_sign_in, books::books_sign_out, books::books_refresh, books::books_all, books::book_view, books::book_play, books::book_go, books::back_to_music, books::book_speed, books::book_set_speed,
            books::book_sleep, books::book_sleeping, books::book_finished, books::book_download, books::book_remove,
            local_files::local_status,
            local_files::local_scan,
            local_files::local_add_folder,
            local_files::local_remove_folder,
            local_files::local_suggestion,
            local_files::local_albums,
            local_files::local_artists,
            local_files::local_tracks,
            local_files::local_liked,
            local_files::local_folder,
            local_files::local_below,
            local_files::local_search,
            local_files::local_lists,
            local_files::local_list_create,
            local_files::local_reveal,
            commands::video_colors,
            commands::track_lyrics,
            commands::track_lyrics_timed,
            commands::video_probe,
            commands::prepare_track,
            commands::video_open,
            commands::video_quality,
            commands::video_rect,
            commands::video_close,
            commands::video_status,
            mini_open,
            mini_close,
            mini_expand,
            commands::audio_fx_get,
            commands::audio_fx_set,
            commands::audio_devices,
            commands::mood_list,
            commands::mood_page,
            commands::saved_artists_list,
            commands::artist_is_saved,
            commands::artist_set_saved,
            commands::playlist_description,
            commands::playlist_prepare,
            commands::search_history_remove,
            commands::search_history_clear,
            commands::library_albums,
            commands::liked_ids,
            commands::set_liked,
            commands::set_album_saved,
            commands::album_view,
            commands::track_meta,
            commands::artist_view,
            commands::playlist_create,
            commands::playlist_rename,
            commands::playlist_delete,
            commands::playlist_add,
            commands::playlist_remove,
            commands::playlist_move,
            commands::queue_move,
            commands::home_recent,
            commands::settings_get,
            commands::settings_set,
            commands::stats_query,
            commands::stats_clear,
            commands::stats_export,
            commands::on_repeat_tracks,
            commands::discord_status,
            commands::link_parse,
            commands::link_public,
            commands::take_pending_link,
            art_palette,
            update_cmds::update_state,
            update_cmds::update_check,
            update_cmds::update_download,
            update_cmds::update_cancel,
            update_cmds::update_install,
            update_cmds::update_token_set,
            update_cmds::update_token_clear,
            update_cmds::update_settings_get,
            update_cmds::update_settings_set
        ])
        .setup(|app| {
            signin::sweep_stale();
            let handle = app.handle().clone();
            let dir = data_dir(&handle);
            std::fs::create_dir_all(&dir)?;
            let cipher: Box<dyn music_core::secure::BlobCipher> = Box::new(music_core::secure::DpapiCipher);
            let core_app = Arc::new(tauri::async_runtime::block_on(async { open_app(&dir, cipher) })?);
            let ready = Arc::new(ready::Ready::new(core_app.resolver.clone(), Arc::new(feed::Feeds::new(tauri::async_runtime::handle().inner().clone()))));
            core_app.resolver.source().set_link_solver(Arc::new(player_js::PlayerJs::new(dir.join("player-js"))));
            let cap = core_app.core.db.get_setting("cache_cap_bytes").ok().flatten().and_then(|s| s.parse().ok()).unwrap_or(cache::DEFAULT_CAP_BYTES);
            let cache = Arc::new(AudioCache::open(&dir.join("audio-cache"), cap)?);
            let local = local_files::open(&dir)?;
            let books = {
                let _g = tauri::async_runtime::handle().inner().enter();
                books::open(&dir)?
            };
            let sess_app = core_app.clone();
            let player = controller::spawn(
                Deps {
                    db: core_app.core.db.clone(),
                    resolver: core_app.resolver.clone(),
                    ready: ready.clone(),
                    cache: cache.clone(),
                    session: Arc::new(move || session_of(&sess_app)),
                    preset: commands::quality_preset(&core_app),
                    local: local.clone(),
                    books: books.clone(),
                    similar: {
                        let (app, local) = (core_app.clone(), local.clone());
                        Arc::new(move |id| {
                            // Own files are followed by own files.
                            if music_core::local::is_local(&id) {
                                let v = local.similar(&id, 25);
                                return Box::pin(async move { Some(v) });
                            }
                            let app = app.clone();
                            Box::pin(async move { app.core.radio(&id).await.ok() })
                        })
                    },
                },
                tauri::async_runtime::handle().inner(),
            )?;

            #[cfg(windows)]
            let smtc_handle = {
                let p = player.clone();
                match smtc::Smtc::start(move |c| {
                    p.send(match c {
                        smtc::SmtcCommand::Play => Cmd::Play,
                        smtc::SmtcCommand::Pause => Cmd::Pause,
                        smtc::SmtcCommand::Stop => Cmd::Stop,
                        smtc::SmtcCommand::Next => Cmd::Next,
                        smtc::SmtcCommand::Previous => Cmd::Previous,
                        smtc::SmtcCommand::SeekMs(ms) => Cmd::SeekMs(ms),
                    })
                }) {
                    Ok(s) => Some(Arc::new(s)),
                    Err(_) => None,
                }
            };
            let (app_id, rpc_on) = {
                let get = |k: &str| core_app.core.db.get_setting(k).ok().flatten();
                (
                    discord::app_id(get("discord.app_id")),
                    get("discord.enabled").as_deref() != Some("0"),
                )
            };
            let status_app = handle.clone();
            let discord_handle = discord::spawn(app_id, rpc_on, move |s| {
                let _ = status_app.emit_to(MAIN, "discord-status", s.label());
            });
            let launch_link = link_arg(&std::env::args().collect::<Vec<_>>());
            #[cfg(windows)]
            std::thread::spawn(register_protocol);
            app.manage(palette::PaletteCache::default());
            let updater = update_cmds::Updater::new(&dir);
            update::clean_updates_dir(updater.updates_dir());
            app.manage(updater);
            app.manage(AppState {
                books: books.clone(),
                local: local.clone(),
                app: core_app.clone(),
                player: player.clone(),
                ready: ready.clone(),
                matches: Default::default(),
                cache,
                discord: discord_handle.clone(),
                tickets: Mutex::new(HashMap::new()),
                pending_link: Mutex::new(launch_link),
                video: Arc::new(video_mgr::VideoManager::default()),
                #[cfg(windows)]
                smtc: Mutex::new(smtc_handle),
                exiting: std::sync::atomic::AtomicBool::new(false),
            });
            build_tray(&handle)?;
            let scan = handle.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                local_files::scan(&scan);
                books::keep_in_step(scan.clone(), books.clone());
            });
            tauri::async_runtime::spawn(update_cmds::daily_check(handle.clone()));
            let warm = player.clone();
            spawn_forwarder(handle.clone(), player, discord_handle);
            // Event-driven startup validation only (no polling): resolves the stored session.
            let a = core_app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = a.auth.validate().await;
                // Have the current song's link, and what it takes to get links, ready before the first click.
                warm.send(Cmd::Prepare(None));
            });
            #[cfg(feature = "selftest")]
            if let Ok(name) = std::env::var("MUSIC_SELFTEST") {
                selftest::spawn(handle.clone(), name, dir.clone());
            }
            if !std::env::args().any(|a| a == "--tray") {
                open_main_window(&handle);
            }
            Ok(())
        });

    let app = builder.build(tauri::generate_context!()).expect("failed to build app");
    app.run(|h, ev| {
        // Destroying the last window must not end the process; only an explicit Exit does.
        match ev {
            RunEvent::ExitRequested { api, code, .. } if code.is_none() => api.prevent_exit(),
            RunEvent::Exit => signin::shutdown(h),
            _ => {}
        }
    });
}

#[cfg(test)]
mod acl_tests {
    /// The capability file must grant exactly the commands `generate_handler!` registers,
    /// and `build.rs` must declare the same set in its app manifest.
    #[test]
    fn capability_matches_registered_commands() {
        let lib = include_str!("lib.rs");
        let blk = &lib[lib.find("generate_handler![").unwrap()..];
        let blk = &blk[blk.find('[').unwrap() + 1..blk.find(']').unwrap()];
        let mut names: Vec<String> = blk.split(',').map(|x| x.trim().rsplit("::").next().unwrap().to_string()).filter(|x| !x.is_empty()).collect();
        names.sort();
        let cap: serde_json::Value = serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let mut granted: Vec<String> = cap["permissions"].as_array().unwrap().iter()
            .filter_map(|p| p.as_str()?.strip_prefix("allow-").map(|n| n.replace('-', "_"))).collect();
        granted.sort();
        assert_eq!(names, granted);
        let build = include_str!("../build.rs");
        for n in &names {
            assert!(build.contains(&format!("\"{n}\"")), "build.rs manifest misses {n}");
        }
    }
}

#[cfg(test)]
mod protocol_guard_tests {
    use super::may_register_protocol;

    #[test]
    fn only_a_default_profile_release_run_registers_the_link_handler() {
        assert!(may_register_protocol(false, false));
        assert!(!may_register_protocol(true, false), "isolated/preview profile must not repoint the handler");
        assert!(!may_register_protocol(false, true), "debug builds must not repoint the handler");
        assert!(!may_register_protocol(true, true));
    }
}
