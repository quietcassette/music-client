//! Music video (v0.3.0 Phase 3 prototype). Pure selection / mapping logic plus an on-demand native video surface.
//!
//! The picture is one more track of the audio file libmpv is already playing (`video-add`), drawn by mpv's own video output
//! into a child window of the main window. Nothing here exists unless a video surface is open: audio-only playback keeps
//! `vo=null` / `vid=no`. Segment mapping and the Song/Video position idea are adapted from Limusic v1.5.0 (GPL-3.0), see
//! docs/limusic-provenance.md.

/// One stretch of a song that plays in both versions: `start_ms` into this version, `twin_start_ms` into the other, running
/// `duration_ms` in both (YouTube's `segmentMap`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Segment {
    pub start_ms: i64,
    pub twin_start_ms: i64,
    pub duration_ms: i64,
}

/// Where `pos_ms` (into this version) falls in the other version. An intro or break has no moment in the other version, so
/// it lands where the other picks up; past the last segment, at its end. No segments: the same timestamp.
pub fn twin_position(pos_ms: i64, segments: &[Segment]) -> i64 {
    match segments.iter().find(|s| pos_ms < s.start_ms + s.duration_ms) {
        Some(s) => s.twin_start_ms + (pos_ms - s.start_ms).max(0),
        None => match segments.last() {
            Some(s) => s.twin_start_ms + s.duration_ms,
            None => pos_ms,
        },
    }
}

/// Picture codec families, in the terms hardware decoders are chosen by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VCodec {
    H264,
    Vp9,
    Av1,
}

/// A candidate picture stream. Carries a URL only in memory; never logged or persisted.
#[derive(Clone)]
pub struct VideoVariant {
    pub url: String,
    pub height: u32,
    pub fps: u8,
    pub codec: VCodec,
    pub hdr: bool,
    pub bitrate: u32,
}

/// What the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityChoice {
    /// Largest picture that fits `ceiling` (the surface's pixel height, bandwidth/decoder limits applied).
    Auto { ceiling: u32 },
    /// A hard maximum, including when the requested height is unavailable.
    Manual(u32),
}

/// What this machine can decode in hardware (probed once per session on first video use, never at startup).
#[derive(Debug, Clone, Copy)]
pub struct Decoders {
    pub h264: bool,
    pub vp9: bool,
    pub av1: bool,
}

/// Probe once on demand. Drop the temporary device immediately and verify the actual mpv decoder separately.
pub fn decoders() -> Decoders {
    use std::sync::OnceLock;
    static PROFILES: OnceLock<Decoders> = OnceLock::new();
    *PROFILES.get_or_init(|| probe().unwrap_or_else(Decoders::software_only))
}

fn probe() -> Option<Decoders> {
    use windows::core::Interface;
    use windows::Win32::Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::*};
    let mut device = None;
    // SAFETY: default adapter, no borrowed input buffers, valid local output. COM references drop here.
    unsafe {
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, Default::default(), D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None, D3D11_SDK_VERSION, Some(&mut device), None, None).ok()?;
        let video: ID3D11VideoDevice = device?.cast().ok()?;
        let mut hw = Decoders::software_only();
        for i in 0..video.GetVideoDecoderProfileCount() {
            if let Ok(id) = video.GetVideoDecoderProfile(i) {
                hw.h264 |= id == D3D11_DECODER_PROFILE_H264_VLD_NOFGT;
                hw.vp9 |= id == D3D11_DECODER_PROFILE_VP9_VLD_PROFILE0;
                hw.av1 |= id == D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0;
            }
        }
        Some(hw)
    }
}

