//! Rust-managed LRU directory cache (spec 11.5). Contains no libmpv code: the controller drives
//! libmpv's native `stream-record` and uses this module only for naming, validation, atomic
//! finalisation and eviction.
//!
//! Layout inside `dir`:
//! * final entries:   `<key>.<size>.<ext>`   (size is the finalised byte length: corruption check)
//! * partial records: `<key>.<id>.partial.<ext>`
//!
//! `key` is `a<account>-<sanitised track cache key>`, so accounts never share entries (11.3).
//! Recency is the file modification time, refreshed on every hit.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

pub const DEFAULT_CAP_BYTES: u64 = 1_000_000_000; // 1 GB (decimal), shown as GB in the UI

pub struct AudioCache {
    dir: PathBuf,
    cap: AtomicU64,
    next_id: AtomicU64,
    /// Entries currently being played; never evicted.
    protected: Mutex<Vec<PathBuf>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub size: u64,
}

pub fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

pub fn cache_key(account: i64, descriptor_key: &str) -> String {
    format!("a{}-{}", account.max(0), sanitize(descriptor_key))
}

impl AudioCache {
    /// Creates the directory and deletes abandoned partial files from a previous run (crash safe).
    pub fn open(dir: &Path, cap_bytes: u64) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let c = Self { dir: dir.to_path_buf(), cap: AtomicU64::new(cap_bytes), next_id: AtomicU64::new(1), protected: Mutex::new(vec![]) };
        c.sweep_partials();
        Ok(c)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
    pub fn cap(&self) -> u64 {
        self.cap.load(Ordering::Relaxed)
    }
    pub fn enabled(&self) -> bool {
        self.cap() > 0
    }
    pub fn set_cap(&self, bytes: u64) {
        self.cap.store(bytes, Ordering::Relaxed);
        if bytes == 0 {
            self.clear();
        } else {
            self.evict();
        }
    }

    fn sweep_partials(&self) {
        for e in self.entries() {
            if e.partial {
                let _ = fs::remove_file(&e.path);
            }
        }
    }

    fn entries(&self) -> Vec<Entry> {
        let Ok(rd) = fs::read_dir(&self.dir) else { return vec![] };
        rd.flatten()
            .filter_map(|d| {
                let meta = d.metadata().ok()?;
                if !meta.is_file() {
                    return None;
                }
                let name = d.file_name().to_string_lossy().to_string();
                Some(Entry { partial: name.contains(".partial."), path: d.path(), name, len: meta.len(), mtime: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) })
            })
            .collect()
    }

    /// Valid hit only when a final entry's on-disk length equals the size recorded in its name.
    /// Anything else with the same key is corrupt: it is removed and reported as a miss.
    pub fn lookup(&self, key: &str) -> Option<Hit> {
        let mut found = None;
        for e in self.entries() {
            if e.partial {
                continue;
            }
            let Some((k, size)) = e.parse_final() else { continue };
            if k != key {
                continue;
            }
            if size == e.len && e.len > 0 {
                found = Some(Hit { path: e.path.clone(), size });
            } else {
                let _ = fs::remove_file(&e.path);
            }
        }
        if let Some(h) = &found {
            touch(&h.path);
        }
        found
    }

    /// Hit for any cached format of `track_id` in this account partition (video ids are fixed
    /// width, so the `_` after the id makes the prefix unambiguous). Lets a hit play with no network.
    pub fn lookup_track(&self, account: i64, track_id: &str) -> Option<Hit> {
        let prefix = format!("a{}-{}_", account.max(0), sanitize(track_id));
        let keys: Vec<String> = self
            .entries()
            .iter()
            .filter(|e| !e.partial)
            .filter_map(|e| e.parse_final().map(|(k, _)| k))
            .filter(|k| k.starts_with(&prefix))
            .collect();
        keys.iter().find_map(|k| self.lookup(k))
    }

    /// Only ever a file of this cache: the player also plays the user's own files.
    pub fn remove(&self, path: &Path) {
        if path.parent() != Some(self.dir.as_path()) {
            return;
        }
        let _ = fs::remove_file(path);
    }

    /// Unique temporary recording path for a cache miss. The extension must suit libmpv's muxer.
    pub fn new_partial(&self, key: &str, ext: &str) -> PathBuf {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.dir.join(format!("{key}.{}-{id}.partial.{ext}", std::process::id()))
    }

    /// Atomically promote a finished partial file to a final entry, then enforce the cap.
    /// The caller must have disabled `stream-record` first so libmpv released the file.
    pub fn finalize(&self, partial: &Path, key: &str, ext: &str) -> std::io::Result<Hit> {
        let size = fs::metadata(partial)?.len();
        if size == 0 {
            let _ = fs::remove_file(partial);
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "empty recording"));
        }
        let fin = self.dir.join(format!("{key}.{size}.{ext}"));
        // Replace any stale entry with the same name; rename within one directory is atomic.
        if fin.exists() {
            let _ = fs::remove_file(&fin);
        }
        fs::rename(partial, &fin)?;
        self.evict();
        Ok(Hit { path: fin, size })
    }

    /// Try to delete a partial recording. Returns false when libmpv still holds the file (it keeps
    /// the capture open until the stream closes); the caller retries later via `sweep`.
    pub fn discard(&self, partial: &Path) -> bool {
        for _ in 0..3 {
            if fs::remove_file(partial).is_ok() || !partial.exists() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        false
    }

    pub fn protect(&self, path: Option<PathBuf>) {
        let mut p = self.protected.lock().unwrap();
        p.clear();
        p.extend(path);
    }

    pub fn usage(&self) -> u64 {
        self.entries().iter().map(|e| e.len).sum()
    }

    pub fn clear(&self) {
        let prot = self.protected.lock().unwrap().clone();
        for e in self.entries() {
            if !prot.contains(&e.path) {
                let _ = fs::remove_file(&e.path);
            }
        }
    }

    /// Delete least-recently-used final entries until total usage (including partials) fits the cap.
    /// Protected (currently playing) files are skipped, so growth is bounded by one track.
    pub fn evict(&self) {
        let cap = self.cap();
        let prot = self.protected.lock().unwrap().clone();
        let mut all = self.entries();
        let mut total: u64 = all.iter().map(|e| e.len).sum();
        all.retain(|e| !e.partial && !prot.contains(&e.path));
        all.sort_by_key(|e| e.mtime);
        for e in all {
            if total <= cap {
                break;
            }
            if fs::remove_file(&e.path).is_ok() {
                total = total.saturating_sub(e.len);
            }
        }
    }
}

