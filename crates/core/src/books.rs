//! Audiobooks from the user's own Audiobookshelf server: the list, chapters, copies for listening without the server, and the place in
//! each book, which the server keeps for every device. Kept apart from music in its own `books.db`; IDs begin with `book:`.
//!
//! The password is used once, to sign in, and never kept. The server's tokens lie in a [`CredentialStore`], never in the database.
//! The interface was read from Audiobookshelf's own source (3.0.1): `/status`, `/login`, `/auth/refresh`, `/api/libraries`,
//! `/api/items/:id`, `/api/me`, `/api/me/progress/:id`.

use crate::domain::TrackMeta;
use crate::error::{CoreError, CoreResult};
use crate::secure::CredentialStore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PREFIX: &str = "book:";
const COVER: &str = "book:cover:";
/// The server counts a book as finished with less than this left.
const END_MS: u64 = 10_000;

pub fn is_book(id: &str) -> bool {
    id.starts_with(PREFIX)
}
fn track_id(book: &str, n: usize) -> String {
    format!("{PREFIX}{book}:{n}")
}
/// The book and the number of the file a queue entry stands for.
pub fn parts(track: &str) -> Option<(&str, usize)> {
    let (book, n) = track.strip_prefix(PREFIX)?.rsplit_once(':')?;
    Some((book, n.parse().ok()?)).filter(|(b, _)| *b != "cover")
}
fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
/// Server IDs become file names, so nothing but these characters gets through.
fn safe(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Info {
    title: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    narrator: String,
    #[serde(default)]
    series: String,
    #[serde(default)]
    ms: u64,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    added: i64,
    #[serde(default)]
    updated: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    /// The same, one by one, to choose from.
    pub authors: Vec<String>,
    pub narrators: Vec<String>,
    pub in_series: Vec<SeriesPart>,
    pub duration_ms: u64,
    pub size: u64,
    pub added: i64,
    pub cover_url: String,
    pub at_ms: u64,
    pub finished: bool,
    /// When it was last listened to on any device; 0 = never.
    pub heard: i64,
    /// All of it is on this device.
    pub kept: bool,
    /// Share of a running download, 0 to 1.
    pub loading: Option<f32>,
}

/// A series a book belongs to, and its place there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeriesPart {
    pub name: String,
    pub number: Option<f64>,
}

/// The list of the server has names in one line: "Ada Writer, Ben Author". "Jr." and the like stay with the name before them.
fn people(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in line.split(", ").map(str::trim).filter(|p| !p.is_empty()) {
        let title = matches!(p.trim_end_matches('.').to_ascii_lowercase().as_str(), "jr" | "sr" | "ii" | "iii" | "iv" | "phd" | "md");
        if let Some(last) = out.last_mut().filter(|_| title) {
            *last = format!("{last}, {p}");
        } else if !out.iter().any(|o| o == p) {
            out.push(p.into());
        }
    }
    out
}

