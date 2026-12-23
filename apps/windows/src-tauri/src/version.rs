//! Switching the current song between its own sound and that of its music video, without losing the place.

use crate::align::Anchor;
use crate::controller::{Cmd, Version};
use crate::video_mgr::Ticket;
use crate::AppState;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, OnceCell};

/// Comparing needs both recordings in full. The song keeps playing meanwhile.
const COMPARE: Duration = Duration::from_secs(9);
const SWITCH: Duration = Duration::from_secs(8);

type Map = Option<Vec<Anchor>>;
type Slot = Arc<OnceCell<Map>>;

/// Results of earlier comparisons, by (song, video).
#[derive(Default)]
pub struct Matches(Mutex<VecDeque<((String, String), Slot)>>);

impl Matches {
    fn slot(&self, k: (String, String)) -> Slot {
        let mut l = self.0.lock().unwrap();
        if let Some((_, s)) = l.iter().find(|(x, _)| *x == k) {
            return s.clone();
        }
        if l.len() >= 64 {
            l.pop_front();
        }
        l.push_back((k, Slot::default()));
        l.back().unwrap().1.clone()
    }
}

/// Where song and video line up. Asked twice at once, it is worked out once.
async fn lined_up(st: &AppState, app: &tauri::AppHandle, track_id: &str, video_id: &str) -> Result<Map, String> {
    let slot = st.matches.slot((track_id.into(), video_id.into()));
    let map = slot.get_or_try_init(|| async {
        let (song, video) = tokio::join!(readable(st, track_id), readable(st, video_id));
        let (Some(a), Some(b)) = (song.ok().flatten(), video?) else { return Ok::<Map, String>(None) };
        let dir = crate::data_dir(app);
        Ok(tauri::async_runtime::spawn_blocking(move || crate::align::sources(&a, &b, &dir, COMPARE)).await.ok().flatten())
    });
    Ok(map.await?.clone())
}

/// Compare with the video the listener is most likely to pick while the list is still on screen.
pub fn prepare(app: tauri::AppHandle, track_id: String, video_id: String) {
    use tauri::Manager;
    tauri::async_runtime::spawn(async move {
        let st = app.state::<AppState>();
        if crate::session_of(&st.app).authenticated && st.player.snapshot().track.as_ref().is_some_and(|t| t.id == track_id) {
            let _ = lined_up(&st, &app, &track_id, &video_id).await;
        }
    });
}

/// Something libmpv can read in full right away: the offline copy or the song's feed.
async fn readable(st: &AppState, id: &str) -> Result<Option<String>, String> {
    if music_core::local::is_local(id) || music_core::books::is_book(id) {
        return Ok(st.local.path(id).map(|p| p.to_string_lossy().into_owned()));
    }
    let session = crate::session_of(&st.app);
    if let Some(hit) = st.cache.lookup_track(session.account, id) {
        return Ok(Some(hit.path.to_string_lossy().into_owned()));
    }
    let src = st.ready.get(id, session, crate::commands::quality_preset(&st.app)).await.map_err(|_| "this video could not be loaded".to_string())?;
    let song = src.url().and_then(|u| st.ready.feeds().song(u, src.descriptor().content_length));
    Ok(song.map(|s| {
        s.play(None);
        s.uri()
    }))
}

/// Play the video's sound from the matching moment. `None`: its picture already fits the song's own sound, nothing was changed.
/// Otherwise the ticket for the newly loaded file.
pub async fn switch_to(st: &AppState, app: &tauri::AppHandle, track_id: &str, video_id: &str, linked: bool, ticket: Ticket) -> Result<Option<Ticket>, String> {
    let map = lined_up(st, app, track_id, video_id).await?;
    if linked && map.as_ref().is_some_and(|m| m.iter().all(|a| (a.song_ms - a.video_ms).abs() < 50)) {
        return Ok(None);
    }
    let before = st.player.snapshot();
    let song_ms = before.track.as_ref().and_then(|t| t.duration_s).map(|s| s as u64 * 1000).or(before.duration_ms);
    let (reply, done) = oneshot::channel();
    st.player.send(Cmd::UseVersion { epoch: ticket.epoch(), version: Some(Version { video_id: video_id.into(), map: map.unwrap_or_default(), song_ms }), reply });
    if !done.await.unwrap_or(false) {
        return Err("the track changed or is not ready".into());
    }
    // Wait for the new file to be loaded.
    let mut rx = st.player.state.clone();
    let loaded = tokio::time::timeout(SWITCH, async {
        loop {
            {
                let s = rx.borrow_and_update();
                if s.track.as_ref().is_none_or(|t| t.id != track_id) || s.version.is_none() {
                    return false;
                }
                if s.video_epoch.is_some_and(|e| e != ticket.epoch()) {
                    return true;
                }
            }
            if rx.changed().await.is_err() {
                return false;
            }
        }
    })
    .await
    .unwrap_or(false);
    if !loaded {
        switch_back(st);
        return Err("this video could not be loaded".into());
    }
    st.video.reserve(st, track_id).map(Some).ok_or_else(|| "the track changed or is not ready".into())
}

/// Back to the song's own sound, at the same moment.
pub fn switch_back(st: &AppState) {
    let s = st.player.snapshot();
    if let (Some(_), Some(epoch)) = (&s.version, s.video_epoch) {
        st.player.send(Cmd::UseVersion { epoch, version: None, reply: oneshot::channel().0 });
    }
}
