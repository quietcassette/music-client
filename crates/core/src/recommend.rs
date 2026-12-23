//! Home recommendations (UI_SPEC 4.2): a small deterministic v1, not a claimed-optimal personalizer.
//!
//! Source: YouTube Music track radio (`Remote::radio`) seeded from the user's real recent plays. There is no
//! personalized Home feed in the pinned RustyPipe (checked), so every item is tagged with the seed track it
//! came from and that tag is the only "why" shown. Bounded: <= 5 seeds, <= 3 concurrent requests, 30 min cache.

use crate::domain::{HistoryEntry, TrackMeta};
use crate::error::CoreResult;
use crate::remote::Remote;
use crate::service::{Core, Session};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const MAX_SEEDS: usize = 5;
pub const REC_LIMIT: usize = 80;
pub const REC_TTL: Duration = Duration::from_secs(30 * 60);
/// Max tracks per artist among the first 10 (relaxed if the pool is too small to fill the shelf).
const ARTIST_CAP: usize = 2;
const W_UPSTREAM: f32 = 0.40;
const W_AFFINITY: f32 = 0.30;
const W_RECENCY: f32 = 0.20;
const W_LIKED: f32 = 0.10;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Recommendation {
    pub track: TrackMeta,
    /// Title of the recently played track whose radio this came from (the truthful source tag).
    pub because: String,
}

/// Redacted development diagnostics: counts only, no ids, no tokens.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecDiag {
    pub seeds: Vec<String>,
    pub per_seed_candidates: Vec<usize>,
    pub failed_seeds: usize,
    pub candidates: usize,
    pub rejected_known: usize,
    pub rejected_duplicate: usize,
    pub cached: bool,
}

#[derive(Debug, Clone)]
pub struct Cand {
    pub seed_idx: usize,
    pub seed_title: String,
    pub rank: usize,
    pub of: usize,
    pub track: TrackMeta,
}

fn artist_key(t: &TrackMeta) -> String {
    t.artist_id.clone().unwrap_or_else(|| t.artist_name.to_lowercase())
}

const VARIANT_WORDS: [&str; 12] = ["remaster", "mono", "stereo", "deluxe", "bonus", "version", "edit", "explicit", "clean", "anniversary", "expanded", "reissue"];

/// Identity of a recording ignoring release noise: "Song (2011 Remaster)" and "Song - Mono Version" both reduce to
/// "song". Live, remix, acoustic and demo cuts keep their own identity (different recordings).
pub fn variant_key(t: &TrackMeta) -> String {
    let mut title = t.title.to_lowercase();
    // drop (...) and [...] groups that only describe a release variant
    loop {
        let Some(open) = title.find(|c| c == '(' || c == '[') else { break };
        let close_ch = if title.as_bytes()[open] == b'(' { ')' } else { ']' };
        let Some(rel) = title[open..].find(close_ch) else { break };
        let end = open + rel + 1;
        let inner = &title[open + 1..end - 1];
        if VARIANT_WORDS.iter().any(|w| inner.contains(w)) { title.replace_range(open..end, ""); } else { break; }
    }
    // drop a " - ... remaster/version" suffix
    if let Some(i) = title.rfind(" - ") {
        if VARIANT_WORDS.iter().any(|w| title[i + 3..].contains(w)) { title.truncate(i); }
    }
    let norm: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}|{}", norm, t.artist_name.to_lowercase())
}

/// Newest distinct-artist plays first, so the seeds are different tastes, not one album.
pub fn pick_seeds(history: &[HistoryEntry], max: usize) -> Vec<TrackMeta> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in history {
        if out.len() >= max { break; }
        // Own files (`local.rs`) are unknown to the provider.
        if !crate::local::is_local(&h.track.id) && seen.insert(artist_key(&h.track)) { out.push(h.track.clone()); }
    }
    out
}

