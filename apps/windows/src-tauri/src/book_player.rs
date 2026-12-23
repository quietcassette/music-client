//! Books in the player: their files are entries of the same queue, but the place counts over the whole book, belongs to the user's
//! Audiobookshelf server, and Next and Previous jump on and back in it.

use super::*;
use music_core::books::{parts, BookSource, Start};
use music_core::error::CoreError;

pub const SPEED_SETTING: &str = "books.speed";
const ON_MS: i64 = 30_000;
const BACK_MS: i64 = 10_000;
/// Tries to get a file going again before giving up.
const TRIES: usize = 3;

pub enum BookEvent {
    Source { gen: u64, start_ms: u64, paused: bool, res: Result<BookSource, CoreError> },
    Start(Result<Start, CoreError>),
    /// Another device went on meanwhile.
    Moved { gen: u64, to: (usize, u64) },
    Again { gen: u64 },
}

pub(super) fn saved_speed(db: &Db) -> f64 {
    db.get_setting(SPEED_SETTING).ok().flatten().and_then(|s| s.parse().ok()).filter(|s: &f64| (0.5..=3.0).contains(s)).unwrap_or(1.0)
}

impl Ctl {
    /// The queue entry in the player, when it is a file of a book.
    pub(super) fn book_track(&self) -> Option<String> {
        self.queue.current_entry().map(|e| e.track.id.clone()).filter(|i| is_book(i))
    }

    /// Books have their own speed; songs get theirs back.
    pub(super) fn voice(&mut self, book: bool) {
        if book == self.reading {
            return;
        }
        self.reading = book;
        let speed = if book { saved_speed(&self.deps.db) } else { load_fx(&self.deps.db).unwrap_or_default().speed };
        let _ = self.eng().set_speed(speed);
    }

    pub(super) fn load_book(&mut self, track: String, gen: u64, start_ms: u64, paused: bool) {
        if !paused {
            self.deps.books.going_on();
        }
        self.stage = Some(Status::Resolving);
        let (books, tx) = (self.deps.books.clone(), self.int_tx.clone());
        tokio::spawn(async move {
            let res = books.source(&track).await;
            let _ = tx.send(Internal::Book(BookEvent::Source { gen, start_ms, paused, res }));
        });
    }

    /// Start the book that is waiting in the queue where any device left off.
    pub(super) fn resume_book(&mut self, track: &str) {
        let Some(id) = parts(track).map(|p| p.0.to_string()) else { return };
        self.stage = Some(Status::Resolving);
        let (books, tx) = (self.deps.books.clone(), self.int_tx.clone());
        tokio::spawn(async move {
            let _ = tx.send(Internal::Book(BookEvent::Start(books.start(&id, None).await)));
        });
    }

    /// Which song waits, for the page.
    pub(super) fn look_parked(&mut self) {
        self.parked = self.book_track().and_then(|_| music_core::queue::parked_track(&self.deps.db));
    }
    pub(super) fn forget_parked(&mut self) {
        if self.parked.take().is_some() {
            music_core::queue::drop_parked(&self.deps.db);
        }
    }
    /// While a book plays, songs that are added join the music that waits.
    pub(super) fn add_to_music(&mut self, t: &TrackMeta, next: bool) -> bool {
        let done = music_core::queue::add_to_parked(&self.deps.db, &self.queue, t, next);
        if done {
            self.look_parked();
        }
        done
    }
    pub(super) fn back_to_music(&mut self) {
        let paused = self.paused || self.cur.is_none();
        self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
        self.discard_appended();
        if !music_core::queue::unpark_music(&self.deps.db, &mut self.queue) {
            return;
        }
        self.send_place();
        self.drop_similar(false);
        self.similar.clear();
        self.parked = None;
        self.context_label = None;
        if let Some(id) = self.queue.current_id() {
            let at = self.queue.position_ms();
            self.start_entry(id, at, paused);
        }
        self.persist(PersistEvent::QueueMutation);
    }

    pub(super) fn play_book(&mut self, s: Start, paused: bool) {
        self.queue.set_position_ms(self.position_ms);
        music_core::queue::park_music(&self.deps.db, &self.queue);
        self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
        let label = s.tracks.first().and_then(|t| t.album_id.clone()).unwrap_or_default();
        self.queue.set_shuffle(false);
        self.queue.set_repeat(RepeatMode::Off);
        if self.queue.load_context(s.tracks, s.index, PlaybackContext::Collection(label)).is_ok() {
            self.drop_similar(false);
            self.similar.clear();
            if let Some(id) = self.queue.current_id() {
                self.start_entry(id, s.start_ms, paused);
            }
            self.look_parked();
            self.persist(PersistEvent::QueueMutation);
        }
    }

