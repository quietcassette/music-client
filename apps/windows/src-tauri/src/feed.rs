//! Song data for libmpv, fetched by the app. libmpv opens a new connection for every song, and some of YouTube's media servers take
//! up to a second to accept one. Here connections stay open between songs, a slow request is doubled, and the first seconds of
//! songs that are likely to be played are held in memory, so a prepared song starts from RAM.
//!
//! libmpv reads a song through its stream callback API (`song://<id>`). One download per song: once complete, the exact bytes
//! also become the offline copy. Links are signed: never log them.

use music_core::resolver::FailureKind;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

const SEG: usize = 32 * 1024;
/// Held for a prepared song: about 12 s of 256 kbps audio.
const HEAD_SEGS: usize = 12;
/// Longest single request, in segments (1 MiB). Larger ones are slowed down by the server.
const RUN_SEGS: usize = 32;
const WORKERS: usize = 2;
/// Ask a second time on another connection when nothing has answered by then.
const DOUBLE_AFTER: Duration = Duration::from_millis(180);
const ATTEMPTS: u32 = 5;
/// Longer files (hour-long mixes) are left to libmpv instead of being held in memory.
pub const MAX_BYTES: u64 = 48 * 1024 * 1024;
const KEEP: usize = 24;

type Done = Box<dyn FnOnce(Vec<u8>) + Send>;

struct State {
    segs: Vec<Option<Box<[u8]>>>,
    busy: Vec<bool>,
    /// Segment the reader needs next.
    want: usize,
    full: bool,
    workers: usize,
    failures: u32,
    failed: Option<FailureKind>,
    done: Option<Done>,
}

pub struct Song {
    id: u64,
    url: String,
    other: Option<String>,
    /// The second server answered first, so it is asked first from now on.
    swapped: AtomicBool,
    len: u64,
    client: reqwest::Client,
    rt: tokio::runtime::Handle,
    st: Mutex<State>,
    news: Condvar,
}

fn registry() -> &'static Mutex<HashMap<u64, Weak<Song>>> {
    static R: OnceLock<Mutex<HashMap<u64, Weak<Song>>>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// The same file on the second media server the link itself names (`mn=first,second`, node `fvip`), which YouTube's player also
/// turns to when the first one is slow.
fn second_server(link: &str) -> Option<String> {
    let mut u = url::Url::parse(link).ok()?;
    let get = |k: &str| u.query_pairs().find(|q| q.0 == k).map(|q| q.1.into_owned());
    let (names, node) = (get("mn")?, get("fvip")?);
    let second = names.split(',').nth(1)?;
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !u.host_str()?.ends_with(".googlevideo.com") || !plain(second) || !node.bytes().all(|b| b.is_ascii_digit()) || node.is_empty() {
        return None;
    }
    u.set_host(Some(&format!("rr{node}---{second}.googlevideo.com"))).ok()?;
    Some(u.into())
}

/// Next stretch to fetch: `(first, count)`, from `want` on, then whatever is missing before it.
fn next_run(have: impl Fn(usize) -> bool, segs: usize, want: usize, full: bool) -> Option<(usize, usize)> {
    let limit = if full { segs } else { segs.min(HEAD_SEGS) };
    let first = (want.min(limit)..limit).chain(0..want.min(limit)).find(|&i| !have(i))?;
    let count = (first..limit).take(RUN_SEGS).take_while(|&i| !have(i)).count();
    Some((first, count))
}

impl Song {
    pub fn uri(&self) -> String {
        format!("song://{}", self.id)
    }

    pub fn failure(&self) -> Option<FailureKind> {
        self.st.lock().unwrap().failed
    }

    pub fn complete(&self) -> bool {
        self.st.lock().unwrap().segs.iter().all(Option::is_some)
    }

    fn seg_len(&self, i: usize) -> usize {
        (self.len as usize - i * SEG).min(SEG)
    }

    /// Fetch the whole song. `done` gets the complete bytes once.
    pub fn play(self: &Arc<Self>, done: Option<Done>) {
        {
            let mut s = self.st.lock().unwrap();
            s.full = true;
            s.failures = 0;
            s.failed = None;
            if done.is_some() {
                s.done = done;
            }
        }
        self.wake();
        self.finish();
    }

