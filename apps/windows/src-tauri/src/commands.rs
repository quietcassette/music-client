//! IPC commands for the desktop views (search, library, playlists, albums, artists, settings, links).
//! Thin wrappers over `music_core`; the WebView holds no authoritative state.

use crate::controller::Cmd;
use crate::links;
use crate::{err, session_of, AppState};
use music_core::domain::{AlbumMeta, ArtistMeta, HistoryEntry, PlaylistMeta, SearchResults, TrackLyrics, TrackMeta};
use music_core::local::is_local;
use music_core::models::QualityPreset;
use music_core::stream::{preset_from_str, preset_to_str, Platform, QualityPrefs};
use serde::Serialize;
use tauri::State;

pub(crate) type St<'a> = State<'a, AppState>;

// ---- search (16.1-16.3) ------------------------------------------------------------------

/// Immediate local results. `seq` is the frontend's own counter; the core ticket for it is
/// remembered so the remote search / suggestions started for the same input share its generation.
#[tauri::command]
pub fn search_local(st: St, query: String, seq: u64) -> Result<SearchResults, String> {
    let (ticket, local) = st.app.core.search_local(session_of(&st.app), &query).map_err(err)?;
    let mut t = st.tickets.lock().unwrap();
    t.retain(|k, _| *k + 16 > seq);
    t.insert(seq, ticket);
    Ok(local)
}

/// Debounced (300 ms, in the core) remote search. `None` = superseded by newer input; drop it.
#[tauri::command]
pub async fn search_remote(st: St<'_>, query: String, seq: u64) -> Result<Option<SearchResults>, String> {
    let Some(ticket) = st.tickets.lock().unwrap().get(&seq).copied() else { return Ok(None) };
    st.app.core.search_all(session_of(&st.app), ticket, &query).await.map_err(err)
}

#[tauri::command]
pub async fn search_suggest(st: St<'_>, query: String, seq: u64) -> Result<Vec<String>, String> {
    let Some(ticket) = st.tickets.lock().unwrap().get(&seq).copied() else { return Ok(vec![]) };
    Ok(st.app.core.suggestions(ticket, &query).await.map_err(err)?.unwrap_or_default())
}

#[tauri::command]
pub fn search_commit(st: St, query: String) {
    if !query.trim().is_empty() {
        let _ = st.app.core.commit_search(&query);
    }
}

#[tauri::command]
pub fn search_history(st: St) -> Vec<String> {
    st.app.core.db.search_history().unwrap_or_default()
}

#[tauri::command]
pub fn search_history_remove(st: St, query: String) -> Result<(), String> {
    st.app.core.db.remove_search_history(&query).map_err(err)
}

#[tauri::command]
pub fn search_history_clear(st: St) -> Result<(), String> {
    st.app.core.db.clear_search_history().map_err(err)
}

// ---- library -----------------------------------------------------------------------------

#[tauri::command]
pub async fn library_albums(st: St<'_>) -> Result<Vec<AlbumMeta>, String> {
    let s = session_of(&st.app);
    if s.authenticated {
        let _ = st.app.core.refresh_saved_albums_all(s, false).await;
    }
    st.app.core.db.saved_albums(s.account).map_err(err)
}

#[tauri::command]
pub fn liked_ids(st: St) -> Vec<String> {
    let s = session_of(&st.app);
    let own = st.local.liked().unwrap_or_default();
    st.app.core.db.liked_tracks(s.account).unwrap_or_default().into_iter().chain(own).map(|t| t.id).collect()
}

#[tauri::command]
pub async fn set_liked(st: St<'_>, track: TrackMeta, liked: bool) -> Result<(), String> {
    if is_local(&track.id) {
        return st.local.set_liked(&track.id, liked).map_err(err);
    }
    st.app.core.set_liked(session_of(&st.app), &track, liked).await.map_err(err)
}

