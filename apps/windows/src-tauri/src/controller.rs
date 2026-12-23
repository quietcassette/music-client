//! Playback controller: the single owner of the shared `Queue`, the libmpv `Engine`, N+1
//! pre-resolution, bounded recovery and native stream-record cache population.
//!
//! Single actor task: commands, libmpv events and async resolution results all arrive on channels
//! and are handled sequentially, so there is no lock around queue/engine state. Frontends and OS
//! integrations only observe the `watch` state (derived from real libmpv events) and send `Cmd`s.

use crate::cache::{cache_key, AudioCache};
use crate::engine::{EndReason, Engine, EngineEvent, StreamIssue};
use crate::stats_recorder::{EndKind, ListenRecorder};
use music_core::client_policy::PlayerClient;
use music_core::clock::{Clock, SystemClock};
use music_core::db::{now_secs, Db};
use music_core::domain::TrackMeta;
use music_core::books::is_book;
use music_core::local::is_local;
use music_core::models::{QualityPreset, QueueEntryId, RepeatMode};
use music_core::queue::{
    load_session, save_session, Advance, Checkpointer, PersistEvent, PlaybackContext, PreviousAction, Queue, QueueEntry, RemoveOutcome, Rng,
};
use music_core::recovery::{AfterFailure, FailureReport, RecoveryController, RecoveryOutcome};
use music_core::resolver::{
    should_preresolve, FailureKind, PrefetchKey, PrefetchSlot, PrefetchTicket, ResolveError, Resolver, RustyPipePlayer,
};
use music_core::service::Session;
use music_core::stream::{AudioCodecKind, CodecSupport, Freshness, ResolvedAudioSource, StreamDescriptor};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Idle,
    Resolving,
    Loading,
    Buffering,
    Playing,
    Paused,
    Seeking,
    Recovering,
    Ended,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueueItem {
    pub id: u64,
    pub track: TrackMeta,
    /// Added by the app because it is like what was playing, not by the user.
    pub similar: bool,
}

/// Another recording of the current song, playing in its place.
#[derive(Debug, Clone, Serialize)]
pub struct Version {
    pub video_id: String,
    /// Where the two line up; empty when that could not be found out.
    pub map: Vec<crate::align::Anchor>,
    /// Length of the song itself.
    pub song_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlayerState {
    pub status: Status,
    pub track: Option<TrackMeta>,
    pub entry_id: Option<u64>,
    /// Valid only for a loaded audio file. A repeat or reload invalidates pending video commands.
    #[serde(skip)]
    pub video_epoch: Option<u64>,
    pub current_index: Option<usize>,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: &'static str,
    pub queue_rev: u64,
    /// "hit" (playing a local cache file), "recording" (stream-record active), "none".
    pub cache: &'static str,
    pub error: Option<String>,
    /// Set while the current song plays with the sound of its video. Position and duration are then the video's.
    pub version: Option<Version>,
    #[serde(skip)]
    pub queue: Arc<Vec<QueueItem>>,
    /// The song that waits while a book plays.
    pub parked: Option<TrackMeta>,
}

impl PlayerState {
    fn empty() -> Self {
        Self {
            status: Status::Idle,
            track: None,
            entry_id: None,
            video_epoch: None,
            current_index: None,
            position_ms: 0,
            duration_ms: None,
            volume: 100,
            shuffle: false,
            repeat: "off",
            queue_rev: 0,
            cache: "none",
            error: None,
            version: None,
            queue: Arc::new(vec![]),
            parked: None,
        }
    }
}

pub enum Cmd {
    PlayTracks { tracks: Vec<TrackMeta>, start: usize, context: PlaybackContext },
    PlaySingle(TrackMeta),
    /// A book takes the queue; the music waits. `true` = without starting the sound.
    PlayBook(music_core::books::Start, bool),
    /// The music that waits takes the queue back.
    BackToMusic,
    /// To this place in the book that plays.
    BookGo(u64),
    BookSpeed(f64),
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Previous,
    SeekMs(u64),
    SetVolume(u8),
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    Select(u64),
    Remove(u64),
    PlayNext(TrackMeta),
    AddToQueue(TrackMeta),
    ClearQueue,
    ClearUpcoming,
    MoveQueue { id: u64, index: usize },
    SetPreset(QualityPreset),
    SetCacheCap(u64),
    ClearCache,
    /// Verification only: behaves like a mid-playback stream failure.
    #[cfg(feature = "selftest")]
    DebugFail,
    /// Play the current song with the sound of this video (`None`: its own again), going on at the same musical moment.
    UseVersion { epoch: u64, version: Option<Version>, reply: oneshot::Sender<bool> },
    /// Get this song's link ready; `None` = the current one (after start-up).
    Prepare(Option<String>),
    SetStatsEnabled(bool),
    /// Keep playing similar songs when the queue runs low.
    SetSimilar(bool),
    /// Apply + persist the audio-effects profile (EQ, normalisation, speed, pitch, gapless, device).
    SetFx(crate::audio_fx::AudioFx, oneshot::Sender<crate::audio_fx::FxReport>),
    /// Output devices as libmpv lists them (`auto` first).
    ListDevices(oneshot::Sender<Vec<crate::audio_fx::AudioDevice>>),
    ClearStatsSession(oneshot::Sender<()>),
    /// Video surface opened: attach this stream to the playing file inside native window `wid` (replies with the result).
    VideoPreview { epoch: u64, wid: i64, ceiling: u32, reply: oneshot::Sender<bool> },
    VideoStart { epoch: u64, wid: i64, url: String, reply: oneshot::Sender<Result<(), String>> },
    /// Quality change: swap the picture stream, audio untouched.
    VideoSwap { epoch: u64, url: String, reply: oneshot::Sender<Result<(), String>> },
    VideoAlign(u64),
    VideoResync { epoch: u64, paused_only: bool },
    VideoPart(Option<[f64; 4]>),
    VideoStop(oneshot::Sender<()>),
    VideoInfo(oneshot::Sender<crate::engine::VideoInfo>),
    #[cfg(feature = "selftest")]
    VideoShot(String),
    #[cfg(feature = "selftest")]
    VideoDiag(oneshot::Sender<String>),
    /// Stops playback, persists the session, releases libmpv. Replies when done.
    Shutdown(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct PlayerHandle {
    tx: mpsc::UnboundedSender<Cmd>,
    pub state: watch::Receiver<Arc<PlayerState>>,
}

impl PlayerHandle {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
    pub fn snapshot(&self) -> Arc<PlayerState> {
        self.state.borrow().clone()
    }
    pub async fn set_fx(&self, fx: crate::audio_fx::AudioFx) -> Option<crate::audio_fx::FxReport> {
        let (t, r) = oneshot::channel();
        self.tx.send(Cmd::SetFx(fx, t)).ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(8), r).await.ok()?.ok()
    }
    pub async fn devices(&self) -> Vec<crate::audio_fx::AudioDevice> {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::ListDevices(t)).is_err() {
            return Vec::new();
        }
        tokio::time::timeout(std::time::Duration::from_secs(3), r).await.ok().and_then(|x| x.ok()).unwrap_or_default()
    }
    pub async fn video_preview(&self, epoch: u64, wid: i64, ceiling: u32) -> bool {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Cmd::VideoPreview { epoch, wid, ceiling, reply }).is_ok() && rx.await.unwrap_or(false)
    }
    pub async fn video_start(&self, epoch: u64, wid: i64, url: String) -> Result<(), String> {
        let (reply, r) = oneshot::channel();
        self.tx.send(Cmd::VideoStart { epoch, wid, url, reply }).map_err(|_| "player gone".to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(20), r).await.map_err(|_| "video start timed out".to_string())?.map_err(|_| "player gone".to_string())?
    }
    pub async fn video_swap(&self, epoch: u64, url: String) -> Result<(), String> {
        let (reply, r) = oneshot::channel();
        self.tx.send(Cmd::VideoSwap { epoch, url, reply }).map_err(|_| "player gone".to_string())?;
        tokio::time::timeout(std::time::Duration::from_secs(20), r).await.map_err(|_| "video swap timed out".to_string())?.map_err(|_| "player gone".to_string())?
    }
    pub async fn video_stop(&self) {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::VideoStop(t)).is_ok() { let _ = r.await; }
    }
    #[cfg(feature = "selftest")]
    pub async fn video_diag(&self) -> String {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::VideoDiag(t)).is_err() { return String::new(); }
        tokio::time::timeout(std::time::Duration::from_secs(2), r).await.ok().and_then(|x| x.ok()).unwrap_or_default()
    }
    pub async fn video_info(&self) -> crate::engine::VideoInfo {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::VideoInfo(t)).is_err() { return Default::default(); }
        tokio::time::timeout(std::time::Duration::from_secs(3), r).await.ok().and_then(|x| x.ok()).unwrap_or_default()
    }
    pub async fn shutdown(&self) {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::Shutdown(t)).is_ok() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), r).await;
        }
    }
    pub async fn clear_stats_session(&self) {
        let (t, r) = oneshot::channel();
        if self.tx.send(Cmd::ClearStatsSession(t)).is_ok() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), r).await;
        }
    }
}

