//! Optional time-synced lyrics from LRCLIB (https://lrclib.net). The only data sent is the track title, artist, album
//! and duration, and nothing once the user turns "Synced lyrics" off in Settings. Results are cached in memory (last 32 tracks); nothing is written to disk and no credentials are involved.

use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TimedLine {
    pub ms: u32,
    pub text: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TimedLyrics {
    pub lines: Vec<TimedLine>,
    pub source: String,
}

#[derive(Deserialize, Default)]
struct Lrclib {
    #[serde(rename = "syncedLyrics", default)]
    synced: Option<String>,
    #[serde(rename = "trackName", default)]
    title: Option<String>,
    #[serde(rename = "artistName", default)]
    artist: Option<String>,
    #[serde(default)]
    duration: Option<f64>,
}

/// Lyrics timed for another cut drift, so a match may differ from the playing recording by this much at most.
const MAX_LENGTH_DIFF_S: f64 = 3.0;

fn norm(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_alphanumeric() { c } else if matches!(c, '\'' | '’') { '\u{0}' } else { ' ' }).filter(|c| *c != '\u{0}').collect();
    s.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// First credited artist without channel suffixes: "Daft Punk, Pharrell Williams" -> "Daft Punk".
pub fn main_artist(a: &str) -> String {
    let first = a.split(", ").next().unwrap_or(a);
    let first = first.trim().trim_end_matches(" - Topic").trim_end_matches("VEVO");
    first.trim().to_string()
}

/// Title without upload decorations ("(Official Video)", "[4K Remaster]", "(feat. X)", a leading "Artist - "). Marks of another
/// recording, such as "(Live)" or "(Remix)", stay.
pub fn clean_title(title: &str, artist: &str) -> String {
    const NOISE: &[&str] = &["official", "video", "audio", "lyric", "lyrics", "visualizer", "hd", "hq", "4k", "remaster", "remastered", "feat", "ft", "featuring", "with", "explicit", "mv"];
    const KEEP: &[&str] = &["live", "remix", "acoustic", "instrumental", "demo", "mix", "edit", "version"];
    let mut out = String::new();
    let mut rest = title;
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest[i..].starts_with('(') { ')' } else { ']' };
        let Some(len) = rest[i..].find(close) else { break };
        let words = norm(&rest[i..i + len]);
        out.push_str(&rest[..i]);
        let has = |list: &[&str]| words.split(' ').any(|w| list.contains(&w));
        if !has(NOISE) || has(KEEP) {
            out.push_str(&rest[i..=i + len]);
        }
        rest = &rest[i + len + 1..];
    }
    out.push_str(rest);
    if let Some((left, right)) = out.split_once(" - ") {
        if norm(left) == norm(&main_artist(artist)) || norm(left) == norm(artist) {
            out = right.to_string();
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { title.trim().to_string() } else { out }
}

/// The search row timed for this recording: same title, same artist, length within `MAX_LENGTH_DIFF_S`, closest length first.
fn pick(rows: Vec<Lrclib>, title: &str, artist: &str, duration_s: u32) -> Option<Vec<TimedLine>> {
    let (t, a) = (norm(title), norm(artist));
    let mut best: Option<(f64, Vec<TimedLine>)> = None;
    for r in rows {
        let (rt, ra) = (norm(&clean_title(r.title.as_deref().unwrap_or(""), artist)), norm(r.artist.as_deref().unwrap_or("")));
        let diff = (r.duration.unwrap_or(f64::MAX) - f64::from(duration_s)).abs();
        let same_artist = !a.is_empty() && format!(" {ra} ").contains(&format!(" {a} "));
        if rt != t || !same_artist || diff > MAX_LENGTH_DIFF_S || best.as_ref().is_some_and(|b| b.0 <= diff) {
            continue;
        }
        let lines = parse_lrc(r.synced.as_deref().unwrap_or(""));
        if lines.len() >= 2 {
            best = Some((diff, lines));
        }
    }
    best.map(|b| b.1)
}

/// Parse LRC text: `[mm:ss.xx] text`, several stamps per line allowed, metadata tags (`[ar:..]`) skipped.
/// Output is sorted by time. Empty text lines are kept (instrumental gaps) but a trailing empty run is trimmed.
pub fn parse_lrc(src: &str) -> Vec<TimedLine> {
    let mut out: Vec<TimedLine> = Vec::new();
    for raw in src.lines() {
        let mut rest = raw.trim();
        let mut stamps: Vec<u32> = Vec::new();
        while let Some(r) = rest.strip_prefix('[') {
            let Some(end) = r.find(']') else { break };
            match stamp(&r[..end]) {
                Some(ms) => stamps.push(ms),
                None => break,
            }
            rest = r[end + 1..].trim_start();
        }
        for ms in stamps {
            out.push(TimedLine { ms, text: rest.trim().to_string() });
        }
    }
    out.sort_by_key(|l| l.ms);
    while out.last().is_some_and(|l| l.text.is_empty()) {
        out.pop();
    }
    out
}

fn stamp(s: &str) -> Option<u32> {
    let (m, rest) = s.split_once(':')?;
    let m: u32 = m.parse().ok()?;
    let (sec, frac) = rest.split_once('.').unwrap_or((rest, "0"));
    let sec: u32 = sec.parse().ok()?;
    if sec >= 60 || frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let f: u32 = frac.parse().ok()?;
    let ms = match frac.len() { 1 => f * 100, 2 => f * 10, _ => f };
    Some(m * 60_000 + sec * 1000 + ms)
}

static CACHE: OnceLock<Mutex<Vec<(String, Option<TimedLyrics>)>>> = OnceLock::new();
static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

pub async fn fetch(title: &str, artist: &str, album: Option<&str>, duration_s: Option<u32>) -> Result<Option<TimedLyrics>, String> {
    let key = format!("{artist}\u{1}{title}\u{1}{}\u{1}{}", album.unwrap_or(""), duration_s.unwrap_or(0));
    let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    if let Some((_, v)) = cache.lock().map_err(|_| "cache poisoned")?.iter().find(|(k, _)| *k == key) {
        return Ok(v.clone());
    }
    // Without a length there is no telling which cut the lyrics belong to, and lyrics for another cut drift.
    let Some(d) = duration_s.filter(|d| *d > 0) else { return Ok(None) };
    let clean = clean_title(title, artist);
    let main = main_artist(artist);
    let mut params = vec![("track_name", clean.clone()), ("artist_name", main.clone()), ("duration", d.to_string())];
    if let Some(a) = album.filter(|a| !a.is_empty()) { params.push(("album_name", a.to_string())); }
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder().timeout(Duration::from_secs(8)).user_agent("music-app personal client").build().unwrap_or_default()
    });
    let exact: Option<Lrclib> = get(client, "https://lrclib.net/api/get", &params).await?;
    let mut lines = exact.and_then(|r| r.synced).map(|s| parse_lrc(&s)).filter(|l| l.len() >= 2);
    if lines.is_none() {
        // The exact lookup misses other spellings of the album, extra credited artists and entries without timing.
        let rows: Option<Vec<Lrclib>> = get(client, "https://lrclib.net/api/search", &[("track_name", clean.clone()), ("artist_name", main.clone())]).await?;
        lines = pick(rows.unwrap_or_default(), &clean, &main, d);
    }
    let found = lines.map(|lines| TimedLyrics { lines, source: "LRCLIB".into() });
    let mut c = cache.lock().map_err(|_| "cache poisoned")?;
    if c.len() >= 32 { c.remove(0); }
    c.push((key, found.clone()));
    Ok(found)
}