    /// Back to just the beginning, for a song that is no longer playing.
    pub fn rest(&self) {
        let mut s = self.st.lock().unwrap();
        s.full = false;
        s.want = 0;
        s.done = None;
        for x in s.segs.iter_mut().skip(HEAD_SEGS) {
            *x = None;
        }
    }

    fn wake(self: &Arc<Self>) {
        let mut s = self.st.lock().unwrap();
        while s.workers < if s.full { WORKERS } else { 1 } {
            s.workers += 1;
            let me = self.clone();
            self.rt.spawn(async move { me.work().await });
        }
    }

    fn take_run(&self) -> Option<(usize, usize)> {
        let mut s = self.st.lock().unwrap();
        let run = if s.failed.is_some() { None } else { next_run(|i| s.segs[i].is_some() || s.busy[i], s.segs.len(), s.want, s.full) };
        match run {
            Some((a, n)) => s.busy[a..a + n].iter_mut().for_each(|b| *b = true),
            None => s.workers -= 1, // under the same lock as the check, so `wake` never misses an ending worker
        }
        run
    }

    async fn work(self: Arc<Self>) {
        while let Some((first, count)) = self.take_run() {
            let r = self.fetch(first, count).await;
            let wait = {
                let mut s = self.st.lock().unwrap();
                s.busy[first..first + count].iter_mut().for_each(|b| *b = false);
                match r {
                    Ok(()) => {
                        s.failures = 0;
                        None
                    }
                    Err(k) => {
                        s.failures += 1;
                        if !matches!(k, FailureKind::Network | FailureKind::Timeout) || s.failures >= ATTEMPTS {
                            s.failed = Some(k);
                        }
                        Some(Duration::from_millis(150 << s.failures.min(5)))
                    }
                }
            };
            self.news.notify_all();
            self.finish();
            if let Some(w) = wait {
                tokio::time::sleep(w).await;
            }
        }
    }

    async fn request(&self, first: usize, count: usize) -> Result<reqwest::Response, FailureKind> {
        let (a, b) = (first * SEG, first * SEG + (first..first + count).map(|i| self.seg_len(i)).sum::<usize>() - 1);
        let swapped = self.swapped.load(Ordering::Relaxed);
        let other = self.other.as_deref().unwrap_or(&self.url);
        let (near, far) = if swapped { (other, self.url.as_str()) } else { (self.url.as_str(), other) };
        let send = |u: &str| self.client.get(u).header("Range", format!("bytes={a}-{b}")).send();
        let one = send(near);
        tokio::pin!(one);
        let r = tokio::select! {
            r = &mut one => r,
            _ = tokio::time::sleep(DOUBLE_AFTER) => {
                let two = send(far);
                tokio::pin!(two);
                tokio::select! {
                    r = &mut one => if r.is_ok() { r } else { two.await },
                    r = &mut two => if r.as_ref().is_ok_and(|r| r.status().as_u16() == 206) {
                        self.swapped.store(!swapped, Ordering::Relaxed);
                        r
                    } else { one.await },
                }
            }
        }
        .map_err(|e| if e.is_timeout() { FailureKind::Timeout } else { FailureKind::Network })?;
        match r.status().as_u16() {
            206 => Ok(r),
            // The whole file instead of a part would be written to the wrong place.
            200 if first == 0 => Ok(r),
            403 => Err(FailureKind::Http403),
            408 | 429 | 500..=599 => Err(FailureKind::Network),
            _ => Err(FailureKind::ClientRejected),
        }
    }

