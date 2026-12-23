//! Persistent libmpv audio engine (spec 18). One `Mpv` handle for the whole process.
//! All state reported to the controller derives from real mpv events and observed properties.

use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// Why a file ended (mpv_end_file_reason).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
}

/// What libmpv's own warning/error log says about a failing stream. libmpv's end-file event only
/// reports "error", so the log is the only way to tell a dropped connection from an HTTP 403
/// (a connectivity problem must never count against client health, spec 8.5/8.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamIssue {
    Http403,
    Network,
}

/// Classify one libmpv/ffmpeg log line. Pure: unit-tested without libmpv.
pub fn classify_log(prefix: &str, text: &str) -> Option<StreamIssue> {
    // Only the network/demux layers speak about the stream; audio-output or decoder warnings that
    // happen to contain "timeout" must not be mistaken for a connectivity failure.
    if !["ffmpeg", "stream", "demux", "curl"].iter().any(|p| prefix.starts_with(p)) {
        return None;
    }
    let t = text.to_ascii_lowercase();
    if t.contains("http error 403") || t.contains("server returned 403") || t.contains("403 forbidden") {
        return Some(StreamIssue::Http403);
    }
    const NET: &[&str] = &[
        "timed out",
        "connection refused",
        "connection reset",
        "connection aborted",
        "network is unreachable",
        "network is down",
        "no route to host",
        "host is down",
        "could not resolve",
        "couldn't resolve",
        "could not connect",
        "timeout was reached",
        "send failure",
        "recv failure",
        "failed to resolve",
        "name or service not known",
        "getaddrinfo",
        "server returned 5",
        "http error 5",
    ];
    NET.iter().any(|p| t.contains(p)).then_some(StreamIssue::Network)
}

#[derive(Debug, Clone, PartialEq)]
pub enum EngineEvent {
    StreamIssue(StreamIssue),
    StartFile,
    FileLoaded,
    EndFile(EndReason),
    /// Seconds. Coalesced to at most one per `POS_INTERVAL`.
    Position(f64),
    Duration(f64),
    Pause(bool),
    CoreIdle(bool),
    PausedForCache(bool),
    Seeking(bool),
    PlaybackRestart,
}

extern "C" {
    fn mpv_request_log_messages(ctx: *mut std::ffi::c_void, min_level: *const std::ffi::c_char) -> std::ffi::c_int;
    fn mpv_stream_cb_add_ro(ctx: *mut std::ffi::c_void, protocol: *const std::ffi::c_char, user: *mut std::ffi::c_void, open: crate::feed::OpenFn) -> std::ffi::c_int;
}

const POS_INTERVAL: Duration = Duration::from_millis(250);

pub struct Engine {
    mpv: Arc<Mpv>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// Snapshot of the video pipeline for diagnostics and the quality UI (never contains URLs).
#[derive(Debug, Clone, Default)]
pub struct VideoInfo {
    pub configured: bool,
    pub rendered: bool,
    pub output_height: i64,
    pub external_tracks: usize,
    pub buffering: bool,
    pub hwdec: String,
    pub codec: String,
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    pub drops: i64,
    pub vo: String,
    pub sync: f64,
    /// Timeline estimate only. It advances even before the first frame.
    pub frame: i64,
    pub time_pos: f64,
    pub audio_pts: f64,
    pub audio_delay: f64,
}

#[derive(Debug)]
pub struct EngineError(pub String);
impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for EngineError {}
fn e<T: std::fmt::Debug>(x: T) -> EngineError {
    EngineError(format!("{x:?}"))
}
type R<T> = Result<T, EngineError>;

/// `key=%len%value` is mpv's escaped option-list syntax: safe for paths and commas.
fn opt(k: &str, v: &str) -> String {
    format!("{k}=%{}%{v}", v.len())
}

/// Measure the lit area of every key frame of `source` and print it to `file`. Its own instance, no sound, no window. Returns the size
/// of a frame, or `None` when it did not finish in time.
pub(crate) fn measure_frames(source: &str, file: &Path, limit: Duration) -> Option<(i64, i64)> {
    // The path becomes part of a filter description.
    let path = file.to_string_lossy().replace('\\', "/").replace(':', "\\:");
    if path.contains(['\'', '[', ']']) {
        return None;
    }
    let filter = format!("lavfi=[cropdetect=limit=22:round=2:skip=0:reset=1,metadata=mode=print:file='{path}']");
    let m = Mpv::with_initializer(|i| {
        for (k, v) in [("vo", "null"), ("aid", "no"), ("ao", "null"), ("config", "no"), ("ytdl", "no"), ("load-scripts", "no"), ("terminal", "no"), ("idle", "yes"), ("hwdec", "no"),
            ("untimed", "yes"), ("framedrop", "no"), ("vd-lavc-skipframe", "nonkey"), ("vf", filter.as_str())] {
            i.set_property(k, v)?;
        }
        Ok(())
    })
    .ok()?;
    if unsafe { mpv_stream_cb_add_ro(m.ctx.as_ptr() as *mut std::ffi::c_void, c"song".as_ptr(), std::ptr::null_mut(), crate::feed::open) } < 0 {
        return None;
    }
    m.command("loadfile", &[source, "replace"]).ok()?;
    let t = Instant::now();
    let (mut began, mut size) = (false, None);
    while t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(10));
        if let (Ok(w), Ok(h)) = (m.get_property::<i64>("video-params/w"), m.get_property::<i64>("video-params/h")) {
            size = Some((w, h)).filter(|s| s.0 > 0 && s.1 > 0).or(size);
        }
        let idle = m.get_property::<bool>("idle-active").unwrap_or(false);
        began |= !idle;
        if idle && (began || t.elapsed() > Duration::from_secs(2)) {
            return size;
        }
    }
    None
}

