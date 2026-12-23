//! Platform-neutral metadata types stored in SQLite and returned to frontends.
//! Contains no credentials, signed URLs or tokens (sections 6.7, 14.2).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackMeta {
    pub id: String,
    pub title: String,
    pub duration_s: Option<u32>,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub album_id: Option<String>,
    pub album_title: Option<String>,
    pub cover_url: Option<String>,
}

/// Plain (untimed) lyrics text plus the source footer. The pinned RustyPipe returns no timestamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackLyrics {
    pub text: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumMeta {
    pub id: String,
    /// Audio playlist id; required to save/unsave the album.
    pub playlist_id: Option<String>,
    pub title: String,
    pub artist_name: String,
    pub artist_id: Option<String>,
    pub year: Option<u16>,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistMeta {
    pub id: String,
    pub name: String,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistMeta {
    pub id: String,
    pub title: String,
    pub thumbnail_url: Option<String>,
    pub track_count: Option<u64>,
    /// Owned/editable by the signed-in account.
    pub owned: bool,
}

/// One of the channels of a Google account. Each has its own library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// Empty for the account's first channel.
    pub id: String,
    pub name: String,
    pub handle: String,
    pub photo: Option<String>,
    pub chosen: bool,
}

/// One slot in a playlist. `entry_id` is local and unique, so duplicate
/// songs are distinct entries. `remote_set_video_id` is the service's
/// playlist-entry identity, absent until synced (section 16.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub entry_id: i64,
    pub position: i64,
    pub track: TrackMeta,
    pub remote_set_video_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub track: TrackMeta,
    /// Display text from the service (e.g. "Today"), or local play time.
    pub played_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchItem {
    Track(TrackMeta),
    Album(AlbumMeta),
    Artist(ArtistMeta),
    Playlist(PlaylistMeta),
}

/// Mood or genre button from the provider's browse page (`id` is the opaque category parameter).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodCategory {
    pub id: String,
    pub name: String,
    pub is_mood: bool,
    /// Provider's `[A][R][G][B]` stripe colour, when given.
    pub color: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoodSection {
    pub name: String,
    pub playlists: Vec<PlaylistMeta>,
}

/// The provider's first-ranked search item: `kind` is `track`, `album`, `artist` or `playlist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopHit {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResults {
    pub tracks: Vec<TrackMeta>,
    pub albums: Vec<AlbumMeta>,
    pub artists: Vec<ArtistMeta>,
    pub playlists: Vec<PlaylistMeta>,
    /// Set only for results of the mixed remote search, in provider rank order.
    #[serde(default)]
    pub top: Option<TopHit>,
}

impl SearchResults {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.albums.is_empty()
            && self.artists.is_empty()
            && self.playlists.is_empty()
    }
    pub fn from_items(items: Vec<SearchItem>) -> Self {
        let mut r = Self::default();
        r.top = items.first().map(|i| match i {
            SearchItem::Track(t) => TopHit { kind: "track".into(), id: t.id.clone() },
            SearchItem::Album(a) => TopHit { kind: "album".into(), id: a.id.clone() },
            SearchItem::Artist(a) => TopHit { kind: "artist".into(), id: a.id.clone() },
            SearchItem::Playlist(p) => TopHit { kind: "playlist".into(), id: p.id.clone() },
        });
        for i in items {
            match i {
                SearchItem::Track(t) => r.tracks.push(t),
                SearchItem::Album(a) => r.albums.push(a),
                SearchItem::Artist(a) => r.artists.push(a),
                SearchItem::Playlist(p) => r.playlists.push(p),
            }
        }
        r
    }
}

/// Opaque continuation handed to frontends. Serialized upstream paginator
/// state; contains no credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Continuation(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<Continuation>,
}

/// Remote playlist entry identity found by the thin browse parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntryId {
    pub video_id: String,
    pub set_video_id: String,
}
