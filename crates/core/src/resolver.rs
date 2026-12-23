//! Stream resolution over a `PlayerSource` (RustyPipe adapter in prod, mock in tests),
//! failure classification (8.5), client rotation + health (7.3, 8.6), single-track
//! pre-resolution slot (8.2).

use crate::client_policy::{ClientHealth, ClientPolicy, PlayerClient};
use crate::clock::Clock;
use crate::models::{QualityPreset, QueueEntryId};
use crate::service::Session;
use crate::stream::*;
use std::sync::{Arc, Mutex};

/// Failure classes (8.5) plus `ClientRejected` (rotate client, no penalty)
/// and `NoClientAvailable` (all clients cooling down).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    ExpiredUrl,
    Http403,
    SessionInvalid,
    TokenProvisioning,
    Network,
    Timeout,
    UnsupportedFormat,
    Unavailable,
    AccessRestricted,
    DecoderFailure,
    InvalidCachedContent,
    UserCancelled,
    ClientRejected,
    NoClientAvailable,
}

impl FailureKind {
    /// Network-class failures never penalise clients or credentials.
    pub fn is_connectivity(self) -> bool {
        matches!(self, Self::Network | Self::Timeout)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("stream resolution failed: {kind:?}")]
pub struct ResolveError {
    pub kind: FailureKind,
}

pub struct RawPlayer {
    pub client: PlayerClient,
    pub streams: Vec<RawAudioStream>,
    pub duration_ms: Option<u64>,
    /// Unix seconds, from the player response.
    pub valid_until: Option<u64>,
}

#[allow(async_fn_in_trait)]
pub trait PlayerSource: Send + Sync {
    async fn fetch(&self, video_id: &str, client: PlayerClient, authed: bool) -> Result<RawPlayer, FailureKind>;
    /// Video-only streams for `video_id` from one client (v0.3.0). Default: none, so existing sources and fakes are unchanged.
    async fn fetch_video(&self, _video_id: &str, _client: PlayerClient, _authed: bool) -> Result<Vec<crate::video::RawVideoStream>, FailureKind> {
        Err(FailureKind::ClientRejected)
    }
    /// The web client can play with the account itself, so it goes first. Default: no, so existing sources and fakes are unchanged.
    fn plays_signed_in(&self, _authed: bool) -> bool {
        false
    }
}

pub type SolveFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, FailureKind>> + Send + 'a>>;

/// Unscrambles the links of a signed-in reply. See `player_js.rs`; without one, nothing changes.
pub trait LinkSolver: Send + Sync {
    /// Version stamp of the player script in use. The player request has to state it.
    fn timestamp(&self) -> SolveFuture<'_, u32>;
    /// `(signature, n)` pairs in, usable values out, same order. Empty values stay empty.
    fn solve(&self, pairs: Vec<(String, String)>) -> SolveFuture<'_, Vec<(String, String)>>;
    /// Confirm that the end of a file can be read: a restricted link serves its beginning and refuses the rest.
    fn check(&self, url: String, content_length: u64) -> SolveFuture<'_, ()>;
}

#[derive(Debug, Clone)]
pub struct ResolveRequest {
    pub track_id: String,
    pub authed: bool,
    pub preset: QualityPreset,
    pub support: CodecSupport,
    /// Retain the previous format when still eligible (recovery).
    pub prefer_itag: Option<u32>,
    /// Fallback attempt: skip the client that just failed.
    pub avoid_client: Option<PlayerClient>,
}

impl ResolveRequest {
    pub fn new(track_id: &str, authed: bool, preset: QualityPreset) -> Self {
        Self { track_id: track_id.into(), authed, preset, support: CodecSupport::default(), prefer_itag: None, avoid_client: None }
    }
}

pub struct Resolver<P: PlayerSource> {
    source: P,
    policy: ClientPolicy,
    health: ClientHealth,
    clock: Arc<dyn Clock>,
}

impl<P: PlayerSource> Resolver<P> {
    pub fn new(source: P, policy: ClientPolicy, clock: Arc<dyn Clock>) -> Self {
        Self { source, policy, health: ClientHealth::new(clock.clone()), clock }
    }
    pub fn source(&self) -> &P {
        &self.source
    }
    pub fn health(&self) -> &ClientHealth {
        &self.health
    }
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    fn order(&self, authed: bool) -> Vec<PlayerClient> {
        let mut order = self.policy.order();
        if self.source.plays_signed_in(authed) {
            order.retain(|c| *c != PlayerClient::Desktop);
            order.insert(0, PlayerClient::Desktop);
        }
        order
    }