#[tauri::command]
pub async fn set_album_saved(st: St<'_>, album: AlbumMeta, saved: bool) -> Result<(), String> {
    st.app.core.set_album_saved(session_of(&st.app), &album, saved).await.map_err(err)
}

#[derive(Serialize)]
pub struct AlbumView {
    album: AlbumMeta,
    tracks: Vec<TrackMeta>,
    saved: bool,
}

#[tauri::command]
pub async fn album_view(st: St<'_>, id: String) -> Result<AlbumView, String> {
    if is_local(&id) {
        let (album, tracks) = st.local.album(&id).map_err(|_| "This album is not on this PC any more.")?;
        return Ok(AlbumView { album, tracks, saved: false });
    }
    let s = session_of(&st.app);
    let (album, tracks) = st.app.core.album(s, &id).await.map_err(err)?;
    let saved = st.app.core.db.is_album_saved(s.account, &album.id).unwrap_or(false);
    Ok(AlbumView { album, tracks, saved })
}

/// Real metadata for a pasted/opened track link (video id only).
#[tauri::command]
pub async fn track_meta(st: St<'_>, id: String) -> Result<TrackMeta, String> {
    let s = session_of(&st.app);
    st.app.core.track(s, &id).await.map_err(err)
}

/// Plain lyrics for one track, requested only by Theater Lyrics mode (cached in the core, max 64).
#[tauri::command]
pub async fn track_lyrics(st: St<'_>, id: String) -> Result<Option<TrackLyrics>, String> {
    if is_local(&id) {
        return Ok(st.local.lyrics(&id).filter(|l| l.timed.is_empty()).map(|l| TrackLyrics { text: l.text, source: "your file".into() }));
    }
    st.app.core.lyrics(&id).await.map_err(err)
}

/// Time-synced lyrics from LRCLIB. Sends title, artist, album and duration to lrclib.net.
/// On unless the user turned "Synced lyrics" off in Settings (then None). None also when nothing matches this recording.
#[tauri::command]
pub async fn track_lyrics_timed(
    st: St<'_>,
    id: String,
    title: String,
    artist: String,
    album: Option<String>,
    duration_s: Option<u32>,
) -> Result<Option<crate::lyrics_sync::TimedLyrics>, String> {
    if let Some(l) = is_local(&id).then(|| st.local.lyrics(&id)).flatten().filter(|l| l.timed.len() > 1) {
        return Ok(Some(crate::lyrics_sync::TimedLyrics { lines: l.timed, source: "your file".into() }));
    }
    if !flag(&st, "lyrics.lrclib", true) {
        return Ok(None);
    }
    crate::lyrics_sync::fetch(&title, &artist, album.as_deref(), duration_s).await
}

/// Audio effects profile (Phase 6): stored settings, defaults when none.
#[tauri::command]
pub fn audio_fx_get(st: St) -> crate::audio_fx::AudioFx {
    crate::controller::load_fx(&st.app.core.db).unwrap_or_default()
}

/// Apply and persist a profile. Returns what the bundled libmpv actually accepted.
#[tauri::command]
pub async fn audio_fx_set(st: St<'_>, fx: crate::audio_fx::AudioFx) -> Result<crate::audio_fx::FxReport, String> {
    st.player.set_fx(fx).await.ok_or_else(|| "audio engine did not answer".to_string())
}

#[tauri::command]
pub async fn audio_devices(st: St<'_>) -> Result<Vec<crate::audio_fx::AudioDevice>, String> {
    Ok(st.player.devices().await)
}

// ---- Phase 7.1: moods, saved artists, playlist descriptions ------------------------------

/// Provider mood and genre buttons. Needs the network; guests can read them.
#[tauri::command]
pub async fn mood_list(st: St<'_>) -> Result<Vec<music_core::domain::MoodCategory>, String> {
    st.app.core.moods().await.map_err(err)
}

#[tauri::command]
pub async fn mood_page(st: St<'_>, id: String) -> Result<Vec<music_core::domain::MoodSection>, String> {
    st.app.core.mood_playlists(&id).await.map_err(err)
}

