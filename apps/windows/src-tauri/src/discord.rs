//! Discord Rich Presence (spec 22). Windows local IPC only: no OAuth, no gateway, no bots.
//!
//! Split in two layers so the interesting rules are unit-testable (spec 32.8):
//! * pure: `build_payload`, `Machine` (timestamps, nothing while paused, dedupe, stale-event rejection, enable/disable), `Backoff`;
//! * `Worker`: one thread that owns the named-pipe connection. Audio never waits on it.
//!
//! All input derives from the controller's real libmpv-derived `PlayerState`, never the frontend.

use crate::controller::{PlayerState, Status};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Position drift below this is jitter, not a seek (dedupe, 22.5).
pub const SEEK_TOLERANCE_MS: i64 = 1500;
/// This app's Discord application ID: a public number, not a secret. With it, Rich Presence needs nothing but the switch in Settings.
/// Register an application once at <https://discord.com/developers/applications>: its name is what Discord shows after "Listening to",
/// its icon stands in for a missing cover. No bot, no OAuth, no art assets. Were this empty, Settings would ask for an ID.
pub const APP_ID: &str = "1580651826007642186";

/// The ID to use: a test's own, one the user typed in, else the built-in one.
pub fn app_id(saved: Option<String>) -> String {
    let given = |s: &String| !s.trim().is_empty();
    std::env::var("MUSIC_DISCORD_APP_ID").ok().filter(given).or(saved.filter(given)).unwrap_or_else(|| APP_ID.to_string())
}
const MAX_TEXT: usize = 128;
const MAX_URL: usize = 256;
/// Minimum spacing of sends; rapid skips/seeks collapse into the latest state (22.5).
const MIN_SEND_INTERVAL: Duration = Duration::from_millis(1500);

// ---------------------------------------------------------------------------------------
// Pure layer
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_url: Option<String>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Play {
    Playing,
    Paused,
    /// Loading, seeking, rebuffering, recovering: no advancing timer may be shown.
    Buffering,
}

/// One observation of the real player. `seq` is monotonic; lower values are stale (22.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub seq: u64,
    pub entry_id: u64,
    pub track: TrackInfo,
    pub play: Play,
    pub position_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payload {
    pub details: String,
    pub state: String,
    /// The cover; `None` leaves the place to the application's icon.
    pub large_image: Option<String>,
    pub large_text: String,
    pub button_url: Option<String>,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Set(Payload),
    Clear,
}

fn clip(s: &str, max: usize) -> String {
    let t = s.trim();
    let mut out: String = t.chars().take(max).collect();
    // Discord rejects 1-character strings.
    if out.chars().count() < 2 {
        out.push('\u{2009}');
        if out.chars().count() < 2 {
            out.push('\u{2009}');
        }
    }
    out
}

