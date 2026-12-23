//! Video session manager (v0.3.0 Phase 3). Owns the on-demand video surface for the ONE libmpv instance and the ONE audio path:
//! the picture is an extra track of the file the controller already plays, so queue, audio settings, SMTC, Discord and
//! listening statistics are untouched and counted once. Nothing exists while no surface is open.

use crate::controller::Cmd;
use crate::video::{pick_variant, picture_source, video_failure_text, Decoders, QualityChoice, Segment, VCodec, VideoVariant};
use crate::AppState;
use music_core::resolver::FailureKind;
use music_core::service::Session;
use music_core::video::VideoCodecKind;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::Manager;
use tauri::{AppHandle, Emitter};

/// First-frame budget. Past it the surface closes and audio continues alone with a plain reason.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(12);
/// Automatic quality never exceeds this; 1440p/2160p are manual and need the 4K setting (memory and decode cost).
pub const AUTO_MAX_HEIGHT: u32 = 1080;

#[derive(Debug, Clone, Serialize, Default)]
pub struct VideoStatus {
    /// "closed", "opening", "switching", "playing", "needs_confirm" or "error"
    pub phase: &'static str,
    pub track_id: Option<String>,
    pub video_id: Option<String>,
    /// True only for a provider-supplied pairing or the track being a video itself; never for search matches.
    pub confirmed: bool,
    pub requested: Option<u32>,
    pub height: Option<u32>,
    /// Width of the decoded picture, so the page can shape the frame around it.
    pub width: Option<u32>,
    /// The picture without baked-in black bars, over time. The page shapes its frame to it and says which part to show.
    pub shapes: Vec<crate::bars::Shape>,
    /// The colours of the whole video are known (`video_colors`).
    pub colors: bool,
    pub codec: Option<String>,
    pub hwdec: Option<String>,
    pub offered: Vec<u32>,
    /// Time from initial request to a decoded picture, including a same-file preview if available.
    pub first_frame_ms: Option<u64>,
    pub ready_ms: Option<u64>,
    /// A decoded picture is on the surface, so the page may uncover it (true during a same-file preview too).
    pub picture: bool,
    pub resynced: bool,
    /// When the stream's size became known (open + probe) before the first frame was drawn.
    pub params_ms: Option<u64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OpenRequest {
    pub track_id: String,
    pub video_id: String,
    pub confirmed: bool,
    /// Provider segment map (empty = same timeline).
    pub segments: Vec<Segment>,
    pub quality: QualityChoice,
    pub allow_4k: bool,
    /// `[x, y, w, h]` physical pixels of the main window's client area.
    pub rect: [i32; 4],
    /// Allow an unmapped video whose length differs from the track (UI asked the user first).
    pub accept_unmapped: bool,
}

#[derive(Clone, Copy)]
pub struct Ticket {
    id: u64,
    epoch: u64,
    entry: u64,
    session: Session,
    started: Instant,
}

impl Ticket {
    fn same_file(self, st: &AppState) -> bool {
        let s = st.player.snapshot();
        s.video_epoch == Some(self.epoch) && s.entry_id == Some(self.entry) && !st.exiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn valid(self, st: &AppState) -> bool {
        self.same_file(st) && crate::session_of(&st.app) == self.session
    }

    pub fn epoch(self) -> u64 {
        self.epoch
    }

    pub fn remaining(self) -> Duration {
        FIRST_FRAME_TIMEOUT.saturating_sub(self.started.elapsed())
    }
}

#[derive(Clone)]
struct Active {
    ticket: Ticket,
    req: OpenRequest,
    variants: Arc<[VideoVariant]>,
    hw: Decoders,
    selected: usize,
}

#[derive(Default)]
struct Inner {
    // A new lookup supersedes old pending lookups. It does not invalidate the playing
    // session until any necessary confirmation has been obtained.
    latest: u64,
    owner: u64,
    active: Option<Active>,
    status: VideoStatus,
    /// What was found out about each video, by its ID.
    shapes: std::collections::HashMap<String, Vec<crate::bars::Shape>>,
    colors: Vec<(String, Arc<crate::bars::Colors>)>,
}

impl Inner {
    fn reserve(&mut self) -> u64 {
        self.latest += 1;
        self.latest
    }
    fn claim(&mut self, id: u64) -> bool {
        if self.latest != id {
            return false;
        }
        self.owner = id;
        self.active = None;
        true
    }
}

pub struct VideoManager {
    inner: Mutex<Inner>,
    // All native window and mpv changes use this same lock. Network waits never hold it.
    resources: tokio::sync::Mutex<()>,
}

impl Default for VideoManager {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner {
                status: closed(),
                ..Default::default()
            }),
            resources: tokio::sync::Mutex::new(()),
        }
    }
}

