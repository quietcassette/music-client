//! Black bars that are part of a video file, over its whole length. Old clips, film formats and re-uploads sit inside a larger black
//! picture, and some videos change their shape on the way. Every key frame of a small rendition is measured; scene cuts are key
//! frames, so changes are found where they happen. What a dark scene hides is not a bar: a shape counts only when most of its frames
//! agree on it.

use std::path::Path;
use std::time::Duration;

/// From this moment of the video, the picture is this part of the frame: x, y, width, height as fractions.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Shape {
    pub at_ms: i64,
    pub part: [f64; 4],
}

const ALL: [f64; 4] = [0.0, 0.0, 1.0, 1.0];
/// Shorter changes are left alone: a frame that keeps jumping is worse than a bar.
const SHORTEST_S: f64 = 8.0;
/// A change has to save this much black, in whole frames times seconds.
const WORTH: f64 = 1.6;
const MAX_FRAMES: usize = 240;

/// One measured key frame: time in seconds and the lit area as left, top, right, bottom fractions.
type Lit = (f64, [f64; 4]);

fn join(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}
fn area(b: [f64; 4]) -> f64 {
    (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0)
}

/// Read what the `cropdetect` and `metadata` filters printed.
fn parse(text: &str, w: f64, h: f64) -> Vec<Lit> {
    let mut out: Vec<Lit> = Vec::new();
    let mut open: Option<(f64, [f64; 4], u8)> = None;
    for line in text.lines() {
        if let Some(t) = line.split("pts_time:").nth(1).and_then(|t| t.trim().parse().ok()) {
            open = Some((t, [0.0; 4], 0));
        } else if let (Some(o), Some((k, v))) = (open.as_mut(), line.strip_prefix("lavfi.cropdetect.").and_then(|l| l.split_once('='))) {
            let Ok(v) = v.trim().parse::<f64>() else { continue };
            let i = match k { "x1" => 0, "y1" => 1, "x2" => 2, "y2" => 3, _ => continue };
            o.1[i] = if i < 2 { v / if i == 0 { w } else { h } } else { (v + 1.0) / if i == 2 { w } else { h } };
            o.2 += 1;
            if o.2 == 4 {
                if o.1[2] > o.1[0] && o.1[3] > o.1[1] {
                    out.push((o.0, o.1.map(|x| x.clamp(0.0, 1.0))));
                }
                open = None;
            }
        }
    }
    out
}

/// Split the video where its shape changes: least black shown for the fewest changes.
fn split(mut f: Vec<Lit>, end: f64) -> Vec<Shape> {
    let every = f.len().div_ceil(MAX_FRAMES).max(1);
    if every > 1 {
        let mut i = 0;
        f.retain(|_| { i += 1; (i - 1) % every == 0 });
    }
    let n = f.len();
    if n < 5 {
        return vec![];
    }
    let whole = f.iter().fold([1.0, 1.0, 0.0, 0.0], |a, x| join(a, x.1));
    let time = |i: usize| if i == 0 { 0.0 } else if i >= n { end.max(f[n - 1].0) } else { f[i].0 };
    // A shape is real when most of the frames in it reach its edges. Else the shape of the whole video stands.
    let shape = |i: usize, j: usize| {
        let b = f[i..j].iter().fold([1.0, 1.0, 0.0, 0.0], |a, x| join(a, x.1));
        let full = f[i..j].iter().filter(|x| (0..4).all(|k| (x.1[k] - b[k]).abs() < 0.02)).count();
        if full * 2 >= j - i && j - i >= 3 { b } else { whole }
    };
    let mut best: Vec<(f64, usize)> = vec![(f64::MAX, 0); n + 1];
    best[0] = (0.0, 0);
    for j in 1..=n {
        for i in 0..j {
            let long = time(j) - time(i);
            if best[i].0 == f64::MAX || (long < SHORTEST_S && !(i == 0 && j == n)) {
                continue;
            }
            let cost = best[i].0 + area(shape(i, j)) * long + if i > 0 { WORTH } else { 0.0 };
            if cost < best[j].0 {
                best[j] = (cost, i);
            }
        }
    }
    let mut cuts = vec![];
    let mut j = n;
    while j > 0 {
        let i = best[j].1;
        cuts.push((i, j));
        j = i;
    }
    cuts.reverse();
    let mut out: Vec<Shape> = Vec::new();
    for (i, j) in cuts {
        let b = shape(i, j);
        // A hair inside the edge, where compression smears black into the picture. Bars under 1.2 % are not worth a different frame.
        let side = |lo: f64, hi: f64| {
            let (lo, hi) = (if lo < 0.012 { 0.0 } else { lo + 0.004 }, if hi > 0.988 { 1.0 } else { hi - 0.004 });
            (lo, hi - lo)
        };
        let ((x, w), (y, h)) = (side(b[0], b[2]), side(b[1], b[3]));
        let part = if w < 0.2 || h < 0.2 || w * h < 0.12 { ALL } else { [x, y, w, h] };
        if out.last().is_none_or(|l| (0..4).any(|k| (l.part[k] - part[k]).abs() > 0.02)) {
            out.push(Shape { at_ms: (time(i) * 1000.0).round() as i64, part });
        }
    }
    if out.iter().all(|s| s.part == ALL) { vec![] } else { out }
}