#[path = "book_player.rs"]
mod book_player;
pub fn book_speed(db: &Db) -> f64 {
    book_player::saved_speed(db)
}

pub struct Deps {
    pub db: Arc<Db>,
    pub resolver: Arc<Resolver<RustyPipePlayer>>,
    pub ready: Arc<crate::ready::Ready>,
    pub cache: Arc<AudioCache>,
    pub local: Arc<music_core::local::Local>,
    pub books: Arc<music_core::books::Books>,
    pub session: Arc<dyn Fn() -> Session + Send + Sync>,
    pub preset: QualityPreset,
    /// Songs like this one (`None`: could not ask).
    pub similar: Similar,
}

pub type Similar = Arc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<Vec<TrackMeta>>> + Send>> + Send + Sync>;

/// Fewer songs than this left to play: add similar ones.
const LOW_QUEUE: usize = 5;
/// How many are added at a time.
const SIMILAR_BATCH: usize = 25;
pub const SIMILAR_SETTING: &str = "queue.similar";

/// Which of `found` go behind the queue: nothing that is already in it, in any release.
fn new_ones(queue: &[QueueEntry], found: Vec<TrackMeta>) -> Vec<TrackMeta> {
    use music_core::recommend::variant_key;
    let mut ids: std::collections::HashSet<String> = queue.iter().map(|e| e.track.id.clone()).collect();
    let mut keys: std::collections::HashSet<String> = queue.iter().map(|e| variant_key(&e.track)).collect();
    found.into_iter().filter(|t| ids.insert(t.id.clone()) && keys.insert(variant_key(t))).take(SIMILAR_BATCH).collect()
}

/// A libmpv log line older than this says nothing about the current failure.
const ISSUE_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(10);

struct Recording {
    partial: PathBuf,
    key: String,
    ext: &'static str,
    content_length: Option<u64>,
}

struct Cur {
    entry: QueueEntryId,
    gen: u64,
    descriptor: Option<StreamDescriptor>,
    local: Option<PathBuf>,
    recording: Option<Recording>,
    /// The app fetches this one itself; it also takes care of the offline copy.
    song: Option<Arc<crate::feed::Song>>,
    prefetched: bool,
}

struct Appended {
    entry: QueueEntryId,
    descriptor: Option<StreamDescriptor>,
    local: Option<PathBuf>,
    recording: Option<Recording>,
    /// The app fetches this one itself; it also takes care of the offline copy.
    song: Option<Arc<crate::feed::Song>>,
}

enum Internal {
    Resolved { gen: u64, entry: QueueEntryId, start_ms: u64, paused: bool, res: Result<ResolvedAudioSource, ResolveError> },
    Prefetched { ticket: PrefetchTicket, key: PrefetchKey, res: Option<ResolvedAudioSource> },
    Recovered { gen: u64, entry: QueueEntryId, outcome: RecoveryOutcome },
    Retry { gen: u64 },
    Similar { ask: u64, found: Option<Vec<TrackMeta>> },
    /// An own file is missing or cannot be played.
    NoFile { gen: u64 },
    Book(book_player::BookEvent),
}

/// Plain-language reason shown in the player when a track cannot be played (never includes URLs or tokens).
pub(crate) fn failure_text(kind: FailureKind) -> String {
    match kind {
        FailureKind::Http403 | FailureKind::AccessRestricted | FailureKind::ClientRejected | FailureKind::TokenProvisioning | FailureKind::NoClientAvailable => {
            "this track could not be played: the provider refused the stream"
        }
        FailureKind::Unavailable => "this track is unavailable",
        FailureKind::SessionInvalid => "sign-in expired: sign in again to play this track",
        FailureKind::UnsupportedFormat | FailureKind::DecoderFailure => "this track's format could not be decoded",
        FailureKind::Network | FailureKind::Timeout => "network problem while loading this track",
        _ => "this track could not be played",
    }
    .to_string()
}

struct Ctl {
    file_serial: u64,
    engine: Option<Engine>,
    queue: Queue,
    deps: Deps,
    recovery: Arc<RecoveryController<RustyPipePlayer>>,
    prefetch: Arc<PrefetchSlot>,
    clock: Arc<dyn Clock>,
    checkpoint: Checkpointer,
    int_tx: mpsc::UnboundedSender<Internal>,
    state_tx: watch::Sender<Arc<PlayerState>>,
    cur: Option<Cur>,
    appended: Option<Appended>,
    // live facts derived from libmpv events
    loaded: bool,
    paused: bool,
    seeking: bool,
    buffering: bool,
    position_ms: u64,
    duration_ms: Option<u64>,
    /// Resolving / Recovering / Ended / Failed / Stopped override the engine-derived status.
    stage: Option<Status>,
    error: Option<String>,
    queue_cache: Arc<Vec<QueueItem>>,
    queue_cache_rev: u64,
    last_failure: Option<FailureReport>,
    /// Partial recordings libmpv still held open when invalidated; deleted once the stream closes.
    pending_delete: Vec<PathBuf>,
    /// Last libmpv log classification for the current file (network drop vs HTTP 403).
    stream_issue: Option<(StreamIssue, std::time::Instant)>,
    /// The entry playing with a video's sound, and which video.
    version: Option<(QueueEntryId, Version)>,
    /// The entry whose successor has been prepared, and that successor.
    warmed: Option<(QueueEntryId, Option<QueueEntryId>)>,
    recorder: ListenRecorder,
    mono_epoch: std::time::Instant,
    context_label: Option<String>,
    similar_on: bool,
    /// Entries the app added itself.
    similar: std::collections::HashSet<u64>,
    /// Counts requests for similar songs; an answer to an older one is dropped.
    similar_ask: u64,
    similar_pending: bool,
    /// The user emptied the rest of the queue: leave it empty until they play something new.
    similar_rest: bool,
    /// The queue ran out while similar songs were on their way: go on with the first of them.
    similar_waiting: bool,
    /// Own files in a row that could not be played.
    missing: usize,
    /// A book is in the player, at the speed for books.
    reading: bool,
    noted: Option<std::time::Instant>,
    /// The song that waits while a book plays.
    parked: Option<TrackMeta>,
}

pub fn load_fx(db: &Db) -> Option<crate::audio_fx::AudioFx> {
    let raw = db.get_setting(crate::audio_fx::SETTING_KEY).ok().flatten()?;
    serde_json::from_str::<crate::audio_fx::AudioFx>(&raw).ok().map(|f| f.sanitized())
}