/// Score, de-duplicate, drop known tracks and diversify. Pure, so it is unit-tested offline.
pub fn rank(
    cands: Vec<Cand>,
    known: &HashSet<String>,
    known_variants: &HashSet<String>,
    recent_artists: &HashMap<String, u32>,
    liked_artists: &HashSet<String>,
    limit: usize,
    diag: &mut RecDiag,
) -> Vec<Recommendation> {
    let max_recent = recent_artists.values().copied().max().unwrap_or(0).max(1) as f32;
    // Missing inputs are omitted and the remaining weights renormalised, never treated as dislike.
    let use_liked = !liked_artists.is_empty();
    let use_aff = !recent_artists.is_empty();
    let wsum = W_UPSTREAM + W_RECENCY + if use_aff { W_AFFINITY } else { 0.0 } + if use_liked { W_LIKED } else { 0.0 };

    let mut best: HashMap<String, (f32, Cand)> = HashMap::new();
    for c in cands {
        diag.candidates += 1;
        if known.contains(&c.track.id) || known_variants.contains(&variant_key(&c.track)) { diag.rejected_known += 1; continue; }
        let a = artist_key(&c.track);
        let upstream = 1.0 - c.rank as f32 / c.of.max(1) as f32;
        let aff = recent_artists.get(&a).copied().unwrap_or(0) as f32 / max_recent;
        let rec = 1.0 - c.seed_idx as f32 / MAX_SEEDS as f32;
        let liked = if liked_artists.contains(&a) { 1.0 } else { 0.0 };
        let score = (W_UPSTREAM * upstream + W_RECENCY * rec + if use_aff { W_AFFINITY * aff } else { 0.0 } + if use_liked { W_LIKED * liked } else { 0.0 }) / wsum;
        // one entry per recording: same id, or the same title/artist once release-variant noise is removed
        match best.get_mut(&variant_key(&c.track)) {
            Some(b) => { diag.rejected_duplicate += 1; if score > b.0 { *b = (score, c); } }
            None => { best.insert(variant_key(&c.track), (score, c)); }
        }
    }
    let mut v: Vec<(f32, Cand)> = best.into_values().collect();
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.seed_idx.cmp(&b.1.seed_idx)).then(a.1.rank.cmp(&b.1.rank)));

    let mut out: Vec<Recommendation> = Vec::new();
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut deferred = Vec::new();
    for (_, c) in v {
        let a = artist_key(&c.track);
        let n = per_artist.entry(a).or_insert(0);
        if out.len() < 10 && *n >= ARTIST_CAP { deferred.push(c); continue; }
        *n += 1;
        out.push(Recommendation { because: c.seed_title.clone(), track: c.track });
        if out.len() >= limit { return out; }
    }
    // Pool too small to fill the shelf with the cap: relax it.
    for c in deferred {
        if out.len() >= limit { break; }
        out.push(Recommendation { because: c.seed_title.clone(), track: c.track });
    }
    out
}

pub(crate) struct RecEntry { pub at: Instant, pub key: String, pub items: Vec<Recommendation>, pub diag: RecDiag }

impl<R: Remote> Core<R> {
    /// Recommendations from the user's own recent plays. `force` bypasses the 30 min per-account cache.
    /// `Ok` + empty = nothing to seed from (no history); `Err` only when every seed request failed.
    pub async fn recommend(&self, s: Session, force: bool) -> CoreResult<(Vec<Recommendation>, RecDiag)> {
        let history = self.db.history(s.account, 60)?;
        let seeds = pick_seeds(&history, MAX_SEEDS);
        if seeds.is_empty() { return Ok((vec![], RecDiag::default())); }
        let key = seeds.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(",");
        if !force {
            if let Some(e) = self.rec_cache.lock().unwrap().get(&s.account) {
                if e.key == key && e.at.elapsed() < REC_TTL {
                    let mut d = e.diag.clone();
                    d.cached = true;
                    return Ok((e.items.clone(), d));
                }
            }
        }
        // Concurrency <= 3.
        let fetch = |i: usize| { let id = seeds.get(i).map(|t| t.id.clone()); async move { match id { Some(id) => Some(self.remote.radio(&id).await), None => None } } };
        let (r0, r1, r2) = tokio::join!(fetch(0), fetch(1), fetch(2));
        let (r3, r4) = tokio::join!(fetch(3), fetch(4));
        let results: [Option<CoreResult<Vec<TrackMeta>>>; MAX_SEEDS] = [r0, r1, r2, r3, r4];

        let mut diag = RecDiag { seeds: seeds.iter().map(|t| t.title.clone()).collect(), ..Default::default() };
        let mut cands = Vec::new();
        let mut first_err = None;
        for (i, r) in results.into_iter().enumerate() {
            match r {
                Some(Ok(tracks)) => {
                    diag.per_seed_candidates.push(tracks.len());
                    let of = tracks.len();
                    for (rank, track) in tracks.into_iter().enumerate() {
                        cands.push(Cand { seed_idx: i, seed_title: seeds[i].title.clone(), rank, of, track });
                    }
                }
                Some(Err(e)) => { diag.failed_seeds += 1; diag.per_seed_candidates.push(0); first_err.get_or_insert(e); }
                None => {}
            }
        }
        if cands.is_empty() {
            if let Some(e) = first_err { return Err(e); }
        }
        let mut known: HashSet<String> = history.iter().map(|h| h.track.id.clone()).collect();
        let liked = self.db.liked_tracks(s.account).unwrap_or_default();
        known.extend(liked.iter().map(|t| t.id.clone()));
        let mut recent_artists: HashMap<String, u32> = HashMap::new();
        for h in &history { *recent_artists.entry(artist_key(&h.track)).or_insert(0) += 1; }
        let liked_artists: HashSet<String> = liked.iter().map(artist_key).collect();
        let known_variants: HashSet<String> = history.iter().map(|h| &h.track).chain(liked.iter()).map(variant_key).collect();
        let items = rank(cands, &known, &known_variants, &recent_artists, &liked_artists, REC_LIMIT, &mut diag);
        let mut cache = self.rec_cache.lock().unwrap();
        if cache.len() >= 8 { cache.clear(); } // bounded: at most a handful of accounts
        cache.insert(s.account, RecEntry { at: Instant::now(), key, items: items.clone(), diag: diag.clone() });
        Ok((items, diag))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, artist: &str) -> TrackMeta {
        TrackMeta { id: id.into(), title: format!("T {id}"), duration_s: Some(200), artist_name: artist.into(), artist_id: None, album_id: None, album_title: None, cover_url: None }
    }
    fn he(id: &str, artist: &str) -> HistoryEntry { HistoryEntry { track: t(id, artist), played_label: None } }
    fn cand(seed: usize, rank: usize, of: usize, id: &str, artist: &str) -> Cand {
        Cand { seed_idx: seed, seed_title: format!("seed{seed}"), rank, of, track: t(id, artist) }
    }

