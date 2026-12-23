//! Update logic (UPDATES_SPEC.md): release check, bounded download, SHA-256 verification.
//! Pure of Tauri: all HTTP goes through the [`Transport`] trait so every flow is testable offline.
//! Secrets: the access token is only ever passed as `Option<&str>`; it is never logged, stored here,
//! or part of any `Debug` output ([`Req`] redacts it), and it is sent only to `api.github.com`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const API_HOST: &str = "api.github.com";
pub const MAX_CHECK_BODY: usize = 256 * 1024;
pub const MAX_HASH_BODY: usize = 1024;
pub const MAX_INSTALLER_BYTES: u64 = 200_000_000;
pub const MAX_NOTES_BYTES: usize = 4096;
const MAX_REDIRECTS: usize = 5;

// ---- state ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Check,
    Download,
    Verify,
    Install,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Network,
    Auth,
    RateLimited,
    NoUsableUpdate,
    /// Nothing is published at this address (or it is private).
    NoRelease,
    Size,
    Host,
    Hash,
    Disk,
    Install,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Fail {
    pub stage: Stage,
    pub class: Class,
}

fn fail(stage: Stage, class: Class) -> Fail {
    Fail { stage, class }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Idle,
    Checking,
    UpToDate { checked_at: u64 },
    Available { version: String, notes: String, size: u64, published_at: Option<String> },
    Downloading { received: u64, total: u64 },
    Verifying,
    Ready { path: String },
    Failed { stage: Stage, class: Class },
}

// ---- versions, hashes, hosts ------------------------------------------------------------

/// Strict `MAJOR.MINOR.PATCH` (no pre-release, no build metadata, no leading zeros).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

pub fn parse_version(s: &str) -> Option<Version> {
    let mut it = s.split('.');
    let mut part = || -> Option<u64> {
        let p = it.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        p.parse().ok()
    };
    let v = Version(part()?, part()?, part()?);
    it.next().is_none().then_some(v)
}

/// Release tags are `vMAJOR.MINOR.PATCH`.
pub fn parse_tag(tag: &str) -> Option<Version> {
    parse_version(tag.strip_prefix('v')?)
}

/// First whitespace-separated token must be 64 hex digits; an optional file name may follow.
pub fn parse_hash_file(text: &str) -> Option<String> {
    let tok = text.split_whitespace().next()?;
    (tok.len() == 64 && tok.bytes().all(|b| b.is_ascii_hexdigit())).then(|| tok.to_ascii_lowercase())
}

pub fn host_allowed(host: &str) -> bool {
    host == API_HOST
        || host == "github.com"
        || host.ends_with(".github.com")
        || host == "githubusercontent.com"
        || host.ends_with(".githubusercontent.com")
}

pub fn valid_repo(s: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.len() <= 100 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    matches!(s.split_once('/'), Some((o, r)) if ok(o) && ok(r) && !r.contains('/'))
}

/// Plain text only, at most 4 KB, control characters other than newline/tab removed.
pub fn clean_notes(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = if c == '\r' { continue } else { c };
        if c.is_control() && c != '\n' && c != '\t' {
            continue;
        }
        if out.len() + c.len_utf8() > MAX_NOTES_BYTES {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn installer_name(version: &str) -> String {
    format!("Marlow_{version}_x64-setup.exe")
}

// ---- transport --------------------------------------------------------------------------

#[derive(Clone)]
pub struct Req {
    pub url: String,
    pub accept: &'static str,
    pub bearer: Option<String>,
}

impl std::fmt::Debug for Req {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Signed asset URLs and the token never reach logs.
        let host = url::Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
        write!(f, "Req {{ host: {host:?}, accept: {:?}, bearer: {} }}", self.accept, if self.bearer.is_some() { "<redacted>" } else { "none" })
    }
}

#[derive(Debug, Clone, Default)]
pub struct Head {
    pub status: u16,
    pub location: Option<String>,
    pub rate_remaining: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NetError {
    Network,
    /// The sink returned `false`.
    Aborted,
}

pub trait Transport: Send + Sync {
    /// One request, no redirect following. The body of a 2xx response is streamed to `sink`
    /// (return `false` to abort); bodies of other statuses are not read.
    fn fetch(&self, req: &Req, sink: &mut (dyn FnMut(&[u8]) -> bool + Send)) -> impl Future<Output = Result<Head, NetError>> + Send;
}

enum Stop {
    Fail(Fail),
    Aborted,
}

/// Follows redirects manually: every hop is HTTPS and on the host allow-list, and the bearer token
/// is attached only while the hop host is exactly `api.github.com` (never to the signed CDN URL).
async fn follow<T: Transport>(
    t: &T,
    start: &str,
    accept: &'static str,
    token: Option<&str>,
    stage: Stage,
    sink: &mut (dyn FnMut(&[u8]) -> bool + Send),
) -> Result<Head, Stop> {
    let mut url = start.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let u = url::Url::parse(&url).map_err(|_| Stop::Fail(fail(stage, Class::Host)))?;
        if u.scheme() != "https" || !u.host_str().is_some_and(host_allowed) {
            return Err(Stop::Fail(fail(stage, Class::Host)));
        }
        let bearer = if u.host_str() == Some(API_HOST) { token.map(str::to_string) } else { None };
        let head = match t.fetch(&Req { url: url.clone(), accept, bearer }, sink).await {
            Ok(h) => h,
            Err(NetError::Aborted) => return Err(Stop::Aborted),
            Err(NetError::Network) => return Err(Stop::Fail(fail(stage, Class::Network))),
        };
        if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            let loc = head.location.as_deref().ok_or(Stop::Fail(fail(stage, Class::Network)))?;
            url = u.join(loc).map_err(|_| Stop::Fail(fail(stage, Class::Host)))?.to_string();
            continue;
        }
        return Ok(head);
    }
    Err(Stop::Fail(fail(stage, Class::Host)))
}

