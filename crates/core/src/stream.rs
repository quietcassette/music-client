//! Stream descriptor, `ResolvedAudioSource`, `expire=` parsing, format ranking
//! and quality presets (REQUIREMENTS.md 7.2, 7.4, 8.1, 10).
//! Signed URLs live only in transient memory: nothing here is `Serialize`
//! and `Debug` output redacts URLs.

use crate::clock::Clock;
use crate::client_policy::PlayerClient;
use crate::models::QualityPreset;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioCodecKind {
    Opus,
    Aac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Container {
    WebM,
    M4a,
}

/// Codecs the platform decoder can play (never transcode, 10.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecSupport {
    pub opus: bool,
    pub aac: bool,
}

impl Default for CodecSupport {
    fn default() -> Self {
        Self { opus: true, aac: true }
    }
}

impl CodecSupport {
    pub fn allows(&self, c: AudioCodecKind) -> bool {
        match c {
            AudioCodecKind::Opus => self.opus,
            AudioCodecKind::Aac => self.aac,
        }
    }
}

/// One audio stream as reported by the player response (extractor-neutral).
#[derive(Clone)]
pub struct RawAudioStream {
    pub url: String,
    pub itag: u32,
    pub bitrate_bps: u32,
    pub average_bitrate_bps: u32,
    pub content_length: Option<u64>,
    pub duration_ms: Option<u64>,
    pub mime: String,
    pub container: Container,
    /// `None` = codec we cannot play (AC-3 etc.).
    pub codec: Option<AudioCodecKind>,
    pub loudness_db: Option<f32>,
    /// False for dubbed/descriptive tracks.
    pub is_original: bool,
    pub drm: bool,
}

impl fmt::Debug for RawAudioStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawAudioStream")
            .field("url", &"<redacted>")
            .field("itag", &self.itag)
            .field("bitrate_bps", &self.bitrate_bps)
            .field("codec", &self.codec)
            .finish()
    }
}

impl RawAudioStream {
    /// Nominal bitrate used for ceilings and ranking.
    pub fn nominal_bps(&self) -> u32 {
        if self.average_bitrate_bps > 0 { self.average_bitrate_bps } else { self.bitrate_bps }
    }
}

// ---- quality ----------------------------------------------------------------

/// Preferred itag order (10.2). Lower index wins. Actual metadata still gates eligibility.
pub const ITAG_PRIORITY: [u32; 4] = [774, 251, 141, 140];
/// Real streams sit a few percent above nominal (e.g. itag 140 ~ 129-130 kbps).
const CEILING_SLACK_PCT: u32 = 5;

pub fn ceiling_bps(p: QualityPreset) -> Option<u32> {
    let base = match p {
        QualityPreset::DataSaver => 64_000,
        QualityPreset::Normal => 128_000,
        QualityPreset::High => 160_000,
        QualityPreset::Maximum => return None,
    };
    Some(base + base * CEILING_SLACK_PCT / 100)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkClass {
    Wifi,
    Cellular,
}

/// User quality choices (10.4). Windows uses `wifi` always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityPrefs {
    pub wifi: QualityPreset,
    pub cellular: QualityPreset,
}

impl QualityPrefs {
    pub fn defaults(platform: Platform) -> Self {
        match platform {
            Platform::Windows => Self { wifi: QualityPreset::Maximum, cellular: QualityPreset::Maximum },
            Platform::Android => Self { wifi: QualityPreset::Maximum, cellular: QualityPreset::High },
        }
    }
    /// Evaluated per track; a running track keeps its format (10.5).
    pub fn for_network(&self, n: NetworkClass) -> QualityPreset {
        match n {
            NetworkClass::Wifi => self.wifi,
            NetworkClass::Cellular => self.cellular,
        }
    }
    pub fn load(db: &crate::db::Db, platform: Platform) -> crate::error::CoreResult<Self> {
        let d = Self::defaults(platform);
        let get = |k: &str, dflt| -> crate::error::CoreResult<QualityPreset> {
            Ok(db.get_setting(k)?.and_then(|v| preset_from_str(&v)).unwrap_or(dflt))
        };
        Ok(Self { wifi: get("quality.wifi", d.wifi)?, cellular: get("quality.cellular", d.cellular)? })
    }
    pub fn save(&self, db: &crate::db::Db) -> crate::error::CoreResult<()> {
        db.set_setting("quality.wifi", preset_to_str(self.wifi))?;
        db.set_setting("quality.cellular", preset_to_str(self.cellular))
    }
}