/// Subscribed artists: refreshed from the account when signed in (a failed refresh keeps the cached list).
#[tauri::command]
pub async fn saved_artists_list(st: St<'_>) -> Result<Vec<ArtistMeta>, String> {
    let s = session_of(&st.app);
    if s.authenticated {
        let _ = st.app.core.refresh_saved_artists(s).await;
    }
    st.app.core.saved_artists(s).map_err(err)
}

#[tauri::command]
pub fn artist_is_saved(st: St, id: String) -> bool {
    let s = session_of(&st.app);
    st.app.core.is_artist_saved(s, &id).unwrap_or(false)
}

#[tauri::command]
pub async fn artist_set_saved(st: St<'_>, artist: ArtistMeta, saved: bool) -> Result<(), String> {
    st.app.core.set_artist_saved(session_of(&st.app), &artist, saved).await.map_err(err)
}

#[tauri::command]
pub fn playlist_prepare(st: St, playlist: PlaylistMeta) -> Result<(), String> {
    st.app.core.prepare_playlist(session_of(&st.app), &playlist).map_err(err)
}

#[tauri::command]
pub async fn playlist_description(st: St<'_>, id: String) -> Result<Option<String>, String> {
    st.app.core.playlist_description(session_of(&st.app), &id).await.map_err(err)
}

#[derive(Serialize)]
pub struct ArtistView {
    artist: ArtistMeta,
    tracks: Vec<TrackMeta>,
    albums: Vec<AlbumMeta>,
    playlists: Vec<PlaylistMeta>,
}

#[tauri::command]
pub async fn artist_view(st: St<'_>, id: String) -> Result<ArtistView, String> {
    if is_local(&id) {
        let (artist, tracks, albums) = st.local.artist(&id).map_err(|_| "This artist is not on this PC any more.")?;
        return Ok(ArtistView { artist, tracks, albums, playlists: vec![] });
    }
    let a = st.app.core.artist(session_of(&st.app), &id).await.map_err(err)?;
    Ok(ArtistView { artist: a.artist, tracks: a.tracks, albums: a.albums, playlists: a.playlists })
}

// ---- playlist management (16.4) ----------------------------------------------------------

#[tauri::command]
pub async fn playlist_create(st: St<'_>, title: String) -> Result<String, String> {
    st.app.core.create_playlist(session_of(&st.app), title.trim()).await.map_err(err)
}

#[tauri::command]
pub async fn playlist_rename(st: St<'_>, id: String, title: String) -> Result<(), String> {
    if is_local(&id) {
        return st.local.rename_list(&id, &title).map_err(err);
    }
    st.app.core.rename_playlist(session_of(&st.app), &id, title.trim()).await.map_err(err)
}

#[tauri::command]
pub async fn playlist_delete(st: St<'_>, id: String) -> Result<(), String> {
    if is_local(&id) {
        return st.local.delete_list(&id).map_err(err);
    }
    st.app.core.delete_playlist(session_of(&st.app), &id).await.map_err(err)
}

#[tauri::command]
pub async fn playlist_add(st: St<'_>, playlist_id: String, track: TrackMeta) -> Result<i64, String> {
    if is_local(&playlist_id) {
        return st.local.add_to_list(&playlist_id, &track.id).map_err(err);
    }
    if is_local(&track.id) {
        return Err("Your own files can only go into playlists of local files.".into());
    }
    st.app.core.add_to_playlist(session_of(&st.app), &playlist_id, &track).await.map_err(err)
}

/// Removes exactly one playlist entry (by its entry id), never every occurrence of the song.
#[tauri::command]
pub async fn playlist_remove(st: St<'_>, playlist_id: String, entry_id: i64) -> Result<(), String> {
    if is_local(&playlist_id) {
        return st.local.remove_from_list(&playlist_id, entry_id).map_err(err);
    }
    st.app.core.remove_entry(session_of(&st.app), &playlist_id, entry_id).await.map_err(err)
}