fn valid_video_id(id: &str) -> bool {
    (6..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// HTTPS artwork only, no credentials or signed/expiring query parameters (22.2). Resizes the
/// usual `=wNNN-hNNN-…` thumbnail suffix to a 512 px square. `None` -> no picture is sent.
pub fn safe_artwork(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    if u.scheme() != "https" || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    for (k, _) in u.query_pairs() {
        let k = k.to_ascii_lowercase();
        if ["sig", "token", "key", "cookie", "auth", "session", "expire", "signature"].iter().any(|p| k.contains(p)) {
            return None;
        }
    }
    let mut s = u.to_string();
    if let Some(i) = s.rfind('=') {
        let tail = &s[i + 1..];
        let mut parts = tail.split('-');
        let is_dim = |p: Option<&str>, c: char| p.is_some_and(|p| p.starts_with(c) && p[1..].parse::<u32>().is_ok());
        if is_dim(parts.next(), 'w') && is_dim(parts.next(), 'h') {
            s.truncate(i + 1);
            s.push_str("w512-h512-l90-rj");
        }
    }
    (s.len() <= MAX_URL).then_some(s)
}

/// Build the activity for one observation at wall-clock `now_ms` (22.2, 22.3).
pub fn build_payload(i: &Input, now_ms: i64) -> Payload {
    let t = &i.track;
    let (state, start_ms, end_ms) = match i.play {
        Play::Playing => {
            let start = now_ms - i.position_ms as i64;
            let end = match t.duration_ms {
                Some(d) if d > 0 && i.position_ms <= d + 1000 => Some(start + d as i64),
                _ => None, // unknown/invalid duration: omit what cannot be represented accurately
            };
            (clip(&t.artist, MAX_TEXT), Some(start), end)
        }
        // A paused song is never shown (`Machine::desired`).
        Play::Paused | Play::Buffering => (clip(&t.artist, MAX_TEXT), None, None),
    };
    Payload {
        details: clip(&t.title, MAX_TEXT),
        state,
        large_image: t.cover_url.as_deref().and_then(safe_artwork),
        large_text: clip(t.album.as_deref().filter(|a| !a.trim().is_empty()).unwrap_or("YouTube Music"), MAX_TEXT),
        button_url: valid_video_id(&t.video_id).then(|| format!("https://music.youtube.com/watch?v={}", t.video_id)),
        start_ms,
        end_ms,
    }
}

fn near(a: Option<i64>, b: Option<i64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() <= SEEK_TOLERANCE_MS,
        _ => false,
    }
}

/// Identical for presence purposes: same text/art/button and timestamps within jitter.
fn same(a: &Payload, b: &Payload) -> bool {
    a.details == b.details
        && a.state == b.state
        && a.large_image == b.large_image
        && a.large_text == b.large_text
        && a.button_url == b.button_url
        && near(a.start_ms, b.start_ms)
        && near(a.end_ms, b.end_ms)
}

/// Pure presence state machine. Time is injected; it never sleeps and never does I/O.
#[derive(Debug, Default)]
pub struct Machine {
    enabled: bool,
    /// Only publish once something has actually played in this process: a restored, paused
    /// session must not announce itself at launch.
    armed: bool,
    last_seq: u64,
    current: Option<Input>,
    /// What Discord currently shows (`None` = nothing / cleared).
    sent: Option<Payload>,
}

impl Machine {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, ..Default::default() }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// New observation of the player (`None` = playback stopped / nothing loaded).
    /// Events older than one already applied are rejected (a skip can never be undone by a late event).
    pub fn on_state(&mut self, seq: u64, input: Option<Input>, now_ms: i64) -> Option<Action> {
        if seq < self.last_seq {
            return None;
        }
        self.last_seq = seq;
        if input.as_ref().is_some_and(|c| c.play == Play::Playing) {
            self.armed = true;
        }
        self.current = input;
        self.reconcile(now_ms)
    }

    /// Enable/disable the integration. Disabling always asks for a clear.
    pub fn set_enabled(&mut self, on: bool, now_ms: i64) -> Option<Action> {
        self.enabled = on;
        if on {
            self.reconcile(now_ms)
        } else {
            self.sent = None;
            Some(Action::Clear)
        }
    }

    /// A (re)connection to Discord was established: publish the current valid state again.
    pub fn on_reconnected(&mut self, now_ms: i64) -> Option<Action> {
        self.sent = None;
        self.reconcile(now_ms)
    }

    /// The pipe broke; Discord no longer shows anything we can rely on.
    pub fn on_disconnected(&mut self) {
        self.sent = None;
    }

    /// What the profile should show: nothing while paused (owner, 2026-12-22; before, a paused song stayed for five minutes).
    fn desired(&self, now_ms: i64) -> Option<Payload> {
        let c = self.current.as_ref().filter(|c| self.enabled && self.armed && c.play != Play::Paused)?;
        Some(build_payload(c, now_ms))
    }

    fn reconcile(&mut self, now_ms: i64) -> Option<Action> {
        match (self.desired(now_ms), &self.sent) {
            (None, None) => None,
            (None, Some(_)) => {
                self.sent = None;
                Some(Action::Clear)
            }
            (Some(p), None) => {
                self.sent = Some(p.clone());
                Some(Action::Set(p))
            }
            (Some(p), Some(old)) => {
                if same(&p, old) {
                    None
                } else {
                    self.sent = Some(p.clone());
                    Some(Action::Set(p))
                }
            }
        }
    }
}

/// Bounded exponential backoff for reconnects: 2 s, 4 s, ... capped at 60 s.
#[derive(Debug, Default, Clone, Copy)]
pub struct Backoff {
    attempt: u32,
}

impl Backoff {
    pub fn next_delay(&mut self) -> Duration {
        let d = Duration::from_secs(2u64 << self.attempt.min(5)).min(Duration::from_secs(60));
        self.attempt = self.attempt.saturating_add(1);
        d
    }
    pub fn reset(&mut self) {
        self.attempt = 0;
    }
}

