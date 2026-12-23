//! Links for signed-in playback. YouTube Music answers a signed-in player request with stream links whose signature and `n` value
//! are scrambled; its own player script unscrambles them. This runs that script in QuickJS, which has no file, network or page
//! access, and calls the two functions. No attestation is generated or imitated.
//!
//! Which functions to call differs per script version and cannot be found by searching the script. The names come from two
//! community lists (the ones Metrolist and Limusic read), checked against a strict shape before use. The way they are called
//! follows Limusic v1.5.0 `cipher/extractor.rs` and `cipher/config.rs` (GPL-3.0, see docs/limusic-provenance.md).

use crate::resolver::{FailureKind, LinkSolver, SolveFuture};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const LISTS: [&str; 2] = [
    "https://raw.githubusercontent.com/MetrolistGroup/faraday/master/registry/player_configs.json",
    "https://raw.githubusercontent.com/ZemerTeam/zemer-cipher/master/library/src/main/assets/player_configs.json",
];
const TAIL: &str = "})(_yt_player);";
/// How long a script version is used before asking YouTube which one is current.
const RECHECK: Duration = Duration::from_secs(3600);
/// A script from the last run is used at once when it was current this recently.
const KEEP: Duration = Duration::from_secs(24 * 3600);
/// Longest wait for the first link's completeness check.
const CHECK: Duration = Duration::from_millis(600);
/// A new version waits this long after the last song asked for the old one's stamp.
const IN_USE: Duration = Duration::from_secs(4);
/// The engine holds tens of MB, so it goes away when no song has needed it for this long.
const IDLE: Duration = Duration::from_secs(90);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    sig: String,
    #[serde(rename = "nClass")]
    n_class: String,
    #[serde(default)]
    sts: Option<u32>,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Deserialize)]
struct List {
    players: HashMap<String, serde_json::Value>,
}

/// `sig` must be `name(int,int,INPUT)` and `nClass` a bare name: both become part of a script.
fn valid(e: &Entry) -> bool {
    let name = |s: &str| (1..=8).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '$' || c == '_');
    let Some((f, rest)) = e.sig.split_once('(') else { return false };
    let args: Vec<&str> = rest.strip_suffix(')').unwrap_or("").split(',').collect();
    let int = |s: &str| (1..=9).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    name(f) && name(&e.n_class) && args.len() == 3 && int(args[0]) && int(args[1]) && args[2] == "INPUT"
}

fn parse_list(json: &str) -> HashMap<String, Entry> {
    let mut out = HashMap::new();
    let Ok(l) = serde_json::from_str::<List>(json) else { return out };
    for (hash, v) in l.players {
        let Ok(e) = serde_json::from_value::<Entry>(v) else { continue };
        if !valid(&e) {
            continue;
        }
        for k in e.aliases.iter().cloned().chain([hash]).filter(|k| valid_hash(k)) {
            out.insert(k, e.clone());
        }
    }
    out
}

