//! Audiobooks for the phone (`music_core::books`). A book plays through the same queue as music: its files are the entries.

use crate::*;
use music_core::books::{self as b, BookSource};

#[derive(uniffi::Enum, Clone, Copy, PartialEq)]
pub enum BooksLink {
    None,
    Connected,
    Away,
    Expired,
}
#[derive(uniffi::Record, Clone)]
pub struct BooksStatus {
    pub link: BooksLink,
    pub server: String,
    pub user: String,
}
#[derive(uniffi::Record, Clone)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub series: String,
    pub authors: Vec<String>,
    pub narrators: Vec<String>,
    pub in_series: Vec<SeriesPart>,
    pub duration_ms: u64,
    pub size: u64,
    pub added: i64,
    pub cover_url: String,
    pub at_ms: u64,
    pub finished: bool,
    pub heard: i64,
    pub kept: bool,
    pub loading: Option<f32>,
}
#[derive(Clone, Debug, uniffi::Record)]
pub struct SeriesPart {
    pub name: String,
    pub number: Option<f64>,
}
impl From<b::Book> for Book {
    fn from(x: b::Book) -> Self {
        Self {
            id: x.id, title: x.title, author: x.author, narrator: x.narrator, series: x.series, authors: x.authors, narrators: x.narrators,
            in_series: x.in_series.into_iter().map(|p| SeriesPart { name: p.name, number: p.number }).collect(), duration_ms: x.duration_ms, size: x.size, added: x.added, cover_url: x.cover_url, at_ms: x.at_ms, finished: x.finished, heard: x.heard,
            kept: x.kept, loading: x.loading,
        }
    }
}
#[derive(uniffi::Record, Clone)]
pub struct BookChapter {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}
#[derive(uniffi::Record, Clone)]
pub struct BookPage {
    pub book: Book,
    pub about: String,
    pub chapters: Vec<BookChapter>,
    /// Where each of its files begins.
    pub files: Vec<u64>,
}
/// A queue entry and the place in it.
#[derive(uniffi::Record, Clone)]
pub struct BookSpot {
    pub entry_id: u64,
    pub start_ms: u64,
}

impl MusicCore {
    pub(crate) fn book_source(&self, track: &str, entry: u64, generation: u64) -> Result<StreamSource, CoreError> {
        Ok(match self.rt.block_on(self.books.source(track))? {
            BookSource::File(p) => file_source(&p, track.into(), entry, generation),
            BookSource::Server { url, authorization, ext } => StreamSource { url, authorization: Some(authorization), client: "book".into(), ..sound_source(&ext, track.into(), entry, generation) },
        })
    }
    /// The player's place, when a book plays. `now`: tell the server at once, not at the next turn.
    pub(crate) fn note_book(&self, position_ms: u64, now: bool) {
        let Some(id) = self.q().current_entry().map(|e| e.track.id.clone()).filter(|i| is_book(i)) else { return };
        if now { self.books.paused(&id, position_ms) } else { self.books.note(&id, position_ms) }
        if now || self.books.due() {
            let b = self.books.clone();
            self.rt.spawn(async move { b.sync().await });
        }
    }
    fn spot(&self, book: &str, (file, start_ms): (usize, u64)) -> Option<BookSpot> {
        let q = self.q();
        let e = q.original_entries().iter().find(|e| b::parts(&e.track.id) == Some((book, file)))?;
        Some(BookSpot { entry_id: e.entry_id().0, start_ms })
    }
}

