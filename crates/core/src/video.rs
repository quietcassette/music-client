//! Music video support in the shared core (v0.3.0 Phase 3): provider-supplied song-to-video links, vetted alternative
//! versions, and raw video stream descriptions. Additive: nothing here changes an existing type, and every new `Remote` /
//! `PlayerSource` method has a default body, so Android and the fakes compile unchanged.
//!
//! Segment mapping and the `counterpart` / `segmentMap` response shape follow Limusic v1.5.0 (GPL-3.0), see
//! docs/limusic-provenance.md.

use serde_json::Value;

/// One stretch shared by a song and its video: `start_ms` into this version, `twin_start_ms` into the other, `duration_ms` long.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: i64,
    pub twin_start_ms: i64,
    pub duration_ms: i64,
}

/// A song-to-video relationship **supplied by the provider** (`counterpart` in `/next`). The only kind that may be shown as
/// confirmed. Never built from search results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoLink {
    pub video_id: String,
    pub thumbnail: Option<String>,
    /// Stretches both versions share, ascending by `start_ms`. Empty = same timeline.
    pub segments: Vec<Segment>,
}

/// How much to trust a search-derived alternative. There is deliberately no "confirmed" level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    /// Channel is the artist, title matches, duration within tolerance. Still only a candidate.
    Likely,
    /// Matches artist and title but differs in length or kind (live, lyric video, extended): offered, never preselected.
    Alternative,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoCandidate {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_s: Option<u32>,
    pub views: Option<u64>,
    pub thumbnail: Option<String>,
    pub confidence: Confidence,
    /// Plain label for the picker ("Live", "Lyric video", "Longer cut", "").
    pub kind: &'static str,
}

/// Unvetted search row.
#[derive(Debug, Clone)]
pub struct RawCandidate {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_s: Option<u32>,
    pub views: Option<u64>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoCodecKind {
    H264,
    Vp9,
    Av1,
}

/// One video-only stream of a player response. The URL is signed: never log or persist it.
#[derive(Clone)]
pub struct RawVideoStream {
    pub url: String,
    pub itag: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u8,
    pub codec: VideoCodecKind,
    pub hdr: bool,
    pub bitrate_bps: u32,
    pub content_length: Option<u64>,
}

impl std::fmt::Debug for RawVideoStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawVideoStream").field("itag", &self.itag).field("height", &self.height).field("codec", &self.codec).finish_non_exhaustive()
    }
}

// ---- provider-supplied association ---------------------------------------------------------------------

fn find_all<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == key {
                    out.push(x);
                }
                find_all(x, key, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| find_all(x, key, out)),
        _ => {}
    }
}

fn last_thumbnail(row: &Value) -> Option<String> {
    row.pointer("/thumbnail/thumbnails")?.as_array()?.last()?.get("url")?.as_str().map(str::to_owned)
}

/// The `counterpart` of the row for `track_id` in a `/next` response, if the provider sent one. Anchors on the wrapper whose own
/// primary row is `track_id`, so a neighbouring row's pairing is never taken for this track.
pub fn parse_counterpart(next: &Value, track_id: &str) -> Option<VideoLink> {
    let mut wrappers = Vec::new();
    find_all(next, "playlistPanelVideoWrapperRenderer", &mut wrappers);
    for w in wrappers {
        let mut primary = Vec::new();
        if let Some(p) = w.get("primaryRenderer") {
            find_all(p, "playlistPanelVideoRenderer", &mut primary);
        }
        if !primary.iter().any(|r| r.get("videoId").and_then(Value::as_str) == Some(track_id)) {
            continue;
        }
        let cp = w.get("counterpart")?;
        let mut rows = Vec::new();
        find_all(cp, "playlistPanelVideoRenderer", &mut rows);
        let row = rows.first()?;
        let id = row.get("videoId")?.as_str()?;
        if id == track_id || id.len() != 11 {
            return None;
        }
        let mut maps = Vec::new();
        find_all(cp, "segmentMap", &mut maps);
        let mut segments: Vec<Segment> = maps
            .into_iter()
            .filter_map(|m| m.get("segment")?.as_array())
            .flatten()
            .filter_map(|seg| {
                let ms = |k: &str| {
                    let v = seg.get(k)?;
                    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_i64())
                };
                Some(Segment {
                    start_ms: ms("primaryVideoStartTimeMilliseconds")?,
                    twin_start_ms: ms("counterpartVideoStartTimeMilliseconds")?,
                    duration_ms: ms("durationMilliseconds")?,
                })
            })
            .filter(|s| s.start_ms >= 0 && s.twin_start_ms >= 0 && s.duration_ms > 0)
            .collect();
        segments.sort_by_key(|s| s.start_ms);
        return Some(VideoLink { video_id: id.to_owned(), thumbnail: last_thumbnail(row), segments });
    }
    None
}