fn closed() -> VideoStatus {
    VideoStatus {
        phase: "closed",
        ..Default::default()
    }
}

fn error(msg: &str) -> VideoStatus {
    VideoStatus {
        phase: "error",
        message: Some(msg.into()),
        ..Default::default()
    }
}

fn choice_for(req: &OpenRequest) -> QualityChoice {
    match req.quality {
        QualityChoice::Auto { ceiling } => {
            let [_, _, w, h] = req.rect;
            let pixels = (h.max(1) as u32).min((w.max(1) as u32).saturating_mul(9) / 16);
            // Round up to the next common rendition for a non-standard drawable.
            let target = [360, 480, 720, 1080].into_iter().find(|&n| n >= pixels).unwrap_or(AUTO_MAX_HEIGHT);
            QualityChoice::Auto {
                ceiling: ceiling.min(target).min(AUTO_MAX_HEIGHT),
            }
        }
        QualityChoice::Manual(h) => QualityChoice::Manual(h.min(if req.allow_4k { 2160 } else { AUTO_MAX_HEIGHT })),
    }
}

fn frame_ready(i: &crate::engine::VideoInfo, expected: u32, elapsed: Duration) -> bool {
    i.configured
        && i.rendered
        && i.external_tracks == 1
        && i.output_height == i64::from(expected)
        && i.height == i.output_height
        && (!i.hwdec.is_empty() || elapsed >= Duration::from_millis(1500))
}

fn offered(a: &Active) -> Vec<u32> {
    crate::video::offered_heights(&a.variants, a.hw)
        .into_iter()
        .filter(|&h| h <= if a.req.allow_4k { 2160 } else { AUTO_MAX_HEIGHT })
        .collect()
}

fn codec_of(c: VideoCodecKind) -> VCodec {
    match c {
        VideoCodecKind::H264 => VCodec::H264,
        VideoCodecKind::Vp9 => VCodec::Vp9,
        VideoCodecKind::Av1 => VCodec::Av1,
    }
}

fn failure_message(k: FailureKind) -> &'static str {
    match k {
        FailureKind::Http403 => video_failure_text("403"),
        FailureKind::Timeout | FailureKind::Network => video_failure_text("timeout"),
        _ => video_failure_text(""),
    }
}

impl VideoManager {
    pub fn status(&self) -> VideoStatus {
        self.inner.lock().unwrap().status.clone()
    }

    fn current(&self, owner: u64) -> bool {
        self.inner.lock().unwrap().owner == owner
    }

    fn publish(&self, app: &AppHandle, owner: u64, mut status: VideoStatus, active: Option<Active>) -> VideoStatus {
        let mut g = self.inner.lock().unwrap();
        if g.owner == owner {
            let map = active.as_ref().map(|a| a.req.segments.as_slice()).unwrap_or_default();
            status.shapes = status.video_id.as_ref().and_then(|v| g.shapes.get(v)).map(|x| crate::bars::on_song(x, map)).unwrap_or_default();
            status.colors = status.video_id.as_ref().is_some_and(|v| g.colors.iter().any(|c| &c.0 == v));
            g.active = active;
            g.status = status;
            let _ = app.emit_to(crate::MAIN, "video-state", &g.status);
        }
        g.status.clone()
    }

    pub fn reserve(&self, st: &AppState, id: &str) -> Option<Ticket> {
        let snap = st.player.snapshot();
        if snap.track.as_ref()?.id != id {
            return None;
        }
        Some(Ticket {
            epoch: snap.video_epoch?,
            entry: snap.entry_id?,
            session: crate::session_of(&st.app),
            started: Instant::now(),
            id: self.inner.lock().unwrap().reserve(),
        })
    }

    #[cfg(feature = "selftest")]
    pub async fn open(&self, st: &AppState, app: &AppHandle, req: OpenRequest) -> VideoStatus {
        let Some(ticket) = self.reserve(st, &req.track_id) else {
            return error("the track changed");
        };
        self.open_reserved(st, app, req, ticket).await
    }