    #[test]
    fn seeds_are_distinct_artists_newest_first() {
        let h = vec![he("a1", "A"), he("a2", "A"), he("b1", "B"), he("c1", "C"), he("d1", "D")];
        let s = pick_seeds(&h, 3);
        assert_eq!(s.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["a1", "b1", "c1"]);
    }

    #[test]
    fn rank_drops_known_dedupes_and_caps_artists() {
        let known: HashSet<String> = ["k1".to_string()].into();
        let mut c = vec![cand(0, 0, 20, "k1", "X")]; // known: dropped
        for i in 0..6 { c.push(cand(0, i + 1, 20, &format!("x{i}"), "X")); } // one artist floods
        for i in 0..8 { c.push(cand(1, i, 20, &format!("y{i}"), &format!("Y{i}"))); }
        c.push(cand(1, 0, 20, "y0", "Y0")); // duplicate id from another seed
        let mut d = RecDiag::default();
        let out = rank(c, &known, &HashSet::new(), &HashMap::new(), &HashSet::new(), 12, &mut d);
        assert_eq!(d.rejected_known, 1);
        assert_eq!(d.rejected_duplicate, 1);
        assert!(out.iter().all(|r| r.track.id != "k1"));
        let ids: HashSet<_> = out.iter().map(|r| r.track.id.clone()).collect();
        assert_eq!(ids.len(), out.len(), "no duplicate ids");
        let x_in_first_10 = out.iter().take(10).filter(|r| r.track.artist_name == "X").count();
        assert!(x_in_first_10 <= ARTIST_CAP, "artist cap in first 10, got {x_in_first_10}");
    }

    fn tt(id: &str, title: &str, artist: &str) -> TrackMeta { TrackMeta { title: title.into(), ..t(id, artist) } }

    #[test]
    fn variant_key_merges_release_noise_but_not_live_or_remix() {
        let k = |x: &str| variant_key(&tt("i", x, "Band"));
        assert_eq!(k("Song (2011 Remaster)"), k("Song"));
        assert_eq!(k("Song - Mono Version"), k("Song"));
        assert_eq!(k("Song [Deluxe Edition]"), k("Song"));
        assert_ne!(k("Song (Live)"), k("Song"));
        assert_ne!(k("Song (Remix)"), k("Song"));
        assert_ne!(variant_key(&tt("i", "Song", "Other")), k("Song"));
    }

    #[test]
    fn rank_drops_variants_of_known_and_collapses_variant_duplicates() {
        let known_variants: HashSet<String> = [variant_key(&tt("h", "Played Song", "A"))].into();
        let c = vec![
            Cand { seed_idx: 0, seed_title: "s".into(), rank: 0, of: 10, track: tt("r1", "Played Song (Remastered 2009)", "A") },
            Cand { seed_idx: 0, seed_title: "s".into(), rank: 1, of: 10, track: tt("n1", "New Song", "B") },
            Cand { seed_idx: 1, seed_title: "s".into(), rank: 2, of: 10, track: tt("n2", "New Song - 2011 Remaster", "B") },
        ];
        let mut d = RecDiag::default();
        let out = rank(c, &HashSet::new(), &known_variants, &HashMap::new(), &HashSet::new(), 12, &mut d);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].track.id, "n1");
        assert_eq!(d.rejected_known, 1);
        assert_eq!(d.rejected_duplicate, 1);
    }

    #[test]
    fn small_pool_relaxes_cap_and_affinity_boosts() {
        // only one artist available: cap is relaxed so the shelf is not left near-empty
        let c: Vec<Cand> = (0..5).map(|i| cand(0, i, 5, &format!("x{i}"), "X")).collect();
        let mut d = RecDiag::default();
        assert_eq!(rank(c, &HashSet::new(), &HashSet::new(), &HashMap::new(), &HashSet::new(), 12, &mut d).len(), 5);
        // same upstream rank, but artist B is one the user plays often: B first
        let c = vec![cand(0, 3, 10, "a", "A"), cand(0, 3, 10, "b", "B")];
        let recent: HashMap<String, u32> = [("b".to_string(), 5)].into();
        let out = rank(c, &HashSet::new(), &HashSet::new(), &recent, &HashSet::new(), 12, &mut RecDiag::default());
        assert_eq!(out[0].track.id, "b");
        assert_eq!(out[0].because, "seed0");
    }
}