    /// Another place in the book that plays.
    pub(super) fn go_in_book(&mut self, to_ms: u64) {
        let Some(id) = self.book_track().and_then(|t| parts(&t).map(|p| p.0.to_string())) else { return };
        if let Some(to) = self.deps.books.locate(&id, to_ms) {
            self.jump(&id, to);
        }
    }
    fn jump(&mut self, id: &str, (file, ms): (usize, u64)) {
        let Some(entry) = self.queue.original_entries().iter().find(|e| parts(&e.track.id) == Some((id, file))).map(|e| e.entry_id()) else { return };
        if self.cur.as_ref().is_some_and(|c| c.entry == entry) || self.cur.is_none() && self.queue.current_id() == Some(entry) {
            self.do_seek(ms);
        } else if self.queue.select(entry) {
            let paused = self.paused || self.cur.is_none();
            self.start_entry(entry, ms, paused);
        }
    }
    /// Next and Previous in a book. False when none plays.
    pub(super) fn skip_in_book(&mut self, on: bool) -> bool {
        let Some(track) = self.book_track() else { return false };
        if let Some(at) = self.deps.books.place(&track, self.position_ms) {
            self.go_in_book(at.saturating_add_signed(if on { ON_MS } else { -BACK_MS }));
        }
        true
    }

    /// A moment of listening. Written about once a second, sent about twice a minute.
    pub(super) fn note_book(&mut self, ms: u64) {
        if self.noted.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1)) {
            return;
        }
        let Some(track) = self.book_track() else { return };
        self.noted = Some(std::time::Instant::now());
        self.deps.books.note(&track, ms);
        if parts(&track).is_some_and(|p| crate::books::time_to_sleep(p.0, self.deps.books.place(&track, ms).unwrap_or(0))) {
            return self.do_pause();
        }
        if self.deps.books.due() {
            self.send_place();
        }
    }
    fn send_place(&self) {
        let b = self.deps.books.clone();
        tokio::spawn(async move { b.sync().await });
    }
    pub(super) fn pause_book(&mut self) {
        if let Some(t) = self.book_track() {
            self.deps.books.paused(&t, self.position_ms);
            self.send_place();
        }
    }
    /// After a pause: see whether another device went on. The sound does not wait for the answer.
    pub(super) fn unpause_book(&mut self) {
        let (Some(track), Some(gen)) = (self.book_track(), self.cur.as_ref().map(|c| c.gen)) else { return };
        let (books, tx, at) = (self.deps.books.clone(), self.int_tx.clone(), self.position_ms);
        tokio::spawn(async move {
            if let Some(to) = books.catch_up(&track, at).await {
                let _ = tx.send(Internal::Book(BookEvent::Moved { gen, to }));
            }
        });
    }

    pub(super) fn book_failed(&mut self) {
        let Some(gen) = self.cur.as_ref().map(|c| c.gen) else { return };
        self.missing += 1;
        if self.missing > TRIES {
            self.missing = 0;
            return self.fail_hard("this book cannot be played".into());
        }
        self.book_again(gen, 1);
    }
    fn book_again(&mut self, gen: u64, secs: u64) {
        self.stage = Some(Status::Recovering);
        let tx = self.int_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
            let _ = tx.send(Internal::Book(BookEvent::Again { gen }));
        });
    }

    pub(super) fn on_book(&mut self, e: BookEvent) {
        let mine = |s: &Self, gen: u64| s.cur.as_ref().is_some_and(|c| c.gen == gen);
        match e {
            BookEvent::Source { gen, start_ms, paused, res } if mine(self, gen) => match res {
                Ok(src) => {
                    let r = match &src {
                        BookSource::File(p) => self.eng().load(&p.to_string_lossy(), start_ms, None, paused),
                        BookSource::Server { url, authorization, .. } => self.eng().load_with(url, start_ms, authorization, paused),
                    };
                    match r {
                        Ok(()) => { self.stage = None; self.error = None; }
                        Err(_) => self.book_failed(),
                    }
                }
                Err(CoreError::Network) => {
                    self.book_again(gen, 5);
                    self.error = Some("your book server can’t be reached".into());
                }
                Err(CoreError::SessionInvalid | CoreError::NotAuthenticated) => self.fail_hard("sign in to Audiobookshelf again".into()),
                Err(_) => self.fail_hard("this book is not on the server any more".into()),
            },
            BookEvent::Again { gen } if mine(self, gen) => {
                if let Some(id) = self.cur.as_ref().map(|c| c.entry) {
                    let (at, paused, tries) = (self.position_ms, self.paused, self.missing);
                    self.load_entry(id, at, paused);
                    self.missing = tries;
                }
            }
            BookEvent::Start(Ok(s)) => self.play_book(s, false),
            // What this PC knows is enough when the book is here.
            BookEvent::Start(Err(_)) => self.start_current(false),
            BookEvent::Moved { gen, to } if mine(self, gen) => {
                if let Some(id) = self.book_track().and_then(|t| parts(&t).map(|p| p.0.to_string())) {
                    self.jump(&id, to);
                }
            }
            _ => {}
        }
    }
}