fn classify(head: &Head, stage: Stage) -> Option<Fail> {
    match head.status {
        200..=299 => None,
        429 => Some(fail(stage, Class::RateLimited)),
        403 if head.rate_remaining.as_deref() == Some("0") => Some(fail(stage, Class::RateLimited)),
        401 | 403 | 404 => Some(fail(stage, Class::Auth)),
        _ => Some(fail(stage, Class::Network)),
    }
}

/// Whole body up to `cap` bytes; more than that is a `Size` failure.
async fn get_bounded<T: Transport>(t: &T, url: &str, accept: &'static str, token: Option<&str>, stage: Stage, cap: usize) -> Result<Vec<u8>, Fail> {
    let mut buf: Vec<u8> = Vec::new();
    let mut over = false;
    let head = {
        let mut sink = |chunk: &[u8]| {
            if buf.len() + chunk.len() > cap {
                over = true;
                return false;
            }
            buf.extend_from_slice(chunk);
            true
        };
        follow(t, url, accept, token, stage, &mut sink).await
    };
    match head {
        Ok(h) => match classify(&h, stage) {
            Some(f) => Err(f),
            None => Ok(buf),
        },
        Err(Stop::Aborted) if over => Err(fail(stage, Class::Size)),
        Err(Stop::Aborted) => Err(fail(stage, Class::Network)),
        Err(Stop::Fail(f)) => Err(f),
    }
}

// ---- check ------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetRef {
    pub api_url: String,
    pub public_url: String,
}