pub fn preset_to_str(p: QualityPreset) -> &'static str {
    match p {
        QualityPreset::DataSaver => "data_saver",
        QualityPreset::Normal => "normal",
        QualityPreset::High => "high",
        QualityPreset::Maximum => "maximum",
    }
}

pub fn preset_from_str(s: &str) -> Option<QualityPreset> {
    Some(match s {
        "data_saver" => QualityPreset::DataSaver,
        "normal" => QualityPreset::Normal,
        "high" => QualityPreset::High,
        "maximum" => QualityPreset::Maximum,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoPlayableStream;

/// Deterministic selection. Eligible = non-DRM, supported codec, original track.
/// Within the preset ceiling: listed itags in order, then highest bitrate, Opus before AAC,
/// then lowest itag. If nothing fits the ceiling, the lowest available bitrate wins
/// (no bitrate is manufactured). `prefer_itag` keeps the previous format on recovery.
pub fn select_format<'a>(
    streams: &'a [RawAudioStream],
    preset: QualityPreset,
    support: CodecSupport,
    prefer_itag: Option<u32>,
) -> Result<&'a RawAudioStream, NoPlayableStream> {
    let playable = |s: &&RawAudioStream| !s.drm && s.codec.is_some_and(|c| support.allows(c)) && !s.url.is_empty();
    let mut eligible: Vec<&RawAudioStream> = streams.iter().filter(playable).collect();
    if eligible.iter().any(|s| s.is_original) {
        eligible.retain(|s| s.is_original);
    }
    if eligible.is_empty() {
        return Err(NoPlayableStream);
    }
    let mut pool: Vec<&RawAudioStream> = match ceiling_bps(preset) {
        Some(c) => eligible.iter().copied().filter(|s| s.nominal_bps() <= c).collect(),
        None => eligible.clone(),
    };
    if pool.is_empty() {
        let min = eligible.iter().map(|s| s.nominal_bps()).min().unwrap_or(0);
        pool = eligible.iter().copied().filter(|s| s.nominal_bps() == min).collect();
    }
    if let Some(p) = prefer_itag {
        if let Some(s) = pool.iter().find(|s| s.itag == p) {
            return Ok(s);
        }
    }
    pool.into_iter()
        .min_by_key(|s| {
            let rank = ITAG_PRIORITY.iter().position(|i| *i == s.itag).unwrap_or(ITAG_PRIORITY.len());
            let codec = if s.codec == Some(AudioCodecKind::Opus) { 0 } else { 1 };
            (rank, std::cmp::Reverse(s.nominal_bps()), codec, s.itag)
        })
        .ok_or(NoPlayableStream)
}

// ---- expiry -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expiry {
    /// Unix seconds.
    At(u64),
    Missing,
    Malformed,
    /// Not a googlevideo.com host: `expire=` is not meaningful here.
    UnexpectedHost,
    InvalidUrl,
}

/// Plausible unix-seconds window (rejects millisecond values and junk).
const MIN_EXPIRE: u64 = 1_000_000_000;
const MAX_EXPIRE: u64 = 100_000_000_000;

