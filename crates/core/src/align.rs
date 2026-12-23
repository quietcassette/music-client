//! Where a song and another version of it (its music video) line up, found by comparing the two recordings. A video may start with
//! an intro, pause the song for a scene or be cut differently, so there is no single offset. Used to switch between the two at the
//! same musical moment and to time the song's lyrics to the video. When the recordings do not match, the answer is "unknown".

/// Samples per second `compare` expects (mono, 16 bit).
pub const RATE: usize = 8000;
const HOP: usize = 256; // 32 ms
const FFT: usize = 1024;
const BANDS: usize = 24;
/// Compared stretch and step between stretches, in frames (12 s and 6 s).
const WIN: usize = 375;
const STEP: usize = 187;
/// Similarity (0 to 1) from which two stretches are clearly the same recording.
const SAME: f32 = 0.45;

/// `song_ms` in the song is heard at `video_ms` in the video. Holds until the next anchor.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct Anchor {
    pub song_ms: i64,
    pub video_ms: i64,
}

pub fn to_video(map: &[Anchor], song_ms: i64) -> i64 {
    let a = map.iter().rev().find(|a| a.song_ms <= song_ms).or(map.first());
    a.map_or(song_ms, |a| song_ms + a.video_ms - a.song_ms).max(0)
}

pub fn to_song(map: &[Anchor], video_ms: i64) -> i64 {
    let i = map.iter().rposition(|a| a.video_ms <= video_ms).unwrap_or(0);
    let Some(a) = map.get(i) else { return video_ms };
    // In a scene the video adds, the song waits at the place where it goes on.
    let until = map.get(i + 1).map_or(i64::MAX, |n| n.song_ms);
    (video_ms + a.song_ms - a.video_ms).min(until).max(0)
}

fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (ws, wc) = (-2.0 * std::f32::consts::PI / len as f32).sin_cos();
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in s..s + len / 2 {
                let (a, b) = (k, k + len / 2);
                let (tr, ti) = (re[b] * cr - im[b] * ci, re[b] * ci + im[b] * cr);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wc - ci * ws, cr * ws + ci * wc);
            }
        }
        len <<= 1;
    }
}

/// How the sound changes from moment to moment in each band: the same for a louder, quieter or differently mastered copy.
fn features(pcm: &[i16]) -> Vec<[f32; BANDS]> {
    let edge = |b: usize| (200.0 * (3500.0f32 / 200.0).powf(b as f32 / BANDS as f32) * FFT as f32 / RATE as f32) as usize;
    let window: Vec<f32> = (0..FFT).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT as f32).cos()).collect();
    let mut level: Vec<[f32; BANDS]> = Vec::with_capacity(pcm.len() / HOP);
    let (mut re, mut im) = (vec![0f32; FFT], vec![0f32; FFT]);
    for at in (0..pcm.len().saturating_sub(FFT)).step_by(HOP) {
        for i in 0..FFT {
            re[i] = pcm[at + i] as f32 / 32768.0 * window[i];
        }
        im.fill(0.0);
        fft(&mut re, &mut im);
        level.push(std::array::from_fn(|b| {
            let (lo, hi) = (edge(b), edge(b + 1).max(edge(b) + 1));
            ((lo..hi).map(|k| re[k] * re[k] + im[k] * im[k]).sum::<f32>() / (hi - lo) as f32 + 1e-4).ln()
        }));
    }
    (0..level.len())
        .map(|t| {
            let before = &level[t.saturating_sub(3)];
            let mut d: [f32; BANDS] = std::array::from_fn(|b| level[t][b] - before[b]);
            let norm = d.iter().map(|x| x * x).sum::<f32>().sqrt();
            // Near-silence and held notes say nothing about position.
            if norm > 0.8 { d.iter_mut().for_each(|x| *x /= norm) } else { d = [0.0; BANDS] }
            d
        })
        .collect()
}

fn likeness(a: &[[f32; BANDS]], b: &[[f32; BANDS]], every: usize) -> f32 {
    let (mut dot, mut n) = (0f32, 0f32);
    for (x, y) in a.iter().zip(b).step_by(every) {
        let mut s = 0f32;
        for k in 0..BANDS {
            s += x[k] * y[k];
        }
        dot += s;
        n += if x[0] != 0.0 || x[BANDS - 1] != 0.0 { 1.0 } else { 0.0 };
    }
    if n * (every as f32) < WIN as f32 / 5.0 { 0.0 } else { dot / n }
}

/// One place in the video that a stretch of the song could be.
#[derive(Clone, Copy)]
struct Spot {
    song: usize,
    offset: f32,
    like: f32,
}

/// A stretch has to beat this to count for a match, and a change of offset has to be worth this much more likeness later on.
const NEUTRAL: f32 = 0.35;
const EDIT_COST: f32 = 0.7;

