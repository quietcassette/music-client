//! UniFFI bridge between `music_core` and the Kotlin Android app (REQUIREMENTS.md sections 3.3, 23).
//!
//! The Rust core is the logical authority for the queue, shuffle/repeat, N+1 pre-resolution,
//! bounded recovery and session persistence. Kotlin only (a) renders, (b) drives one Media3
//! ExoPlayer from the answers given here and (c) reports real player events back. Calls are
//! blocking; Kotlin must call them off the main thread.
//!
//! Nothing secret crosses this boundary except the signed stream URL (needed by the player) and the
//! user-pasted cookie text (import only). Credentials are sealed through the Kotlin `CredentialCipher`
//! (Android Keystore AES-GCM) before touching disk.

mod convert;

use convert::*;
use music_core::bootstrap::{open_app, App};
use music_core::clock::SystemClock;
use music_core::error::CoreError;
use music_core::books::is_book;
use music_core::local::is_local;
use music_core::models::{QueueEntryId, RepeatMode};
use music_core::queue::{
    load_session, save_session, Advance, Checkpointer, PersistEvent, PreviousAction, Queue, RemoveOutcome, Rng,
};
use music_core::recovery::{AfterFailure, FailureReport, RecoveryController, RecoveryOutcome};
use music_core::resolver::{should_preresolve, FailureKind, PrefetchKey, RustyPipePlayer};
use music_core::secure::BlobCipher;
use music_core::service::Session;
use music_core::stream::{CodecSupport, NetworkClass, Platform, QualityPrefs, ResolvedAudioSource};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

uniffi::setup_scaffolding!();

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("not authenticated")]
    NotAuthenticated,
    #[error("session invalid or expired")]
    SessionInvalid,
    #[error("network unavailable")]
    Network,
    #[error("remote error (status {code})")]
    Remote { code: u16 },
    #[error("unsupported: {msg}")]
    Unsupported { msg: String },
    #[error("not found: {msg}")]
    NotFound { msg: String },
    #[error("invalid input: {msg}")]
    InvalidInput { msg: String },
    #[error("storage error: {msg}")]
    Storage { msg: String },
    #[error("credential key invalidated; re-import session")]
    CredentialKeyInvalid,
    #[error("{msg}")]
    Other { msg: String },
}

impl From<CoreError> for FfiError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::NotAuthenticated => Self::NotAuthenticated,
            CoreError::SessionInvalid => Self::SessionInvalid,
            CoreError::Network => Self::Network,
            CoreError::RemoteStatus(code) => Self::Remote { code },
            CoreError::Unsupported(m) => Self::Unsupported { msg: m.into() },
            CoreError::NotFound(m) => Self::NotFound { msg: m.into() },
            CoreError::InvalidInput(m) => Self::InvalidInput { msg: m.into() },
            CoreError::CredentialKeyInvalid => Self::CredentialKeyInvalid,
            // Core messages never embed cookies, URLs or tokens (see error.rs).
            other => Self::Other { msg: other.to_string() },
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Keystore callback
// ---------------------------------------------------------------------------------------------

/// Implemented in Kotlin with a non-exportable Android Keystore AES-GCM key.
/// `decrypt` must throw `FfiError.CredentialKeyInvalid` when the key is gone or invalidated.
#[uniffi::export(with_foreign)]
pub trait CredentialCipher: Send + Sync {
    fn encrypt(&self, plain: Vec<u8>) -> Result<Vec<u8>, FfiError>;
    fn decrypt(&self, sealed: Vec<u8>) -> Result<Vec<u8>, FfiError>;
}

struct ForeignCipher(Arc<dyn CredentialCipher>);

fn to_core(e: FfiError) -> CoreError {
    match e {
        FfiError::CredentialKeyInvalid => CoreError::CredentialKeyInvalid,
        _ => CoreError::SecureStorage("keystore"),
    }
}

impl BlobCipher for ForeignCipher {
    fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>, CoreError> {
        self.0.encrypt(plain.to_vec()).map_err(to_core)
    }
    fn decrypt(&self, sealed: &[u8]) -> Result<Vec<u8>, CoreError> {
        self.0.decrypt(sealed.to_vec()).map_err(to_core)
    }
}

// ---------------------------------------------------------------------------------------------
// The object
// ---------------------------------------------------------------------------------------------

const PERSIST_INTERVAL_MS: u64 = 15_000;

#[derive(uniffi::Object)]
pub struct MusicCore {
    rt: tokio::runtime::Runtime,
    app: App,
    queue: Mutex<Queue>,
    prefetch: music_core::resolver::PrefetchSlot,
    recovery: Arc<RecoveryController<RustyPipePlayer>>,
    checkpoint: Mutex<Checkpointer>,
    clock: SystemClock,
    network: Mutex<NetworkClass>,
    restored: bool,
    links: music_core::links::Links,
    player_js: Arc<music_core::player_js::PlayerJs>,
    similar: Mutex<music_core::similar::Similar>,
    local: Arc<music_core::local::Local>,
    books: Arc<music_core::books::Books>,
    /// Own files in a row that could not be played.
    missing: std::sync::atomic::AtomicUsize,
}

/// One of the channels of the account; `id` is empty for its first one.
#[derive(uniffi::Record, Clone)]
pub struct AccountChannel {
    pub id: String,
    pub name: String,
    pub handle: String,
    pub photo: Option<String>,
    pub chosen: bool,
}

/// An own file as something to play: its path instead of a link.
fn file_source(path: &std::path::Path, track_id: String, entry: u64, generation: u64) -> StreamSource {
    let url = url::Url::from_file_path(path).map(String::from).unwrap_or_default();
    StreamSource { url, ..sound_source(path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref().unwrap_or_default(), track_id, entry, generation) }
}
fn sound_source(ext: &str, track_id: String, entry: u64, generation: u64) -> StreamSource {
    let mime = match ext {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "m4b" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "",
    };
    StreamSource { entry_id: entry, generation, track_id, url: String::new(), itag: 0, mime: mime.into(), bitrate_bps: 0, content_length: None, duration_ms: None, expires_at: None, client: "local".into(), cache_key: String::new(), authorization: None }
}

