//! Real libmpv against a loopback HTTP server (Range-capable). Needs ffmpeg on PATH and an audio
//! device (volume is forced to 0). Run: cargo test -p music-windows --test engine_local -- --ignored --nocapture --test-threads=1

use music_windows::engine::{Engine, EndReason, EngineEvent};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music-engine-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_audio(dir: &Path, name: &str, secs: u32, freq: u32) -> PathBuf {
    let p = dir.join(name);
    let ok = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", &format!("sine=f={freq}:d={secs}"), "-c:a", "libopus", "-b:a", "64k"])
        .arg(&p)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg failed");
    p
}

struct Server {
    port: u16,
    log: Arc<Mutex<Vec<String>>>,
    hits: Arc<AtomicUsize>,
}

fn serve(file: PathBuf) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let hits = Arc::new(AtomicUsize::new(0));
    let (log2, hits2) = (log.clone(), hits.clone());
    std::thread::spawn(move || {
        let data = std::fs::read(&file).unwrap();
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let (data, log, hits) = (data.clone(), log2.clone(), hits2.clone());
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                hits.fetch_add(1, Ordering::SeqCst);
                let range = req.lines().find(|l| l.to_ascii_lowercase().starts_with("range:")).map(|l| l[6..].trim().to_string());
                log.lock().unwrap().push(format!("{} range={:?}", req.lines().next().unwrap_or(""), range));
                let total = data.len();
                let (status, start, end) = match range.as_deref().and_then(|r| r.strip_prefix("bytes=")) {
                    Some(r) => {
                        let (a, b) = r.split_once('-').unwrap();
                        let a: usize = a.parse().unwrap_or(0);
                        let b: usize = b.parse().ok().map(|x: usize| x.min(total - 1)).unwrap_or(total - 1);
                        ("206 Partial Content", a, b)
                    }
                    None => ("200 OK", 0, total - 1),
                };
                let body = &data[start..=end];
                let mut h = format!("HTTP/1.1 {status}\r\nContent-Type: audio/webm\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                if status.starts_with("206") {
                    h += &format!("Content-Range: bytes {start}-{end}/{total}\r\n");
                }
                h += "\r\n";
                let _ = s.write_all(h.as_bytes());
                let _ = s.write_all(body);
            });
        }
    });
    Server { port, log, hits }
}

async fn wait_for(rx: &mut UnboundedReceiver<EngineEvent>, secs: u64, mut f: impl FnMut(&EngineEvent) -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            if f(&ev) {
                return true;
            }
        }
    }
    false
}

#[tokio::test]
#[ignore]
async fn record_clean_eof_then_cache_hit() {
    let dir = scratch("eof");
    let src = make_audio(&dir, "t.webm", 4, 440);
    let srv = serve(src.clone());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let eng = Engine::new(tx).unwrap();
    eng.set_volume(0).unwrap();
    let rec = dir.join("rec.partial.webm");
    let url = format!("http://127.0.0.1:{}/t.webm", srv.port);
    eng.load(&url, 0, Some(&rec), false).unwrap();
    assert!(wait_for(&mut rx, 10, |e| *e == EngineEvent::FileLoaded).await, "no FileLoaded");
    assert!(wait_for(&mut rx, 15, |e| matches!(e, EngineEvent::EndFile(EndReason::Eof))).await, "no EOF");
    eng.stop_recording().unwrap();
    let rec_len = std::fs::metadata(&rec).map(|m| m.len()).unwrap_or(0);
    let src_len = std::fs::metadata(&src).unwrap().len();
    println!("rec={rec_len} src={src_len} identical={}", std::fs::read(&rec).ok() == std::fs::read(&src).ok());
    println!("server log: {:#?}", srv.log.lock().unwrap());
    assert!(rec_len > 0);
    // Windows: recording file must be released and renamable once recording is disabled.
    let fin = dir.join("final.webm");
    std::fs::rename(&rec, &fin).expect("rename after stop_recording");
    // Cache hit: play local file, no extra transfers.
    let before = srv.hits.load(Ordering::SeqCst);
    eng.load(fin.to_str().unwrap(), 0, None, false).unwrap();
    assert!(wait_for(&mut rx, 10, |e| *e == EngineEvent::FileLoaded).await);
    assert!(wait_for(&mut rx, 15, |e| matches!(e, EngineEvent::EndFile(EndReason::Eof))).await);
    assert_eq!(before, srv.hits.load(Ordering::SeqCst), "cache hit made a remote request");
    eng.shutdown();
}

