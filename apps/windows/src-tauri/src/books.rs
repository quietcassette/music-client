//! Audiobooks from the user's own Audiobookshelf server, for the page (`music_core::books`).

use crate::commands::St;
use crate::controller::Cmd;
use crate::err;
use music_core::books::{Book, BookView, Books, BooksStatus};
use music_core::error::CoreError;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

static LIB: OnceLock<Arc<Books>> = OnceLock::new();

/// `books.bin` holds the server's keys, sealed by Windows for this user (DPAPI).
pub fn open(dir: &Path) -> Result<Arc<Books>, String> {
    let keys = music_core::secure::EncryptedFileStore::new(dir.join("books.bin"), Box::new(music_core::secure::DpapiCipher));
    let b = Arc::new(Books::open(&dir.join("books"), Box::new(keys)).map_err(err)?);
    Ok(LIB.get_or_init(|| b).clone())
}
/// The picture of a book by its cover address. Not on an async thread.
pub fn cover(id: &str) -> Option<Vec<u8>> {
    let b = LIB.get()?;
    b.kept_cover(id).or_else(|| tauri::async_runtime::block_on(b.cover(id)))
}

fn say(e: CoreError) -> String {
    match e {
        CoreError::Network => "Your server can’t be reached. Check the address and that this PC is on the same network.".into(),
        CoreError::InvalidInput(m) | CoreError::Unsupported(m) => m.into(),
        CoreError::SessionInvalid | CoreError::NotAuthenticated => "Sign in to your server again.".into(),
        CoreError::NotFound(_) => "This book is not on the server any more.".into(),
        CoreError::DiskFull => "There is not enough space on this PC.".into(),
        _ => "Your server did not answer as expected.".into(),
    }
}
/// Look at the start what the server has, and send what was heard without it as soon as it is there again. Asks nothing while nothing waits.
pub fn keep_in_step(app: AppHandle, b: Arc<Books>) {
    tauri::async_runtime::spawn(async move {
        if b.status().link != music_core::books::Link::None && b.refresh().await.is_ok() {
            changed(&app);
        }
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            if b.unsent() && b.sync().await.is_ok() {
                changed(&app);
            }
        }
    });
}
fn changed(app: &AppHandle) {
    let _ = app.emit_to(crate::MAIN, "books-changed", ());
}

#[tauri::command]
pub fn books_status(st: St) -> BooksStatus {
    st.books.status()
}
#[tauri::command]
/// `"unencrypted"` = there is a server, but only without encryption; `open` = use it all the same.
pub async fn books_sign_in(st: St<'_>, server: String, user: String, password: String, open: bool) -> Result<(), String> {
    st.books.sign_in(&server, &user, &password, open).await.map_err(say)?;
    st.books.refresh().await.map_err(say)
}
#[tauri::command]
pub async fn books_sign_out(st: St<'_>) -> Result<(), String> {
    if st.player.snapshot().track.as_ref().is_some_and(|t| music_core::books::is_book(&t.id)) {
        st.player.send(Cmd::ClearQueue);
    }
    st.books.sign_out().await.map_err(say)
}
#[tauri::command]
pub async fn books_refresh(st: St<'_>) -> Result<(), String> {
    st.books.refresh().await.map_err(say)
}
#[tauri::command]
pub async fn books_all(st: St<'_>) -> Result<Vec<Book>, String> {
    st.books.all().map_err(say)
}
#[tauri::command]
pub async fn book_view(st: St<'_>, id: String) -> Result<BookView, String> {
    st.books.view(&id).await.map_err(say)
}
/// From where any device left off, or from `at`.
#[tauri::command]
pub async fn book_play(st: St<'_>, id: String, at: Option<u64>, paused: bool) -> Result<(), String> {
    let s = st.books.start(&id, at).await.map_err(say)?;
    st.player.send(Cmd::PlayBook(s, paused));
    Ok(())
}
#[tauri::command]
pub fn back_to_music(st: St) {
    st.player.send(Cmd::BackToMusic);
}
#[tauri::command]
pub fn book_go(st: St, at: u64) {
    st.player.send(Cmd::BookGo(at));
}
#[tauri::command]
pub fn book_speed(st: St) -> f64 {
    crate::controller::book_speed(&st.app.core.db)
}
#[tauri::command]
pub fn book_set_speed(st: St, speed: f64) {
    st.player.send(Cmd::BookSpeed(speed));
}
/// When a book stops by itself. Kept here, because the page is gone while the app is in the tray.
#[derive(Clone, Default, serde::Serialize)]
pub struct Sleep {
    /// Unix milliseconds.
    pub until: Option<i64>,
    /// At this place of this book: the end of a chapter.
    pub place: Option<(String, u64)>,
}
static SLEEP: std::sync::Mutex<Sleep> = std::sync::Mutex::new(Sleep { until: None, place: None });
fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
/// True once, when it is time to stop.
pub fn time_to_sleep(book: &str, at_ms: u64) -> bool {
    let mut s = SLEEP.lock().unwrap();
    let stop = s.until.is_some_and(|t| now_ms() >= t) || s.place.as_ref().is_some_and(|(id, end)| id == book && at_ms + 500 >= *end);
    if stop {
        *s = Sleep::default();
    }
    stop
}
#[tauri::command]
pub fn book_sleep(minutes: Option<i64>, place: Option<(String, u64)>) {
    *SLEEP.lock().unwrap() = Sleep { until: minutes.map(|m| now_ms() + m.clamp(1, 600) * 60_000), place };
}
#[tauri::command]
pub fn book_sleeping() -> Sleep {
    SLEEP.lock().unwrap().clone()
}
#[tauri::command]
pub async fn book_finished(st: St<'_>, id: String, finished: bool) -> Result<(), String> {
    st.books.set_finished(&id, finished).map_err(say)?;
    let b = st.books.clone();
    tauri::async_runtime::spawn(async move { b.sync().await });
    Ok(())
}
/// Starts in the background; the page is told as it goes on.
#[tauri::command]
pub fn book_download(app: AppHandle, st: St, id: String) {
    let b = st.books.clone();
    tauri::async_runtime::spawn(async move {
        let job = b.download(&id);
        tokio::pin!(job);
        let r = loop {
            tokio::select! {
                r = &mut job => break r,
                _ = tokio::time::sleep(Duration::from_millis(600)) => changed(&app),
            }
        };
        if let Err(e) = r {
            let _ = app.emit_to(crate::MAIN, "books-error", format!("The download stopped. {}", say(e)));
        }
        changed(&app);
    });
}
#[tauri::command]
pub fn book_remove(app: AppHandle, st: St, id: String) -> Result<(), String> {
    st.books.remove(&id).map_err(say)?;
    changed(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sleep_timer_stops_a_book_once() {
        assert!(!time_to_sleep("b", 5_000));
        book_sleep(None, Some(("b".into(), 60_000)));
        assert!(!time_to_sleep("b", 58_000) && !time_to_sleep("other", 90_000));
        assert!(time_to_sleep("b", 59_800));
        assert!(!time_to_sleep("b", 61_000));
        book_sleep(Some(15), None);
        assert!(!time_to_sleep("b", 0) && book_sleeping().until.is_some());
        SLEEP.lock().unwrap().until = Some(1);
        assert!(time_to_sleep("b", 0) && book_sleeping().until.is_none());
    }
}
