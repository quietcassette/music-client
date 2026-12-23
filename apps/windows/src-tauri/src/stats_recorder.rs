//! Monotonic, crash-safe listening session recorder for Windows playback.
//!
//! - Uses monotonic elapsed time (`now_mono_ms`) paired with verified `position_ms` progression so
//!   buffering, stalls, seeking, OS sleep, and pauses never inflate listening duration.
//! - Checkpoints active sessions every 30 s using an idempotent `session_id` (no per-tick writes).
//! - Immediately stops when disabled and never resurrects cleared sessions.

use music_core::db::Db;
use music_core::domain::TrackMeta;
use music_core::models::QueueEntryId;
use music_core::stats::{qualifies_as_play, ListenRecord};

const CHECKPOINT_INTERVAL_MS: u64 = 30_000;
const PAUSE_CHECKPOINT_MIN_DELTA_MS: u64 = 5_000;
const MAX_TICK_MS: u64 = 2_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndKind {
    Completed,
    Skipped,
    Stopped,
    Shutdown,
}

struct ActiveListen {
    session_id: String,
    account_id: i64,
    entry_id: QueueEntryId,
    track: TrackMeta,
    source_context: Option<String>,
    started_at_utc: i64,
    last_utc: i64,
    listened_ms: u64,
    /// UTC minute -> active-playback ms (only verified playing deltas), for exact day attribution.
    buckets: std::collections::BTreeMap<i64, u64>,
    track_duration_ms: Option<u64>,
    prev_pos_ms: Option<u64>,
    prev_mono_ms: Option<u64>,
    last_checkpoint_mono_ms: u64,
    persisted_ms: u64,
}

pub struct ListenRecorder {
    enabled: bool,
    boot_nonce: u64,
    next_seq: u64,
    active: Option<ActiveListen>,
}

