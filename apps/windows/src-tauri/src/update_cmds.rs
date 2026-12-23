//! Tauri glue for the update subsystem (UPDATES_SPEC.md sections 3-8). All network access happens
//! here in Rust through reqwest; the WebView only calls the commands below and listens to the
//! `update-state` event. The access token never leaves this module in plain form: it is stored as a
//! DPAPI blob, read per request, and the UI only learns whether one exists.

use crate::update::{self, *};
use crate::AppState;
use music_core::secure::{CredentialStore, DpapiCipher, EncryptedFileStore};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State as TState};

pub const DEFAULT_REPO: &str = "quietcassette/music-client";
const KEY_REPO: &str = "update.repo";
const KEY_ON_LAUNCH: &str = "update.check_on_launch";
const KEY_LAST_CHECK: &str = "update.last_check";
const LAUNCH_DELAY: Duration = Duration::from_secs(10);
const CHECK_EVERY_SECS: u64 = 24 * 60 * 60;
/// How often to look at the clock. The request itself goes out once a day.
const LOOK_EVERY: Duration = Duration::from_secs(30 * 60);

fn local_version() -> Version {
    parse_version(env!("CARGO_PKG_VERSION")).expect("crate version is strict semver")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---- reqwest transport -----------------------------------------------------------------

pub struct ReqwestTransport(reqwest::Client);

impl Default for ReqwestTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl ReqwestTransport {
    pub fn new() -> Self {
        let c = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none()) // redirects are followed (and checked) in update.rs
            .connect_timeout(Duration::from_secs(10))
            .user_agent(format!("music-windows/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        Self(c)
    }
}

impl Transport for ReqwestTransport {
    async fn fetch(&self, req: &Req, sink: &mut (dyn FnMut(&[u8]) -> bool + Send)) -> Result<Head, NetError> {
        let mut rb = self.0.get(&req.url).header(reqwest::header::ACCEPT, req.accept);
        if url::Url::parse(&req.url).ok().and_then(|u| u.host_str().map(|h| h == API_HOST)).unwrap_or(false) {
            rb = rb.header("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(b) = &req.bearer {
            rb = rb.bearer_auth(b);
        }
        let mut resp = tokio::time::timeout(Duration::from_secs(10), rb.send()).await.map_err(|_| NetError::Network)?.map_err(|_| NetError::Network)?;
        let hdr = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
        let head = Head { status: resp.status().as_u16(), location: hdr("location"), rate_remaining: hdr("x-ratelimit-remaining") };
        if resp.status().is_success() {
            loop {
                match tokio::time::timeout(Duration::from_secs(30), resp.chunk()).await {
                    Ok(Ok(Some(c))) => {
                        if !sink(&c) {
                            return Err(NetError::Aborted);
                        }
                    }
                    Ok(Ok(None)) => break,
                    _ => return Err(NetError::Network),
                }
            }
        }
        Ok(head)
    }
}

// ---- state holder ----------------------------------------------------------------------

struct Inner {
    state: State,
    release: Option<ReleaseInfo>,
    ready: Option<(PathBuf, String)>,
    busy: bool,
    /// The found release was read with the token, so its files need it as well.
    with_token: bool,
}

pub struct Updater {
    inner: Mutex<Inner>,
    cancel: Arc<AtomicBool>,
    store: EncryptedFileStore,
    dir: PathBuf,
    http: ReqwestTransport,
}

impl Updater {
    pub fn new(data_dir: &std::path::Path) -> Self {
        Self {
            inner: Mutex::new(Inner { state: State::Idle, release: None, ready: None, busy: false, with_token: false }),
            cancel: Arc::new(AtomicBool::new(false)),
            store: EncryptedFileStore::new(data_dir.join("update-token.bin"), Box::new(DpapiCipher)),
            dir: data_dir.join("updates"),
            http: ReqwestTransport::new(),
        }
    }

    pub fn updates_dir(&self) -> &std::path::Path {
        &self.dir
    }

    fn state(&self) -> State {
        self.inner.lock().unwrap().state.clone()
    }

    fn set(&self, app: &AppHandle, s: State) {
        self.inner.lock().unwrap().state = s.clone();
        let _ = app.emit_to(crate::MAIN, "update-state", &s);
    }

    fn token(&self) -> Option<String> {
        self.store.load().ok().flatten().and_then(|b| String::from_utf8(b).ok()).filter(|t| !t.is_empty())
    }

    pub fn mark_install_failed(&self, app: &AppHandle) {
        self.set(app, State::Failed { stage: Stage::Install, class: Class::Install });
    }
}

fn available_state(i: &ReleaseInfo) -> State {
    State::Available { version: i.version.clone(), notes: i.notes.clone(), size: i.size, published_at: i.published_at.clone() }
}

fn db_get(st: &AppState, k: &str) -> Option<String> {
    st.app.core.db.get_setting(k).ok().flatten()
}

fn repo_of(st: &AppState) -> String {
    db_get(st, KEY_REPO).filter(|r| valid_repo(r)).unwrap_or_else(|| DEFAULT_REPO.to_string())
}

// ---- operations ------------------------------------------------------------------------

/// Starts a check unless one is running or a download/verified installer is in flight. `quiet`: the app's own daily check, which shows
/// itself only when it finds something and is tried again soon after a failure.
pub async fn run_check(app: AppHandle, quiet: bool) {
    let up = app.state::<Updater>();
    let st = app.state::<AppState>();
    let before = {
        let mut i = up.inner.lock().unwrap();
        if i.busy || matches!(i.state, State::Downloading { .. } | State::Verifying | State::Ready { .. }) {
            return;
        }
        i.busy = true;
        i.state.clone()
    };
    if !quiet {
        up.set(&app, State::Checking);
    }
    let (repo, token) = (repo_of(&st), up.token());
    let (res, with_token) = update::check_any(&up.http, &repo, token.as_deref(), local_version()).await;
    drop(token);
    if !quiet || res.is_ok() {
        let _ = st.app.core.db.set_setting(KEY_LAST_CHECK, &now_secs().to_string());
    }
    let next = match res {
        Ok(CheckResult::Available(info)) => {
            let s = available_state(&info);
            let mut i = up.inner.lock().unwrap();
            i.release = Some(info);
            i.with_token = with_token;
            s
        }
        Ok(CheckResult::UpToDate) => State::UpToDate { checked_at: now_secs() },
        Err(_) if quiet => before,
        Err(f) => State::Failed { stage: f.stage, class: f.class },
    };
    up.inner.lock().unwrap().busy = false;
    up.set(&app, next);
}

async fn run_download(app: AppHandle) {
    let up = app.state::<Updater>();
    let info = {
        let mut i = up.inner.lock().unwrap();
        match (&i.state, i.release.clone()) {
            (State::Available { .. }, Some(r)) if !i.busy => {
                i.busy = true;
                r
            }
            _ => return,
        }
    };
    up.cancel.store(false, Ordering::SeqCst);
    up.set(&app, State::Downloading { received: 0, total: info.size });
    let token = up.token().filter(|_| up.inner.lock().unwrap().with_token);
    let (a1, a2) = (app.clone(), app.clone());
    let res = {
        let u = &*up;
        update::download(
            &u.http,
            &info,
            token.as_deref(),
            &u.dir,
            &u.cancel,
            &mut |received, total| u.set(&a1, State::Downloading { received, total }),
            &mut || u.set(&a2, State::Verifying),
        )
        .await
    };
    drop(token);
    let next = match res {
        Ok(Downloaded::Ready { path, sha256 }) => {
            let s = State::Ready { path: path.to_string_lossy().to_string() };
            up.inner.lock().unwrap().ready = Some((path, sha256));
            s
        }
        Ok(Downloaded::Cancelled) => available_state(&info),
        Err(f) => State::Failed { stage: f.stage, class: f.class },
    };
    up.inner.lock().unwrap().busy = false;
    up.set(&app, next);
}

/// The daily check: on unless switched off, first 10 s after the start, then once a day while the app runs, also from the tray. It only
/// asks for the latest release; downloading and installing stay clicks.
pub async fn daily_check(app: AppHandle) {
    tokio::time::sleep(LAUNCH_DELAY).await;
    loop {
        let due = {
            let st = app.state::<AppState>();
            let last = db_get(&st, KEY_LAST_CHECK).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            auto_check(&st) && now_secs().saturating_sub(last) >= CHECK_EVERY_SECS
        };
        if due {
            run_check(app.clone(), true).await;
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

fn auto_check(st: &AppState) -> bool {
    db_get(st, KEY_ON_LAUNCH).as_deref() != Some("0")
}

// ---- commands --------------------------------------------------------------------------

#[tauri::command]
pub fn update_state(up: TState<'_, Updater>) -> State {
    up.state()
}

#[tauri::command]
pub fn update_check(app: AppHandle) {
    tauri::async_runtime::spawn(run_check(app, false));
}

#[tauri::command]
pub fn update_download(app: AppHandle) {
    tauri::async_runtime::spawn(run_download(app));
}

#[tauri::command]
pub fn update_cancel(up: TState<'_, Updater>) {
    if matches!(up.state(), State::Downloading { .. }) {
        up.cancel.store(true, Ordering::SeqCst);
    }
}

/// Second explicit click: re-verify the staged file, then shut down cleanly and hand over to the installer.
#[tauri::command]
pub async fn update_install(app: AppHandle, up: TState<'_, Updater>) -> Result<(), String> {
    let (path, sha) = {
        let i = up.inner.lock().unwrap();
        match (&i.state, &i.ready) {
            (State::Ready { .. }, Some((p, h))) => (p.clone(), h.clone()),
            _ => return Err("No verified update is ready.".into()),
        }
    };
    let p = path.clone();
    let again = tokio::task::spawn_blocking(move || update::sha256_file(&p)).await.ok().and_then(|r| r.ok());
    if again.as_deref() != Some(sha.as_str()) {
        let _ = std::fs::remove_file(&path);
        up.set(&app, State::Failed { stage: Stage::Verify, class: Class::Hash });
        return Err("The downloaded installer changed on disk and was removed.".into());
    }
    crate::exit_app_for_update(&app, path);
    Ok(())
}

#[tauri::command]
pub fn update_token_set(up: TState<'_, Updater>, token: String) -> Result<(), String> {
    let t = token.trim();
    if t.is_empty() || t.len() > 512 || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("That does not look like an access token.".into());
    }
    up.store.save(t.as_bytes()).map_err(|_| "Could not store the token securely.".to_string())
}

#[tauri::command]
pub fn update_token_clear(up: TState<'_, Updater>) -> Result<(), String> {
    up.store.clear().map_err(|_| "Could not remove the stored token.".to_string())
}

#[derive(Serialize)]
pub struct UpdateSettings {
    version: &'static str,
    repo: String,
    check_on_launch: bool,
    has_token: bool,
    last_check: Option<u64>,
}

#[tauri::command]
pub fn update_settings_get(st: TState<'_, AppState>, up: TState<'_, Updater>) -> UpdateSettings {
    UpdateSettings {
        version: env!("CARGO_PKG_VERSION"),
        repo: repo_of(&st),
        check_on_launch: auto_check(&st),
        has_token: up.token().is_some(),
        last_check: db_get(&st, KEY_LAST_CHECK).and_then(|s| s.parse().ok()),
    }
}

#[tauri::command]
pub fn update_settings_set(st: TState<'_, AppState>, key: String, value: String) -> Result<(), String> {
    let db = &st.app.core.db;
    let e = |_| "Could not save the setting.".to_string();
    match key.as_str() {
        "repo" => {
            let v = value.trim();
            if v.is_empty() || v == DEFAULT_REPO {
                db.set_setting(KEY_REPO, "").map_err(e)
            } else if valid_repo(v) {
                db.set_setting(KEY_REPO, v).map_err(e)
            } else {
                Err("Use the form owner/repository.".into())
            }
        }
        "check_on_launch" => db.set_setting(KEY_ON_LAUNCH, if value == "1" { "1" } else { "0" }).map_err(e),
        _ => Err("Unknown setting.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real GitHub, no token: a public repository answers (its files have other names, so nothing is offered), a missing one says so.
    #[tokio::test]
    #[ignore = "live network"]
    async fn live_public_repository_answers_without_a_token() {
        let http = ReqwestTransport::new();
        let ask = |repo: &'static str| update::check_any(&http, repo, None, Version(0, 0, 1));
        assert_eq!(ask("SimoHypers/limusic").await.0.unwrap_err().class, Class::NoUsableUpdate);
        assert_eq!(ask("octocat/there-is-no-such-repository").await.0.unwrap_err().class, Class::NoRelease);
    }
}
