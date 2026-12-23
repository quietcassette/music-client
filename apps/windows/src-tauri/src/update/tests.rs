use super::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
struct Resp {
    status: u16,
    location: Option<String>,
    rate: Option<String>,
    body: Vec<u8>,
}

fn ok(body: &[u8]) -> Resp {
    Resp { status: 200, location: None, rate: None, body: body.to_vec() }
}
fn redirect(to: &str) -> Resp {
    Resp { status: 302, location: Some(to.into()), rate: None, body: vec![] }
}
fn status(s: u16) -> Resp {
    Resp { status: s, location: None, rate: None, body: vec![] }
}

#[derive(Default)]
struct Fake {
    routes: HashMap<String, Resp>,
    log: Mutex<Vec<(String, Option<String>)>>,
    cancel_after_first_chunk: Option<Arc<AtomicBool>>,
}

impl Transport for Fake {
    fn fetch(&self, req: &Req, sink: &mut (dyn FnMut(&[u8]) -> bool + Send)) -> impl Future<Output = Result<Head, NetError>> + Send {
        self.log.lock().unwrap().push((req.url.clone(), req.bearer.clone()));
        let r = self.routes.get(&req.url).cloned();
        let cancel = self.cancel_after_first_chunk.clone();
        let mut res;
        match r {
            None => res = Err(NetError::Network),
            Some(r) => {
                res = Ok(Head { status: r.status, location: r.location.clone(), rate_remaining: r.rate.clone() });
                if (200..300).contains(&r.status) {
                    for (i, c) in r.body.chunks(7000).enumerate() {
                        if !sink(c) {
                            res = Err(NetError::Aborted);
                            break;
                        }
                        if i == 0 {
                            if let Some(f) = &cancel {
                                f.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
            }
        }
        async move { res }
    }
}

const REPO: &str = "o/r";
const API: &str = "https://api.github.com/repos/o/r/releases/latest";
const A_INST: &str = "https://api.github.com/repos/o/r/releases/assets/1";
const A_HASH: &str = "https://api.github.com/repos/o/r/releases/assets/2";
const CDN: &str = "https://objects.githubusercontent.com/signed/abc?sig=SECRET";

fn release_json(tag: &str, size: u64) -> Vec<u8> {
    let v = tag.trim_start_matches('v');
    format!(
        r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"body":"Notes\r\nline","published_at":"2026-01-02T00:00:00Z","assets":[
        {{"name":"Marlow_{v}_x64-setup.exe","url":"{A_INST}","browser_download_url":"https://github.com/o/r/releases/download/{tag}/a.exe","size":{size}}},
        {{"name":"Marlow_{v}_x64-setup.exe.sha256","url":"{A_HASH}","browser_download_url":"https://github.com/o/r/releases/download/{tag}/a.sha","size":65}}]}}"#
    )
    .into_bytes()
}

fn sha(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes).as_slice())
}