impl ListenRecorder {
    pub fn new(enabled: bool, boot_nonce: u64) -> Self {
        Self { enabled, boot_nonce, next_seq: 1, active: None }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn start_session(
        &mut self,
        account_id: i64,
        entry_id: QueueEntryId,
        track: TrackMeta,
        duration_ms: Option<u64>,
        source_context: Option<String>,
        now_utc: i64,
        now_mono_ms: u64,
    ) {
        if !self.enabled {
            self.active = None;
            return;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let session_id = format!("{:016x}-{seq}", self.boot_nonce);
        self.active = Some(ActiveListen {
            session_id,
            account_id,
            entry_id,
            track,
            source_context,
            started_at_utc: now_utc,
            last_utc: now_utc,
            listened_ms: 0,
            buckets: Default::default(),
            track_duration_ms: duration_ms,
            prev_pos_ms: None,
            prev_mono_ms: None,
            last_checkpoint_mono_ms: now_mono_ms,
            persisted_ms: 0,
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_position_tick(
        &mut self,
        db: &Db,
        current_account: i64,
        entry_id: QueueEntryId,
        pos_ms: u64,
        duration_ms: Option<u64>,
        is_playing: bool,
        now_utc: i64,
        now_mono_ms: u64,
    ) {
        if !self.enabled {
            return;
        }
        if let Some(a) = self.active.as_ref() {
            if a.account_id != current_account {
                let track = a.track.clone();
                let ctx = a.source_context.clone();
                let dur = duration_ms.or(a.track_duration_ms);
                self.finish(db, EndKind::Stopped, now_utc);
                self.start_session(current_account, entry_id, track, dur, ctx, now_utc, now_mono_ms);
            }
        }
        let Some(a) = self.active.as_mut() else { return };
        if !is_playing || a.entry_id != entry_id {
            a.prev_mono_ms = None;
            a.prev_pos_ms = Some(pos_ms);
            return;
        }
        if let Some(d) = duration_ms {
            a.track_duration_ms = Some(d);
        }
        if let (Some(p_pos), Some(p_mono)) = (a.prev_pos_ms, a.prev_mono_ms) {
            let mono_delta = now_mono_ms.saturating_sub(p_mono);
            let pos_delta = pos_ms.saturating_sub(p_pos);
            if pos_ms > p_pos && mono_delta > 0 && mono_delta <= MAX_TICK_MS && pos_delta <= MAX_TICK_MS {
                let delta = mono_delta.min(pos_delta + 150);
                a.listened_ms += delta;
                *a.buckets.entry(now_utc.div_euclid(60)).or_insert(0) += delta;
                a.last_utc = now_utc;
            }
        }
        a.prev_pos_ms = Some(pos_ms);
        a.prev_mono_ms = Some(now_mono_ms);

        if a.listened_ms >= 1_000
            && now_mono_ms.saturating_sub(a.last_checkpoint_mono_ms) >= CHECKPOINT_INTERVAL_MS
            && a.listened_ms > a.persisted_ms
        {
            let rec = build_record(a, "active", false);
            if db.upsert_listen(&rec).is_ok() {
                a.last_checkpoint_mono_ms = now_mono_ms;
                a.persisted_ms = a.listened_ms;
            }
        }
    }

    pub fn on_seek(&mut self, new_pos_ms: u64, now_mono_ms: u64) {
        if let Some(a) = self.active.as_mut() {
            a.prev_pos_ms = Some(new_pos_ms);
            a.prev_mono_ms = Some(now_mono_ms);
        }
    }

    pub fn on_pause_or_stall(&mut self, db: &Db, now_utc: i64, now_mono_ms: u64) {
        let Some(a) = self.active.as_mut() else { return };
        a.prev_mono_ms = None;
        a.last_utc = now_utc;
        if self.enabled
            && a.listened_ms >= 1_000
            && a.listened_ms.saturating_sub(a.persisted_ms) >= PAUSE_CHECKPOINT_MIN_DELTA_MS
        {
            let rec = build_record(a, "active", false);
            if db.upsert_listen(&rec).is_ok() {
                a.last_checkpoint_mono_ms = now_mono_ms;
                a.persisted_ms = a.listened_ms;
            }
        }
    }

    pub fn finish(&mut self, db: &Db, kind: EndKind, now_utc: i64) {
        let Some(mut a) = self.active.take() else { return };
        if !self.enabled {
            return;
        }
        a.last_utc = now_utc.max(a.started_at_utc);
        if a.listened_ms < 1_000 && a.persisted_ms < 1_000 {
            return;
        }
        let qualified = qualifies_as_play(a.listened_ms, a.track_duration_ms);
        let skipped = matches!(kind, EndKind::Skipped) && !qualified;
        let reason = match kind {
            EndKind::Completed => "completed",
            EndKind::Skipped => {
                if skipped {
                    "skipped"
                } else {
                    "completed"
                }
            }
            EndKind::Stopped => "stopped",
            EndKind::Shutdown => "shutdown",
        };
        let rec = ListenRecord {
            session_id: a.session_id,
            account_id: a.account_id,
            track: a.track,
            started_at: a.started_at_utc,
            ended_at: a.last_utc,
            listened_ms: a.listened_ms,
            track_duration_ms: a.track_duration_ms,
            qualified_play: qualified,
            skipped,
            end_reason: reason.to_string(),
            source_context: a.source_context,
            timeline: timeline_of(&a.buckets),
        };
        let _ = db.upsert_listen(&rec);
    }

    pub fn set_enabled(&mut self, db: &Db, on: bool, now_utc: i64) {
        if self.enabled && !on {
            self.finish(db, EndKind::Stopped, now_utc);
        }
        self.enabled = on;
        if !on {
            self.active = None;
        }
    }

    /// Drop any active session without writing to SQLite so cleared stats cannot be resurrected.
    pub fn clear_active_without_flushing(&mut self) {
        self.active = None;
        self.next_seq += 1;
    }
}

fn build_record(a: &ActiveListen, reason: &str, skipped: bool) -> ListenRecord {
    ListenRecord {
        session_id: a.session_id.clone(),
        account_id: a.account_id,
        track: a.track.clone(),
        started_at: a.started_at_utc,
        ended_at: a.last_utc.max(a.started_at_utc),
        listened_ms: a.listened_ms,
        track_duration_ms: a.track_duration_ms,
        qualified_play: qualifies_as_play(a.listened_ms, a.track_duration_ms),
        skipped,
        end_reason: reason.to_string(),
        source_context: a.source_context.clone(),
        timeline: timeline_of(&a.buckets),
    }
}

fn timeline_of(b: &std::collections::BTreeMap<i64, u64>) -> Vec<(i64, u64)> {
    if b.len() > 1 { b.iter().map(|(k, v)| (*k, *v)).collect() } else { Vec::new() }
}


#[cfg(test)]
mod tests {
    use super::*;
    use music_core::db::Db;
    use music_core::domain::TrackMeta;
    use music_core::models::QueueEntryId;

    fn sample_track(id: &str) -> TrackMeta {
        TrackMeta {
            id: id.into(),
            title: format!("Track {id}"),
            duration_s: Some(180),
            artist_name: "Artist".into(),
            artist_id: Some("UC_ART".into()),
            album_id: Some("MPRE_ALB".into()),
            album_title: Some("Album".into()),
            cover_url: None,
        }
    }

    #[test]
    fn seeks_pauses_buffering_and_sleep_spikes_do_not_inflate() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = ListenRecorder::new(true, 42);
        let t = sample_track("t1");
        rec.start_session(1, QueueEntryId(1), t, Some(180_000), None, 1000, 0);

        // Normal 1s ticks for 5s
        for s in 1..=5 {
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, 1000 + s as i64, s * 1000);
        }
        // Seek forward 60s -> zero listened time added
        rec.on_seek(65_000, 5_100);
        // Paused / buffering -> zero added
        rec.on_position_tick(&db, 1, QueueEntryId(1), 65_000, Some(180_000), false, 1010, 10_000);
        // Sleep spike (+60s monotonic in one tick) -> clamped/ignored
        rec.on_position_tick(&db, 1, QueueEntryId(1), 66_000, Some(180_000), true, 1070, 70_000);
        rec.finish(&db, EndKind::Stopped, 1070);

        let stats = db.query_stats(1, None, None, 10).unwrap();
        assert_eq!(stats.secs, 4); // ticks 2..=5 = 4s
        assert_eq!(stats.plays, 0);
        assert_eq!(stats.skips, 0);
    }

    #[test]
    fn skip_vs_completed_and_repeat_one_and_30s_checkpoint_idempotent() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = ListenRecorder::new(true, 99);
        let t = sample_track("t2");
        rec.start_session(1, QueueEntryId(1), t.clone(), Some(180_000), None, 2000, 0);

        // 35s of 1s ticks -> triggers 30s idempotent checkpoint
        for s in 1..=35 {
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, 2000 + s as i64, s * 1000);
        }
        // Natural completion (e.g. Repeat-One)
        rec.finish(&db, EndKind::Completed, 2035);
        // Second play of same entry, skipped at 10s
        rec.start_session(1, QueueEntryId(1), t, Some(180_000), None, 2036, 36_000);
        for s in 1..=10 {
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, 2036 + s as i64, 36_000 + s * 1000);
        }
        rec.finish(&db, EndKind::Skipped, 2046);

        let exported = db.export_listens(1).unwrap();
        assert_eq!(exported.len(), 2);
        assert!(exported[0].qualified_play);
        assert!(!exported[0].skipped);
        assert_eq!(exported[0].end_reason, "completed");
        assert!(!exported[1].qualified_play);
        assert!(exported[1].skipped);
        assert_eq!(exported[1].end_reason, "skipped");
    }