/// Offsets (video minus song, in frames) that hold from a song frame on. `None` = not recognisably the same recording.
///
/// Repeating music resembles itself in many places, so no stretch is placed on its own. Each gets every place it could be, and the
/// best run through the whole song wins: always forward in the video, with as few edits as possible.
fn offsets(song: &[[f32; BANDS]], video: &[[f32; BANDS]]) -> Option<Vec<(usize, f32)>> {
    if song.len() < WIN || video.len() < WIN {
        return None;
    }
    let last = video.len() - WIN;
    let score = |s: usize, v: i64| if v < 0 || v as usize > last { 0.0 } else { likeness(&song[s..s + WIN], &video[v as usize..v as usize + WIN], 1) };
    // Best position within a few frames of `v`, between frames too.
    let refine = |s: usize, v: i64| {
        let (like, at) = (v - 3..=v + 3).map(|x| (score(s, x), x)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
        let (l, r) = (score(s, at - 1), score(s, at + 1));
        let bend = l - 2.0 * like + r;
        let part = if bend < -1e-6 { (0.5 * (l - r) / bend).clamp(-0.5, 0.5) } else { 0.0 };
        Spot { song: s, offset: at as f32 + part - s as f32, like }
    };
    let starts: Vec<usize> = (0..=song.len() - WIN).step_by(STEP).collect();
    let look = |s: usize| -> Vec<Spot> {
        let rough: Vec<f32> = (0..=last).step_by(2).map(|v| likeness(&song[s..s + WIN], &video[v..v + WIN], 2)).collect();
        let mut peaks: Vec<usize> = (0..rough.len()).filter(|&i| rough[i] > NEUTRAL && rough[i.saturating_sub(4)..(i + 5).min(rough.len())].iter().all(|x| *x <= rough[i])).collect();
        peaks.sort_by(|&a, &b| rough[b].total_cmp(&rough[a]));
        peaks.truncate(10);
        peaks.into_iter().map(|p| refine(s, p as i64 * 2)).collect()
    };
    let mut spots: Vec<Vec<Spot>> = std::thread::scope(|t| {
        let n = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 6));
        let work: Vec<_> = starts.chunks(starts.len().div_ceil(n)).map(|c| t.spawn(move || c.iter().map(|&s| look(s)).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect()
    });
    // Offsets that do well somewhere are worth trying everywhere, also where a repeat scored a little higher.
    let mut common: Vec<(f32, f32)> = Vec::new();
    for x in spots.iter().flatten() {
        match common.iter_mut().find(|c| (c.0 - x.offset).abs() < 2.0) {
            Some(c) => c.1 += x.like - NEUTRAL,
            None => common.push((x.offset, x.like - NEUTRAL)),
        }
    }
    common.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (&s, list) in starts.iter().zip(&mut spots) {
        for c in common.iter().take(8) {
            if !list.iter().any(|x| (x.offset - c.0).abs() < 2.0) {
                let x = refine(s, s as i64 + c.0.round() as i64);
                if x.like > NEUTRAL * 0.8 {
                    list.push(x);
                }
            }
        }
    }
    let all: Vec<Spot> = spots.into_iter().flatten().collect();
    let mut best: Vec<(f32, Option<usize>)> = Vec::with_capacity(all.len());
    for (i, x) in all.iter().enumerate() {
        let mut from = (0f32, None);
        for (j, y) in all[..i].iter().enumerate().filter(|(_, y)| y.song < x.song) {
            let same = (x.offset - y.offset).abs() < 2.0;
            if !same && x.song as f32 + x.offset < y.song as f32 + y.offset + STEP as f32 / 2.0 {
                continue; // backwards in the video
            }
            let sum = best[j].0 - if same { 0.0 } else { EDIT_COST };
            if sum > from.0 {
                from = (sum, Some(j));
            }
        }
        best.push((from.0 + x.like - NEUTRAL, from.1));
    }
    let mut at = (0..all.len()).max_by(|&a, &b| best[a].0.total_cmp(&best[b].0));
    let mut run: Vec<Spot> = Vec::new();
    while let Some(i) = at {
        run.push(all[i]);
        at = best[i].1;
    }
    run.reverse();
    // Enough of the shorter recording has to be found, and found clearly.
    let possible = (song.len().min(video.len()) - WIN) / STEP + 1;
    let clear = run.iter().filter(|x| x.like >= SAME).count();
    if clear * 5 < possible * 2 {
        return None;
    }
    let mut out: Vec<(usize, f32)> = Vec::new();
    for (i, x) in run.iter().enumerate() {
        // Between edits the offset is constant: take the middle value, so one uncertain stretch does not shift anything.
        if i > 0 && (run[i - 1].offset - x.offset).abs() < 2.0 {
            continue;
        }
        let mut same: Vec<f32> = vec![x.offset];
        same.extend(run[i + 1..].iter().zip(&run[i..]).take_while(|(n, p)| (n.offset - p.offset).abs() < 2.0).map(|(n, _)| n.offset));
        same.sort_by(f32::total_cmp);
        out.push((x.song, same[same.len() / 2]));
    }
    Some(out)
}

pub fn compare(song: &[i16], video: &[i16]) -> Option<Vec<Anchor>> {
    let (s, v) = std::thread::scope(|t| {
        let a = t.spawn(|| features(song));
        let b = features(video);
        (a.join().unwrap(), b)
    });
    let found = offsets(&s, &v)?;
    let ms = |frames: f32| (frames * HOP as f32 * 1000.0 / RATE as f32).round() as i64;
    let mut out: Vec<Anchor> = Vec::new();
    for (i, &(from, o)) in found.iter().enumerate() {
        // The change happened somewhere inside the stretch where the old offset stopped matching.
        let from = if i == 0 { 0.0 } else if (o - found[i - 1].1).abs() > 2.0 { edit_point(&s, &v, from, found[i - 1].1, o) as f32 } else { from as f32 };
        out.push(Anchor { song_ms: ms(from), video_ms: ms(from + o) });
    }
    Some(out)
}

/// The song frame at which the video changes from one offset to another: the split that fits both sides best.
fn edit_point(s: &[[f32; BANDS]], v: &[[f32; BANDS]], from: usize, old: f32, new: f32) -> usize {
    let (lo, hi) = (from.saturating_sub(STEP + WIN / 2), (from + WIN / 2).min(s.len()));
    let fit = |t: usize, o: f32| {
        let k = t as i64 + o.round() as i64;
        if k < 0 || k as usize >= v.len() { 0.0 } else { (0..BANDS).map(|b| s[t][b] * v[k as usize][b]).sum::<f32>() }
    };
    let mut sum: f32 = (lo..hi).map(|t| fit(t, new)).sum();
    let mut best = (sum, lo);
    for t in lo..hi {
        sum += fit(t, old) - fit(t, new);
        if sum > best.0 {
            best = (sum, t + 1);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Music-like test sound: a new random chord every 180 to 420 ms.
    fn tune(seed: u32, secs: usize) -> Vec<i16> {
        let mut r = seed;
        let mut next = move || {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            r
        };
        let mut out = Vec::new();
        while out.len() < secs * RATE {
            let len = RATE * (180 + next() as usize % 240) / 1000;
            let f: Vec<f32> = (0..3).map(|_| 220.0 * 2f32.powf((next() % 40) as f32 / 12.0)).collect();
            for i in 0..len {
                let t = i as f32 / RATE as f32;
                let env = (-4.0 * t).exp();
                out.push((f.iter().map(|f| (2.0 * std::f32::consts::PI * f * t).sin()).sum::<f32>() * env * 5000.0) as i16);
            }
        }
        out.truncate(secs * RATE);
        out
    }

    #[test]
    fn an_intro_and_a_scene_in_the_middle_are_found() {
        let song = tune(7, 120);
        let cut = 61 * RATE;
        // 9.4 s intro, the first 61 s quieter, a 15 s scene, then the rest.
        let mut video = tune(99, 10)[..RATE * 94 / 10].to_vec();
        video.extend(song[..cut].iter().map(|x| x / 2));
        video.extend(tune(123, 15));
        video.extend(&song[cut..]);
        let map = compare(&song, &video).expect("same recording");
        for (s, want) in [(5_000, 14_400), (40_000, 49_400), (59_000, 68_400), (63_000, 87_400), (110_000, 134_400)] {
            let got = to_video(&map, s);
            assert!((got - want).abs() < 60, "song {s}: {got} not {want} in {map:?}");
            assert!((to_song(&map, want) - s).abs() < 60, "back from {want} in {map:?}");
        }
    }

    #[test]
    fn repeating_music_and_a_shorter_edit_stay_in_order() {
        // A 4 s loop under everything, like dance music, with a tune on top; the video leaves out 30 s.
        let (bar, tune) = (tune(5, 4), tune(7, 150));
        let song: Vec<i16> = tune.iter().enumerate().map(|(i, x)| x / 3 + bar[i % bar.len()] / 2).collect();
        let video = [&song[8 * RATE..60 * RATE], &song[90 * RATE..]].concat();
        let map = compare(&song, &video).expect("same recording");
        assert!(map.windows(2).all(|m| m[0].song_ms < m[1].song_ms && m[0].video_ms <= m[1].video_ms), "{map:?}");
        for (s, want) in [(20_000, 12_000), (55_000, 47_000), (95_000, 57_000), (140_000, 102_000)] {
            assert!((to_video(&map, s) - want).abs() < 60, "song {s}: {} not {want} in {map:?}", to_video(&map, s));
        }
    }

    #[test]
    fn the_same_recording_has_no_offset_and_another_song_has_no_answer() {
        let song = tune(7, 90);
        let map = compare(&song, &song).unwrap();
        assert!(map.iter().all(|a| (a.song_ms - a.video_ms).abs() < 10), "{map:?}");
        assert_eq!(compare(&song, &tune(8, 90)), None);
        assert_eq!(compare(&song, &vec![0; 90 * RATE]), None);
        assert_eq!((to_video(&[], 5), to_song(&[], 5)), (5, 5));
    }
}