    async fn fetch(&self, first: usize, count: usize) -> Result<(), FailureKind> {
        let mut r = self.request(first, count).await?;
        let (mut i, mut buf) = (first, Vec::with_capacity(SEG));
        while i < first + count {
            let Some(part) = r.chunk().await.map_err(|e| if e.is_timeout() { FailureKind::Timeout } else { FailureKind::Network })? else {
                return Err(FailureKind::Network); // ended early
            };
            let mut part = &part[..];
            while !part.is_empty() && i < first + count {
                let need = self.seg_len(i) - buf.len();
                let (now, later) = part.split_at(need.min(part.len()));
                buf.extend_from_slice(now);
                part = later;
                if buf.len() == self.seg_len(i) {
                    let mut s = self.st.lock().unwrap();
                    s.segs[i] = Some(std::mem::replace(&mut buf, Vec::with_capacity(SEG)).into_boxed_slice());
                    i += 1;
                    let moved = s.segs[s.want].is_none() && !(first..first + count).contains(&s.want) && !s.busy[s.want];
                    let unwanted = !s.full && i >= HEAD_SEGS;
                    drop(s);
                    self.news.notify_all();
                    if moved || unwanted {
                        return Ok(()); // the listener jumped elsewhere, or moved on
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(&self) {
        let (done, data) = {
            let mut s = self.st.lock().unwrap();
            if s.done.is_none() || !s.full || s.segs.iter().any(Option::is_none) {
                return;
            }
            (s.done.take(), s.segs.iter().flatten().flat_map(|x| x.iter().copied()).collect::<Vec<u8>>())
        };
        if let Some(d) = done {
            self.rt.spawn_blocking(move || d(data));
        }
    }

    /// Blocks until data at `pos` is there. 0 = end, -1 = failed or cancelled.
    fn read(self: &Arc<Self>, pos: u64, out: &mut [u8], cancelled: &AtomicBool) -> i64 {
        if pos >= self.len || out.is_empty() {
            return 0;
        }
        let (i, off) = (pos as usize / SEG, pos as usize % SEG);
        let mut s = self.st.lock().unwrap();
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return -1;
            }
            s.want = i;
            if let Some(d) = &s.segs[i] {
                let n = (d.len() - off).min(out.len());
                out[..n].copy_from_slice(&d[off..off + n]);
                return n as i64;
            }
            // A refusal further on must not cut off a part that is still arriving.
            if s.failed.is_some() && !s.busy[i] {
                return -1;
            }
            drop(s);
            self.wake();
            s = self.st.lock().unwrap();
            if s.segs[i].is_none() {
                s = self.news.wait_timeout(s, Duration::from_millis(250)).unwrap().0;
            }
        }
    }
}

pub struct Feeds {
    client: reqwest::Client,
    rt: tokio::runtime::Handle,
    songs: Mutex<VecDeque<Arc<Song>>>,
    next: AtomicU64,
}

impl Feeds {
    pub fn new(rt: tokio::runtime::Handle) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .read_timeout(Duration::from_secs(8))
            .pool_idle_timeout(Duration::from_secs(240))
            .tcp_nodelay(true)
            .build()
            .unwrap_or_default();
        Self { client, rt, songs: Mutex::default(), next: AtomicU64::new(1) }
    }

    /// The feed for a link, with its beginning on the way. `None` when libmpv has to open the link itself.
    pub fn song(&self, url: &str, len: Option<u64>) -> Option<Arc<Song>> {
        let len = len.filter(|l| (1..=MAX_BYTES).contains(l))?;
        let mut list = self.songs.lock().unwrap();
        if let Some(s) = list.iter().find(|s| s.url == url) {
            return Some(s.clone());
        }
        let n = (len as usize).div_ceil(SEG);
        let song = Arc::new(Song {
            id: self.next.fetch_add(1, Ordering::Relaxed),
            url: url.into(),
            other: second_server(url),
            swapped: AtomicBool::new(false),
            len,
            client: self.client.clone(),
            rt: self.rt.clone(),
            st: Mutex::new(State { segs: vec![None; n], busy: vec![false; n], want: 0, full: false, workers: 0, failures: 0, failed: None, done: None }),
            news: Condvar::new(),
        });
        if list.len() >= KEEP {
            list.pop_front();
        }
        registry().lock().unwrap().retain(|_, w| w.strong_count() > 0);
        registry().lock().unwrap().insert(song.id, Arc::downgrade(&song));
        list.push_back(song.clone());
        song.wake();
        Some(song)
    }

    /// Keep only the beginning of every song except these.
    pub fn keep(&self, playing: &[&Arc<Song>]) {
        for s in self.songs.lock().unwrap().iter() {
            if !playing.iter().any(|p| p.id == s.id) {
                s.rest();
            }
        }
    }
}

// ---- libmpv stream callbacks ----------------------------------------------------------------

struct Cursor {
    song: Arc<Song>,
    pos: AtomicU64,
    cancelled: AtomicBool,
}

#[repr(C)]
pub struct StreamInfo {
    cookie: *mut c_void,
    read: Option<unsafe extern "C" fn(*mut c_void, *mut c_char, u64) -> i64>,
    seek: Option<unsafe extern "C" fn(*mut c_void, i64) -> i64>,
    size: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    close: Option<unsafe extern "C" fn(*mut c_void)>,
    cancel: Option<unsafe extern "C" fn(*mut c_void)>,
}

pub type OpenFn = unsafe extern "C" fn(*mut c_void, *mut c_char, *mut StreamInfo) -> c_int;
const LOADING_FAILED: c_int = -13;

// Safety: libmpv passes back the cookie set in `open` until `close`, reads and seeks from one thread at a time, and may call
// `cancel` from another; every field `cancel` touches is atomic or behind a lock.
unsafe extern "C" fn read(c: *mut c_void, buf: *mut c_char, n: u64) -> i64 {
    let c = &*(c as *const Cursor);
    let out = std::slice::from_raw_parts_mut(buf as *mut u8, n.min(1 << 20) as usize);
    let r = c.song.read(c.pos.load(Ordering::Relaxed), out, &c.cancelled);
    if r > 0 {
        c.pos.fetch_add(r as u64, Ordering::Relaxed);
    }
    r
}
unsafe extern "C" fn seek(c: *mut c_void, to: i64) -> i64 {
    let c = &*(c as *const Cursor);
    if to < 0 || to as u64 > c.song.len {
        return -1;
    }
    c.pos.store(to as u64, Ordering::Relaxed);
    to
}
unsafe extern "C" fn size(c: *mut c_void) -> i64 {
    let c = &*(c as *const Cursor);
    c.song.len as i64
}
unsafe extern "C" fn close(c: *mut c_void) {
    drop(Box::from_raw(c as *mut Cursor));
}
unsafe extern "C" fn cancel(c: *mut c_void) {
    let c = &*(c as *const Cursor);
    c.cancelled.store(true, Ordering::Relaxed);
    c.song.news.notify_all();
}

pub unsafe extern "C" fn open(_: *mut c_void, uri: *mut c_char, info: *mut StreamInfo) -> c_int {
    let id = CStr::from_ptr(uri).to_str().ok().and_then(|u| u.strip_prefix("song://")).and_then(|i| i.trim_end_matches('/').parse::<u64>().ok());
    let song = id.and_then(|i| registry().lock().unwrap().get(&i).and_then(Weak::upgrade));
    let Some(song) = song else { return LOADING_FAILED };
    let cursor = Box::new(Cursor { song, pos: AtomicU64::new(0), cancelled: AtomicBool::new(false) });
    *info = StreamInfo { cookie: Box::into_raw(cursor) as *mut c_void, read: Some(read), seek: Some(seek), size: Some(size), close: Some(close), cancel: Some(cancel) };
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn runs_start_at_the_listener_and_then_fill_the_gaps() {
        let have = |set: &'static [usize]| move |i: usize| set.contains(&i);
        assert_eq!(next_run(have(&[]), 100, 0, false), Some((0, HEAD_SEGS)));
        assert_eq!(next_run(have(&[]), 100, 0, true), Some((0, RUN_SEGS)));
        assert_eq!(next_run(have(&[0, 1, 5]), 100, 0, true), Some((2, 3)));
        assert_eq!(next_run(have(&[]), 100, 90, true), Some((90, 10)));
        assert_eq!(next_run(|i| i >= 90, 100, 90, true), Some((0, RUN_SEGS)));
        assert_eq!(next_run(|i| i < HEAD_SEGS, 100, 0, false), None);
        assert_eq!(next_run(|_| true, 100, 3, true), None);
    }

    #[test]
    fn the_second_server_comes_from_the_link_itself() {
        let l = "https://rr4---sn-ajhp55-5g.googlevideo.com/videoplayback?mn=sn-ajhp55-5g%2Csn-q4flrnes&fvip=2&sig=x";
        assert_eq!(second_server(l).unwrap(), "https://rr2---sn-q4flrnes.googlevideo.com/videoplayback?mn=sn-ajhp55-5g%2Csn-q4flrnes&fvip=2&sig=x");
        for bad in ["https://rr4---a.googlevideo.com/v?mn=a&fvip=2", "https://rr4---a.googlevideo.com/v?mn=a,b.evil.com%2F&fvip=2", "https://evil.com/v?mn=a,b&fvip=2", "http://127.0.0.1/a"] {
            assert!(second_server(bad).is_none(), "{bad}");
        }
    }

    /// Loopback range server. `refuse_from`: bytes from there on answer 403.
    fn server(data: Arc<Vec<u8>>, refuse_from: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let data = data.clone();
                std::thread::spawn(move || {
                    let mut c = c;
                    let mut b = Vec::new();
                    let mut t = [0u8; 2048];
                    while let Ok(n) = c.read(&mut t) {
                        if n == 0 { break; }
                        b.extend_from_slice(&t[..n]);
                        if !b.ends_with(b"\r\n\r\n") { continue; }
                        let req = String::from_utf8_lossy(&b).to_lowercase();
                        let r = req.split("bytes=").nth(1).unwrap().split("\r\n").next().unwrap().to_string();
                        let (x, y) = r.split_once('-').unwrap();
                        let (x, y): (usize, usize) = (x.parse().unwrap(), y.trim().parse().unwrap());
                        b.clear();
                        if x >= refuse_from {
                            let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
                            continue;
                        }
                        let _ = c.write_all(format!("HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\n\r\n", y - x + 1).as_bytes());
                        let _ = c.write_all(&data[x..=y]);
                    }
                });
            }
        });
        format!("http://{addr}/a")
    }

    fn read_all(s: &Arc<Song>, mut pos: u64) -> (Vec<u8>, i64) {
        let (stop, mut out, mut b) = (AtomicBool::new(false), Vec::new(), vec![0u8; 50_000]);
        loop {
            let n = s.read(pos, &mut b, &stop);
            if n <= 0 { return (out, n); }
            out.extend_from_slice(&b[..n as usize]);
            pos += n as u64;
        }
    }

    #[test]
    fn a_song_is_read_whole_from_anywhere_and_handed_over_once_complete() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let data: Arc<Vec<u8>> = Arc::new((0..3_000_123u32).map(|i| (i * 7 % 251) as u8).collect());
        let f = Feeds::new(rt.handle().clone());
        let s = f.song(&server(data.clone(), usize::MAX), Some(data.len() as u64)).unwrap();
        // Prepared: only the beginning is fetched.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(s.st.lock().unwrap().segs.iter().flatten().count(), HEAD_SEGS);
        let (tx, rx) = std::sync::mpsc::channel();
        s.play(Some(Box::new(move |d| tx.send(d).unwrap())));
        assert_eq!(read_all(&s, 2_500_001).0, data[2_500_001..], "after a jump");
        assert_eq!(read_all(&s, 0), (data.to_vec(), 0));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), *data);
        f.keep(&[]);
        assert_eq!(s.st.lock().unwrap().segs.iter().flatten().count(), HEAD_SEGS);
        assert!(f.song("x", None).is_none() && f.song("x", Some(MAX_BYTES + 1)).is_none());
    }

    #[test]
    fn a_refused_part_and_a_cancelled_read_end_the_wait() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let data: Arc<Vec<u8>> = Arc::new(vec![7; 3_000_000]);
        let f = Feeds::new(rt.handle().clone());
        let s = f.song(&server(data.clone(), 1_000_000), Some(3_000_000)).unwrap();
        s.play(None);
        let (got, end) = read_all(&s, 0);
        assert!(got.len() >= 1_000_000 && got.len() < 3_000_000 && end == -1);
        assert_eq!(s.failure(), Some(FailureKind::Http403));
        assert_eq!(s.read(2_900_000, &mut [0; 10], &AtomicBool::new(true)), -1);
    }
}