#[uniffi::export]
impl MusicCore {
    pub fn books_status(&self) -> BooksStatus {
        let s = self.books.status();
        let link = match s.link { b::Link::None => BooksLink::None, b::Link::Connected => BooksLink::Connected, b::Link::Away => BooksLink::Away, b::Link::Expired => BooksLink::Expired };
        BooksStatus { link, server: s.server, user: s.user }
    }
    /// The password is used for this one request and not kept.
    /// `Unsupported("unencrypted")` = there is a server, but only without encryption; `open` = use it all the same.
    pub fn books_sign_in(&self, server: String, user: String, password: String, open: bool) -> Result<(), FfiError> {
        Ok(self.rt.block_on(self.books.sign_in(&server, &user, &password, open))?)
    }
    pub fn books_sign_out(&self) -> Result<(), FfiError> {
        Ok(self.rt.block_on(self.books.sign_out())?)
    }
    pub fn books_refresh(&self) -> Result<(), FfiError> {
        Ok(self.rt.block_on(self.books.refresh())?)
    }
    pub fn books_sync(&self) -> Result<(), FfiError> {
        Ok(self.rt.block_on(self.books.sync())?)
    }
    pub fn books(&self) -> Result<Vec<Book>, FfiError> {
        Ok(self.books.all()?.into_iter().map(Into::into).collect())
    }
    pub fn book_page(&self, id: String) -> Result<BookPage, FfiError> {
        let v = self.rt.block_on(self.books.view(&id))?;
        Ok(BookPage { book: v.book.into(), about: v.about, chapters: v.chapters.into_iter().map(|c| BookChapter { title: c.title, start_ms: c.start_ms, end_ms: c.end_ms }).collect(), files: v.files })
    }
    pub fn book_cover(&self, address: String) -> Option<Vec<u8>> {
        self.rt.block_on(self.books.cover(&address))
    }
    /// Put the book in the queue, in its own order. Without `at_ms` it goes on where any device left off. The caller then starts the entry.
    pub fn book_play(&self, id: String, at_ms: Option<u64>) -> Result<Option<BookSpot>, FfiError> {
        let s = self.rt.block_on(self.books.start(&id, at_ms))?;
        music_core::queue::park_music(&self.app.core.db, &self.q());
        self.set_shuffle(false);
        self.set_repeat(RepeatKind::Off);
        let entry = self.play_tracks(s.tracks.into_iter().map(Into::into).collect(), s.index as u32, PlaybackCtx::Collection { id: format!("book:{id}") })?;
        self.q().set_position_ms(s.start_ms);
        Ok(entry.map(|entry_id| BookSpot { entry_id, start_ms: s.start_ms }))
    }
    /// The song that waits while a book plays.
    pub fn parked_track(&self) -> Option<Track> {
        let reads = self.q().current_entry().is_some_and(|e| is_book(&e.track.id));
        reads.then(|| music_core::queue::parked_track(&self.app.core.db)).flatten().map(Into::into)
    }
    /// The music takes the queue back, where it was left. The caller then starts the entry.
    pub fn back_to_music(&self) -> Option<BookSpot> {
        let mut q = self.q();
        if !music_core::queue::unpark_music(&self.app.core.db, &mut q) {
            return None;
        }
        self.sim().reset(false);
        self.prefetch.invalidate();
        let spot = q.current_id().map(|i| BookSpot { entry_id: i.0, start_ms: q.position_ms() });
        drop(q);
        self.persist(PersistEvent::QueueMutation);
        let b = self.books.clone();
        self.rt.spawn(async move { b.sync().await });
        spot
    }
    /// Something was heard that the server does not know yet.
    pub fn books_unsent(&self) -> bool {
        self.books.unsent()
    }
    /// The server is only there in the listener's own network.
    pub fn books_at_home_only(&self) -> bool {
        self.books.at_home_only()
    }
    /// Another place in the book that plays.
    pub fn book_spot(&self, id: String, at_ms: u64) -> Option<BookSpot> {
        self.spot(&id, self.books.locate(&id, at_ms)?)
    }
    /// So far back (negative) or on from this place, also over the end of a file.
    pub fn book_skip(&self, track_id: String, position_ms: u64, by_ms: i64) -> Option<BookSpot> {
        let at = self.books.place(&track_id, position_ms)?;
        self.book_spot(b::parts(&track_id)?.0.into(), at.saturating_add_signed(by_ms))
    }
    /// Playing goes on after a pause: the place to jump to when another device went on meanwhile. Blocks for at most 2.5 s.
    pub fn book_catch_up(&self, track_id: String, position_ms: u64) -> Option<BookSpot> {
        let to = self.rt.block_on(self.books.catch_up(&track_id, position_ms))?;
        self.spot(b::parts(&track_id)?.0, to)
    }
    pub fn book_finished(&self, id: String, finished: bool) -> Result<(), FfiError> {
        self.books.set_finished(&id, finished)?;
        let b = self.books.clone();
        self.rt.spawn(async move { b.sync().await });
        Ok(())
    }
    /// Blocks until the whole book is on this phone, or it was stopped with `book_remove`.
    pub fn book_download(&self, id: String) -> Result<(), FfiError> {
        Ok(self.rt.block_on(self.books.download(&id))?)
    }
    pub fn book_remove(&self, id: String) -> Result<(), FfiError> {
        Ok(self.books.remove(&id)?)
    }
}
