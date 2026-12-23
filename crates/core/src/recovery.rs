//! Bounded mid-playback recovery (8.3, 8.4): max two attempts per failure episode,
//! generation-guarded so stale async results never act on a skipped/stopped track.

use crate::client_policy::PlayerClient;
use crate::models::{QualityPreset, QueueEntryId};
use crate::resolver::{FailureKind, PlayerSource, ResolveRequest, Resolver};
use crate::service::Session;
use crate::stream::{CodecSupport, ResolvedAudioSource};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Playback generation. The queue bumps it whenever the current entry changes,
/// is removed, or playback stops; recovery/prefetch results from older generations are dropped.
#[derive(Clone, Default)]
pub struct GenerationHandle(Arc<AtomicU64>);

impl GenerationHandle {
    pub fn current(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    pub fn bump(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
}

pub const MAX_ATTEMPTS: u32 = 2;
/// Playback must advance this far past the reload point before the retry budget resets.
pub const PROGRESS_RESET_MS: u64 = 5_000;
/// After this many entries in a row fail unrecoverably, stop instead of draining the queue.
pub const MAX_CONSECUTIVE_FAILED_ENTRIES: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterFailure {
    Advance,
    Stop,
    /// Keep the session; wait for connectivity or an explicit user action.
    WaitForConnectivity,
}

#[derive(Debug, Clone)]
pub struct FailureReport {
    pub entry: QueueEntryId,
    pub track_id: String,
    pub generation: u64,
    pub position_ms: u64,
    pub kind: FailureKind,
    pub failed_client: Option<PlayerClient>,
    pub itag: Option<u32>,
    pub session: Session,
    pub preset: QualityPreset,
    pub support: CodecSupport,
}

#[derive(Debug)]
pub enum RecoveryOutcome {
    /// Reload `source`, seek to `seek_ms`, then play only if `resume`.
    Reload { source: ResolvedAudioSource, seek_ms: u64, resume: bool, attempt: u32 },
    /// Generation changed (skip/stop/queue change): do nothing.
    Stale,
    Ignored,
    WaitForConnectivity,
    NotRecoverable { kind: FailureKind, after: AfterFailure },
    Exhausted { last: FailureKind, after: AfterFailure },
}

struct Episode {
    entry: QueueEntryId,
    generation: u64,
    attempts: u32,
    /// Position of the latest reload; progress is measured from here.
    reload_pos: u64,
}

#[derive(Default)]
struct State {
    episode: Option<Episode>,
    consecutive_failed: u32,
    playing: bool,
    seek_override: Option<u64>,
}

pub struct RecoveryController<P: PlayerSource> {
    resolver: Arc<Resolver<P>>,
    gen: GenerationHandle,
    st: Mutex<State>,
    token_refresh: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl<P: PlayerSource> RecoveryController<P> {
    pub fn new(resolver: Arc<Resolver<P>>, gen: GenerationHandle) -> Self {
        Self { resolver, gen, st: Mutex::new(State { playing: true, ..Default::default() }), token_refresh: Mutex::new(None) }
    }

    /// Hook called on recovery attempt 1 to drop cached PO-token context.
    pub fn set_token_refresh(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.token_refresh.lock().unwrap() = Some(Box::new(f));
    }

    /// User intent: whether playback should continue after a reload.
    pub fn set_playing(&self, playing: bool) {
        self.st.lock().unwrap().playing = playing;
    }

    /// User seek while recovery may be pending: the latest position wins.
    pub fn note_seek(&self, ms: u64) {
        self.st.lock().unwrap().seek_override = Some(ms);
    }

    /// Clear the episode and failure streak once playback really advanced past the reload point.
    /// `client` is the player client of the playing descriptor; verified progress resets its 403 streak.
    pub fn note_position(&self, entry: QueueEntryId, generation: u64, position_ms: u64, client: Option<PlayerClient>) {
        if let (Some(c), true) = (client, position_ms >= PROGRESS_RESET_MS) {
            self.resolver.health().record_success(c);
        }
        let mut s = self.st.lock().unwrap();
        let clear = matches!(&s.episode, Some(e) if e.entry == entry && e.generation == generation
            && position_ms >= e.reload_pos + PROGRESS_RESET_MS);
        if clear {
            s.episode = None;
            s.consecutive_failed = 0;
        } else if s.episode.is_none() && position_ms >= PROGRESS_RESET_MS {
            s.consecutive_failed = 0;
        }
    }

    /// Explicit user action or connectivity regained: start with a fresh budget.
    pub fn reset_episode(&self) {
        let mut s = self.st.lock().unwrap();
        s.episode = None;
    }

    fn after(&self, kind: FailureKind, s: &mut State) -> AfterFailure {
        if kind.is_connectivity() {
            return AfterFailure::WaitForConnectivity;
        }
        s.consecutive_failed += 1;
        if s.consecutive_failed >= MAX_CONSECUTIVE_FAILED_ENTRIES { AfterFailure::Stop } else { AfterFailure::Advance }
    }

    pub async fn recover(&self, f: FailureReport) -> RecoveryOutcome {
        if f.generation != self.gen.current() {
            return RecoveryOutcome::Stale;
        }
        match f.kind {
            FailureKind::UserCancelled => return RecoveryOutcome::Ignored,
            k if k.is_connectivity() => return RecoveryOutcome::WaitForConnectivity,
            FailureKind::SessionInvalid
            | FailureKind::Unavailable
            | FailureKind::AccessRestricted
            | FailureKind::UnsupportedFormat
            | FailureKind::DecoderFailure => {
                let after = self.after(f.kind, &mut self.st.lock().unwrap());
                return RecoveryOutcome::NotRecoverable { kind: f.kind, after };
            }
            _ => {}
        }
        if f.kind == FailureKind::Http403 {
            if let Some(c) = f.failed_client {
                self.resolver.health().record_403(c);
            }
        }
        {
            let mut s = self.st.lock().unwrap();
            let same = matches!(&s.episode, Some(e) if e.entry == f.entry && e.generation == f.generation);
            if !same {
                s.episode = Some(Episode { entry: f.entry, generation: f.generation, attempts: 0, reload_pos: f.position_ms });
                s.seek_override = None;
            }
        }
        let mut last = f.kind;
        loop {
            let attempt = {
                let mut s = self.st.lock().unwrap();
                let e = s.episode.as_mut().expect("episode set");
                if e.attempts >= MAX_ATTEMPTS {
                    let after = self.after(last, &mut s);
                    return RecoveryOutcome::Exhausted { last, after };
                }
                e.attempts += 1;
                e.attempts
            };
            if attempt == 1 || f.kind == FailureKind::TokenProvisioning {
                if let Some(h) = self.token_refresh.lock().unwrap().as_ref() {
                    h();
                }
            }
            let mut req = ResolveRequest::new(&f.track_id, f.session.authenticated, f.preset);
            req.support = f.support;
            req.prefer_itag = f.itag;
            if attempt >= 2 {
                req.avoid_client = f.failed_client;
            }
            let res = self.resolver.resolve(&req).await;
            if f.generation != self.gen.current() {
                return RecoveryOutcome::Stale;
            }
            match res {
                Ok(source) => {
                    let mut s = self.st.lock().unwrap();
                    let seek_ms = s.seek_override.take().unwrap_or(f.position_ms);
                    let resume = s.playing;
                    if let Some(e) = s.episode.as_mut() {
                        e.reload_pos = seek_ms;
                    }
                    return RecoveryOutcome::Reload { source, seek_ms, resume, attempt };
                }
                Err(e) if e.kind.is_connectivity() => {
                    // Outage: refund the attempt and keep the session.
                    if let Some(ep) = self.st.lock().unwrap().episode.as_mut() {
                        ep.attempts -= 1;
                    }
                    return RecoveryOutcome::WaitForConnectivity;
                }
                Err(e) if matches!(e.kind, FailureKind::SessionInvalid | FailureKind::AccessRestricted | FailureKind::Unavailable) => {
                    let after = self.after(e.kind, &mut self.st.lock().unwrap());
                    return RecoveryOutcome::NotRecoverable { kind: e.kind, after };
                }
                Err(e) => {
                    last = e.kind;
                    if e.kind == FailureKind::NoClientAvailable {
                        let mut s = self.st.lock().unwrap();
                        if let Some(ep) = s.episode.as_mut() {
                            ep.attempts = MAX_ATTEMPTS;
                        }
                    }
                }
            }
        }
    }
}