/// Measure a small rendition of the video. Blocking: its download plus a moment. Empty = nothing to trim.
pub fn find(source: &str, length: Duration, dir: &Path, limit: Duration) -> Vec<Shape> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let file = dir.join(format!("shape-{}-{}.txt", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let size = crate::engine::measure_frames(source, &file, limit);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let Some((w, h)) = size else { return vec![] };
    split(parse(&text, w as f64, h as f64), length.as_secs_f64())
}

/// The colours of a video over its whole length: small pictures side by side in a few sheets. The page blends them into its background.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Colors {
    /// Pictures per second of video.
    pub rate: f64,
    pub cols: u32,
    pub rows: u32,
    /// PNG files as data addresses, in order.
    pub sheets: Vec<String>,
}
/// Size of one small picture.
pub const TINY: (u32, u32) = (16, 9);
const GRID: (u32, u32) = (16, 15);

/// Read them from the rendition `find` has just measured. Blocking: every frame is decoded once.
pub fn colors(source: &str, length: Duration, dir: &Path, limit: Duration) -> Option<Colors> {
    use base64::Engine;
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // Long videos are watched less closely: at most fifteen sheets.
    let rate = (3600.0 / length.as_secs_f64().max(1.0)).min(4.0);
    let out = dir.join(format!("colors-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&out).ok()?;
    let filter = format!("lavfi=[fps={rate:.4}:start_time=0,scale={}:{}:flags=area,format=rgb24,tile={}x{}]", TINY.0, TINY.1, GRID.0, GRID.1);
    let done = crate::engine::write_pictures(source, &filter, &out, limit);
    let mut files: Vec<_> = std::fs::read_dir(&out).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "png")).collect();
    files.sort();
    let sheets: Vec<String> = files.iter().filter_map(|p| std::fs::read(p).ok()).map(|b| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(b))).collect();
    let _ = std::fs::remove_dir_all(&out);
    (done && !sheets.is_empty()).then_some(Colors { rate, cols: GRID.0, rows: GRID.1, sheets })
}

/// Move times of the video to those of the song it is cut to (`start_ms` song, `twin_start_ms` video).
pub fn on_song(shapes: &[Shape], map: &[crate::video::Segment]) -> Vec<Shape> {
    if map.is_empty() || shapes.is_empty() {
        return shapes.to_vec();
    }
    let mut out = Vec::new();
    for s in map {
        let at = shapes.iter().rposition(|x| x.at_ms <= s.twin_start_ms).unwrap_or(0);
        out.push(Shape { at_ms: s.start_ms, part: shapes[at].part });
        out.extend(shapes[at + 1..].iter().take_while(|x| x.at_ms < s.twin_start_ms + s.duration_ms).map(|x| Shape { at_ms: s.start_ms + x.at_ms - s.twin_start_ms, part: x.part }));
    }
    out
}