fn valid_hash(h: &str) -> bool {
    h.len() == 8 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Script version named in YouTube's small loader file.
fn current_hash(loader: &str) -> Option<String> {
    let s = loader.replace("\\/", "/");
    let h = s.split("/s/player/").nth(1)?.split('/').next()?.to_string();
    valid_hash(&h).then_some(h)
}

fn timestamp(js: &str) -> Option<u32> {
    let i = js.find("signatureTimestamp:")? + "signatureTimestamp:".len();
    js[i..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok()
}

/// The script with two exports added inside its closure, where the functions live.
fn with_exports(js: &str, e: &Entry) -> Option<String> {
    let at = js.rfind(TAIL)?;
    let sig = e.sig.replace("INPUT", "s");
    let class = &e.n_class;
    Some(format!(
        "{};globalThis.__sig=function(s){{return {sig}}};globalThis.__n=function(n){{var u=new g.{class}('https://x.googlevideo.com/videoplayback?n='+n,true);return u.get('n')}};{}",
        &js[..at],
        &js[at..]
    ))
}

/// Just enough of a page for the script to finish loading. Nothing here reaches outside the engine.
const PAGE: &str = r#"
var window=globalThis,self=globalThis,_yt_player={};var noop=function(){};
var P=function(){return new Proxy(function(){},{get:function(t,k){return k===Symbol.toPrimitive?function(){return ""}:k==="length"?0:P()},apply:function(){return P()},construct:function(){return P()},set:function(){return true}})};
var location={hostname:"music.youtube.com",host:"music.youtube.com",href:"https://music.youtube.com/",origin:"https://music.youtube.com",protocol:"https:",pathname:"/",search:"",hash:""};
var navigator={userAgent:"Mozilla/5.0",platform:"Win32",language:"en"};var document=P();
var XMLHttpRequest=function(){};var setTimeout=noop,clearTimeout=noop,setInterval=noop,clearInterval=noop,addEventListener=noop,removeEventListener=noop,fetch=noop,matchMedia=P();
var performance={now:function(){return 0},timing:{}};var console={log:noop,warn:noop,error:noop};
var URL=function(){},Element=function(){},HTMLElement=function(){},Event=function(){},localStorage=P(),sessionStorage=P(),history=P(),screen=P(),crypto=P(),Image=P(),MessageChannel=P(),MediaSource=P(),Intl=P();
"#;

struct Job {
    script: Arc<Script>,
    pairs: Vec<(String, String)>,
    done: tokio::sync::oneshot::Sender<Option<Vec<(String, String)>>>,
}

struct Script {
    hash: String,
    sts: u32,
    code: String,
}

fn load(script: &Script, deadline: &std::rc::Rc<std::cell::Cell<Instant>>) -> Option<(rquickjs::Runtime, rquickjs::Context)> {
    let rt = rquickjs::Runtime::new().ok()?;
    rt.set_memory_limit(384 << 20);
    rt.set_max_stack_size(6 << 20);
    let d = deadline.clone();
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > d.get())));
    let ctx = rquickjs::Context::full(&rt).ok()?;
    let ok = ctx.with(|c| {
        // The script may stop part-way on something a real page has; what counts is whether the two functions exist.
        // Page scripts run in sloppy mode, where `this` is the window; the engine's default is strict.
        let sloppy = || {
            let mut o = rquickjs::context::EvalOptions::default();
            o.strict = false;
            o
        };
        c.eval_with_options::<(), _>(PAGE, sloppy()).ok()?;
        let _stopped = c.eval_with_options::<(), _>(script.code.as_str(), sloppy());
        let _why = c.catch();
        #[cfg(test)]
        if _stopped.is_err() {
            println!("script stopped at: {}", _why.as_exception().map(|e| format!("{:?} {}", e.message(), e.stack().unwrap_or_default().chars().take(400).collect::<String>())).unwrap_or_else(|| format!("{_why:?}").chars().take(300).collect()));
        }
        c.eval::<bool, _>("typeof __sig==='function'&&typeof __n==='function'").ok()
    });
    (ok == Some(true)).then_some((rt, ctx))
}

fn worker(jobs: mpsc::Receiver<Job>) {
    let deadline = std::rc::Rc::new(std::cell::Cell::new(Instant::now()));
    let mut engine: Option<(String, rquickjs::Runtime, rquickjs::Context)> = None;
    while let Ok(job) = jobs.recv_timeout(IDLE) {
        deadline.set(Instant::now() + Duration::from_secs(15));
        if engine.as_ref().is_none_or(|e| e.0 != job.script.hash) {
            engine = None;
            engine = load(&job.script, &deadline).map(|(r, c)| (job.script.hash.clone(), r, c));
        }
        let out = engine.as_ref().and_then(|(_, _, ctx)| {
            ctx.with(|c| {
                let call = |f: &str, v: &str| -> Option<String> {
                    if v.is_empty() {
                        return Some(String::new());
                    }
                    let f: rquickjs::Function = c.globals().get(f).ok()?;
                    f.call::<_, String>((v,)).ok().filter(|r| !r.is_empty() && r != v)
                };
                job.pairs.iter().map(|(s, n)| Some((call("__sig", s)?, call("__n", n)?))).collect::<Option<Vec<_>>>()
            })
        });
        if out.is_none() {
            engine = None;
        }
        let _ = job.done.send(out);
    }
}