/// Write what `filter` makes of the pictures of `source` as numbered PNG files into `dir`. Its own instance, no sound, no window.
pub(crate) fn write_pictures(source: &str, filter: &str, dir: &Path, limit: Duration) -> bool {
    let out = dir.to_string_lossy().to_string();
    let made = Mpv::with_initializer(|i| {
        for (k, v) in [("vo", "image"), ("vo-image-format", "png"), ("vo-image-png-compression", "4"), ("vo-image-outdir", out.as_str()), ("aid", "no"), ("ao", "null"), ("config", "no"),
            ("ytdl", "no"), ("load-scripts", "no"), ("terminal", "no"), ("idle", "yes"), ("hwdec", "no"), ("untimed", "yes"), ("framedrop", "no"), ("vd-lavc-threads", "2"),
            ("vd-lavc-skiploopfilter", "all"), ("vf", filter)] {
            i.set_property(k, v)?;
        }
        Ok(())
    });
    let Ok(m) = made else { return false };
    if unsafe { mpv_stream_cb_add_ro(m.ctx.as_ptr() as *mut std::ffi::c_void, c"song".as_ptr(), std::ptr::null_mut(), crate::feed::open) } < 0 {
        return false;
    }
    if m.command("loadfile", &[source, "replace"]).is_err() {
        return false;
    }
    let t = Instant::now();
    let mut began = false;
    while t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(15));
        let idle = m.get_property::<bool>("idle-active").unwrap_or(false);
        began |= !idle;
        if idle && (began || t.elapsed() > Duration::from_secs(2)) {
            return began;
        }
    }
    false
}

/// Decode `source` to raw mono 8 kHz samples in `file`, on a silent instance of its own. False when it did not finish in time.
pub(crate) fn decode_to(source: &str, file: &str, limit: Duration) -> bool {
    let made = Mpv::with_initializer(|i| {
        for (k, v) in [("vo", "null"), ("vid", "no"), ("audio-display", "no"), ("config", "no"), ("ytdl", "no"), ("load-scripts", "no"), ("terminal", "no"), ("idle", "once"),
            ("ao", "pcm"), ("ao-pcm-waveheader", "no"), ("ao-pcm-file", file), ("audio-samplerate", "8000"), ("audio-channels", "mono"), ("audio-format", "s16")] {
            i.set_property(k, v)?;
        }
        Ok(())
    });
    let Ok(m) = made else { return false };
    if unsafe { mpv_stream_cb_add_ro(m.ctx.as_ptr() as *mut std::ffi::c_void, c"song".as_ptr(), std::ptr::null_mut(), crate::feed::open) } < 0 {
        return false;
    }
    if m.command("loadfile", &[source, "replace"]).is_err() {
        return false;
    }
    let t = Instant::now();
    let mut began = false;
    while t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(15));
        let idle = m.get_property::<bool>("idle-active").unwrap_or(false);
        began |= !idle;
        if idle && (began || t.elapsed() > Duration::from_secs(2)) {
            return began;
        }
    }
    false
}