#[tauri::command]
pub async fn playlist_move(st: St<'_>, playlist_id: String, entry_id: i64, new_index: usize) -> Result<(), String> {
    if is_local(&playlist_id) {
        return st.local.move_in_list(&playlist_id, entry_id, new_index).map_err(err);
    }
    st.app.core.move_entry(session_of(&st.app), &playlist_id, entry_id, new_index).await.map_err(err)
}

#[tauri::command]
pub fn queue_move(st: St, id: u64, index: usize) {
    st.player.send(Cmd::MoveQueue { id, index });
}

#[tauri::command]
pub async fn home_recent(st: St<'_>) -> Result<Vec<HistoryEntry>, String> {
    let s = session_of(&st.app);
    if s.authenticated {
        let _ = st.app.core.refresh_history(s, false).await;
    }
    st.app.core.db.history(s.account, 60).map_err(err)
}

/// Home recommendations seeded from the user's own recent plays (core::recommend). Cached 30 min per account;
/// `force` is the explicit Refresh action. Empty = no history to seed from; error = every seed request failed.
#[tauri::command]
pub async fn home_recommendations(st: St<'_>, force: bool) -> Result<Vec<music_core::recommend::Recommendation>, String> {
    let s = session_of(&st.app);
    st.app.core.recommend(s, force).await.map(|(items, _)| items).map_err(err)
}

/// Shelves of the provider's own home page. Kept 30 min per account; `force` is the explicit Refresh action.
#[tauri::command]
pub async fn home_feed(st: St<'_>, force: bool) -> Result<Vec<music_core::discover::HomeShelf>, String> {
    st.app.core.home_feed(session_of(&st.app), force).await.map_err(err)
}

// ---- settings (27) -----------------------------------------------------------------------

#[derive(Serialize)]
pub struct Settings {
    quality: &'static str,
    history_sync: bool,
    stats_enabled: bool,
    similar_enabled: bool,
    lrclib_enabled: bool,
    discord_enabled: bool,
    discord_app_id: String,
    /// The app brings its own ID, so there is nothing to type in.
    discord_builtin: bool,
    discord_status: &'static str,
    token_endpoint: String,
}

fn flag(st: &AppState, key: &str, default: bool) -> bool {
    match st.app.core.db.get_setting(key).ok().flatten().as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => default,
    }
}

pub fn discord_enabled(st: &AppState) -> bool {
    flag(st, "discord.enabled", true)
}

pub fn discord_app_id(st: &AppState) -> String {
    crate::discord::app_id(st.app.core.db.get_setting("discord.app_id").ok().flatten())
}

pub fn quality_preset(app: &music_core::bootstrap::App) -> QualityPreset {
    QualityPrefs::load(&app.core.db, Platform::Windows).map(|p| p.wifi).unwrap_or(QualityPreset::Maximum)
}

#[tauri::command]
pub fn settings_get(st: St) -> Settings {
    Settings {
        quality: preset_to_str(quality_preset(&st.app)),
        history_sync: flag(&st, "history_sync", true),
        stats_enabled: flag(&st, "stats.enabled", true),
        similar_enabled: flag(&st, crate::controller::SIMILAR_SETTING, true),
        lrclib_enabled: flag(&st, "lyrics.lrclib", true),
        discord_enabled: discord_enabled(&st),
        discord_app_id: st.app.core.db.get_setting("discord.app_id").ok().flatten().unwrap_or_default(),
        discord_builtin: !crate::discord::APP_ID.is_empty(),
        discord_status: st.discord.status().label(),
        token_endpoint: st.app.core.db.get_setting("token.endpoint").ok().flatten().unwrap_or_default(),
    }
}