struct Entry {
    partial: bool,
    path: PathBuf,
    name: String,
    len: u64,
    mtime: SystemTime,
}

impl Entry {
    /// `<key>.<size>.<ext>` -> (key, size). Keys never contain '.', so the split is unambiguous.
    fn parse_final(&self) -> Option<(String, u64)> {
        let mut it = self.name.splitn(3, '.');
        let key = it.next()?;
        let size = it.next()?.parse().ok()?;
        it.next()?;
        Some((key.to_string(), size))
    }
}

fn touch(p: &Path) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("music-cache-test-{n}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn put(c: &AudioCache, key: &str, bytes: usize) -> Hit {
        let p = c.new_partial(key, "webm");
        fs::write(&p, vec![7u8; bytes]).unwrap();
        c.finalize(&p, key, "webm").unwrap()
    }

    #[test]
    fn key_is_account_partitioned_and_sanitised() {
        assert_eq!(cache_key(1, "vid:251:WebM:Opus"), "a1-vid_251_WebM_Opus");
        assert_ne!(cache_key(1, "x"), cache_key(2, "x"));
    }

    #[test]
    fn finalize_then_lookup_hits_and_other_account_misses() {
        let c = AudioCache::open(&tmp("hit"), 10_000).unwrap();
        let k = cache_key(1, "v:251");
        assert!(c.lookup(&k).is_none());
        let h = put(&c, &k, 100);
        assert_eq!(c.lookup(&k).unwrap(), h);
        assert!(c.lookup(&cache_key(2, "v:251")).is_none());
    }

    #[test]
    fn truncated_or_corrupt_entry_is_a_miss_and_removed() {
        let c = AudioCache::open(&tmp("corrupt"), 10_000).unwrap();
        let k = cache_key(0, "v:251");
        let h = put(&c, &k, 100);
        fs::write(&h.path, vec![1u8; 40]).unwrap();
        assert!(c.lookup(&k).is_none());
        assert!(!h.path.exists());
    }

    #[test]
    fn partials_are_swept_on_open() {
        let d = tmp("sweep");
        let c = AudioCache::open(&d, 10_000).unwrap();
        let p = c.new_partial("a0-x", "webm");
        fs::write(&p, b"abc").unwrap();
        drop(c);
        let _c = AudioCache::open(&d, 10_000).unwrap();
        assert!(!p.exists());
    }

    #[test]
    fn evicts_least_recently_used_and_hit_refreshes_recency() {
        let c = AudioCache::open(&tmp("lru"), 250).unwrap();
        let a = put(&c, "a0-a", 100);
        std::thread::sleep(std::time::Duration::from_millis(30));
        let b = put(&c, "a0-b", 100);
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(c.lookup("a0-a").is_some()); // a is now newer than b
        std::thread::sleep(std::time::Duration::from_millis(30));
        let _d = put(&c, "a0-d", 100); // 300 > 250: evict LRU = b
        assert!(a.path.exists());
        assert!(!b.path.exists());
        assert!(c.usage() <= 250);
    }

    #[test]
    fn protected_file_is_not_evicted() {
        let c = AudioCache::open(&tmp("prot"), 150).unwrap();
        let a = put(&c, "a0-a", 100);
        c.protect(Some(a.path.clone()));
        std::thread::sleep(std::time::Duration::from_millis(30));
        let _b = put(&c, "a0-b", 100);
        assert!(a.path.exists());
    }

    #[test]
    fn disabling_clears_and_empty_recording_is_rejected() {
        let c = AudioCache::open(&tmp("off"), 1000).unwrap();
        let h = put(&c, "a0-a", 10);
        c.set_cap(0);
        assert!(!h.path.exists());
        let p = c.new_partial("a0-z", "webm");
        fs::write(&p, b"").unwrap();
        assert!(c.finalize(&p, "a0-z", "webm").is_err());
    }
}