#[tokio::test]
#[ignore]
async fn record_discard_on_seek_and_stop() {
    let dir = scratch("seek");
    let src = make_audio(&dir, "t.webm", 8, 330);
    let srv = serve(src);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let eng = Engine::new(tx).unwrap();
    eng.set_volume(0).unwrap();
    let rec = dir.join("rec.partial.webm");
    eng.load(&format!("http://127.0.0.1:{}/t.webm", srv.port), 0, Some(&rec), false).unwrap();
    assert!(wait_for(&mut rx, 10, |e| matches!(e, EngineEvent::Position(p) if *p > 0.5)).await);
    eng.stop_recording().unwrap();
    eng.seek_ms(5000).unwrap();
    assert!(wait_for(&mut rx, 10, |e| matches!(e, EngineEvent::Position(p) if *p > 5.0)).await);
    eng.stop().unwrap();
    assert!(wait_for(&mut rx, 10, |e| matches!(e, EngineEvent::EndFile(EndReason::Stop))).await);
    std::fs::remove_file(&rec).expect("partial file must be deletable on Windows after stop_recording");
    assert!(!rec.exists());
    eng.shutdown();
}

#[tokio::test]
#[ignore]
async fn gapless_append_advances() {
    let dir = scratch("gap");
    let a = make_audio(&dir, "a.webm", 3, 440);
    let b = make_audio(&dir, "b.webm", 3, 660);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let eng = Engine::new(tx).unwrap();
    eng.set_volume(0).unwrap();
    eng.load(a.to_str().unwrap(), 0, None, false).unwrap();
    eng.append(b.to_str().unwrap(), None).unwrap();
    assert!(wait_for(&mut rx, 10, |e| matches!(e, EngineEvent::EndFile(EndReason::Eof))).await, "a did not end");
    assert!(wait_for(&mut rx, 10, |e| *e == EngineEvent::FileLoaded).await, "b did not auto-start");
    assert!(wait_for(&mut rx, 10, |e| matches!(e, EngineEvent::EndFile(EndReason::Eof))).await, "b did not end");
    eng.shutdown();
}

/// Real libmpv: the log hook must deliver a classification BEFORE the end-file error, and a refused
/// connection must not look like a 403.
#[tokio::test]
#[ignore]
async fn log_hook_classifies_403_and_connection_refused() {
    use music_windows::engine::StreamIssue;
    // 1. a server that answers every request with 403
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let eng = Engine::new(tx).unwrap();
    eng.set_volume(0).unwrap();
    eng.load(&format!("http://127.0.0.1:{port}/a.webm"), 0, None, false).unwrap();
    let mut seen = Vec::new();
    assert!(wait_for(&mut rx, 15, |e| { seen.push(e.clone()); matches!(e, EngineEvent::EndFile(EndReason::Error)) }).await, "no end-file error: {seen:?}");
    println!("403 events: {seen:?}");
    let issue = seen.iter().find_map(|e| if let EngineEvent::StreamIssue(i) = e { Some(*i) } else { None });
    assert_eq!(issue, Some(StreamIssue::Http403), "events: {seen:?}");
    // 2. a closed port
    let closed = { let l = TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    eng.load(&format!("http://127.0.0.1:{closed}/a.webm"), 0, None, false).unwrap();
    let mut seen2 = Vec::new();
    assert!(wait_for(&mut rx, 15, |e| { seen2.push(e.clone()); matches!(e, EngineEvent::EndFile(EndReason::Error)) }).await, "no end-file error: {seen2:?}");
    println!("refused events: {seen2:?}");
    let issue2 = seen2.iter().find_map(|e| if let EngineEvent::StreamIssue(i) = e { Some(*i) } else { None });
    assert_eq!(issue2, Some(StreamIssue::Network), "refused connection must be a network issue: {seen2:?}");
    eng.shutdown();
}