/// Map the controller's real state to a presence observation.
pub fn input_from_state(seq: u64, st: &PlayerState) -> Option<Input> {
    let t = st.track.as_ref()?;
    let play = match st.status {
        Status::Playing => Play::Playing,
        Status::Paused => Play::Paused,
        Status::Buffering | Status::Seeking | Status::Loading | Status::Resolving | Status::Recovering => Play::Buffering,
        Status::Idle | Status::Ended | Status::Stopped | Status::Failed => return None,
    };
    Some(Input {
        seq,
        entry_id: st.entry_id?,
        track: TrackInfo {
            video_id: t.id.clone(),
            title: t.title.clone(),
            artist: t.artist_name.clone(),
            album: t.album_title.clone(),
            cover_url: t.cover_url.clone(),
            duration_ms: st.duration_ms,
        },
        play,
        position_ms: st.position_ms,
    })
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------
// Connection worker
// ---------------------------------------------------------------------------------------

/// Shown as the subtle indicator in the playback bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RpcStatus {
    Disabled = 0,
    NoAppId = 1,
    Disconnected = 2,
    Connected = 3,
}

impl RpcStatus {
    pub fn label(self) -> &'static str {
        match self {
            RpcStatus::Disabled => "disabled",
            RpcStatus::NoAppId => "no_app_id",
            RpcStatus::Disconnected => "disconnected",
            RpcStatus::Connected => "connected",
        }
    }
    fn from_u8(v: u8) -> Self {
        match v {
            1 => RpcStatus::NoAppId,
            2 => RpcStatus::Disconnected,
            3 => RpcStatus::Connected,
            _ => RpcStatus::Disabled,
        }
    }
}

enum Msg {
    State(u64, Option<Input>),
    Enable(bool),
    AppId(String),
    Shutdown(Sender<()>),
}

#[derive(Clone)]
pub struct DiscordHandle {
    tx: Sender<Msg>,
    status: Arc<AtomicU8>,
}

impl DiscordHandle {
    pub fn status(&self) -> RpcStatus {
        RpcStatus::from_u8(self.status.load(Ordering::Relaxed))
    }
    pub fn state(&self, seq: u64, input: Option<Input>) {
        let _ = self.tx.send(Msg::State(seq, input));
    }
    pub fn set_enabled(&self, on: bool) {
        let _ = self.tx.send(Msg::Enable(on));
    }
    pub fn set_app_id(&self, id: String) {
        let _ = self.tx.send(Msg::AppId(id));
    }
    /// Clears the activity and closes the pipe; waits briefly so exit leaves nothing behind.
    pub fn shutdown(&self) {
        let (t, r) = mpsc::channel();
        if self.tx.send(Msg::Shutdown(t)).is_ok() {
            let _ = r.recv_timeout(Duration::from_secs(2));
        }
    }
}

#[cfg(windows)]
mod ipc {
    use discord_rich_presence::activity::{Activity, ActivityType, Assets, Button, StatusDisplayType, Timestamps};
    use discord_rich_presence::error::Error;
    use discord_rich_presence::DiscordIpc;
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Own `DiscordIpc` implementation over Windows named pipes (the crate's client cannot try the
    /// next pipe when the first one does not answer, nor time out).
    pub struct Client {
        id: String,
        socket: Option<File>,
    }

    impl Client {
        pub fn new(id: &str) -> Self {
            Self { id: id.to_string(), socket: None }
        }

        fn open(i: u32) -> Option<File> {
            OpenOptions::new().access_mode(0x3).open(format!(r"\\?\pipe\discord-ipc-{i}")).ok()
        }

        /// Handshake that only succeeds on a READY dispatch. The crate's own `send_handshake`
        /// discards the reply, so a rejected application id would look "connected".
        fn handshake(&mut self) -> Result<(), Error> {
            self.send(serde_json::json!({ "v": 1, "client_id": self.id }), 0)?;
            let (op, v) = self.recv()?;
            if op == 1 && v.get("evt").and_then(|e| e.as_str()) == Some("READY") {
                Ok(())
            } else {
                Err(Error::IPCConnectionFailed)
            }
        }

        fn raw(&self) -> Option<isize> {
            self.socket.as_ref().map(|f| f.as_raw_handle() as isize)
        }
    }

    /// Run a blocking pipe operation with a deadline. Named-pipe reads have no timeout and Discord
    /// can keep a pipe open without answering, which would wedge the worker (no disable, no exit).
    /// On timeout the pending I/O is cancelled, which unblocks the helper thread and drops the client.
    pub fn timed<R: Send + 'static>(mut c: Client, d: Duration, f: impl FnOnce(&mut Client) -> R + Send + 'static) -> Option<(Client, R)> {
        let raw = c.raw();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("discord-io".into()).spawn(move || {
            let r = f(&mut c);
            let _ = tx.send((c, r));
        });
        if spawned.is_err() {
            return None;
        }
        match rx.recv_timeout(d) {
            Ok(v) => Some(v),
            Err(_) => {
                if let Some(h) = raw {
                    unsafe {
                        let _ = windows::Win32::System::IO::CancelIoEx(windows::Win32::Foundation::HANDLE(h as *mut std::ffi::c_void), None);
                    }
                }
                None
            }
        }
    }