pub fn spawn(deps: Deps, rt: &tokio::runtime::Handle) -> Result<PlayerHandle, String> {
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let engine = Engine::new(ev_tx).map_err(|e| format!("libmpv init failed: {e}"))?;
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (int_tx, int_rx) = mpsc::unbounded_channel();
    let (state_tx, state_rx) = watch::channel(Arc::new(PlayerState::empty()));

    // A restored session is always paused: no autoplay after launch (spec 13).
    let restored = load_session(&deps.db, Rng::from_system()).ok().flatten();
    let queue = restored.map(|r| r.queue).unwrap_or_else(|| Queue::new(Rng::from_system()));
    let _ = engine.set_volume(queue.volume());
    // Restore saved audio effects. A default profile adds no filter and touches nothing (zero overhead).
    if let Some(fx) = load_fx(&deps.db) {
        if fx != crate::audio_fx::AudioFx::default() {
            let _ = engine.apply_fx(&fx);
            let _ = engine.set_audio_device(&fx.device);
        }
    }
    let recovery = Arc::new(RecoveryController::new(deps.resolver.clone(), queue.generation_handle()));
    recovery.set_playing(false);
    let position_ms = queue.position_ms();
    let stats_on = deps.db.get_setting("stats.enabled").ok().flatten().as_deref() != Some("0");
    let similar_on = deps.db.get_setting(SIMILAR_SETTING).ok().flatten().as_deref() != Some("0");
    let boot_nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let mut ctl = Ctl {
        file_serial: 0,
        engine: Some(engine),
        queue,
        deps,
        recovery,
        prefetch: Arc::new(PrefetchSlot::default()),
        clock: Arc::new(SystemClock),
        checkpoint: Checkpointer::new(10_000),
        int_tx,
        state_tx,
        cur: None,
        appended: None,
        loaded: false,
        paused: true,
        seeking: false,
        buffering: false,
        position_ms,
        duration_ms: None,
        stage: None,
        error: None,
        queue_cache: Arc::new(vec![]),
        queue_cache_rev: u64::MAX,
        last_failure: None,
        pending_delete: Vec::new(),
        stream_issue: None,
        version: None,
        warmed: None,
        recorder: ListenRecorder::new(stats_on, boot_nonce),
        mono_epoch: std::time::Instant::now(),
        context_label: None,
        similar_on,
        similar: Default::default(),
        similar_ask: 0,
        similar_pending: false,
        similar_rest: false,
        similar_waiting: false,
        missing: 0,
        reading: false,
        noted: None,
        parked: None,
    };
    ctl.publish();
    rt.spawn(async move { ctl.run(cmd_rx, ev_rx, int_rx).await });
    Ok(PlayerHandle { tx: cmd_tx, state: state_rx })
}

fn ext_for(d: &StreamDescriptor) -> &'static str {
    match d.codec {
        AudioCodecKind::Opus => "webm",
        AudioCodecKind::Aac => "m4a",
    }
}

impl Ctl {
    async fn run(
        mut self,
        mut cmd_rx: mpsc::UnboundedReceiver<Cmd>,
        mut ev_rx: mpsc::UnboundedReceiver<EngineEvent>,
        mut int_rx: mpsc::UnboundedReceiver<Internal>,
    ) {
        loop {
            tokio::select! {
                Some(c) = cmd_rx.recv() => {
                    if let Cmd::Shutdown(done) = c {
                        self.shutdown();
                        let _ = done.send(());
                        return;
                    }
                    match c {
                        Cmd::SetFx(fx, tx) => {
                            let fx = fx.sanitized();
                            let mut rep = self.eng().apply_fx(&fx);
                            if self.reading {
                                let _ = self.eng().set_speed(book_player::saved_speed(&self.deps.db));
                            }
                            let dev = self.eng().set_audio_device(&fx.device);
                            if dev != fx.device {
                                rep.problems.push("Saved output device is unavailable; using the system default.".into());
                            }
                            // Persist the requested profile (the saved device stays, so a re-plugged device returns).
                            if let Ok(j) = serde_json::to_string(&fx) {
                                let _ = self.deps.db.set_setting(crate::audio_fx::SETTING_KEY, &j);
                            }
                            let _ = tx.send(rep);
                            continue;
                        }
                        Cmd::VideoPreview { epoch, wid, ceiling, reply } => {
                            let ok = self.video_epoch() == Some(epoch) && !reply.is_closed() && self.eng().video_preview(wid, ceiling);
                            let _ = reply.send(ok);
                            continue;
                        }
                        Cmd::VideoStart { epoch, wid, url, reply } => {
                            if self.video_epoch() != Some(epoch) || reply.is_closed() {
                                let _ = reply.send(Err("playback changed".into()));
                            } else {
                                let _ = reply.send(self.eng().video_start(wid, &url).map_err(|e| e.0));
                            }
                            continue;
                        }
                        Cmd::VideoSwap { epoch, url, reply } => {
                            if self.video_epoch() != Some(epoch) || reply.is_closed() {
                                let _ = reply.send(Err("playback changed".into()));
                            } else {
                                let _ = reply.send(self.eng().video_swap(&url).map_err(|e| e.0));
                            }
                            continue;
                        }
                        Cmd::VideoAlign(epoch) => {
                            if self.video_epoch() == Some(epoch) && !self.seeking {
                                let _ = self.eng().video_align();
                            }
                            continue;
                        }
                        Cmd::VideoPart(part) => {
                            self.eng().video_part(part);
                            continue;
                        }
                        Cmd::VideoResync { epoch, paused_only } => {
                            if self.video_epoch() == Some(epoch) && !self.seeking && (!paused_only || self.paused) {
                                // Same timestamp, but even an exact seek can add gaps to stream-record.
                                self.invalidate_recording();
                                let _ = self.eng().video_resync();
                            }
                            continue;
                        }
                        Cmd::VideoStop(tx) => {
                            self.eng().video_stop();
                            let _ = tx.send(());
                            continue;
                        }
                        #[cfg(feature = "selftest")]
                        Cmd::VideoDiag(tx) => {
                            let _ = tx.send(self.eng().video_diag());
                            continue;
                        }
                        #[cfg(feature = "selftest")]
                        Cmd::VideoShot(path) => {
                            self.eng().video_screenshot(&path);
                            continue;
                        }
                        Cmd::VideoInfo(tx) => {
                            let _ = tx.send(self.eng().video_info());
                            continue;
                        }
                        Cmd::ListDevices(tx) => {
                            let _ = tx.send(self.eng().audio_devices());
                            continue;
                        }
                        c => self.on_cmd(c),
                    }
                }
                Some(ev) = ev_rx.recv() => self.on_engine(ev),
                Some(i) = int_rx.recv() => self.on_internal(i),
                else => return,
            }
            self.publish();
        }
    }

    fn eng(&self) -> &Engine {
        self.engine.as_ref().expect("engine alive")
    }

    // ---- state ------------------------------------------------------------------------

    fn status(&self) -> Status {
        if let Some(s) = self.stage {
            return s;
        }
        if self.cur.is_none() {
            return if self.queue.current_id().is_some() { Status::Paused } else { Status::Idle };
        }
        if !self.loaded {
            return Status::Loading;
        }
        if self.paused {
            Status::Paused
        } else if self.seeking {
            Status::Seeking
        } else if self.buffering {
            Status::Buffering
        } else {
            Status::Playing
        }
    }

    fn video_epoch(&self) -> Option<u64> {
        self.cur.as_ref().filter(|c| self.loaded && self.stage.is_none() && Some(c.entry) == self.queue.current_id()).map(|_| self.file_serial)
    }

    fn publish(&mut self) {
        let rev = self.queue.queue_generation();
        if rev != self.queue_cache_rev {
            self.queue_cache = Arc::new(self.queue.active_entries().into_iter().map(|e| QueueItem { id: e.id, track: e.track.clone(), similar: self.similar.contains(&e.id) }).collect());
            self.queue_cache_rev = rev;
        }
        let cache = match &self.cur {
            Some(c) if c.local.is_some() => "hit",
            Some(c) if c.recording.is_some() || c.song.is_some() => "recording",
            _ => "none",
        };
        let st = PlayerState {
            status: self.status(),
            track: self.queue.current_entry().map(|e| e.track.clone()),
            video_epoch: self.video_epoch(),
            entry_id: self.queue.current_id().map(|i| i.0),
            current_index: self.queue.current_index(),
            position_ms: self.position_ms,
            duration_ms: self.duration_ms.or_else(|| self.queue.current_entry().and_then(|e| e.track.duration_s).map(|s| s as u64 * 1000)),
            volume: self.queue.volume(),
            shuffle: self.queue.shuffle(),
            repeat: match self.queue.repeat() {
                RepeatMode::Off => "off",
                RepeatMode::All => "all",
                RepeatMode::One => "one",
            },
            queue_rev: rev,
            cache,
            error: self.error.clone(),
            version: self.version.as_ref().filter(|(e, _)| Some(*e) == self.queue.current_id()).map(|(_, v)| v.clone()),
            queue: self.queue_cache.clone(),
            parked: self.parked.clone(),
        };
        let _ = self.state_tx.send(Arc::new(st));
    }