#[tauri::command]
pub fn settings_set(st: St, key: String, value: String) -> Result<(), String> {
    let db = &st.app.core.db;
    match key.as_str() {
        "quality" => {
            let p = preset_from_str(&value).ok_or("Unknown quality preset.")?;
            let mut prefs = QualityPrefs::load(db, Platform::Windows).map_err(err)?;
            prefs.wifi = p;
            prefs.cellular = p;
            prefs.save(db).map_err(err)?;
            st.player.send(Cmd::SetPreset(p));
        }
        "lyrics.lrclib" => db.set_setting("lyrics.lrclib", if value == "1" { "1" } else { "0" }).map_err(err)?,
        "stats.enabled" => {
            let on = value == "1";
            db.set_setting("stats.enabled", if on { "1" } else { "0" }).map_err(err)?;
            st.player.send(Cmd::SetStatsEnabled(on));
        }
        crate::controller::SIMILAR_SETTING => {
            let on = value == "1";
            db.set_setting(crate::controller::SIMILAR_SETTING, if on { "1" } else { "0" }).map_err(err)?;
            st.player.send(Cmd::SetSimilar(on));
        }
        "history_sync" => db.set_setting("history_sync", if value == "1" { "1" } else { "0" }).map_err(err)?,
        "discord.enabled" => {
            let on = value == "1";
            db.set_setting("discord.enabled", if on { "1" } else { "0" }).map_err(err)?;
            st.discord.set_enabled(on);
        }
        "discord.app_id" => {
            let v = value.trim();
            if !(v.is_empty() || (v.len() <= 24 && v.bytes().all(|b| b.is_ascii_digit()))) {
                return Err("A Discord Application ID is a number.".into());
            }
            db.set_setting("discord.app_id", v).map_err(err)?;
            st.discord.set_app_id(discord_app_id(&st));
        }
        "token.endpoint" => {
            let v = value.trim();
            if !v.is_empty() {
                music_core::potoken::LoopbackEndpoint::parse(v).map_err(|_| "The token provider must be a loopback http address (for example http://127.0.0.1:4416).")?;
            }
            db.set_setting("token.endpoint", v).map_err(err)?;
        }
        _ => return Err("Unknown setting.".into()),
    }
    Ok(())
}

#[tauri::command]
pub fn discord_status(st: St) -> &'static str {
    st.discord.status().label()
}

// ---- links (17) --------------------------------------------------------------------------

#[tauri::command]
pub fn link_parse(text: String) -> Result<links::Entity, String> {
    links::parse(&text).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn link_public(kind: String, id: String) -> Result<String, String> {
    let e = match kind.as_str() {
        "track" => links::Entity::Track(id),
        "album" => links::Entity::Album(id),
        "playlist" => links::Entity::Playlist(id),
        "artist" => links::Entity::Artist(id),
        _ => return Err("Unsupported link type.".into()),
    };
    links::public_link(&e).map_err(|e| e.to_string())
}

/// A link that launched the app (custom URI) before any window could receive it.
#[tauri::command]
pub fn take_pending_link(st: St) -> Option<String> {
    st.pending_link.lock().unwrap().take()
}


// ---- listening statistics & recap (Phase 5) ------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsExportResult {
    pub path: String,
    pub count: usize,
    pub bytes: usize,
}

#[tauri::command]
pub fn stats_query(
    st: St,
    since_utc: Option<i64>,
    until_utc: Option<i64>,
    top_limit: Option<usize>,
) -> Result<music_core::stats::StatsSummary, String> {
    let s = session_of(&st.app);
    st.app
        .core
        .db
        .query_stats(s.account, since_utc, until_utc, top_limit.unwrap_or(10))
        .map_err(err)
}

#[tauri::command]
pub async fn stats_clear(st: St<'_>) -> Result<u64, String> {
    st.player.clear_stats_session().await;
    let s = session_of(&st.app);
    st.app.core.db.clear_listens(s.account).map_err(err)
}