    pub async fn resolve(&self, req: &ResolveRequest) -> Result<ResolvedAudioSource, ResolveError> {
        let mut last = ResolveError { kind: FailureKind::NoClientAvailable };
        for client in self.order(req.authed) {
            if Some(client) == req.avoid_client || !self.health.is_available(client) {
                continue;
            }
            match self.source.fetch(&req.track_id, client, req.authed).await {
                Ok(raw) => {
                    let Ok(s) = select_format(&raw.streams, req.preset, req.support, req.prefer_itag) else {
                        last = ResolveError { kind: FailureKind::UnsupportedFormat };
                        continue;
                    };
                    let Some(src) = build_source(&req.track_id, s, raw.client, raw.valid_until, self.clock.as_ref()) else {
                        last = ResolveError { kind: FailureKind::UnsupportedFormat };
                        continue;
                    };
                    return Ok(src);
                }
                Err(kind) => {
                    last = ResolveError { kind };
                    match kind {
                        FailureKind::Http403 => {
                            self.health.record_403(client);
                        }
                        // Stop immediately: rotating clients would not help or must not be tried.
                        FailureKind::Network
                        | FailureKind::Timeout
                        | FailureKind::SessionInvalid
                        | FailureKind::Unavailable
                        | FailureKind::AccessRestricted
                        | FailureKind::UserCancelled => return Err(last),
                        _ => {}
                    }
                }
            }
        }
        Err(last)
    }
}

impl<P: PlayerSource> Resolver<P> {
    /// Video-only streams for `video_id`, through the same client order, health (403 cooldown) and stop-conditions as audio
    /// resolution. A client that returns no usable video streams is skipped like a rejected one.
    pub async fn resolve_video(&self, video_id: &str, authed: bool) -> Result<Vec<crate::video::RawVideoStream>, ResolveError> {
        let mut last = ResolveError { kind: FailureKind::NoClientAvailable };
        for client in self.order(authed) {
            if !self.health.is_available(client) {
                continue;
            }
            match self.source.fetch_video(video_id, client, authed).await {
                Ok(v) if !v.is_empty() => return Ok(v),
                Ok(_) => last = ResolveError { kind: FailureKind::UnsupportedFormat },
                Err(kind) => {
                    last = ResolveError { kind };
                    match kind {
                        FailureKind::Http403 => {
                            self.health.record_403(client);
                        }
                        FailureKind::Network | FailureKind::Timeout | FailureKind::SessionInvalid | FailureKind::Unavailable | FailureKind::AccessRestricted | FailureKind::UserCancelled => return Err(last),
                        _ => {}
                    }
                }
            }
        }
        Err(last)
    }
}

// ---- pre-resolution (8.2) ------------------------------------------------------

/// Trigger at ~20 s remaining or 80 % progress, whichever comes first.
pub fn should_preresolve(position_ms: u64, duration_ms: Option<u64>) -> bool {
    let Some(d) = duration_ms.filter(|d| *d > 0) else { return false };
    let by_remaining = d.saturating_sub(20_000);
    let by_progress = d * 80 / 100;
    position_ms >= by_remaining.min(by_progress)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrefetchKey {
    pub entry: QueueEntryId,
    pub track_id: String,
    pub preset: QualityPreset,
    pub session: Session,
}

enum Slot {
    Idle,
    InFlight { key: PrefetchKey, token: u64 },
    Ready { key: PrefetchKey, source: ResolvedAudioSource },
    /// Failed once: not retried until invalidated.
    Failed { key: PrefetchKey },
}

pub struct PrefetchTicket {
    token: u64,
}

pub struct PrefetchSlot {
    inner: Mutex<(Slot, u64)>,
}

impl Default for PrefetchSlot {
    fn default() -> Self {
        Self { inner: Mutex::new((Slot::Idle, 0)) }
    }
}

impl PrefetchSlot {
    /// Claim the right to pre-resolve `key`. `None` if that key is already in flight, ready, or failed.
    pub fn claim(&self, key: &PrefetchKey) -> Option<PrefetchTicket> {
        let mut g = self.inner.lock().unwrap();
        let same = match &g.0 {
            Slot::InFlight { key: k, .. } | Slot::Ready { key: k, .. } | Slot::Failed { key: k } => k == key,
            Slot::Idle => false,
        };
        if same {
            return None;
        }
        g.1 += 1;
        let token = g.1;
        g.0 = Slot::InFlight { key: key.clone(), token };
        Some(PrefetchTicket { token })
    }

    /// Store the result only if the ticket is still current and `expected` still names the same next entry.
    pub fn complete(&self, t: PrefetchTicket, expected: Option<&PrefetchKey>, result: Option<ResolvedAudioSource>) -> bool {
        let mut g = self.inner.lock().unwrap();
        let key = match &g.0 {
            Slot::InFlight { key, token } if *token == t.token => key.clone(),
            _ => return false,
        };
        if expected != Some(&key) {
            g.0 = Slot::Idle;
            return false;
        }
        match result {
            Some(source) => {
                g.0 = Slot::Ready { key, source };
                true
            }
            None => {
                g.0 = Slot::Failed { key };
                false
            }
        }
    }

    /// Queue replaced/reordered/removed, shuffle or repeat changed, quality or account changed, stop.
    pub fn invalidate(&self) {
        let mut g = self.inner.lock().unwrap();
        g.1 += 1;
        g.0 = Slot::Idle;
    }

    /// Use the prefetched source if entry, quality, auth context and expiry all still hold.
    /// A mismatching key leaves the slot untouched; an expired source is dropped.
    pub fn take(&self, key: &PrefetchKey, clock: &dyn Clock) -> Option<ResolvedAudioSource> {
        let mut g = self.inner.lock().unwrap();
        match &g.0 {
            Slot::Ready { key: k, .. } if k == key => {}
            _ => return None,
        }
        match std::mem::replace(&mut g.0, Slot::Idle) {
            Slot::Ready { source, .. } if !source.needs_refresh(clock) => Some(source),
            _ => None,
        }
    }

    pub fn is_ready_for(&self, key: &PrefetchKey) -> bool {
        matches!(&self.inner.lock().unwrap().0, Slot::Ready { key: k, .. } if k == key)
    }
}

impl<P: PlayerSource> Resolver<P> {
    /// Pre-resolve exactly one entry. `expected` is re-evaluated after the await so a
    /// queue change during resolution discards the result.
    pub async fn prefetch(
        &self,
        slot: &PrefetchSlot,
        key: PrefetchKey,
        req: &ResolveRequest,
        expected: impl Fn() -> Option<PrefetchKey>,
    ) -> bool {
        let Some(ticket) = slot.claim(&key) else { return false };
        let res = self.resolve(req).await.ok();
        slot.complete(ticket, expected().as_ref(), res)
    }
}

// ---- RustyPipe adapter -----------------------------------------------------------

pub struct RustyPipePlayer {
    rp: rustypipe::client::RustyPipe,
    solver: std::sync::OnceLock<Arc<dyn LinkSolver>>,
}

impl RustyPipePlayer {
    pub fn new(rp: rustypipe::client::RustyPipe) -> Self {
        Self { rp, solver: std::sync::OnceLock::new() }
    }

    /// Enable signed-in playback. The first call wins.
    pub fn set_link_solver(&self, solver: Arc<dyn LinkSolver>) {
        let _ = self.solver.set(solver);
    }

    /// The account's own streams from YouTube Music, with usable links.
    async fn signed_in(&self, video_id: &str, kind: &str) -> Result<(serde_json::Value, Vec<(crate::signed_in::Scrambled, (String, String))>), FailureKind> {
        let solver = self.solver.get().ok_or(FailureKind::ClientRejected)?;
        let stamp = solver.timestamp().await?;
        let body = serde_json::json!({
            "videoId": video_id, "contentCheckOk": true, "racyCheckOk": true,
            "playbackContext": {"contentPlaybackContext": {"signatureTimestamp": stamp, "html5Preference": "HTML5_PREF_WANTS"}}
        });
        // Premium belongs to the account, whichever channel's library is shown: its first channel asks. Another one only when that fails.
        let first = self.signed_in_as(video_id, kind, &body, true).await;
        match first {
            Err(FailureKind::ClientRejected) if self.rp.user_auth_channel().is_some() => self.signed_in_as(video_id, kind, &body, false).await,
            r => r,
        }
    }
    async fn signed_in_as(&self, video_id: &str, kind: &str, body: &serde_json::Value, first: bool) -> Result<(serde_json::Value, Vec<(crate::signed_in::Scrambled, (String, String))>), FailureKind> {
        let solver = self.solver.get().ok_or(FailureKind::ClientRejected)?;
        let q = self.rp.query().authenticated();
        let q = if first { q.first_channel() } else { q };
        let text = q.raw(rustypipe::client::ClientType::DesktopMusic, "player", body).await.map_err(|e| match map_rp_error(e) {
            FailureKind::Unavailable => FailureKind::Unavailable,
            // Neither an account problem nor a refused or slow request may stop playback here: the other clients come next. When the
            // network really is down, they say so.
            _ => FailureKind::ClientRejected,
        })?;
        let reply: serde_json::Value = serde_json::from_str(&text).map_err(|_| FailureKind::ClientRejected)?;
        let streams = crate::signed_in::streams(&reply, kind)?;
        let solved = solver.solve(streams.iter().map(|s| s.pair.clone()).collect()).await?;
        if solved.len() != streams.len() {
            return Err(FailureKind::ClientRejected);
        }
        Ok((reply, streams.into_iter().zip(solved).collect()))
    }
}

/// Muxed progressive MP4 (itag 18/22): H.264 video + AAC audio.
fn muxed_mp4_aac(v: &rustypipe::model::VideoStream) -> bool {
    matches!(v.format, rustypipe::model::VideoFormat::Mp4) && v.drm_track_type.is_none() && !v.url.is_empty()
}

fn map_rp_error(e: rustypipe::error::Error) -> FailureKind {
    use rustypipe::error::{Error, ExtractionError as X, UnavailabilityReason as R};
    match e {
        Error::Http(m) => {
            let m = m.to_ascii_lowercase();
            if m.contains("timed out") || m.contains("timeout") { FailureKind::Timeout } else { FailureKind::Network }
        }
        Error::HttpStatus(403, _) => FailureKind::Http403,
        Error::HttpStatus(401, _) => FailureKind::SessionInvalid,
        Error::HttpStatus(404, _) => FailureKind::Unavailable,
        Error::HttpStatus(c, _) if c == 429 || c == 408 || c >= 500 => FailureKind::Network,
        Error::HttpStatus(..) => FailureKind::ClientRejected,
        Error::Auth(_) => FailureKind::SessionInvalid,
        Error::Extraction(X::Unavailable { reason, .. }) => match reason {
            R::Deleted | R::OfflineLivestream => FailureKind::Unavailable,
            R::UnsupportedClient | R::TryAgain | R::Unplayable => FailureKind::ClientRejected,
            _ => FailureKind::AccessRestricted,
        },
        Error::Extraction(X::NotFound { .. }) => FailureKind::Unavailable,
        Error::Extraction(X::Botguard(_)) => FailureKind::TokenProvisioning,
        Error::Extraction(_) | Error::Other(_) => FailureKind::ClientRejected,
    }
}

impl PlayerSource for RustyPipePlayer {
    fn plays_signed_in(&self, authed: bool) -> bool {
        authed && self.solver.get().is_some()
    }

    async fn fetch_video(&self, video_id: &str, client: PlayerClient, authed: bool) -> Result<Vec<crate::video::RawVideoStream>, FailureKind> {
        if client == PlayerClient::Desktop && self.plays_signed_in(authed) {
            let (_, streams) = self.signed_in(video_id, "video").await?;
            return Ok(streams.iter().filter_map(|(s, v)| s.video(v)).collect());
        }
        use crate::video::{RawVideoStream, VideoCodecKind};
        use rustypipe::model::VideoCodec;
        let ct = client.to_rustypipe();
        let mut q = self.rp.query();
        if authed && q.auth_enabled(ct) {
            q = q.authenticated();
        }
        let p = q.player_from_client(video_id, ct).await.map_err(map_rp_error)?;
        Ok(p.video_only_streams
            .iter()
            .filter(|v| v.drm_track_type.is_none() && !v.url.is_empty())
            .filter_map(|v| {
                let codec = match v.codec {
                    VideoCodec::Avc1 => VideoCodecKind::H264,
                    VideoCodec::Vp9 => VideoCodecKind::Vp9,
                    VideoCodec::Av01 => VideoCodecKind::Av1,
                    _ => return None,
                };
                Some(RawVideoStream { url: v.url.clone(), itag: v.itag, width: v.width, height: v.height, fps: v.fps, codec, hdr: v.hdr, bitrate_bps: v.bitrate, content_length: v.size.filter(|s| *s > 0) })
            })
            .collect())
    }

    async fn fetch(&self, video_id: &str, client: PlayerClient, authed: bool) -> Result<RawPlayer, FailureKind> {
        if client == PlayerClient::Desktop && self.plays_signed_in(authed) {
            let (reply, streams) = self.signed_in(video_id, "audio").await?;
            let streams: Vec<RawAudioStream> = streams.iter().map(|(s, v)| s.audio(v)).collect();
            if let (Some(solver), Some((url, len))) = (self.solver.get(), streams.iter().find_map(|s| Some((s.url.clone(), s.content_length?)))) {
                // Only a refusal counts. A check that got no answer proves nothing.
                if solver.check(url, len).await == Err(FailureKind::Http403) {
                    return Err(FailureKind::Http403);
                }
            }
            return Ok(RawPlayer {
                client: PlayerClient::Desktop,
                streams,
                duration_ms: crate::signed_in::duration_ms(&reply),
                valid_until: crate::signed_in::valid_until(&reply, crate::clock::SystemClock.now_ms()),
            });
        }
        use rustypipe::model::{AudioCodec, AudioFormat, AudioTrackType};
        let ct = client.to_rustypipe();
        let mut q = self.rp.query();
        // Cookie auth only works on web clients; Tv/iOS/Android run unauthenticated.
        if authed && q.auth_enabled(ct) {
            q = q.authenticated();
        }
        // Android: YouTube omits the muxed format for some visitor ids (about half of fresh ones; a visitor that
        // gets it keeps getting it), so a miss rotates to a new visitor id and tries again.
        let muxed = client.muxed_audio();
        let mut attempts = if muxed { 5 } else { 1 };
        let p = loop {
            let p = q.player_from_client(video_id, ct).await.map_err(map_rp_error)?;
            attempts -= 1;
            if !muxed || attempts == 0 || p.video_streams.iter().any(muxed_mp4_aac) {
                break p;
            }
            // A failed rotation (e.g. a 302 from the provider) keeps what this attempt returned instead of failing the whole resolve.
            let Ok(vd) = q.get_visitor_data(true).await else { break p };
            q = q.visitor_data(vd);
        };
        let mut streams: Vec<RawAudioStream> = p
            .audio_streams
            .iter()
            .map(|a| RawAudioStream {
                url: a.url.clone(),
                itag: a.itag,
                bitrate_bps: a.bitrate,
                average_bitrate_bps: a.average_bitrate,
                content_length: if a.size > 0 { Some(a.size) } else { None },
                duration_ms: a.duration_ms.map(u64::from),
                mime: a.mime.clone(),
                container: match a.format {
                    AudioFormat::Webm => Container::WebM,
                    _ => Container::M4a,
                },
                codec: match a.codec {
                    AudioCodec::Opus => Some(AudioCodecKind::Opus),
                    AudioCodec::Mp4a => Some(AudioCodecKind::Aac),
                    _ => None,
                },
                loudness_db: a.loudness_db,
                is_original: a.track.as_ref().map_or(true, |t| matches!(t.track_type, None | Some(AudioTrackType::Original))),
                drm: a.drm_track_type.is_some(),
            })
            .collect();
        if muxed {
            // Adaptive audio of this client is PO-token gated (403 after ~1.1 MB): offer only the muxed AAC file.
            streams = p
                .video_streams
                .iter()
                .filter(|v| muxed_mp4_aac(v))
                .map(|v| RawAudioStream {
                    url: v.url.clone(),
                    itag: v.itag,
                    bitrate_bps: v.bitrate,
                    average_bitrate_bps: v.average_bitrate,
                    content_length: v.size.filter(|s| *s > 0),
                    duration_ms: v.duration_ms.map(u64::from),
                    mime: v.mime.clone(),
                    container: Container::M4a,
                    codec: Some(AudioCodecKind::Aac),
                    loudness_db: None,
                    is_original: true,
                    drm: v.drm_track_type.is_some(),
                })
                .collect();
        }
        let dur = if p.details.duration > 0 { Some(u64::from(p.details.duration) * 1000) } else { None };
        Ok(RawPlayer {
            client: PlayerClient::from_rustypipe(p.client_type),
            streams,
            duration_ms: dur,
            valid_until: u64::try_from(p.valid_until.unix_timestamp()).ok(),
        })
    }
}