impl MusicCore {
    fn own_file(&self, track_id: &str, entry: u64, generation: u64) -> Option<StreamSource> {
        let p = self.local.path(track_id).filter(|p| p.is_file())?;
        Some(file_source(&p, track_id.into(), entry, generation))
    }
    /// Lock order: queue, then similar.
    fn sim(&self) -> std::sync::MutexGuard<'_, music_core::similar::Similar> {
        self.similar.lock().unwrap()
    }
    fn session(&self) -> Result<Session, FfiError> {
        Ok(self.app.auth.session()?)
    }
    fn q(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap()
    }
    fn prefs(&self) -> Result<QualityPrefs, FfiError> {
        Ok(QualityPrefs::load(&self.app.core.db, Platform::Android)?)
    }
    fn preset(&self) -> music_core::models::QualityPreset {
        let n = *self.network.lock().unwrap();
        self.prefs().map(|p| p.for_network(n)).unwrap_or(QualityPrefs::defaults(Platform::Android).for_network(n))
    }
    fn persist(&self, ev: PersistEvent) {
        if self.checkpoint.lock().unwrap().should_write(ev, &self.clock) {
            let _ = save_session(&self.app.core.db, &self.q());
        }
    }
    fn source_for(&self, src: &ResolvedAudioSource, entry: QueueEntryId, generation: u64) -> Option<StreamSource> {
        let account = self.session().map(|s| s.account).unwrap_or(0);
        stream_source(src, entry.0, generation, account)
    }
    fn advance(&self, a: Advance) -> AdvanceResult {
        advance_result(a)
    }
}