#[tauri::command]
pub fn stats_export(app: tauri::AppHandle, st: St) -> Result<StatsExportResult, String> {
    let s = session_of(&st.app);
    let rows = st.app.core.db.export_listens(s.account).map_err(err)?;
    let count = rows.len();
    let json = serde_json::to_string_pretty(&rows).map_err(err)?;
    let bytes = json.len();
    let dir = crate::data_dir(&app).join("exports");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let ts = music_core::db::now_secs();
    let file = dir.join(format!("listening-stats-{ts}.json"));
    std::fs::write(&file, json).map_err(err)?;
    Ok(StatsExportResult { path: file.to_string_lossy().into_owned(), count, bytes })
}

#[tauri::command]
pub fn on_repeat_tracks(st: St) -> Result<Vec<TrackMeta>, String> {
    let s = session_of(&st.app);
    let now = music_core::db::now_secs();
    let recent = st
        .app
        .core
        .db
        .on_repeat_tracks(s.account, now - 30 * 86_400, 20)
        .map_err(err)?;
    if recent.len() >= 3 {
        return Ok(recent);
    }
    st.app.core.db.on_repeat_tracks(s.account, 0, 20).map_err(err)
}

// ---- music video (v0.3.0 Phase 3). The UI surfaces arrive in Phase 4; these are the whole backend contract. ---------------

#[derive(Serialize)]
pub struct VideoProbe {
    /// Provider-supplied pairing: the only thing that may be shown as confirmed.
    pub linked: Option<LinkedVideo>,
    /// Vetted alternatives (covers and unrelated uploads already rejected). Never confirmed; selected manually.
    pub alternatives: Vec<AltVideo>,
}
#[derive(Serialize)]
pub struct LinkedVideo {
    pub video_id: String,
    pub thumbnail: Option<String>,
    pub mapped: bool,
}
#[derive(Serialize)]
pub struct AltVideo {
    pub video_id: String,
    pub title: String,
    pub channel: String,
    pub duration_s: Option<u32>,
    pub thumbnail: Option<String>,
    pub likely: bool,
    pub kind: &'static str,
}

/// What video exists for a track. `with_alternatives` runs the (rate-limited, on-demand) search; never at track start.
#[tauri::command]
pub async fn video_probe(st: St<'_>, app: tauri::AppHandle, track: TrackMeta, with_alternatives: bool) -> Result<VideoProbe, String> {
    let link = if is_local(&track.id) { None } else { st.app.core.video_link(&track.id).await.map_err(err)? };
    let linked = link.map(|l| LinkedVideo { video_id: l.video_id, thumbnail: l.thumbnail, mapped: !l.segments.is_empty() });
    let alternatives: Vec<AltVideo> = if with_alternatives {
        let found = st.app.core.other_videos(&track).await.map_err(err)?;
        found
            .into_iter()
            .filter(|c| linked.as_ref().map_or(true, |l| l.video_id != c.video_id))
            .map(|c| AltVideo { video_id: c.video_id, title: c.title, channel: c.channel, duration_s: c.duration_s, thumbnail: c.thumbnail, likely: c.confidence == music_core::video::Confidence::Likely, kind: c.kind })
            .collect()
    } else {
        Vec::new()
    };
    if let Some(first) = alternatives.first() {
        crate::version::prepare(app, track.id.clone(), first.video_id.clone());
    }
    Ok(VideoProbe { linked, alternatives })
}

fn quality_of(q: &str) -> crate::video::QualityChoice {
    match q.parse::<u32>() {
        Ok(h) => crate::video::QualityChoice::Manual(h),
        Err(_) => crate::video::QualityChoice::Auto { ceiling: crate::video_mgr::AUTO_MAX_HEIGHT },
    }
}

/// The pointer rests on this song: get its link ready so a click starts at once. Signed-in only, and limited per minute.
#[tauri::command]
pub fn prepare_track(st: St, id: String) {
    let ok = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok && session_of(&st.app).authenticated && st.ready.allow_hint() {
        st.player.send(Cmd::Prepare(Some(id)));
    }
}

/// A provider map the picture cannot follow counts as no map: the video then plays with its own sound.
fn usable((linked, map): (bool, Vec<crate::video::Segment>)) -> (bool, Vec<crate::video::Segment>) {
    if crate::video::picture_source("x", &map).is_some() { (linked, map) } else { (linked, Vec::new()) }
}

