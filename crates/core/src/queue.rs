//! Shared logical queue engine (REQUIREMENTS.md 12) and session persistence (13).
//! One implementation for Windows and Android: unique entry ids, dual-list shuffle,
//! repeat modes, previous rule. Never stores signed URLs.

use crate::clock::Clock;
use crate::db::Db;
use crate::domain::TrackMeta;
use crate::error::{CoreError, CoreResult};
use crate::models::{QueueEntryId, RepeatMode};
use crate::recovery::GenerationHandle;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const PREVIOUS_RESTART_THRESHOLD_MS: u64 = 3_000;
pub const SESSION_SLOT: &str = "queue";

/// SplitMix64: tiny, seedable, deterministic for tests.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn from_system() -> Self {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        Self(n ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Unbiased value in `0..n` (n > 0).
    fn below(&mut self, n: u64) -> u64 {
        let zone = u64::MAX - (u64::MAX % n);
        loop {
            let v = self.next_u64();
            if v < zone {
                return v % n;
            }
        }
    }
}

/// Fisher-Yates.
pub fn fisher_yates<T>(rng: &mut Rng, v: &mut [T]) {
    for i in (1..v.len()).rev() {
        let j = rng.below(i as u64 + 1) as usize;
        v.swap(i, j);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    pub id: u64,
    pub track: TrackMeta,
}

impl QueueEntry {
    pub fn entry_id(&self) -> QueueEntryId {
        QueueEntryId(self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackContext {
    Standalone,
    Album(String),
    Playlist(String),
    Artist(String),
    LikedSongs,
    Collection(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    Play(QueueEntryId),
    /// Nothing further to play (Repeat Off at end). Metadata is preserved.
    Ended,
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviousAction {
    SeekToStart,
    Play(QueueEntryId),
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoveOutcome {
    NotFound,
    Removed,
    /// The current entry was removed; `Advance` says what plays now.
    CurrentRemoved(Advance),
}

pub struct Queue {
    original_queue: Vec<QueueEntry>,
    active_queue: Vec<u64>,
    current: Option<u64>,
    shuffle: bool,
    repeat: RepeatMode,
    context: Option<PlaybackContext>,
    next_id: u64,
    queue_generation: u64,
    playback_gen: GenerationHandle,
    ended: bool,
    position_ms: u64,
    volume: u8,
    rng: Rng,
}

impl Queue {
    pub fn new(rng: Rng) -> Self {
        Self {
            original_queue: Vec::new(),
            active_queue: Vec::new(),
            current: None,
            shuffle: false,
            repeat: RepeatMode::Off,
            context: None,
            next_id: 1,
            queue_generation: 0,
            playback_gen: GenerationHandle::default(),
            ended: false,
            position_ms: 0,
            volume: 100,
            rng,
        }
    }

    // ---- accessors -------------------------------------------------------
    pub fn generation_handle(&self) -> GenerationHandle {
        self.playback_gen.clone()
    }
    pub fn playback_generation(&self) -> u64 {
        self.playback_gen.current()
    }
    pub fn queue_generation(&self) -> u64 {
        self.queue_generation
    }
    pub fn len(&self) -> usize {
        self.original_queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.original_queue.is_empty()
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }
    pub fn repeat(&self) -> RepeatMode {
        self.repeat
    }
    pub fn context(&self) -> Option<&PlaybackContext> {
        self.context.as_ref()
    }
    pub fn ended(&self) -> bool {
        self.ended
    }
    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }
    pub fn volume(&self) -> u8 {
        self.volume
    }
    pub fn set_volume(&mut self, v: u8) {
        self.volume = v.min(100);
    }
    pub fn set_position_ms(&mut self, ms: u64) {
        self.position_ms = ms;
    }
    pub fn current_id(&self) -> Option<QueueEntryId> {
        self.current.map(QueueEntryId)
    }
    pub fn entry(&self, id: QueueEntryId) -> Option<&QueueEntry> {
        self.original_queue.iter().find(|e| e.id == id.0)
    }
    pub fn current_entry(&self) -> Option<&QueueEntry> {
        self.current_id().and_then(|i| self.entry(i))
    }
    pub fn current_index(&self) -> Option<usize> {
        let c = self.current?;
        self.active_queue.iter().position(|i| *i == c)
    }
    /// Entries in playback order.
    pub fn active_entries(&self) -> Vec<&QueueEntry> {
        self.active_queue.iter().filter_map(|i| self.original_queue.iter().find(|e| e.id == *i)).collect()
    }
    pub fn original_entries(&self) -> &[QueueEntry] {
        &self.original_queue
    }
    pub fn active_ids(&self) -> Vec<QueueEntryId> {
        self.active_queue.iter().map(|i| QueueEntryId(*i)).collect()
    }

    /// Entry a natural advance would play (for pre-resolution). Repeat One -> current.
    pub fn peek_next(&self) -> Option<QueueEntryId> {
        let idx = self.current_index()?;
        if self.repeat == RepeatMode::One {
            return self.current_id();
        }
        self.next_index(idx).map(|i| QueueEntryId(self.active_queue[i]))
    }

    fn next_index(&self, idx: usize) -> Option<usize> {
        if idx + 1 < self.active_queue.len() {
            Some(idx + 1)
        } else if self.repeat == RepeatMode::All && !self.active_queue.is_empty() {
            Some(0)
        } else {
            None
        }
    }

    // ---- internals -------------------------------------------------------
    fn alloc(&mut self, track: TrackMeta) -> QueueEntry {
        let id = self.next_id;
        self.next_id += 1;
        QueueEntry { id, track }
    }
    fn touch(&mut self) {
        self.queue_generation += 1;
    }
    fn set_current(&mut self, id: Option<u64>) {
        self.current = id;
        self.ended = false;
        self.position_ms = 0;
        self.playback_gen.bump();
    }

    /// Shuffle `ids` in place with `pin` first; avoid the same track playing twice in a row at the seam.
    fn shuffled_with_pin(&mut self, mut rest: Vec<u64>, pin: Option<u64>) -> Vec<u64> {
        fisher_yates(&mut self.rng, &mut rest);
        if let Some(p) = pin {
            let ptrack = self.original_queue.iter().find(|e| e.id == p).map(|e| e.track.id.clone());
            if let (Some(pt), Some(first)) = (ptrack, rest.first().copied()) {
                let ft = self.original_queue.iter().find(|e| e.id == first).map(|e| e.track.id.clone());
                if ft.as_ref() == Some(&pt) {
                    let swap = rest.iter().position(|i| {
                        self.original_queue.iter().find(|e| e.id == *i).map(|e| &e.track.id) != Some(&pt)
                    });
                    if let Some(k) = swap {
                        rest.swap(0, k);
                    }
                }
            }
            rest.insert(0, p);
        }
        rest
    }

    // ---- population (12.2) -------------------------------------------------
    /// Load a browsed collection and begin at `start_index`.
    pub fn load_context(&mut self, tracks: Vec<TrackMeta>, start_index: usize, context: PlaybackContext) -> CoreResult<()> {
        if tracks.is_empty() {
            self.clear();
            self.context = Some(context);
            return Ok(());
        }
        if start_index >= tracks.len() {
            return Err(CoreError::InvalidInput("start index out of range"));
        }
        self.original_queue = tracks.into_iter().map(|t| self.alloc(t)).collect();
        let start = self.original_queue[start_index].id;
        let ids: Vec<u64> = self.original_queue.iter().map(|e| e.id).collect();
        self.active_queue = if self.shuffle {
            let rest = ids.iter().copied().filter(|i| *i != start).collect();
            self.shuffled_with_pin(rest, Some(start))
        } else {
            ids
        };
        self.context = Some(context);
        self.set_current(Some(start));
        self.touch();
        Ok(())
    }

    /// Standalone search result: exactly one track, no radio/autoplay.
    pub fn play_single(&mut self, track: TrackMeta) {
        let _ = self.load_context(vec![track], 0, PlaybackContext::Standalone);
    }

    /// Later pages of the same collection: appended in order, nothing resolved.
    pub fn append_page(&mut self, tracks: Vec<TrackMeta>) -> Vec<QueueEntryId> {
        self.add_many(tracks)
    }

    // ---- manipulation (12.3) -------------------------------------------------
    /// Insert immediately after the current entry (later Play Next calls land before earlier ones).
    pub fn play_next(&mut self, track: TrackMeta) -> QueueEntryId {
        let e = self.alloc(track);
        let id = e.id;
        let (opos, apos) = match self.current {
            Some(c) => (
                self.original_queue.iter().position(|x| x.id == c).map_or(0, |p| p + 1),
                self.active_queue.iter().position(|x| *x == c).map_or(0, |p| p + 1),
            ),
            None => (0, 0),
        };
        self.original_queue.insert(opos, e);
        self.active_queue.insert(apos, id);
        self.ended = false;
        self.touch();
        QueueEntryId(id)
    }

    pub fn add_to_queue(&mut self, track: TrackMeta) -> QueueEntryId {
        self.add_many(vec![track])[0]
    }

    fn add_many(&mut self, tracks: Vec<TrackMeta>) -> Vec<QueueEntryId> {
        let mut ids = Vec::new();
        for t in tracks {
            let e = self.alloc(t);
            ids.push(QueueEntryId(e.id));
            self.active_queue.push(e.id);
            self.original_queue.push(e);
        }
        self.touch();
        ids
    }

    pub fn remove(&mut self, id: QueueEntryId) -> RemoveOutcome {
        let Some(opos) = self.original_queue.iter().position(|e| e.id == id.0) else { return RemoveOutcome::NotFound };
        let apos = self.active_queue.iter().position(|i| *i == id.0);
        let was_current = self.current == Some(id.0);
        self.original_queue.remove(opos);
        if let Some(a) = apos {
            self.active_queue.remove(a);
        }
        self.touch();
        if !was_current {
            return RemoveOutcome::Removed;
        }
        // The successor now sits at the removed slot.
        let a = apos.unwrap_or(0);
        let next = if a < self.active_queue.len() {
            Some(self.active_queue[a])
        } else if self.repeat == RepeatMode::All && !self.active_queue.is_empty() {
            Some(self.active_queue[0])
        } else {
            None
        };
        match next {
            Some(n) => {
                self.set_current(Some(n));
                RemoveOutcome::CurrentRemoved(Advance::Play(QueueEntryId(n)))
            }
            None => {
                self.set_current(None);
                self.ended = true;
                RemoveOutcome::CurrentRemoved(if self.is_empty() { Advance::Empty } else { Advance::Ended })
            }
        }
    }

    pub fn clear(&mut self) {
        self.original_queue.clear();
        self.active_queue.clear();
        self.set_current(None);
        self.touch();
    }

    /// Remove every entry after the current one in playback order; the current entry (and history
    /// before it) stay. With no current entry this empties the queue. Returns how many were removed.
    pub fn clear_upcoming(&mut self) -> usize {
        let Some(cur) = self.current else {
            let n = self.active_queue.len();
            self.clear();
            return n;
        };
        let Some(pos) = self.active_queue.iter().position(|i| *i == cur) else { return 0 };
        let gone: Vec<u64> = self.active_queue.split_off(pos + 1);
        self.original_queue.retain(|e| !gone.contains(&e.id));
        if !gone.is_empty() {
            self.touch();
        }
        gone.len()
    }

    /// Drag-and-drop reorder within the playback order. Unshuffled: the logical order moves too.
    /// Shuffled: only the active order changes.
    pub fn move_entry(&mut self, id: QueueEntryId, new_index: usize) -> bool {
        let Some(from) = self.active_queue.iter().position(|i| *i == id.0) else { return false };
        let to = new_index.min(self.active_queue.len() - 1);
        let v = self.active_queue.remove(from);
        self.active_queue.insert(to, v);
        if !self.shuffle {
            let e = self.original_queue.remove(from);
            self.original_queue.insert(to, e);
        }
        self.touch();
        true
    }

    /// Play an existing queued entry.
    pub fn select(&mut self, id: QueueEntryId) -> bool {
        if self.entry(id).is_none() {
            return false;
        }
        self.set_current(Some(id.0));
        self.touch();
        true
    }

    // ---- shuffle / repeat (12.4, 12.5) -----------------------------------------
    pub fn set_shuffle(&mut self, on: bool) {
        if on == self.shuffle {
            return;
        }
        self.shuffle = on;
        if on {
            let cur = self.current.filter(|c| self.active_queue.contains(c));
            let rest = self.original_queue.iter().map(|e| e.id).filter(|i| Some(*i) != cur).collect();
            self.active_queue = self.shuffled_with_pin(rest, cur);
        } else {
            // Restore logical order; current is found again by its unique id. Playback is not restarted.
            self.active_queue = self.original_queue.iter().map(|e| e.id).collect();
        }
        self.touch();
    }

    pub fn set_repeat(&mut self, m: RepeatMode) {
        if m != self.repeat {
            self.repeat = m;
            self.touch();
        }
    }

    // ---- navigation (12.5, 12.6) ---------------------------------------------------
    /// Natural completion of the current track.
    pub fn on_track_ended(&mut self) -> Advance {
        self.advance(false)
    }

    /// Manual Next: ignores Repeat One.
    pub fn next(&mut self) -> Advance {
        self.advance(true)
    }

    fn advance(&mut self, manual: bool) -> Advance {
        if self.is_empty() {
            return Advance::Empty;
        }
        let Some(idx) = self.current_index() else {
            // No current (e.g. after Clear + add): start from the top.
            let first = self.active_queue[0];
            self.set_current(Some(first));
            return Advance::Play(QueueEntryId(first));
        };
        if !manual && self.repeat == RepeatMode::One {
            let c = self.active_queue[idx];
            self.set_current(Some(c));
            return Advance::Play(QueueEntryId(c));
        }
        match self.next_index(idx) {
            Some(n) => {
                let id = self.active_queue[n];
                self.set_current(Some(id));
                Advance::Play(QueueEntryId(id))
            }
            None => {
                self.ended = true;
                self.playback_gen.bump();
                Advance::Ended
            }
        }
    }

    /// Previous: >3000 ms restarts; otherwise previous entry. At the first entry it restarts the
    /// track, except Repeat All which wraps to the last entry.
    pub fn previous(&mut self, position_ms: u64) -> PreviousAction {
        let Some(idx) = self.current_index() else { return PreviousAction::Nothing };
        if position_ms > PREVIOUS_RESTART_THRESHOLD_MS {
            return PreviousAction::SeekToStart;
        }
        let target = if idx > 0 {
            Some(idx - 1)
        } else if self.repeat == RepeatMode::All && self.active_queue.len() > 1 {
            Some(self.active_queue.len() - 1)
        } else {
            None
        };
        match target {
            Some(t) => {
                let id = self.active_queue[t];
                self.set_current(Some(id));
                PreviousAction::Play(QueueEntryId(id))
            }
            None => PreviousAction::SeekToStart,
        }
    }

    // ---- persistence (13) ------------------------------------------------------------
    pub fn snapshot(&self) -> QueueSnapshot {
        QueueSnapshot {
            v: 1,
            original: self.original_queue.clone(),
            active: self.active_queue.clone(),
            current: self.current,
            shuffle: self.shuffle,
            repeat: repeat_to_str(self.repeat).into(),
            context: self.context.clone(),
            next_id: self.next_id,
            queue_generation: self.queue_generation,
            position_ms: self.position_ms,
            volume: self.volume,
            ended: self.ended,
        }
    }

    /// Rebuild from a snapshot, repairing inconsistencies instead of failing.
    pub fn from_snapshot(s: QueueSnapshot, rng: Rng) -> Self {
        let mut seen = HashSet::new();
        let original: Vec<QueueEntry> = s.original.into_iter().filter(|e| seen.insert(e.id)).collect();
        let ids: HashSet<u64> = original.iter().map(|e| e.id).collect();
        let mut active: Vec<u64> = Vec::new();
        let mut in_active = HashSet::new();
        for i in s.active {
            if ids.contains(&i) && in_active.insert(i) {
                active.push(i);
            }
        }
        for e in &original {
            if in_active.insert(e.id) {
                active.push(e.id);
            }
        }
        let current = s.current.filter(|c| ids.contains(c));
        let max_id = original.iter().map(|e| e.id).max().unwrap_or(0);
        let mut q = Queue::new(rng);
        q.original_queue = original;
        q.active_queue = active;
        q.current = current;
        q.shuffle = s.shuffle;
        q.repeat = repeat_from_str(&s.repeat);
        q.context = s.context;
        q.next_id = s.next_id.max(max_id + 1);
        q.queue_generation = s.queue_generation;
        q.position_ms = s.position_ms;
        q.volume = s.volume.min(100);
        q.ended = s.ended;
        q
    }
}

impl Queue {
    /// Put another list in place of this one, where it was left. Whoever watches this queue goes on watching it.
    pub fn restore(&mut self, s: QueueSnapshot) {
        let rng = std::mem::replace(&mut self.rng, Rng::new(1));
        let fresh = Queue::from_snapshot(s, rng);
        let (playback_gen, queue_generation, volume, next_id) = (self.playback_gen.clone(), self.queue_generation + 1, self.volume, self.next_id.max(fresh.next_id));
        *self = Queue { playback_gen, queue_generation, volume, next_id, ..fresh };
        self.playback_gen.bump();
    }
    fn reads(&self) -> bool {
        self.current_entry().is_some_and(|e| crate::books::is_book(&e.track.id))
    }
}

/// The music that waits while a book plays. It has its own place in the table the session is kept in.
const PARKED_SLOT: &str = "parked";

/// A book is about to take the queue: keep the music with its place. Another book leaves the waiting music as it is.
pub fn park_music(db: &Db, q: &Queue) {
    if q.current_id().is_some() && !q.reads() {
        if let Ok(j) = serde_json::to_string(&q.snapshot()) {
            let _ = db.save_playback_session(PARKED_SLOT, &j);
        }
    }
}
fn parked(db: &Db) -> Option<QueueSnapshot> {
    serde_json::from_str::<QueueSnapshot>(&db.load_playback_session(PARKED_SLOT).ok()??).ok().filter(|s| s.v == 1 && s.current.is_some())
}
/// New music was chosen: what waited is over.
pub fn drop_parked(db: &Db) {
    let _ = db.save_playback_session(PARKED_SLOT, "");
}
/// The song that waits.
pub fn parked_track(db: &Db) -> Option<TrackMeta> {
    let s = parked(db)?;
    s.original.into_iter().find(|e| Some(e.id) == s.current).map(|e| e.track)
}
/// The music takes the queue back. False when none waits.
pub fn unpark_music(db: &Db, q: &mut Queue) -> bool {
    let Some(s) = parked(db) else { return false };
    q.restore(s);
    drop_parked(db);
    true
}
/// While a book plays, songs that are added belong to the music that waits. False when no book plays.
pub fn add_to_parked(db: &Db, q: &Queue, track: &TrackMeta, next: bool) -> bool {
    if !q.reads() {
        return false;
    }
    let mut m = parked(db).map(|s| Queue::from_snapshot(s, Rng::from_system())).unwrap_or_else(|| Queue::new(Rng::from_system()));
    if m.current_id().is_none() {
        m.play_single(track.clone());
    } else if next {
        m.play_next(track.clone());
    } else {
        m.add_to_queue(track.clone());
    }
    if let Ok(j) = serde_json::to_string(&m.snapshot()) {
        let _ = db.save_playback_session(PARKED_SLOT, &j);
    }
    true
}

fn repeat_to_str(m: RepeatMode) -> &'static str {
    match m {
        RepeatMode::Off => "off",
        RepeatMode::All => "all",
        RepeatMode::One => "one",
    }
}
fn repeat_from_str(s: &str) -> RepeatMode {
    match s {
        "all" => RepeatMode::All,
        "one" => RepeatMode::One,
        _ => RepeatMode::Off,
    }
}

/// Persisted form. Contains track metadata only: no URLs, tokens or cookies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub v: u32,
    pub original: Vec<QueueEntry>,
    pub active: Vec<u64>,
    pub current: Option<u64>,
    pub shuffle: bool,
    pub repeat: String,
    pub context: Option<PlaybackContext>,
    pub next_id: u64,
    pub queue_generation: u64,
    pub position_ms: u64,
    pub volume: u8,
    pub ended: bool,
}

/// One atomic upsert (a single SQLite statement is its own transaction).
pub fn save_session(db: &Db, q: &Queue) -> CoreResult<()> {
    let json = serde_json::to_string(&q.snapshot()).map_err(|_| CoreError::InvalidInput("queue not serializable"))?;
    db.save_playback_session(SESSION_SLOT, &json)
}

/// A restored session. Callers MUST start paused: no autoplay after relaunch or reboot (13).
/// The stream source is not persisted; resolve fresh (or use a valid cache hit) on explicit resume.
pub struct RestoredSession {
    pub queue: Queue,
    pub start_paused: bool,
}

/// Unreadable/corrupt blobs yield `None` (start with an empty queue) rather than an error.
pub fn load_session(db: &Db, rng: Rng) -> CoreResult<Option<RestoredSession>> {
    let Some(json) = db.load_playback_session(SESSION_SLOT)? else { return Ok(None) };
    match serde_json::from_str::<QueueSnapshot>(&json) {
        Ok(s) if s.v == 1 => Ok(Some(RestoredSession { queue: Queue::from_snapshot(s, rng), start_paused: true })),
        _ => Ok(None),
    }
}

// ---- checkpoint throttle (13) --------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistEvent {
    Pause,
    Seek,
    TrackTransition,
    QueueMutation,
    Shutdown,
    /// Player position callback: throttled.
    PositionTick,
}

pub struct Checkpointer {
    last_ms: Option<u64>,
    interval_ms: u64,
}

impl Checkpointer {
    pub fn new(interval_ms: u64) -> Self {
        Self { last_ms: None, interval_ms }
    }
    /// True when the caller should write the session now.
    pub fn should_write(&mut self, ev: PersistEvent, clock: &dyn Clock) -> bool {
        let now = clock.now_ms();
        let write = match ev {
            PersistEvent::PositionTick => self.last_ms.map_or(true, |l| now.saturating_sub(l) >= self.interval_ms),
            _ => true,
        };
        if write {
            self.last_ms = Some(now);
        }
        write
    }
}