/// libmpv's zoom and pan that make `part` fill a window of the same shape, whatever the resolution.
pub fn view(part: [f64; 4]) -> (f64, f64, f64) {
    (-part[2].min(part[3]).log2(), 0.5 - (part[0] + part[2] / 2.0), 0.5 - (part[1] + part[3] / 2.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(parts: &[(f64, f64, [f64; 4])]) -> Vec<Lit> {
        parts.iter().flat_map(|&(a, b, p)| (0..).map(move |i| a + i as f64 * 5.0).take_while(move |t| *t < b).map(move |t| (t, p))).collect()
    }
    const FILM: [f64; 4] = [0.14, 0.055, 0.86, 0.945];
    const WIDE: [f64; 4] = [0.0, 0.13, 1.0, 0.87];

    #[test]
    fn a_video_that_changes_shape_is_split_at_the_cuts() {
        let s = split(run(&[(5.0, 70.0, FILM), (70.0, 126.0, [0.0, 0.055, 1.0, 0.945]), (126.0, 260.0, WIDE)]), 260.0);
        assert_eq!(s.iter().map(|x| x.at_ms).collect::<Vec<_>>(), [0, 70_000, 126_000]);
        assert!((s[0].part[2] - 0.712).abs() < 1e-6 && s[1].part[2] == 1.0 && (s[2].part[3] - 0.732).abs() < 1e-6, "{s:?}");
    }

    #[test]
    fn plain_videos_dark_scenes_and_short_changes_stay_whole() {
        let full = [0.0, 0.0, 1.0, 1.0];
        assert!(split(run(&[(0.0, 200.0, full)]), 200.0).is_empty());
        // A dark scene lights a different corner each time.
        let mut dark = run(&[(0.0, 90.0, full), (120.0, 200.0, full)]);
        dark.extend((0..6).map(|i| (90.0 + 5.0 * i as f64, [0.1 * i as f64, 0.2, 0.3 + 0.1 * i as f64, 0.7])));
        dark.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(split(dark, 200.0).is_empty());
        let s = split(run(&[(0.0, 60.0, WIDE), (60.0, 65.0, full), (65.0, 200.0, WIDE)]), 200.0);
        // Picture is never cut off: a short full-frame shot is shown whole, and the frame does not jump for less than 8 s.
        assert!(s.iter().rfind(|x| x.at_ms <= 62_000).is_none_or(|x| x.part == ALL), "{s:?}");
        assert!(s.windows(2).all(|w| w[1].at_ms - w[0].at_ms >= 8_000), "{s:?}");
    }

    #[test]
    fn printed_measurements_are_read() {
        let t = "frame:0    pts:81408   pts_time:5.3\nlavfi.cropdetect.x1=90\nlavfi.cropdetect.x2=549\nlavfi.cropdetect.y1=20\nlavfi.cropdetect.y2=339\nlavfi.cropdetect.w=460\nframe:1 pts:9 pts_time:9.5\nlavfi.cropdetect.x1=639\nlavfi.cropdetect.x2=0\nlavfi.cropdetect.y1=359\nlavfi.cropdetect.y2=0\n";
        let p = parse(t, 640.0, 360.0);
        assert_eq!(p.len(), 1, "an all-black frame says nothing");
        assert!((p[0].1[0] - 0.140625).abs() < 1e-9 && (p[0].1[2] - 550.0 / 640.0).abs() < 1e-9);
    }

    #[test]
    fn times_follow_the_song_and_the_view_fills_the_window() {
        let s = [Shape { at_ms: 0, part: ALL }, Shape { at_ms: 50_000, part: [0.0, 0.1, 1.0, 0.8] }];
        let map = [crate::video::Segment { start_ms: 0, twin_start_ms: 20_000, duration_ms: 60_000 }];
        assert_eq!(on_song(&s, &map).iter().map(|x| x.at_ms).collect::<Vec<_>>(), [0, 30_000]);
        let (zoom, x, y) = view([0.0, 0.1, 1.0, 0.7]);
        assert!((zoom - (1.0f64 / 0.7).log2()).abs() < 1e-9 && x.abs() < 1e-9 && (y - 0.05).abs() < 1e-9);
    }
}