impl Engine {
    pub fn new(tx: UnboundedSender<EngineEvent>) -> R<Self> {
        let mpv = Mpv::with_initializer(|init| {
            // Audio only, bounded demuxer memory (spec 18.1). Option syntax verified against the
            // pinned libmpv build by the engine integration test.
            init.set_property("vo", "null")?;
            init.set_property("vid", "no")?;
            init.set_property("audio-display", "no")?;
            init.set_property("demuxer-max-bytes", "16MiB")?;
            init.set_property("demuxer-max-back-bytes", "8MiB")?;
            init.set_property("gapless-audio", "yes")?;
            init.set_property("prefetch-playlist", "yes")?;
            init.set_property("idle", "yes")?;
            init.set_property("keep-open", "no")?;
            init.set_property("ytdl", "no")?;
            init.set_property("load-scripts", "no")?;
            init.set_property("load-unsafe-playlists", "no")?;
            init.set_property("osc", "no")?;
            init.set_property("input-default-bindings", "no")?;
            init.set_property("input-vo-keyboard", "no")?;
            init.set_property("terminal", "no")?;
            init.set_property("config", "no")?;
            init.set_property("audio-client-name", "Marlow")?;
            init.set_property("msg-level", "all=warn")?;
            Ok(())
        })
        .map_err(e)?;
        let mpv = Arc::new(mpv);
        mpv.observe_property("time-pos", Format::Double, 1).map_err(e)?;
        mpv.observe_property("duration", Format::Double, 2).map_err(e)?;
        mpv.observe_property("pause", Format::Flag, 3).map_err(e)?;
        mpv.observe_property("core-idle", Format::Flag, 4).map_err(e)?;
        mpv.observe_property("paused-for-cache", Format::Flag, 5).map_err(e)?;
        mpv.observe_property("seeking", Format::Flag, 6).map_err(e)?;
        // Warnings and errors only (spec 18.3): classified into `EngineEvent::StreamIssue`, never stored.
        // `request_log_messages` is not an input command, so call the client API directly
        // (libmpv2 wraps events but not this function).
        let rc = unsafe { mpv_request_log_messages(mpv.ctx.as_ptr() as *mut std::ffi::c_void, c"warn".as_ptr()) };
        if rc < 0 {
            return Err(EngineError(format!("mpv_request_log_messages failed: {rc}")));
        }
        // Songs fetched by the app itself (see `feed`). libmpv2 does not wrap this function either.
        let rc = unsafe { mpv_stream_cb_add_ro(mpv.ctx.as_ptr() as *mut std::ffi::c_void, c"song".as_ptr(), std::ptr::null_mut(), crate::feed::open) };
        if rc < 0 {
            return Err(EngineError(format!("mpv_stream_cb_add_ro failed: {rc}")));
        }

        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let mpv = mpv.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("mpv-events".into())
                .spawn(move || event_loop(mpv, stop, tx))
                .map_err(e)?
        };
        Ok(Self { mpv, stop, thread: Some(thread) })
    }

    /// Replace the current file. `record` enables native `stream-record` for this file only.
    pub fn load(&self, source: &str, start_ms: u64, record: Option<&Path>, paused: bool) -> R<()> {
        self.mpv.set_property("stream-record", "").map_err(e)?;
        let mut opts = vec![opt("pause", if paused { "yes" } else { "no" })];
        if start_ms > 0 {
            opts.push(opt("start", &format!("{:.3}", start_ms as f64 / 1000.0)));
        }
        if let Some(p) = record {
            opts.push(opt("stream-record", &p.to_string_lossy()));
        }
        self.mpv.command("loadfile", &[source, "replace", "-1", &opts.join(",")]).map_err(e)
    }

    /// From a server that wants a header with every request. The option belongs to this file only.
    pub fn load_with(&self, url: &str, start_ms: u64, authorization: &str, paused: bool) -> R<()> {
        self.mpv.set_property("stream-record", "").map_err(e)?;
        let mut opts = vec![opt("pause", if paused { "yes" } else { "no" }), opt("http-header-fields", &format!("Authorization: {authorization}"))];
        if start_ms > 0 {
            opts.push(opt("start", &format!("{:.3}", start_ms as f64 / 1000.0)));
        }
        self.mpv.command("loadfile", &[url, "replace", "-1", &opts.join(",")]).map_err(e)
    }
    pub fn set_speed(&self, x: f64) -> R<()> {
        self.mpv.set_property("speed", x).map_err(e)
    }

    /// Queue `source` behind the current file for gapless advance (explicitly synchronised with
    /// the shared queue by the controller).
    pub fn append(&self, source: &str, record: Option<&Path>) -> R<()> {
        let mut opts = Vec::new();
        if let Some(p) = record {
            opts.push(opt("stream-record", &p.to_string_lossy()));
        }
        self.mpv.command("loadfile", &[source, "append", "-1", &opts.join(",")]).map_err(e)
    }

    /// Drop every playlist entry after the current one.
    pub fn clear_pending(&self) {
        let _ = self.mpv.command("playlist-clear", &[]);
    }

    pub fn stop(&self) -> R<()> {
        let _ = self.mpv.set_property("stream-record", "");
        self.mpv.command("stop", &[]).map_err(e)
    }

    pub fn set_pause(&self, p: bool) -> R<()> {
        self.mpv.set_property("pause", p).map_err(e)
    }

    pub fn seek_ms(&self, ms: u64) -> R<()> {
        self.mpv.command("seek", &[&format!("{:.3}", ms as f64 / 1000.0), "absolute"]).map_err(e)
    }

    pub fn set_volume(&self, v: u8) -> R<()> {
        self.mpv.set_property("volume", v.min(100) as f64).map_err(e)
    }

    /// Disable native recording for the current file (spec 11.5.3 step 1).
    pub fn stop_recording(&self) -> R<()> {
        self.mpv.set_property("stream-record", "").map_err(e)
    }

    /// Apply the whole audio-effects profile. Labelled filters only (`@pitch @eq @norm`): every label is
    /// removed first, then the wanted ones are added, so turning an effect off leaves no filter behind. A filter this libmpv build cannot create is reported and skipped, never added
    /// (an unusable `af` chain would silence playback).
    pub fn apply_fx(&self, fx: &crate::audio_fx::AudioFx) -> crate::audio_fx::FxReport {
        use crate::audio_fx::{chain, FxReport, LABELS};
        let caps = fx_caps();
        let mut rep = FxReport { eq: true, normalize: true, pitch: true, problems: Vec::new() };
        let mut wanted = fx.clone();
        if wanted.eq_active() && !caps.eq {
            rep.eq = false;
            rep.problems.push("Equalizer is not available in this libmpv build.".into());
            wanted.eq_enabled = false;
        }
        if wanted.normalize && !caps.norm {
            rep.normalize = false;
            rep.problems.push("Volume normalisation is not available in this libmpv build.".into());
            wanted.normalize = false;
        }
        if wanted.pitch != 0 && !caps.pitch {
            rep.pitch = false;
            rep.problems.push("Pitch shifting needs librubberband, which this libmpv build does not include.".into());
            wanted.pitch = 0;
        }
        for l in LABELS {
            let _ = self.mpv.command("af", &["remove", l]); // absent label is an error; fine
        }
        for f in chain(&wanted) {
            if self.mpv.command("af", &["add", &f]).is_err() {
                rep.problems.push(format!("Could not apply {}", f.split(':').next().unwrap_or("filter")));
            }
        }
        let _ = self.mpv.set_property("audio-pitch-correction", true);
        if self.mpv.set_property("speed", wanted.speed).is_err() {
            rep.problems.push("Could not set playback speed.".into());
        }
        let _ = self.mpv.set_property("gapless-audio", if wanted.gapless { "yes" } else { "no" });
        rep
    }

    /// Output devices as mpv sees them (`auto` first). Reads `audio-device-list` (JSON when read as a string).
    pub fn audio_devices(&self) -> Vec<crate::audio_fx::AudioDevice> {
        crate::audio_fx::parse_devices(&self.property_string("audio-device-list").unwrap_or_default())
    }

    /// Switch output device live. A device that is gone or refuses falls back to `auto`; returns the device in use.
    pub fn set_audio_device(&self, wanted: &str) -> String {
        let list = self.audio_devices();
        let dev = crate::audio_fx::resolve_device(wanted, &list).to_string();
        if self.mpv.set_property("audio-device", dev.as_str()).is_ok() {
            return dev;
        }
        let _ = self.mpv.set_property("audio-device", "auto");
        "auto".into()
    }

    pub fn property_string(&self, name: &str) -> Option<String> {
        self.mpv.get_property::<String>(name).ok()
    }

    pub fn playlist_count(&self) -> i64 {
        self.mpv.get_property::<i64>("playlist-count").unwrap_or(0)
    }

    pub fn playlist_pos(&self) -> i64 {
        self.mpv.get_property::<i64>("playlist-pos").unwrap_or(-1)
    }

    // ---- Music video (v0.3.0 Phase 3 prototype). Nothing here runs unless a video surface asks: audio-only playback keeps
    // vo=null / vid=no and no video decoder, GPU context or window exists. ----

    /// Bind the child before selecting an output so mpv cannot create its own top-level window.
    fn bind_video(&self, wid: i64) -> R<()> {
        // Writing `vo` again rebuilds the output even when the value is the same, which drops a running preview's picture.
        if self.mpv.get_property::<i64>("wid").ok() == Some(wid) && self.mpv.get_property::<bool>("vo-configured").unwrap_or(false) {
            return Ok(());
        }
        self.mpv.set_property("wid", wid).map_err(e)?;
        self.mpv.set_property("hwdec", "auto-safe").map_err(e)?;
        self.mpv.set_property("vo", "gpu-next,gpu").map_err(e)?;
        // Selftest experiments only: MUSIC_MPV_VIDEO_OPTS="key=value;key=value" applied after the defaults, before the track opens.
        #[cfg(feature = "selftest")]
        if let Ok(o) = std::env::var("MUSIC_MPV_VIDEO_OPTS") {
            for kv in o.split(';').filter(|x| !x.is_empty()) {
                if let Some((k, v)) = kv.split_once('=') {
                    let _ = self.mpv.set_property(k, v.to_string());
                }
            }
        }
        Ok(())
    }

    /// Some authorized audio sources already contain a low-resolution video of this exact recording.
    /// Use it on demand while the external rendition starts. Never show cover art or another version.
    pub fn video_preview(&self, wid: i64, ceiling: u32) -> bool {
        self.embedded_picture(ceiling).is_some_and(|(id, _)| self.bind_video(wid).is_ok() && self.mpv.set_property("vid", id).is_ok())
    }

    /// The audio file's own moving picture (id, height), if it has one no taller than `ceiling`. Cover art does not count.
    fn embedded_picture(&self, ceiling: u32) -> Option<(i64, i64)> {
        let count = self.mpv.get_property::<i64>("track-list/count").unwrap_or(0);
        (0..count).find_map(|n| {
            let key = format!("track-list/{n}");
            let get = |field: &str| self.mpv.get_property::<i64>(&format!("{key}/{field}")).unwrap_or(0);
            let flag = |field: &str| self.mpv.get_property::<bool>(&format!("{key}/{field}")).unwrap_or(true);
            let video = self.mpv.get_property::<String>(&format!("{key}/type")).ok().as_deref() == Some("video");
            (video && !flag("external") && !flag("albumart") && (1..=i64::from(ceiling.min(720))).contains(&get("demux-h")) && get("id") > 0)
                .then(|| (get("id"), get("demux-h")))
        })
    }

    pub fn video_start(&self, wid: i64, url: &str) -> R<()> {
        self.bind_video(wid)?;
        self.attach_picture(url)
    }

    fn attach_picture(&self, url: &str) -> R<()> {
        // Let mpv finish opening the external demuxer before enabling the new
        // track. Selection can then use the current song clock, not the time
        // at which the network request began.
        let before = self.external_video_ids();
        // YouTube slows one open-ended request down to about playback speed, which made a new quality take up to 12 s to appear.
        // Asking for the picture in pieces avoids that. The option is read when a file opens, so audio streams never see it.
        let _ = self.mpv.set_property("curl-max-request-size", 2 * 1024 * 1024i64);
        let added = self.mpv.command("video-add", &[url, "auto"]).map_err(e);
        let _ = self.mpv.set_property("curl-max-request-size", 0i64);
        added?;
        let new_id = self.external_video_ids().into_iter().find(|id| !before.contains(id))
            .ok_or_else(|| EngineError("no external video track".into()))?;
        self.mpv.set_property("vid", new_id).map_err(e)
    }

    /// Replace the picture with another stream (quality change) without touching audio. The old track stays loaded, and its last
    /// frame stays up, until `video_align` finishes the change.
    pub fn video_swap(&self, url: &str) -> R<()> {
        self.attach_picture(url)
    }

    /// Selftest diagnostics: one line of buffering and decode state while a picture is opening.
    #[cfg(feature = "selftest")]
    pub fn video_diag(&self) -> String {
        let b = |n: &str| self.mpv.get_property::<bool>(n).map(|v| v.to_string()).unwrap_or("-".into());
        let f = |n: &str| self.mpv.get_property::<f64>(n).map(|v| format!("{v:.2}")).unwrap_or("-".into());
        let i = |n: &str| self.mpv.get_property::<i64>(n).map(|v| v.to_string()).unwrap_or("-".into());
        format!("pfc={} cachebuf={} dcache={} vo={} w={} frame={} t={} vtracks={} seeking={}", b("paused-for-cache"), i("cache-buffering-state"), f("demuxer-cache-duration"), b("vo-configured"), i("video-params/w"), i("estimated-frame-number"), f("time-pos"), i("track-list/count"), b("seeking"))
    }

    /// Verification only: the frame the video output last drew (rendered by the VO, so it works on hardware-decoded frames).
    pub fn video_screenshot(&self, path: &str) {
        let _ = self.mpv.command("screenshot-to-file", &[path, "video"]);
    }

    /// Explicit IDs are required after deselecting vid. Never remove the audio file's embedded video.
    fn external_video_ids(&self) -> Vec<i64> {
        let count = self.mpv.get_property::<i64>("track-list/count").unwrap_or(0);
        (0..count).filter_map(|n| {
            let key = format!("track-list/{n}");
            if self.mpv.get_property::<bool>(&format!("{key}/external")).ok()? &&
               self.mpv.get_property::<String>(&format!("{key}/type")).ok()? == "video" {
                self.mpv.get_property::<i64>(&format!("{key}/id")).ok()
            } else { None }
        }).collect()
    }

    /// Move a newly selected external picture to the song's position, then drop the picture it replaces.
    ///
    /// mpv does not seek a freshly opened external file when it is selected: it reads from the beginning and decodes everything up
    /// to the audio clock, so the delay and the download grow with the position in the song. Once the file has delivered a packet,
    /// selecting it again does seek, to the keyframe before the clock. Audio is never flushed. With a picture up, the way out and
    /// back goes through that picture's track, because `vid=no` would tear down the output and blank the window.
    pub fn video_align(&self) -> R<()> {
        let id = self.mpv.get_property::<i64>("current-tracks/video/id").map_err(e)?;
        let external = self.external_video_ids();
        if !external.contains(&id) { return Err(EngineError("no external video".into())); }
        let up = self.mpv.get_property::<bool>("vo-configured").unwrap_or(false);
        let previous = external.iter().copied().find(|&x| x != id).or_else(|| self.embedded_picture(720).map(|(id, _)| id));
        match previous.filter(|_| up) {
            Some(p) => self.mpv.set_property("vid", p).map_err(e)?,
            None => self.mpv.set_property("vid", "no").map_err(e)?,
        }
        self.mpv.set_property("vid", id).map_err(e)?;
        for old in external.into_iter().filter(|&x| x != id) {
            let _ = self.mpv.command("video-remove", &[&old.to_string()]);
        }
        Ok(())
    }

    pub fn video_resync(&self) -> R<()> {
        self.mpv.command("seek", &["0", "relative+exact"]).map_err(e)
    }

    /// Show only this part of the picture (see `bars`); `None` = all of it.
    pub fn video_part(&self, part: Option<[f64; 4]>) {
        let (zoom, x, y) = part.map_or((0.0, 0.0, 0.0), crate::bars::view);
        for (k, v) in [("video-zoom", zoom), ("video-pan-x", x), ("video-pan-y", y)] {
            let _ = self.mpv.set_property(k, v);
        }
    }

    pub fn video_stop(&self) {
        self.video_part(None);
        let ids = self.external_video_ids();
        let _ = self.mpv.set_property("vid", "no");
        for id in ids {
            let _ = self.mpv.command("video-remove", &[&id.to_string()]);
        }
        let _ = self.mpv.set_property("vo", "null");
        let _ = self.mpv.set_property("wid", 0i64);
        let _ = self.mpv.set_property("vid", "no");
    }

    pub fn video_info(&self) -> VideoInfo {
        let s = |n: &str| self.mpv.get_property::<String>(n).unwrap_or_default();
        let i = |n: &str| self.mpv.get_property::<i64>(n).unwrap_or(0);
        VideoInfo {
            output_height: i("video-out-params/h"),
            rendered: i("video-out-params/h") > 0 && !self.mpv.get_property::<bool>("seeking").unwrap_or(true)
                && !s("video-frame-info/picture-type").is_empty(),
            external_tracks: self.external_video_ids().len(),
            buffering: self.mpv.get_property::<bool>("paused-for-cache").unwrap_or(false),
            configured: self.mpv.get_property::<bool>("vo-configured").unwrap_or(false),
            hwdec: s("hwdec-current"),
            codec: s("video-codec"),
            width: i("video-params/w"),
            height: i("video-params/h"),
            fps: self.mpv.get_property::<f64>("container-fps").unwrap_or(0.0),
            drops: i("frame-drop-count") + i("decoder-frame-drop-count"),
            vo: s("current-vo"),
            sync: self.mpv.get_property::<f64>("avsync").unwrap_or(f64::NAN),
            frame: i("estimated-frame-number"),
            audio_pts: self.mpv.get_property::<f64>("audio-pts").unwrap_or(f64::NAN),
            time_pos: self.mpv.get_property::<f64>("time-pos").unwrap_or(f64::NAN),
            audio_delay: self.mpv.get_property::<f64>("audio-delay").unwrap_or(0.0),
        }
    }

    /// Releases libmpv: stops playback (closing any recording file), ends the event thread.
    pub fn shutdown(mut self) {
        let _ = self.stop();
        let _ = self.mpv.command("quit", &[]);
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // `Mpv` drops (mpv_terminate_destroy) when the last Arc goes away.
    }
}