fn payload(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

fn info(data: &[u8]) -> ReleaseInfo {
    ReleaseInfo {
        version: "0.2.0".into(),
        notes: String::new(),
        published_at: None,
        size: data.len() as u64,
        installer: AssetRef { api_url: A_INST.into(), public_url: "https://github.com/o/r/releases/download/v0.2.0/a.exe".into() },
        hash: AssetRef { api_url: A_HASH.into(), public_url: "https://github.com/o/r/releases/download/v0.2.0/a.sha".into() },
    }
}

fn dl_fake(data: &[u8], hash_text: &str) -> Fake {
    let mut f = Fake::default();
    let i = info(data);
    for h in [A_HASH.to_string(), i.hash.public_url.clone()] {
        f.routes.insert(h, ok(hash_text.as_bytes()));
    }
    for u in [A_INST.to_string(), i.installer.public_url.clone()] {
        f.routes.insert(u, redirect(CDN));
    }
    f.routes.insert(CDN.into(), ok(data));
    f
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music-update-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

async fn run_dl(f: &Fake, i: &ReleaseInfo, token: Option<&str>, dir: &Path, cancel: &AtomicBool) -> Result<Downloaded, Fail> {
    download(f, i, token, dir, cancel, &mut |_, _| {}, &mut || {}).await
}

#[test]
fn version_parsing_and_ordering() {
    assert_eq!(parse_tag("v0.1.0"), Some(Version(0, 1, 0)));
    assert!(parse_tag("v0.2.0") > parse_tag("v0.1.9"));
    assert!(parse_tag("v0.10.0") > parse_tag("v0.9.0"), "numeric, not lexicographic");
    for bad in ["0.1.0", "v1", "v1.2", "v1.2.3.4", "v01.2.3", "v1.2.3-beta", "v1.2.3+b", "v1.-2.3", "v", "", "vx.y.z", "v1..3"] {
        assert_eq!(parse_tag(bad), None, "{bad}");
    }
    assert_eq!(parse_version("1.2.3"), Some(Version(1, 2, 3)));
}

#[test]
fn hash_file_parsing() {
    let h = "a".repeat(64);
    assert_eq!(parse_hash_file(&format!("{h}\n")), Some(h.clone()));
    assert_eq!(parse_hash_file(&format!("{h}  Marlow_1.0.0_x64-setup.exe\r\n")), Some(h.clone()));
    assert_eq!(parse_hash_file(&"A".repeat(64)), Some(h));
    for bad in ["", "abc", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        assert_eq!(parse_hash_file(bad), None, "{bad}");
    }
}

#[test]
fn host_and_repo_rules() {
    for h in ["api.github.com", "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com", "githubusercontent.com"] {
        assert!(host_allowed(h), "{h}");
    }
    for h in ["evil.com", "github.com.evil.com", "notgithub.com", "githubusercontent.com.evil.io", "xgithubusercontent.com", ""] {
        assert!(!host_allowed(h), "{h}");
    }
    assert!(valid_repo("quietcassette/music-client"));
    for bad in ["", "a", "a/", "/b", "a/b/c", "a b/c", "a/../b", "a/b?x=1", "a@b/c"] {
        assert!(!valid_repo(bad), "{bad}");
    }
}

#[test]
fn notes_are_plain_and_capped() {
    assert_eq!(clean_notes("a\r\nb\u{0007}c"), "a\nbc");
    let n = clean_notes(&"é".repeat(5000));
    assert!(n.len() <= MAX_NOTES_BYTES && n.chars().all(|c| c == 'é'));
}

#[tokio::test]
async fn check_available_up_to_date_and_lower() {
    let mut f = Fake::default();
    f.routes.insert(API.into(), ok(&release_json("v0.2.0", 1000)));
    match check(&f, REPO, None, Version(0, 1, 0)).await.unwrap() {
        CheckResult::Available(i) => {
            assert_eq!((i.version.as_str(), i.size, i.notes.as_str()), ("0.2.0", 1000, "Notes\nline"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(check(&f, REPO, None, Version(0, 2, 0)).await.unwrap(), CheckResult::UpToDate, "equal");
    assert_eq!(check(&f, REPO, None, Version(0, 3, 0)).await.unwrap(), CheckResult::UpToDate, "remote lower");
}

async fn run(f: &Fake) -> Result<CheckResult, Fail> {
    check(f, REPO, None, Version(0, 1, 0)).await
}

#[tokio::test]
async fn check_rejects_unusable_releases() {
    let mut f = Fake::default();
    f.routes.insert(API.into(), ok(&release_json("v0.2", 1000)));
    assert_eq!(run(&f).await.unwrap_err(), fail(Stage::Check, Class::NoUsableUpdate), "malformed tag");
    f.routes.insert(API.into(), ok(String::from_utf8(release_json("v0.2.0", 1000)).unwrap().replace(".sha256\"", ".txt\"").as_bytes()));
    assert_eq!(run(&f).await.unwrap_err(), fail(Stage::Check, Class::NoUsableUpdate), "missing hash asset");
    f.routes.insert(API.into(), ok(String::from_utf8(release_json("v0.2.0", 1000)).unwrap().replace("\"prerelease\":false", "\"prerelease\":true").as_bytes()));
    assert_eq!(run(&f).await.unwrap_err(), fail(Stage::Check, Class::NoUsableUpdate), "prerelease");
    f.routes.insert(API.into(), ok(&release_json("v0.2.0", MAX_INSTALLER_BYTES + 1)));
    assert_eq!(run(&f).await.unwrap_err(), fail(Stage::Check, Class::Size), "over cap");
    f.routes.insert(API.into(), ok(b"not json"));
    assert_eq!(run(&f).await.unwrap_err().class, Class::Network);
    f.routes.insert(API.into(), ok(&vec![b' '; MAX_CHECK_BODY + 1]));
    assert_eq!(run(&f).await.unwrap_err().class, Class::Size, "response body cap");
}

#[tokio::test]
async fn check_classifies_http_errors() {
    let mut f = Fake::default();
    for (s, rate, want) in [(401, None, Class::Auth), (404, None, Class::Auth), (403, None, Class::Auth), (403, Some("0"), Class::RateLimited), (429, None, Class::RateLimited), (500, None, Class::Network)] {
        f.routes.insert(API.into(), Resp { status: s, location: None, rate: rate.map(String::from), body: vec![] });
        assert_eq!(check(&f, REPO, Some("tok"), Version(0, 1, 0)).await.unwrap_err(), fail(Stage::Check, want), "{s}");
    }
    let empty = Fake::default();
    assert_eq!(check(&empty, REPO, None, Version(0, 1, 0)).await.unwrap_err().class, Class::Network, "offline");
    assert_eq!(check(&empty, "not a repo", None, Version(0, 1, 0)).await.unwrap_err().class, Class::Host);
}

#[tokio::test]
async fn token_goes_only_to_api_host_and_is_stripped_on_redirect() {
    let data = payload(20_000);
    let f = dl_fake(&data, &sha(&data));
    let dir = tmp("redirect");
    let r = run_dl(&f, &info(&data), Some("SECRET_TOKEN"), &dir, &AtomicBool::new(false)).await.unwrap();
    assert!(matches!(r, Downloaded::Ready { .. }));
    let log = f.log.lock().unwrap();
    assert_eq!(log.len(), 3);
    assert_eq!(log[0], (A_HASH.to_string(), Some("SECRET_TOKEN".into())));
    assert_eq!(log[1], (A_INST.to_string(), Some("SECRET_TOKEN".into())));
    assert_eq!(log[2].0, CDN);
    assert_eq!(log[2].1, None, "Authorization must not follow the redirect to the CDN");
    let dbg = format!("{:?}", Req { url: CDN.into(), accept: "x", bearer: Some("SECRET_TOKEN".into()) });
    assert!(!dbg.contains("SECRET_TOKEN") && !dbg.contains("SECRET") && !dbg.contains("sig="), "{dbg}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn redirect_to_foreign_or_http_host_is_refused() {
    let data = payload(100);
    for bad in ["https://evil.example.com/x", "http://objects.githubusercontent.com/x", "https://github.com.evil.com/x"] {
        let mut f = dl_fake(&data, &sha(&data));
        f.routes.insert(A_INST.into(), redirect(bad));
        let dir = tmp("badhost");
        let e = run_dl(&f, &info(&data), Some("t"), &dir, &AtomicBool::new(false)).await.unwrap_err();
        assert_eq!(e, fail(Stage::Download, Class::Host), "{bad}");
        assert!(f.log.lock().unwrap().iter().all(|(u, _)| u != bad), "never contacted {bad}");
        assert!(!dir.join("Marlow_0.2.0_x64-setup.exe.part").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[tokio::test]
async fn download_verifies_and_renames_atomically() {
    let data = payload(100_000);
    let f = dl_fake(&data, &format!("{}  Marlow_0.2.0_x64-setup.exe\n", sha(&data)));
    let dir = tmp("ok");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Marlow_0.1.0_x64-setup.exe"), b"old").unwrap();
    std::fs::write(dir.join("Marlow_0.0.9_x64-setup.exe.part"), b"stale").unwrap();
    std::fs::write(dir.join("unrelated.txt"), b"keep").unwrap();
    let (mut seen, mut verifying) = (0u32, 0u32);
    let r = download(&f, &info(&data), None, &dir, &AtomicBool::new(false), &mut |_, _| seen += 1, &mut || verifying += 1).await.unwrap();
    let Downloaded::Ready { path, sha256 } = r else { panic!() };
    assert_eq!(path, dir.join("Marlow_0.2.0_x64-setup.exe"));
    assert_eq!(sha256, sha(&data));
    assert_eq!(std::fs::read(&path).unwrap(), data);
    assert!(!dir.join("Marlow_0.2.0_x64-setup.exe.part").exists());
    assert!(!dir.join("Marlow_0.1.0_x64-setup.exe").exists() && !dir.join("Marlow_0.0.9_x64-setup.exe.part").exists(), "stale installers removed");
    assert!(dir.join("unrelated.txt").exists(), "only our own files are cleaned");
    assert!(seen >= 1 && verifying == 1);
    let log = f.log.lock().unwrap();
    assert_eq!(log.len(), 3, "hash + installer + cdn hop");
    assert!(log.iter().all(|(_, b)| b.is_none()), "no token configured: none sent");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn hash_mismatch_deletes_and_never_installs() {
    let data = payload(5000);
    let f = dl_fake(&data, &"0".repeat(64));
    let dir = tmp("mismatch");
    let e = run_dl(&f, &info(&data), None, &dir, &AtomicBool::new(false)).await.unwrap_err();
    assert_eq!(e, fail(Stage::Verify, Class::Hash));
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "no .part and no .exe left");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn bad_hash_file_and_size_rules() {
    let data = payload(5000);
    let dir = tmp("sizes");
    let f = dl_fake(&data, "not a hash");
    assert_eq!(run_dl(&f, &info(&data), None, &dir, &AtomicBool::new(false)).await.unwrap_err().class, Class::Hash);
    // stream longer than advertised
    let f = dl_fake(&payload(6000), &sha(&payload(6000)));
    assert_eq!(run_dl(&f, &info(&data), None, &dir, &AtomicBool::new(false)).await.unwrap_err(), fail(Stage::Download, Class::Size));
    // stream shorter than advertised
    let f = dl_fake(&payload(4000), &sha(&payload(4000)));
    assert_eq!(run_dl(&f, &info(&data), None, &dir, &AtomicBool::new(false)).await.unwrap_err().stage, Stage::Download);
    // advertised size over the 200 MB cap
    let mut big = info(&data);
    big.size = MAX_INSTALLER_BYTES + 1;
    assert_eq!(run_dl(&f, &big, None, &dir, &AtomicBool::new(false)).await.unwrap_err().class, Class::Size);
    // oversized hash asset
    let mut f = dl_fake(&data, &sha(&data));
    f.routes.insert(info(&data).hash.public_url, ok(&vec![b'a'; MAX_HASH_BODY + 1]));
    assert_eq!(run_dl(&f, &info(&data), None, &dir, &AtomicBool::new(false)).await.unwrap_err().class, Class::Size);
    assert!(std::fs::read_dir(&dir).map(|mut d| d.next().is_none()).unwrap_or(true), "nothing left behind");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn cancel_removes_partial() {
    let data = payload(100_000);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut f = dl_fake(&data, &sha(&data));
    f.cancel_after_first_chunk = Some(cancel.clone());
    let dir = tmp("cancel");
    let r = run_dl(&f, &info(&data), None, &dir, &cancel).await.unwrap();
    assert_eq!(r, Downloaded::Cancelled);
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn http_error_during_download_is_classified_and_cleaned() {
    let data = payload(100);
    let mut f = dl_fake(&data, &sha(&data));
    f.routes.insert(CDN.into(), status(403));
    let dir = tmp("http403");
    assert_eq!(run_dl(&f, &info(&data), Some("t"), &dir, &AtomicBool::new(false)).await.unwrap_err(), fail(Stage::Download, Class::Auth));
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn disk_error_is_reported() {
    let data = payload(100);
    let f = dl_fake(&data, &sha(&data));
    let file = tmp("diskfile");
    std::fs::write(&file, b"x").unwrap();
    // updates "directory" lives under a regular file: cannot be created
    let e = run_dl(&f, &info(&data), None, &file.join("updates"), &AtomicBool::new(false)).await.unwrap_err();
    assert_eq!(e, fail(Stage::Download, Class::Disk));
    let _ = std::fs::remove_file(file);
}

#[test]
fn state_serializes_for_the_ui() {
    let v = serde_json::to_value(State::Failed { stage: Stage::Check, class: Class::RateLimited }).unwrap();
    assert_eq!(v, serde_json::json!({"state":"failed","stage":"check","class":"rate_limited"}));
    let v = serde_json::to_value(State::Downloading { received: 1, total: 2 }).unwrap();
    assert_eq!(v, serde_json::json!({"state":"downloading","received":1,"total":2}));
    assert_eq!(serde_json::to_value(State::Idle).unwrap(), serde_json::json!({"state":"idle"}));
}

/// Token blob round trip through the secure store with a test cipher (never DPAPI in tests);
/// the plaintext token must not be present in the file on disk.
#[test]
fn token_blob_roundtrip_is_not_plaintext() {
    use music_core::error::CoreResult;
    use music_core::secure::{BlobCipher, CredentialStore, EncryptedFileStore};
    struct Xor;
    impl BlobCipher for Xor {
        fn encrypt(&self, p: &[u8]) -> CoreResult<Vec<u8>> {
            Ok(p.iter().map(|b| b ^ 0x5a).collect())
        }
        fn decrypt(&self, s: &[u8]) -> CoreResult<Vec<u8>> {
            Ok(s.iter().map(|b| b ^ 0x5a).collect())
        }
    }
    let path = tmp("token").with_extension("bin");
    let store = EncryptedFileStore::new(&path, Box::new(Xor));
    let token = "github_pat_EXAMPLE_NOT_REAL_0123456789";
    assert_eq!(store.load().unwrap(), None);
    store.save(token.as_bytes()).unwrap();
    let raw = std::fs::read(&path).unwrap();
    assert!(!raw.windows(token.len()).any(|w| w == token.as_bytes()));
    assert_eq!(store.load().unwrap().unwrap(), token.as_bytes());
    store.clear().unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert!(!path.exists());
}

/// Answers the release address by whether a token came with the request.
struct Door {
    open: bool,
    asked: Mutex<Vec<bool>>,
}
impl Transport for Door {
    fn fetch(&self, req: &Req, sink: &mut (dyn FnMut(&[u8]) -> bool + Send)) -> impl Future<Output = Result<Head, NetError>> + Send {
        let with = req.bearer.is_some();
        self.asked.lock().unwrap().push(with);
        let status = if with { 401 } else if self.open { 200 } else { 404 };
        if status == 200 {
            sink(&release_json("v9.0.0", 10));
        }
        async move { Ok(Head { status, ..Default::default() }) }
    }
}

#[tokio::test]
async fn a_public_repository_needs_no_token_and_survives_a_stale_one() {
    let door = |open| Door { open, asked: Mutex::default() };
    let local = Version(0, 2, 1);
    let d = door(true);
    let (r, token) = check_any(&d, REPO, None, local).await;
    assert!(matches!(r, Ok(CheckResult::Available(_))) && !token && *d.asked.lock().unwrap() == [false]);
    let d = door(true);
    let (r, token) = check_any(&d, REPO, Some("old"), local).await;
    assert!(matches!(r, Ok(CheckResult::Available(_))) && !token && *d.asked.lock().unwrap() == [true, false]);
    let class = |r: Result<CheckResult, Fail>| r.unwrap_err().class;
    assert_eq!(class(check_any(&door(false), REPO, None, local).await.0), Class::NoRelease);
    assert_eq!(class(check_any(&door(false), REPO, Some("old"), local).await.0), Class::Auth);
}