// mpv EDL keeps the song clock authoritative, including seeks across video-only intros
// and breaks. Missing song intervals cannot be represented by concatenation. Decline
// those maps instead of moving the audio clock or silently guessing a position.
pub fn picture_source(url: &str, segments: &[Segment]) -> Option<String> {
    if segments.is_empty() { return Some(url.to_owned()); }
    if segments.len() > 128 { return None; }
    let mut song = 0;
    let mut last_end = 0;
    let mut parts = Vec::new();
    for seg in segments {
        if seg.start_ms != song || seg.twin_start_ms < last_end || seg.duration_ms <= 0 { return None; }
        last_end = seg.twin_start_ms.checked_add(seg.duration_ms)?;
        song = song.checked_add(seg.duration_ms)?;
        let seconds = |ms: i64| format!("{}.{:03}", ms / 1000, ms % 1000);
        parts.push(format!("%{}%{},{},{}", url.len(), url, seconds(seg.twin_start_ms), seconds(seg.duration_ms)));
    }
    Some(format!("edl://{}", parts.join(";")))
}

impl Decoders {
    pub fn software_only() -> Self {
        Self { h264: false, vp9: false, av1: false }
    }
    fn has(&self, c: VCodec) -> bool {
        match c {
            VCodec::H264 => self.h264,
            VCodec::Vp9 => self.vp9,
            VCodec::Av1 => self.av1,
        }
    }
}

/// Software decode is allowed only up to this height so a 4K VP9/AV1 stream never pins the CPU on a machine without a
/// hardware decoder for it.
pub const SOFTWARE_MAX_HEIGHT: u32 = 1080;

/// Pick the stream for `choice`. H.264 is preferred at equal height (decodes in hardware almost everywhere); VP9/AV1 are used
/// where only they offer the height (YouTube's 1440p/2160p), and only when hardware can decode them or the height is within the
/// software limit. HDR is skipped (no tone-mapping promise yet). Highest bitrate wins among equals.
pub fn pick_variant<'a>(all: &'a [VideoVariant], choice: QualityChoice, hw: Decoders) -> Option<&'a VideoVariant> {
    let usable = |v: &&VideoVariant| !v.hdr && (hw.has(v.codec) || v.height <= SOFTWARE_MAX_HEIGHT);
    let pool: Vec<&VideoVariant> = all.iter().filter(usable).collect();
    if pool.is_empty() {
        return None;
    }
    let target = match choice {
        QualityChoice::Auto { ceiling } => ceiling,
        QualityChoice::Manual(h) => h,
    };
    let at_or_below = pool.iter().filter(|v| v.height <= target).map(|v| v.height).max();
    let h = at_or_below?;
    pool.into_iter()
        .filter(|v| v.height == h)
        .max_by_key(|v| (codec_rank(v.codec, hw), v.fps.min(60), v.bitrate))
}

fn codec_rank(c: VCodec, hw: Decoders) -> u8 {
    // hardware-decodable first, then H.264 > VP9 > AV1 for compatibility
    (hw.has(c) as u8) * 4
        + match c {
            VCodec::H264 => 3,
            VCodec::Vp9 => 2,
            VCodec::Av1 => 1,
        }
}

/// Heights offered, ascending and de-duplicated, for the quality menu.
pub fn offered_heights(all: &[VideoVariant], hw: Decoders) -> Vec<u32> {
    let mut v: Vec<u32> = all.iter().filter(|v| !v.hdr && (hw.has(v.codec) || v.height <= SOFTWARE_MAX_HEIGHT)).map(|v| v.height).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Whether a failed video stream should stay a video failure (audio keeps playing) rather than stop playback. A picture can
/// never take the song down: any picture error degrades to Song mode with a plain reason.
pub fn video_failure_text(raw: &str) -> &'static str {
    let r = raw.to_ascii_lowercase();
    if r.contains("403") || r.contains("forbidden") {
        "the provider refused this video stream; playing audio only"
    } else if r.contains("timed out") || r.contains("timeout") {
        "the video did not load in time; playing audio only"
    } else {
        "this video could not be shown; playing audio only"
    }
}