    pub async fn open_reserved(&self, st: &AppState, app: &AppHandle, req: OpenRequest, ticket: Ticket) -> VideoStatus {
        if !ticket.valid(st) {
            return self.status();
        }
        {
            let mut g = self.inner.lock().unwrap();
            if g.latest != ticket.id {
                return g.status.clone();
            }
            if !req.confirmed && !req.accept_unmapped {
                return VideoStatus {
                    phase: "needs_confirm",
                    track_id: Some(req.track_id),
                    video_id: Some(req.video_id),
                    message: Some("this video may not line up with the song; continue?".into()),
                    ..Default::default()
                };
            }
            g.claim(ticket.id);
        }
        let opening = VideoStatus {
            phase: "opening",
            track_id: Some(req.track_id.clone()),
            video_id: Some(req.video_id.clone()),
            confirmed: req.confirmed,
            ..Default::default()
        };
        self.publish(app, ticket.id, opening, None);
        {
            let _lock = self.resources.lock().await;
            if !self.current(ticket.id) {
                return self.status();
            }
            self.release(st, app).await;
        }
        // Drop a pending resolver as soon as the underlying playback file changes.
        let mut rx = st.player.state.clone();
        let video_id = req.video_id.clone();
        let resolution = tokio::time::timeout(ticket.remaining(), st.app.resolver.resolve_video(&video_id, ticket.session.authenticated));
        tokio::pin!(resolution);
        let result = loop {
            if !self.current(ticket.id) {
                return self.status();
            }
            if !ticket.same_file(st) {
                return self.publish(app, ticket.id, closed(), None);
            }
            tokio::select! {
                result = &mut resolution => break result,
                changed = rx.changed() => if changed.is_err() { return self.publish(app, ticket.id, closed(), None); },
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        };
        let _lock = self.resources.lock().await;
        if !self.current(ticket.id) {
            return self.status();
        }
        if !ticket.valid(st) {
            return self.publish(app, ticket.id, closed(), None);
        }
        let streams = match result {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return self.publish(app, ticket.id, error(failure_message(e.kind)), None),
            Err(_) => return self.publish(app, ticket.id, error(video_failure_text("timeout")), None),
        };
        let near = |v: &music_core::video::RawVideoStream| v.height.abs_diff(360);
        let small = streams.iter().filter(|v| v.codec == VideoCodecKind::H264).min_by_key(|v| near(v)).or(streams.iter().min_by_key(|v| near(v))).map(|v| (v.url.clone(), v.content_length));
        let variants: Arc<[VideoVariant]> = streams
            .into_iter()
            .map(|s| VideoVariant {
                url: s.url,
                height: s.height,
                fps: s.fps,
                codec: codec_of(s.codec),
                hdr: s.hdr,
                bitrate: s.bitrate_bps,
            })
            .collect();
        self.look_at(st, app, ticket, &video_id, small);
        let a = Active {
            ticket,
            req,
            variants,
            hw: crate::video::decoders(),
            selected: usize::MAX,
        };
        let result = self.transition(st, app, a, ticket.started).await;
        if result.phase == "playing" && self.current(ticket.id) {
            self.watch(st, app, ticket);
        }
        result
    }

    /// Once per video, beside the opening picture: find baked-in black bars in a small rendition, then read its colours for the page's
    /// background.
    fn look_at(&self, st: &AppState, app: &AppHandle, ticket: Ticket, video_id: &str, small: Option<(String, Option<u64>)>) {
        let known = {
            let g = self.inner.lock().unwrap();
            (g.shapes.contains_key(video_id), g.colors.iter().any(|c| c.0 == video_id))
        };
        let (Some((url, size)), Some(length)) = (small, st.player.snapshot().duration_ms) else { return };
        if known == (true, true) {
            return;
        }
        let Some(feed) = st.ready.feeds().song(&url, size) else { return };
        feed.play(None);
        let (app, id, dir) = (app.clone(), video_id.to_string(), crate::data_dir(app));
        let length = Duration::from_millis(length);
        tauri::async_runtime::spawn(async move {
            let st = app.state::<AppState>();
            if !known.0 {
                let (source, dir) = (feed.uri(), dir.clone());
                let found = tauri::async_runtime::spawn_blocking(move || crate::bars::find(&source, length, &dir, Duration::from_secs(20))).await.unwrap_or_default();
                let mut g = st.video.inner.lock().unwrap();
                if g.shapes.len() >= 200 {
                    g.shapes.clear();
                }
                let news = !found.is_empty();
                g.shapes.insert(id.clone(), found);
                drop(g);
                if news {
                    st.video.tell(&app, ticket.id);
                }
            }
            // The user may have gone on meanwhile; then the work is not worth it.
            if !known.1 && st.video.current(ticket.id) {
                let source = feed.uri();
                let found = tauri::async_runtime::spawn_blocking(move || crate::bars::colors(&source, length, &dir, Duration::from_secs(40))).await.ok().flatten();
                if let Some(c) = found {
                    let mut g = st.video.inner.lock().unwrap();
                    if g.colors.len() >= 4 {
                        g.colors.remove(0);
                    }
                    g.colors.push((id, Arc::new(c)));
                    drop(g);
                    st.video.tell(&app, ticket.id);
                }
            }
            feed.rest();
        });
    }

    /// Something new is known about the video on screen.
    fn tell(&self, app: &AppHandle, owner: u64) {
        let (status, active) = {
            let g = self.inner.lock().unwrap();
            (g.status.clone(), g.active.clone())
        };
        if status.picture {
            self.publish(app, owner, status, active);
        }
    }

    /// The colours of the video on screen, and how the song's time maps to the video's.
    pub fn colors(&self, video_id: &str) -> Option<(Arc<crate::bars::Colors>, Vec<Segment>)> {
        let g = self.inner.lock().unwrap();
        let c = g.colors.iter().find(|c| c.0 == video_id)?.1.clone();
        Some((c, g.active.as_ref().map(|a| a.req.segments.clone()).unwrap_or_default()))
    }

    // Caller holds resources. A failure can only release this owner's resources.
    async fn transition(&self, st: &AppState, app: &AppHandle, mut a: Active, started: Instant) -> VideoStatus {
        let t = a.ticket;
        let remaining = FIRST_FRAME_TIMEOUT.saturating_sub(started.elapsed());
        let res = tokio::time::timeout(remaining, self.attach(st, app, &mut a, started)).await;
        if !self.current(t.id) {
            return self.status();
        }
        let status = match res {
            Ok(Ok(status)) if t.valid(st) => return self.publish(app, t.id, status, Some(a)),
            _ if !t.valid(st) => closed(),
            Ok(Err(msg)) => error(msg),
            _ => error(video_failure_text("timeout")),
        };
        self.release(st, app).await;
        self.publish(app, t.id, status, None)
    }

    async fn attach(&self, st: &AppState, app: &AppHandle, a: &mut Active, started: Instant) -> Result<VideoStatus, &'static str> {
        let t = a.ticket;
        // session_of can touch SQLite. Validate before attaching and before publishing,
        // but keep the 40 ms frame wait on the in-memory playback snapshot.
        let live = || self.current(t.id) && t.same_file(st);
        let mut swap = a.selected != usize::MAX;
        let mut fallback = false;
        let mut params = None;
        let mut first = None;
        let mut used_resync = false;
        loop {
            if !live() || !t.valid(st) {
                return Err("playback changed");
            }
            let choice = choice_for(&a.req);
            let pick = pick_variant(&a.variants, choice, a.hw).ok_or("no compatible video quality is available; playing audio only")?;
            let index = a.variants.iter().position(|v| std::ptr::eq(v, pick)).unwrap();
            let source = picture_source(&pick.url, &a.req.segments).ok_or("the video timeline is incompatible; playing audio only")?;
            let changed = index != a.selected;
            if changed {
                let result = if swap {
                    st.player.video_swap(t.epoch, source).await
                } else {
                    let wid = crate::video::surface::show(app, a.req.rect)
                        .await
                        .map_err(|_| "video window unavailable")?;
                    if !live() {
                        return Err("playback changed");
                    }
                    if a.req.track_id == a.req.video_id
                        && a.req.segments.is_empty()
                        && matches!(choice, QualityChoice::Auto { .. })
                        && st.player.video_preview(t.epoch, wid, pick.height).await
                    {
                        let preview = Instant::now();
                        while live() && preview.elapsed() < Duration::from_millis(1200) {
                            let i = st.player.video_info().await;
                            if i.configured && i.rendered && i.output_height == i.height && i.height > 0 {
                                first = Some(started.elapsed().as_millis() as u64);
                                self.publish(app, t.id, VideoStatus {
                                    phase: "opening",
                                    track_id: Some(a.req.track_id.clone()),
                                    video_id: Some(a.req.video_id.clone()),
                                    confirmed: a.req.confirmed,
                                    height: Some(i.height as u32),
                                    width: Some(i.width as u32),
                                    first_frame_ms: first,
                                    picture: true,
                                    ..Default::default()
                                }, None);
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(25)).await;
                        }
                    }
                    if !live() {
                        return Err("playback changed");
                    }
                    st.player.video_start(t.epoch, wid, source).await
                };
                result.map_err(|e| video_failure_text(&e))?;
                // The previous rendition has been removed, including if the next
                // action is a software downgrade back to that same rendition.
                a.selected = index;
            }
            let attached = Instant::now();
            let mut aligned = false;
            let mut resynced = false;
            let mut stable = 0;
            let info = loop {
                if !live() {
                    return Err("playback changed");
                }
                let i = st.player.video_info().await;
                if i.width > 0 {
                    params.get_or_insert(started.elapsed().as_millis() as u64);
                }
                // video-params can update before the VO presents the new resolution or
                // hwdec-current becomes available. Don't mistake that transient for software.
                if pick.height > crate::video::SOFTWARE_MAX_HEIGHT
                    && i.height == i64::from(pick.height)
                    && i.hwdec == "no"
                    && attached.elapsed() >= Duration::from_millis(350)
                {
                    // An unsupported high-resolution decoder might never produce a frame.
                    // Downgrade while there is still time to validate the replacement.
                    break i;
                }
                // Once the new file has delivered a decoded picture it can seek: jump it to the song's position (Engine::video_align).
                let delivered = i.width > 0 && !i.hwdec.is_empty() && attached.elapsed() >= Duration::from_millis(60);
                if !aligned && (delivered || attached.elapsed() >= Duration::from_millis(1500)) {
                    st.player.send(Cmd::VideoAlign(t.epoch));
                    aligned = true;
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    continue;
                }
                let ready = aligned && frame_ready(&i, pick.height, attached.elapsed());
                if ready && !i.buffering && (i.sync.abs() < 0.12 || st.player.snapshot().status == crate::controller::Status::Paused) {
                    stable += 1;
                    if stable >= 4 {
                        break i;
                    }
                } else {
                    stable = 0;
                }
                #[cfg(feature = "selftest")]
                if attached.elapsed().as_millis() % 1000 < 45 {
                    if let Some(path) = std::env::var_os("MUSIC_DATA_DIR") {
                        use std::io::Write;
                        if let Ok(mut f) = std::fs::OpenOptions::new()
                            .append(true)
                            .create(true)
                            .open(std::path::PathBuf::from(path).join("video-diag.log"))
                        {
                            let _ = writeln!(f, "waiting for {}p at {}ms {i:?}", pick.height, attached.elapsed().as_millis());
                        }
                    }
                }
                let waiting = i.output_height != i64::from(pick.height) || !i.rendered || i.sync.abs() > 0.15;
                if waiting && i.width > 0 && live() && !i.buffering {
                    if !resynced
                        && st.player.snapshot().status == crate::controller::Status::Paused
                        && attached.elapsed() >= Duration::from_millis(500)
                    {
                        // A paused file cannot naturally advance to the next keyframe.
                        // Never flush a playing audio stream just to accelerate a quality switch.
                        st.player.send(Cmd::VideoResync {
                            epoch: t.epoch,
                            paused_only: true,
                        });
                        resynced = true;
                        used_resync = true;
                    }
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            };
            let hardware = !info.hwdec.is_empty() && info.hwdec != "no";
            if !hardware && info.height > i64::from(crate::video::SOFTWARE_MAX_HEIGHT) {
                if fallback {
                    return Err("hardware decoding unavailable; playing audio only");
                }
                fallback = true;
                a.hw = Decoders::software_only();
                swap = true;
                continue;
            }
            let requested = match a.req.quality {
                QualityChoice::Manual(h) => Some(h),
                _ => None,
            };
            let msg = if fallback {
                Some("hardware decoding unavailable; reduced video quality".into())
            } else if requested.is_some_and(|h| h != pick.height) {
                Some("requested quality unavailable; using a lower resolution".into())
            } else {
                None
            };
            let ready = started.elapsed().as_millis() as u64;
            return Ok(VideoStatus {
                phase: "playing",
                track_id: Some(a.req.track_id.clone()),
                video_id: Some(a.req.video_id.clone()),
                confirmed: a.req.confirmed,
                requested,
                height: Some(info.height as u32),
                width: Some(info.width as u32),
                shapes: vec![], // filled in by `publish`, like `colors`
                colors: false,
                codec: Some(info.codec),
                hwdec: Some(info.hwdec),
                offered: offered(a),
                first_frame_ms: first.or(Some(ready)),
                ready_ms: Some(ready),
                picture: true,
                resynced: used_resync,
                params_ms: params,
                message: msg,
            });
        }
    }

    pub async fn set_quality(&self, st: &AppState, app: &AppHandle, choice: QualityChoice, allow_4k: bool) -> VideoStatus {
        let owner = self.inner.lock().unwrap().owner;
        self.change(st, app, owner, choice, Some(allow_4k)).await
    }

    async fn change(&self, st: &AppState, app: &AppHandle, owner: u64, choice: QualityChoice, allow: Option<bool>) -> VideoStatus {
        let _lock = self.resources.lock().await;
        let (mut a, mut status) = {
            let g = self.inner.lock().unwrap();
            let Some(a) = &g.active else { return g.status.clone() };
            if owner != g.owner || (allow.is_none() && !matches!(a.req.quality, QualityChoice::Auto { .. })) {
                return g.status.clone();
            }
            (a.clone(), g.status.clone())
        };
        a.req.quality = choice;
        if let Some(enabled) = allow {
            a.req.allow_4k = enabled;
        }
        if pick_variant(&a.variants, choice_for(&a.req), a.hw).is_none() {
            if !a.req.allow_4k && status.height.is_some_and(|h| h > AUTO_MAX_HEIGHT) {
                self.release(st, app).await;
                return self.publish(app, owner, error("no permitted video quality is available; playing audio only"), None);
            }
            status.message = Some("requested quality unavailable".into());
            return self.publish(app, owner, status, self.active());
        }
        status.phase = "switching";
        self.publish(app, owner, status, None);
        self.transition(st, app, a, Instant::now()).await
    }

    fn active(&self) -> Option<Active> {
        self.inner.lock().unwrap().active.clone()
    }

    pub async fn set_rect(&self, app: &AppHandle, rect: [i32; 4]) {
        let _lock = self.resources.lock().await;
        {
            let mut g = self.inner.lock().unwrap();
            let Some(a) = g.active.as_mut() else { return };
            a.req.rect = rect;
        }
        let _ = crate::video::surface::show(app, rect).await;
    }

    async fn release(&self, st: &AppState, app: &AppHandle) {
        if crate::video::surface::is_open() {
            st.player.video_stop().await;
            crate::video::surface::hide(app).await;
        }
    }

    pub async fn close(&self, st: &AppState, app: &AppHandle) {
        let id = {
            let mut g = self.inner.lock().unwrap();
            let id = g.reserve();
            g.claim(id);
            id
        };
        let _lock = self.resources.lock().await;
        if self.current(id) {
            self.release(st, app).await;
            self.publish(app, id, closed(), None);
        }
    }

    fn watch(&self, st: &AppState, app: &AppHandle, ticket: Ticket) {
        let player = st.player.clone();
        let app = app.clone();
        let mgr = st.video.clone();
        tauri::async_runtime::spawn(async move {
            let mut rx = player.state.clone();
            let mut checked = Instant::now();
            let mut last_switch = Instant::now();
            let mut drops = 0;
            let mut stalls = 0;
            let mut missing = 0;
            let mut drift = 0;
            let mut corrected = false;
            let mut last_rect = None;
            loop {
                tokio::select! {
                    changed = rx.changed() => { if changed.is_err() { break; } }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                if !mgr.current(ticket.id) {
                    break;
                }
                let st = app.state::<AppState>();
                let due = checked.elapsed() >= Duration::from_secs(1);
                if !ticket.same_file(&st) || (due && !ticket.valid(&st)) || missing >= 3 {
                    let _lock = mgr.resources.lock().await;
                    if mgr.current(ticket.id) {
                        mgr.release(&st, &app).await;
                        mgr.publish(&app, ticket.id, if missing >= 3 { error(video_failure_text("")) } else { closed() }, None);
                    }
                    break;
                }
                if !due {
                    continue;
                }
                checked = Instant::now();
                let Some(a) = mgr.active() else {
                    if mgr.status().phase == "switching" {
                        continue;
                    }
                    break;
                };
                let info = player.video_info().await;
                missing = if info.configured && info.external_tracks > 0 { 0 } else { missing + 1 };
                let playing = player.snapshot().status == crate::controller::Status::Playing;
                drift = if playing && info.rendered && info.sync.abs() > 0.2 {
                    drift + 1
                } else {
                    0
                };
                if drift >= 2 {
                    // One correction per session. Repeated drift falls back to audio
                    // rather than putting the transport in a seek loop.
                    let _lock = mgr.resources.lock().await;
                    if !mgr.current(ticket.id) {
                        break;
                    }
                    if !ticket.valid(&st) {
                        continue;
                    }
                    let now = player.video_info().await;
                    if now.sync.abs() > 0.2 && now.rendered {
                        if corrected {
                            mgr.release(&st, &app).await;
                            mgr.publish(&app, ticket.id, error("video lost sync; playing audio only"), None);
                            break;
                        }
                        player.send(Cmd::VideoResync {
                            epoch: ticket.epoch,
                            paused_only: false,
                        });
                        corrected = true;
                    }
                    drift = 0;
                    continue;
                }
                let QualityChoice::Auto { ceiling } = a.req.quality else { continue };
                let unstable = info.buffering || info.drops.saturating_sub(drops) > 5;
                stalls = if unstable { stalls + 1 } else { 0 };
                drops = info.drops;
                let same_rect = last_rect == Some(a.req.rect);
                last_rect = Some(a.req.rect);
                if !same_rect || last_switch.elapsed() < Duration::from_secs(6) {
                    continue;
                }
                let limit = if stalls >= 2 {
                    ceiling.min(a.variants[a.selected].height.saturating_sub(1))
                } else {
                    ceiling
                };
                let mut req = a.req.clone();
                req.quality = QualityChoice::Auto { ceiling: limit };
                if pick_variant(&a.variants, choice_for(&req), a.hw).is_some_and(|v| v.height != a.variants[a.selected].height) {
                    mgr.change(&st, &app, ticket.id, req.quality, None).await;
                    last_switch = Instant::now();
                    stalls = 0;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_lookup_cannot_claim_after_close_or_replacement() {
        let mut g = Inner::default();
        let a = g.reserve();
        let b = g.reserve();
        assert!(g.claim(b));
        assert!(!g.claim(a));
        let pending = g.reserve();
        assert_eq!(g.owner, b); // unconfirmed lookup leaves B alive
        let close = g.reserve();
        assert!(g.claim(close));
        assert!(!g.claim(pending));
        assert_eq!(g.owner, close);
    }

    #[test]
    fn swap_waits_for_actual_output_and_decoder() {
        let mut i = crate::engine::VideoInfo {
            configured: true,
            rendered: true,
            external_tracks: 1,
            height: 1440,
            output_height: 720,
            ..Default::default()
        };
        assert!(!frame_ready(&i, 1440, Duration::from_secs(1)));
        i.output_height = 1440;
        assert!(!frame_ready(&i, 1440, Duration::ZERO));
        assert!(!frame_ready(&i, 1440, Duration::from_secs(1)));
        assert!(frame_ready(&i, 1440, Duration::from_secs(2)));
        i.hwdec = "d3d11va".into();
        assert!(frame_ready(&i, 1440, Duration::ZERO));
    }

    #[test]
    fn auto_and_manual_obey_opt_in_and_drawable() {
        let mut r = OpenRequest {
            track_id: String::new(),
            video_id: String::new(),
            confirmed: true,
            segments: vec![],
            quality: QualityChoice::Auto { ceiling: 2160 },
            allow_4k: true,
            rect: [0, 0, 960, 540],
            accept_unmapped: false,
        };
        assert_eq!(choice_for(&r), QualityChoice::Auto { ceiling: 720 });
        r.rect = [0, 0, 3840, 2160];
        assert_eq!(choice_for(&r), QualityChoice::Auto { ceiling: 1080 });
        r.quality = QualityChoice::Manual(2160);
        assert_eq!(choice_for(&r), QualityChoice::Manual(2160));
        r.allow_4k = false;
        assert_eq!(choice_for(&r), QualityChoice::Manual(1080));
    }
}
