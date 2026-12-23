//! The user's own music files. A library of its own beside YouTube Music's, that hands out the same types, so queue, player, lyrics and
//! pages treat both alike. Files are only ever read: nothing here writes to, moves or deletes them.
//!
//! What is known about the files is kept in `local.db` next to the app's database and held in memory. Names come from the tags. Where
//! they are missing, the folder is the album and the folder above it the artist, which is how most people sort files by hand.

use crate::domain::{AlbumMeta, ArtistMeta, PlaylistMeta, SearchResults, TrackMeta};
use crate::error::{CoreError, CoreResult};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::PictureType;
use lofty::tag::{Accessor, ItemKey};
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Every ID of this library starts with this. YouTube IDs never contain a colon.
pub const PREFIX: &str = "local:";
#[cfg(not(target_os = "android"))]
const EXT: &[&str] = &["mp3", "flac", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wav", "aif", "aiff", "wv"];
/// Android's player has no reader for AIFF and WavPack.
#[cfg(target_os = "android")]
const EXT: &[&str] = &["mp3", "flac", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wav"];
const PICTURES: [&str; 6] = ["cover", "folder", "front", "album", "albumart", "artwork"];
/// Liked own songs, as a playlist that cannot be edited.
pub const LIKED: &str = "local:pl:liked";
const UNKNOWN: &str = "Unknown artist";
const VARIOUS: &str = "Various artists";

pub fn is_local(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// Same input, same ID, on every run (FNV-1a).
fn hash(s: &str) -> String {
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}
fn norm(s: &str) -> String {
    let w = crate::find::words(s).join(" ");
    if w.is_empty() { s.trim().to_lowercase() } else { w }
}
fn id(kind: &str, key: &str) -> String {
    format!("{PREFIX}{kind}:{}", hash(key))
}

#[derive(Clone, Debug, PartialEq)]
struct Song {
    path: PathBuf,
    mtime: i64,
    size: i64,
    title: String,
    artist: String,
    album: String,
    album_artist: String,
    genre: String,
    year: Option<u16>,
    disc: u32,
    no: u32,
    ms: u64,
    /// 1 = a picture in the file, 2 = one lying in its folder.
    picture: u8,
    // worked out from all songs together
    id: String,
    album_id: Option<String>,
    by: String,
}

impl Song {
    fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }
    fn meta(&self) -> TrackMeta {
        TrackMeta {
            id: self.id.clone(),
            title: self.title.clone(),
            duration_s: (self.ms > 0).then_some((self.ms / 1000) as u32),
            artist_name: self.artist.clone(),
            artist_id: (self.by != UNKNOWN || self.artist != UNKNOWN).then(|| id("ar", &norm(if self.artist == UNKNOWN { &self.by } else { &self.artist }))),
            album_id: self.album_id.clone(),
            album_title: self.album_id.as_ref().map(|_| self.album.clone()),
            cover_url: (self.picture > 0).then(|| self.id.replacen("local:t:", "local:cover:", 1)),
        }
    }
}

/// `CD1`, `Disc 2`: part of the album in the folder above.
fn disc_folder(name: &str) -> Option<u32> {
    let n = name.to_lowercase();
    let rest = ["cd", "disc", "disk"].iter().find_map(|p| n.strip_prefix(p))?;
    rest.trim_matches([' ', '-', '_', '.']).parse().ok()
}

/// "07 - Song", "1-07 Song", "07. Song": disc, number, and the rest.
fn numbered(name: &str) -> (Option<u32>, Option<u32>, &str) {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let n = digits(name);
    if n == 0 || n > 3 {
        return (None, None, name);
    }
    let (first, rest) = name.split_at(n);
    if n <= 2 {
        if let Some(r) = rest.strip_prefix('-') {
            let m = digits(r);
            if m == 2 && r[m..].starts_with([' ', '.', '-', '_']) {
                return (first.parse().ok(), r[..m].parse().ok(), r[m..].trim_start_matches([' ', '.', '-', '_']));
            }
        }
    }
    let cut = rest.trim_start_matches([' ', '.', '-', '_', ')']);
    // "99 Luftballons" is a title: a number needs a mark or a leading zero.
    if cut.is_empty() || cut.len() == rest.len() || (rest.starts_with(' ') && !rest.trim_start().starts_with('-') && !first.starts_with('0')) {
        return (None, None, name);
    }
    (None, first.parse().ok(), cut)
}

/// "Equinox (1975)", "1975 - Equinox", "Styx - Equinox [FLAC]": artist, album and year from a folder's name.
fn folder_name(name: &str) -> (Option<String>, String, Option<u16>) {
    let year = |s: &str| (s.len() == 4).then(|| s.parse::<u16>().ok()).flatten().filter(|y| (1900..2100).contains(y));
    let (mut s, mut y) = (name.trim().to_string(), None);
    while let Some(i) = s.rfind(['(', '[']).filter(|_| s.ends_with([')', ']'])) {
        let inner = s[i + 1..s.len() - 1].trim().to_string();
        let format = ["flac", "mp3", "320", "v0", "web", "cd", "vinyl", "24", "16"].iter().any(|f| inner.to_lowercase().starts_with(f));
        match year(&inner) {
            Some(v) => y = y.or(Some(v)),
            None if format => {}
            None => break,
        }
        s = s[..i].trim().to_string();
    }
    let mut parts: Vec<&str> = s.split(" - ").map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.len() > 1 {
        if let Some(i) = parts.iter().position(|p| year(p).is_some()) {
            y = y.or(year(parts[i]));
            parts.remove(i);
        }
    }
    match parts.len() {
        0 => (None, name.trim().into(), y),
        1 => (None, parts[0].into(), y),
        _ => (Some(parts[0].into()), parts[1..].join(" - "), y),
    }
}

/// Names from where the file lies, for what the tags do not say.
fn from_place(path: &Path, root: &Path) -> Song {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = path.file_stem().map(|n| n.to_string_lossy().replace('_', " ")).unwrap_or_default();
    let (mut disc, no, rest) = numbered(stem.trim());
    let mut dir = path.parent().unwrap_or(root).to_path_buf();
    if dir != root {
        if let Some(d) = disc_folder(&name(&dir)) {
            disc = disc.or(Some(d));
            dir = dir.parent().unwrap_or(root).to_path_buf();
        }
    }
    let (mut artist, mut album, mut year) = (None, String::new(), None);
    if dir != root {
        let (a, b, y) = folder_name(&name(&dir));
        (album, year) = (b, y);
        artist = a.or_else(|| dir.parent().filter(|p| *p != root && p.starts_with(root)).map(name));
    }
    let mut title = rest.trim().to_string();
    // "Artist - Title" for loose files, and in album folders when the artist is the same.
    if let Some((a, t)) = rest.split_once(" - ") {
        if artist.as_deref().is_none_or(|x| norm(x) == norm(a)) {
            artist = Some(a.trim().into());
            title = t.trim().into();
        }
    }
    let artist = artist.unwrap_or_else(|| UNKNOWN.into());
    Song {
        path: path.into(), mtime: 0, size: 0, title: if title.is_empty() { stem } else { title }, album, album_artist: String::new(), artist, genre: String::new(), year,
        disc: disc.unwrap_or(0), no: no.unwrap_or(0), ms: 0, picture: 0, id: String::new(), album_id: None, by: String::new(),
    }
}

/// Everything about one file. `None`: not something that can be played.
fn read(path: &Path, root: &Path) -> Option<Song> {
    let mut s = from_place(path, root);
    // A damaged or odd tag must not hide the file: it stays with the names from its place.
    let Ok(f) = lofty::probe::Probe::open(path).ok()?.read() else { return Some(s) };
    s.ms = f.properties().duration().as_millis() as u64;
    for t in f.primary_tag().into_iter().chain(f.tags()) {
        let text = |v: Option<std::borrow::Cow<'_, str>>| v.map(|v| v.trim().trim_matches('\0').to_string()).filter(|v| !v.is_empty());
        let item = |k: ItemKey| text(t.get_string(k).map(Into::into));
        if let Some(v) = text(t.title()) { s.title = v }
        if let Some(v) = text(t.artist()) { s.artist = v }
        if let Some(v) = text(t.album()) { s.album = v }
        if let Some(v) = item(ItemKey::AlbumArtist) { s.album_artist = v }
        if let Some(v) = text(t.genre()) { s.genre = v }
        if let Some(v) = item(ItemKey::RecordingDate).or(item(ItemKey::Year)).and_then(|v| v.get(..4)?.parse().ok()) { s.year = Some(v) }
        if let Some(v) = t.track().filter(|v| *v > 0) { s.no = v }
        if let Some(v) = t.disk().filter(|v| *v > 0) { s.disc = v }
        s.picture |= !t.pictures().is_empty() as u8;
        if t.title().is_some() {
            break; // the main tag is enough; older ones in the same file often hold shortened names
        }
    }
    Some(s)
}

/// Group into albums. Tagged albums belong together by album artist, or by folder when none is given (a compilation has many artists).
fn group(songs: &mut [Song], roots: &[PathBuf]) {
    let place = |s: &Song| {
        let d = s.folder();
        let up = d.file_name().is_some_and(|n| disc_folder(&n.to_string_lossy()).is_some()) && !roots.iter().any(|r| r == d);
        (if up { d.parent().unwrap_or(d) } else { d }).to_path_buf()
    };
    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, s) in songs.iter_mut().enumerate() {
        s.id = id("t", &s.path.to_string_lossy());
        if !s.album.trim().is_empty() {
            let owner = if s.album_artist.is_empty() { place(s).to_string_lossy().into_owned() } else { norm(&s.album_artist) };
            groups.entry(format!("{}\u{1}{owner}", norm(&s.album))).or_default().push(i);
        } else {
            s.by = s.artist.clone();
        }
    }
    for (key, list) in groups {
        let first = |f: fn(&Song) -> &String| list.iter().map(|&i| f(&songs[i])).find(|v| !v.is_empty()).cloned();
        // Whoever made most of it: one odd or damaged file does not turn an album into a compilation.
        let mut count: HashMap<String, (usize, usize)> = HashMap::new();
        for &i in &list {
            count.entry(norm(&lead(&songs[i].artist))).or_insert((0, i)).0 += 1;
        }
        let most = count.values().max_by_key(|c| (c.0, usize::MAX - c.1)).copied().unwrap_or((0, list[0]));
        let by = first(|s| &s.album_artist).unwrap_or_else(|| if most.0 * 10 >= list.len() * 7 { whole(&list.iter().map(|&i| songs[i].artist.as_str()).filter(|a| norm(&lead(a)) == norm(&lead(&songs[most.1].artist))).collect::<Vec<_>>()) } else { VARIOUS.into() });
        let year = list.iter().filter_map(|&i| songs[i].year).min();
        for &i in &list {
            songs[i].by = by.clone();
            songs[i].album_id = Some(id("al", &key));
            songs[i].year = year.or(songs[i].year);
        }
    }
    songs.sort_by(|a, b| (norm(&a.by), a.year, norm(&a.album), &a.album_id, a.disc.max(1), a.no, &a.path).cmp(&(norm(&b.by), b.year, norm(&b.album), &b.album_id, b.disc.max(1), b.no, &b.path)));
}

/// One name for the same artist written in several ways: as it is when all agree ("Earth, Wind & Fire"), else the first part.
fn whole(names: &[&str]) -> String {
    if names.iter().all(|n| norm(n) == norm(names[0])) { names[0].to_string() } else { lead(names[0]) }
}

/// The first of several: "Styx feat. X" and "Styx & Y" are Styx.
fn lead(a: &str) -> String {
    let l = a.to_lowercase();
    let marks = [" feat", " ft.", " ft ", " featuring", " & ", ", ", "; ", " x ", " with "];
    let cut = marks.iter().filter_map(|m| l.find(m)).filter(|i| *i > 0 && a.is_char_boundary(*i)).min().unwrap_or(a.len());
    a[..cut].trim().to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Folder {
    pub path: String,
    pub name: String,
    /// Songs in it and below.
    pub songs: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FolderView {
    pub path: String,
    pub name: String,
    /// The folder above, unless this is one the user chose.
    pub up: Option<String>,
    pub folders: Vec<Folder>,
    pub tracks: Vec<TrackMeta>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub scanning: bool,
    /// Files looked at in this scan.
    pub done: usize,
    pub songs: usize,
    pub albums: usize,
    pub roots: Vec<String>,
    /// Chosen folders that cannot be reached now, such as an unplugged drive. Their songs are kept.
    pub missing: Vec<String>,
}

pub struct LocalLyrics {
    pub timed: Vec<crate::lyrics_sync::TimedLine>,
    pub text: String,
}

pub struct Local {
    db: Mutex<Connection>,
    all: RwLock<Arc<Vec<Song>>>,
    scanning: AtomicBool,
    again: AtomicBool,
    done: AtomicUsize,
}

fn db_err(e: rusqlite::Error) -> CoreError {
    e.into()
}
const NOT_FOUND: fn() -> CoreError = || CoreError::NotFound("local file");

impl Local {
    pub fn open(file: &Path) -> CoreResult<Self> {
        let c = Connection::open(file).map_err(db_err)?;
        c.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS roots(path TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS songs(path TEXT PRIMARY KEY, mtime INTEGER, size INTEGER, title TEXT, artist TEXT, album TEXT, album_artist TEXT, genre TEXT, year INTEGER,
                disc INTEGER, no INTEGER, ms INTEGER, picture INTEGER);
             CREATE TABLE IF NOT EXISTS likes(id TEXT PRIMARY KEY, at INTEGER);
             CREATE TABLE IF NOT EXISTS lists(id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS list_songs(entry INTEGER PRIMARY KEY AUTOINCREMENT, list INTEGER NOT NULL REFERENCES lists(id) ON DELETE CASCADE, song TEXT NOT NULL, pos INTEGER NOT NULL);",
        )
        .map_err(db_err)?;
        let me = Self { db: Mutex::new(c), all: RwLock::default(), scanning: AtomicBool::new(false), again: AtomicBool::new(false), done: AtomicUsize::new(0) };
        me.load()?;
        Ok(me)
    }

    fn songs(&self) -> Arc<Vec<Song>> {
        self.all.read().unwrap().clone()
    }

    pub fn roots(&self) -> CoreResult<Vec<PathBuf>> {
        let c = self.db.lock().unwrap();
        let mut s = c.prepare("SELECT path FROM roots ORDER BY path").map_err(db_err)?;
        let v = s.query_map([], |r| r.get::<_, String>(0)).map_err(db_err)?.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
        Ok(v.into_iter().map(PathBuf::from).collect())
    }

    /// Add a folder. One inside another chosen one adds nothing; one around others takes their place.
    pub fn add_root(&self, path: &Path) -> CoreResult<()> {
        if !path.is_dir() {
            return Err(CoreError::InvalidInput("not a folder"));
        }
        let old = self.roots()?;
        if old.iter().any(|r| path.starts_with(r)) {
            return Ok(());
        }
        let c = self.db.lock().unwrap();
        for r in old.iter().filter(|r| r.starts_with(path)) {
            c.execute("DELETE FROM roots WHERE path=?1", [r.to_string_lossy()]).map_err(db_err)?;
        }
        c.execute("INSERT OR IGNORE INTO roots(path) VALUES(?1)", [path.to_string_lossy()]).map_err(db_err)?;
        Ok(())
    }

    /// Stop showing a folder. The files stay where they are.
    pub fn remove_root(&self, path: &Path) -> CoreResult<()> {
        self.db.lock().unwrap().execute("DELETE FROM roots WHERE path=?1", [path.to_string_lossy()]).map_err(db_err)?;
        self.load()
    }

    pub fn status(&self) -> Status {
        let (all, roots) = (self.songs(), self.roots().unwrap_or_default());
        let text = |r: &PathBuf| r.to_string_lossy().into_owned();
        Status {
            scanning: self.scanning.load(Ordering::Relaxed), done: self.done.load(Ordering::Relaxed), songs: all.len(),
            albums: all.iter().filter_map(|s| s.album_id.as_ref()).collect::<HashSet<_>>().len(),
            missing: roots.iter().filter(|r| !r.is_dir()).map(text).collect(), roots: roots.iter().map(text).collect(),
        }
    }

    /// Read the stored list into memory, without songs outside the chosen folders.
    fn load(&self) -> CoreResult<()> {
        let roots = self.roots()?;
        let mut v: Vec<Song> = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT path,mtime,size,title,artist,album,album_artist,genre,year,disc,no,ms,picture FROM songs").map_err(db_err)?;
            let rows = s.query_map([], |r| {
                Ok(Song {
                    path: r.get::<_, String>(0)?.into(), mtime: r.get(1)?, size: r.get(2)?, title: r.get(3)?, artist: r.get(4)?, album: r.get(5)?, album_artist: r.get(6)?, genre: r.get(7)?,
                    year: r.get(8)?, disc: r.get(9)?, no: r.get(10)?, ms: r.get::<_, i64>(11)? as u64, picture: r.get(12)?, id: String::new(), album_id: None, by: String::new(),
                })
            });
            let rows = rows.map_err(db_err)?.collect::<Result<Vec<_>, _>>().map_err(db_err)?;
            rows
        };
        v.retain(|s| roots.iter().any(|r| s.path.starts_with(r)));
        group(&mut v, &roots);
        *self.all.write().unwrap() = Arc::new(v);
        Ok(())
    }

    /// Bring the list up to date. Only new and changed files are read. Blocking; a second call while one runs makes that one go round again.
    pub fn scan(&self) -> CoreResult<()> {
        if self.scanning.swap(true, Ordering::SeqCst) {
            self.again.store(true, Ordering::SeqCst);
            return Ok(());
        }
        let mut r = Ok(());
        loop {
            self.again.store(false, Ordering::SeqCst);
            self.done.store(0, Ordering::Relaxed);
            r = r.and(self.scan_once());
            if r.is_err() || !self.again.load(Ordering::SeqCst) {
                break;
            }
        }
        self.scanning.store(false, Ordering::SeqCst);
        r
    }

    fn scan_once(&self) -> CoreResult<()> {
        let roots = self.roots()?;
        let mut files = Vec::new();
        let mut pictured: HashSet<PathBuf> = HashSet::new();
        let mut complete: Vec<PathBuf> = Vec::new();
        for r in &roots {
            // A folder that cannot be listed says nothing about its files: they are kept.
            if walk(r, &mut files, &mut pictured) {
                complete.push(r.clone());
            }
        }
        let old: HashMap<PathBuf, (i64, i64)> = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT path,mtime,size FROM songs").map_err(db_err)?;
            let rows = s.query_map([], |r| Ok((PathBuf::from(r.get::<_, String>(0)?), (r.get(1)?, r.get(2)?)))).map_err(db_err)?;
            let rows = rows.collect::<Result<_, _>>().map_err(db_err)?;
            rows
        };
        let seen: HashSet<&PathBuf> = files.iter().map(|f| &f.0).collect();
        let gone: Vec<&PathBuf> = old.keys().filter(|p| !seen.contains(p) && (complete.iter().any(|r| p.starts_with(r)) || !roots.iter().any(|r| p.starts_with(r)))).collect();
        let fresh: Vec<&(PathBuf, i64, i64, PathBuf)> = files.iter().filter(|f| old.get(&f.0) != Some(&(f.1, f.2))).collect();
        self.done.store(files.len() - fresh.len(), Ordering::Relaxed);
        if !gone.is_empty() {
            let c = self.db.lock().unwrap();
            for p in &gone {
                c.execute("DELETE FROM songs WHERE path=?1", [p.to_string_lossy()]).map_err(db_err)?;
            }
        }
        // Several at once: most of the time goes into opening files. In portions, so a large collection fills up while it is read.
        for part in fresh.chunks(400) {
            let found = Mutex::new(Vec::with_capacity(part.len()));
            let next = AtomicUsize::new(0);
            std::thread::scope(|t| {
                for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6)) {
                    t.spawn(|| {
                        while let Some((path, mtime, size, root)) = part.get(next.fetch_add(1, Ordering::Relaxed)) {
                            // A reader that fails on one odd file must not end the scan.
                            let song = std::panic::catch_unwind(|| read(path, root)).ok().flatten();
                            if let Some(mut s) = song {
                                (s.mtime, s.size) = (*mtime, *size);
                                found.lock().unwrap().push(s);
                            }
                            self.done.fetch_add(1, Ordering::Relaxed);
                        }
                    });
                }
            });
            let mut c = self.db.lock().unwrap();
            let tx = c.transaction().map_err(db_err)?;
            for s in found.into_inner().unwrap() {
                tx.execute(
                    "INSERT OR REPLACE INTO songs(path,mtime,size,title,artist,album,album_artist,genre,year,disc,no,ms,picture) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                    params![s.path.to_string_lossy(), s.mtime, s.size, s.title, s.artist, s.album, s.album_artist, s.genre, s.year, s.disc, s.no, s.ms as i64, s.picture],
                )
                .map_err(db_err)?;
            }
            tx.commit().map_err(db_err)?;
            drop(c);
            self.load()?;
        }
        // A picture may have been put into a folder, or taken out, without the songs changing.
        let mut changed = fresh.is_empty() && !gone.is_empty();
        {
            let near = |p: &Path| p.parent().is_some_and(|d| pictured.contains(d) || d.file_name().is_some_and(|n| disc_folder(&n.to_string_lossy()).is_some()) && d.parent().is_some_and(|u| pictured.contains(u)));
            let mut c = self.db.lock().unwrap();
            let have: Vec<(String, u8)> = {
                let mut s = c.prepare("SELECT path,picture FROM songs").map_err(db_err)?;
                let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db_err)?.collect::<Result<_, _>>().map_err(db_err)?;
                rows
            };
            let tx = c.transaction().map_err(db_err)?;
            for (p, old) in have {
                let path = Path::new(&p);
                let now = old & 1 | (near(path) as u8) << 1;
                if now != old && complete.iter().any(|r| path.starts_with(r)) {
                    tx.execute("UPDATE songs SET picture=?2 WHERE path=?1", params![p, now]).map_err(db_err)?;
                    changed = true;
                }
            }
            tx.commit().map_err(db_err)?;
        }
        if changed {
            self.load()?;
        }
        Ok(())
    }

    // ---- what the pages show ----------------------------------------------------------------

    fn album_of(list: &[&Song]) -> AlbumMeta {
        let s = list[0];
        let cover = list.iter().find(|s| s.picture > 0).unwrap_or(&s);
        AlbumMeta {
            id: s.album_id.clone().unwrap_or_default(), playlist_id: None, title: s.album.clone(), artist_name: s.by.clone(),
            artist_id: (s.by != VARIOUS && s.by != UNKNOWN).then(|| id("ar", &norm(&s.by))), year: list.iter().find_map(|s| s.year), cover_url: cover.meta().cover_url,
        }
    }
    fn albums_in<'a>(songs: impl Iterator<Item = &'a Song>) -> Vec<AlbumMeta> {
        let mut order = Vec::new();
        let mut by: HashMap<&str, Vec<&Song>> = HashMap::new();
        for s in songs {
            let Some(a) = s.album_id.as_deref() else { continue };
            by.entry(a).or_insert_with(|| { order.push(a); vec![] }).push(s);
        }
        order.into_iter().map(|a| Self::album_of(&by[a])).collect()
    }

    pub fn albums(&self) -> Vec<AlbumMeta> {
        Self::albums_in(self.songs().iter())
    }
    pub fn tracks(&self) -> Vec<TrackMeta> {
        let mut v: Vec<TrackMeta> = self.songs().iter().map(Song::meta).collect();
        v.sort_by_cached_key(|t| norm(&t.title));
        v
    }
    /// Album artists; who only appears on compilations is found through search.
    pub fn artists(&self) -> Vec<ArtistMeta> {
        let all = self.songs();
        let mut v: BTreeMap<String, ArtistMeta> = BTreeMap::new();
        for s in all.iter().filter(|s| s.by != VARIOUS && s.by != UNKNOWN) {
            let k = norm(&s.by);
            let e = v.entry(k.clone()).or_insert_with(|| ArtistMeta { id: id("ar", &k), name: s.by.clone(), avatar_url: s.meta().cover_url });
            if e.avatar_url.is_none() {
                e.avatar_url = s.meta().cover_url;
            }
        }
        v.into_values().collect()
    }
    pub fn album(&self, album: &str) -> CoreResult<(AlbumMeta, Vec<TrackMeta>)> {
        let all = self.songs();
        let v: Vec<&Song> = all.iter().filter(|s| s.album_id.as_deref() == Some(album)).collect();
        if v.is_empty() {
            return Err(NOT_FOUND());
        }
        Ok((Self::album_of(&v), v.iter().map(|s| s.meta()).collect()))
    }
    pub fn artist(&self, artist: &str) -> CoreResult<(ArtistMeta, Vec<TrackMeta>, Vec<AlbumMeta>)> {
        let all = self.songs();
        let is = |n: &str| id("ar", &norm(n)) == artist;
        let v: Vec<&Song> = all.iter().filter(|s| is(&s.by) || is(&s.artist)).collect();
        let first = v.first().ok_or_else(NOT_FOUND)?;
        let name = if is(&first.by) { &first.by } else { &first.artist };
        let cover = v.iter().find(|s| s.picture > 0).unwrap_or(first).meta().cover_url;
        Ok((ArtistMeta { id: artist.into(), name: name.clone(), avatar_url: cover }, v.iter().map(|s| s.meta()).collect(), Self::albums_in(v.iter().copied())))
    }

    /// The files as they are sorted on disk. No path = the chosen folders. Only folders with music in them are shown.
    pub fn folder(&self, path: Option<&str>) -> CoreResult<FolderView> {
        let (all, roots) = (self.songs(), self.roots()?);
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned());
        let count = |p: &Path| all.iter().filter(|s| s.path.starts_with(p)).count();
        let show = |p: &Path| Folder { path: p.to_string_lossy().into_owned(), name: name(p), songs: count(p) };
        let Some(path) = path.map(PathBuf::from) else {
            return Ok(FolderView { name: "Folders".into(), folders: roots.iter().map(|r| show(r)).collect(), ..Default::default() });
        };
        let root = roots.iter().find(|r| path.starts_with(r)).ok_or_else(NOT_FOUND)?;
        let mut below: BTreeMap<String, PathBuf> = BTreeMap::new();
        for s in all.iter() {
            if let Some(d) = s.folder().strip_prefix(&path).ok().and_then(|r| r.components().next()) {
                let d = path.join(d);
                below.insert(name(&d).to_lowercase(), d);
            }
        }
        let mut here: Vec<&Song> = all.iter().filter(|s| s.folder() == path).collect();
        here.sort_by_key(|s| (s.disc.max(1), s.no, s.path.clone()));
        Ok(FolderView {
            path: path.to_string_lossy().into_owned(), name: name(&path), up: (path != *root).then(|| path.parent().map(|p| p.to_string_lossy().into_owned())).flatten(),
            folders: below.values().map(|p| show(p)).collect(), tracks: here.iter().map(|s| s.meta()).collect(),
        })
    }
    /// Every song in a folder and below it, in order.
    pub fn below(&self, path: &str) -> Vec<TrackMeta> {
        let all = self.songs();
        let mut v: Vec<&Song> = all.iter().filter(|s| s.path.starts_with(path)).collect();
        v.sort_by_key(|s| (s.folder().to_path_buf(), s.disc.max(1), s.no, s.path.clone()));
        v.iter().map(|s| s.meta()).collect()
    }

    pub fn search(&self, query: &str, limit: usize) -> SearchResults {
        use crate::find::best;
        SearchResults {
            tracks: best(query, self.songs().iter().map(Song::meta).collect(), limit, |t: &TrackMeta| vec![&t.title, &t.artist_name, t.album_title.as_deref().unwrap_or("")]),
            albums: best(query, self.albums(), limit, |a: &AlbumMeta| vec![&a.title, &a.artist_name]),
            artists: best(query, self.artists(), limit, |a: &ArtistMeta| vec![&a.name]),
            playlists: best(query, self.lists().unwrap_or_default(), limit, |p: &PlaylistMeta| vec![&p.title]),
            top: None,
        }
    }

    /// Own songs that go with this one: the same artist first, then the same genre, then the rest, each in a new order every time.
    pub fn similar(&self, track: &str, limit: usize) -> Vec<TrackMeta> {
        let all = self.songs();
        let Some(me) = all.iter().find(|s| s.id == track) else { return vec![] };
        let mut rng = crate::queue::Rng::from_system();
        let mut groups: [Vec<&Song>; 3] = Default::default();
        for s in all.iter().filter(|s| s.id != track) {
            let g = if norm(&s.by) == norm(&me.by) || norm(&s.artist) == norm(&me.artist) { 0 } else if !me.genre.is_empty() && norm(&s.genre) == norm(&me.genre) { 1 } else { 2 };
            groups[g].push(s);
        }
        groups.iter_mut().for_each(|g| crate::queue::fisher_yates(&mut rng, g));
        // Not only one artist, when there is more.
        let few = limit.div_ceil(3).max(4);
        let rest = groups[0].split_off(few.min(groups[0].len()));
        groups.iter().flatten().chain(&rest).take(limit).map(|s| s.meta()).collect()
    }

    // ---- one file ---------------------------------------------------------------------------

    fn with<T>(&self, track: &str, f: impl FnOnce(&Song) -> T) -> Option<T> {
        let key = track.replacen("local:cover:", "local:t:", 1);
        self.songs().iter().find(|s| s.id == key).map(f)
    }
    pub fn track(&self, track: &str) -> Option<TrackMeta> {
        self.with(track, Song::meta)
    }
    pub fn path(&self, track: &str) -> Option<PathBuf> {
        self.with(track, |s| s.path.clone())
    }
    /// The picture in the file, else one lying in its folder.
    pub fn cover(&self, track: &str) -> Option<Vec<u8>> {
        let (path, inside) = self.with(track, |s| (s.path.clone(), s.picture))?;
        if inside & 1 > 0 {
            if let Some(f) = lofty::probe::Probe::open(&path).ok().and_then(|p| p.read().ok()) {
                let all: Vec<_> = f.tags().iter().flat_map(|t| t.pictures()).collect();
                if let Some(p) = all.iter().find(|p| p.pic_type() == PictureType::CoverFront).or(all.first()) {
                    return Some(p.data().to_vec());
                }
            }
        }
        let dir = path.parent()?;
        let up = dir.file_name().filter(|n| disc_folder(&n.to_string_lossy()).is_some()).and(dir.parent());
        let found = [Some(dir), up].into_iter().flatten().find_map(|d| std::fs::read(folder_picture(d)?).ok());
        found
    }
    /// Lyrics from an `.lrc` file of the same name, else from the tags.
    pub fn lyrics(&self, track: &str) -> Option<LocalLyrics> {
        let path = self.path(track)?;
        let beside = ["lrc", "LRC"].iter().find_map(|e| std::fs::read(path.with_extension(e)).ok()).map(|b| String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string());
        let text = beside.or_else(|| {
            let f = lofty::probe::Probe::open(&path).ok()?.read().ok()?;
            f.tags().iter().find_map(|t| t.get_string(ItemKey::Lyrics).or(t.get_string(ItemKey::UnsyncLyrics)).map(str::to_string)).filter(|s| !s.trim().is_empty())
        })?;
        Some(LocalLyrics { timed: crate::lyrics_sync::parse_lrc(&text), text })
    }

    // ---- likes and playlists of own files ----------------------------------------------------

    pub fn set_liked(&self, track: &str, liked: bool) -> CoreResult<()> {
        let c = self.db.lock().unwrap();
        if liked { c.execute("INSERT OR IGNORE INTO likes(id,at) VALUES(?1,strftime('%s','now'))", [track]) } else { c.execute("DELETE FROM likes WHERE id=?1", [track]) }.map_err(db_err)?;
        Ok(())
    }
    pub fn liked(&self) -> CoreResult<Vec<TrackMeta>> {
        let ids: Vec<String> = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT id FROM likes ORDER BY at DESC, rowid DESC").map_err(db_err)?;
            let v = s.query_map([], |r| r.get(0)).map_err(db_err)?.collect::<Result<_, _>>().map_err(db_err)?;
            v
        };
        Ok(self.metas(&ids).into_iter().flatten().collect())
    }
    fn metas(&self, ids: &[String]) -> Vec<Option<TrackMeta>> {
        let all = self.songs();
        let by: HashMap<&str, &Song> = all.iter().map(|s| (s.id.as_str(), s)).collect();
        ids.iter().map(|i| by.get(i.as_str()).map(|s| s.meta())).collect()
    }

    fn list_no(list: &str) -> CoreResult<i64> {
        list.strip_prefix("local:pl:").and_then(|n| n.parse().ok()).ok_or_else(NOT_FOUND)
    }
    pub fn lists(&self) -> CoreResult<Vec<PlaylistMeta>> {
        let (rows, mut within): (Vec<(i64, String)>, HashMap<i64, Vec<String>>) = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT id,title FROM lists ORDER BY title COLLATE NOCASE").map_err(db_err)?;
            let v = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db_err)?.collect::<Result<_, _>>().map_err(db_err)?;
            let mut s = c.prepare("SELECT list,song FROM list_songs ORDER BY list,pos").map_err(db_err)?;
            let mut w: HashMap<i64, Vec<String>> = HashMap::new();
            for r in s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db_err)? {
                let (l, song) = r.map_err(db_err)?;
                w.entry(l).or_default().push(song);
            }
            (v, w)
        };
        // The first song that has a picture gives it to the playlist.
        let covers: HashMap<String, String> = self.songs().iter().filter_map(|s| Some((s.id.clone(), s.meta().cover_url?))).collect();
        Ok(rows
            .into_iter()
            .map(|(n, title)| {
                let songs = within.remove(&n).unwrap_or_default();
                PlaylistMeta { id: format!("local:pl:{n}"), title, thumbnail_url: songs.iter().find_map(|s| covers.get(s).cloned()), track_count: Some(songs.len() as u64), owned: true }
            })
            .collect())
    }
    pub fn create_list(&self, title: &str) -> CoreResult<String> {
        let c = self.db.lock().unwrap();
        c.execute("INSERT INTO lists(title) VALUES(?1)", [title.trim()]).map_err(db_err)?;
        Ok(format!("local:pl:{}", c.last_insert_rowid()))
    }
    pub fn rename_list(&self, list: &str, title: &str) -> CoreResult<()> {
        self.db.lock().unwrap().execute("UPDATE lists SET title=?2 WHERE id=?1", params![Self::list_no(list)?, title.trim()]).map_err(db_err)?;
        Ok(())
    }
    pub fn delete_list(&self, list: &str) -> CoreResult<()> {
        self.db.lock().unwrap().execute("DELETE FROM lists WHERE id=?1", [Self::list_no(list)?]).map_err(db_err)?;
        Ok(())
    }
    /// Entries with their number; songs whose files are gone are left out but not forgotten.
    pub fn list(&self, list: &str) -> CoreResult<Vec<(i64, TrackMeta)>> {
        if list == LIKED {
            return Ok(self.liked()?.into_iter().enumerate().map(|(i, t)| (i as i64, t)).collect());
        }
        let n = Self::list_no(list)?;
        let rows: Vec<(i64, String)> = {
            let c = self.db.lock().unwrap();
            let mut s = c.prepare("SELECT entry,song FROM list_songs WHERE list=?1 ORDER BY pos").map_err(db_err)?;
            let v = s.query_map([n], |r| Ok((r.get(0)?, r.get(1)?))).map_err(db_err)?.collect::<Result<_, _>>().map_err(db_err)?;
            v
        };
        let ids: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();
        Ok(rows.iter().zip(self.metas(&ids)).filter_map(|(r, t)| Some((r.0, t?))).collect())
    }
    pub fn add_to_list(&self, list: &str, track: &str) -> CoreResult<i64> {
        let n = Self::list_no(list)?;
        if !track.starts_with("local:t:") {
            return Err(CoreError::InvalidInput("only your own files go into this playlist"));
        }
        let c = self.db.lock().unwrap();
        c.execute("INSERT INTO list_songs(list,song,pos) VALUES(?1,?2,(SELECT coalesce(max(pos),0)+1 FROM list_songs WHERE list=?1))", params![n, track]).map_err(db_err)?;
        Ok(c.last_insert_rowid())
    }
    pub fn remove_from_list(&self, list: &str, entry: i64) -> CoreResult<()> {
        self.db.lock().unwrap().execute("DELETE FROM list_songs WHERE list=?1 AND entry=?2", params![Self::list_no(list)?, entry]).map_err(db_err)?;
        Ok(())
    }
    /// `to` counts the entries as [`Self::list`] shows them.
    pub fn move_in_list(&self, list: &str, entry: i64, to: usize) -> CoreResult<()> {
        let n = Self::list_no(list)?;
        let mut order: Vec<i64> = self.list(list)?.iter().map(|e| e.0).collect();
        let Some(from) = order.iter().position(|e| *e == entry) else { return Ok(()) };
        let e = order.remove(from);
        order.insert(to.min(order.len()), e);
        let mut c = self.db.lock().unwrap();
        let tx = c.transaction().map_err(db_err)?;
        for (i, e) in order.iter().enumerate() {
            tx.execute("UPDATE list_songs SET pos=?3 WHERE list=?1 AND entry=?2", params![n, e, i as i64 + 1]).map_err(db_err)?;
        }
        tx.commit().map_err(db_err)
    }
}