    fn persist(&mut self, ev: PersistEvent) {
        if self.checkpoint.should_write(ev, self.clock.as_ref()) {
            self.queue.set_position_ms(self.position_ms);
            let _ = save_session(&self.deps.db, &self.queue);
        }
    }

    fn session(&self) -> Session {
        (self.deps.session)()
    }

    // ---- recording lifecycle (11.5) ---------------------------------------------------

    fn drop_partial(&mut self, p: &std::path::Path) {
        if !self.deps.cache.discard(p) {
            self.pending_delete.push(p.to_path_buf());
        }
    }

    fn sweep_pending(&mut self) {
        if !self.pending_delete.is_empty() {
            let cache = self.deps.cache.clone();
            self.pending_delete.retain(|p| !cache.discard(p));
        }
    }

    /// Invalidate the native recording of the current file: disable `stream-record`, delete the partial.
    fn invalidate_recording(&mut self) {
        if let Some(rec) = self.cur.as_mut().and_then(|c| c.recording.take()) {
            let _ = self.eng().stop_recording();
            self.drop_partial(&rec.partial);
        }
    }

    fn discard_appended(&mut self) {
        if let Some(a) = self.appended.take() {
            if let Some(r) = a.recording {
                self.drop_partial(&r.partial);
            }
            self.eng().clear_pending();
        }
        self.prefetch.invalidate();
    }

