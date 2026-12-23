//! Local listening statistics storage and aggregation (Phase 5).
//!
//! All timestamps are stored as UTC Unix seconds. Grouping into local calendar days,
//! weekdays, hours, and years uses `LocalTz` (defaulting to SQLite's OS-backed `'localtime'`)
//! with proportional boundary splitting so sessions crossing midnight, year-end, or DST
//! transitions are attributed accurately.

use crate::db::{now_secs, Db};
use crate::domain::TrackMeta;
use crate::error::CoreResult;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub fn qualifies_as_play(listened_ms: u64, track_duration_ms: Option<u64>) -> bool {
    if listened_ms >= 30_000 {
        return true;
    }
    if let Some(d) = track_duration_ms {
        if d > 0 && d < 60_000 && listened_ms * 2 >= d {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone)]
pub struct ListenRecord {
    pub session_id: String,
    pub account_id: i64,
    pub track: TrackMeta,
    pub started_at: i64,
    pub ended_at: i64,
    pub listened_ms: u64,
    pub track_duration_ms: Option<u64>,
    pub qualified_play: bool,
    pub skipped: bool,
    pub end_reason: String,
    pub source_context: Option<String>,
    /// Active-playback milliseconds per UTC minute `(utc_minute, ms)`, kept only when a session spans more than
    /// one minute. Lets stats attribute time to the day/hour it was really heard (pauses/seeks/stalls across
    /// midnight do not smear). Empty = fall back to spreading over `[started_at, ended_at]`.
    pub timeline: Vec<(i64, u64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenExportRow {
    pub session_id: String,
    pub track_id: String,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub album_id: Option<String>,
    pub album_title: Option<String>,
    pub started_at: i64,
    pub ended_at: i64,
    pub listened_ms: i64,
    pub track_duration_ms: Option<i64>,
    pub qualified_play: bool,
    pub skipped: bool,
    pub end_reason: String,
    pub source_context: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDt {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// 0 = Sunday .. 6 = Saturday
    pub weekday: u8,
    pub hour: u8,
}

impl LocalDt {
    pub fn day_key(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
    pub fn jdn(&self) -> i64 {
        jdn(self.year, self.month, self.day)
    }
}

/// Civil calendar date to Julian Day Number (immune to DST 23h/25h days).
pub fn jdn(y: i32, m: u8, d: u8) -> i64 {
    let y = y as i64;
    let m = m as i64;
    let d = d as i64;
    let a = (14 - m) / 12;
    let y2 = y + 4800 - a;
    let m2 = m + 12 * a - 3;
    d + (153 * m2 + 2) / 5 + 365 * y2 + y2 / 4 - y2 / 100 + y2 / 400 - 32045
}

pub trait LocalTz {
    fn to_local(&self, utc_secs: i64) -> LocalDt;
}

pub struct SqliteLocalTz<'a> {
    conn: &'a Connection,
}

impl<'a> LocalTz for SqliteLocalTz<'a> {
    fn to_local(&self, utc_secs: i64) -> LocalDt {
        let s: String = self
            .conn
            .query_row(
                "SELECT strftime('%Y %m %d %w %H', ?1, 'unixepoch', 'localtime')",
                [utc_secs],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "1970 01 01 4 00".into());
        let mut p = s.split_whitespace();
        let year = p.next().and_then(|v| v.parse().ok()).unwrap_or(1970);
        let month = p.next().and_then(|v| v.parse().ok()).unwrap_or(1);
        let day = p.next().and_then(|v| v.parse().ok()).unwrap_or(1);
        let weekday = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let hour = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        LocalDt { year, month, day, weekday, hour }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopSongStat {
    pub track: TrackMeta,
    pub plays: i64,
    pub secs: i64,
    pub skips: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopArtistStat {
    pub id: Option<String>,
    pub name: String,
    pub thumbnail: Option<String>,
    pub plays: i64,
    pub secs: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TopAlbumStat {
    pub id: Option<String>,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub thumbnail: Option<String>,
    pub plays: i64,
    pub secs: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstSongStat {
    pub track: TrackMeta,
    pub at: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsSummary {
    pub secs: i64,
    pub prev_secs: Option<i64>,
    pub plays: i64,
    pub skips: i64,
    pub songs: i64,
    pub new_songs: i64,
    pub artists: i64,
    pub albums: i64,
    pub days: Vec<(String, i64)>,
    pub hours: Vec<i64>,
    pub top_songs: Vec<TopSongStat>,
    pub top_artists: Vec<TopArtistStat>,
    pub top_albums: Vec<TopAlbumStat>,
    pub first_song: Option<FirstSongStat>,
    pub first_at: Option<i64>,
    pub prior_history_count: i64,
    pub available_years: Vec<i32>,
    pub streak: i64,
    pub best_streak: i64,
}

struct RawListen {
    track: TrackMeta,
    album_cover: Option<String>,
    artist_avatar: Option<String>,
    timeline: Vec<(i64, u64)>,
    started_at: i64,
    ended_at: i64,
    listened_ms: i64,
    qualified: bool,
    skipped: bool,
}

impl Db {
    pub fn upsert_listen(&self, r: &ListenRecord) -> CoreResult<()> {
        if r.listened_ms < 1_000 {
            return Ok(());
        }
        self.with(|c| {
            c.execute(
                "INSERT INTO listens(
                   session_id, account_id, track_id, title, artist_name, artist_id,
                   album_id, album_title, cover_url, started_at, ended_at, listened_ms,
                   track_duration_ms, qualified_play, skipped, end_reason, source_context, timeline_json
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
                 ON CONFLICT(session_id) DO UPDATE SET
                   ended_at = excluded.ended_at,
                   listened_ms = excluded.listened_ms,
                   track_duration_ms = COALESCE(excluded.track_duration_ms, listens.track_duration_ms),
                   qualified_play = excluded.qualified_play,
                   skipped = excluded.skipped,
                   end_reason = excluded.end_reason,
                   timeline_json = COALESCE(excluded.timeline_json, listens.timeline_json)",
                params![
                    r.session_id,
                    r.account_id,
                    r.track.id,
                    r.track.title,
                    r.track.artist_name,
                    r.track.artist_id,
                    r.track.album_id,
                    r.track.album_title,
                    r.track.cover_url,
                    r.started_at,
                    r.ended_at.max(r.started_at),
                    r.listened_ms as i64,
                    r.track_duration_ms.map(|v| v as i64),
                    if r.qualified_play { 1 } else { 0 },
                    if r.skipped { 1 } else { 0 },
                    r.end_reason,
                    r.source_context,
                    if r.timeline.is_empty() { None } else { serde_json::to_string(&r.timeline).ok() },
                ],
            )?;
            Ok(())
        })
    }

    /// The same listener under another account row (another channel of the Google account).
    pub fn move_listens(&self, from: i64, to: i64) -> CoreResult<()> {
        if from == to {
            return Ok(());
        }
        self.with(|c| Ok(c.execute("UPDATE listens SET account_id=?2 WHERE account_id=?1", [from, to]).map(|_| ())?))
    }
    pub fn clear_listens(&self, account_id: i64) -> CoreResult<u64> {
        self.with(|c| {
            let n = c.execute("DELETE FROM listens WHERE account_id=?1", [account_id])?;
            Ok(n as u64)
        })
    }

    pub fn export_listens(&self, account_id: i64) -> CoreResult<Vec<ListenExportRow>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT session_id, track_id, title, artist_name, artist_id, album_id, album_title,
                        started_at, ended_at, listened_ms, track_duration_ms, qualified_play,
                        skipped, end_reason, source_context
                 FROM listens WHERE account_id=?1 ORDER BY started_at ASC, id ASC",
            )?;
            let rows = stmt
                .query_map([account_id], |r| {
                    Ok(ListenExportRow {
                        session_id: r.get(0)?,
                        track_id: r.get(1)?,
                        title: r.get(2)?,
                        artist_name: r.get(3)?,
                        artist_id: r.get(4)?,
                        album_id: r.get(5)?,
                        album_title: r.get(6)?,
                        started_at: r.get(7)?,
                        ended_at: r.get(8)?,
                        listened_ms: r.get(9)?,
                        track_duration_ms: r.get(10)?,
                        qualified_play: r.get::<_, i64>(11)? != 0,
                        skipped: r.get::<_, i64>(12)? != 0,
                        end_reason: r.get(13)?,
                        source_context: r.get(14)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn on_repeat_tracks(&self, account_id: i64, since_utc: i64, limit: usize) -> CoreResult<Vec<TrackMeta>> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT l.track_id,
                        COALESCE(t.title, MAX(l.title)),
                        COALESCE(t.duration_s, CAST(MAX(l.track_duration_ms) / 1000 AS INTEGER)),
                        COALESCE(t.artist_name, MAX(l.artist_name)),
                        COALESCE(t.artist_id, MAX(l.artist_id)),
                        COALESCE(t.album_id, MAX(l.album_id)),
                        COALESCE(t.album_title, MAX(l.album_title)),
                        COALESCE(t.cover_url, MAX(l.cover_url))
                 FROM listens l
                 LEFT JOIN tracks t ON t.id = l.track_id
                 WHERE l.account_id = ?1 AND l.started_at >= ?2 AND l.qualified_play = 1
                 GROUP BY l.track_id
                 HAVING SUM(l.qualified_play) >= 2
                 ORDER BY SUM(l.qualified_play) DESC, SUM(l.listened_ms) DESC
                 LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![account_id, since_utc, limit as i64], |r| {
                    Ok(TrackMeta {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        duration_s: r.get(2)?,
                        artist_name: r.get(3)?,
                        artist_id: r.get(4)?,
                        album_id: r.get(5)?,
                        album_title: r.get(6)?,
                        cover_url: r.get(7)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn query_stats(
        &self,
        account_id: i64,
        since: Option<i64>,
        until: Option<i64>,
        top_limit: usize,
    ) -> CoreResult<StatsSummary> {
        self.with(|c| {
            let tz = SqliteLocalTz { conn: c };
            query_stats_inner(c, &tz, account_id, since, until, top_limit, now_secs())
        })
    }

    pub fn query_stats_with_tz<T: LocalTz>(
        &self,
        tz: &T,
        account_id: i64,
        since: Option<i64>,
        until: Option<i64>,
        top_limit: usize,
        now_utc: i64,
    ) -> CoreResult<StatsSummary> {
        self.with(|c| query_stats_inner(c, tz, account_id, since, until, top_limit, now_utc))
    }
}

fn query_stats_inner<T: LocalTz>(
    c: &Connection,
    tz: &T,
    account_id: i64,
    since: Option<i64>,
    until: Option<i64>,
    top_limit: usize,
    now_utc: i64,
) -> CoreResult<StatsSummary> {
    let mut tz_cache: HashMap<i64, LocalDt> = HashMap::new();
    let mut local_of = |utc: i64| -> LocalDt {
        let bucket = utc.div_euclid(900);
        *tz_cache.entry(bucket).or_insert_with(|| tz.to_local(utc))
    };

    let mut stmt = c.prepare(
        "SELECT l.track_id,
                COALESCE(t.title, l.title),
                COALESCE(t.artist_name, l.artist_name),
                COALESCE(t.artist_id, l.artist_id),
                COALESCE(t.album_id, l.album_id),
                COALESCE(t.album_title, l.album_title),
                COALESCE(t.cover_url, l.cover_url),
                l.started_at, l.ended_at, l.listened_ms,
                COALESCE(t.duration_s * 1000, l.track_duration_ms),
                l.qualified_play, l.skipped,
                al.cover_url, ar.avatar_url, l.timeline_json
         FROM listens l
         LEFT JOIN tracks t ON t.id = l.track_id
         LEFT JOIN albums al ON al.id = COALESCE(t.album_id, l.album_id)
         LEFT JOIN artists ar ON ar.id = COALESCE(t.artist_id, l.artist_id)
         WHERE l.account_id = ?1
         ORDER BY l.started_at ASC, l.id ASC",
    )?;
    let all_rows: Vec<RawListen> = stmt
        .query_map([account_id], |r| {
            let dur_ms: Option<i64> = r.get(10)?;
            Ok(RawListen {
                track: TrackMeta {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    duration_s: dur_ms.map(|d| (d / 1000) as u32),
                    artist_name: r.get(2)?,
                    artist_id: r.get(3)?,
                    album_id: r.get(4)?,
                    album_title: r.get(5)?,
                    cover_url: r.get(6)?,
                },
                album_cover: r.get(13)?,
                artist_avatar: r.get(14)?,
                timeline: r.get::<_, Option<String>>(15)?.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default(),
                started_at: r.get(7)?,
                ended_at: r.get(8)?,
                listened_ms: r.get(9)?,
                qualified: r.get::<_, i64>(11)? != 0,
                skipped: r.get::<_, i64>(12)? != 0,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let first_at = all_rows.first().map(|r| r.started_at);
    let prior_history_count: i64 = match first_at {
        Some(fa) => c
            .query_row(
                "SELECT COUNT(*) FROM history WHERE account_id=?1 AND (played_at IS NULL OR played_at < ?2)",
                params![account_id, fa],
                |r| r.get(0),
            )
            .unwrap_or(0),
        None => c
            .query_row("SELECT COUNT(*) FROM history WHERE account_id=?1", [account_id], |r| r.get(0))
            .unwrap_or(0),
    };

    // Global streaks & available years across all recorded listens.
    let mut play_jdns: BTreeSet<i64> = BTreeSet::new();
    let mut years_set: BTreeSet<i32> = BTreeSet::new();
    let mut first_ever_track: HashMap<String, i64> = HashMap::new();
    for r in &all_rows {
        first_ever_track.entry(r.track.id.clone()).or_insert(r.started_at);
        if r.qualified {
            let dt = local_of(r.started_at);
            play_jdns.insert(dt.jdn());
            years_set.insert(dt.year);
        }
    }
    let available_years: Vec<i32> = years_set.into_iter().rev().collect();
    let today_jdn = local_of(now_utc).jdn();
    let (streak, best_streak) = compute_streaks(&play_jdns, today_jdn);

    let win_start = since.unwrap_or(i64::MIN / 2);
    let win_end = until.unwrap_or(i64::MAX / 2);
    let prev_window = since.map(|s| {
        let len = (until.unwrap_or(now_utc) - s).max(1);
        (s - len, s)
    });

    let mut total_ms: i64 = 0;
    let mut prev_ms: i64 = 0;
    let mut plays: i64 = 0;
    let mut skips: i64 = 0;
    let mut day_ms: BTreeMap<String, i64> = BTreeMap::new();
    let mut hours_ms: Vec<i64> = vec![0; 168];
    let mut first_song: Option<FirstSongStat> = None;

    struct SongAcc {
        track: TrackMeta,
        plays: i64,
        skips: i64,
        ms: i64,
    }
    let mut songs_map: HashMap<String, SongAcc> = HashMap::new();

    for r in &all_rows {
        // Previous window duration
        if let Some((ps, pe)) = prev_window {
            let ms = window_ms(r, ps, pe);
            prev_ms += ms;
        }

        // Current window overlap
        let in_win_ms = window_ms(r, win_start, win_end);
        let started_in_win = r.started_at >= win_start && r.started_at < win_end;
        if in_win_ms <= 0 && !started_in_win {
            continue;
        }

        total_ms += in_win_ms;

        if started_in_win {
            if first_song.is_none() && r.qualified {
                first_song = Some(FirstSongStat { track: r.track.clone(), at: r.started_at });
            }
            if r.qualified {
                plays += 1;
            }
            if r.skipped {
                skips += 1;
            }
        }

        // Split listened_ms across local day / hour boundaries
        if in_win_ms > 0 {
            let seg_s = r.started_at.max(win_start);
            let seg_e = r.ended_at.min(win_end).max(seg_s);
            let s_dt = local_of(seg_s);
            let e_dt = local_of(seg_e);
            if !r.timeline.is_empty() {
                // Exact attribution: each minute bucket goes to the local day/hour it was actually heard.
                for &(min, ms) in &r.timeline {
                    let t = min * 60;
                    if t < win_start || t >= win_end {
                        continue;
                    }
                    let dt = local_of(t);
                    *day_ms.entry(dt.day_key()).or_insert(0) += ms as i64;
                    hours_ms[dt.weekday as usize * 24 + dt.hour as usize] += ms as i64;
                }
            } else if s_dt == e_dt || seg_e <= seg_s {
                *day_ms.entry(s_dt.day_key()).or_insert(0) += in_win_ms;
                hours_ms[s_dt.weekday as usize * 24 + s_dt.hour as usize] += in_win_ms;
            } else {
                // Split into up to 64 equal time slices across the boundary
                let span = seg_e - seg_s;
                let slices = span.clamp(2, 64);
                let per_slice = in_win_ms / slices;
                let rem = in_win_ms % slices;
                for i in 0..slices {
                    let t = seg_s + (span * i) / slices;
                    let dt = local_of(t);
                    let add = per_slice + if i < rem { 1 } else { 0 };
                    *day_ms.entry(dt.day_key()).or_insert(0) += add;
                    hours_ms[dt.weekday as usize * 24 + dt.hour as usize] += add;
                }
            }
        }

        let acc = songs_map.entry(r.track.id.clone()).or_insert_with(|| SongAcc {
            track: r.track.clone(),
            plays: 0,
            skips: 0,
            ms: 0,
        });
        acc.ms += in_win_ms;
        if started_in_win {
            if r.qualified {
                acc.plays += 1;
            }
            if r.skipped {
                acc.skips += 1;
            }
        }
    }

    let new_songs = songs_map
        .keys()
        .filter(|id| {
            first_ever_track
                .get(*id)
                .is_some_and(|&t| t >= win_start && t < win_end)
        })
        .count() as i64;

    // Real album covers / artist portraits (joined from albums/artists); a video frame is only a last resort.
    let mut album_cover_of: HashMap<String, String> = HashMap::new();
    let mut artist_avatar_of: HashMap<String, String> = HashMap::new();
    for r in &all_rows {
        if let (Some(a), Some(c)) = (&r.track.album_id, &r.album_cover) {
            album_cover_of.entry(a.clone()).or_insert_with(|| c.clone());
        }
        if let (Some(a), Some(c)) = (&r.track.artist_id, &r.artist_avatar) {
            artist_avatar_of.entry(a.clone()).or_insert_with(|| c.clone());
        }
    }
    let mut all_songs: Vec<TopSongStat> = songs_map
        .into_values()
        .filter(|s| s.plays > 0 || s.ms >= 30_000)
        .map(|s| TopSongStat {
            track: s.track,
            plays: s.plays,
            secs: s.ms / 1000,
            skips: s.skips,
        })
        .collect();
    all_songs.sort_by(|a, b| b.secs.cmp(&a.secs).then(b.plays.cmp(&a.plays)));

    let mut artists_map: HashMap<String, TopArtistStat> = HashMap::new();
    let mut albums_map: HashMap<String, TopAlbumStat> = HashMap::new();
    for s in &all_songs {
        if !s.track.artist_name.is_empty() {
            let key = s
                .track
                .artist_id
                .clone()
                .unwrap_or_else(|| format!("name:{}", s.track.artist_name.to_lowercase()));
            let e = artists_map.entry(key).or_insert_with(|| TopArtistStat {
                id: s.track.artist_id.clone(),
                name: s.track.artist_name.clone(),
                thumbnail: s.track.artist_id.as_ref().and_then(|a| artist_avatar_of.get(a).cloned()).or_else(|| s.track.cover_url.clone()),
                plays: 0,
                secs: 0,
            });
            e.plays += s.plays;
            e.secs += s.secs;
        }
        if let Some(title) = s.track.album_title.as_ref().filter(|t| !t.is_empty()) {
            let key = s
                .track
                .album_id
                .clone()
                .unwrap_or_else(|| format!("album:{}:{}", title.to_lowercase(), s.track.artist_name.to_lowercase()));
            let e = albums_map.entry(key).or_insert_with(|| TopAlbumStat {
                id: s.track.album_id.clone(),
                title: title.clone(),
                artist_name: s.track.artist_name.clone(),
                artist_id: s.track.artist_id.clone(),
                thumbnail: s.track.album_id.as_ref().and_then(|a| album_cover_of.get(a).cloned()).or_else(|| s.track.cover_url.clone()),
                plays: 0,
                secs: 0,
            });
            e.plays += s.plays;
            e.secs += s.secs;
        }
    }

    let songs_count = all_songs.len() as i64;
    let artists_count = artists_map.len() as i64;
    let albums_count = albums_map.len() as i64;

    let mut top_artists: Vec<TopArtistStat> = artists_map.into_values().collect();
    top_artists.sort_by(|a, b| b.secs.cmp(&a.secs).then(b.plays.cmp(&a.plays)));
    top_artists.truncate(8);

    let mut top_albums: Vec<TopAlbumStat> = albums_map.into_values().collect();
    top_albums.sort_by(|a, b| b.secs.cmp(&a.secs).then(b.plays.cmp(&a.plays)));
    top_albums.truncate(6);

    all_songs.truncate(top_limit);

    let days: Vec<(String, i64)> = day_ms.into_iter().map(|(d, ms)| (d, ms / 1000)).collect();
    let hours: Vec<i64> = hours_ms.into_iter().map(|ms| ms / 1000).collect();

    Ok(StatsSummary {
        secs: total_ms / 1000,
        prev_secs: prev_window.map(|_| prev_ms / 1000),
        plays,
        skips,
        songs: songs_count,
        new_songs,
        artists: artists_count,
        albums: albums_count,
        days,
        hours,
        top_songs: all_songs,
        top_artists,
        top_albums,
        first_song,
        first_at,
        prior_history_count,
        available_years,
        streak,
        best_streak,
    })
}

/// Listened ms inside `[ws, we)`: exact from the minute timeline when present, else proportional overlap.
fn window_ms(r: &RawListen, ws: i64, we: i64) -> i64 {
    if r.timeline.is_empty() {
        return overlap_ms(r.started_at, r.ended_at, r.listened_ms, ws, we);
    }
    r.timeline.iter().filter(|(m, _)| *m * 60 >= ws && *m * 60 < we).map(|(_, ms)| *ms as i64).sum()
}

fn overlap_ms(started_at: i64, ended_at: i64, listened_ms: i64, win_s: i64, win_e: i64) -> i64 {
    if started_at >= win_e || ended_at < win_s {
        return 0;
    }
    if started_at >= win_s && ended_at < win_e {
        return listened_ms;
    }
    let span = (ended_at - started_at).max(1);
    let ov_s = started_at.max(win_s);
    let ov_e = ended_at.min(win_e);
    if ov_e <= ov_s {
        return 0;
    }
    (listened_ms as i128 * (ov_e - ov_s) as i128 / span as i128) as i64
}

fn compute_streaks(days: &BTreeSet<i64>, today_jdn: i64) -> (i64, i64) {
    if days.is_empty() {
        return (0, 0);
    }
    let mut best = 0i64;
    let mut cur = 0i64;
    let mut prev: Option<i64> = None;
    for &d in days {
        cur = if prev == Some(d - 1) { cur + 1 } else { 1 };
        if cur > best {
            best = cur;
        }
        prev = Some(d);
    }
    let active = if days.contains(&today_jdn) || days.contains(&(today_jdn - 1)) {
        let mut s = 0i64;
        let mut d = if days.contains(&today_jdn) { today_jdn } else { today_jdn - 1 };
        while days.contains(&d) {
            s += 1;
            d -= 1;
        }
        s
    } else {
        0
    };
    (active, best)
}
