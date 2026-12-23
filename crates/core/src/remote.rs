//! Remote boundary: the `Remote` trait the services depend on, the RustyPipe
//! adapter, and thin InnerTube mutation modules (REQUIREMENTS.md sections 5, 14.5).
//!
//! Verified against rustypipe 0.11.4: music search/suggestions/library/history/
//! playlist/album/artist exist. NOT in rustypipe (so thin modules here): like,
//! album save, playlist create/rename/delete/edit, playlist-entry ids
//! (`setVideoId`). Listening-history *reporting* has no upstream support
//! (no `videostats`/`playbackTracking` anywhere in the crate).

use crate::domain::*;
use crate::error::{CoreError, CoreResult};
use rustypipe::client::{ClientType, RustyPipe, RustyPipeQuery};
use rustypipe::model::paginator::Paginator;
use rustypipe::model::{
    AlbumItem, ArtistItem, MusicItem, MusicPlaylistItem, Thumbnail, TrackItem, TrackType,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKind {
    Tracks,
    Albums,
    Artists,
    Playlists,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPage {
    pub artist: ArtistMeta,
    pub tracks: Vec<TrackMeta>,
    pub albums: Vec<AlbumMeta>,
    pub playlists: Vec<PlaylistMeta>,
    pub similar: Vec<ArtistMeta>,
}

/// Everything the core needs from the network. Fakes implement this offline.
#[allow(async_fn_in_trait)]
pub trait Remote: Send + Sync {
    // search
    async fn search(&self, query: &str, kind: Option<SearchKind>) -> CoreResult<Page<SearchItem>>;
    async fn search_next(&self, c: &Continuation) -> CoreResult<Page<SearchItem>>;
    async fn suggestions(&self, query: &str) -> CoreResult<Vec<String>>;
    // library (authenticated)
    async fn liked_tracks(&self) -> CoreResult<Page<TrackMeta>>;
    async fn saved_albums(&self) -> CoreResult<Page<AlbumMeta>>;
    async fn library_playlists(&self) -> CoreResult<Page<PlaylistMeta>>;
    async fn playlist_tracks(&self, id: &str) -> CoreResult<Page<TrackMeta>>;
    async fn history(&self) -> CoreResult<Page<(TrackMeta, Option<String>)>>;
    async fn next_tracks(&self, c: &Continuation) -> CoreResult<Page<TrackMeta>>;
    async fn next_albums(&self, c: &Continuation) -> CoreResult<Page<AlbumMeta>>;
    async fn next_playlists(&self, c: &Continuation) -> CoreResult<Page<PlaylistMeta>>;
    async fn next_history(&self, c: &Continuation) -> CoreResult<Page<(TrackMeta, Option<String>)>>;
    // metadata
    async fn album(&self, id: &str) -> CoreResult<(AlbumMeta, Vec<TrackMeta>)>;
    async fn artist(&self, id: &str) -> CoreResult<ArtistPage>;
    /// Single-track metadata by video id (pasted/opened track links).
    async fn track(&self, video_id: &str) -> CoreResult<TrackMeta>;
    /// Track radio for a seed video id (first page, audio tracks only, upstream order).
    async fn radio(&self, video_id: &str) -> CoreResult<Vec<TrackMeta>>;
    /// Plain lyrics for a track; `Ok(None)` = the track has no lyrics.
    async fn lyrics(&self, video_id: &str) -> CoreResult<Option<TrackLyrics>>;
    // mutations (authenticated, thin InnerTube modules)
    async fn like(&self, video_id: &str, liked: bool) -> CoreResult<()>;
    async fn save_album(&self, audio_playlist_id: &str, saved: bool) -> CoreResult<()>;
    async fn create_playlist(&self, title: &str) -> CoreResult<String>;
    async fn rename_playlist(&self, id: &str, title: &str) -> CoreResult<()>;
    async fn delete_playlist(&self, id: &str) -> CoreResult<()>;
    /// Returns the new entry's `setVideoId` when the response carries it.
    async fn add_to_playlist(&self, id: &str, video_id: &str) -> CoreResult<Option<String>>;
    async fn remove_from_playlist(&self, id: &str, video_id: &str, set_video_id: &str) -> CoreResult<()>;
    /// Move `set_video_id` before `before` (None = to the end).
    async fn move_in_playlist(&self, id: &str, set_video_id: &str, before: Option<&str>) -> CoreResult<()>;
    async fn playlist_entry_ids(&self, id: &str) -> CoreResult<Vec<RemoteEntryId>>;
    // Phase 7.1 additions. Default bodies keep every other `Remote` implementation (fakes, Android adapter) valid.
    /// Mood and genre buttons (guest-readable).
    async fn moods(&self) -> CoreResult<Vec<MoodCategory>> {
        Err(CoreError::Unsupported("moods"))
    }
    /// Playlist carousels for one mood/genre `id` from [`Remote::moods`].
    async fn mood_playlists(&self, _id: &str) -> CoreResult<Vec<MoodSection>> {
        Err(CoreError::Unsupported("mood playlists"))
    }
    /// All subscribed artists of the signed-in account.
    async fn saved_artists(&self) -> CoreResult<Vec<ArtistMeta>> {
        Err(CoreError::Unsupported("saved artists"))
    }
    async fn set_artist_subscribed(&self, _artist_id: &str, _subscribed: bool) -> CoreResult<()> {
        Err(CoreError::Unsupported("subscribe"))
    }
    /// Plain-text playlist description; `None` = the playlist has none.
    async fn playlist_description(&self, _id: &str) -> CoreResult<Option<String>> {
        Err(CoreError::Unsupported("playlist description"))
    }
    // v0.3.0 additions (music video). Defaults keep Android and fakes valid.
    /// The provider's own song-to-video pairing for `video_id`, when it sends one. `Ok(None)` = none sent (never guessed).
    async fn video_link(&self, _video_id: &str) -> CoreResult<Option<crate::video::VideoLink>> {
        Ok(None)
    }
    /// Search-derived alternative versions (covers and unrelated uploads already rejected). Never "confirmed".
    async fn video_alternatives(&self, _title: &str, _artist: &str, _duration_s: Option<u32>) -> CoreResult<Vec<crate::video::VideoCandidate>> {
        Ok(Vec::new())
    }
}

/// Session operations. Credentials never cross this boundary as return values.
#[allow(async_fn_in_trait)]
pub trait AuthBackend: Send + Sync {
    async fn set_cookie_header(&self, cookie: String) -> CoreResult<()>;
    async fn set_cookies_txt(&self, text: &str) -> CoreResult<()>;
    async fn check(&self) -> CoreResult<()>;
    async fn remove(&self) -> CoreResult<()>;
}

// ---------------------------------------------------------------------------
// RustyPipe adapter
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct RustyPipeRemote {
    rp: RustyPipe,
}

impl RustyPipeRemote {
    pub fn new(rp: RustyPipe) -> Self {
        Self { rp }
    }

    /// Cheap clone of the underlying client (for the player adapter).
    pub fn client(&self) -> RustyPipe {
        self.rp.clone()
    }

    fn q(&self) -> RustyPipeQuery {
        self.rp.query()
    }

    /// Authenticated InnerTube POST through RustyPipe's request builder, which
    /// attaches cookie/SAPISIDHASH itself; this core never touches the cookie.
    async fn post(&self, endpoint: &str, body: Value) -> CoreResult<Value> {
        let text = self.q().authenticated().raw(ClientType::DesktopMusic, endpoint, &body).await?;
        let v: Value = serde_json::from_str(&text).map_err(|_| CoreError::RemoteData("non-json response"))?;
        if let Some(code) = v.pointer("/error/code").and_then(|c| c.as_u64()) {
            return Err(match code {
                401 | 403 => CoreError::SessionInvalid,
                c => CoreError::RemoteStatus(c as u16),
            });
        }
        Ok(v)
    }
}

impl RustyPipeRemote {
    async fn next_link(&self, video_id: &str) -> CoreResult<Option<crate::video::VideoLink>> {
        let body = serde_json::json!({"videoId": video_id, "isAudioOnly": true, "tunerSettingValue": "AUTOMIX_SETTING_NORMAL"});
        // Signed in when a session exists (the pairing is sent to some accounts only), else anonymous.
        let v = self.post_public("next", body).await?;
        Ok(crate::video::parse_counterpart(&v, video_id))
    }
}

impl RustyPipeRemote {
    /// Public browse pages (moods, playlist descriptions): signed-in when a session exists, otherwise anonymous.
    async fn post_public(&self, endpoint: &str, body: Value) -> CoreResult<Value> {
        match self.post(endpoint, body.clone()).await {
            Err(CoreError::SessionInvalid) | Err(CoreError::NotAuthenticated) => {}
            other => return other,
        }
        let text = self.q().unauthenticated().raw(ClientType::DesktopMusic, endpoint, &body).await?;
        let v: Value = serde_json::from_str(&text).map_err(|_| CoreError::RemoteData("non-json response"))?;
        if let Some(code) = v.pointer("/error/code").and_then(|c| c.as_u64()) {
            return Err(CoreError::RemoteStatus(code as u16));
        }
        Ok(v)
    }
}

impl RustyPipeRemote {
    /// The provider's own home page: personal when signed in. The first page holds about three shelves, so more are read.
    pub async fn home_feed(&self) -> CoreResult<Vec<crate::discover::HomeShelf>> {
        let mut v = self.post_public("browse", json!({ "browseId": "FEmusic_home" })).await?;
        let mut out: Vec<crate::discover::HomeShelf> = Vec::new();
        for page in 0..5 {
            let (shelves, more) = crate::discover::parse_home(&v);
            for s in shelves {
                if !out.iter().any(|o| o.title == s.title) {
                    out.push(s);
                }
            }
            let Some(token) = more.filter(|_| page < 4 && out.len() < 14) else { break };
            // What is here already is worth showing when a later page fails.
            match self.post_public("browse", json!({ "continuation": token })).await {
                Ok(n) => v = n,
                Err(_) => break,
            }
        }
        Ok(out)
    }
}

impl RustyPipeRemote {
    /// Developer diagnostic (counts only, no titles or tokens): walks a playlist's pages and reports, per
    /// page, how many list-item rows the response had, how many the track parser kept, and how many
    /// continuation tokens it contained, plus any "N songs/tracks" count text in the header.
    pub async fn playlist_diag(&self, id: &str) -> CoreResult<String> {
        fn walk(v: &Value, rows: &mut usize, toks: &mut Vec<String>, counts: &mut Vec<String>) {
            match v {
                Value::Object(o) => {
                    if o.contains_key("musicResponsiveListItemRenderer") { *rows += 1; return; }
                    for k in ["continuationCommand", "nextContinuationData"] {
                        if let Some(c) = o.get(k) {
                            let t = c.get("token").or_else(|| c.get("continuation")).and_then(|t| t.as_str()).unwrap_or("");
                            toks.push(format!("{k}:len{}", t.len()));
                        }
                    }
                    o.values().for_each(|c| walk(c, rows, toks, counts));
                }
                Value::Array(a) => a.iter().for_each(|c| walk(c, rows, toks, counts)),
                Value::String(s) => {
                    let l = s.to_lowercase();
                    if (l.ends_with(" songs") || l.ends_with(" tracks") || l.ends_with(" song") || l.ends_with(" track")) && s.len() < 20 && s.chars().next().is_some_and(|c| c.is_ascii_digit()) { counts.push(s.clone()); }
                }
                _ => {}
            }
        }
        let mut out = String::new();
        let mut v = self.post("browse", json!({ "browseId": format!("VL{id}") })).await?;
        for page in 1..=30 {
            let (mut rows, mut toks, mut counts) = (0, vec![], vec![]);
            walk(&v, &mut rows, &mut toks, &mut counts);
            let (parsed, cont) = parse_playlist_tracks(&v);
            out += &format!("page {page}: rows={rows} parsed={} tokens={toks:?} count_text={counts:?}\n", parsed.len());
            let Some(t) = cont else { break };
            v = self.post("browse", json!({ "continuation": t })).await?;
        }
        Ok(out)
    }
}

/// The channels in an `account/accounts_list` reply. Those without a page ID other than the first cannot be used and are left out.
pub fn parse_channels(v: &Value, chosen: Option<&str>) -> Vec<Channel> {
    fn text(v: &Value) -> String {
        v["simpleText"].as_str().map(str::to_owned).unwrap_or_else(|| v["runs"].as_array().map(|a| a.iter().filter_map(|r| r["text"].as_str()).collect()).unwrap_or_default())
    }
    fn walk(v: &Value, out: &mut Vec<Channel>) {
        match v {
            Value::Object(o) => {
                if let Some(i) = o.get("accountItem") {
                    let id = find_key(i, "pageId").unwrap_or_default();
                    let name = text(&i["accountName"]);
                    // An account may have no channel at all; there is nothing to see in it.
                    if !name.is_empty() && i["hasChannel"] != false && out.iter().all(|c| c.id != id) && id.bytes().all(|b| b.is_ascii_digit()) {
                        let photo = i.pointer("/accountPhoto/thumbnails").and_then(|t| t.as_array()).and_then(|a| a.last()).and_then(|t| t["url"].as_str()).map(|u| if u.starts_with("//") { format!("https:{u}") } else { u.to_owned() });
                        out.push(Channel { id, name, handle: text(&i["channelHandle"]), photo, chosen: false });
                    }
                    return;
                }
                o.values().for_each(|c| walk(c, out));
            }
            Value::Array(a) => a.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(v, &mut out);
    out.iter_mut().for_each(|c| c.chosen = c.id == chosen.unwrap_or_default());
    out
}

impl RustyPipeRemote {
    pub async fn channels(&self) -> CoreResult<Vec<Channel>> {
        let v = self.post("account/accounts_list", json!({})).await?;
        Ok(parse_channels(&v, self.rp.user_auth_channel().as_deref()))
    }
    pub(crate) async fn set_channel(&self, id: Option<String>) -> CoreResult<()> {
        Ok(self.rp.user_auth_set_channel(id).await?)
    }
}

impl AuthBackend for RustyPipeRemote {
    async fn set_cookie_header(&self, cookie: String) -> CoreResult<()> {
        Ok(self.rp.user_auth_set_cookie(cookie).await?)
    }
    async fn set_cookies_txt(&self, text: &str) -> CoreResult<()> {
        Ok(self.rp.user_auth_set_cookie_txt(text).await?)
    }
    async fn check(&self) -> CoreResult<()> {
        Ok(self.rp.user_auth_check_cookie().await?)
    }
    async fn remove(&self) -> CoreResult<()> {
        match self.rp.user_auth_remove_cookie().await {
            Ok(()) | Err(rustypipe::error::Error::Auth(rustypipe::error::AuthError::NoLogin)) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

// ---- conversions ----------------------------------------------------------

fn best_thumb(t: &[Thumbnail]) -> Option<String> {
    t.iter().max_by_key(|t| t.width).map(|t| t.url.clone())
}

fn artists_text(a: &[rustypipe::model::ArtistId]) -> String {
    a.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

pub(crate) fn track_meta(t: &TrackItem) -> TrackMeta {
    TrackMeta {
        id: t.id.clone(),
        title: t.name.clone(),
        duration_s: t.duration,
        artist_name: artists_text(&t.artists),
        artist_id: t.artist_id.clone(),
        album_id: t.album.as_ref().map(|a| a.id.clone()),
        album_title: t.album.as_ref().map(|a| a.name.clone()),
        cover_url: best_thumb(&t.cover),
    }
}

pub(crate) fn album_meta(a: &AlbumItem) -> AlbumMeta {
    AlbumMeta {
        id: a.id.clone(),
        playlist_id: None,
        title: a.name.clone(),
        artist_name: artists_text(&a.artists),
        artist_id: a.artist_id.clone(),
        year: a.year,
        cover_url: best_thumb(&a.cover),
    }
}

fn artist_meta(a: &ArtistItem) -> ArtistMeta {
    ArtistMeta { id: a.id.clone(), name: a.name.clone(), avatar_url: best_thumb(&a.avatar) }
}

/// `owned` is a heuristic: playlists not made by YouTube Music itself.
fn playlist_meta(p: &MusicPlaylistItem) -> PlaylistMeta {
    PlaylistMeta {
        id: p.id.clone(),
        title: p.name.clone(),
        thumbnail_url: best_thumb(&p.thumbnail),
        track_count: p.track_count,
        owned: !p.from_ytm,
    }
}

/// Section 16.1 filter: songs/albums/artists/playlists only.
fn search_item(m: &MusicItem) -> Option<SearchItem> {
    match m {
        MusicItem::Track(t) if t.track_type == TrackType::Track => Some(SearchItem::Track(track_meta(t))),
        MusicItem::Album(a) => Some(SearchItem::Album(album_meta(a))),
        MusicItem::Artist(a) => Some(SearchItem::Artist(artist_meta(a))),
        MusicItem::Playlist(p) if !p.is_podcast => Some(SearchItem::Playlist(playlist_meta(p))),
        _ => None,
    }
}

fn tracks_only(items: &[TrackItem]) -> Vec<TrackMeta> {
    items.iter().filter(|t| t.track_type == TrackType::Track).map(track_meta).collect()
}

// ---- continuation encoding ---------------------------------------------------

fn enc<T: Serialize>(kind: &str, pg: &Paginator<T>) -> Option<Continuation> {
    pg.ctoken.as_ref()?;
    let mut v = serde_json::to_value(pg).ok()?;
    v["items"] = json!([]);
    Some(Continuation(json!({ "k": kind, "p": v }).to_string()))
}

fn dec<T: DeserializeOwned>(c: &Continuation, kind: &str) -> CoreResult<Paginator<T>> {
    let v: Value = serde_json::from_str(&c.0).map_err(|_| CoreError::StaleContinuation)?;
    if v.get("k").and_then(|k| k.as_str()) != Some(kind) {
        return Err(CoreError::StaleContinuation);
    }
    serde_json::from_value(v["p"].clone()).map_err(|_| CoreError::StaleContinuation)
}

fn kind_of(c: &Continuation) -> Option<String> {
    serde_json::from_str::<Value>(&c.0).ok()?.get("k")?.as_str().map(str::to_owned)
}

macro_rules! page {
    ($kind:expr, $pg:expr, $map:expr) => {{
        let pg = $pg;
        Page { items: $map(&pg.items), next: enc($kind, &pg) }
    }};
}

impl Remote for RustyPipeRemote {
    async fn search(&self, query: &str, kind: Option<SearchKind>) -> CoreResult<Page<SearchItem>> {
        let q = self.q();
        let mix = |items: &[MusicItem]| items.iter().filter_map(search_item).collect::<Vec<_>>();
        Ok(match kind {
            None => page!("s:main", q.music_search_main(query).await?.items, mix),
            Some(SearchKind::Tracks) => page!("s:tracks", q.music_search_tracks(query).await?.items,
                |i: &[TrackItem]| tracks_only(i).into_iter().map(SearchItem::Track).collect::<Vec<_>>()),
            Some(SearchKind::Albums) => page!("s:albums", q.music_search_albums(query).await?.items,
                |i: &[AlbumItem]| i.iter().map(|a| SearchItem::Album(album_meta(a))).collect::<Vec<_>>()),
            Some(SearchKind::Artists) => page!("s:artists", q.music_search_artists(query).await?.items,
                |i: &[ArtistItem]| i.iter().map(|a| SearchItem::Artist(artist_meta(a))).collect::<Vec<_>>()),
            Some(SearchKind::Playlists) => page!("s:playlists", q.music_search_playlists(query, true).await?.items,
                |i: &[MusicPlaylistItem]| i.iter().filter(|p| !p.is_podcast).map(|p| SearchItem::Playlist(playlist_meta(p))).collect::<Vec<_>>()),
        })
    }

    async fn search_next(&self, c: &Continuation) -> CoreResult<Page<SearchItem>> {
        let q = self.q();
        let k = kind_of(c).ok_or(CoreError::StaleContinuation)?;
        macro_rules! go {
            ($t:ty, $map:expr) => {{
                let pg: Paginator<$t> = dec(c, &k)?;
                match pg.next(&q).await? {
                    Some(n) => page!(k.as_str(), n, $map),
                    None => Page { items: vec![], next: None },
                }
            }};
        }
        Ok(match k.as_str() {
            "s:main" => go!(MusicItem, |i: &[MusicItem]| i.iter().filter_map(search_item).collect::<Vec<_>>()),
            "s:tracks" => go!(TrackItem, |i: &[TrackItem]| tracks_only(i).into_iter().map(SearchItem::Track).collect::<Vec<_>>()),
            "s:albums" => go!(AlbumItem, |i: &[AlbumItem]| i.iter().map(|a| SearchItem::Album(album_meta(a))).collect::<Vec<_>>()),
            "s:artists" => go!(ArtistItem, |i: &[ArtistItem]| i.iter().map(|a| SearchItem::Artist(artist_meta(a))).collect::<Vec<_>>()),
            "s:playlists" => go!(MusicPlaylistItem, |i: &[MusicPlaylistItem]| i.iter().filter(|p| !p.is_podcast).map(|p| SearchItem::Playlist(playlist_meta(p))).collect::<Vec<_>>()),
            _ => return Err(CoreError::StaleContinuation),
        })
    }

    async fn suggestions(&self, query: &str) -> CoreResult<Vec<String>> {
        Ok(self.q().music_search_suggestion(query).await?.terms)
    }

    async fn liked_tracks(&self) -> CoreResult<Page<TrackMeta>> {
        // Same as `playlist_tracks`: the liked-songs playlist is `LM`, parsed by the thin browse parser first
        // (rustypipe's own parse fails on current responses after ~8 s of retries; no fallback).
        let v = self.post("browse", json!({ "browseId": "VLLM" })).await?;
        Ok(raw_page(&v))
    }

    async fn saved_albums(&self) -> CoreResult<Page<AlbumMeta>> {
        let pg = self.q().music_saved_albums().await?;
        Ok(page!("albums", pg, |i: &[AlbumItem]| i.iter().map(album_meta).collect::<Vec<_>>()))
    }

    async fn library_playlists(&self) -> CoreResult<Page<PlaylistMeta>> {
        let pg = self.q().music_saved_playlists().await?;
        Ok(page!("playlists", pg, |i: &[MusicPlaylistItem]| i.iter().filter(|p| !p.is_podcast).map(playlist_meta).collect::<Vec<_>>()))
    }

    async fn playlist_tracks(&self, id: &str) -> CoreResult<Page<TrackMeta>> {
        // rustypipe 0.11.4 cannot parse current playlist responses and its extraction retries cost ~8 s per
        // open, so only the thin browse parser is used (an empty parse is an empty playlist).
        let v = self.post_public("browse", json!({ "browseId": format!("VL{id}") })).await?;
        Ok(raw_page(&v))
    }

    async fn history(&self) -> CoreResult<Page<(TrackMeta, Option<String>)>> {
        let pg = self.q().music_history().await?;
        Ok(page!("history", pg, hist_map))
    }

    async fn next_tracks(&self, c: &Continuation) -> CoreResult<Page<TrackMeta>> {
        if kind_of(c).as_deref() == Some("raw") {
            let tok = serde_json::from_str::<Value>(&c.0).ok().and_then(|v| v["t"].as_str().map(str::to_owned)).ok_or(CoreError::StaleContinuation)?;
            let v = self.post("browse", json!({ "continuation": tok })).await?;
            return Ok(raw_page(&v));
        }
        let pg: Paginator<TrackItem> = dec(c, "tracks")?;
        Ok(match pg.next(&self.q()).await? {
            Some(n) => page!("tracks", n, tracks_only),
            None => Page { items: vec![], next: None },
        })
    }

    async fn next_albums(&self, c: &Continuation) -> CoreResult<Page<AlbumMeta>> {
        let pg: Paginator<AlbumItem> = dec(c, "albums")?;
        Ok(match pg.next(&self.q()).await? {
            Some(n) => page!("albums", n, |i: &[AlbumItem]| i.iter().map(album_meta).collect::<Vec<_>>()),
            None => Page { items: vec![], next: None },
        })
    }

    async fn next_playlists(&self, c: &Continuation) -> CoreResult<Page<PlaylistMeta>> {
        let pg: Paginator<MusicPlaylistItem> = dec(c, "playlists")?;
        Ok(match pg.next(&self.q()).await? {
            Some(n) => page!("playlists", n, |i: &[MusicPlaylistItem]| i.iter().filter(|p| !p.is_podcast).map(playlist_meta).collect::<Vec<_>>()),
            None => Page { items: vec![], next: None },
        })
    }

    async fn next_history(&self, c: &Continuation) -> CoreResult<Page<(TrackMeta, Option<String>)>> {
        let pg: Paginator<rustypipe::model::HistoryItem<TrackItem>> = dec(c, "history")?;
        Ok(match pg.next(&self.q()).await? {
            Some(n) => page!("history", n, hist_map),
            None => Page { items: vec![], next: None },
        })
    }

    async fn album(&self, id: &str) -> CoreResult<(AlbumMeta, Vec<TrackMeta>)> {
        let a = self.q().music_album(id).await?;
        let meta = AlbumMeta {
            id: a.id.clone(),
            playlist_id: a.playlist_id.clone(),
            title: a.name.clone(),
            artist_name: artists_text(&a.artists),
            artist_id: a.artist_id.clone(),
            year: a.year,
            cover_url: best_thumb(&a.cover),
        };
        Ok((meta, tracks_only(&a.tracks)))
    }

    async fn track(&self, video_id: &str) -> CoreResult<TrackMeta> {
        let d = self.q().music_details(video_id).await?;
        Ok(track_meta(&d.track))
    }

    async fn video_link(&self, video_id: &str) -> CoreResult<Option<crate::video::VideoLink>> {
        self.next_link(video_id).await
    }

    async fn video_alternatives(&self, title: &str, artist: &str, duration_s: Option<u32>) -> CoreResult<Vec<crate::video::VideoCandidate>> {
        let r = self.q().music_search_videos(&format!("{artist} {title}")).await?;
        let raw = r
            .items
            .items
            .iter()
            .filter_map(|t| {
                Some(crate::video::RawCandidate {
                    video_id: t.id.clone(),
                    title: t.name.clone(),
                    channel: t.artists.first()?.name.clone(),
                    duration_s: t.duration,
                    views: t.view_count,
                    thumbnail: t.cover.last().map(|c| c.url.clone()),
                })
            })
            .collect();
        Ok(crate::video::rank_alternatives(title, artist, duration_s, raw))
    }

    async fn radio(&self, video_id: &str) -> CoreResult<Vec<TrackMeta>> {
        let p = self.q().music_radio_track(video_id).await?;
        Ok(tracks_only(&p.items))
    }

    async fn lyrics(&self, video_id: &str) -> CoreResult<Option<TrackLyrics>> {
        // "Not found" from either request means this track simply has no lyrics page, not a failure.
        let none = |e: CoreError| if matches!(e, CoreError::NotFound(_)) { Ok(None) } else { Err(e) };
        let d = match self.q().music_details(video_id).await { Ok(d) => d, Err(e) => return none(e.into()) };
        let Some(id) = d.lyrics_id else { return Ok(None) };
        let l = match self.q().music_lyrics(id).await { Ok(l) => l, Err(e) => return none(e.into()) };
        let text = l.body.trim().to_owned();
        if text.is_empty() { return Ok(None); }
        Ok(Some(TrackLyrics { text, source: l.footer.trim().to_owned() }))
    }

    async fn artist(&self, id: &str) -> CoreResult<ArtistPage> {
        let a = self.q().music_artist(id, true).await?;
        Ok(ArtistPage {
            artist: ArtistMeta { id: a.id.clone(), name: a.name.clone(), avatar_url: best_thumb(&a.header_image) },
            tracks: tracks_only(&a.tracks),
            albums: a.albums.iter().map(album_meta).collect(),
            playlists: a.playlists.iter().map(playlist_meta).collect(),
            similar: a.similar_artists.iter().map(|x| ArtistMeta { id: x.id.clone(), name: x.name.clone(), avatar_url: best_thumb(&x.avatar) }).collect(),
        })
    }

    // ---- thin mutation modules. Endpoint names/bodies follow the public
    // InnerTube shapes used by ytmusicapi; NOT verified live (see decisions.md).

    async fn like(&self, video_id: &str, liked: bool) -> CoreResult<()> {
        let ep = if liked { "like/like" } else { "like/removelike" };
        self.post(ep, json!({ "target": { "videoId": video_id } })).await.map(|_| ())
    }

    async fn save_album(&self, audio_playlist_id: &str, saved: bool) -> CoreResult<()> {
        let ep = if saved { "like/like" } else { "like/removelike" };
        self.post(ep, json!({ "target": { "playlistId": audio_playlist_id } })).await.map(|_| ())
    }

    async fn moods(&self) -> CoreResult<Vec<MoodCategory>> {
        let v = self.post_public("browse", json!({ "browseId": crate::discover::moods_browse_id() })).await?;
        Ok(crate::discover::parse_moods(&v))
    }

    async fn mood_playlists(&self, id: &str) -> CoreResult<Vec<MoodSection>> {
        let v = self.post_public("browse", json!({ "browseId": crate::discover::MOOD_CATEGORY_BROWSE_ID, "params": id })).await?;
        Ok(crate::discover::parse_mood_sections(&v))
    }

    async fn saved_artists(&self) -> CoreResult<Vec<ArtistMeta>> {
        let q = self.q();
        let mut pg = q.music_saved_artists().await?;
        let mut out: Vec<ArtistMeta> = pg.items.iter().map(artist_meta).collect();
        for _ in 0..50 {
            match pg.next(&q).await? {
                Some(n) => {
                    out.extend(n.items.iter().map(artist_meta));
                    pg = n;
                }
                None => break,
            }
        }
        Ok(out)
    }

    async fn set_artist_subscribed(&self, artist_id: &str, subscribed: bool) -> CoreResult<()> {
        let ep = if subscribed { "subscription/subscribe" } else { "subscription/unsubscribe" };
        self.post(ep, json!({ "channelIds": [artist_id] })).await.map(|_| ())
    }

    async fn playlist_description(&self, id: &str) -> CoreResult<Option<String>> {
        let v = self.post_public("browse", json!({ "browseId": format!("VL{id}") })).await?;
        Ok(crate::discover::parse_description(&v))
    }

    async fn create_playlist(&self, title: &str) -> CoreResult<String> {
        let v = self.post("playlist/create", json!({ "title": title, "description": "", "privacyStatus": "PRIVATE" })).await?;
        v.get("playlistId").and_then(|p| p.as_str()).map(str::to_owned).ok_or(CoreError::RemoteData("no playlistId"))
    }

    async fn rename_playlist(&self, id: &str, title: &str) -> CoreResult<()> {
        self.post("browse/edit_playlist", json!({
            "playlistId": id,
            "actions": [{ "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": title }]
        })).await.map(|_| ())
    }

    async fn delete_playlist(&self, id: &str) -> CoreResult<()> {
        self.post("playlist/delete", json!({ "playlistId": id })).await.map(|_| ())
    }

    async fn add_to_playlist(&self, id: &str, video_id: &str) -> CoreResult<Option<String>> {
        let v = self.post("browse/edit_playlist", json!({
            "playlistId": id,
            "actions": [{ "action": "ACTION_ADD_VIDEO", "addedVideoId": video_id }]
        })).await?;
        Ok(find_key(&v, "setVideoId"))
    }

    async fn remove_from_playlist(&self, id: &str, video_id: &str, set_video_id: &str) -> CoreResult<()> {
        self.post("browse/edit_playlist", json!({
            "playlistId": id,
            "actions": [{ "action": "ACTION_REMOVE_VIDEO", "removedVideoId": video_id, "setVideoId": set_video_id }]
        })).await.map(|_| ())
    }

    async fn move_in_playlist(&self, id: &str, set_video_id: &str, before: Option<&str>) -> CoreResult<()> {
        let mut action = json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": set_video_id });
        if let Some(b) = before {
            action["movedSetVideoIdSuccessor"] = json!(b);
        }
        self.post("browse/edit_playlist", json!({ "playlistId": id, "actions": [action] })).await.map(|_| ())
    }

    async fn playlist_entry_ids(&self, id: &str) -> CoreResult<Vec<RemoteEntryId>> {
        let mut out = Vec::new();
        let mut v = self.post("browse", json!({ "browseId": format!("VL{id}") })).await?;
        for _ in 0..MAX_ENTRY_PAGES {
            let (mut ids, cont) = parse_playlist_entries(&v);
            out.append(&mut ids);
            let Some(tok) = cont else { break };
            v = self.post("browse", json!({ "continuation": tok })).await?;
        }
        Ok(out)
    }
}

const MAX_ENTRY_PAGES: usize = 200;

fn raw_page(v: &Value) -> Page<TrackMeta> {
    let (items, cont) = parse_playlist_tracks(v);
    Page { items, next: cont.map(|t| Continuation(json!({ "k": "raw", "t": t }).to_string())) }
}

fn run_texts(col: &Value) -> Vec<&Value> {
    col.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
        .and_then(|r| r.as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn parse_mmss(t: &str) -> Option<u32> {
    t.split(':').try_fold(0u32, |acc, p| p.trim().parse::<u32>().ok().map(|n| acc * 60 + n))
}

/// Pure tolerant parser for `musicResponsiveListItemRenderer` rows of a
/// playlist browse/continuation response. Rows without a video id
/// (unavailable tracks) are skipped.
pub fn parse_playlist_tracks(v: &Value) -> (Vec<TrackMeta>, Option<String>) {
    fn row(r: &Value) -> Option<TrackMeta> {
        let id = r.pointer("/playlistItemData/videoId")?.as_str()?.to_string();
        let cols = r.get("flexColumns")?.as_array()?;
        let title = run_texts(cols.first()?).first()?.get("text")?.as_str()?.to_string();
        let runs1 = cols.get(1).map(run_texts).unwrap_or_default();
        let artist_runs: Vec<&Value> = runs1.iter().copied().filter(|r| {
            r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(|b| b.as_str()).is_some_and(|b| b.starts_with("UC"))
        }).collect();
        let first = |rs: &[&Value]| rs.iter().filter_map(|r| r.get("text").and_then(|t| t.as_str())).map(str::to_owned).collect::<Vec<_>>();
        let artist_name = if artist_runs.is_empty() { first(&runs1).into_iter().next().unwrap_or_default() } else { first(&artist_runs).join(", ") };
        let artist_id = artist_runs.first().and_then(|r| r.pointer("/navigationEndpoint/browseEndpoint/browseId")).and_then(|b| b.as_str()).map(str::to_owned);
        let (mut album_id, mut album_title) = (None, None);
        for r in cols.get(2).map(run_texts).unwrap_or_default() {
            if let Some(b) = r.pointer("/navigationEndpoint/browseEndpoint/browseId").and_then(|b| b.as_str()) {
                if b.starts_with("MPRE") {
                    album_id = Some(b.to_string());
                    album_title = r.get("text").and_then(|t| t.as_str()).map(str::to_owned);
                }
            }
        }
        let duration_s = r.pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs/0/text")
            .and_then(|t| t.as_str()).and_then(parse_mmss);
        let cover_url = r.pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
            .and_then(|t| t.as_array()).and_then(|a| a.last())
            .and_then(|t| t.get("url")).and_then(|u| u.as_str()).map(str::to_owned);
        Some(TrackMeta { id, title, duration_s, artist_name, artist_id, album_id, album_title, cover_url })
    }
    /// `mine`: inside the list itself. After it the page has suggested songs with a continuation of their own, which do not belong to it.
    fn walk(v: &Value, mine: bool, out: &mut Vec<TrackMeta>, cont: &mut Option<String>) {
        match v {
            Value::Object(o) => {
                if let Some(r) = o.get("musicResponsiveListItemRenderer") {
                    out.extend(row(r));
                    return;
                }
                if cont.is_none() {
                    if let Some(t) = o.get("continuationCommand").and_then(|c| c.get("token")).and_then(|t| t.as_str()) {
                        *cont = Some(t.to_string());
                    }
                    if let Some(t) = o.get("nextContinuationData").filter(|_| mine).and_then(|c| c.get("continuation")).and_then(|t| t.as_str()) {
                        *cont = Some(t.to_string());
                    }
                }
                o.iter().for_each(|(k, c)| walk(c, mine || matches!(k.as_str(), "musicPlaylistShelfRenderer" | "musicPlaylistShelfContinuation"), out, cont));
            }
            Value::Array(a) => a.iter().for_each(|c| walk(c, mine, out, cont)),
            _ => {}
        }
    }
    let (mut out, mut cont) = (Vec::new(), None);
    walk(v, false, &mut out, &mut cont);
    (out, cont)
}

fn hist_map(items: &[rustypipe::model::HistoryItem<TrackItem>]) -> Vec<(TrackMeta, Option<String>)> {
    items
        .iter()
        .filter(|h| h.item.track_type == TrackType::Track)
        .map(|h| (track_meta(&h.item), h.playback_date_txt.clone().or_else(|| h.playback_date.map(|d| d.to_string()))))
        .collect()
}

/// First string value stored under `key` anywhere in the tree.
pub(crate) fn find_key(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(o) => {
            if let Some(Value::String(s)) = o.get(key) {
                return Some(s.clone());
            }
            o.values().find_map(|c| find_key(c, key))
        }
        Value::Array(a) => a.iter().find_map(|c| find_key(c, key)),
        _ => None,
    }
}

/// Pure parser for a playlist browse response: every `playlistItemData`
/// object yields (videoId, playlistSetVideoId), plus the next continuation
/// token if present. Tolerant of layout changes (tree walk).
pub fn parse_playlist_entries(v: &Value) -> (Vec<RemoteEntryId>, Option<String>) {
    fn walk(v: &Value, ids: &mut Vec<RemoteEntryId>, cont: &mut Option<String>) {
        match v {
            Value::Object(o) => {
                if let Some(d) = o.get("playlistItemData") {
                    if let (Some(vid), Some(sv)) = (
                        d.get("videoId").and_then(|x| x.as_str()),
                        d.get("playlistSetVideoId").and_then(|x| x.as_str()),
                    ) {
                        ids.push(RemoteEntryId { video_id: vid.into(), set_video_id: sv.into() });
                    }
                }
                if cont.is_none() {
                    if let Some(t) = o.get("continuationCommand").and_then(|c| c.get("token")).and_then(|t| t.as_str()) {
                        *cont = Some(t.to_string());
                    }
                }
                for c in o.values() {
                    walk(c, ids, cont);
                }
            }
            Value::Array(a) => a.iter().for_each(|c| walk(c, ids, cont)),
            _ => {}
        }
    }
    let (mut ids, mut cont) = (Vec::new(), None);
    walk(v, &mut ids, &mut cont);
    (ids, cont)
}

// ---------------------------------------------------------------------------
// Client construction
// ---------------------------------------------------------------------------

/// Build a RustyPipe client with all secrecy settings applied:
/// custom split cache, no report files, no botguard binary autodetect.
pub fn build_client(storage: crate::secure::SecureCacheStorage) -> CoreResult<RustyPipe> {
    build_client_with_botguard(storage, None)
}

/// Same, optionally enabling the supported `rustypipe-botguard` helper binary
/// (the only PO-token integration rustypipe 0.11.4 exposes). Never bundled; the path is user-configured.
pub fn build_client_with_botguard(
    storage: crate::secure::SecureCacheStorage,
    botguard_bin: Option<&std::path::Path>,
) -> CoreResult<RustyPipe> {
    let b = RustyPipe::builder().storage(Box::new(storage)).no_reporter();
    let b = match botguard_bin {
        Some(p) => b.botguard_bin(p.as_os_str()),
        None => b.no_botguard(),
    };
    b.build().map_err(CoreError::from)
}
