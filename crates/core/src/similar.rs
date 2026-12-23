//! Similar songs behind the user's own (owner decision 2026-12-22, `docs/decisions.md`). The `Queue` itself knows nothing about them;
//! this keeps track of which entries the app added and when to ask for more. The frontend fetches [`crate::service::Core::radio`].

use crate::domain::TrackMeta;
use crate::models::{QueueEntryId, RepeatMode};
use crate::queue::{Queue, QueueEntry};
use crate::recommend::variant_key;
use std::collections::HashSet;

/// Fewer songs than this left to play: add similar ones.
pub const LOW_QUEUE: usize = 5;
/// How many are added at a time.
pub const BATCH: usize = 25;
pub const SETTING: &str = "queue.similar";

/// Which of `found` go behind the queue: nothing that is already in it, in any release.
pub fn new_ones(queue: &[QueueEntry], found: Vec<TrackMeta>) -> Vec<TrackMeta> {
    let mut ids: HashSet<String> = queue.iter().map(|e| e.track.id.clone()).collect();
    let mut keys: HashSet<String> = queue.iter().map(|e| variant_key(&e.track)).collect();
    found.into_iter().filter(|t| ids.insert(t.id.clone()) && keys.insert(variant_key(t))).take(BATCH).collect()
}

pub struct Similar {
    on: bool,
    ids: HashSet<u64>,
    /// Counts requests; an answer to an older one is dropped.
    ask: u64,
    pending: bool,
    /// The user emptied the rest of the queue: leave it empty until something new is played.
    rest: bool,
}

impl Similar {
    pub fn new(on: bool) -> Self {
        Self { on, ids: HashSet::new(), ask: 0, pending: false, rest: false }
    }

    pub fn is(&self, entry: u64) -> bool {
        self.ids.contains(&entry)
    }

    /// Another list is loaded, or (`rest`) the queue was emptied: answers still on their way belong to the old one.
    pub fn reset(&mut self, rest: bool) {
        self.ask += 1;
        self.pending = false;
        self.rest = rest;
        if !rest {
            self.ids.clear();
        }
    }

    /// The song to ask for, when little is left behind the current one. Never while a list repeats.
    pub fn want(&mut self, q: &Queue) -> Option<(u64, String)> {
        let left = q.current_index().map_or(0, |i| q.len() - 1 - i);
        if !self.on || self.rest || self.pending || left >= LOW_QUEUE || q.repeat() != RepeatMode::Off {
            return None;
        }
        let id = q.current_entry()?.track.id.clone();
        self.ask += 1;
        self.pending = true;
        Some((self.ask, id))
    }

    /// Whether anything was added.
    pub fn answer(&mut self, q: &mut Queue, ask: u64, found: Option<Vec<TrackMeta>>) -> bool {
        if ask != self.ask {
            return false;
        }
        self.pending = false;
        let new = new_ones(q.original_entries(), found.unwrap_or_default());
        let added = !new.is_empty();
        if added {
            self.ids.extend(q.append_page(new).iter().map(|i| i.0));
        }
        added
    }

    /// Take those that have not played yet out of the queue.
    fn take(&mut self, q: &mut Queue) -> Vec<TrackMeta> {
        let from = q.current_index().map_or(0, |i| i + 1);
        let ids: Vec<QueueEntryId> = q.active_ids().into_iter().skip(from).filter(|i| self.is(i.0)).collect();
        ids.into_iter()
            .filter_map(|i| {
                let t = q.entry(i).map(|e| e.track.clone());
                q.remove(i);
                self.ids.remove(&i.0);
                t
            })
            .collect()
    }

    /// At the end of the user's own songs, in front of the similar ones.
    pub fn add_to_queue(&mut self, q: &mut Queue, t: TrackMeta) -> QueueEntryId {
        let from = q.current_index().map_or(0, |i| i + 1);
        let before = q.active_ids().iter().skip(from).position(|i| self.is(i.0));
        let id = q.add_to_queue(t);
        if let Some(n) = before {
            q.move_entry(id, from + n);
        }
        id
    }

    pub fn set_shuffle(&mut self, q: &mut Queue, on: bool) {
        let rest = self.take(q);
        q.set_shuffle(on);
        self.ids.extend(q.append_page(rest).iter().map(|i| i.0));
    }

    pub fn set_repeat(&mut self, q: &mut Queue, m: RepeatMode) {
        q.set_repeat(m);
        if m == RepeatMode::All {
            self.reset(true);
            self.take(q); // the user's own list repeats
        }
        self.rest = false;
    }

    pub fn set_on(&mut self, q: &mut Queue, on: bool) {
        self.on = on;
        self.rest = false;
        if !on {
            self.ask += 1;
            self.pending = false;
            self.take(q);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{PlaybackContext, Rng};

    fn t(id: &str) -> TrackMeta {
        TrackMeta { id: id.into(), title: format!("T{id}"), duration_s: None, artist_name: "A".into(), artist_id: None, album_id: None, album_title: None, cover_url: None }
    }
    fn list(q: &Queue) -> String {
        q.active_entries().iter().map(|e| e.track.id.as_str()).collect::<Vec<_>>().join(" ")
    }
    fn start(ids: &[&str]) -> (Queue, Similar) {
        let mut q = Queue::new(Rng::new(7));
        q.load_context(ids.iter().map(|i| t(i)).collect(), 0, PlaybackContext::Standalone).unwrap();
        (q, Similar::new(true))
    }

    #[test]
    fn similar_songs_stay_behind_the_users_own() {
        let (mut q, mut s) = start(&["a"]);
        let (ask, id) = s.want(&q).unwrap();
        assert_eq!(id, "a");
        assert!(s.want(&q).is_none(), "one request at a time");
        assert!(s.answer(&mut q, ask, Some(vec![t("a"), t("x"), t("y")])));
        s.add_to_queue(&mut q, t("b"));
        s.add_to_queue(&mut q, t("c"));
        assert_eq!(list(&q), "a b c x y");
        s.set_shuffle(&mut q, true);
        assert!(list(&q).starts_with("a ") && list(&q).ends_with(" x y"), "{}", list(&q));
        s.set_shuffle(&mut q, false);
        s.set_repeat(&mut q, RepeatMode::All);
        assert_eq!(list(&q), "a b c");
        assert!(s.want(&q).is_none());
        s.set_repeat(&mut q, RepeatMode::Off);
        assert!(s.want(&q).is_some());
    }

    #[test]
    fn late_answers_long_queues_and_cleared_queues_add_nothing() {
        let (mut q, mut s) = start(&["a"]);
        let (ask, _) = s.want(&q).unwrap();
        q.play_single(t("b"));
        s.reset(false);
        assert!(!s.answer(&mut q, ask, Some(vec![t("x")])) && list(&q) == "b");
        let (ask, _) = s.want(&q).unwrap();
        assert!(!s.answer(&mut q, ask, None));
        assert!(s.want(&q).is_some(), "a failure is tried again with the next song");
        s.reset(true);
        assert!(s.want(&q).is_none());
        let (q, mut s) = start(&["1", "2", "3", "4", "5", "6"]);
        assert!(s.want(&q).is_none());
        let (mut q, mut s) = start(&["a"]);
        let (ask, _) = s.want(&q).unwrap();
        s.answer(&mut q, ask, Some(vec![t("x")]));
        s.set_on(&mut q, false);
        assert!(list(&q) == "a" && s.want(&q).is_none());
    }
}