    /// Try every existing `discord-ipc-N` until one completes the handshake (22.1: discover, do
    /// not assume index 0; `DiscordIpcClient` stops at the first pipe that merely opens).
    pub fn connect_any(id: &str, per_try: Duration) -> Option<Client> {
        for i in 0..10 {
            let Some(f) = Client::open(i) else { continue };
            let mut c = Client::new(id);
            c.socket = Some(f);
            if let Some((c, Ok(()))) = timed(c, per_try, |c| c.handshake()) {
                return Some(c);
            }
        }
        None
    }

    impl DiscordIpc for Client {
        fn connect_ipc(&mut self) -> Result<(), Error> {
            Err(Error::IPCConnectionFailed) // unused: `connect_any` drives connection
        }
        fn write(&mut self, data: &[u8]) -> Result<(), Error> {
            self.socket.as_mut().ok_or(Error::NotConnected)?.write_all(data).map_err(Error::WriteError)
        }
        fn read(&mut self, buffer: &mut [u8]) -> Result<(), Error> {
            self.socket.as_mut().ok_or(Error::NotConnected)?.read_exact(buffer).map_err(Error::ReadError)
        }
        fn close(&mut self) -> Result<(), Error> {
            let _ = self.send(serde_json::json!({}), 2);
            if let Some(s) = self.socket.as_mut() {
                let _ = s.flush();
            }
            self.socket = None;
            Ok(())
        }
        fn get_client_id(&self) -> &str {
            &self.id
        }
    }

    pub fn to_activity(p: &super::Payload) -> Activity<'_> {
        let mut a = Activity::new()
            .activity_type(ActivityType::Listening)
            // The short line under the name in Discord's lists: the artist (owner, 2026-12-22). The card shows both.
            .status_display_type(StatusDisplayType::State)
            .details(p.details.as_str())
            .state(p.state.as_str());
        if let Some(i) = &p.large_image {
            a = a.assets(Assets::new().large_image(i.as_str()).large_text(p.large_text.as_str()));
        }
        if let Some(u) = &p.button_url {
            a = a.buttons(vec![Button::new("Listen on YouTube Music", u.as_str())]);
        }
        if p.start_ms.is_some() || p.end_ms.is_some() {
            let mut t = Timestamps::new();
            if let Some(s) = p.start_ms {
                t = t.start(s);
            }
            if let Some(e) = p.end_ms {
                t = t.end(e);
            }
            a = a.timestamps(t);
        }
        a
    }

    pub fn send(c: &mut Client, a: &super::Action) -> Result<(), Error> {
        match a {
            super::Action::Set(p) => c.set_activity(to_activity(p)),
            super::Action::Clear => c.clear_activity(),
        }
    }
}

const IO_TIMEOUT: Duration = Duration::from_secs(3);

/// Best-effort: clear the activity and close the pipe within a short deadline.
#[cfg(windows)]
fn close_client(c: ipc::Client) {
    let _ = ipc::timed(c, Duration::from_secs(1), |c| {
        let _ = ipc::send(c, &Action::Clear);
        let _ = discord_rich_presence::DiscordIpc::close(c);
    });
}