// ---- vetted alternatives (search-derived, never "confirmed") --------------------------------------------

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect::<String>().to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words that mark a different recording or a non-original upload. Any one rejects the candidate outright.
const REJECT: &[&str] = &[
    "cover", "covered", "karaoke", "tutorial", "lesson", "reaction", "reacts", "nightcore", "slowed", "sped up", "8d", "bass boosted",
    "remix", "mashup", "parody", "instrumental", "backing track", "piano version", "guitar", "fingerstyle", "acoustic version", "tribute",
    "bass cover", "drum cover", "vinyl", "tiktok", "medieval", "bardcore", "playalong", "play along", "tab",
];

/// Reject covers and unrelated recordings; keep only versions plausibly by the same artist of the same song. `title` / `artist` /
/// `duration_s` are the audio track's. Order: by confidence, then duration closeness, then views.
pub fn rank_alternatives(title: &str, artist: &str, duration_s: Option<u32>, raw: Vec<RawCandidate>) -> Vec<VideoCandidate> {
    let t = base_title(title);
    let a = norm(artist);
    let mut out: Vec<(u32, VideoCandidate)> = Vec::new();
    for c in raw {
        let ct = norm(&c.title);
        let ch = norm(&c.channel);
        if t.is_empty() || a.is_empty() || !ct.contains(&t) {
            continue;
        }
        // channel must be the artist (YouTube Music "Topic"/VEVO suffixes tolerated)
        let ch_core = ch.trim_end_matches(" topic").trim_end_matches(" vevo").trim().to_string();
        if !(ch_core == a || ch_core.starts_with(&a) || a.starts_with(&ch_core) && ch_core.len() >= 4) {
            continue;
        }
        let own = norm(title);
        if REJECT.iter().any(|w| contains_word(&ct, w) && !contains_word(&own, w)) {
            continue;
        }
        let (mut kind, mut conf) = ("", Confidence::Likely);
        for (w, label) in [("live", "Live"), ("lyric", "Lyric video"), ("lyrics", "Lyric video"), ("visualizer", "Visualizer"), ("audio", "Audio upload"), ("behind the scenes", "Behind the scenes"), ("making of", "Behind the scenes")] {
            if contains_word(&ct, w) && !contains_word(&own, w) {
                kind = label;
                conf = Confidence::Alternative;
                break;
            }
        }
        let diff = match (duration_s, c.duration_s) {
            (Some(x), Some(y)) => (i64::from(x) - i64::from(y)).unsigned_abs() as u32,
            _ => u32::MAX,
        };
        let tol = duration_s.map_or(0, |d| (d / 8).max(15));
        if diff == u32::MAX || diff > tol {
            if diff != u32::MAX && diff <= tol.saturating_mul(3) {
                kind = if kind.is_empty() { "Different length" } else { kind };
                conf = Confidence::Alternative;
            } else {
                continue;
            }
        }
        let score = (conf == Confidence::Likely) as u32 * 1_000_000 + 100_000u32.saturating_sub(diff.min(100_000));
        out.push((score, VideoCandidate { video_id: c.video_id, title: c.title, channel: c.channel, duration_s: c.duration_s, views: c.views, thumbnail: c.thumbnail, confidence: conf, kind }));
    }
    out.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.views.cmp(&x.1.views)));
    out.dedup_by(|x, y| x.1.video_id == y.1.video_id);
    out.into_iter().map(|x| x.1).take(8).collect()
}

/// Title with bracketed/feat. decorations removed, normalised.
fn base_title(t: &str) -> String {
    let mut s = String::new();
    let mut depth: u32 = 0;
    for c in t.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => s.push(c),
            _ => {}
        }
    }
    norm(s.split(" - ").next().unwrap_or(&s))
}