/// GET and decode; `None` = not found.
async fn get<T: serde::de::DeserializeOwned>(client: &reqwest::Client, base: &str, params: &[(&str, String)]) -> Result<Option<T>, String> {
    let url = url::Url::parse_with_params(base, params).map_err(|e| e.to_string())?;
    let resp = client.get(url).send().await.map_err(|_| "Could not reach the lyrics service.".to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !resp.status().is_success() {
        return Err(format!("Lyrics service returned {}.", resp.status().as_u16()));
    }
    let body = resp.text().await.map_err(|_| "Could not read the lyrics response.".to_string())?;
    serde_json::from_str(&body).map(Some).map_err(|_| "Unexpected lyrics response.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_artists_lose_upload_decorations_but_keep_other_recordings_apart() {
        assert_eq!(clean_title("Rick Astley - Never Gonna Give You Up (Official Video) (4K Remaster)", "Rick Astley"), "Never Gonna Give You Up");
        assert_eq!(clean_title("Get Lucky (feat. Pharrell Williams and Nile Rodgers)", "Daft Punk, Pharrell Williams"), "Get Lucky");
        assert_eq!(clean_title("Hello (Live)", "Adele"), "Hello (Live)");
        assert_eq!(clean_title("Get Lucky (Radio Edit - feat. X)", "Daft Punk"), "Get Lucky (Radio Edit - feat. X)");
        assert_eq!(clean_title("(Official Video)", "X"), "(Official Video)");
        assert_eq!(clean_title("Broken (paren", "X"), "Broken (paren");
        assert_eq!(main_artist("Daft Punk, Pharrell Williams, Nile Rodgers"), "Daft Punk");
        assert_eq!(main_artist("Adele - Topic"), "Adele");
    }

    #[test]
    fn search_rows_need_the_same_song_artist_and_length() {
        let row = |t: &str, a: &str, d: f64, s: &str| Lrclib { title: Some(t.into()), artist: Some(a.into()), duration: Some(d), synced: Some(s.into()) };
        let lrc = |w: &str| format!("[00:01.00] {w}\n[00:02.00] {w}");
        let rows = || vec![
            row("Get Lucky", "Daft Punk", 369.0, &lrc("album cut")),
            row("Get Lucky", "Daft Punk feat. Pharrell Williams", 250.0, &lrc("near")),
            row("Get Lucky", "Daft Punk", 248.0, &lrc("exact")),
            row("Get Lucky", "Some Cover Band", 248.0, &lrc("cover")),
            row("Get Lucky (Live)", "Daft Punk", 248.0, &lrc("live")),
            row("Get Lucky", "Daft Punk", 248.0, ""),
        ];
        assert_eq!(pick(rows(), "Get Lucky", "Daft Punk", 248).unwrap()[0].text, "exact");
        assert_eq!(pick(rows(), "Get Lucky", "Daft Punk", 252).unwrap()[0].text, "near");
        assert!(pick(rows(), "Get Lucky", "Daft Punk", 300).is_none(), "no timing for this length");
        assert!(pick(rows(), "Get Lucky", "", 248).is_none());
    }

    #[test]
    fn parses_stamps_multi_stamps_and_skips_metadata() {
        let l = parse_lrc("[ar:Someone]\n[00:01.50] one\n[00:03.5][00:10.25]two\n[01:02.003] three\n[01:10.00]\n");
        assert_eq!(l, vec![
            TimedLine { ms: 1500, text: "one".into() },
            TimedLine { ms: 3500, text: "two".into() },
            TimedLine { ms: 10250, text: "two".into() },
            TimedLine { ms: 62003, text: "three".into() },
        ]);
    }

    #[test]
    fn rejects_bad_stamps_and_plain_text() {
        assert!(parse_lrc("just words\nno stamps").is_empty());
        assert_eq!(stamp("00:61.00"), None);
        assert_eq!(stamp("0a:10.00"), None);
        assert_eq!(stamp("00:05"), Some(5000));
    }
}