/// Start the worker thread. `on_status` is called (from the worker) whenever the indicator changes.
#[cfg(windows)]
pub fn spawn(app_id: String, enabled: bool, on_status: impl Fn(RpcStatus) + Send + 'static) -> DiscordHandle {
    let (tx, rx) = mpsc::channel::<Msg>();
    let status = Arc::new(AtomicU8::new(RpcStatus::Disabled as u8));
    let st = status.clone();
    let _ = std::thread::Builder::new().name("discord-rpc".into()).spawn(move || {
        let mut app_id = app_id;
        let mut machine = Machine::new(enabled);
        let mut client: Option<ipc::Client> = None;
        let mut backoff = Backoff::default();
        let mut next_connect = Instant::now();
        let mut pending: Option<Action> = None;
        let mut last_send = Instant::now() - MIN_SEND_INTERVAL;
        let mut shown = RpcStatus::Disabled;
        let set_status = |s: RpcStatus, shown: &mut RpcStatus| {
            if *shown != s {
                *shown = s;
                st.store(s as u8, Ordering::Relaxed);
                on_status(s);
            }
        };
        loop {
            let now = Instant::now();
            // Next wake-up: throttled send, reconnect attempt. Otherwise sleep until a message.
            let mut wake: Option<Instant> = None;
            fn note(t: Instant, wake: &mut Option<Instant>) {
                *wake = Some(wake.map_or(t, |w| w.min(t)));
            }
            if pending.is_some() && client.is_some() {
                note(last_send + MIN_SEND_INTERVAL, &mut wake);
            }
            if machine.enabled() && client.is_none() && !app_id.is_empty() {
                note(next_connect, &mut wake);
            }
            let msg = match wake {
                Some(t) => rx.recv_timeout(t.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let mut action = None;
            match msg {
                Ok(Msg::State(seq, input)) => action = machine.on_state(seq, input, now_ms()),
                Ok(Msg::Enable(on)) => {
                    action = machine.set_enabled(on, now_ms());
                    if !on {
                        if let Some(c) = client.take() {
                            close_client(c);
                        }
                        pending = None;
                        action = None;
                        backoff.reset();
                    } else {
                        next_connect = Instant::now();
                    }
                }
                Ok(Msg::AppId(id)) => {
                    if id != app_id {
                        app_id = id;
                        if let Some(c) = client.take() {
                            close_client(c);
                        }
                        machine.on_disconnected();
                        backoff.reset();
                        next_connect = Instant::now();
                    }
                }
                Ok(Msg::Shutdown(done)) => {
                    if let Some(c) = client.take() {
                        close_client(c);
                    }
                    let _ = done.send(());
                    return;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if let Some(a) = action {
                pending = Some(a);
            }
            if machine.enabled() && client.is_none() && !app_id.is_empty() && Instant::now() >= next_connect {
                match ipc::connect_any(&app_id, IO_TIMEOUT) {
                    Some(c) => {
                        client = Some(c);
                        backoff.reset();
                        pending = machine.on_reconnected(now_ms());
                    }
                    None => next_connect = Instant::now() + backoff.next_delay(),
                }
            }
            if pending.is_some() && client.is_some() && last_send.elapsed() >= MIN_SEND_INTERVAL {
                last_send = Instant::now();
                let (a, c) = (pending.take().unwrap(), client.take().unwrap());
                match ipc::timed(c, IO_TIMEOUT, move |c| ipc::send(c, &a)) {
                    Some((c, Ok(()))) => client = Some(c),
                    _ => {
                        // Broken pipe / Discord restarted / no answer: reconnect with backoff, then republish.
                        machine.on_disconnected();
                        next_connect = Instant::now() + backoff.next_delay();
                    }
                }
            }
            let s = if !machine.enabled() {
                RpcStatus::Disabled
            } else if app_id.is_empty() {
                RpcStatus::NoAppId
            } else if client.is_some() {
                RpcStatus::Connected
            } else {
                RpcStatus::Disconnected
            };
            set_status(s, &mut shown);
        }
    });
    DiscordHandle { tx, status }
}

// ---------------------------------------------------------------------------------------
// Tests (spec 32.8): pure logic only; real IPC needs a running Discord client.
// ---------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_700_000_000_000;

    fn track(dur: Option<u64>) -> TrackInfo {
        TrackInfo {
            video_id: "dQw4w9WgXcQ".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: Some("Album".into()),
            cover_url: Some("https://lh3.googleusercontent.com/abc=w120-h120-l90-rj".into()),
            duration_ms: dur,
        }
    }

    fn input(seq: u64, entry: u64, play: Play, pos: u64, dur: Option<u64>) -> Input {
        Input { seq, entry_id: entry, track: track(dur), play, position_ms: pos }
    }

    fn set(a: Option<Action>) -> Payload {
        match a {
            Some(Action::Set(p)) => p,
            other => panic!("expected Set, got {other:?}"),
        }
    }

    #[test]
    fn playing_timestamps_use_actual_position() {
        let p = build_payload(&input(1, 1, Play::Playing, 42_000, Some(200_000)), T0);
        assert_eq!(p.start_ms, Some(T0 - 42_000));
        assert_eq!(p.end_ms, Some(T0 - 42_000 + 200_000));
        assert_eq!(p.details, "Song");
        assert_eq!(p.state, "Artist");
        assert_eq!(p.large_text, "Album");
        assert_eq!(p.button_url.as_deref(), Some("https://music.youtube.com/watch?v=dQw4w9WgXcQ"));
        assert_eq!(p.large_image.as_deref().unwrap(), "https://lh3.googleusercontent.com/abc=w512-h512-l90-rj");
    }

    #[test]
    fn buffering_payload_has_no_timestamps() {
        let p = build_payload(&input(1, 1, Play::Buffering, 5_000, Some(200_000)), T0);
        assert_eq!((p.start_ms, p.end_ms), (None, None));
        assert_eq!(p.state, "Artist");
    }

    #[test]
    fn unknown_or_invalid_duration_omits_end_only() {
        for d in [None, Some(0), Some(10_000)] {
            let p = build_payload(&input(1, 1, Play::Playing, 60_000, d), T0);
            assert_eq!(p.end_ms, None, "{d:?}");
            assert_eq!(p.start_ms, Some(T0 - 60_000));
        }
    }

    #[test]
    fn long_text_is_clipped_and_short_text_padded() {
        let mut i = input(1, 1, Play::Playing, 0, None);
        i.track.title = "x".repeat(400);
        i.track.artist = "a".into();
        let p = build_payload(&i, T0);
        assert_eq!(p.details.chars().count(), 128);
        assert!(p.state.chars().count() >= 2);
    }

    #[test]
    fn unsafe_artwork_falls_back() {
        for u in [
            "http://lh3.googleusercontent.com/a=w1-h1",
            "https://user:pw@example.com/a.jpg",
            "https://example.com/a.jpg?sig=abc",
            "https://example.com/a.jpg?token=abc",
            "not a url",
        ] {
            assert_eq!(safe_artwork(u), None, "{u}");
        }
        let mut i = input(1, 1, Play::Playing, 0, None);
        i.track.cover_url = Some("https://example.com/a.jpg?auth=1".into());
        assert_eq!(build_payload(&i, T0).large_image, None);
        i.track.cover_url = None;
        assert_eq!(build_payload(&i, T0).large_image, None);
    }

    #[test]
    fn a_typed_id_wins_over_the_built_in_one() {
        assert_eq!(app_id(None), APP_ID);
        assert_eq!(app_id(Some(" ".into())), APP_ID);
        assert_eq!(app_id(Some("123".into())), "123");
        assert!(APP_ID.bytes().all(|b| b.is_ascii_digit()));
    }

    #[test]
    fn bad_video_id_drops_button() {
        let mut i = input(1, 1, Play::Playing, 0, None);
        i.track.video_id = "a b".into();
        assert_eq!(build_payload(&i, T0).button_url, None);
    }

    fn armed(m: &mut Machine) {
        let _ = m.on_state(1, Some(input(1, 1, Play::Playing, 0, Some(200_000))), T0);
    }

    #[test]
    fn restored_paused_session_does_not_publish_until_played() {
        let mut m = Machine::new(true);
        assert_eq!(m.on_state(1, Some(input(1, 1, Play::Paused, 30_000, Some(200_000))), T0), None);
        assert!(m.on_state(2, Some(input(2, 1, Play::Playing, 30_000, Some(200_000))), T0 + 100).is_some());
    }

    #[test]
    fn identical_state_is_deduplicated_and_jitter_ignored() {
        let mut m = Machine::new(true);
        assert!(m.on_state(1, Some(input(1, 1, Play::Playing, 0, Some(200_000))), T0).is_some());
        // 1 s later the position advanced by ~1 s: same start timestamp, nothing to send
        assert_eq!(m.on_state(2, Some(input(2, 1, Play::Playing, 1_000, Some(200_000))), T0 + 1_000), None);
        assert_eq!(m.on_state(3, Some(input(3, 1, Play::Playing, 1_300, Some(200_000))), T0 + 1_000), None);
    }

    #[test]
    fn pause_resume_and_seek_recalculate() {
        let mut m = Machine::new(true);
        armed(&mut m);
        assert_eq!(m.on_state(2, Some(input(2, 1, Play::Paused, 10_000, Some(200_000))), T0 + 10_000), Some(Action::Clear));
        let resumed = set(m.on_state(3, Some(input(3, 1, Play::Playing, 10_000, Some(200_000))), T0 + 20_000));
        assert_eq!(resumed.start_ms, Some(T0 + 20_000 - 10_000));
        // seek forward 60 s
        let seeked = set(m.on_state(4, Some(input(4, 1, Play::Playing, 70_000, Some(200_000))), T0 + 21_000));
        assert_eq!(seeked.start_ms, Some(T0 + 21_000 - 70_000));
        assert_eq!(seeked.end_ms, Some(T0 + 21_000 - 70_000 + 200_000));
        // buffering removes timestamps
        let buf = set(m.on_state(5, Some(input(5, 1, Play::Buffering, 70_500, Some(200_000))), T0 + 21_500));
        assert_eq!(buf.start_ms, None);
    }

    #[test]
    fn a_paused_song_is_never_shown() {
        let mut m = Machine::new(true);
        armed(&mut m);
        assert_eq!(m.on_state(2, Some(input(2, 1, Play::Paused, 5_000, Some(200_000))), T0 + 5_000), Some(Action::Clear));
        // Seeking, skipping or a new connection while paused does not bring it back.
        assert_eq!(m.on_state(3, Some(input(3, 1, Play::Paused, 90_000, Some(200_000))), T0 + 6_000), None);
        assert_eq!(m.on_state(4, Some(input(4, 2, Play::Paused, 0, Some(200_000))), T0 + 7_000), None);
        m.on_disconnected();
        assert_eq!(m.on_reconnected(T0 + 8_000), None);
        assert!(m.on_state(5, Some(input(5, 2, Play::Playing, 0, Some(200_000))), T0 + 9_000).is_some());
    }

    #[test]
    fn stop_clears_and_stale_events_are_rejected() {
        let mut m = Machine::new(true);
        armed(&mut m);
        let mut next = input(10, 2, Play::Playing, 0, Some(100_000));
        next.track.title = "Other".into();
        let b = set(m.on_state(10, Some(next), T0 + 5));
        assert_eq!(b.details, "Other");
        // a late event from the previous track (lower seq) must not replace the skip
        assert_eq!(m.on_state(9, Some(input(9, 1, Play::Playing, 99_000, Some(200_000))), T0 + 6), None);
        assert_eq!(m.on_state(11, None, T0 + 7), Some(Action::Clear));
        assert_eq!(m.on_state(12, None, T0 + 8), None);
    }

    #[test]
    fn disabling_clears_and_enabling_republishes() {
        let mut m = Machine::new(true);
        armed(&mut m);
        assert_eq!(m.set_enabled(false, T0 + 1), Some(Action::Clear));
        assert_eq!(m.on_state(2, Some(input(2, 1, Play::Playing, 1_000, Some(200_000))), T0 + 2), None);
        assert!(m.set_enabled(true, T0 + 3).is_some());
    }

    #[test]
    fn reconnect_republishes_current_state() {
        let mut m = Machine::new(true);
        armed(&mut m);
        m.on_disconnected();
        let p = set(m.on_reconnected(T0 + 30_000));
        assert_eq!(p.details, "Song");
        assert!(p.start_ms.is_some());
    }

    #[test]
    fn backoff_is_bounded() {
        let mut b = Backoff::default();
        let d: Vec<u64> = (0..9).map(|_| b.next_delay().as_secs()).collect();
        assert_eq!(d, vec![2, 4, 8, 16, 32, 60, 60, 60, 60]);
        b.reset();
        assert_eq!(b.next_delay().as_secs(), 2);
    }
}