fn contains_word(hay: &str, w: &str) -> bool {
    format!(" {hay} ").contains(&format!(" {w} "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str) -> Value {
        json!({"videoId": id, "thumbnail": {"thumbnails": [{"url": "https://x/small"}, {"url": "https://x/big"}]}})
    }

    #[test]
    fn counterpart_is_taken_from_the_matching_wrapper_only() {
        let next = json!({"contents": [{"playlistPanelVideoWrapperRenderer": {
            "primaryRenderer": {"playlistPanelVideoRenderer": row("AAAAAAAAAAA")},
            "counterpart": [{"counterpartRenderer": {"playlistPanelVideoRenderer": row("BBBBBBBBBBB")},
                "segmentMap": {"segment": [
                    {"primaryVideoStartTimeMilliseconds": "60000", "counterpartVideoStartTimeMilliseconds": "75000", "durationMilliseconds": "60000"},
                    {"primaryVideoStartTimeMilliseconds": "0", "counterpartVideoStartTimeMilliseconds": 10000, "durationMilliseconds": "60000"}]}}]}},
            {"playlistPanelVideoWrapperRenderer": {
            "primaryRenderer": {"playlistPanelVideoRenderer": row("CCCCCCCCCCC")},
            "counterpart": [{"counterpartRenderer": {"playlistPanelVideoRenderer": row("DDDDDDDDDDD")}}]}}]});
        let l = parse_counterpart(&next, "AAAAAAAAAAA").unwrap();
        assert_eq!(l.video_id, "BBBBBBBBBBB");
        assert_eq!(l.thumbnail.as_deref(), Some("https://x/big"));
        assert_eq!(l.segments, vec![Segment { start_ms: 0, twin_start_ms: 10_000, duration_ms: 60_000 }, Segment { start_ms: 60_000, twin_start_ms: 75_000, duration_ms: 60_000 }]);
        assert_eq!(parse_counterpart(&next, "CCCCCCCCCCC").unwrap().video_id, "DDDDDDDDDDD");
        assert!(parse_counterpart(&next, "ZZZZZZZZZZZ").is_none());
    }

    #[test]
    fn no_wrapper_or_no_counterpart_means_none_never_a_guess() {
        let plain = json!({"contents": [{"playlistPanelVideoRenderer": row("AAAAAAAAAAA")}]});
        assert!(parse_counterpart(&plain, "AAAAAAAAAAA").is_none());
        let selfref = json!({"x": {"playlistPanelVideoWrapperRenderer": {"primaryRenderer": {"playlistPanelVideoRenderer": row("AAAAAAAAAAA")}, "counterpart": [{"counterpartRenderer": {"playlistPanelVideoRenderer": row("AAAAAAAAAAA")}}]}}});
        assert!(parse_counterpart(&selfref, "AAAAAAAAAAA").is_none());
    }

    fn rc(id: &str, title: &str, ch: &str, d: u32) -> RawCandidate {
        RawCandidate { video_id: id.into(), title: title.into(), channel: ch.into(), duration_s: Some(d), views: Some(1), thumbnail: None }
    }

    #[test]
    fn covers_and_unrelated_uploads_are_rejected() {
        let raw = vec![
            rc("v1", "Get Lucky (Daft Punk) covered by Soul Beat Cover Band", "Soul Beat Cover Band", 146),
            rc("v2", "Daft Punk - Get Lucky - Fingerstyle Guitar", "Gareth Evans", 235),
            rc("v3", "Daft Punk - Get Lucky (Bass Cover + PlayAlong TAB)", "The Fat Strings", 247),
            rc("v4", "Daft Punk - Get Lucky (Official Video)", "Daft Punk", 249),
            rc("v5", "Daft Punk - Get Lucky (Vinyl)", "HiFisquarepants", 411),
        ];
        let r = rank_alternatives("Get Lucky (Radio Edit - feat. Pharrell Williams and Nile Rodgers)", "Daft Punk", Some(249), raw);
        assert_eq!(r.iter().map(|c| c.video_id.as_str()).collect::<Vec<_>>(), vec!["v4"]);
        assert_eq!(r[0].confidence, Confidence::Likely);
    }

    #[test]
    fn live_and_other_lengths_are_alternatives_never_likely() {
        let raw = vec![rc("a", "Get Lucky (Live from Apple Music Festival, London, 2015)", "Daft Punk", 212), rc("b", "Get Lucky (Official Video)", "Daft Punk - Topic", 250)];
        let r = rank_alternatives("Get Lucky", "Daft Punk", Some(248), raw);
        assert_eq!(r[0].video_id, "b");
        assert_eq!(r[0].confidence, Confidence::Likely);
        let live = r.iter().find(|c| c.video_id == "a").unwrap();
        assert_eq!((live.confidence, live.kind), (Confidence::Alternative, "Live"));
    }

    #[test]
    fn missing_duration_or_channel_mismatch_is_rejected() {
        let mut c = rc("x", "Get Lucky (Official Video)", "Daft Punk", 250);
        c.duration_s = None;
        assert!(rank_alternatives("Get Lucky", "Daft Punk", Some(248), vec![c]).is_empty());
        assert!(rank_alternatives("Get Lucky", "Daft Punk", Some(248), vec![rc("y", "Get Lucky", "Random Uploader", 248)]).is_empty());
    }
}