pub fn parse_expiry(url: &str) -> Expiry {
    let Ok(u) = url::Url::parse(url) else { return Expiry::InvalidUrl };
    if !matches!(u.scheme(), "http" | "https") {
        return Expiry::InvalidUrl;
    }
    let Some(host) = u.host_str() else { return Expiry::InvalidUrl };
    let host = host.to_ascii_lowercase();
    if host != "googlevideo.com" && !host.ends_with(".googlevideo.com") {
        return Expiry::UnexpectedHost;
    }
    let mut found = None;
    for (k, v) in u.query_pairs() {
        if k == "expire" {
            found = Some(v.into_owned());
            break;
        }
    }
    match found {
        None => Expiry::Missing,
        Some(v) => match v.parse::<u64>() {
            Ok(n) if (MIN_EXPIRE..MAX_EXPIRE).contains(&n) => Expiry::At(n),
            _ => Expiry::Malformed,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    /// Expired or inside the safety margin.
    Stale,
    /// No usable expiry info.
    Unknown,
}

/// Safety margin before expiry at which a source is refreshed.
pub const EXPIRY_MARGIN_SECS: u64 = 120;
/// Sources with unknown expiry older than this are refreshed.
pub const UNKNOWN_EXPIRY_MAX_AGE_SECS: u64 = 30 * 60;

pub fn freshness(expires_at: Option<u64>, now_secs: u64, margin_secs: u64) -> Freshness {
    match expires_at {
        None => Freshness::Unknown,
        Some(e) if e <= now_secs + margin_secs => Freshness::Stale,
        Some(_) => Freshness::Fresh,
    }
}

// ---- descriptor + source ------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct StreamDescriptor {
    pub track_id: String,
    pub itag: u32,
    pub codec: AudioCodecKind,
    pub container: Container,
    pub mime: String,
    pub bitrate_bps: u32,
    pub duration_ms: Option<u64>,
    pub content_length: Option<u64>,
    /// Unix seconds; earliest of the URL `expire=` and the player's `valid_until`.
    pub expires_at: Option<u64>,
    pub resolved_at_secs: u64,
    pub client: PlayerClient,
    pub loudness_db: Option<f32>,
    /// Stable identity for the Windows/Android cache (11.3). Account partitioning is added by the cache layer.
    pub cache_key: String,
}

impl StreamDescriptor {
    pub fn freshness(&self, clock: &dyn Clock) -> Freshness {
        freshness(self.expires_at, clock.now_secs(), EXPIRY_MARGIN_SECS)
    }
    pub fn needs_refresh(&self, clock: &dyn Clock) -> bool {
        match self.freshness(clock) {
            Freshness::Fresh => false,
            Freshness::Stale => true,
            Freshness::Unknown => clock.now_secs().saturating_sub(self.resolved_at_secs) > UNKNOWN_EXPIRY_MAX_AGE_SECS,
        }
    }
}

/// Uninhabited: `LocalProxyStream` cannot be constructed in v1 (7.2). No proxy, socket or server exists.
#[derive(Debug, Clone, Copy)]
pub enum Reserved {}

#[derive(Clone)]
pub enum ResolvedAudioSource {
    DirectUrl { url: String, descriptor: StreamDescriptor },
    /// Reserved for future SABR/chunked transport. Unreachable.
    LocalProxyStream { descriptor: StreamDescriptor, reserved: Reserved },
}

impl ResolvedAudioSource {
    pub fn descriptor(&self) -> &StreamDescriptor {
        match self {
            Self::DirectUrl { descriptor, .. } | Self::LocalProxyStream { descriptor, .. } => descriptor,
        }
    }
    /// Signed URL for the native player. Never log or persist.
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::DirectUrl { url, .. } => Some(url),
            Self::LocalProxyStream { reserved, .. } => match *reserved {},
        }
    }
    pub fn needs_refresh(&self, clock: &dyn Clock) -> bool {
        self.descriptor().needs_refresh(clock)
    }
}

impl fmt::Debug for ResolvedAudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DirectUrl { descriptor, .. } => {
                f.debug_struct("DirectUrl").field("url", &"<redacted>").field("descriptor", descriptor).finish()
            }
            Self::LocalProxyStream { reserved, .. } => match *reserved {},
        }
    }
}

/// Build a source from the chosen stream.
pub fn build_source(
    track_id: &str,
    s: &RawAudioStream,
    client: PlayerClient,
    player_valid_until: Option<u64>,
    clock: &dyn Clock,
) -> Option<ResolvedAudioSource> {
    let codec = s.codec?;
    let url_exp = match parse_expiry(&s.url) {
        Expiry::At(e) => Some(e),
        _ => None,
    };
    let expires_at = match (url_exp, player_valid_until) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let descriptor = StreamDescriptor {
        track_id: track_id.to_string(),
        itag: s.itag,
        codec,
        container: s.container,
        mime: s.mime.clone(),
        bitrate_bps: s.nominal_bps(),
        duration_ms: s.duration_ms,
        content_length: s.content_length,
        expires_at,
        resolved_at_secs: clock.now_secs(),
        client,
        loudness_db: s.loudness_db,
        cache_key: format!("{track_id}:{}:{:?}:{:?}", s.itag, s.container, codec),
    };
    Some(ResolvedAudioSource::DirectUrl { url: s.url.clone(), descriptor })
}