    #[test]
    fn disable_and_clear_prevent_resurrection() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = ListenRecorder::new(true, 7);
        let t = sample_track("t3");
        rec.start_session(1, QueueEntryId(1), t, Some(180_000), None, 3000, 0);
        for s in 1..=32 {
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, 3000 + s as i64, s * 1000);
        }
        // User clears stats mid-playback
        rec.clear_active_without_flushing();
        db.clear_listens(1).unwrap();
        // Subsequent finish must NOT resurrect the cleared session
        rec.finish(&db, EndKind::Stopped, 3040);
        assert!(db.export_listens(1).unwrap().is_empty());

        // Disabling stops collection immediately
        rec.set_enabled(&db, false, 3041);
        rec.start_session(1, QueueEntryId(2), sample_track("t4"), Some(180_000), None, 3042, 42_000);
        rec.on_position_tick(&db, 1, QueueEntryId(2), 1000, Some(180_000), true, 3043, 43_000);
        rec.finish(&db, EndKind::Completed, 3044);
        assert!(db.export_listens(1).unwrap().is_empty());
    }

    #[test]
    fn account_switch_and_rapid_track_changes() {
        let db = Db::open_in_memory().unwrap();
        db.ensure_account("second_acct").unwrap();
        let mut rec = ListenRecorder::new(true, 123);
        let t1 = sample_track("rapid1");
        let t2 = sample_track("switch2");

        // Rapid < 1s skip -> 0 rows written
        rec.start_session(1, QueueEntryId(1), t1, Some(180_000), None, 4000, 0);
        rec.on_position_tick(&db, 1, QueueEntryId(1), 500, Some(180_000), true, 4000, 500);
        rec.finish(&db, EndKind::Skipped, 4000);
        assert!(db.export_listens(1).unwrap().is_empty());

        // Mid-song account switch (1 -> 2) splits cleanly without double counting
        rec.start_session(1, QueueEntryId(2), t2, Some(180_000), None, 5000, 1000);
        for s in 1..=5 {
            rec.on_position_tick(&db, 1, QueueEntryId(2), s * 1000, Some(180_000), true, 5000 + s as i64, 1000 + s * 1000);
        }
        for s in 6..=10 {
            rec.on_position_tick(&db, 2, QueueEntryId(2), s * 1000, Some(180_000), true, 5000 + s as i64, 1000 + s * 1000);
        }
        rec.finish(&db, EndKind::Stopped, 5010);
        assert_eq!(db.query_stats(1, None, None, 10).unwrap().secs, 4);
        assert_eq!(db.query_stats(2, None, None, 10).unwrap().secs, 4);
    }


    #[test]
    fn minute_buckets_count_only_verified_playing_time_across_a_minute_boundary() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = ListenRecorder::new(true, 7);
        // Start 3 s before a UTC minute boundary (minute 100 begins at 6000).
        let base = 6000 - 3;
        rec.start_session(1, QueueEntryId(1), sample_track("tb"), Some(180_000), None, base, 0);
        for s in 1..=6u64 {
            // 1 s ticks: utc 5998..6003 -> first tick only sets the baseline, so minute 99 gets 1 s (5999), minute 100 gets 4 s (6000..6003), plus 0.9 s played after the seek.
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, base + s as i64, s * 1000);
        }
        // Pause 40 s (wall time passes, nothing bucketed), then a seek and a sleep spike: all ignored.
        rec.on_position_tick(&db, 1, QueueEntryId(1), 6000, Some(180_000), false, base + 46, 46_000);
        rec.on_seek(90_000, 46_100);
        rec.on_position_tick(&db, 1, QueueEntryId(1), 91_000, Some(180_000), true, base + 47, 47_000);
        rec.on_position_tick(&db, 1, QueueEntryId(1), 92_000, Some(180_000), true, base + 400, 400_000);
        let a = rec.active.as_ref().unwrap();
        let total: u64 = a.buckets.values().sum();
        assert_eq!(total, a.listened_ms, "buckets always add up to listened time");
        assert_eq!(a.buckets.get(&99).copied().unwrap_or(0), 1_000);
        assert_eq!(a.buckets.get(&100).copied().unwrap_or(0), 4_900); // +0.9 s of real playback after the seek baseline (46.1 s to 47.0 s)
        assert_eq!(timeline_of(&a.buckets), vec![(99, 1_000), (100, 4_900)]);
    }

    #[test]
    fn single_minute_listen_stores_no_timeline() {
        let db = Db::open_in_memory().unwrap();
        let mut rec = ListenRecorder::new(true, 8);
        rec.start_session(1, QueueEntryId(1), sample_track("ts"), Some(180_000), None, 6000, 0);
        for s in 1..=5u64 {
            rec.on_position_tick(&db, 1, QueueEntryId(1), s * 1000, Some(180_000), true, 6000 + s as i64, s * 1000);
        }
        assert!(timeline_of(&rec.active.as_ref().unwrap().buckets).is_empty());
    }
}