/// Cheap to copy; all copies share one engine.
#[derive(Clone)]
pub struct PlayerJs(Arc<Inner>);

#[doc(hidden)]
pub struct Inner {
    dir: PathBuf,
    client: reqwest::Client,
    script: std::sync::Mutex<Option<Loaded>>,
    /// Held while the script is being looked up or renewed, so that happens once at a time.
    renewing: Arc<tokio::sync::Mutex<()>>,
    jobs: std::sync::Mutex<Option<mpsc::Sender<Job>>>,
    /// When a link was last confirmed complete. The answer is the same for every song of the account.
    confirmed: std::sync::Mutex<Option<Instant>>,
}

struct Loaded {
    script: Arc<Script>,
    /// When YouTube last said that this version is current; `None` = taken from disk and not asked yet.
    checked: Option<Instant>,
    /// When its version stamp was last given out: a reply made with it is about to be unscrambled.
    asked: Option<Instant>,
}

impl Loaded {
    fn in_use(&self) -> bool {
        self.asked.is_some_and(|t| t.elapsed() < IN_USE)
    }
}

impl std::ops::Deref for PlayerJs {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl PlayerJs {
    /// `dir` keeps the last working script and list, so a new version nobody has listed yet does not stop playback.
    pub fn new(dir: PathBuf) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36")
            .build()
            .unwrap_or_default();
        Self(Arc::new(Inner { dir, client, script: Default::default(), renewing: Default::default(), jobs: Default::default(), confirmed: Default::default() }))
    }

    /// Have the script and its engine loaded. They stay for `IDLE` after the last use.
    pub async fn warm(&self) {
        let _ = self.solve(vec![]).await;
    }

    /// The script to use now. Nobody waits for YouTube's word on whether it is still the current one: that is asked on the side, and
    /// YouTube accepts a version for days after the next one is out.
    async fn script(&self) -> Option<Arc<Script>> {
        if let Some(s) = self.at_hand() {
            return Some(s);
        }
        let turn = self.renewing.lock().await;
        if let Some(s) = self.at_hand_only() {
            return Some(s);
        }
        if let Some(s) = self.from_disk() {
            let script = Arc::new(s);
            *self.0.script.lock().unwrap() = Some(Loaded { script: script.clone(), checked: None, asked: None });
            drop(turn);
            self.renew_later();
            return Some(script);
        }
        self.renew().await
    }

    fn at_hand(&self) -> Option<Arc<Script>> {
        let stale = self.0.script.lock().unwrap().as_ref()?.checked.is_none_or(|t| t.elapsed() >= RECHECK);
        if stale {
            self.renew_later();
        }
        self.at_hand_only()
    }

    fn renew_later(&self) {
        let Ok(turn) = self.renewing.clone().try_lock_owned() else { return };
        let me = self.clone();
        tokio::spawn(async move {
            me.renew().await;
            drop(turn);
        });
    }
}

impl Inner {
    fn at_hand_only(&self) -> Option<Arc<Script>> {
        self.script.lock().unwrap().as_ref().map(|l| l.script.clone())
    }

    /// The script of last time, when it was still the current one a short while ago.
    fn from_disk(&self) -> Option<Script> {
        let list = self.saved_list();
        std::fs::read_dir(&self.dir).ok()?.flatten().find_map(|f| {
            let hash = f.file_name().to_str()?.strip_suffix(".js")?.to_owned();
            let age = f.metadata().ok()?.modified().ok()?.elapsed().unwrap_or_default();
            let e = list.get(&hash).filter(|_| age < KEEP)?;
            let js = std::fs::read_to_string(f.path()).ok().filter(|s| s.contains(TAIL))?;
            Some(Script { sts: timestamp(&js).or(e.sts)?, code: with_exports(&js, e)?, hash })
        })
    }

    /// Use this script from now on; false while the one before it is in use.
    fn replace(&self, s: &Arc<Script>) -> bool {
        let mut slot = self.script.lock().unwrap();
        if slot.as_ref().is_some_and(|l| l.script.hash != s.hash && l.in_use()) {
            return false;
        }
        let asked = slot.as_ref().and_then(|l| l.asked);
        *slot = Some(Loaded { script: s.clone(), checked: Some(Instant::now()), asked });
        true
    }