    /// Promote the recording of a track that just reached a verified natural EOF.
    fn finalize_recording(&mut self, rec: Recording) {
        let size = std::fs::metadata(&rec.partial).map(|m| m.len()).unwrap_or(0);
        // Native recording may remux (never byte-identical), so only reject grossly short files.
        let plausible = size > 0 && rec.content_length.map_or(true, |cl| size * 2 >= cl);
        if !plausible {
            self.drop_partial(&rec.partial);
            return;
        }
        // libmpv closed the file at EOF; retry briefly in case Windows still holds the handle.
        for _ in 0..20 {
            if self.deps.cache.finalize(&rec.partial, &rec.key, rec.ext).is_ok() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        self.drop_partial(&rec.partial);
    }

    // ---- starting playback ------------------------------------------------------------

    fn reset_live(&mut self) {
        self.loaded = false;
        self.seeking = false;
        self.buffering = false;
        self.duration_ms = None;
        self.error = None;
        self.last_failure = None;
    }

    /// Which recording an entry plays: its own, or the video the listener switched to.
    fn source_id(&self, entry: QueueEntryId, track_id: &str) -> String {
        self.version.as_ref().filter(|(e, _)| *e == entry).map_or(track_id, |(_, v)| &v.video_id).to_string()
    }

    fn use_version(&mut self, epoch: u64, version: Option<Version>) -> bool {
        let (Some(cur), true) = (self.cur.as_ref().map(|c| c.entry), self.video_epoch() == Some(epoch)) else { return false };
        let old = self.version.take().filter(|(e, _)| *e == cur).map(|(_, v)| v);
        if old.as_ref().map(|v| &v.video_id) == version.as_ref().map(|v| &v.video_id) {
            self.version = old.map(|v| (cur, v));
            return true;
        }
        let now = self.eng().property_string("time-pos").and_then(|s| s.parse::<f64>().ok()).map_or(self.position_ms as i64, |s| (s * 1000.0) as i64);
        let song = old.as_ref().map_or(now, |v| crate::align::to_song(&v.map, now));
        let at = version.as_ref().map_or(song, |v| crate::align::to_video(&v.map, song));
        self.version = version.map(|v| (cur, v));
        // The change itself takes a moment.
        self.load_entry(cur, at as u64 + 40, self.paused);
        true
    }

    /// Begin (or restart) an entry from a user/queue action (never a recovery reload).
    fn start_entry(&mut self, id: QueueEntryId, start_ms: u64, paused: bool) {
        if self.version.as_ref().is_some_and(|(e, _)| *e != id) {
            self.version = None;
        }
        if let Some(track) = self.load_entry(id, start_ms, paused) {
            self.after_start(&track);
        }
    }

    fn load_entry(&mut self, id: QueueEntryId, start_ms: u64, paused: bool) -> Option<TrackMeta> {
        self.invalidate_recording();
        self.discard_appended();
        self.deps.cache.protect(None);
        let gen = self.queue.generation_handle().bump();
        self.reset_live();
        self.position_ms = start_ms;
        self.paused = paused;
        self.recovery.reset_episode();
        self.recovery.set_playing(!paused);
        let track = self.queue.entry(id)?.track.clone();
        let source = self.source_id(id, &track.id);
        let session = self.session();
        self.cur = Some(Cur { entry: id, gen, descriptor: None, local: None, recording: None, song: None, prefetched: false });

        self.voice(is_book(&source));
        if is_book(&source) {
            self.load_book(source, gen, start_ms, paused);
            return Some(track);
        }
        if is_local(&source) {
            let path = self.deps.local.path(&source).filter(|p| p.is_file());
            if let Some(p) = path.filter(|p| self.eng().load(&p.to_string_lossy(), start_ms, None, paused).is_ok()) {
                if let Some(c) = self.cur.as_mut() {
                    c.local = Some(p);
                }
                self.stage = None;
                return Some(track);
            }
            self.no_file(gen);
            return None;
        }
        if self.deps.cache.enabled() {
            if let Some(hit) = self.deps.cache.lookup_track(session.account, &source) {
                self.deps.cache.protect(Some(hit.path.clone()));
                if self.eng().load(&hit.path.to_string_lossy(), start_ms, None, paused).is_ok() {
                    if let Some(c) = self.cur.as_mut() {
                        c.local = Some(hit.path);
                    }
                    self.stage = None;
                    return Some(track);
                }
                self.deps.cache.remove(&hit.path);
            }
        }
        self.stage = Some(Status::Resolving);
        let (ready, tx) = (self.deps.ready.clone(), self.int_tx.clone());
        let (track_id, preset) = (source, self.deps.preset);
        let fresh_start = start_ms == 0;
        tokio::spawn(async move {
            // A panic inside the resolver task must still answer, or the player would sit on "Resolving" forever.
            let inner = tokio::spawn(async move { ready.get(&track_id, session, preset).await });
            let res = match inner.await {
                Ok(r) => r,
                Err(_) => Err(ResolveError { kind: FailureKind::Network }),
            };
            let _ = tx.send(Internal::Resolved { gen, entry: id, start_ms: if fresh_start { 0 } else { start_ms }, paused, res });
        });
        Some(track)
    }

    /// Go on with the next song, a moment later: a whole list of missing files must not race through.
    fn no_file(&mut self, gen: u64) {
        self.stage = Some(Status::Resolving);
        let tx = self.int_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            let _ = tx.send(Internal::NoFile { gen });
        });
    }

    fn after_start(&mut self, track: &TrackMeta) {
        // Books are not music: neither history nor statistics, and no songs behind them.
        if is_book(&track.id) {
            self.persist(PersistEvent::TrackTransition);
            return;
        }
        let acct = self.session().account;
        let _ = self.deps.db.record_local_play(acct, track);
        if let Some(id) = self.queue.current_id() {
            let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
            self.recorder.start_session(
                acct,
                id,
                track.clone(),
                self.duration_ms.or_else(|| track.duration_s.map(|s| s as u64 * 1000)),
                self.context_label.clone(),
                now_secs(),
                now_mono,
            );
        }
        self.persist(PersistEvent::TrackTransition);
        self.similar_waiting = false;
        self.fill_similar();
    }

    // ---- similar songs ---------------------------------------------------------------

    /// A new list or an emptied queue: answers still on their way belong to the old one.
    fn drop_similar(&mut self, rest: bool) {
        self.similar_ask += 1;
        self.similar_pending = false;
        self.similar_waiting = false;
        self.similar_rest = rest;
    }

    /// Ask once per started song, when little is left behind it. Never while a list repeats.
    fn fill_similar(&mut self) {
        let left = self.queue.current_index().map_or(0, |i| self.queue.len() - 1 - i);
        if !self.similar_on || self.similar_rest || self.similar_pending || left >= LOW_QUEUE || self.queue.repeat() != RepeatMode::Off {
            return;
        }
        let Some(id) = self.queue.current_entry().map(|e| e.track.id.clone()).filter(|i| !is_book(i)) else { return };
        self.similar_ask += 1;
        self.similar_pending = true;
        let (ask, answer, tx) = (self.similar_ask, (self.deps.similar)(id), self.int_tx.clone());
        tokio::spawn(async move {
            let found = tokio::time::timeout(std::time::Duration::from_secs(20), answer).await.ok().flatten();
            let _ = tx.send(Internal::Similar { ask, found });
        });
    }

    fn add_similar(&mut self, found: Vec<TrackMeta>) {
        let new = new_ones(self.queue.original_entries(), found);
        if new.is_empty() {
            return;
        }
        self.discard_appended();
        let first = self.queue.append_page(new);
        self.similar.extend(first.iter().map(|i| i.0));
        // What follows the current song may only be known now: let it be prepared.
        if let Some(c) = self.cur.as_mut() {
            c.prefetched = false;
        }
        self.persist(PersistEvent::QueueMutation);
        if std::mem::take(&mut self.similar_waiting) && self.cur.is_none() && self.stage == Some(Status::Ended) && self.queue.select(first[0]) {
            self.start_entry(first[0], 0, false);
        }
    }

    /// Take the similar songs that have not played yet out of the queue.
    fn take_similar(&mut self) -> Vec<TrackMeta> {
        let from = self.queue.current_index().map_or(0, |i| i + 1);
        let ids: Vec<QueueEntryId> = self.queue.active_ids().into_iter().skip(from).filter(|i| self.similar.contains(&i.0)).collect();
        ids.into_iter()
            .filter_map(|i| {
                let t = self.queue.entry(i).map(|e| e.track.clone());
                self.queue.remove(i);
                self.similar.remove(&i.0);
                t
            })
            .collect()
    }

    /// Hand a resolved source to libmpv. `allow_record`: only a fresh start at 0 ms may populate the cache.
    fn begin_playback(&mut self, src: ResolvedAudioSource, start_ms: u64, paused: bool, allow_record: bool) {
        let Some(url) = src.url().map(str::to_string) else { return };
        let d = src.descriptor().clone();
        let account = self.session().account;
        let song = self.deps.ready.feeds().song(&url, d.content_length);
        let mut rec = None;
        if song.is_none() && allow_record && start_ms == 0 && self.deps.cache.enabled() {
            let key = cache_key(account, &d.cache_key);
            let ext = ext_for(&d);
            rec = Some(Recording { partial: self.deps.cache.new_partial(&key, ext), key, ext, content_length: d.content_length });
        }
        let rec_path = rec.as_ref().map(|r| r.partial.clone());
        let source = match &song {
            Some(s) => {
                self.deps.ready.feeds().keep(&[s]);
                s.play(self.keep_copy(account, &d));
                s.uri()
            }
            None => url,
        };
        match self.eng().load(&source, start_ms, rec_path.as_deref(), paused) {
            Ok(()) => {
                if let Some(c) = self.cur.as_mut() {
                    c.descriptor = Some(d);
                    c.recording = rec;
                    c.song = song;
                }
                self.stage = None;
            }
            Err(e) => {
                if let Some(r) = rec {
                    self.drop_partial(&r.partial);
                }
                self.fail_hard(format!("player load failed: {e}"));
            }
        }
    }

    /// Saves the complete bytes of a song as its offline copy.
    fn keep_copy(&self, account: i64, d: &StreamDescriptor) -> Option<Box<dyn FnOnce(Vec<u8>) + Send>> {
        let cache = self.deps.cache.clone();
        if !cache.enabled() {
            return None;
        }
        let (key, ext) = (cache_key(account, &d.cache_key), ext_for(d));
        Some(Box::new(move |data| {
            let partial = cache.new_partial(&key, ext);
            if std::fs::write(&partial, data).is_err() || cache.finalize(&partial, &key, ext).is_err() {
                cache.discard(&partial);
            }
        }))
    }

    fn fail_hard(&mut self, msg: String) {
        self.invalidate_recording();
        let _ = self.eng().stop();
        self.stage = Some(Status::Failed);
        self.error = Some(msg);
    }

    // ---- commands ---------------------------------------------------------------------

    fn start_current(&mut self, paused: bool) {
        if let Some(id) = self.queue.current_id() {
            let pos = if self.queue.ended() { 0 } else { self.queue.position_ms() };
            self.start_entry(id, pos, paused);
        }
    }

    fn after_advance(&mut self, a: Advance) {
        match a {
            Advance::Play(id) => self.start_entry(id, 0, false),
            Advance::Ended => {
                self.stop_playback(Status::Ended);
                self.similar_waiting = self.similar_pending;
            }
            Advance::Empty => self.stop_playback(Status::Idle),
        }
    }

    fn stop_playback(&mut self, stage: Status) {
        self.invalidate_recording();
        self.discard_appended();
        self.queue.generation_handle().bump();
        self.recovery.set_playing(false);
        let _ = self.eng().stop();
        self.deps.cache.protect(None);
        self.cur = None;
        self.reset_live();
        self.stage = if stage == Status::Idle { None } else { Some(stage) };
        self.position_ms = 0;
        self.persist(PersistEvent::TrackTransition);
    }

    fn on_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::PlayTracks { tracks, start, context } => {
                self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                self.context_label = Some(format!("{context:?}"));
                self.forget_parked();
                if self.queue.load_context(tracks, start, context).is_ok() {
                    self.drop_similar(false);
                    self.similar.clear();
                    self.start_current(false);
                    self.persist(PersistEvent::QueueMutation);
                }
            }
            Cmd::PlaySingle(t) => {
                self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                self.context_label = Some("single".into());
                self.forget_parked();
                self.queue.play_single(t);
                self.drop_similar(false);
                self.similar.clear();
                self.start_current(false);
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::PlayBook(s, paused) => self.play_book(s, paused),
            Cmd::BackToMusic => self.back_to_music(),
            Cmd::BookGo(ms) => self.go_in_book(ms),
            Cmd::BookSpeed(x) => {
                let x = if x.is_finite() { x.clamp(0.5, 3.0) } else { 1.0 };
                let _ = self.deps.db.set_setting(book_player::SPEED_SETTING, &x.to_string());
                if self.reading {
                    let _ = self.eng().set_speed(x);
                }
            }
            Cmd::Play => self.do_play(),
            Cmd::Pause => self.do_pause(),
            Cmd::Toggle => {
                if self.cur.is_some() && !self.paused && self.stage.is_none() {
                    self.do_pause();
                } else {
                    self.do_play();
                }
            }
            Cmd::Stop => {
                self.recorder.finish(&self.deps.db, EndKind::Stopped, now_secs());
                self.stop_playback(Status::Stopped);
                self.similar_waiting = false;
            }
            Cmd::Next if self.skip_in_book(true) => {}
            Cmd::Previous if self.skip_in_book(false) => {}
            Cmd::Next => {
                self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                let a = self.queue.next();
                self.after_advance(a);
            }
            Cmd::Previous => match self.queue.previous(self.position_ms) {
                PreviousAction::SeekToStart => self.do_seek(0),
                PreviousAction::Play(id) => {
                    self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                    self.start_entry(id, 0, false);
                }
                PreviousAction::Nothing => {}
            },
            Cmd::SeekMs(ms) => self.do_seek(ms),
            Cmd::SetVolume(v) => {
                self.queue.set_volume(v);
                let _ = self.eng().set_volume(v);
            }
            Cmd::SetShuffle(on) => {
                self.discard_appended();
                // Similar songs stay behind the user's own.
                let rest = self.take_similar();
                self.queue.set_shuffle(on);
                self.similar.extend(self.queue.append_page(rest).iter().map(|i| i.0));
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::SetRepeat(m) => {
                self.discard_appended();
                self.queue.set_repeat(m);
                if m == RepeatMode::All {
                    self.drop_similar(false);
                    self.take_similar(); // the user's own list repeats
                } else if self.cur.is_some() {
                    self.fill_similar();
                }
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::Select(id) => {
                if self.queue.select(QueueEntryId(id)) {
                    self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                    self.start_entry(QueueEntryId(id), 0, false);
                }
            }
            Cmd::Remove(id) => {
                self.discard_appended();
                if let RemoveOutcome::CurrentRemoved(a) = self.queue.remove(QueueEntryId(id)) {
                    self.recorder.finish(&self.deps.db, EndKind::Skipped, now_secs());
                    self.after_advance(a);
                }
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::PlayNext(t) if self.add_to_music(&t, true) => {}
            Cmd::AddToQueue(t) if self.add_to_music(&t, false) => {}
            Cmd::PlayNext(t) => {
                self.discard_appended();
                self.queue.play_next(t);
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::AddToQueue(t) => {
                self.discard_appended();
                let from = self.queue.current_index().map_or(0, |i| i + 1);
                let before = self.queue.active_ids().iter().skip(from).position(|i| self.similar.contains(&i.0));
                let id = self.queue.add_to_queue(t);
                if let Some(n) = before {
                    self.queue.move_entry(id, from + n); // in front of the similar songs
                }
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::ClearQueue => {
                self.recorder.finish(&self.deps.db, EndKind::Stopped, now_secs());
                self.drop_similar(true);
                self.similar.clear();
                self.queue.clear();
                self.stop_playback(Status::Idle);
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::ClearUpcoming => {
                self.discard_appended();
                self.drop_similar(true);
                if self.queue.current_id().is_none() {
                    self.queue.clear();
                    self.stop_playback(Status::Idle);
                } else {
                    self.queue.clear_upcoming();
                }
                self.persist(PersistEvent::QueueMutation);
            }
            Cmd::MoveQueue { id, index } => {
                self.discard_appended();
                if self.queue.move_entry(QueueEntryId(id), index) {
                    self.persist(PersistEvent::QueueMutation);
                }
            }
            Cmd::SetPreset(p) => {
                self.deps.preset = p;
                self.prefetch.invalidate();
            }
            Cmd::SetCacheCap(b) => self.deps.cache.set_cap(b),
            Cmd::ClearCache => self.deps.cache.clear(),
            #[cfg(feature = "selftest")]
            Cmd::DebugFail => {
                if self.cur.as_ref().is_some_and(|c| c.local.is_none()) {
                    self.begin_recovery(Some(FailureKind::Http403));
                }
            }
            Cmd::SetSimilar(on) => {
                self.similar_on = on;
                if on {
                    self.similar_rest = false;
                    if self.cur.is_some() {
                        self.fill_similar();
                    }
                } else {
                    self.discard_appended();
                    self.drop_similar(false);
                    self.take_similar();
                    self.persist(PersistEvent::QueueMutation);
                }
            }
            Cmd::SetStatsEnabled(on) => {
                self.recorder.set_enabled(&self.deps.db, on, now_secs());
            }
            Cmd::UseVersion { epoch, version, reply } => {
                let done = self.use_version(epoch, version);
                let _ = reply.send(done);
            }
            Cmd::Prepare(track) => {
                let track = track.or_else(|| self.queue.current_id().and_then(|id| self.queue.entry(id)).map(|e| e.track.id.clone()));
                if let Some(t) = track {
                    self.prepare(t);
                }
            }
            Cmd::ClearStatsSession(done) => {
                self.recorder.clear_active_without_flushing();
                let _ = done.send(());
            }
            Cmd::Shutdown(_) | Cmd::SetFx(..) | Cmd::ListDevices(_) | Cmd::VideoPreview { .. } | Cmd::VideoStart { .. } | Cmd::VideoSwap { .. } | Cmd::VideoAlign(_) | Cmd::VideoResync { .. } | Cmd::VideoPart(_) | Cmd::VideoStop(_) | Cmd::VideoInfo(_) => {}
            #[cfg(feature = "selftest")]
            Cmd::VideoShot(_) | Cmd::VideoDiag(_) => {}
        }
    }

    fn do_play(&mut self) {
        match &self.cur {
            Some(_) => {
                let was = std::mem::replace(&mut self.paused, false);
                self.recovery.set_playing(true);
                if self.loaded {
                    let _ = self.eng().set_pause(false);
                }
                if was {
                    self.unpause_book();
                }
            }
            None => match self.book_track() {
                Some(t) => self.resume_book(&t),
                None => self.start_current(false),
            },
        }
    }

    fn do_pause(&mut self) {
        self.recovery.set_playing(false);
        if self.cur.is_some() {
            self.paused = true;
            let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
            self.recorder.on_pause_or_stall(&self.deps.db, now_secs(), now_mono);
            if self.loaded {
                let _ = self.eng().set_pause(true);
            }
            self.persist(PersistEvent::Pause);
            self.pause_book();
        }
    }

    fn do_seek(&mut self, ms: u64) {
        if self.cur.is_none() {
            self.queue.set_position_ms(ms);
            self.position_ms = ms;
            return;
        }
        // A seek invalidates a native recording; it is never restarted mid-track (11.5.3).
        self.invalidate_recording();
        self.recovery.note_seek(ms);
        let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
        self.recorder.on_seek(ms, now_mono);
        self.position_ms = ms;
        if self.loaded {
            let _ = self.eng().seek_ms(ms);
        }
        self.persist(PersistEvent::Seek);
    }

    // ---- engine events -----------------------------------------------------------------

    fn on_engine(&mut self, ev: EngineEvent) {
        if matches!(ev, EngineEvent::StartFile | EngineEvent::FileLoaded | EngineEvent::EndFile(_) | EngineEvent::PlaybackRestart) {
            self.sweep_pending();
        }
        match ev {
            EngineEvent::StartFile => self.stream_issue = None,
            EngineEvent::StreamIssue(i) => {
                // A 403 is the stronger signal; a later network line never downgrades it.
                if self.cur.is_some() && !matches!(self.stream_issue, Some((StreamIssue::Http403, _))) {
                    self.stream_issue = Some((i, std::time::Instant::now()));
                }
            }
            EngineEvent::FileLoaded => {
                self.file_serial = self.file_serial.wrapping_add(1);
                if self.cur.is_some() {
                    self.loaded = true;
                    self.stage = None;
                    self.error = None;
                }
            }
            EngineEvent::PlaybackRestart => {
                self.seeking = false;
                self.buffering = false;
            }
            EngineEvent::Pause(p) => {
                if self.cur.is_some() && self.loaded {
                    self.paused = p;
                    if p {
                        let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
                        self.recorder.on_pause_or_stall(&self.deps.db, now_secs(), now_mono);
                    }
                }
            }
            EngineEvent::CoreIdle(_) => {}
            EngineEvent::PausedForCache(b) => {
                self.buffering = b;
                if b {
                    let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
                    self.recorder.on_pause_or_stall(&self.deps.db, now_secs(), now_mono);
                }
            }
            EngineEvent::Seeking(b) => self.seeking = b,
            EngineEvent::Duration(d) => self.duration_ms = Some((d * 1000.0) as u64),
            EngineEvent::Position(p) => self.on_position((p * 1000.0) as u64),
            EngineEvent::EndFile(r) => match r {
                EndReason::Eof => self.on_eof(),
                EndReason::Error => self.on_error(),
                EndReason::Stop | EndReason::Quit | EndReason::Redirect => {}
            },
        }
    }

    fn on_position(&mut self, ms: u64) {
        if !self.loaded {
            return;
        }
        let Some(c) = self.cur.as_ref() else { return };
        self.position_ms = ms;
        let (entry, gen, prefetched) = (c.entry, c.gen, c.prefetched);
        let client: Option<PlayerClient> = c.descriptor.as_ref().map(|d| d.client);
        let is_playing = self.status() == Status::Playing;
        let now_mono = self.mono_epoch.elapsed().as_millis() as u64;
        let acct = self.session().account;
        self.recorder.on_position_tick(
            &self.deps.db,
            acct,
            entry,
            ms,
            self.duration_ms,
            is_playing,
            now_secs(),
            now_mono,
        );
        // Verified progress >= 5 s resets 403 counters / the recovery episode (8.6).
        self.recovery.note_position(entry, gen, ms, client);
        if ms > 1000 {
            self.missing = 0;
        }
        if is_playing {
            self.note_book(ms);
        }
        self.persist(PersistEvent::PositionTick);
        // The next song's link, as soon as this one plays, so Next is immediate. Handing it to libmpv still waits for the end.
        // Again when something else has come to stand next.
        let next = (entry, self.queue.peek_next());
        if ms >= 1500 && self.warmed != Some(next) {
            self.warmed = Some(next);
            self.warm_next();
        }
        if !prefetched && should_preresolve(ms, self.duration_ms) {
            self.start_prefetch();
        }
    }

    /// Verified natural EOF (libmpv end-file reason EOF, never inferred from position).
    fn on_eof(&mut self) {
        let Some(cur) = self.cur.take() else { return };
        self.recorder.finish(&self.deps.db, EndKind::Completed, now_secs());
        if let Some(rec) = cur.recording {
            self.finalize_recording(rec);
        }
        self.deps.cache.protect(None);
        // The queue is authoritative: ask it what plays next, then reconcile libmpv's playlist.
        match self.queue.on_track_ended() {
            Advance::Play(id) => match self.appended.take() {
                Some(a) if a.entry == id => {
                    let gen = self.queue.generation_handle().current();
                    if let Some(p) = &a.local {
                        self.deps.cache.protect(Some(p.clone()));
                    }
                    self.cur = Some(Cur { entry: id, gen, descriptor: a.descriptor, local: a.local, recording: a.recording, song: a.song, prefetched: false });
                    self.reset_live();
                    self.position_ms = 0;
                    self.paused = false;
                    self.recovery.reset_episode();
                    self.recovery.set_playing(true);
                    self.stage = None;
                    if let Some(t) = self.queue.entry(id).map(|e| e.track.clone()) {
                        self.after_start(&t);
                    }
                }
                other => {
                    self.appended = other;
                    self.start_entry(id, 0, false);
                }
            },
            a => {
                self.discard_appended();
                self.reset_live();
                self.stage = Some(if matches!(a, Advance::Ended) { Status::Ended } else { Status::Idle });
                self.similar_waiting = self.similar_pending;
                self.persist(PersistEvent::TrackTransition);
            }
        }
    }

    // ---- N+1 pre-resolution (8.2) ------------------------------------------------------

    fn warm_next(&self) {
        let Some(track) = self.queue.peek_next().and_then(|n| self.queue.entry(n)).map(|e| e.track.id.clone()) else { return };
        self.prepare(track);
    }

    fn prepare(&self, track: String) {
        if is_local(&track) || is_book(&track) {
            return;
        }
        let session = self.session();
        // Signed out, one link can take many requests that change the visitor id under a request already running.
        if !session.authenticated {
            return;
        }
        if self.deps.cache.enabled() && self.deps.cache.lookup_track(session.account, &track).is_some() {
            return; // plays from disk
        }
        let (ready, preset) = (self.deps.ready.clone(), self.deps.preset);
        tokio::spawn(async move { ready.prepare(&track, session, preset).await });
    }

    fn start_prefetch(&mut self) {
        let Some(c) = self.cur.as_mut() else { return };
        c.prefetched = true;
        let cur_entry = c.entry;
        let Some(next) = self.queue.peek_next() else { return };
        if next == cur_entry || self.appended.is_some() {
            return; // Repeat One replays through the normal path (a cache hit by then)
        }
        let Some(track) = self.queue.entry(next).map(|e| e.track.clone()) else { return };
        if is_book(&track.id) {
            return; // the next file is fetched when its turn comes
        }
        if is_local(&track.id) {
            if let Some(p) = self.deps.local.path(&track.id).filter(|p| p.is_file()) {
                if self.eng().append(&p.to_string_lossy(), None).is_ok() {
                    self.appended = Some(Appended { entry: next, descriptor: None, local: Some(p), recording: None, song: None });
                }
            }
            return;
        }
        let session = self.session();
        if self.deps.cache.enabled() {
            if let Some(hit) = self.deps.cache.lookup_track(session.account, &track.id) {
                if self.eng().append(&hit.path.to_string_lossy(), None).is_ok() {
                    self.appended = Some(Appended { entry: next, descriptor: None, local: Some(hit.path), recording: None, song: None });
                }
                return;
            }
        }
        let key = PrefetchKey { entry: next, track_id: track.id.clone(), preset: self.deps.preset, session };
        let Some(ticket) = self.prefetch.claim(&key) else { return };
        let (ready, tx) = (self.deps.ready.clone(), self.int_tx.clone());
        let preset = self.deps.preset;
        tokio::spawn(async move {
            let res = ready.get(&track.id, session, preset).await.ok();
            let _ = tx.send(Internal::Prefetched { ticket, key, res });
        });
    }

    // ---- failures & recovery (8.3-8.5) --------------------------------------------------

    fn on_error(&mut self) {
        let Some(c) = self.cur.as_ref() else { return };
        if self.queue.entry(c.entry).is_some_and(|e| is_book(&e.track.id)) {
            return self.book_failed();
        }
        // The user's own file: never removed, only passed over.
        if self.queue.entry(c.entry).is_some_and(|e| is_local(&self.source_id(c.entry, &e.track.id))) {
            let gen = c.gen;
            return self.no_file(gen);
        }
        if let Some(p) = c.local.clone() {
            // Unreadable cache file: invalidate it and resolve a fresh authorized stream (11.5.4).
            self.deps.cache.remove(&p);
            let (entry, pos, paused) = (c.entry, self.position_ms, self.paused);
            self.cur = None;
            self.start_entry(entry, pos, paused);
            return;
        }
        let expired = c
            .descriptor
            .as_ref()
            .filter(|d| d.freshness(self.clock.as_ref()) == Freshness::Stale)
            .map(|_| FailureKind::ExpiredUrl);
        // libmpv's log tells a dropped connection from a real 403; a network drop must not
        // count towards client cooldown (8.5, 8.6).
        // Only a recent line counts: an old one (or one about a prefetched next file) must not decide.
        let refused = c.song.as_ref().and_then(|s| s.failure());
        let issue = self.stream_issue.take().filter(|(_, at)| at.elapsed() < ISSUE_MAX_AGE).map(|(i, _)| i);
        let hint = match issue {
            _ if refused.is_some() => refused,
            Some(StreamIssue::Network) => Some(FailureKind::Network),
            Some(StreamIssue::Http403) => Some(FailureKind::Http403),
            None => expired,
        };
        self.begin_recovery(hint);
    }

    /// `kind`: known classification. With no evidence of a 403 (libmpv's end-file only says "error")
    /// the failure is treated as an expired/unusable URL: re-resolve, but never count it against
    /// client health. Connectivity is also distinguished inside recovery by the resolve failing.
    fn begin_recovery(&mut self, kind: Option<FailureKind>) {
        self.invalidate_recording();
        self.discard_appended();
        let Some(c) = self.cur.as_ref() else { return };
        let (entry, gen) = (c.entry, c.gen);
        let Some(track) = self.queue.entry(entry).map(|e| e.track.clone()) else { return };
        let source = self.source_id(entry, &track.id);
        self.deps.ready.forget(&source);
        let report = FailureReport {
            entry,
            track_id: source,
            generation: gen,
            position_ms: self.position_ms,
            kind: kind.unwrap_or(FailureKind::ExpiredUrl),
            failed_client: c.descriptor.as_ref().map(|d| d.client),
            itag: c.descriptor.as_ref().map(|d| d.itag),
            session: self.session(),
            preset: self.deps.preset,
            support: CodecSupport::default(),
        };
        self.last_failure = Some(report.clone());
        self.stage = Some(Status::Recovering);
        let (rec, tx) = (self.recovery.clone(), self.int_tx.clone());
        tokio::spawn(async move {
            let outcome = rec.recover(report).await;
            let _ = tx.send(Internal::Recovered { gen, entry, outcome });
        });
    }

    fn on_internal(&mut self, i: Internal) {
        match i {
            Internal::Similar { ask, found } => {
                if ask == self.similar_ask {
                    self.similar_pending = false;
                    self.add_similar(found.unwrap_or_default());
                }
            }
            Internal::Book(e) => self.on_book(e),
            Internal::NoFile { gen } => {
                if self.cur.as_ref().is_none_or(|c| c.gen != gen) {
                    return;
                }
                self.missing += 1;
                let why = "this file is missing or cannot be played".to_string();
                match self.queue.on_track_ended() {
                    Advance::Play(id) if self.missing <= self.queue.len() => {
                        self.start_entry(id, 0, false);
                        self.error = Some(format!("skipped: {why}"));
                    }
                    _ => self.fail_hard(why),
                }
            }
            Internal::Resolved { gen, entry, start_ms, paused, res } => {
                if !self.cur.as_ref().is_some_and(|c| c.gen == gen && c.entry == entry) {
                    return; // stale: the user moved on
                }
                match res {
                    Ok(src) => self.begin_playback(src, start_ms, paused, true),
                    Err(e) => self.begin_recovery(Some(e.kind)),
                }
            }
            Internal::Prefetched { ticket, key, res } => {
                let expected = self.queue.peek_next().and_then(|n| {
                    self.queue.entry(n).map(|e| PrefetchKey { entry: n, track_id: e.track.id.clone(), preset: self.deps.preset, session: key.session })
                });
                if !self.prefetch.complete(ticket, expected.as_ref(), res) {
                    return;
                }
                if self.appended.is_some() || self.cur.is_none() {
                    return;
                }
                let Some(src) = self.prefetch.take(&key, self.clock.as_ref()) else { return };
                let Some(url) = src.url().map(str::to_string) else { return };
                let d = src.descriptor().clone();
                let song = self.deps.ready.feeds().song(&url, d.content_length);
                let mut rec = None;
                if song.is_none() && self.deps.cache.enabled() {
                    let k = cache_key(key.session.account, &d.cache_key);
                    let ext = ext_for(&d);
                    rec = Some(Recording { partial: self.deps.cache.new_partial(&k, ext), key: k, ext, content_length: d.content_length });
                }
                let rec_path = rec.as_ref().map(|r| r.partial.clone());
                let source = match &song {
                    Some(s) => {
                        s.play(self.keep_copy(key.session.account, &d));
                        s.uri()
                    }
                    None => url,
                };
                if self.eng().append(&source, rec_path.as_deref()).is_ok() {
                    self.appended = Some(Appended { entry: key.entry, descriptor: Some(d), local: None, recording: rec, song: song });
                } else if let Some(r) = rec {
                    self.drop_partial(&r.partial);
                }
            }
            Internal::Recovered { gen, entry, outcome } => {
                if !self.cur.as_ref().is_some_and(|c| c.gen == gen && c.entry == entry) {
                    return;
                }
                match outcome {
                    RecoveryOutcome::Reload { source, seek_ms, resume, attempt: _ } => {
                        let pos = self.position_ms;
                        self.reset_live();
                        self.position_ms = pos;
                        self.paused = !resume;
                        // Source replacement: never records (11.5.3).
                        self.begin_playback(source, seek_ms, !resume, false);
                    }
                    RecoveryOutcome::Stale | RecoveryOutcome::Ignored => {}
                    RecoveryOutcome::WaitForConnectivity => self.wait_for_network(gen),
                    RecoveryOutcome::NotRecoverable { kind, after } | RecoveryOutcome::Exhausted { last: kind, after } => match after {
                        AfterFailure::Advance => {
                            // A track that cannot play must be visible as a failure when nothing follows it; ending silently
                            // looked like "nothing happened". With a next entry the queue moves on as before.
                            match self.queue.on_track_ended() {
                                Advance::Ended => self.fail_hard(failure_text(kind)),
                                a => {
                                    self.error = Some(format!("skipped after failure: {}", failure_text(kind)));
                                    self.after_advance(a);
                                }
                            }
                        }
                        AfterFailure::Stop => self.fail_hard(failure_text(kind)),
                        AfterFailure::WaitForConnectivity => self.wait_for_network(gen),
                    },
                }
            }
            Internal::Retry { gen } => {
                if !self.cur.as_ref().is_some_and(|c| c.gen == gen) {
                    return;
                }
                if let Some(rep) = self.last_failure.clone() {
                    let (rec, tx, entry) = (self.recovery.clone(), self.int_tx.clone(), rep.entry);
                    tokio::spawn(async move {
                        let outcome = rec.recover(rep).await;
                        let _ = tx.send(Internal::Recovered { gen, entry, outcome });
                    });
                }
            }
        }
    }

    /// Outage: wait without spending recovery budget, then retry (8.5).
    fn wait_for_network(&mut self, gen: u64) {
        self.stage = Some(Status::Recovering);
        self.error = Some("waiting for network".into());
        let tx = self.int_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let _ = tx.send(Internal::Retry { gen });
        });
    }

    fn shutdown(&mut self) {
        self.recorder.finish(&self.deps.db, EndKind::Shutdown, now_secs());
        self.invalidate_recording();
        self.discard_appended();
        self.queue.set_position_ms(self.position_ms);
        let _ = save_session(&self.deps.db, &self.queue);
        if let Some(e) = self.engine.take() {
            e.shutdown();
        }
        // Abandoned partial recordings never survive an exit (11.5.3); libmpv is gone, files are free.
        for p in std::fs::read_dir(self.deps.cache.dir()).into_iter().flatten().flatten() {
            if p.file_name().to_string_lossy().contains(".partial.") {
                let _ = std::fs::remove_file(p.path());
            }
        }
    }
}

#[cfg(test)]
mod failure_text_tests {
    use super::*;

    #[test]
    fn every_failure_kind_has_a_plain_message_without_secrets() {
        use FailureKind::*;
        for k in [ExpiredUrl, Http403, SessionInvalid, TokenProvisioning, Network, Timeout, UnsupportedFormat, Unavailable, AccessRestricted, DecoderFailure, InvalidCachedContent, UserCancelled, ClientRejected, NoClientAvailable] {
            let t = failure_text(k);
            assert!(!t.is_empty() && !t.contains("http") && !t.contains("googlevideo"), "{k:?}: {t}");
        }
        assert!(failure_text(Http403).contains("provider refused"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, title: &str) -> TrackMeta {
        TrackMeta { id: id.into(), title: title.into(), duration_s: None, artist_name: "Styx".into(), artist_id: None, album_id: None, album_title: None, cover_url: None }
    }

    #[test]
    fn similar_songs_repeat_nothing_that_is_queued() {
        let queue = [QueueEntry { id: 1, track: t("a", "Babe") }, QueueEntry { id: 2, track: t("b", "Renegade") }];
        let found = vec![t("a", "Babe"), t("c", "Babe (2011 Remaster)"), t("d", "Lorelei"), t("e", "Lorelei"), t("f", "Babe (Live)")];
        assert_eq!(new_ones(&queue, found).iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["d", "f"]);
        assert_eq!(new_ones(&[], (0..60).map(|i| t(&i.to_string(), &format!("S{i}"))).collect()).len(), SIMILAR_BATCH);
    }
}
