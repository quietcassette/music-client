//! FFI record/enum types and conversions from `music_core`. Records mirror core types; core stays
//! free of UniFFI.

use music_core::client_policy::PlayerClient;
use music_core::domain as d;
use music_core::models::{AuthState, QualityPreset, RepeatMode};
use music_core::queue::{Advance, PlaybackContext, Queue};
use music_core::resolver::FailureKind;
use music_core::stream::{NetworkClass, ResolvedAudioSource};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub duration_s: Option<u32>,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub album_id: Option<String>,
    pub album_title: Option<String>,
    pub cover_url: Option<String>,
}

impl From<d::TrackMeta> for Track {
    fn from(t: d::TrackMeta) -> Self {
        Self {
            id: t.id,
            title: t.title,
            duration_s: t.duration_s,
            artist_name: t.artist_name,
            artist_id: t.artist_id,
            album_id: t.album_id,
            album_title: t.album_title,
            cover_url: t.cover_url,
        }
    }
}
impl From<Track> for d::TrackMeta {
    fn from(t: Track) -> Self {
        Self {
            id: t.id,
            title: t.title,
            duration_s: t.duration_s,
            artist_name: t.artist_name,
            artist_id: t.artist_id,
            album_id: t.album_id,
            album_title: t.album_title,
            cover_url: t.cover_url,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Album {
    pub id: String,
    pub playlist_id: Option<String>,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub year: Option<u16>,
    pub cover_url: Option<String>,
}
impl From<d::AlbumMeta> for Album {
    fn from(a: d::AlbumMeta) -> Self {
        Self { id: a.id, playlist_id: a.playlist_id, title: a.title, artist_name: a.artist_name, artist_id: a.artist_id, year: a.year, cover_url: a.cover_url }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub avatar_url: Option<String>,
}
impl From<d::ArtistMeta> for Artist {
    fn from(a: d::ArtistMeta) -> Self {
        Self { id: a.id, name: a.name, avatar_url: a.avatar_url }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub track_count: Option<u64>,
    pub owned: bool,
}
impl From<d::PlaylistMeta> for Playlist {
    fn from(p: d::PlaylistMeta) -> Self {
        Self { id: p.id, title: p.title, thumbnail_url: p.thumbnail_url, track_count: p.track_count, owned: p.owned }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlaylistEntry {
    pub entry_id: i64,
    pub position: i64,
    pub track: Track,
}
impl From<d::PlaylistEntry> for PlaylistEntry {
    fn from(e: d::PlaylistEntry) -> Self {
        Self { entry_id: e.entry_id, position: e.position, track: e.track.into() }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SearchResults {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<Playlist>,
    /// The result closest to what was typed; it is also in its list.
    pub top: Option<Item>,
}
impl From<d::SearchResults> for SearchResults {
    fn from(r: d::SearchResults) -> Self {
        let top = r.top.as_ref().and_then(|t| {
            Some(match t.kind.as_str() {
                "track" => Item::Song { track: r.tracks.iter().find(|x| x.id == t.id)?.clone().into() },
                "album" => Item::Record { album: r.albums.iter().find(|x| x.id == t.id)?.clone().into() },
                "artist" => Item::Person { artist: r.artists.iter().find(|x| x.id == t.id)?.clone().into() },
                _ => Item::List { playlist: r.playlists.iter().find(|x| x.id == t.id)?.clone().into() },
            })
        });
        Self {
            top,
            tracks: r.tracks.into_iter().map(Into::into).collect(),
            albums: r.albums.into_iter().map(Into::into).collect(),
            artists: r.artists.into_iter().map(Into::into).collect(),
            playlists: r.playlists.into_iter().map(Into::into).collect(),
        }
    }
}

/// One thing on a shelf.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Item {
    Song { track: Track },
    Record { album: Album },
    Person { artist: Artist },
    List { playlist: Playlist },
}
impl From<d::SearchItem> for Item {
    fn from(i: d::SearchItem) -> Self {
        match i {
            d::SearchItem::Track(t) => Self::Song { track: t.into() },
            d::SearchItem::Album(a) => Self::Record { album: a.into() },
            d::SearchItem::Artist(a) => Self::Person { artist: a.into() },
            d::SearchItem::Playlist(p) => Self::List { playlist: p.into() },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LyricLine {
    /// Start in the song; `None` = lyrics without timing.
    pub ms: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    pub source: String,
}

/// A list of songs made for the listener. Opens like a playlist, by its ID.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Mix {
    pub id: String,
    pub title: String,
    pub sub: String,
    pub cover_url: Option<String>,
}

/// Home made from the listener's own music (`music_core::home`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Home {
    pub picks: Vec<Track>,
    pub again: Vec<Track>,
    pub fresh: Vec<Track>,
    pub artists: Vec<Artist>,
    pub mixes: Vec<Mix>,
    pub shelves: Vec<Shelf>,
}

impl From<music_core::home::Home> for Home {
    fn from(h: music_core::home::Home) -> Self {
        let t = |v: Vec<music_core::domain::TrackMeta>| v.into_iter().map(Into::into).collect();
        Home {
            picks: t(h.picks),
            again: t(h.again),
            fresh: t(h.fresh),
            artists: h.artists.into_iter().map(Into::into).collect(),
            mixes: h.mixes.into_iter().map(|m| Mix { id: m.id, title: m.title, sub: m.sub, cover_url: m.cover_url }).collect(),
            shelves: h.shelves.into_iter().map(|s| Shelf { title: s.title, items: s.items.into_iter().map(Into::into).collect() }).collect(),
        }
    }
}

/// The user's own files on this phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LocalStatus {
    pub scanning: bool,
    pub done: u32,
    pub songs: u32,
    pub albums: u32,
    pub roots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LocalFolder {
    pub path: String,
    pub name: String,
    pub songs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LocalFolderView {
    pub path: String,
    pub name: String,
    pub up: Option<String>,
    pub folders: Vec<LocalFolder>,
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Mood {
    pub id: String,
    pub name: String,
    pub is_mood: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HistoryItem {
    pub track: Track,
    pub played_label: Option<String>,
}
impl From<d::HistoryEntry> for HistoryItem {
    fn from(h: d::HistoryEntry) -> Self {
        Self { track: h.track.into(), played_label: h.played_label }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AlbumView {
    pub album: Album,
    pub tracks: Vec<Track>,
    pub saved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ArtistView {
    pub artist: Artist,
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
}

// ---- small enums ------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AuthStatus {
    NoSession,
    Validating,
    Authenticated,
    TemporarilyUnavailable,
    InvalidOrExpired,
    Guest,
}
impl From<AuthState> for AuthStatus {
    fn from(s: AuthState) -> Self {
        match s {
            AuthState::NoSession => Self::NoSession,
            AuthState::Validating => Self::Validating,
            AuthState::Authenticated => Self::Authenticated,
            AuthState::TemporarilyUnavailable => Self::TemporarilyUnavailable,
            AuthState::InvalidOrExpired => Self::InvalidOrExpired,
            AuthState::Guest => Self::Guest,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RepeatKind {
    Off,
    All,
    One,
}
impl From<RepeatMode> for RepeatKind {
    fn from(m: RepeatMode) -> Self {
        match m {
            RepeatMode::Off => Self::Off,
            RepeatMode::All => Self::All,
            RepeatMode::One => Self::One,
        }
    }
}
impl From<RepeatKind> for RepeatMode {
    fn from(m: RepeatKind) -> Self {
        match m {
            RepeatKind::Off => Self::Off,
            RepeatKind::All => Self::All,
            RepeatKind::One => Self::One,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Preset {
    DataSaver,
    Normal,
    High,
    Maximum,
}
impl From<QualityPreset> for Preset {
    fn from(p: QualityPreset) -> Self {
        match p {
            QualityPreset::DataSaver => Self::DataSaver,
            QualityPreset::Normal => Self::Normal,
            QualityPreset::High => Self::High,
            QualityPreset::Maximum => Self::Maximum,
        }
    }
}
impl From<Preset> for QualityPreset {
    fn from(p: Preset) -> Self {
        match p {
            Preset::DataSaver => Self::DataSaver,
            Preset::Normal => Self::Normal,
            Preset::High => Self::High,
            Preset::Maximum => Self::Maximum,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct QualitySettings {
    pub wifi: Preset,
    pub cellular: Preset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NetworkKind {
    Wifi,
    Cellular,
}
impl From<NetworkKind> for NetworkClass {
    fn from(n: NetworkKind) -> Self {
        match n {
            NetworkKind::Wifi => Self::Wifi,
            NetworkKind::Cellular => Self::Cellular,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PlaybackCtx {
    Standalone,
    Album { id: String },
    Playlist { id: String },
    Artist { id: String },
    LikedSongs,
    Collection { id: String },
}
impl From<PlaybackCtx> for PlaybackContext {
    fn from(c: PlaybackCtx) -> Self {
        match c {
            PlaybackCtx::Standalone => Self::Standalone,
            PlaybackCtx::Album { id } => Self::Album(id),
            PlaybackCtx::Playlist { id } => Self::Playlist(id),
            PlaybackCtx::Artist { id } => Self::Artist(id),
            PlaybackCtx::LikedSongs => Self::LikedSongs,
            PlaybackCtx::Collection { id } => Self::Collection(id),
        }
    }
}

// ---- queue ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueItem {
    pub entry_id: u64,
    pub track: Track,
    /// Added by the app because it is like what was playing, not by the user.
    pub similar: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueueView {
    pub items: Vec<QueueItem>,
    pub current_entry: Option<u64>,
    pub shuffle: bool,
    pub repeat: RepeatKind,
    /// Changes whenever the queue contents or order change.
    pub revision: u64,
    pub position_ms: u64,
    pub ended: bool,
}

pub fn queue_view(q: &Queue, similar: &music_core::similar::Similar) -> QueueView {
    QueueView {
        items: q.active_entries().into_iter().map(|e| QueueItem { entry_id: e.id, track: e.track.clone().into(), similar: similar.is(e.id) }).collect(),
        current_entry: q.current_id().map(|i| i.0),
        shuffle: q.shuffle(),
        repeat: q.repeat().into(),
        revision: q.queue_generation(),
        position_ms: q.position_ms(),
        ended: q.ended(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AdvanceResult {
    Play { entry_id: u64 },
    Ended,
    Empty,
}
pub fn advance_result(a: Advance) -> AdvanceResult {
    match a {
        Advance::Play(id) => AdvanceResult::Play { entry_id: id.0 },
        Advance::Ended => AdvanceResult::Ended,
        Advance::Empty => AdvanceResult::Empty,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PreviousResult {
    SeekToStart,
    Play { entry_id: u64 },
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RemoveResult {
    NotFound,
    Removed,
    CurrentRemoved { advance: AdvanceResult },
}

// ---- playback ---------------------------------------------------------------------------------

/// A resolved, signed direct stream. `url` is secret: hand it to the player, never log or persist it.
#[derive(Clone, uniffi::Record)]
pub struct StreamSource {
    pub entry_id: u64,
    pub generation: u64,
    pub track_id: String,
    pub url: String,
    pub itag: u32,
    pub mime: String,
    pub bitrate_bps: u32,
    pub content_length: Option<u64>,
    pub duration_ms: Option<u64>,
    /// Unix seconds.
    pub expires_at: Option<u64>,
    /// Player client that produced the URL ("tv", "ios", "android", "desktop").
    pub client: String,
    /// Stable account-partitioned track+format identity for the Media3 cache (11.3). Never contains the URL.
    pub cache_key: String,
    /// Header the user's own book server wants with every request. Never logged or stored.
    pub authorization: Option<String>,
}

impl std::fmt::Debug for StreamSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamSource").field("entry_id", &self.entry_id).field("itag", &self.itag).field("url", &"<redacted>").finish()
    }
}

pub fn stream_source(src: &ResolvedAudioSource, entry: u64, generation: u64, account: i64) -> Option<StreamSource> {
    let url = src.url()?.to_string();
    let d = src.descriptor();
    Some(StreamSource {
        entry_id: entry,
        generation,
        track_id: d.track_id.clone(),
        url,
        itag: d.itag,
        mime: d.mime.clone(),
        bitrate_bps: d.bitrate_bps,
        content_length: d.content_length,
        duration_ms: d.duration_ms,
        expires_at: d.expires_at,
        client: client_str(d.client).into(),
        // Account-partitioned like the Windows cache (`a<account>-...`): private material is never shared across accounts (11.3).
        cache_key: format!("a{account}-{}", d.cache_key),
        authorization: None,
    })
}

pub fn client_str(c: PlayerClient) -> &'static str {
    match c {
        PlayerClient::Tv => "tv",
        PlayerClient::Ios => "ios",
        PlayerClient::Android => "android",
        PlayerClient::Desktop => "desktop",
    }
}
pub fn parse_client(s: &str) -> Option<PlayerClient> {
    Some(match s {
        "tv" => PlayerClient::Tv,
        "ios" => PlayerClient::Ios,
        "android" => PlayerClient::Android,
        "desktop" => PlayerClient::Desktop,
        _ => return None,
    })
}

/// `song_ms` in the song is heard at `video_ms` in the video, until the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Moment {
    pub song_ms: i64,
    pub video_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VideoChoice {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_s: Option<u32>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VideoOptions {
    /// The provider's own video of this song.
    pub linked: Option<String>,
    /// Others to choose from; looked up only when none is linked.
    pub choices: Vec<VideoChoice>,
}

/// Picture and sound of a video. Both links are secret, as in [`StreamSource`].
#[derive(Clone, uniffi::Record)]
pub struct VideoSource {
    pub video_id: String,
    pub picture_url: String,
    pub picture_mime: String,
    pub width: u32,
    pub height: u32,
    pub sound: StreamSource,
    /// Where song and video line up. `None`: not known, compare the recordings.
    pub map: Option<Vec<Moment>>,
}

impl std::fmt::Debug for VideoSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoSource").field("video_id", &self.video_id).field("height", &self.height).field("picture_url", &"<redacted>").finish()
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum StartResult {
    Source { source: StreamSource, generation: u64 },
    Failed { kind: FailureClass, generation: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FailureClass {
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
impl From<FailureKind> for FailureClass {
    fn from(k: FailureKind) -> Self {
        use FailureKind as K;
        match k {
            K::ExpiredUrl => Self::ExpiredUrl,
            K::Http403 => Self::Http403,
            K::SessionInvalid => Self::SessionInvalid,
            K::TokenProvisioning => Self::TokenProvisioning,
            K::Network => Self::Network,
            K::Timeout => Self::Timeout,
            K::UnsupportedFormat => Self::UnsupportedFormat,
            K::Unavailable => Self::Unavailable,
            K::AccessRestricted => Self::AccessRestricted,
            K::DecoderFailure => Self::DecoderFailure,
            K::InvalidCachedContent => Self::InvalidCachedContent,
            K::UserCancelled => Self::UserCancelled,
            K::ClientRejected => Self::ClientRejected,
            K::NoClientAvailable => Self::NoClientAvailable,
        }
    }
}
impl From<FailureClass> for FailureKind {
    fn from(k: FailureClass) -> Self {
        use FailureClass as C;
        match k {
            C::ExpiredUrl => Self::ExpiredUrl,
            C::Http403 => Self::Http403,
            C::SessionInvalid => Self::SessionInvalid,
            C::TokenProvisioning => Self::TokenProvisioning,
            C::Network => Self::Network,
            C::Timeout => Self::Timeout,
            C::UnsupportedFormat => Self::UnsupportedFormat,
            C::Unavailable => Self::Unavailable,
            C::AccessRestricted => Self::AccessRestricted,
            C::DecoderFailure => Self::DecoderFailure,
            C::InvalidCachedContent => Self::InvalidCachedContent,
            C::UserCancelled => Self::UserCancelled,
            C::ClientRejected => Self::ClientRejected,
            C::NoClientAvailable => Self::NoClientAvailable,
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum RecoveryAction {
    /// Replace the media source, seek to `seek_ms`, then play only if `resume`.
    Reload { source: StreamSource, seek_ms: u64, resume: bool, attempt: u32 },
    /// Stale generation or already handled: do nothing.
    Ignore,
    /// Offline: wait for connectivity (no recovery budget spent), then call `report_failure` again.
    WaitForConnectivity,
    /// Give up on this entry; follow `advance`.
    Skip { advance: AdvanceResult },
    Stop { reason: String },
}