impl AssetRef {
    fn url(&self, token: Option<&str>) -> &str {
        if token.is_some() { &self.api_url } else { &self.public_url }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub size: u64,
    pub installer: AssetRef,
    pub hash: AssetRef,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CheckResult {
    Available(ReleaseInfo),
    UpToDate,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    url: Option<String>,
    browser_download_url: Option<String>,
    #[serde(default)]
    size: u64,
}

pub async fn check<T: Transport>(t: &T, repo: &str, token: Option<&str>, local: Version) -> Result<CheckResult, Fail> {
    if !valid_repo(repo) {
        return Err(fail(Stage::Check, Class::Host));
    }
    let url = format!("https://{API_HOST}/repos/{repo}/releases/latest");
    let body = get_bounded(t, &url, "application/vnd.github+json", token, Stage::Check, MAX_CHECK_BODY).await?;
    let none = fail(Stage::Check, Class::NoUsableUpdate);
    let rel: ApiRelease = serde_json::from_slice(&body).map_err(|_| fail(Stage::Check, Class::Network))?;
    if rel.draft || rel.prerelease {
        return Err(none);
    }
    let tag = rel.tag_name.ok_or(none)?;
    let remote = parse_tag(&tag).ok_or(none)?;
    if remote <= local {
        return Ok(CheckResult::UpToDate);
    }
    let version = tag[1..].to_string();
    let want = installer_name(&version);
    let find = |name: &str| rel.assets.iter().find(|a| a.name == name);
    let (inst, hash) = (find(&want).ok_or(none)?, find(&format!("{want}.sha256")).ok_or(none)?);
    let aref = |a: &ApiAsset| -> Result<AssetRef, Fail> {
        Ok(AssetRef { api_url: a.url.clone().ok_or(none)?, public_url: a.browser_download_url.clone().ok_or(none)? })
    };
    if inst.size == 0 || inst.size > MAX_INSTALLER_BYTES {
        return Err(fail(Stage::Check, Class::Size));
    }
    Ok(CheckResult::Available(ReleaseInfo {
        version,
        notes: clean_notes(rel.body.as_deref().unwrap_or("")),
        published_at: rel.published_at,
        size: inst.size,
        installer: aref(inst)?,
        hash: aref(hash)?,
    }))
}

/// [`check`], and once more without the token when GitHub refuses it: a public repository needs none, and an expired token must not
/// stand in the way. The flag says whether the token is of use for the download.
pub async fn check_any<T: Transport>(t: &T, repo: &str, token: Option<&str>, local: Version) -> (Result<CheckResult, Fail>, bool) {
    let refused = |r: &Result<CheckResult, Fail>| matches!(r, Err(f) if f.class == Class::Auth);
    if token.is_some() {
        let r = check(t, repo, token, local).await;
        if !refused(&r) {
            return (r, true);
        }
    }
    let r = check(t, repo, None, local).await;
    if refused(&r) {
        // With a token the token is what to look at, without one there is simply nothing there.
        return (Err(fail(Stage::Check, if token.is_some() { Class::Auth } else { Class::NoRelease })), false);
    }
    (r, false)
}

// ---- download + verify ------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
pub enum Downloaded {
    Ready { path: PathBuf, sha256: String },
    Cancelled,
}

/// Removes leftover `.part` files and older installers from our own updates folder.
pub fn clean_updates_dir(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if (n.starts_with("Marlow_") || n.starts_with("Music_")) && (n.ends_with("_x64-setup.exe") || n.ends_with("_x64-setup.exe.part")) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(h.finalize().as_slice()))
}

/// Fetches the published hash, streams the installer to `<dir>/<name>.part` (bounded by the
/// advertised size), verifies the finished file, then renames it. Every failure path deletes the partial.
pub async fn download<T: Transport>(
    t: &T,
    info: &ReleaseInfo,
    token: Option<&str>,
    dir: &Path,
    cancel: &AtomicBool,
    progress: &mut (dyn FnMut(u64, u64) + Send),
    verifying: &mut (dyn FnMut() + Send),
) -> Result<Downloaded, Fail> {
    let dl = |c| fail(Stage::Download, c);
    if info.size == 0 || info.size > MAX_INSTALLER_BYTES {
        return Err(dl(Class::Size));
    }
    let hash_bytes = get_bounded(t, info.hash.url(token), "application/octet-stream", token, Stage::Download, MAX_HASH_BODY).await?;
    let expected = parse_hash_file(&String::from_utf8_lossy(&hash_bytes)).ok_or(dl(Class::Hash))?;

    if std::fs::create_dir_all(dir).is_err() {
        return Err(dl(Class::Disk));
    }
    clean_updates_dir(dir);
    let name = installer_name(&info.version);
    let (part, done) = (dir.join(format!("{name}.part")), dir.join(&name));
    let mut file = std::fs::File::create(&part).map_err(|_| dl(Class::Disk))?;

    let (mut received, mut io_err, mut over, mut last) = (0u64, false, false, Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now));
    let size = info.size;
    let head = {
        use std::io::Write;
        let mut sink = |chunk: &[u8]| {
            if cancel.load(Ordering::SeqCst) {
                return false;
            }
            received += chunk.len() as u64;
            if received > size {
                over = true;
                return false;
            }
            if file.write_all(chunk).is_err() {
                io_err = true;
                return false;
            }
            if last.elapsed() >= Duration::from_millis(250) {
                last = Instant::now();
                progress(received, size);
            }
            true
        };
        follow(t, info.installer.url(token), "application/octet-stream", token, Stage::Download, &mut sink).await
    };
    drop(file);
    let discard = || {
        let _ = std::fs::remove_file(&part);
    };
    let head = match head {
        Ok(h) => h,
        Err(Stop::Aborted) => {
            discard();
            return if cancel.load(Ordering::SeqCst) {
                Ok(Downloaded::Cancelled)
            } else if io_err {
                Err(dl(Class::Disk))
            } else if over {
                Err(dl(Class::Size))
            } else {
                Err(dl(Class::Network))
            };
        }
        Err(Stop::Fail(f)) => {
            discard();
            return Err(f);
        }
    };
    if let Some(f) = classify(&head, Stage::Download) {
        discard();
        return Err(f);
    }
    if received != size {
        discard();
        return Err(dl(if received > size { Class::Size } else { Class::Network }));
    }
    progress(received, size);
    verifying();
    let p = part.clone();
    let actual = tokio::task::spawn_blocking(move || sha256_file(&p)).await.ok().and_then(|r| r.ok());
    let Some(actual) = actual else {
        discard();
        return Err(fail(Stage::Verify, Class::Disk));
    };
    if actual != expected {
        discard();
        return Err(fail(Stage::Verify, Class::Hash));
    }
    if std::fs::rename(&part, &done).is_err() {
        discard();
        return Err(dl(Class::Disk));
    }
    Ok(Downloaded::Ready { path: done, sha256: actual })
}

#[cfg(test)]
mod tests;