#[uniffi::export]
impl MusicCore {
    /// Opens (or creates) the app state in `data_dir` (app-private, backup-excluded) and restores
    /// the last queue session paused. Never autoplays.
    #[uniffi::constructor]
    pub fn open(data_dir: String, cipher: Arc<dyn CredentialCipher>) -> Result<Arc<Self>, FfiError> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("music-core")
            .build()
            .map_err(|_| FfiError::Other { msg: "runtime".into() })?;
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(|_| FfiError::Storage { msg: "data dir".into() })?;
        // RustyPipe construction needs a runtime context.
        let (app, books) = {
            let _g = rt.enter();
            let keys = music_core::secure::EncryptedFileStore::new(dir.join("books.bin"), Box::new(ForeignCipher(cipher.clone())));
            (open_app(&dir, Box::new(ForeignCipher(cipher)))?, Arc::new(music_core::books::Books::open(&dir.join("books"), Box::new(keys))?))
        };
        let player_js = Arc::new(music_core::player_js::PlayerJs::new(dir.join("player-js")));
        app.resolver.source().set_link_solver(player_js.clone());
        let similar_on = app.core.db.get_setting(music_core::similar::SETTING)?.as_deref() != Some("0");
        let links = music_core::links::Links::new(app.resolver.clone());
        let local = Arc::new(music_core::local::Local::open(&dir.join("local.db"))?);
        let (queue, restored) = match load_session(&app.core.db, Rng::from_system())? {
            Some(r) => (r.queue, true),
            None => (Queue::new(Rng::from_system()), false),
        };
        let recovery = Arc::new(RecoveryController::new(app.resolver.clone(), queue.generation_handle()));
        recovery.set_playing(false);
        Ok(Arc::new(Self {
            rt,
            app,
            queue: Mutex::new(queue),
            prefetch: Default::default(),
            recovery,
            checkpoint: Mutex::new(Checkpointer::new(PERSIST_INTERVAL_MS)),
            clock: SystemClock,
            network: Mutex::new(NetworkClass::Wifi),
            restored,
            links,
            player_js,
            similar: Mutex::new(music_core::similar::Similar::new(similar_on)),
            local,
            books,
            missing: Default::default(),
        }))
    }

    // ---- auth (6.x) ---------------------------------------------------------------------

    pub fn auth_status(&self) -> AuthStatus {
        self.app.auth.state().into()
    }

    pub fn validate_session(&self) -> AuthStatus {
        self.rt.block_on(self.app.auth.validate()).into()
    }

    /// Accepts a `Cookie:` header value/line or Netscape cookies.txt. The text is only used here
    /// and is not logged or stored in plaintext.
    pub fn import_cookies(&self, text: String) -> Result<AuthStatus, FfiError> {
        let is_txt = text.lines().any(|l| l.split('\t').count() >= 7);
        let st = if is_txt {
            self.rt.block_on(self.app.auth.import_cookies_txt(&text))?
        } else {
            self.rt.block_on(self.app.auth.import_cookie_header(normalize_header(&text)))?
        };
        self.prefetch.invalidate();
        Ok(st.into())
    }

    pub fn sign_out(&self) -> Result<(), FfiError> {
        self.rt.block_on(self.app.auth.sign_out())?;
        self.prefetch.invalidate();
        Ok(())
    }

    /// The channels of the signed-in account; each has its own library.
    pub fn channels(&self) -> Result<Vec<AccountChannel>, FfiError> {
        let v = self.rt.block_on(self.app.auth.channels())?;
        Ok(v.into_iter().map(|c| AccountChannel { id: c.id, name: c.name, handle: c.handle, photo: c.photo, chosen: c.chosen }).collect())
    }
    /// The listener has said which one to use.
    pub fn channel_asked(&self) -> bool {
        self.app.auth.channel_asked()
    }
    pub fn choose_channel(&self, id: String) -> Result<(), FfiError> {
        self.rt.block_on(self.app.auth.choose_channel(&id))?;
        self.prefetch.invalidate();
        Ok(())
    }

    // ---- settings -----------------------------------------------------------------------

    pub fn get_setting(&self, key: String) -> Result<Option<String>, FfiError> {
        Ok(self.app.core.db.get_setting(&key)?)
    }
    pub fn set_setting(&self, key: String, value: String) -> Result<(), FfiError> {
        self.app.core.db.set_setting(&key, &value)?;
        if key == music_core::similar::SETTING {
            let mut q = self.q();
            self.sim().set_on(&mut q, value != "0");
        }
        Ok(())
    }
    pub fn quality(&self) -> Result<QualitySettings, FfiError> {
        let p = self.prefs()?;
        Ok(QualitySettings { wifi: p.wifi.into(), cellular: p.cellular.into() })
    }
    pub fn set_quality(&self, q: QualitySettings) -> Result<(), FfiError> {
        QualityPrefs { wifi: q.wifi.into(), cellular: q.cellular.into() }.save(&self.app.core.db)?;
        self.prefetch.invalidate();
        Ok(())
    }
    /// Network class decides the quality preset of the next resolved track (10.4, 10.5).
    pub fn set_network(&self, n: NetworkKind) {
        let n: NetworkClass = n.into();
        let mut g = self.network.lock().unwrap();
        if *g != n {
            *g = n;
            self.prefetch.invalidate();
        }
    }

    // ---- library & search (14-16) --------------------------------------------------------

    pub fn liked_tracks(&self, force: bool) -> Result<Vec<Track>, FfiError> {
        let s = self.session()?;
        if s.authenticated {
            self.rt.block_on(self.app.core.refresh_liked_all(s, force))?;
        }
        Ok(self.app.core.db.liked_tracks(s.account)?.into_iter().map(Into::into).collect())
    }

    pub fn playlists(&self, force: bool) -> Result<Vec<Playlist>, FfiError> {
        let s = self.session()?;
        if s.authenticated {
            self.rt.block_on(self.app.core.refresh_playlists_all(s, force))?;
        }
        Ok(self.app.core.db.library_playlists(s.account)?.into_iter().map(Into::into).collect())
    }

    pub fn playlist_entries(&self, id: String, force: bool) -> Result<Vec<PlaylistEntry>, FfiError> {
        if is_local(&id) || music_core::home::is_mix(&id) {
            return self.playlist_entries_cached(id);
        }
        let s = self.session()?;
        self.rt.block_on(self.app.core.refresh_playlist_all(s, &id, force))?;
        Ok(self.app.core.db.playlist_entries(s.account, &id)?.into_iter().map(Into::into).collect())
    }

    // ---- local-only reads (never touch the network; used by Android Auto and instant UI) ----

    pub fn liked_cached(&self) -> Result<Vec<Track>, FfiError> {
        let s = self.session()?;
        Ok(self.app.core.db.liked_tracks(s.account)?.into_iter().map(Into::into).collect())
    }
    pub fn playlists_cached(&self) -> Result<Vec<Playlist>, FfiError> {
        let s = self.session()?;
        Ok(self.app.core.db.library_playlists(s.account)?.into_iter().map(Into::into).collect())
    }
    pub fn playlist_entries_cached(&self, id: String) -> Result<Vec<PlaylistEntry>, FfiError> {
        if music_core::home::is_mix(&id) {
            let m = self.app.core.mix(self.session()?, &id)?;
            return Ok(m.tracks.into_iter().enumerate().map(|(i, t)| PlaylistEntry { entry_id: i as i64, position: i as i64, track: t.into() }).collect());
        }
        if is_local(&id) {
            return Ok(self.local.list(&id)?.into_iter().enumerate().map(|(i, (e, t))| PlaylistEntry { entry_id: e, position: i as i64, track: t.into() }).collect());
        }
        let s = self.session()?;
        Ok(self.app.core.db.playlist_entries(s.account, &id)?.into_iter().map(Into::into).collect())
    }
    pub fn saved_albums_cached(&self) -> Result<Vec<Album>, FfiError> {
        let s = self.session()?;
        Ok(self.app.core.db.saved_albums(s.account)?.into_iter().map(Into::into).collect())
    }
    /// Recently played: remote history (when synced) plus genuine local plays, newest first.
    pub fn history_cached(&self, limit: u32) -> Result<Vec<HistoryItem>, FfiError> {
        let s = self.session()?;
        Ok(self.app.core.db.history(s.account, limit as i64)?.into_iter().map(Into::into).collect())
    }
    /// Local SQLite search only (instant results); remote results come from `search`.
    pub fn search_local(&self, query: String) -> Result<SearchResults, FfiError> {
        let s = self.session()?;
        Ok(self.app.core.search_local(s, &query)?.1.into())
    }

    pub fn saved_albums(&self, force: bool) -> Result<Vec<Album>, FfiError> {
        let s = self.session()?;
        if s.authenticated {
            self.rt.block_on(self.app.core.refresh_saved_albums_all(s, force))?;
        }
        self.saved_albums_cached()
    }
    /// Refresh remote history into the local cache (best effort); read it with `history_cached`.
    pub fn refresh_history(&self, force: bool) -> Result<(), FfiError> {
        let s = self.session()?;
        if s.authenticated {
            self.rt.block_on(self.app.core.refresh_history(s, force))?;
        }
        Ok(())
    }
    /// Real metadata for a track link (video id only; one network request, id validated by the core).
    pub fn track_meta(&self, video_id: String) -> Result<Track, FfiError> {
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.track(s, &video_id))?.into())
    }
    pub fn album(&self, id: String) -> Result<AlbumView, FfiError> {
        if is_local(&id) {
            let (album, tracks) = self.local.album(&id)?;
            return Ok(AlbumView { album: album.into(), tracks: tracks.into_iter().map(Into::into).collect(), saved: false });
        }
        let s = self.session()?;
        let (album, tracks) = self.rt.block_on(self.app.core.album(s, &id))?;
        let saved = self.app.core.db.is_album_saved(s.account, &album.id).unwrap_or(false);
        Ok(AlbumView { album: album.into(), tracks: tracks.into_iter().map(Into::into).collect(), saved })
    }
    pub fn artist(&self, id: String) -> Result<ArtistView, FfiError> {
        if is_local(&id) {
            let (a, t, al) = self.local.artist(&id)?;
            return Ok(ArtistView { artist: a.into(), tracks: t.into_iter().map(Into::into).collect(), albums: al.into_iter().map(Into::into).collect(), playlists: vec![] });
        }
        let s = self.session()?;
        let a = self.rt.block_on(self.app.core.artist(s, &id))?;
        Ok(ArtistView {
            artist: a.artist.into(),
            tracks: a.tracks.into_iter().map(Into::into).collect(),
            albums: a.albums.into_iter().map(Into::into).collect(),
            playlists: a.playlists.into_iter().map(Into::into).collect(),
        })
    }
    pub fn set_album_saved(&self, album: Album, saved: bool) -> Result<(), FfiError> {
        let s = self.session()?;
        let meta = music_core::domain::AlbumMeta {
            id: album.id, playlist_id: album.playlist_id, title: album.title, artist_name: album.artist_name,
            artist_id: album.artist_id, year: album.year, cover_url: album.cover_url,
        };
        Ok(self.rt.block_on(self.app.core.set_album_saved(s, &meta, saved))?)
    }

    /// Everything that matches, from YouTube Music and from what this device knows. Debounced; `None` when a newer search has begun.
    pub fn search(&self, query: String) -> Result<Option<SearchResults>, FfiError> {
        let s = self.session()?;
        let (ticket, _) = self.app.core.search_local(s, &query)?;
        Ok(self.rt.block_on(self.app.core.search_all(s, ticket, &query))?.map(Into::into))
    }

    // ---- own files on this phone (`music_core::local`) --------------------------------------
    // Albums, artists and playlists of own files open through the usual calls; their IDs begin with "local:".

    pub fn local_status(&self) -> LocalStatus {
        let s = self.local.status();
        LocalStatus { scanning: s.scanning, done: s.done as u32, songs: s.songs as u32, albums: s.albums as u32, roots: s.roots }
    }
    /// Show exactly these folders. Blocking: reads new files.
    pub fn local_set_folders(&self, paths: Vec<String>) -> Result<(), FfiError> {
        for r in self.local.roots()?.iter().filter(|r| !paths.iter().any(|p| std::path::Path::new(p) == r.as_path())) {
            self.local.remove_root(r)?;
        }
        for p in &paths {
            self.local.add_root(std::path::Path::new(p))?;
        }
        Ok(self.local.scan()?)
    }
    /// Blocking; quick when nothing has changed.
    pub fn local_scan(&self) -> Result<(), FfiError> {
        Ok(self.local.scan()?)
    }
    pub fn local_albums(&self) -> Vec<Album> {
        self.local.albums().into_iter().map(Into::into).collect()
    }
    pub fn local_artists(&self) -> Vec<Artist> {
        self.local.artists().into_iter().map(Into::into).collect()
    }
    pub fn local_tracks(&self) -> Vec<Track> {
        self.local.tracks().into_iter().map(Into::into).collect()
    }
    pub fn local_liked(&self) -> Result<Vec<Track>, FfiError> {
        Ok(self.local.liked()?.into_iter().map(Into::into).collect())
    }
    pub fn local_folder(&self, path: Option<String>) -> Result<LocalFolderView, FfiError> {
        let v = self.local.folder(path.as_deref())?;
        let folders = v.folders.into_iter().map(|f| LocalFolder { path: f.path, name: f.name, songs: f.songs as u32 }).collect();
        Ok(LocalFolderView { path: v.path, name: v.name, up: v.up, folders, tracks: v.tracks.into_iter().map(Into::into).collect() })
    }
    pub fn local_below(&self, path: String) -> Vec<Track> {
        self.local.below(&path).into_iter().map(Into::into).collect()
    }
    pub fn local_search(&self, query: String) -> SearchResults {
        self.local.search(&query, 20).into()
    }
    pub fn local_playlists(&self) -> Result<Vec<Playlist>, FfiError> {
        Ok(self.local.lists()?.into_iter().map(Into::into).collect())
    }
    pub fn local_create_playlist(&self, title: String) -> Result<String, FfiError> {
        Ok(self.local.create_list(&title)?)
    }
    /// The picture for a cover address of an own file, as it is in the file.
    pub fn local_cover(&self, address: String) -> Option<Vec<u8>> {
        self.local.cover(&address)
    }

    // ---- recommendations, moods, lyrics ----------------------------------------------------

    /// Home as it was made last, at once and without the network.
    pub fn home_cached(&self) -> Option<Home> {
        self.app.core.home_cached(self.session().ok()?).map(Into::into)
    }
    /// Home from playlists, likes and plays. Kept four hours; `force` makes a new one.
    pub fn home(&self, force: bool) -> Result<Home, FfiError> {
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.home(s, force))?.into())
    }
    pub fn moods(&self) -> Result<Vec<Mood>, FfiError> {
        Ok(self.rt.block_on(self.app.core.moods())?.into_iter().map(|m| Mood { id: m.id, name: m.name, is_mood: m.is_mood }).collect())
    }
    pub fn mood_shelves(&self, id: String) -> Result<Vec<Shelf>, FfiError> {
        let v = self.rt.block_on(self.app.core.mood_playlists(&id))?;
        Ok(v.into_iter().map(|m| Shelf { title: m.name, items: m.playlists.into_iter().map(|p| Item::List { playlist: p.into() }).collect() }).collect())
    }
    /// Lyrics in time with the song when there are any (LRCLIB, unless switched off), else the plain text. `None` = no lyrics.
    pub fn lyrics(&self, track: Track, duration_s: Option<u32>) -> Result<Option<Lyrics>, FfiError> {
        if is_book(&track.id) {
            return Ok(None);
        }
        let timed = self.app.core.db.get_setting("lyrics.lrclib")?.as_deref() != Some("0");
        let d = duration_s.or(track.duration_s);
        // Words that come with an own file go first.
        if let Some(l) = is_local(&track.id).then(|| self.local.lyrics(&track.id)).flatten() {
            let lines = if l.timed.len() > 1 { l.timed.into_iter().map(|x| LyricLine { ms: Some(x.ms), text: x.text }).collect() } else { l.text.lines().map(|t| LyricLine { ms: None, text: t.trim().into() }).collect() };
            return Ok(Some(Lyrics { lines, source: "your file".into() }));
        }
        self.rt.block_on(async {
            if timed {
                if let Ok(Some(l)) = music_core::lyrics_sync::fetch(&track.title, &track.artist_name, track.album_title.as_deref(), d).await {
                    return Ok(Some(Lyrics { lines: l.lines.into_iter().map(|x| LyricLine { ms: Some(x.ms), text: x.text }).collect(), source: l.source }));
                }
            }
            if is_local(&track.id) {
                return Ok(None);
            }
            let l = self.app.core.lyrics(&track.id).await?;
            Ok(l.map(|l| Lyrics { lines: l.text.lines().map(|t| LyricLine { ms: None, text: t.trim().into() }).collect(), source: l.source }))
        })
    }

    pub fn search_suggestions(&self, query: String) -> Result<Vec<String>, FfiError> {
        let s = self.session()?;
        let (ticket, _) = self.app.core.search_local(s, &query)?;
        Ok(self.rt.block_on(self.app.core.suggestions(ticket, &query))?.unwrap_or_default())
    }

    pub fn commit_search(&self, query: String) -> Result<(), FfiError> {
        Ok(self.app.core.commit_search(&query)?)
    }
    pub fn search_history(&self) -> Result<Vec<String>, FfiError> {
        Ok(self.app.core.db.search_history()?)
    }
    pub fn clear_search_history(&self) -> Result<(), FfiError> {
        Ok(self.app.core.db.clear_search_history()?)
    }

    // ---- playlist & library mutations (16.4) ---------------------------------------------

    pub fn set_liked(&self, track: Track, liked: bool) -> Result<(), FfiError> {
        if is_local(&track.id) {
            return Ok(self.local.set_liked(&track.id, liked)?);
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.set_liked(s, &track.into(), liked))?)
    }
    pub fn create_playlist(&self, title: String) -> Result<String, FfiError> {
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.create_playlist(s, &title))?)
    }
    pub fn rename_playlist(&self, id: String, title: String) -> Result<(), FfiError> {
        if is_local(&id) {
            return Ok(self.local.rename_list(&id, &title)?);
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.rename_playlist(s, &id, &title))?)
    }
    pub fn delete_playlist(&self, id: String) -> Result<(), FfiError> {
        if is_local(&id) {
            return Ok(self.local.delete_list(&id)?);
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.delete_playlist(s, &id))?)
    }
    pub fn add_to_playlist(&self, playlist_id: String, track: Track) -> Result<i64, FfiError> {
        if is_local(&playlist_id) {
            return Ok(self.local.add_to_list(&playlist_id, &track.id)?);
        }
        if is_local(&track.id) {
            return Err(FfiError::InvalidInput { msg: "own files only go into playlists of local files".into() });
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.add_to_playlist(s, &playlist_id, &track.into()))?)
    }
    pub fn remove_from_playlist(&self, playlist_id: String, entry_id: i64) -> Result<(), FfiError> {
        if is_local(&playlist_id) {
            return Ok(self.local.remove_from_list(&playlist_id, entry_id)?);
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.remove_entry(s, &playlist_id, entry_id))?)
    }
    pub fn move_in_playlist(&self, playlist_id: String, entry_id: i64, new_index: u32) -> Result<(), FfiError> {
        if is_local(&playlist_id) {
            return Ok(self.local.move_in_list(&playlist_id, entry_id, new_index as usize)?);
        }
        let s = self.session()?;
        Ok(self.rt.block_on(self.app.core.move_entry(s, &playlist_id, entry_id, new_index as usize))?)
    }

    // ---- queue (12) -----------------------------------------------------------------------

    pub fn queue_view(&self) -> QueueView {
        let q = self.q();
        queue_view(&q, &self.sim())
    }
    pub fn was_session_restored(&self) -> bool {
        self.restored
    }

    /// Replace the queue with `tracks` and select `start_index`. The caller then calls `start_entry`.
    pub fn play_tracks(&self, tracks: Vec<Track>, start_index: u32, context: PlaybackCtx) -> Result<Option<u64>, FfiError> {
        if !tracks.first().is_some_and(|t| is_book(&t.id)) {
            music_core::queue::drop_parked(&self.app.core.db);
        }
        let mut q = self.q();
        q.load_context(tracks.into_iter().map(Into::into).collect(), start_index as usize, context.into())?;
        self.sim().reset(false);
        self.prefetch.invalidate();
        let cur = q.current_id().map(|i| i.0);
        drop(q);
        self.persist(PersistEvent::QueueMutation);
        Ok(cur)
    }
    pub fn play_single(&self, track: Track) -> Option<u64> {
        music_core::queue::drop_parked(&self.app.core.db);
        let mut q = self.q();
        q.play_single(track.into());
        self.sim().reset(false);
        self.prefetch.invalidate();
        let cur = q.current_id().map(|i| i.0);
        drop(q);
        self.persist(PersistEvent::QueueMutation);
        cur
    }
    /// While a book plays the song joins the music that waits (0).
    pub fn play_next(&self, track: Track) -> u64 {
        if music_core::queue::add_to_parked(&self.app.core.db, &self.q(), &track.clone().into(), true) {
            return 0;
        }
        let id = self.q().play_next(track.into()).0;
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
        id
    }
    pub fn add_to_queue(&self, track: Track) -> u64 {
        if music_core::queue::add_to_parked(&self.app.core.db, &self.q(), &track.clone().into(), false) {
            return 0;
        }
        let id = {
            let mut q = self.q();
            self.sim().add_to_queue(&mut q, track.into()).0
        };
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
        id
    }
    /// `current_removed`: the removed entry was playing; follow `advance`.
    pub fn remove_from_queue(&self, entry_id: u64) -> RemoveResult {
        let out = self.q().remove(QueueEntryId(entry_id));
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
        match out {
            RemoveOutcome::NotFound => RemoveResult::NotFound,
            RemoveOutcome::Removed => RemoveResult::Removed,
            RemoveOutcome::CurrentRemoved(a) => RemoveResult::CurrentRemoved { advance: self.advance(a) },
        }
    }
    /// Remove everything after the current song.
    pub fn clear_upcoming(&self) {
        let mut q = self.q();
        self.sim().reset(true);
        q.clear_upcoming();
        drop(q);
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
    }
    /// Add songs like the current one when little is left. Blocks for the request; true when the queue grew.
    pub fn fill_similar(&self) -> bool {
        let want = {
            let q = self.q();
            if q.current_entry().is_some_and(|e| is_book(&e.track.id)) {
                return false; // songs do not follow a book
            }
            let w = self.sim().want(&q);
            w
        };
        let Some((ask, id)) = want else { return false };
        // Own files are followed by own files.
        let found = if is_local(&id) { Some(self.local.similar(&id, 25)) } else { self.rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(20), self.app.core.radio(&id)).await.ok()?.ok() }) };
        let grown = {
            let mut q = self.q();
            self.sim().answer(&mut q, ask, found)
        };
        if grown {
            self.prefetch.invalidate();
            self.persist(PersistEvent::QueueMutation);
        }
        grown
    }
    pub fn clear_queue(&self) {
        let mut q = self.q();
        self.sim().reset(true);
        q.clear();
        drop(q);
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
    }
    pub fn move_queue_entry(&self, entry_id: u64, new_index: u32) -> bool {
        let ok = self.q().move_entry(QueueEntryId(entry_id), new_index as usize);
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
        ok
    }
    pub fn select_entry(&self, entry_id: u64) -> bool {
        let ok = self.q().select(QueueEntryId(entry_id));
        self.prefetch.invalidate();
        ok
    }
    pub fn set_shuffle(&self, on: bool) {
        {
            let mut q = self.q();
            self.sim().set_shuffle(&mut q, on);
        }
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
    }
    pub fn set_repeat(&self, mode: RepeatKind) {
        {
            let mut q = self.q();
            self.sim().set_repeat(&mut q, mode.into());
        }
        self.prefetch.invalidate();
        self.persist(PersistEvent::QueueMutation);
    }
    /// Manual Next (ignores Repeat One).
    pub fn next(&self) -> AdvanceResult {
        let a = self.q().next();
        self.prefetch.invalidate();
        self.advance(a)
    }
    /// Previous rule (12.6): after 3000 ms seek to start, otherwise the previous entry.
    pub fn previous(&self, position_ms: u64) -> PreviousResult {
        let a = self.q().previous(position_ms);
        self.prefetch.invalidate();
        match a {
            PreviousAction::SeekToStart => PreviousResult::SeekToStart,
            PreviousAction::Play(id) => PreviousResult::Play { entry_id: id.0 },
            PreviousAction::Nothing => PreviousResult::Nothing,
        }
    }
    /// The player finished the current entry naturally. The queue decides what plays next.
    pub fn on_track_ended(&self) -> AdvanceResult {
        let a = self.q().on_track_ended();
        let r = self.advance(a);
        self.persist(PersistEvent::TrackTransition);
        r
    }
    /// What would play after the current entry (for gapless append / verification).
    pub fn peek_next(&self) -> Option<u64> {
        self.q().peek_next().map(|i| i.0)
    }

    // ---- playback orchestration (8.2, 8.3) -----------------------------------------------

    /// Begin playing `entry_id`: new generation, fresh recovery episode, resolve a fresh stream.
    /// A resolve failure is returned as `StartResult::Failed`; report it with `report_failure`.
    pub fn start_entry(&self, entry_id: u64, paused: bool) -> Result<StartResult, FfiError> {
        let id = QueueEntryId(entry_id);
        let (track_id, generation) = {
            let q = self.q();
            let Some(e) = q.entry(id) else { return Err(FfiError::NotFound { msg: "queue entry".into() }) };
            (e.track.id.clone(), q.generation_handle().bump())
        };
        self.recovery.reset_episode();
        self.recovery.set_playing(!paused);
        self.prefetch.invalidate();
        if is_book(&track_id) {
            if !paused {
                self.books.going_on();
            }
            return Ok(match self.book_source(&track_id, id.0, generation) {
                Ok(source) => StartResult::Source { source, generation },
                Err(e) => StartResult::Failed { kind: if matches!(e, CoreError::Network) { FailureClass::Network } else { FailureClass::ExpiredUrl }, generation },
            });
        }
        if is_local(&track_id) {
            return Ok(match self.own_file(&track_id, id.0, generation) {
                Some(source) => StartResult::Source { source, generation },
                None => StartResult::Failed { kind: FailureClass::Unavailable, generation },
            });
        }
        let session = self.session()?;
        let res = self.rt.block_on(self.links.get(&track_id, session, self.preset()));
        match res {
            Ok(src) => match self.source_for(&src, id, generation) {
                Some(s) => Ok(StartResult::Source { source: s, generation }),
                None => Ok(StartResult::Failed { kind: FailureClass::UnsupportedFormat, generation }),
            },
            Err(e) => Ok(StartResult::Failed { kind: e.kind.into(), generation }),
        }
    }

    /// Fetch a song's link ahead, so starting it later is immediate. Signed in only: as a guest one link takes many requests.
    /// The source is for warming the player's cache; starting the song goes through `start_entry` as always.
    pub fn prepare(&self, track_id: String) -> Option<StreamSource> {
        let session = self.session().ok().filter(|s| s.authenticated && !is_local(&track_id) && !is_book(&track_id))?;
        let src = self.rt.block_on(self.links.get(&track_id, session, self.preset())).ok()?;
        self.source_for(&src, QueueEntryId(0), 0)
    }
    /// Load what unscrambles links, so the next song does not wait for it. It is let go again after 90 s without use.
    pub fn warm_up(&self) {
        if self.session().is_ok_and(|s| s.authenticated) {
            self.rt.block_on(self.player_js.warm());
        }
    }
    /// The song after the current one, for `prepare`.
    pub fn next_track_id(&self) -> Option<String> {
        let q = self.q();
        let next = q.peek_next().filter(|n| Some(*n) != q.current_id())?;
        q.entry(next).map(|e| e.track.id.clone())
    }

    // ---- music video -----------------------------------------------------------------------

    /// What video there is for a song: the provider's own, else others to choose from.
    pub fn video_options(&self, track: Track) -> Result<VideoOptions, FfiError> {
        // A song without an album whose cover is a video still is a video itself.
        if track.album_id.is_none() && track.cover_url.as_deref().is_some_and(|u| u.contains("ytimg.com")) {
            return Ok(VideoOptions { linked: Some(track.id), choices: vec![] });
        }
        self.rt.block_on(async {
            let linked = if is_local(&track.id) { None } else { self.app.core.video_link(&track.id).await.ok().flatten().map(|l| l.video_id) };
            let choices = if linked.is_some() { vec![] } else { self.app.core.other_videos(&track.into()).await? };
            let choices = choices.into_iter().map(|c| VideoChoice { video_id: c.video_id, title: c.title, channel: c.channel, duration_s: c.duration_s, thumbnail: c.thumbnail }).collect();
            Ok(VideoOptions { linked, choices })
        })
    }

    /// Links for the picture (the best up to `max_height`) and the sound of a video.
    pub fn video_source(&self, entry_id: u64, track_id: String, video_id: String, max_height: u32) -> Result<VideoSource, FfiError> {
        use music_core::video::VideoCodecKind as V;
        let session = self.session()?;
        let generation = self.q().playback_generation();
        let fail = |_| FfiError::Other { msg: "this video could not be loaded".into() };
        let (streams, sound, link) = self.rt.block_on(async {
            tokio::join!(self.app.resolver.resolve_video(&video_id, session.authenticated), self.links.get(&video_id, session, self.preset()), async {
                if track_id == video_id || is_local(&track_id) { None } else { self.app.core.video_link(&track_id).await.ok().flatten() }
            })
        });
        let (streams, sound) = (streams.map_err(fail)?, sound.map_err(fail)?);
        // H.264 and VP9 have hardware decoders on every phone the app supports.
        let best = streams.into_iter().filter(|v| !v.hdr && matches!(v.codec, V::H264 | V::Vp9) && v.height <= max_height).max_by_key(|v| (v.height, v.codec == V::H264, v.fps));
        let v = best.ok_or_else(|| FfiError::Unsupported { msg: "no picture this phone can show".into() })?;
        let map = if track_id == video_id {
            Some(vec![Moment { song_ms: 0, video_ms: 0 }])
        } else {
            link.filter(|l| l.video_id == video_id && !l.segments.is_empty()).map(|l| l.segments.iter().map(|s| Moment { song_ms: s.start_ms, video_ms: s.twin_start_ms }).collect())
        };
        Ok(VideoSource {
            video_id, picture_url: v.url, picture_mime: if v.codec == V::H264 { "video/mp4" } else { "video/webm" }.into(), width: v.width, height: v.height,
            sound: self.source_for(&sound, QueueEntryId(entry_id), generation).ok_or_else(|| FfiError::Unsupported { msg: "no sound".into() })?, map,
        })
    }

    /// A small copy of a recording, only for comparing it with another ([`line_up`]).
    pub fn sample_source(&self, track_id: String) -> Result<StreamSource, FfiError> {
        if is_local(&track_id) {
            return self.own_file(&track_id, 0, 0).ok_or(FfiError::NotFound { msg: "file".into() });
        }
        let s = self.rt.block_on(self.links.get(&track_id, self.session()?, music_core::models::QualityPreset::DataSaver)).map_err(|_| FfiError::Network)?;
        self.source_for(&s, QueueEntryId(0), 0).ok_or(FfiError::Network)
    }

    pub fn current_generation(&self) -> u64 {
        self.q().playback_generation()
    }

    /// True when the next entry should be pre-resolved now (20 s left or 80 %).
    pub fn should_prefetch(&self, position_ms: u64, duration_ms: Option<u64>) -> bool {
        should_preresolve(position_ms, duration_ms)
    }

    /// Pre-resolve exactly the next entry. `None` when nothing to prefetch, already done, or it failed.
    pub fn prefetch_next(&self, current_entry: u64) -> Result<Option<StreamSource>, FfiError> {
        let Some(next) = self.q().peek_next() else { return Ok(None) };
        if next.0 == current_entry {
            return Ok(None); // Repeat One replays through the normal path
        }
        let Some(track_id) = self.q().entry(next).map(|e| e.track.id.clone()) else { return Ok(None) };
        if is_book(&track_id) {
            let generation = self.q().playback_generation();
            return Ok(self.book_source(&track_id, next.0, generation).ok());
        }
        if is_local(&track_id) {
            let generation = self.q().playback_generation();
            return Ok(self.own_file(&track_id, next.0, generation));
        }
        let session = self.session()?;
        let preset = self.preset();
        let key = PrefetchKey { entry: next, track_id: track_id.clone(), preset, session };
        let Some(ticket) = self.prefetch.claim(&key) else { return Ok(None) };
        let res = self.rt.block_on(self.links.get(&track_id, session, preset)).ok();
        let expected = {
            let q = self.q();
            q.peek_next().and_then(|n| q.entry(n).map(|e| PrefetchKey { entry: n, track_id: e.track.id.clone(), preset, session }))
        };
        if !self.prefetch.complete(ticket, expected.as_ref(), res) {
            return Ok(None);
        }
        let generation = self.q().playback_generation();
        Ok(self.prefetch.take(&key, &self.clock).and_then(|s| self.source_for(&s, next, generation)))
    }

    /// Real playback progress from the player. Resets failure streaks after 5 s of verified progress
    /// and throttles session checkpoints.
    pub fn report_progress(&self, entry_id: u64, generation: u64, position_ms: u64, client: Option<String>) {
        if position_ms > 1000 {
            self.missing.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        self.recovery.note_position(QueueEntryId(entry_id), generation, position_ms, client.as_deref().and_then(parse_client));
        self.q().set_position_ms(position_ms);
        self.note_book(position_ms, false);
        self.persist(PersistEvent::PositionTick);
    }

    pub fn note_seek(&self, position_ms: u64) {
        self.recovery.note_seek(position_ms);
        self.q().set_position_ms(position_ms);
        self.note_book(position_ms, false);
        self.persist(PersistEvent::Seek);
    }

    /// User intent (play/pause) so a recovery reload resumes only when playback was wanted.
    pub fn set_playing(&self, playing: bool, position_ms: u64) {
        self.recovery.set_playing(playing);
        if !playing {
            self.q().set_position_ms(position_ms);
            self.note_book(position_ms, true);
            self.persist(PersistEvent::Pause);
        }
    }

    /// Persist the session now (pause timeout, task removal, service destroy).
    pub fn save_session(&self, position_ms: u64) -> Result<(), FfiError> {
        let mut q = self.q();
        q.set_position_ms(position_ms);
        Ok(save_session(&self.app.core.db, &q)?)
    }

    /// The player failed. Decide what to do (max 2 attempts per episode, stale generations dropped).
    pub fn report_failure(
        &self,
        entry_id: u64,
        generation: u64,
        position_ms: u64,
        kind: FailureClass,
        failed_client: Option<String>,
        itag: Option<u32>,
    ) -> Result<RecoveryAction, FfiError> {
        let id = QueueEntryId(entry_id);
        let Some(track_id) = self.q().entry(id).map(|e| e.track.id.clone()) else { return Ok(RecoveryAction::Ignore) };
        if is_book(&track_id) {
            if generation != self.current_generation() {
                return Ok(RecoveryAction::Ignore);
            }
            if matches!(kind, FailureClass::Network | FailureClass::Timeout) {
                return Ok(RecoveryAction::WaitForConnectivity);
            }
            let n = self.missing.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as u32;
            let stop = |r: &str| Ok(RecoveryAction::Stop { reason: r.into() });
            if n >= 3 {
                self.missing.store(0, std::sync::atomic::Ordering::Relaxed);
                return stop("this book cannot be played");
            }
            // Asking again also renews the key.
            return match self.book_source(&track_id, entry_id, generation) {
                Ok(source) => Ok(RecoveryAction::Reload { source, seek_ms: position_ms, resume: true, attempt: n + 1 }),
                Err(CoreError::Network) => Ok(RecoveryAction::WaitForConnectivity),
                Err(CoreError::SessionInvalid | CoreError::NotAuthenticated) => stop("sign in to Audiobookshelf again"),
                Err(_) => stop("this book is not on the server any more"),
            };
        }
        if is_local(&track_id) {
            if generation != self.current_generation() {
                return Ok(RecoveryAction::Ignore);
            }
            // The file is missing or damaged: go on with the next, but not round and round through a list of such files.
            let n = self.missing.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut q = self.q();
            if n >= q.len() {
                return Ok(RecoveryAction::Stop { reason: "this file is missing or cannot be played".into() });
            }
            let adv = q.on_track_ended();
            drop(q);
            return Ok(match adv {
                Advance::Play(_) => RecoveryAction::Skip { advance: self.advance(adv) },
                _ => RecoveryAction::Stop { reason: "this file is missing or cannot be played".into() },
            });
        }
        self.links.forget(&track_id);
        let session = self.session()?;
        let report = FailureReport {
            entry: id,
            track_id,
            generation,
            position_ms,
            kind: FailureKind::from(kind),
            failed_client: failed_client.as_deref().and_then(parse_client),
            itag,
            session,
            preset: self.preset(),
            support: CodecSupport::default(),
        };
        let outcome = self.rt.block_on(self.recovery.recover(report));
        let after = |a: AfterFailure, kind: FailureKind| match a {
            AfterFailure::Advance => {
                let adv = self.q().on_track_ended();
                self.prefetch.invalidate();
                RecoveryAction::Skip { advance: self.advance(adv) }
            }
            AfterFailure::Stop => RecoveryAction::Stop { reason: format!("{kind:?}") },
            AfterFailure::WaitForConnectivity => RecoveryAction::WaitForConnectivity,
        };
        Ok(match outcome {
            RecoveryOutcome::Reload { source, seek_ms, resume, attempt } => match self.source_for(&source, id, generation) {
                Some(s) => RecoveryAction::Reload { source: s, seek_ms, resume, attempt },
                None => RecoveryAction::Stop { reason: "UnsupportedFormat".into() },
            },
            RecoveryOutcome::Stale | RecoveryOutcome::Ignored => RecoveryAction::Ignore,
            RecoveryOutcome::WaitForConnectivity => RecoveryAction::WaitForConnectivity,
            RecoveryOutcome::NotRecoverable { kind, after: a } | RecoveryOutcome::Exhausted { last: kind, after: a } => after(a, kind),
        })
    }

    /// The player moved on its own to the already-appended, pre-resolved entry (gapless). Starts a
    /// fresh recovery episode and returns the generation that now applies to it.
    pub fn adopt_entry(&self, _entry_id: u64) -> u64 {
        self.recovery.reset_episode();
        self.recovery.set_playing(true);
        self.q().playback_generation()
    }

    /// Record a genuine local play for local-first views.
    pub fn record_play(&self, track: Track) -> Result<(), FfiError> {
        if is_book(&track.id) {
            return Ok(());
        }
        let s = self.session()?;
        Ok(self.app.core.record_play(s, &track.into())?)
    }
}