    /// Note on the file that its version is still the current one.
    fn still_current(&self, hash: &str) {
        if let Ok(f) = std::fs::File::options().write(true).open(self.dir.join(format!("{hash}.js"))) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
    }

    async fn text(&self, url: &str) -> Option<String> {
        self.client.get(url).send().await.ok()?.error_for_status().ok()?.text().await.ok()
    }

    fn saved_list(&self) -> HashMap<String, Entry> {
        std::fs::read_to_string(self.dir.join("players.json")).ok().and_then(|s| serde_json::from_str::<HashMap<String, Entry>>(&s).ok()).unwrap_or_default().into_iter().filter(|(k, e)| valid_hash(k) && valid(e)).collect()
    }

    async fn fetch_list(&self) -> HashMap<String, Entry> {
        let (a, b) = tokio::join!(self.text(LISTS[1]), self.text(LISTS[0]));
        let mut out = parse_list(&a.unwrap_or_default());
        out.extend(parse_list(&b.unwrap_or_default()));
        out
    }

    async fn script_for(&self, hash: &str, e: &Entry) -> Option<Script> {
        let file = self.dir.join(format!("{hash}.js"));
        let js = match std::fs::read_to_string(&file) {
            Ok(s) if s.contains(TAIL) => s,
            _ => {
                let s = self.text(&format!("https://www.youtube.com/s/player/{hash}/player_ias.vflset/en_US/base.js")).await?;
                let _ = std::fs::create_dir_all(&self.dir);
                // One script is enough; older ones are never used again.
                for old in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
                    if old.path().extension().is_some_and(|x| x == "js") {
                        let _ = std::fs::remove_file(old.path());
                    }
                }
                let _ = std::fs::write(&file, &s);
                s
            }
        };
        Some(Script { hash: hash.into(), sts: timestamp(&js).or(e.sts)?, code: with_exports(&js, e)? })
    }

    /// Ask YouTube which version is current and load it. Only with `renewing` held.
    async fn renew(&self) -> Option<Arc<Script>> {
        let current = self.text("https://www.youtube.com/iframe_api").await.as_deref().and_then(current_hash);
        if let Some(l) = self.script.lock().unwrap().as_mut() {
            // No answer: go on with what works.
            let Some(h) = current.as_ref() else { return Some(l.script.clone()) };
            if l.script.hash == *h {
                l.checked = Some(Instant::now());
                self.still_current(h);
                return Some(l.script.clone());
            }
        }
        let mut list = self.saved_list();
        if current.as_ref().is_none_or(|h| !list.contains_key(h)) {
            let fresh = self.fetch_list().await;
            if !fresh.is_empty() {
                let _ = std::fs::create_dir_all(&self.dir);
                if let Ok(s) = serde_json::to_string(&fresh) {
                    let _ = std::fs::write(self.dir.join("players.json"), s);
                }
                list = fresh;
            }
        }
        // Current version first; else the newest listed one, which YouTube keeps accepting for a while.
        let known = current.filter(|h| list.contains_key(h));
        let hash = known.or_else(|| list.iter().max_by_key(|(h, e)| (e.sts.unwrap_or(0), (*h).clone())).map(|(h, _)| h.clone()));
        if let Some(h) = hash {
            if let Some(s) = self.script_for(&h, &list[&h]).await {
                let s = Arc::new(s);
                self.still_current(&s.hash);
                // A reply asked for with one version must not be unscrambled with another.
                while !self.replace(&s) {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                return Some(s);
            }
        }
        self.at_hand_only()
    }

    fn submit(&self, mut job: Job) -> bool {
        let mut slot = self.jobs.lock().unwrap();
        if let Some(tx) = slot.as_ref() {
            match tx.send(job) {
                Ok(()) => return true,
                Err(e) => job = e.0, // the worker went idle and ended
            }
        }
        let (tx, rx) = mpsc::channel();
        // The script recurses deeply while loading.
        if std::thread::Builder::new().name("player-js".into()).stack_size(16 << 20).spawn(move || worker(rx)).is_err() {
            return false;
        }
        let ok = tx.send(job).is_ok();
        *slot = Some(tx);
        ok
    }
}