#[cfg(windows)]
pub mod surface {
    //! The native window mpv draws into. Created on demand as a child of the main window, destroyed when the surface closes.
    //!
    //! It sits at the BOTTOM of the main window's z-order, under WebView2. While it exists the WebView's own background is
    //! transparent, so the page shows the picture by leaving an unpainted hole and can draw controls over it. Layering adapted
    //! from Limusic v1.5.0 `nativevideo_windows.rs` (GPL-3.0, docs/limusic-provenance.md). Unlike Limusic the main window itself
    //! stays opaque: an unpainted hole without a picture is black, never the desktop, and audio-only rendering is unchanged.
    use std::sync::atomic::{AtomicIsize, Ordering};
    use tauri::{window::Color, AppHandle, Manager};
    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowPos, HWND_BOTTOM, SWP_NOACTIVATE, SWP_SHOWWINDOW, WINDOW_STYLE, WS_CHILD, WS_EX_NOACTIVATE,
    };

    /// `SS_BLACKRECT`: the control paints itself black, so any moment without a frame is black rather than button grey.
    const BLACK: WINDOW_STYLE = WINDOW_STYLE(4);
    static CHILD: AtomicIsize = AtomicIsize::new(0);

    /// Clear or restore the WebView background. Only the WebView: the window's own colour is left alone.
    fn see_through(app: &AppHandle, on: bool) {
        if let Some(w) = app.get_webview_window("main") {
            let web: &tauri::Webview = w.as_ref();
            let _ = web.set_background_color(Some(if on { Color(0, 0, 0, 0) } else { Color(255, 255, 255, 255) }));
        }
    }

    /// Create (or move) the child at `rect` = `[x, y, w, h]` in physical pixels of the main window's client area. Returns the
    /// handle value for mpv's `wid`.
    pub async fn show(app: &AppHandle, rect: [i32; 4]) -> Result<i64, String> {
        let win = app.get_webview_window("main").ok_or("main window is not open")?;
        let parent = win.hwnd().map_err(|e| e.to_string())?.0 as isize;
        if !is_open() {
            see_through(app, true);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let res = (|| -> Result<i64, String> {
                let mut h = CHILD.load(Ordering::SeqCst);
                if h == 0 {
                    // SAFETY: child of a live top-level window, created on the thread that owns it.
                    // No WS_CLIPSIBLINGS: WebView2 covers all of this window, so clipping to siblings would leave nothing visible.
                    let c = unsafe {
                        CreateWindowExW(WS_EX_NOACTIVATE, w!("STATIC"), None, WS_CHILD | BLACK, 0, 0, 1, 1, Some(HWND(parent as *mut _)), None, None, None)
                    }
                    .map_err(|e| e.to_string())?;
                    h = c.0 as isize;
                    CHILD.store(h, Ordering::SeqCst);
                }
                // SAFETY: our own child window, on its owning thread.
                unsafe { SetWindowPos(HWND(h as *mut _), Some(HWND_BOTTOM), rect[0], rect[1], rect[2].max(1), rect[3].max(1), SWP_SHOWWINDOW | SWP_NOACTIVATE) }
                    .map_err(|e| e.to_string())?;
                Ok(h as i64)
            })();
            let _ = tx.send(res);
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|_| "ui thread gone".to_string())?
    }

    /// Destroy the child. No-op when none exists.
    pub async fn hide(app: &AppHandle) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if app
            .run_on_main_thread(move || {
                let h = CHILD.swap(0, Ordering::SeqCst);
                if h != 0 {
                    // SAFETY: ours, created on this thread.
                    let _ = unsafe { DestroyWindow(HWND(h as *mut _)) };
                }
                let _ = tx.send(());
            })
            .is_ok()
        {
            let _ = rx.await;
        }
        see_through(app, false);
    }

    pub fn is_open() -> bool {
        CHILD.load(Ordering::SeqCst) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(h: u32, c: VCodec, fps: u8, br: u32) -> VideoVariant {
        VideoVariant { url: format!("u{h}{c:?}"), height: h, fps, codec: c, hdr: false, bitrate: br }
    }
    fn ladder() -> Vec<VideoVariant> {
        vec![
            v(144, VCodec::H264, 30, 100), v(360, VCodec::H264, 30, 300), v(720, VCodec::H264, 30, 900), v(1080, VCodec::H264, 30, 2000),
            v(720, VCodec::Vp9, 30, 600), v(1080, VCodec::Vp9, 30, 1500), v(1440, VCodec::Vp9, 30, 4000), v(2160, VCodec::Vp9, 30, 9000),
            v(2160, VCodec::Av1, 30, 6000),
        ]
    }
    const HW: Decoders = Decoders { h264: true, vp9: true, av1: false };

    #[test]
    fn picture_edl_preserves_song_clock_and_escapes_delimiters() {
        let mut map = [Segment { start_ms: 0, twin_start_ms: 500, duration_ms: 2000 },
            Segment { start_ms: 2000, twin_start_ms: 4000, duration_ms: 1000 }];
        assert_eq!(picture_source("x,y;z", &map).unwrap(), "edl://%5%x,y;z,0.500,2.000;%5%x,y;z,4.000,1.000");
        map[1].start_ms += 1;
        assert!(picture_source("u", &map).is_none());
        map[1].start_ms -= 1;
        map[1].twin_start_ms = i64::MAX;
        assert!(picture_source("u", &map).is_none());
    }

    #[test]
    fn twin_without_segments_is_identity() {
        assert_eq!(twin_position(12_345, &[]), 12_345);
    }

    #[test]
    fn twin_maps_through_intro_and_gap() {
        // video has a 10 s intro: song 0..60 s plays at video 10..70 s; then a 5 s break; song 60..120 s plays at video 75..135 s
        let segs = [Segment { start_ms: 0, twin_start_ms: 10_000, duration_ms: 60_000 }, Segment { start_ms: 60_000, twin_start_ms: 75_000, duration_ms: 60_000 }];
        assert_eq!(twin_position(30_000, &segs), 40_000);
        assert_eq!(twin_position(61_000, &segs), 76_000);
        assert_eq!(twin_position(200_000, &segs), 135_000); // past the end
        // reverse direction: a video position inside the intro has no song moment and lands where the song starts
        let rev = [Segment { start_ms: 10_000, twin_start_ms: 0, duration_ms: 60_000 }];
        assert_eq!(twin_position(3_000, &rev), 0);
    }

    #[test]
    fn auto_picks_largest_within_ceiling_preferring_h264() {
        let l = ladder();
        let p = pick_variant(&l, QualityChoice::Auto { ceiling: 1080 }, HW).unwrap();
        assert_eq!((p.height, p.codec), (1080, VCodec::H264));
        let p = pick_variant(&l, QualityChoice::Auto { ceiling: 2160 }, HW).unwrap();
        assert_eq!((p.height, p.codec), (2160, VCodec::Vp9)); // vp9 beats av1 when both hardware-ok
    }

    #[test]
    fn four_k_needs_hardware_or_is_capped_at_software_limit() {
        let l = ladder();
        let p = pick_variant(&l, QualityChoice::Manual(2160), Decoders::software_only()).unwrap();
        assert_eq!(p.height, 1080);
        assert_eq!(offered_heights(&l, Decoders::software_only()), vec![144, 360, 720, 1080]);
        assert_eq!(offered_heights(&l, HW).last(), Some(&2160));
    }

    #[test]
    fn manual_picks_nearest_below_or_declines() {
        let l = ladder();
        assert_eq!(pick_variant(&l, QualityChoice::Manual(500), HW).unwrap().height, 360);
        assert!(pick_variant(&l, QualityChoice::Manual(50), HW).is_none());
        let only_4k = [v(2160, VCodec::Vp9, 30, 9000)];
        for choice in [QualityChoice::Manual(1080), QualityChoice::Auto { ceiling: 1080 }] {
            assert!(pick_variant(&only_4k, choice, HW).is_none());
        }
        assert!(pick_variant(&[], QualityChoice::Manual(720), HW).is_none());
    }

    #[test]
    fn hdr_is_skipped() {
        let mut l = vec![v(1080, VCodec::Vp9, 30, 100)];
        l[0].hdr = true;
        assert!(pick_variant(&l, QualityChoice::Manual(1080), HW).is_none());
    }

    #[test]
    fn failure_text_never_echoes_input() {
        let t = video_failure_text("HTTP 403 https://x.googlevideo.com/videoplayback?sig=SECRET");
        assert!(t.contains("refused") && !t.contains("SECRET") && !t.contains("http"));
    }
}