fn anchors(map: &[Moment]) -> Vec<music_core::align::Anchor> {
    map.iter().map(|m| music_core::align::Anchor { song_ms: m.song_ms, video_ms: m.video_ms }).collect()
}

/// Where two recordings of a song line up, found by comparing them (mono, 8000 samples a second, 16 bit little endian). `None` = they do not match.
#[uniffi::export]
pub fn line_up(song: Vec<u8>, video: Vec<u8>) -> Option<Vec<Moment>> {
    let pcm = |b: Vec<u8>| b.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>();
    let (a, b) = (pcm(song), pcm(video));
    if a.len().min(b.len()) < music_core::align::RATE * 20 {
        return None;
    }
    music_core::align::compare(&a, &b).map(|v| v.iter().map(|a| Moment { song_ms: a.song_ms, video_ms: a.video_ms }).collect())
}
#[uniffi::export]
pub fn song_time(map: Vec<Moment>, video_ms: i64) -> i64 {
    music_core::align::to_song(&anchors(&map), video_ms)
}
#[uniffi::export]
pub fn video_time(map: Vec<Moment>, song_ms: i64) -> i64 {
    music_core::align::to_video(&anchors(&map), song_ms)
}

/// Core crate version string, used by the app's UniFFI smoke check.
#[uniffi::export]
pub fn core_ping() -> String {
    format!("music_core ok; repeat default {:?}", RepeatMode::Off)
}

/// Accepts a bare header value or a raw `Cookie: ...` line (any case, optional quotes).
pub fn normalize_header(text: &str) -> String {
    let t = text.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let t = match t.get(..7) {
        Some(p) if p.eq_ignore_ascii_case("cookie:") => &t[7..],
        _ => t,
    };
    t.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").trim().to_string()
}

mod books;
#[cfg(test)]
mod tests;
