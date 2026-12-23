//! In-app "Sign in with Google" (spec 6.1/6.7 addendum, docs/decisions.md 2026-12-10).
//!
//! A dedicated ephemeral WebView2 window (InPrivate + a throwaway `data_directory`) shows Google's own
//! sign-in page; this app never sees the password. Once `music.youtube.com` holds a complete session the
//! cookies are read from the WebView2 cookie manager, handed straight to the core's DPAPI store, the
//! window is destroyed and its temporary folder wiped. The window has no IPC capability (the ACL
//! capability file only names `main`), and navigation is restricted to Google/YouTube hosts.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub const LOGIN: &str = "login";
const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?continue=https://music.youtube.com";
const MUSIC_URL: &str = "https://music.youtube.com";
const MUSIC_HOST: &str = "music.youtube.com";
const DIR_PREFIX: &str = "music-login-";
const TRUSTED: [&str; 4] = ["google.com", "youtube.com", "gstatic.com", "googleusercontent.com"];
const POLL: Duration = Duration::from_millis(1500);
const TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// The one live login data folder (there is at most one login window).
static LOGIN_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Navigation allowlist: https on a trusted domain or a subdomain of one (plus `about:blank`).
pub fn host_allowed(u: &url::Url) -> bool {
    if u.scheme() == "about" {
        return u.as_str() == "about:blank";
    }
    if u.scheme() != "https" || u.port().is_some() || !u.username().is_empty() {
        return false;
    }
    let Some(h) = u.host_str() else { return false };
    TRUSTED.iter().any(|d| h == *d || h.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}

/// A usable session needs `SAPISID` plus `__Secure-3PAPISID` or `SID`, all non-empty.
pub fn session_complete(pairs: &[(String, String)]) -> bool {
    let has = |n: &str| pairs.iter().any(|(k, v)| k == n && !v.is_empty());
    has("SAPISID") && (has("__Secure-3PAPISID") || has("SID"))
}

pub fn cookie_header(pairs: &[(String, String)]) -> String {
    pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

/// Delete the folder, retrying while WebView2 still holds files (its processes exit after the window).
fn wipe(dir: PathBuf) {
    std::thread::spawn(move || {
        for _ in 0..60 {
            if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let mut g = LOGIN_DIR.lock().unwrap();
        if g.as_deref() == Some(dir.as_path()) && !dir.exists() {
            *g = None;
        }
    });
}

/// Remove login folders left by a crash or forced kill. Call once at startup, before any window.
pub fn sweep_stale() {
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().starts_with(DIR_PREFIX) && e.path().is_dir() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Explicit exit: close the login window if any and wipe its folder (best effort; `sweep_stale` finishes).
pub fn shutdown(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LOGIN) {
        let _ = w.destroy();
    }
    if let Some(d) = LOGIN_DIR.lock().unwrap().clone() {
        wipe_blocking(&d);
    }
}

fn wipe_blocking(dir: &Path) {
    for _ in 0..10 {
        if !dir.exists() || std::fs::remove_dir_all(dir).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn read_session(w: &tauri::WebviewWindow) -> Option<Vec<(String, String)>> {
    if w.url().ok()?.host_str() != Some(MUSIC_HOST) {
        return None;
    }
    let cookies = w.cookies_for_url(MUSIC_URL.parse().ok()?).ok()?;
    let pairs: Vec<(String, String)> = cookies.iter().map(|c| (c.name().to_string(), c.value().to_string())).collect();
    session_complete(&pairs).then_some(pairs)
}

fn watch(app: AppHandle) {
    std::thread::spawn(move || {
        let start = Instant::now();
        loop {
            std::thread::sleep(POLL);
            let Some(w) = app.get_webview_window(LOGIN) else {
                let _ = app.emit("signin-result", serde_json::json!({ "ok": false, "error": "Sign-in window closed" }));
                return;
            };
            if start.elapsed() > TIMEOUT {
                let _ = w.destroy();
                continue;
            }
            let Some(pairs) = read_session(&w) else { continue };
            let header = cookie_header(&pairs);
            drop(pairs);
            let st = app.state::<crate::AppState>();
            let r = tauri::async_runtime::block_on(st.app.auth.import_cookie_header(header));
            let _ = w.destroy();
            let payload = match r {
                Ok(s) => serde_json::json!({ "ok": true, "state": crate::auth_label(s) }),
                Err(e) => serde_json::json!({ "ok": false, "error": crate::err(e) }),
            };
            let _ = app.emit("signin-result", payload);
            return;
        }
    });
}

/// Open (or focus) the ephemeral Google login window. Result arrives as the `signin-result` event.
#[tauri::command]
pub async fn sign_in_google(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window(LOGIN) {
        let _ = w.set_focus();
        return Ok(());
    }
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{DIR_PREFIX}{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(crate::err)?;
    *LOGIN_DIR.lock().unwrap() = Some(dir.clone());
    let built = WebviewWindowBuilder::new(&app, LOGIN, WebviewUrl::External(LOGIN_URL.parse().map_err(crate::err)?))
        .title("Sign in with Google")
        .inner_size(520.0, 720.0)
        .data_directory(dir.clone())
        .incognito(true)
        .on_navigation(host_allowed)
        .build();
    match built {
        Ok(w) => {
            let d = dir.clone();
            w.on_window_event(move |ev| {
                if matches!(ev, WindowEvent::Destroyed) {
                    wipe(d.clone());
                }
            });
            watch(app.clone());
            Ok(())
        }
        Err(e) => {
            wipe(dir);
            Err(crate::err(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn u(s: &str) -> url::Url {
        s.parse().unwrap()
    }
    fn p(names: &[&str]) -> Vec<(String, String)> {
        names.iter().map(|n| (n.to_string(), "v".into())).collect()
    }

    #[test]
    fn navigation_allowlist() {
        for ok in ["https://accounts.google.com/ServiceLogin", "https://music.youtube.com/", "https://www.gstatic.com/x", "https://lh3.googleusercontent.com/a", "https://consent.youtube.com/m", "about:blank"] {
            assert!(host_allowed(&u(ok)), "{ok}");
        }
        for bad in ["http://accounts.google.com/", "https://evilgoogle.com/", "https://google.com.evil.io/", "https://accounts.google.com:8443/", "https://u@accounts.google.com/", "file:///c:/x", "about:srcdoc", "javascript:alert(1)", "https://example.com/"] {
            assert!(!host_allowed(&u(bad)), "{bad}");
        }
    }

    #[test]
    fn session_rule() {
        assert!(session_complete(&p(&["SAPISID", "__Secure-3PAPISID"])));
        assert!(session_complete(&p(&["SAPISID", "SID", "HSID"])));
        assert!(!session_complete(&p(&["SAPISID"])));
        assert!(!session_complete(&p(&["SID", "__Secure-3PAPISID"])));
        assert!(!session_complete(&[("SAPISID".into(), String::new()), ("SID".into(), "v".into())]));
    }

    #[test]
    fn header_format() {
        assert_eq!(cookie_header(&[("a".into(), "1".into()), ("b".into(), "2".into())]), "a=1; b=2");
    }
}