impl Inner {
    async fn ask_for_the_end(&self, url: String, content_length: u64) -> Result<(), FailureKind> {
        let last = content_length.saturating_sub(1);
        let r = self.client.get(url).header("Range", format!("bytes={last}-{last}")).send().await.map_err(|e| if e.is_timeout() { FailureKind::Timeout } else { FailureKind::Network })?;
        match r.status().as_u16() {
            200..=299 => {
                *self.confirmed.lock().unwrap() = Some(Instant::now());
                Ok(())
            }
            403 => Err(FailureKind::Http403),
            _ => Err(FailureKind::ClientRejected),
        }
    }
}

impl LinkSolver for PlayerJs {
    fn timestamp(&self) -> SolveFuture<'_, u32> {
        Box::pin(async move {
            self.script().await.ok_or(FailureKind::ClientRejected)?;
            let mut slot = self.0.script.lock().unwrap();
            let l = slot.as_mut().ok_or(FailureKind::ClientRejected)?;
            l.asked = Some(Instant::now());
            Ok(l.script.sts)
        })
    }
    fn solve(&self, pairs: Vec<(String, String)>) -> SolveFuture<'_, Vec<(String, String)>> {
        Box::pin(async move {
            let script = self.script().await.ok_or(FailureKind::ClientRejected)?;
            let (done, rx) = tokio::sync::oneshot::channel();
            if !self.submit(Job { script, pairs, done }) {
                return Err(FailureKind::ClientRejected);
            }
            rx.await.ok().flatten().ok_or(FailureKind::ClientRejected)
        })
    }
    fn check(&self, url: String, content_length: u64) -> SolveFuture<'_, ()> {
        Box::pin(async move {
            let last_time = *self.confirmed.lock().unwrap();
            match last_time {
                Some(t) if t.elapsed() < RECHECK / 4 => Ok(()),
                // Complete until now: play, and ask again on the side.
                Some(_) => {
                    *self.confirmed.lock().unwrap() = Some(Instant::now());
                    let me = self.clone();
                    tokio::spawn(async move {
                        if me.ask_for_the_end(url, content_length).await == Err(FailureKind::Http403) {
                            *me.confirmed.lock().unwrap() = None;
                        }
                    });
                    Ok(())
                }
                // A server that stays silent must not hold up the song. Should the link turn out to be refused, playback recovers.
                None => tokio::time::timeout(CHECK, self.ask_for_the_end(url, content_length)).await.unwrap_or(Err(FailureKind::Timeout)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sig: &str, n: &str) -> Entry {
        Entry { sig: sig.into(), n_class: n.into(), sts: Some(1), aliases: vec![] }
    }

    #[test]
    fn list_entries_must_have_the_exact_shape() {
        assert!(valid(&entry("Ii(25,558,INPUT)", "as")));
        assert!(valid(&entry("$a(1,2,INPUT)", "$d")));
        for (s, n) in [("alert(1)", "as"), ("Ii(25,558,INPUT);x()", "as"), ("Ii(25,a,INPUT)", "as"), ("Ii(25,558,INPUT)", "a;b"), ("(1,2,INPUT)", "a"), ("Ii(25,558,INPUT)", "")] {
            assert!(!valid(&entry(s, n)), "{s} {n}");
        }
        let l = parse_list(r#"{"players":{"e03ac44d":{"sig":"Al(1,2,INPUT)","nClass":"b","sts":5,"aliases":["c6798a6f","../../x"]},"bad":{"sig":"x"},"80893c8e":{"sig":"evil()","nClass":"b"}}}"#);
        let mut k: Vec<_> = l.keys().cloned().collect();
        k.sort();
        assert_eq!(k, ["c6798a6f", "e03ac44d"]);
    }

    #[test]
    fn hash_and_timestamp_are_read() {
        assert_eq!(current_hash(r"x='https:\/\/www.youtube.com\/s\/player\/e03ac44d\/www-widgetapi.vflset'").as_deref(), Some("e03ac44d"));
        assert_eq!(current_hash("/s/player/../../etc/"), None);
        assert_eq!(timestamp("a,signatureTimestamp:20802,b"), Some(20802));
    }

    #[test]
    fn a_script_is_run_and_its_functions_called() {
        let js = "var x;(function(g){var q=function(a,b,s){return s.split('').reverse().join('')+a+b};g.U=function(u){this.u=u};g.U.prototype.get=function(k){return this.u.split(k+'=')[1].toUpperCase()};document.body.foo.bar();})(_yt_player);";
        let code = with_exports(js, &entry("q(1,2,INPUT)", "U")).unwrap();
        let script = Arc::new(Script { hash: "00000000".into(), sts: 1, code });
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().stack_size(16 << 20).spawn(move || worker(rx)).unwrap();
        let (done, out) = tokio::sync::oneshot::channel();
        tx.send(Job { script: script.clone(), pairs: vec![("abc".into(), "xyz".into())], done }).unwrap();
        assert_eq!(out.blocking_recv().unwrap(), Some(vec![("cba12".to_string(), "XYZ".to_string())]));
        // An endless loop is cut off instead of hanging playback.
        assert!(with_exports("no tail", &entry("q(1,2,INPUT)", "U")).is_none());
    }

    #[tokio::test]
    async fn the_script_of_last_time_is_used_without_asking_first() {
        let dir = std::env::temp_dir().join(format!("music-player-js-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let js = "var x;(function(g){signatureTimestamp:20802;var q=function(a,b,s){return s};g.U=function(){};})(_yt_player);";
        let list: HashMap<String, Entry> = [("e03ac44d".to_string(), entry("q(1,2,INPUT)", "U"))].into();
        std::fs::write(dir.join("players.json"), serde_json::to_string(&list).unwrap()).unwrap();
        std::fs::write(dir.join("e03ac44d.js"), js).unwrap();
        let p = PlayerJs::new(dir.clone());
        // Somebody else is renewing, so nothing here goes to the network.
        let s = p.from_disk().unwrap();
        assert_eq!((s.hash.as_str(), s.sts), ("e03ac44d", 20802));
        let _turn = p.renewing.clone().try_lock_owned().unwrap();
        *p.0.script.lock().unwrap() = Some(Loaded { script: Arc::new(s), checked: None, asked: None });
        assert_eq!(p.script().await.unwrap().hash, "e03ac44d");
        // A newer version does not come between a song's request and its answer.
        let newer = Arc::new(Script { hash: "00000001".into(), sts: 2, code: String::new() });
        assert_eq!(p.timestamp().await, Ok(20802));
        assert!(!p.replace(&newer));
        p.0.script.lock().unwrap().as_mut().unwrap().asked = Instant::now().checked_sub(IN_USE);
        assert!(p.replace(&newer));
        // Too old, or a version the list does not know: not used.
        let f = std::fs::File::options().write(true).open(dir.join("e03ac44d.js")).unwrap();
        f.set_modified(std::time::SystemTime::now() - KEEP - Duration::from_secs(5)).unwrap();
        assert!(p.from_disk().is_none());
        p.still_current("e03ac44d");
        assert!(p.from_disk().is_some());
        std::fs::remove_file(dir.join("players.json")).unwrap();
        assert!(p.from_disk().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    #[ignore = "live: downloads YouTube's current player script"]
    async fn live_current_script_unscrambles() {
        let dir = std::env::temp_dir().join("music-player-js-test");
        let p = PlayerJs::new(dir.clone());
        let t = Instant::now();
        let sts = p.timestamp().await.unwrap();
        println!("script ready in {:?}, timestamp {sts}", t.elapsed());
        let s: String = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789".repeat(3);
        for round in 0..2 {
            let t = Instant::now();
            let out = p.solve(vec![(s.clone(), "grut12Abc_-xyz".into())]).await.unwrap();
            println!("round {round}: {:?}, sig {} -> {} chars, n changed {}", t.elapsed(), s.len(), out[0].0.len(), out[0].1 != "grut12Abc_-xyz");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