fn folder_picture(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(usize, u64, PathBuf)> = None;
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let (Some(stem), Some(ext)) = (p.file_stem().map(|s| s.to_string_lossy().to_lowercase()), p.extension().map(|s| s.to_string_lossy().to_lowercase())) else { continue };
        if !["jpg", "jpeg", "png", "webp"].contains(&ext.as_str()) {
            continue;
        }
        let rank = PICTURES.iter().position(|n| stem == *n).or_else(|| PICTURES.iter().position(|n| stem.starts_with(n)).map(|i| i + 10)).unwrap_or(50);
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        if size < 32 << 20 && best.as_ref().is_none_or(|b| (rank, u64::MAX - size) < (b.0, u64::MAX - b.1)) {
            best = Some((rank, size, p));
        }
    }
    best.map(|b| b.2)
}

/// Collect music files, and the folders that hold a picture. False when the folder itself could not be listed.
fn walk(root: &Path, out: &mut Vec<(PathBuf, i64, i64, PathBuf)>, pictured: &mut HashSet<PathBuf>) -> bool {
    let Ok(first) = std::fs::read_dir(root) else { return false };
    let mut todo = vec![(first, 0)];
    while let Some((dir, depth)) = todo.pop() {
        for e in dir.flatten() {
            let (Ok(kind), name) = (e.file_type(), e.file_name().to_string_lossy().into_owned()) else { continue };
            // Hidden and system folders, and links, which could lead in circles.
            if name.starts_with(['.', '$']) || name == "System Volume Information" || kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if depth < 24 {
                    if let Ok(d) = std::fs::read_dir(e.path()) {
                        todo.push((d, depth + 1));
                    }
                }
            } else if Path::new(&name).extension().is_some_and(|x| EXT.contains(&x.to_string_lossy().to_lowercase().as_str())) {
                let Ok(m) = e.metadata() else { continue };
                let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                out.push((e.path(), t, m.len() as i64, root.to_path_buf()));
            } else if Path::new(&name).extension().is_some_and(|x| ["jpg", "jpeg", "png", "webp"].contains(&x.to_string_lossy().to_lowercase().as_str())) {
                pictured.extend(e.path().parent().map(Path::to_path_buf));
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture};
    use lofty::tag::{Tag, TagExt, TagType};

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("music-local-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(p.join("Music")).unwrap();
            Self(p)
        }
        fn open(&self) -> Local {
            let l = Local::open(&self.0.join("local.db")).unwrap();
            l.add_root(&self.0.join("Music")).unwrap();
            l
        }
        /// Two seconds of silence, with tags when given.
        fn file(&self, path: &str, tag: impl FnOnce(&mut Tag)) -> PathBuf {
            let p = self.0.join("Music").join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let n = 8000u32 * 2 * 2;
            let mut b = Vec::new();
            for x in [&b"RIFF"[..], &(36 + n).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &8000u32.to_le_bytes(), &16000u32.to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &n.to_le_bytes(), &vec![0; n as usize]] {
                b.extend_from_slice(x);
            }
            std::fs::write(&p, b).unwrap();
            let mut t = Tag::new(TagType::Id3v2);
            tag(&mut t);
            if !t.is_empty() {
                t.save_to_path(&p, WriteOptions::default()).unwrap();
            }
            p
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tagged<'a>(title: &'a str, artist: &'a str, album: &'a str, no: u32) -> impl FnOnce(&mut Tag) + 'a {
        move |t| {
            t.set_title(title.into());
            t.set_artist(artist.into());
            t.set_album(album.into());
            t.set_track(no);
        }
    }

    #[test]
    fn names_are_read_from_files_and_folders() {
        assert_eq!(numbered("07 - Light Up"), (None, Some(7), "Light Up"));
        assert_eq!(numbered("1-07 Light Up"), (Some(1), Some(7), "Light Up"));
        assert_eq!(numbered("03. Lorelei"), (None, Some(3), "Lorelei"));
        assert_eq!(numbered("01 Light Up"), (None, Some(1), "Light Up"));
        assert_eq!(numbered("99 Luftballons").2, "99 Luftballons");
        assert_eq!(numbered("1979").2, "1979");
        assert_eq!(folder_name("Styx - Equinox (1975) [FLAC]"), (Some("Styx".into()), "Equinox".into(), Some(1975)));
        assert_eq!(folder_name("1975 - Equinox"), (None, "Equinox".into(), Some(1975)));
        assert_eq!(folder_name("Equinox (Deluxe)").1, "Equinox (Deluxe)");
        assert_eq!((disc_folder("CD1"), disc_folder("Disc 2"), disc_folder("Discovery")), (Some(1), Some(2), None));
    }

    #[test]
    fn untagged_files_become_albums_by_folder_and_tagged_ones_by_tag() {
        let d = Dir::new("albums");
        for f in ["Styx/Equinox (1975)/02 Lorelei.wav", "Styx/Equinox (1975)/01 Light Up.wav", "Genesis - Duke/CD1/01 - Duchess.wav", "Genesis - Duke/CD2/01 - Misunderstanding.wav", "Tame Impala - Elephant.wav"] {
            d.file(f, |_| {});
        }
        d.file("downloads/x1.wav", tagged("Get Lucky", "Daft Punk feat. Pharrell", "Random Access Memories", 8));
        d.file("downloads/x2.wav", tagged("Contact", "Daft Punk", "Random Access Memories", 13));
        d.file("Hits/a.wav", tagged("One", "A", "Hits", 1));
        d.file("Hits/b.wav", tagged("Two", "B", "Hits", 2));
        let l = d.open();
        l.scan().unwrap();
        let albums: Vec<String> = l.albums().iter().map(|a| format!("{} / {} / {:?}", a.artist_name, a.title, a.year)).collect();
        assert_eq!(albums, ["Daft Punk / Random Access Memories / None", "Genesis / Duke / None", "Styx / Equinox / Some(1975)", "Various artists / Hits / None"]);
        let names = |a: &str| l.album(&l.albums().iter().find(|x| x.title == a).unwrap().id).unwrap().1.iter().map(|t| t.title.clone()).collect::<Vec<_>>();
        assert_eq!(names("Equinox"), ["Light Up", "Lorelei"]);
        assert_eq!(names("Duke"), ["Duchess", "Misunderstanding"]);
        assert_eq!(names("Random Access Memories"), ["Get Lucky", "Contact"]);
        let loose = l.search("elephant", 5).tracks;
        assert_eq!((loose[0].artist_name.as_str(), loose[0].album_id.as_ref(), loose[0].duration_s), ("Tame Impala", None, Some(2)));
        let (styx, songs, records) = l.artist(&l.artists().iter().find(|a| a.name == "Styx").unwrap().id).unwrap();
        assert_eq!((styx.name.as_str(), songs.len(), records.len()), ("Styx", 2, 1));
        assert_eq!(l.search("styx lorelie", 5).tracks[0].title, "Lorelei", "words from everywhere, with a slip");
        let top = l.folder(None).unwrap();
        let v = l.folder(Some(&top.folders[0].path)).unwrap();
        assert_eq!(v.folders.iter().map(|f| (f.name.as_str(), f.songs)).collect::<Vec<_>>(), [("downloads", 2), ("Genesis - Duke", 2), ("Hits", 2), ("Styx", 2)]);
        assert!(v.tracks.len() == 1 && v.up.is_none());
        assert_eq!(l.below(&v.folders[1].path).len(), 2);
        assert!(l.folder(Some("C:/Windows")).is_err(), "nothing outside the chosen folders");
        let near = l.similar(&songs[0].id, 6);
        assert!(near.len() == 6 && near[0].artist_name == "Styx" && near.iter().all(|t| t.id != songs[0].id));
    }

    #[test]
    fn one_odd_file_does_not_change_an_album() {
        let d = Dir::new("odd");
        for (i, t) in ["Light Up", "Lorelei", "Mother Dear", "Lonely Child"].into_iter().enumerate() {
            d.file(&format!("stuff/Equinox/{i}.wav"), move |x| {
                tagged(t, "Styx", "Equinox", i as u32 + 1)(x);
                x.insert_text(ItemKey::RecordingDate, "1975".into());
            });
        }
        std::fs::write(d.0.join("Music/stuff/Equinox/05 broken.mp3"), [0; 500]).unwrap();
        // One artist with a name that has a mark in it.
        for n in ["Hoe Down", "Trilogy"] {
            d.file(&format!("x/{n}.wav"), tagged(n, "Earth, Wind & Fire", "All", 0));
        }
        let l = d.open();
        l.scan().unwrap();
        let a = l.albums().into_iter().find(|a| a.title == "Equinox").unwrap();
        assert_eq!((a.artist_name.as_str(), a.year), ("Styx", Some(1975)));
        assert_eq!(l.album(&a.id).unwrap().1.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Light Up", "Lorelei", "Mother Dear", "Lonely Child", "broken"]);
        assert_eq!(l.albums().iter().find(|a| a.title == "All").unwrap().artist_name, "Earth, Wind & Fire");
    }

    #[test]
    fn a_rescan_follows_changes_and_a_missing_drive_forgets_nothing() {
        let d = Dir::new("rescan");
        let a = d.file("A/01 One.wav", |_| {});
        d.file("A/02 Two.wav", |_| {});
        let l = d.open();
        l.scan().unwrap();
        let first = l.tracks();
        l.set_liked(&first[0].id, true).unwrap();
        std::fs::remove_file(&a).unwrap();
        d.file("A/03 Three.wav", |_| {});
        l.scan().unwrap();
        assert_eq!(l.tracks().iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Three", "Two"]);
        l.set_liked(&l.tracks()[1].id, true).unwrap();
        assert_eq!(l.list(LIKED).unwrap().iter().map(|e| e.1.title.as_str()).collect::<Vec<_>>(), ["Two"], "a liked song that is gone is left out");
        let (music, away) = (d.0.join("Music"), d.0.join("Away"));
        std::fs::rename(&music, &away).unwrap();
        l.scan().unwrap();
        assert!(l.tracks().len() == 2 && l.status().missing.len() == 1);
        std::fs::rename(&away, &music).unwrap();
        l.scan().unwrap();
        assert!(l.tracks().len() == 2 && l.status().missing.is_empty());
        // The list is there again after a restart, without a scan.
        drop(l);
        let l = Local::open(&d.0.join("local.db")).unwrap();
        assert_eq!(l.tracks().len(), 2);
        l.remove_root(&music).unwrap();
        assert!(l.tracks().is_empty() && music.join("A/02 Two.wav").exists());
    }

    #[test]
    fn covers_lyrics_and_damaged_files() {
        let d = Dir::new("extras");
        let own = d.file("X/1.wav", |t| {
            t.set_title("Own".into());
            t.push_picture(Picture::unchecked(vec![1, 2, 3]).pic_type(PictureType::CoverFront).mime_type(MimeType::Jpeg).build());
        });
        d.file("X/2.wav", |_| {});
        std::fs::write(d.0.join("Music/X/Folder.jpg"), [9, 9]).unwrap();
        std::fs::write(d.0.join("Music/X/back.jpg"), [7; 50]).unwrap();
        std::fs::write(own.with_extension("lrc"), "[00:01.00] la\n[00:02.50] lala").unwrap();
        std::fs::write(d.0.join("Music/X/3 broken.mp3"), [0; 300]).unwrap();
        let l = d.open();
        l.scan().unwrap();
        let get = |n: &str| l.tracks().into_iter().find(|t| t.title == n).unwrap();
        assert_eq!(l.cover(get("Own").cover_url.as_deref().unwrap()), Some(vec![1, 2, 3]));
        assert_eq!(l.cover(get("2").cover_url.as_deref().unwrap()), Some(vec![9, 9]));
        assert_eq!(l.lyrics(&get("Own").id).unwrap().timed[1].ms, 2500);
        assert!(l.lyrics(&get("2").id).is_none());
        assert_eq!(l.tracks().len(), 3, "a file with unreadable tags is still listed");
        assert_eq!(l.path(&get("Own").id), Some(own));
    }

    #[test]
    fn playlists_of_own_files() {
        let d = Dir::new("lists");
        for n in ["a", "b", "c"] {
            d.file(&format!("{n}.wav"), |_| {});
        }
        let l = d.open();
        l.scan().unwrap();
        let t = l.tracks();
        let p = l.create_list(" Mine ").unwrap();
        for x in &t {
            l.add_to_list(&p, &x.id).unwrap();
        }
        assert!(l.add_to_list(&p, "dQw4w9WgXcQ").is_err());
        let order = || l.list(&p).unwrap().iter().map(|e| e.1.title.clone()).collect::<Vec<_>>();
        let e = l.list(&p).unwrap()[2].0;
        l.move_in_list(&p, e, 0).unwrap();
        assert_eq!(order(), ["c", "a", "b"]);
        l.remove_from_list(&p, e).unwrap();
        assert_eq!(order(), ["a", "b"]);
        assert_eq!((l.lists().unwrap()[0].title.as_str(), l.lists().unwrap()[0].track_count), ("Mine", Some(2)));
        // The first song with a picture gives it to the playlist; without one there is no address that leads nowhere.
        assert!(l.lists().unwrap()[0].thumbnail_url.is_none());
        let cd = d.file("CD/z.wav", |_| {});
        std::fs::write(cd.with_file_name("cover.jpg"), [1]).unwrap();
        l.scan().unwrap();
        l.add_to_list(&p, &l.tracks().iter().find(|t| t.title == "z").unwrap().id).unwrap();
        assert_eq!(l.cover(l.lists().unwrap()[0].thumbnail_url.as_deref().unwrap()), Some(vec![1]));
        l.delete_list(&p).unwrap();
        assert!(l.lists().unwrap().is_empty() && l.list(&p).unwrap().is_empty());
    }
}