#[derive(Clone, Copy)]
struct FxCaps {
    eq: bool,
    norm: bool,
    pitch: bool,
}

/// Which effect filters this libmpv build can create. Probed once per process, lazily on first use, on a throwaway
/// null-output instance, so an unsupported build is reported instead of poisoning the real audio chain.
fn fx_caps() -> FxCaps {
    static CAPS: std::sync::OnceLock<FxCaps> = std::sync::OnceLock::new();
    *CAPS.get_or_init(|| FxCaps {
        eq: probe_chain(&["@eq:lavfi=[volume=0.0dB,equalizer=f=1000:t=o:w=1:g=1.0]".into()]).is_ok(),
        norm: probe_chain(&["@norm:lavfi=[dynaudnorm=f=400:g=15:p=0.9:m=6:s=8]".into()]).is_ok(),
        pitch: probe_chain(&["@pitch:lavfi=[rubberband=pitch=1.059463]".into()]).is_ok(),
    })
}

/// Add `chain` on a temporary silent (`ao=null`) instance playing generated audio and report whether libmpv accepted
/// and initialised it. Never touches the real player.
pub(crate) fn probe_chain(chain: &[String]) -> Result<(), String> {
    let probe = Mpv::new().map_err(|x| format!("{x:?}"))?;
    probe.set_property("ao", "null").map_err(|x| format!("{x:?}"))?;
    probe.set_property("vid", "no").map_err(|x| format!("{x:?}"))?;
    probe.set_property("pause", true).map_err(|x| format!("{x:?}"))?;
    probe.command("loadfile", &["av://lavfi:anullsrc=r=48000:cl=stereo", "replace"]).map_err(|x| format!("{x:?}"))?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while probe.get_property::<String>("audio-out-params").is_err() {
        if Instant::now() >= deadline {
            return Err("audio output never initialised".into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    for f in chain {
        probe.command("af", &["add", f]).map_err(|x| format!("{x:?}"))?;
    }
    Ok(())
}

fn event_loop(mpv: Arc<Mpv>, stop: Arc<AtomicBool>, tx: UnboundedSender<EngineEvent>) {
    let mut last_pos = Instant::now() - POS_INTERVAL;
    let mut pending_pos: Option<f64> = None;
    let send = |ev| tx.send(ev).is_ok();
    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // Short timeout only so a coalesced position is flushed and `stop` is observed.
        let timeout = if pending_pos.is_some() { 0.1 } else { 0.5 };
        match mpv.wait_event(timeout) {
            None => {}
            Some(Err(libmpv2::Error::Raw(_))) => {
                // EndFile with an error code (or a failed reply) lands here.
                if !send(EngineEvent::EndFile(EndReason::Error)) {
                    break;
                }
            }
            // Non-UTF-8 log text and the like are not playback failures.
            Some(Err(_)) => {}
            Some(Ok(ev)) => {
                let ok = match ev {
                    Event::Shutdown => break,
                    Event::StartFile => send(EngineEvent::StartFile),
                    Event::FileLoaded => send(EngineEvent::FileLoaded),
                    Event::EndFile(r) => send(EngineEvent::EndFile(match r {
                        0 => EndReason::Eof,
                        2 => EndReason::Stop,
                        3 => EndReason::Quit,
                        4 => EndReason::Error,
                        _ => EndReason::Redirect,
                    })),
                    Event::PlaybackRestart => send(EngineEvent::PlaybackRestart),
                    Event::LogMessage { prefix, text, .. } => match classify_log(prefix, text) {
                        Some(i) => send(EngineEvent::StreamIssue(i)),
                        None => true,
                    },
                    Event::PropertyChange { name, change, .. } => match (name, change) {
                        ("time-pos", PropertyData::Double(v)) => {
                            pending_pos = Some(v);
                            true
                        }
                        ("time-pos", PropertyData::None) => {
                            pending_pos = None;
                            true
                        }
                        ("duration", PropertyData::Double(v)) => send(EngineEvent::Duration(v)),
                        ("pause", PropertyData::Flag(v)) => send(EngineEvent::Pause(v)),
                        ("core-idle", PropertyData::Flag(v)) => send(EngineEvent::CoreIdle(v)),
                        ("paused-for-cache", PropertyData::Flag(v)) => send(EngineEvent::PausedForCache(v)),
                        ("seeking", PropertyData::Flag(v)) => send(EngineEvent::Seeking(v)),
                        _ => true,
                    },
                    _ => true,
                };
                if !ok {
                    break;
                }
            }
        }
        if let Some(p) = pending_pos {
            if last_pos.elapsed() >= POS_INTERVAL {
                last_pos = Instant::now();
                pending_pos = None;
                if !send(EngineEvent::Position(p)) {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_403_lines() {
        assert_eq!(classify_log("ffmpeg", "http: HTTP error 403 Forbidden"), Some(StreamIssue::Http403));
        assert_eq!(classify_log("stream", "Failed to open https://x: Server returned 403 Forbidden (access denied)"), Some(StreamIssue::Http403));
        // the curl-based stream layer of the pinned libmpv build (seen live)
        assert_eq!(classify_log("curl", "HTTP error 403"), Some(StreamIssue::Http403));
    }

    #[test]
    fn network_lines_are_not_403() {
        assert_eq!(classify_log("ffmpeg", "tcp: ffurl_read returned 0xffffff98"), None);
        for l in [
            "tcp: Connection to tcp://x:443 failed: Connection timed out",
            "tcp: Connection to tcp://x:80 failed: Connection refused",
            "Failed to resolve hostname rr1.googlevideo.com",
            "Network is unreachable",
            "Connection reset by peer",
            "http: Server returned 503 Service Unavailable",
            "error: Could not connect to server",
            "error: Couldn't resolve host name",
            "error: Timeout was reached",
        ] {
            assert_eq!(classify_log("ffmpeg", l), Some(StreamIssue::Network), "{l}");
        }
    }

    #[test]
    fn unrelated_or_foreign_warnings_ignored() {
        assert_eq!(classify_log("ao/wasapi", "Audio device underrun detected"), None);
        assert_eq!(classify_log("ao/wasapi", "timed out waiting for device"), None);
        assert_eq!(classify_log("cplayer", "Can not open external file"), None);
    }

    #[test]
    fn bundled_libmpv_accepts_every_effect_chain_and_lists_devices() {
        use crate::audio_fx::{chain, AudioFx};
        let mut fx = AudioFx::default();
        fx.eq_gains = [6.0, 5.0, 3.0, 0.0, -2.0, 0.0, 2.0, 3.0, 4.0, 5.0];
        fx.normalize = true;
        fx.pitch = 3;
        let full = chain(&fx);
        assert_eq!(full.len(), 3);
        for f in &full {
            probe_chain(std::slice::from_ref(f)).unwrap_or_else(|e| panic!("libmpv rejected {f}: {e}"));
        }
        // All together, in order, on one chain (what the engine actually builds).
        probe_chain(&full).expect("combined chain");
        // The probe really detects a missing filter (otherwise "all supported" above would prove nothing).
        assert!(probe_chain(&["@x:lavfi=[nosuchfilter=1]".into()]).is_err());
        let caps = fx_caps();
        assert!(caps.eq && caps.norm && caps.pitch);
    }

    /// Plays a generated tone through `chain` on a silent (`ao=null`) instance and returns the measured overall RMS
    /// in dBFS from an `astats` tap. Real DSP output, nothing mocked, nothing audible.
    fn measured_rms(src: &str, chain: &[String]) -> f64 {
        let m = Mpv::new().unwrap();
        m.set_property("ao", "null").unwrap();
        m.set_property("vid", "no").unwrap();
        m.command("loadfile", &[src, "replace"]).unwrap();
        let t0 = Instant::now();
        while m.get_property::<String>("audio-out-params").is_err() {
            assert!(t0.elapsed() < Duration::from_secs(3), "audio never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        for f in chain {
            m.command("af", &["add", f]).unwrap();
        }
        m.command("af", &["add", "@rms:lavfi=[astats=metadata=1:reset=1:length=0.1:measure_perchannel=none:measure_overall=RMS_level]"]).unwrap();
        std::thread::sleep(Duration::from_millis(1800));
        m.get_property::<String>("af-metadata/rms/lavfi.astats.Overall.RMS_level").expect("tap has data").trim().parse::<f64>().unwrap()
    }

    #[test]
    fn effects_change_real_audio_as_designed() {
        use crate::audio_fx::{chain, AudioFx};
        let tone = "av://lavfi:sine=frequency=1000:sample_rate=48000";
        let base = measured_rms(tone, &[]);
        // A 12 dB cut on the 1 kHz band lowers a 1 kHz tone by about 12 dB.
        let mut cut = AudioFx::default();
        cut.eq_gains[5] = -12.0;
        let cut_rms = measured_rms(tone, &chain(&cut));
        assert!((base - cut_rms - 12.0).abs() < 2.0, "cut: base {base} dB, after {cut_rms} dB");
        // A 12 dB boost never ends up louder than the source: the preamp guard cancels it (no clipping).
        let mut boost = AudioFx::default();
        boost.eq_gains[5] = 12.0;
        let boost_rms = measured_rms(tone, &chain(&boost));
        assert!(boost_rms <= base + 1.0, "boost must be guarded: base {base} dB, after {boost_rms} dB");
        // Normalisation lifts a very quiet tone.
        let quiet = "av://lavfi:sine=frequency=1000:sample_rate=48000,volume=-40dB";
        let q0 = measured_rms(quiet, &[]);
        let mut n = AudioFx::default();
        n.normalize = true;
        let q1 = measured_rms(quiet, &chain(&n));
        assert!(q1 > q0 + 2.0, "normalize should raise a quiet signal: {q0} -> {q1}");
        // Default profile changes nothing.
        let flat = measured_rms(tone, &chain(&AudioFx::default()));
        assert!((flat - base).abs() < 0.5);
        eprintln!("RMS dB: base {base:.1}, cut12 {cut_rms:.1}, boost12 {boost_rms:.1}, quiet {q0:.1} -> normalized {q1:.1}");
    }
}
