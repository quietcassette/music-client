//! Native Windows System Media Transport Controls (spec 19).
//!
//! A dedicated thread owns a hidden top-level window and a message loop, obtains the SMTC for that
//! window via `ISystemMediaTransportControlsInterop`, and applies updates posted from the
//! controller. It has no dependency on WebView2 or on any Tauri window, so media keys and the
//! flyout keep working while the WebViewWindow is destroyed. Hardware media keys reach the app
//! through this single media session (no global keyboard hook is installed).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{factory, w, HSTRING};
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, RegisterClassW, TranslateMessage, CW_USEDEFAULT,
    MSG, WINDOW_EX_STYLE, WM_APP, WM_QUIT, WNDCLASSW, WS_OVERLAPPED,
};

/// Commands coming from media keys / the system flyout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    SeekMs(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcStatus {
    Playing,
    Paused,
    /// Loading / buffering / seeking / recovering.
    Changing,
    Stopped,
}

enum Update {
    Track { title: String, artist: String, album: String, art: Option<String> },
    Status(SmtcStatus),
    Timeline { pos_ms: u64, dur_ms: u64 },
    Clear,
    Quit,
}

struct Shared {
    queue: Mutex<VecDeque<Update>>,
}

pub struct Smtc {
    shared: Arc<Shared>,
    hwnd: isize,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn span_ms(ms: u64) -> TimeSpan {
    TimeSpan { duration: (ms as i64) * 10_000 }
}

impl Smtc {
    /// Starts the host thread. Fails (without leaving a thread behind) if SMTC cannot be created.
    pub fn start(on_command: impl Fn(SmtcCommand) + Send + Sync + 'static) -> Result<Self, String> {
        let shared = Arc::new(Shared { queue: Mutex::new(VecDeque::new()) });
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<isize, String>>();
        let sh = shared.clone();
        let cb: Arc<dyn Fn(SmtcCommand) + Send + Sync> = Arc::new(on_command);
        let thread = std::thread::Builder::new()
            .name("smtc-host".into())
            .spawn(move || {
                let init = unsafe { host_init(cb) };
                match init {
                    Ok((hwnd, smtc)) => {
                        let _ = ready_tx.send(Ok(hwnd.0 as isize));
                        unsafe { pump(hwnd, smtc, sh) };
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(hwnd)) => Ok(Self { shared, hwnd, thread: Mutex::new(Some(thread)) }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("SMTC host did not start".into()),
        }
    }

    fn post(&self, u: Update) {
        self.shared.queue.lock().unwrap().push_back(u);
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_APP, WPARAM(0), LPARAM(0));
        }
    }

    pub fn set_track(&self, title: &str, artist: &str, album: &str, art: Option<&str>) {
        self.post(Update::Track { title: title.into(), artist: artist.into(), album: album.into(), art: art.map(str::to_string) });
    }
    pub fn set_status(&self, s: SmtcStatus) {
        self.post(Update::Status(s));
    }
    pub fn set_timeline(&self, pos_ms: u64, dur_ms: u64) {
        self.post(Update::Timeline { pos_ms, dur_ms });
    }
    pub fn clear(&self) {
        self.post(Update::Clear);
    }

    /// Releases the media session and ends the host thread.
    pub fn shutdown(&self) {
        self.post(Update::Quit);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

unsafe fn host_init(cb: Arc<dyn Fn(SmtcCommand) + Send + Sync>) -> Result<(HWND, SystemMediaTransportControls), String> {
    let e = |x: windows::core::Error| x.to_string();
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(e)?;
        let class = w!("MusicSmtcHost");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        // A real (never shown) top-level window: SMTC binds to a window handle.
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Music media session"),
            WS_OVERLAPPED,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(e)?;
        let interop = factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>().map_err(e)?;
        let smtc: SystemMediaTransportControls = interop.GetForWindow(hwnd).map_err(e)?;
        smtc.SetIsEnabled(true).map_err(e)?;
        smtc.SetIsPlayEnabled(true).map_err(e)?;
        smtc.SetIsPauseEnabled(true).map_err(e)?;
        smtc.SetIsStopEnabled(true).map_err(e)?;
        smtc.SetIsNextEnabled(true).map_err(e)?;
        smtc.SetIsPreviousEnabled(true).map_err(e)?;

        let cb1 = cb.clone();
        smtc.ButtonPressed(&TypedEventHandler::<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>::new(
            move |_, args| {
                if let Some(a) = args.as_ref() {
                    if let Ok(b) = a.Button() {
                        let c = match b {
                            SystemMediaTransportControlsButton::Play => Some(SmtcCommand::Play),
                            SystemMediaTransportControlsButton::Pause => Some(SmtcCommand::Pause),
                            SystemMediaTransportControlsButton::Stop => Some(SmtcCommand::Stop),
                            SystemMediaTransportControlsButton::Next => Some(SmtcCommand::Next),
                            SystemMediaTransportControlsButton::Previous => Some(SmtcCommand::Previous),
                            _ => None,
                        };
                        if let Some(c) = c {
                            cb1(c);
                        }
                    }
                }
                Ok(())
            },
        ))
        .map_err(e)?;
        let cb2 = cb;
        smtc.PlaybackPositionChangeRequested(&TypedEventHandler::<SystemMediaTransportControls, PlaybackPositionChangeRequestedEventArgs>::new(
            move |_, args| {
                if let Some(a) = args.as_ref() {
                    if let Ok(p) = a.RequestedPlaybackPosition() {
                        cb2(SmtcCommand::SeekMs((p.duration.max(0) / 10_000) as u64));
                    }
                }
                Ok(())
            },
        ))
        .map_err(e)?;
        Ok((hwnd, smtc))
    }
}

unsafe fn pump(hwnd: HWND, smtc: SystemMediaTransportControls, sh: Arc<Shared>) {
    let mut msg = MSG::default();
    'outer: loop {
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 || msg.message == WM_QUIT {
            break;
        }
        if msg.message == WM_APP {
            loop {
                let Some(u) = sh.queue.lock().unwrap().pop_front() else { break };
                if matches!(u, Update::Quit) {
                    break 'outer;
                }
                let _ = apply(&smtc, u);
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Release the session: clear metadata, disable, then drop the window.
    if let Ok(up) = smtc.DisplayUpdater() {
        let _ = up.ClearAll();
        let _ = up.Update();
    }
    let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
    let _ = smtc.SetIsEnabled(false);
    drop(smtc);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

/// A picture from memory, for covers of own files.
fn picture(bytes: &[u8]) -> windows::core::Result<RandomAccessStreamReference> {
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
    let s = InMemoryRandomAccessStream::new()?;
    let w = DataWriter::CreateDataWriter(&s)?;
    w.WriteBytes(bytes)?;
    w.StoreAsync()?.join()?;
    w.DetachStream()?;
    s.Seek(0)?;
    RandomAccessStreamReference::CreateFromStream(&s)
}

fn apply(smtc: &SystemMediaTransportControls, u: Update) -> windows::core::Result<()> {
    match u {
        Update::Track { title, artist, album, art } => {
            let up = smtc.DisplayUpdater()?;
            up.SetType(MediaPlaybackType::Music)?;
            let m = up.MusicProperties()?;
            m.SetTitle(&HSTRING::from(title))?;
            m.SetArtist(&HSTRING::from(artist))?;
            m.SetAlbumTitle(&HSTRING::from(album))?;
            if let Some(bytes) = art.as_deref().and_then(crate::local_files::cover) {
                if let Ok(r) = picture(&bytes) {
                    let _ = up.SetThumbnail(&r);
                }
            } else if let Some(url) = art {
                if let Ok(uri) = Uri::CreateUri(&HSTRING::from(url)) {
                    if let Ok(r) = RandomAccessStreamReference::CreateFromUri(&uri) {
                        let _ = up.SetThumbnail(&r);
                    }
                }
            }
            up.Update()?;
        }
        Update::Status(s) => smtc.SetPlaybackStatus(match s {
            SmtcStatus::Playing => MediaPlaybackStatus::Playing,
            SmtcStatus::Paused => MediaPlaybackStatus::Paused,
            SmtcStatus::Changing => MediaPlaybackStatus::Changing,
            SmtcStatus::Stopped => MediaPlaybackStatus::Stopped,
        })?,
        Update::Timeline { pos_ms, dur_ms } => {
            let t = SystemMediaTransportControlsTimelineProperties::new()?;
            t.SetStartTime(span_ms(0))?;
            t.SetMinSeekTime(span_ms(0))?;
            t.SetEndTime(span_ms(dur_ms))?;
            t.SetMaxSeekTime(span_ms(dur_ms))?;
            t.SetPosition(span_ms(pos_ms.min(dur_ms.max(pos_ms))))?;
            smtc.UpdateTimelineProperties(&t)?;
        }
        Update::Clear => {
            let up = smtc.DisplayUpdater()?;
            up.ClearAll()?;
            up.Update()?;
            smtc.SetPlaybackStatus(MediaPlaybackStatus::Stopped)?;
        }
        Update::Quit => {}
    }
    Ok(())
}
