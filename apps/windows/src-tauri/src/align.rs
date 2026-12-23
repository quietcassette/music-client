//! Lining up a song with its video on Windows: libmpv decodes both, `music_core::align` compares them.

pub use music_core::align::{compare, to_song, to_video, Anchor, RATE};
use std::time::{Duration, Instant};

/// Decode anything libmpv can open to mono 8 kHz samples, as fast as the computer allows.
pub fn decode(source: &str, scratch: &std::path::Path, limit: Duration) -> Option<Vec<i16>> {
    let file = scratch.to_string_lossy().to_string();
    let ok = crate::engine::decode_to(source, &file, limit);
    let raw = std::fs::read(scratch).ok();
    let _ = std::fs::remove_file(scratch);
    let raw = raw.filter(|r| ok && r.len() > RATE * 2 * 20)?;
    Some(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

/// Compare two sources. Blocking; a few hundred ms once both are downloaded.
pub fn sources(song: &str, video: &str, dir: &std::path::Path, limit: Duration) -> Option<Vec<Anchor>> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let file = |k: &str| dir.join(format!("compare-{}-{id}-{k}.pcm", std::process::id()));
    let end = Instant::now() + limit;
    let (a, b) = std::thread::scope(|t| {
        let a = t.spawn(|| decode(song, &file("a"), limit));
        let b = decode(video, &file("b"), limit);
        (a.join().unwrap_or(None), b)
    });
    if Instant::now() > end + Duration::from_secs(1) {
        return None;
    }
    compare(&a?, &b?)
}