/// "Roads #1, The Sea, the Sky #2.5": a comma ends a series only after its number, since names can have commas too.
fn series_parts(line: &str) -> Vec<SeriesPart> {
    let one = |s: &str| {
        let (name, number) = match s.rsplit_once(" #") {
            Some((n, x)) if !x.is_empty() && !x.contains(' ') => (n, x.split(['-', '–']).next().and_then(|x| x.parse::<f64>().ok()).filter(|x| x.is_finite())),
            _ => (s, None),
        };
        SeriesPart { name: name.trim().into(), number }
    };
    let (mut out, mut held) = (Vec::new(), String::new());
    for p in line.split(", ") {
        if !held.is_empty() { held.push_str(", "); }
        held.push_str(p);
        if p.rsplit_once(" #").is_some_and(|(_, x)| !x.is_empty() && !x.contains(' ')) { out.push(one(&std::mem::take(&mut held))); }
    }
    if !held.is_empty() { out.push(one(&held)); }
    out.retain(|p| !p.name.is_empty());
    out
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct File {
    ino: String,
    start_ms: u64,
    ms: u64,
    size: u64,
    ext: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Detail {
    about: String,
    chapters: Vec<Chapter>,
    files: Vec<File>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BookView {
    pub book: Book,
    pub about: String,
    pub chapters: Vec<Chapter>,
    /// Where each of its files begins.
    pub files: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    /// No server yet.
    None,
    Connected,
    /// Cannot be reached now; copies on this device play on.
    Away,
    /// The server wants the password again.
    Expired,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BooksStatus {
    pub link: Link,
    pub server: String,
    pub user: String,
    pub books: usize,
}

/// Where the sound of one file comes from.
#[derive(Clone, PartialEq)]
pub enum BookSource {
    File(PathBuf),
    /// The header goes with every request for it. Never log it.
    Server { url: String, authorization: String, ext: String },
}

/// What to put in the queue, and where to go on.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Start {
    pub tracks: Vec<TrackMeta>,
    pub index: usize,
    pub start_ms: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Keys {
    server: String,
    access: String,
    #[serde(default)]
    refresh: String,
}

#[derive(Default)]
struct Load {
    done: AtomicU64,
    total: AtomicU64,
    stop: AtomicBool,
}

pub struct Books {
    dir: PathBuf,
    db: Mutex<Connection>,
    http: reqwest::Client,
    store: Box<dyn CredentialStore>,
    keys: Mutex<Option<Keys>>,
    /// One renewal at a time: the server gives out a new key each time and drops the old one.
    renewing: tokio::sync::Mutex<()>,
    syncing: tokio::sync::Mutex<()>,
    link: Mutex<Link>,
    loads: Mutex<HashMap<String, Arc<Load>>>,
    /// Between a pause and the answer whether another device went on meanwhile, the player's old place must not be written over a newer one.
    hold: AtomicBool,
    synced: Mutex<Option<Instant>>,
}

fn ms(v: &Value) -> u64 {
    v.as_f64().filter(|s| s.is_finite() && *s > 0.0).map_or(0, |s| (s * 1000.0).round() as u64)
}
fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().trim().to_string()
}
/// Descriptions come as HTML.
fn plain(html: &str) -> String {
    let (mut out, mut tag) = (String::new(), String::new());
    let mut inside = false;
    for c in html.chars() {
        match c {
            '<' => { inside = true; tag.clear(); }
            '>' if inside => {
                inside = false;
                let t = tag.trim_start_matches('/').to_lowercase();
                if t.starts_with("br") || t == "p" || t == "li" || t == "div" { out.push('\n'); }
            }
            _ if inside => tag.push(c),
            _ => out.push(c),
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines.join("\n\n")
}

/// Inside the own network, or in Tailscale's.
fn near(host: &str) -> bool {
    host == "localhost" || !host.contains('.') || [".local", ".lan", ".home", ".internal"].iter().any(|e| host.ends_with(e))
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_private() || a.is_loopback() || a.is_link_local() || (a.octets()[0] == 100 && (64..128).contains(&a.octets()[1])))
}
/// The addresses to try for what somebody typed. Without `http://` in front, an unencrypted one is only tried inside the own network:
/// the password must not cross the internet readable.
fn addresses(typed: &str) -> CoreResult<Vec<String>> {
    let t = typed.trim().trim_end_matches('/');
    let t = t.strip_suffix("/login").unwrap_or(t).trim_end_matches('/');
    if t.is_empty() {
        return Err(CoreError::InvalidInput("Type the address of your server."));
    }
    let wrong = || CoreError::InvalidInput("This is not a server address.");
    let list = if t.contains("://") {
        vec![t.to_string()]
    } else {
        let host = url::Url::parse(&format!("http://{t}")).ok().and_then(|u| u.host_str().map(str::to_string)).ok_or_else(wrong)?;
        if near(&host) { vec![format!("http://{t}"), format!("https://{t}")] } else { vec![format!("https://{t}")] }
    };
    for a in &list {
        let u = url::Url::parse(a).map_err(|_| wrong())?;
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
            return Err(wrong());
        }
    }
    Ok(list)
}

impl Books {
    /// `dir` holds `books.db`, covers and downloaded books.
    pub fn open(dir: &Path, store: Box<dyn CredentialStore>) -> CoreResult<Self> {
        std::fs::create_dir_all(dir).map_err(|_| CoreError::Database("books folder".into()))?;
        let c = Connection::open(dir.join("books.db"))?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS about(k TEXT PRIMARY KEY, v TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS books(id TEXT PRIMARY KEY, info TEXT NOT NULL, detail TEXT, kept INTEGER NOT NULL DEFAULT 0, gone INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS places(id TEXT PRIMARY KEY, at INTEGER NOT NULL, finished INTEGER NOT NULL, changed INTEGER NOT NULL, unsent INTEGER NOT NULL);",
        )?;
        let keys = store.load().ok().flatten().and_then(|b| serde_json::from_slice::<Keys>(&b).ok());
        let had: Option<String> = c.query_row("SELECT v FROM about WHERE k='server'", [], |r| r.get(0)).optional()?;
        let link = if keys.is_some() { Link::Away } else if had.is_some() { Link::Expired } else { Link::None };
        // Copies of books that are not known any more: left over when they could not be removed.
        for d in std::fs::read_dir(dir.join("files")).into_iter().flatten().flatten() {
            let id = d.file_name().to_string_lossy().into_owned();
            if !c.prepare("SELECT 1 FROM books WHERE id=?1")?.exists([&id])? {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
        let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(6)).read_timeout(Duration::from_secs(20)).user_agent("music-app").build().unwrap_or_default();
        Ok(Self {
            dir: dir.into(), db: Mutex::new(c), http, store, keys: Mutex::new(keys), renewing: Default::default(), syncing: Default::default(), link: Mutex::new(link), loads: Default::default(),
            hold: Default::default(), synced: Default::default(),
        })
    }

    fn set_link(&self, l: Link) {
        *self.link.lock().unwrap() = l;
    }
    fn about(&self, k: &str) -> String {
        self.db.lock().unwrap().query_row("SELECT v FROM about WHERE k=?1", [k], |r| r.get(0)).unwrap_or_default()
    }
    pub fn status(&self) -> BooksStatus {
        let books = self.db.lock().unwrap().query_row("SELECT count(*) FROM books WHERE gone=0 OR kept=1", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize;
        BooksStatus { link: *self.link.lock().unwrap(), server: self.about("server"), user: self.about("user"), books }
    }

    // ---- the server ----------------------------------------------------------------------------

    fn save_keys(&self, k: Keys) -> CoreResult<()> {
        self.store.save(&serde_json::to_vec(&k).map_err(|_| CoreError::SecureStorage("keys"))?)?;
        *self.keys.lock().unwrap() = Some(k);
        Ok(())
    }

    /// New servers give a short-lived and a long-lived key; old ones a single one that stays.
    fn keys_of(server: &str, v: &Value, old: Option<&Keys>) -> Option<Keys> {
        let u = &v["user"];
        let access = [text(&u["accessToken"]), text(&u["token"])].into_iter().find(|t| !t.is_empty())?;
        let refresh = Some(text(&u["refreshToken"])).filter(|t| !t.is_empty()).or_else(|| old.map(|o| o.refresh.clone())).unwrap_or_default();
        Some(Keys { server: server.into(), access, refresh })
    }

    /// Is there an Audiobookshelf at this address? Sends nothing about the listener.
    async fn answers(&self, a: &str) -> Option<bool> {
        let r = self.http.get(format!("{a}/status")).timeout(Duration::from_secs(8)).send().await.ok()?;
        Some(r.text().await.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v.get("isInit").is_some()))
    }

    /// `open`: the listener knows that this server is not encrypted and wants to use it all the same. Without that such a server on the
    /// internet is refused with `Unsupported("unencrypted")`.
    pub async fn sign_in(&self, address: &str, user: &str, password: &str, open: bool) -> CoreResult<()> {
        let mut found = None;
        let mut other = false;
        let list = addresses(address)?;
        let plain = list.iter().find(|a| a.starts_with("https://")).map(|a| a.replacen("https://", "http://", 1)).filter(|p| !list.contains(p));
        for a in list {
            // Look before the password is sent anywhere.
            match self.answers(&a).await {
                Some(true) => { found = Some(a); break }
                Some(false) => other = true,
                None => {}
            }
        }
        if let (None, Some(p)) = (&found, plain) {
            if self.answers(&p).await == Some(true) {
                if !open {
                    return Err(CoreError::Unsupported("unencrypted"));
                }
                found = Some(p);
            }
        }
        let Some(server) = found else {
            return Err(if other { CoreError::InvalidInput("There is no Audiobookshelf at this address.") } else { CoreError::Network });
        };
        let r = self.http.post(format!("{server}/login")).header("x-return-tokens", "true").header("content-type", "application/json")
            .timeout(Duration::from_secs(20)).body(json!({ "username": user.trim(), "password": password }).to_string()).send().await.map_err(|_| CoreError::Network)?;
        match r.status().as_u16() {
            200 => {}
            401 => return Err(CoreError::InvalidInput("Wrong name or password.")),
            429 => return Err(CoreError::InvalidInput("Too many tries. Wait a few minutes.")),
            s => return Err(CoreError::RemoteStatus(s)),
        }
        let v: Value = serde_json::from_str(&r.text().await.map_err(|_| CoreError::Network)?).map_err(|_| CoreError::RemoteData("login"))?;
        let keys = Self::keys_of(&server, &v, None).ok_or(CoreError::RemoteData("login"))?;
        let name = text(&v["user"]["username"]);
        // Another server or person: their books and places are not these.
        if (self.about("server"), self.about("user")) != (server.clone(), name.clone()) && !self.about("server").is_empty() {
            self.forget()?;
        }
        self.save_keys(keys)?;
        {
            let c = self.db.lock().unwrap();
            for (k, v) in [("server", &server), ("user", &name)] {
                c.execute("INSERT OR REPLACE INTO about VALUES(?1,?2)", params![k, v])?;
            }
        }
        self.set_link(Link::Connected);
        Ok(())
    }

    fn forget(&self) -> CoreResult<()> {
        self.loads.lock().unwrap().values().for_each(|l| l.stop.store(true, Relaxed));
        self.db.lock().unwrap().execute_batch("DELETE FROM about; DELETE FROM books; DELETE FROM places;")?;
        for d in ["covers", "files"] {
            let _ = std::fs::remove_dir_all(self.dir.join(d));
        }
        Ok(())
    }

    /// Signs out and removes the downloaded books from this device. The server keeps everything.
    pub async fn sign_out(&self) -> CoreResult<()> {
        let _ = tokio::time::timeout(Duration::from_secs(6), self.sync()).await;
        let k = self.keys.lock().unwrap().take();
        if let Some(k) = k.filter(|k| !k.refresh.is_empty()) {
            let _ = self.http.post(format!("{}/logout", k.server)).header("x-refresh-token", &k.refresh).timeout(Duration::from_secs(4)).send().await;
        }
        self.store.clear()?;
        self.forget()?;
        self.set_link(Link::None);
        // Windows does not remove a file the player has not let go of yet.
        for _ in 0..15 {
            if !self.dir.join("files").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = std::fs::remove_dir_all(self.dir.join("files"));
        }
        Ok(())
    }

    /// A new key when `used` has run out; the one at hand when somebody else has renewed it meanwhile.
    async fn renew(&self, used: &str) -> CoreResult<Keys> {
        let _turn = self.renewing.lock().await;
        let k = self.keys.lock().unwrap().clone().ok_or(CoreError::NotAuthenticated)?;
        if k.access != used {
            return Ok(k);
        }
        let expired = || { self.set_link(Link::Expired); CoreError::SessionInvalid };
        if k.refresh.is_empty() {
            return Err(expired());
        }
        let r = self.http.post(format!("{}/auth/refresh", k.server)).header("x-refresh-token", &k.refresh).timeout(Duration::from_secs(12)).send().await.map_err(|_| self.away())?;
        match r.status().as_u16() {
            200 => {}
            401 | 403 => return Err(expired()),
            s => return Err(CoreError::RemoteStatus(s)),
        }
        let v: Value = r.text().await.ok().and_then(|t| serde_json::from_str(&t).ok()).ok_or(CoreError::RemoteData("refresh"))?;
        let new = Self::keys_of(&k.server, &v, Some(&k)).ok_or(CoreError::RemoteData("refresh"))?;
        self.save_keys(new.clone())?;
        Ok(new)
    }
    fn away(&self) -> CoreError {
        self.set_link(Link::Away);
        CoreError::Network
    }

    async fn ask(&self, method: reqwest::Method, path: &str, body: Option<String>, range: Option<u64>) -> CoreResult<reqwest::Response> {
        let mut k = self.keys.lock().unwrap().clone().ok_or(CoreError::NotAuthenticated)?;
        for again in [false, true] {
            let mut q = self.http.request(method.clone(), format!("{}{path}", k.server)).bearer_auth(&k.access);
            if let Some(b) = &body {
                q = q.header("content-type", "application/json").body(b.clone());
            }
            if let Some(from) = range {
                q = q.header("range", format!("bytes={from}-"));
            }
            let r = q.send().await.map_err(|_| self.away())?;
            let s = r.status().as_u16();
            if s == 401 && !again {
                k = self.renew(&k.access).await?;
                continue;
            }
            if s == 401 {
                self.set_link(Link::Expired);
                return Err(CoreError::SessionInvalid);
            }
            self.set_link(Link::Connected);
            return if (200..300).contains(&s) { Ok(r) } else if s == 404 { Err(CoreError::NotFound("book")) } else { Err(CoreError::RemoteStatus(s)) };
        }
        unreachable!()
    }
    async fn get(&self, path: &str) -> CoreResult<Value> {
        let r = self.ask(reqwest::Method::GET, path, None, None).await?;
        serde_json::from_str(&r.text().await.map_err(|_| self.away())?).map_err(|_| CoreError::RemoteData("books"))
    }

    // ---- books ---------------------------------------------------------------------------------

    fn info_of(v: &Value) -> Info {
        let (m, md) = (&v["media"], &v["media"]["metadata"]);
        let names = |list: &Value| list.as_array().map(|a| a.iter().map(|x| x["name"].as_str().or(x.as_str()).unwrap_or_default().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        let or = |a: String, b: String| if a.is_empty() { b } else { a };
        Info {
            title: or(text(&md["title"]), "Untitled book".into()),
            author: or(text(&md["authorName"]), names(&md["authors"])),
            narrator: or(text(&md["narratorName"]), names(&md["narrators"])),
            series: or(text(&md["seriesName"]), names(&md["series"])),
            ms: ms(&m["duration"]),
            size: m["size"].as_u64().unwrap_or(0),
            added: v["addedAt"].as_i64().unwrap_or(0),
            updated: v["updatedAt"].as_i64().unwrap_or(0),
        }
    }

    /// Asks the server for the books and the places in them, and sends what was heard without it.
    pub async fn refresh(&self) -> CoreResult<()> {
        let libs = self.get("/api/libraries").await?;
        let mut all = vec![];
        for l in libs["libraries"].as_array().into_iter().flatten().filter(|l| l["mediaType"] == "book") {
            let Some(id) = l["id"].as_str().filter(|i| safe(i)) else { continue };
            let v = self.get(&format!("/api/libraries/{id}/items?limit=0&minified=1")).await?;
            for b in v["results"].as_array().into_iter().flatten() {
                // An entry may hold only an e-book.
                let sound = b["media"]["numTracks"].as_u64().map_or(b["media"]["duration"].as_f64().unwrap_or(0.0) > 0.0, |n| n > 0);
                if let Some(id) = b["id"].as_str().filter(|i| safe(i) && sound && b["isMissing"] != true) {
                    all.push((id.to_string(), Self::info_of(b)));
                }
            }
        }
        {
            let mut c = self.db.lock().unwrap();
            let t = c.transaction()?;
            t.execute("UPDATE books SET gone=1", [])?;
            for (id, i) in &all {
                let new = serde_json::to_string(i).unwrap_or_default();
                // Chapters and files are asked for again when the server changed the book, except under a downloaded one: its files are fixed.
                t.execute(
                    "INSERT INTO books(id,info) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET gone=0, detail=CASE WHEN kept=0 AND json_extract(info,'$.updated')<>?3 THEN NULL ELSE detail END, info=?2",
                    params![id, new, i.updated],
                )?;
            }
            t.execute("DELETE FROM books WHERE gone=1 AND kept=0", [])?;
            t.commit()?;
        }
        self.sync().await
    }

    fn row(&self, r: &rusqlite::Row) -> rusqlite::Result<Book> {
        let id: String = r.get(0)?;
        let i: Info = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default();
        let loading = self.loads.lock().unwrap().get(&id).map(|l| (l.done.load(Relaxed) as f32 / l.total.load(Relaxed).max(1) as f32).min(1.0));
        Ok(Book {
            authors: people(&i.author), narrators: people(&i.narrator), in_series: series_parts(&i.series),
            cover_url: format!("{COVER}{id}"), title: i.title, author: i.author, narrator: i.narrator, series: i.series, duration_ms: i.ms, size: i.size, added: i.added, kept: r.get::<_, i64>(2)? == 1,
            at_ms: r.get::<_, Option<i64>>(3)?.unwrap_or(0) as u64, finished: r.get::<_, Option<i64>>(4)? == Some(1), heard: r.get::<_, Option<i64>>(5)?.unwrap_or(0), loading, id,
        })
    }
    /// Newest listening first, then the rest by title.
    pub fn all(&self) -> CoreResult<Vec<Book>> {
        let c = self.db.lock().unwrap();
        let mut s = c.prepare("SELECT b.id,b.info,b.kept,p.at,p.finished,p.changed FROM books b LEFT JOIN places p ON p.id=b.id")?;
        let mut v = s.query_map([], |r| self.row(r))?.collect::<Result<Vec<_>, _>>()?;
        v.sort_by(|a, b| b.heard.cmp(&a.heard).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
        Ok(v)
    }
    pub fn book(&self, id: &str) -> CoreResult<Book> {
        let c = self.db.lock().unwrap();
        c.query_row("SELECT b.id,b.info,b.kept,p.at,p.finished,p.changed FROM books b LEFT JOIN places p ON p.id=b.id WHERE b.id=?1", [id], |r| self.row(r)).optional()?.ok_or(CoreError::NotFound("book"))
    }

    fn known(&self, id: &str) -> Option<Detail> {
        let s: Option<String> = self.db.lock().unwrap().query_row("SELECT detail FROM books WHERE id=?1", [id], |r| r.get(0)).optional().ok()??;
        serde_json::from_str(&s?).ok()
    }
    async fn detail(&self, id: &str) -> CoreResult<Detail> {
        if let Some(d) = self.known(id) {
            return Ok(d);
        }
        if !safe(id) {
            return Err(CoreError::NotFound("book"));
        }
        let v = self.get(&format!("/api/items/{id}?expanded=1")).await?;
        let m = &v["media"];
        let mut at = 0;
        let mut files = vec![];
        for t in m["tracks"].as_array().into_iter().flatten() {
            // Inode numbers come as text, from old servers as a number.
            let ino = t["ino"].as_str().map(str::to_string).unwrap_or_else(|| t["ino"].to_string());
            let ext: String = text(&t["metadata"]["ext"]).trim_start_matches('.').to_lowercase().chars().filter(char::is_ascii_alphanumeric).take(5).collect();
            let len = ms(&t["duration"]);
            if !safe(&ino) || len == 0 {
                return Err(CoreError::RemoteData("book files"));
            }
            files.push(File { ino, start_ms: at, ms: len, size: t["metadata"]["size"].as_u64().unwrap_or(0), ext });
            at += len;
        }
        if files.is_empty() {
            return Err(CoreError::NotFound("sound of this book"));
        }
        let mut chapters: Vec<Chapter> = m["chapters"].as_array().into_iter().flatten().map(|c| Chapter { title: text(&c["title"]), start_ms: ms(&c["start"]), end_ms: ms(&c["end"]) }).filter(|c| c.end_ms > c.start_ms).collect();
        if chapters.is_empty() && files.len() > 1 {
            chapters = files.iter().enumerate().map(|(i, f)| Chapter { title: format!("Part {}", i + 1), start_ms: f.start_ms, end_ms: f.start_ms + f.ms }).collect();
        }
        let d = Detail { about: plain(m["metadata"]["description"].as_str().unwrap_or_default()), chapters, files };
        self.db.lock().unwrap().execute("UPDATE books SET detail=?2 WHERE id=?1", params![id, serde_json::to_string(&d).unwrap_or_default()])?;
        Ok(d)
    }
    pub async fn view(&self, id: &str) -> CoreResult<BookView> {
        let d = self.detail(id).await?;
        Ok(BookView { book: self.book(id)?, about: d.about, chapters: d.chapters, files: d.files.iter().map(|f| f.start_ms).collect() })
    }

    /// The cover as the server has it, kept on this device. `id` is a [`Book::cover_url`].
    pub async fn cover(&self, id: &str) -> Option<Vec<u8>> {
        let book = id.strip_prefix(COVER).filter(|b| safe(b))?;
        let file = self.dir.join("covers").join(format!("{book}.jpg"));
        if let Ok(b) = std::fs::read(&file) {
            return Some(b);
        }
        let r = self.ask(reqwest::Method::GET, &format!("/api/items/{book}/cover?width=720&format=jpeg"), None, None).await.ok()?;
        let b = r.bytes().await.ok()?.to_vec();
        if b.len() < 100 {
            return None;
        }
        let _ = std::fs::create_dir_all(self.dir.join("covers")).and_then(|_| std::fs::write(&file, &b));
        Some(b)
    }
    /// A cover that is on this device already.
    pub fn kept_cover(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join("covers").join(format!("{}.jpg", id.strip_prefix(COVER).filter(|b| safe(b))?))).ok()
    }

    // ---- listening -----------------------------------------------------------------------------

    /// The files of a book as queue entries, beginning at `at_ms` or, without it, where any device left off.
    pub async fn start(&self, id: &str, at_ms: Option<u64>) -> CoreResult<Start> {
        if at_ms.is_none() {
            // The place may have moved on another device. Nobody waits long for a server that does not answer.
            let _ = tokio::time::timeout(Duration::from_millis(2500), self.sync()).await;
        }
        self.going_on();
        let d = self.detail(id).await?;
        let b = self.book(id)?;
        let end = d.files.last().map_or(0, |f| f.start_ms + f.ms);
        let mut at = at_ms.unwrap_or(if b.finished { 0 } else { b.at_ms });
        if at + 1000 >= end {
            at = 0;
        }
        let index = d.files.iter().rposition(|f| f.start_ms <= at).unwrap_or(0);
        let many = d.files.len() > 1;
        let tracks = d.files.iter().enumerate().map(|(n, f)| TrackMeta {
            id: track_id(id, n), title: if many { format!("{} · Part {}", b.title, n + 1) } else { b.title.clone() }, duration_s: Some((f.ms / 1000) as u32), artist_name: b.author.clone(), artist_id: None,
            album_id: Some(format!("{PREFIX}{id}")), album_title: Some(b.title.clone()), cover_url: Some(b.cover_url.clone()),
        }).collect();
        Ok(Start { tracks, index, start_ms: at - d.files[index].start_ms })
    }

    fn file_path(&self, id: &str, n: usize, f: &File) -> PathBuf {
        self.dir.join("files").join(id).join(format!("{n}.{}", if f.ext.is_empty() { "audio" } else { &f.ext }))
    }
    pub async fn source(&self, track: &str) -> CoreResult<BookSource> {
        let (id, n) = parts(track).ok_or(CoreError::NotFound("book"))?;
        let d = self.detail(id).await?;
        let f = d.files.get(n).ok_or(CoreError::NotFound("book"))?;
        let p = self.file_path(id, n, f);
        if p.metadata().is_ok_and(|m| f.size == 0 || m.len() == f.size) {
            return Ok(BookSource::File(p));
        }
        // Also renews the key when it has run out, so the player gets one that works.
        self.get("/api/me").await?;
        let k = self.keys.lock().unwrap().clone().ok_or(CoreError::NotAuthenticated)?;
        Ok(BookSource::Server { url: format!("{}/api/items/{id}/file/{}", k.server, f.ino), authorization: format!("Bearer {}", k.access), ext: f.ext.clone() })
    }

    /// The place in the whole book for a place in one of its files.
    pub fn place(&self, track: &str, pos_ms: u64) -> Option<u64> {
        let (id, n) = parts(track)?;
        Some(self.known(id)?.files.get(n)?.start_ms + pos_ms)
    }

    /// The player is here now. Kept at once; [`Books::sync`] sends it.
    pub fn note(&self, track: &str, pos_ms: u64) {
        // The first moment of a file says nothing yet: the jump to the right place may still be coming.
        let Some((id, _)) = parts(track).filter(|_| pos_ms >= 1000 && !self.hold.load(Relaxed)) else { return };
        let (Some(at), Ok(b)) = (self.place(track, pos_ms), self.book(id)) else { return };
        self.keep(id, at, b.duration_ms > 0 && at + END_MS > b.duration_ms, now_ms(), true);
    }
    /// Where a place in the book lies: the number of the file, and the place in it.
    pub fn locate(&self, id: &str, at_ms: u64) -> Option<(usize, u64)> {
        let d = self.known(id)?;
        let end = d.files.last().map_or(0, |f| f.start_ms + f.ms);
        let at = at_ms.min(end.saturating_sub(1000));
        let n = d.files.iter().rposition(|f| f.start_ms <= at)?;
        Some((n, at - d.files[n].start_ms))
    }
    /// Playing goes on after a pause at this place. When another device has gone on meanwhile, the place to jump to.
    pub async fn catch_up(&self, track: &str, pos_ms: u64) -> Option<(usize, u64)> {
        let to = self.newer(track, pos_ms).await;
        self.going_on();
        to
    }
    /// The player pauses here. From now until [`Books::catch_up`] or [`Books::going_on`] its place is not taken.
    pub fn paused(&self, track: &str, pos_ms: u64) {
        self.note(track, pos_ms);
        self.hold.store(true, Relaxed);
    }
    pub fn going_on(&self) {
        self.hold.store(false, Relaxed);
    }
    async fn newer(&self, track: &str, pos_ms: u64) -> Option<(usize, u64)> {
        let (id, _) = parts(track)?;
        let here = self.place(track, pos_ms)?;
        if self.synced.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
            return None;
        }
        let before = self.book(id).ok()?.heard;
        let _ = tokio::time::timeout(Duration::from_millis(2500), self.sync()).await;
        let b = self.book(id).ok()?;
        // Only when the server had something newer: a jump made here during the pause is not another device.
        (b.heard > before && !b.finished && b.at_ms.abs_diff(here) > 3000).then(|| self.locate(id, b.at_ms))?
    }
    /// Something was heard that the server does not know yet.
    pub fn unsent(&self) -> bool {
        self.keys.lock().unwrap().is_some() && self.db.lock().unwrap().query_row("SELECT EXISTS(SELECT 1 FROM places WHERE unsent=1)", [], |r| r.get::<_, bool>(0)).unwrap_or(false)
    }
    /// The server can only be reached in the listener's own network.
    pub fn at_home_only(&self) -> bool {
        let s = self.about("server");
        url::Url::parse(&s).ok().and_then(|u| u.host_str().map(str::to_string)).is_some_and(|h| near(&h) && !h.starts_with("100."))
    }
    /// Time to send the place again while a book plays.
    pub fn due(&self) -> bool {
        self.synced.lock().unwrap().is_none_or(|t| t.elapsed() > Duration::from_secs(30))
    }
    fn keep(&self, id: &str, at: u64, finished: bool, changed: i64, unsent: bool) {
        let _ = self.db.lock().unwrap().execute("INSERT OR REPLACE INTO places VALUES(?1,?2,?3,?4,?5)", params![id, at as i64, finished, changed, unsent]);
    }
    /// Marked by hand. "Not finished" begins the book again.
    pub fn set_finished(&self, id: &str, finished: bool) -> CoreResult<()> {
        let b = self.book(id)?;
        self.keep(id, if finished { b.duration_ms } else { 0 }, finished, now_ms(), true);
        Ok(())
    }

    /// Bring this device and the server to the same places. For each book the later listening counts, whichever side it was on.
    pub async fn sync(&self) -> CoreResult<()> {
        let _turn = self.syncing.lock().await;
        let me = self.get("/api/me").await?;
        let mut there = HashMap::new();
        for p in me["mediaProgress"].as_array().into_iter().flatten().filter(|p| p["episodeId"].is_null()) {
            if let Some(id) = p["libraryItemId"].as_str() {
                there.insert(id.to_string(), (ms(&p["currentTime"]), p["isFinished"] == true, p["lastUpdate"].as_i64().unwrap_or(0)));
            }
        }
        let here: HashMap<String, (u64, bool, i64, bool)> = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT id,at,finished,changed,unsent FROM places")?;
            let v = s.query_map([], |r| Ok((r.get(0)?, (r.get::<_, i64>(1)? as u64, r.get(2)?, r.get(3)?, r.get(4)?))))?.collect::<Result<_, _>>()?;
            v
        };
        for (id, (at, finished, changed)) in &there {
            if here.get(id).is_none_or(|h| *changed > h.2) {
                // Not over something the player has written since we looked.
                let _ = self.db.lock().unwrap().execute(
                    "INSERT INTO places VALUES(?1,?2,?3,?4,0) ON CONFLICT(id) DO UPDATE SET at=?2, finished=?3, changed=?4, unsent=0 WHERE changed<?4",
                    params![id, *at as i64, finished, changed],
                );
            }
        }
        for (id, (at, finished, changed, unsent)) in here {
            if !unsent || !safe(&id) || there.get(&id).is_some_and(|t| t.2 >= changed) {
                continue;
            }
            let total = self.book(&id).map_or(0, |b| b.duration_ms);
            let mut body = json!({ "currentTime": at as f64 / 1000.0, "duration": total as f64 / 1000.0, "progress": if total > 0 { (at as f64 / total as f64).min(1.0) } else { 0.0 }, "lastUpdate": changed });
            // Said outright only when it changes: the server resets the place when a finished book is opened again.
            let was = there.get(&id).is_some_and(|t| t.1);
            if finished != was {
                body["isFinished"] = json!(finished);
            }
            let path = format!("/api/me/progress/{id}");
            match self.ask(reqwest::Method::PATCH, &path, Some(body.to_string()), None).await {
                Ok(_) => {
                    if was && !finished && at > 0 {
                        // Opening it again put it at the beginning; now to where it really is.
                        body.as_object_mut().map(|o| o.remove("isFinished"));
                        self.ask(reqwest::Method::PATCH, &path, Some(body.to_string()), None).await?;
                    }
                }
                // The book is no longer on the server: nothing to send any more.
                Err(CoreError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
            self.db.lock().unwrap().execute("UPDATE places SET unsent=0 WHERE id=?1 AND changed=?2", params![id, changed])?;
        }
        *self.synced.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    // ---- copies on this device -----------------------------------------------------------------

    /// Fetch the whole book. Goes on where it stopped; returns when all is there, when it was cancelled, or with an error.
    pub async fn download(&self, id: &str) -> CoreResult<()> {
        let d = self.detail(id).await?;
        let load = Arc::new(Load::default());
        load.total.store(d.files.iter().map(|f| f.size).sum(), Relaxed);
        {
            let mut l = self.loads.lock().unwrap();
            if l.contains_key(id) {
                return Ok(());
            }
            l.insert(id.into(), load.clone());
        }
        let r = self.fetch(id, &d, &load).await;
        self.loads.lock().unwrap().remove(id);
        if load.stop.load(Relaxed) {
            return self.remove(id);
        }
        r?;
        self.db.lock().unwrap().execute("UPDATE books SET kept=1 WHERE id=?1", [id])?;
        let _ = self.cover(&format!("{COVER}{id}")).await;
        Ok(())
    }
    async fn fetch(&self, id: &str, d: &Detail, load: &Load) -> CoreResult<()> {
        let disk = |_| CoreError::DiskFull;
        std::fs::create_dir_all(self.dir.join("files").join(id)).map_err(disk)?;
        let mut before = 0;
        for (n, f) in d.files.iter().enumerate() {
            let to = self.file_path(id, n, f);
            let len = |p: &Path| p.metadata().map_or(0, |m| m.len());
            if !(to.is_file() && (f.size == 0 || len(&to) == f.size)) {
                let part = to.with_extension("part");
                let mut have = len(&part);
                if f.size > 0 && have > f.size {
                    let _ = std::fs::remove_file(&part);
                    have = 0;
                }
                if f.size == 0 || have < f.size {
                    let mut r = self.ask(reqwest::Method::GET, &format!("/api/items/{id}/file/{}", f.ino), None, (have > 0).then_some(have)).await?;
                    if have > 0 && r.status().as_u16() != 206 {
                        have = 0; // the whole file again
                    }
                    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(have > 0).truncate(have == 0).open(&part).map_err(disk)?;
                    while let Some(b) = r.chunk().await.map_err(|_| self.away())? {
                        if load.stop.load(Relaxed) {
                            return Ok(());
                        }
                        out.write_all(&b).map_err(disk)?;
                        have += b.len() as u64;
                        load.done.store(before + have, Relaxed);
                    }
                    out.sync_all().map_err(disk)?;
                }
                if f.size > 0 && len(&part) != f.size {
                    return Err(CoreError::Network);
                }
                std::fs::rename(&part, &to).map_err(disk)?;
            }
            before += f.size;
            load.done.store(before, Relaxed);
        }
        Ok(())
    }
    /// Stop a download or take the copy off this device. The place in the book stays.
    pub fn remove(&self, id: &str) -> CoreResult<()> {
        if let Some(l) = self.loads.lock().unwrap().get(id) {
            l.stop.store(true, Relaxed);
            return Ok(()); // the download cleans up after itself
        }
        if safe(id) {
            let _ = std::fs::remove_dir_all(self.dir.join("files").join(id));
        }
        self.db.lock().unwrap().execute("UPDATE books SET kept=0 WHERE id=?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "books_tests.rs"]
mod tests;