/// Open the video surface for the playing track. `video_id` = the track's own id for a video item, the provider-linked id, or a
/// user-picked alternative (`confirmed` false, needs `accept_unmapped`). `quality` = "auto" or a height; 1440/2160 need the 4K setting.
#[tauri::command]
pub async fn video_open(
    st: St<'_>,
    app: tauri::AppHandle,
    track_id: String,
    video_id: String,
    quality: String,
    rect: [i32; 4],
    accept_unmapped: bool,
) -> Result<crate::video_mgr::VideoStatus, String> {
    let mut ticket = st.video.reserve(&st, &track_id).ok_or("the track changed or is not ready")?;
    let playing = |id: &str| st.player.snapshot().version.as_ref().is_some_and(|v| v.video_id == id);
    let (mut confirmed, segments) = if video_id == track_id || playing(&video_id) {
        (true, Vec::new())
    } else {
        match tokio::time::timeout(ticket.remaining(), st.app.core.video_link(&track_id)).await
            .map_err(|_| "video lookup timed out")?.map_err(err)? {
            Some(l) if l.video_id == video_id => usable((true, l.segments.iter().map(|s| crate::video::Segment { start_ms: s.start_ms, twin_start_ms: s.twin_start_ms, duration_ms: s.duration_ms }).collect())),
            _ => (false, Vec::new()),
        }
    };
    // Without the provider's own timing, the picture only fits the sound it came with: play the video's sound, going on at the same
    // moment of the song.
    if video_id != track_id && segments.is_empty() && !playing(&video_id) && (confirmed || accept_unmapped) {
        if let Some(t) = crate::version::switch_to(&st, &app, &track_id, &video_id, confirmed, ticket).await? {
            ticket = t;
        }
        confirmed = true;
    }
    let allow_4k = flag(&st, "video.allow4k", false);
    let req = crate::video_mgr::OpenRequest { track_id, video_id, confirmed, segments, quality: quality_of(&quality), allow_4k, rect, accept_unmapped };
    Ok(st.video.open_reserved(&st, &app, req, ticket).await)
}

#[tauri::command]
pub async fn video_quality(st: St<'_>, app: tauri::AppHandle, quality: String) -> Result<crate::video_mgr::VideoStatus, String> {
    let allow_4k = flag(&st, "video.allow4k", false);
    Ok(st.video.set_quality(&st, &app, quality_of(&quality), allow_4k).await)
}

/// Where the picture goes, and which part of it to show there (without baked-in bars).
#[tauri::command]
pub async fn video_rect(st: St<'_>, app: tauri::AppHandle, rect: [i32; 4], part: Option<[f64; 4]>) -> Result<(), String> {
    let sane = part.filter(|p| p.iter().all(|v| (0.0..=1.0).contains(v)) && p[2] > 0.1 && p[3] > 0.1);
    st.player.send(Cmd::VideoPart(sane));
    st.video.set_rect(&app, rect).await;
    Ok(())
}

#[tauri::command]
pub async fn video_close(st: St<'_>, app: tauri::AppHandle) -> Result<(), String> {
    st.video.close(&st, &app).await;
    crate::version::switch_back(&st);
    Ok(())
}

#[derive(Serialize)]
pub struct VideoColors {
    #[serde(flatten)]
    colors: crate::bars::Colors,
    map: Vec<crate::video::Segment>,
}

/// The colours of a video over time, for the background around it. `None` until they are read.
#[tauri::command]
pub async fn video_colors(st: St<'_>, video_id: String) -> Result<Option<VideoColors>, String> {
    Ok(st.video.colors(&video_id).map(|(c, map)| VideoColors { colors: (*c).clone(), map }))
}

#[tauri::command]
pub fn video_status(st: St<'_>) -> crate::video_mgr::VideoStatus {
    st.video.status()
}
