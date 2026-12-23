//! Services on top of `Db` + `Remote`: auth state machine, local-first search,
//! TTL refresh/pagination, optimistic mutations with rollback, history.
//! (REQUIREMENTS.md sections 6.3, 14.4-14.6, 15, 16.)

use crate::db::{Db, GUEST_ACCOUNT};
use crate::domain::*;
use crate::error::{CoreError, CoreResult};
use crate::models::AuthState;
use crate::remote::{AuthBackend, Remote, SearchKind};
use crate::secure::AccountHint;
use crate::store::{RefreshToken, Scope, DEFAULT_TTL_SECS};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Album pages are immutable enough to reuse for a while; a repeat open is instant instead of a ~0.5-1 s round trip.
const ALBUM_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const ALBUM_CACHE_MAX: usize = 48;
type AlbumEntry = (Instant, (AlbumMeta, Vec<TrackMeta>));

/// Who is acting. `account` scopes all private rows; `authenticated` gates
/// remote account calls and mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub account: i64,
    pub authenticated: bool,
}

impl Session {
    pub const GUEST: Session = Session { account: GUEST_ACCOUNT, authenticated: false };
    fn require_auth(&self) -> CoreResult<()> {
        if self.authenticated { Ok(()) } else { Err(CoreError::NotAuthenticated) }
    }
}

// ---------------------------------------------------------------------------
// Auth state machine (section 6.3)
// ---------------------------------------------------------------------------

pub struct AuthManager<B: AuthBackend> {
    backend: B,
    db: Arc<Db>,
    account: AccountHint,
    state: Mutex<AuthState>,
}

impl<B: AuthBackend> AuthManager<B> {
    /// `account` must be the same hint passed to `SecureCacheStorage`.
    pub fn new(backend: B, db: Arc<Db>, account: AccountHint) -> Self {
        // A stored session (hint filled by cache read) starts as Validating-pending:
        // callers must run `validate()` once; the UI never waits on it.
        let initial = if account.lock().unwrap().is_some() { AuthState::Validating } else { AuthState::NoSession };
        Self { backend, db, account, state: Mutex::new(initial) }
    }

    pub fn state(&self) -> AuthState {
        *self.state.lock().unwrap()
    }

    fn set(&self, s: AuthState) {
        *self.state.lock().unwrap() = s;
    }

    /// Current acting identity. Expired/invalid sessions act as guest so cached
    /// private data is not shown to an unauthenticated user.
    pub fn session(&self) -> CoreResult<Session> {
        let state = self.state();
        let key = self.account.lock().unwrap().clone();
        match (state, key) {
            (AuthState::Authenticated | AuthState::TemporarilyUnavailable | AuthState::Validating, Some(k)) => Ok(Session {
                account: self.db.ensure_account(&k)?,
                authenticated: state == AuthState::Authenticated,
            }),
            _ => Ok(Session::GUEST),
        }
    }

    pub fn enter_guest(&self) {
        self.set(AuthState::Guest);
    }

    /// Single-shot validation; never loops. Network trouble does not invalidate.
    pub async fn validate(&self) -> AuthState {
        if self.account.lock().unwrap().is_none() {
            self.set(AuthState::NoSession);
            return self.state();
        }
        self.set(AuthState::Validating);
        let next = match self.backend.check().await {
            Ok(()) => AuthState::Authenticated,
            Err(CoreError::SessionInvalid) | Err(CoreError::NotAuthenticated) => AuthState::InvalidOrExpired,
            Err(_) => AuthState::TemporarilyUnavailable,
        };
        self.set(next);
        next
    }

    pub async fn import_cookie_header(&self, cookie: String) -> CoreResult<AuthState> {
        self.set(AuthState::Validating);
        self.finish_import(self.backend.set_cookie_header(cookie).await)
    }

    pub async fn import_cookies_txt(&self, text: &str) -> CoreResult<AuthState> {
        self.set(AuthState::Validating);
        self.finish_import(self.backend.set_cookies_txt(text).await)
    }

    fn finish_import(&self, r: CoreResult<()>) -> CoreResult<AuthState> {
        match r {
            Ok(()) => {
                self.set(AuthState::Authenticated);
                let _ = self.db.set_setting(CHANNEL_ASKED, "0");
                Ok(AuthState::Authenticated)
            }
            Err(e) => {
                // Failed import never destroys an existing working session's state record
                // beyond classification: invalid vs. temporary.
                self.observe_error(&e);
                Err(e)
            }
        }
    }

    /// Feed any service error here so state tracks reality (no retry loops).
    pub fn observe_error(&self, e: &CoreError) {
        match e {
            CoreError::SessionInvalid => self.set(AuthState::InvalidOrExpired),
            CoreError::Network if self.state() == AuthState::Authenticated => self.set(AuthState::TemporarilyUnavailable),
            CoreError::Network if self.state() == AuthState::Validating => self.set(AuthState::TemporarilyUnavailable),
            _ => {}
        }
    }

    /// Remove credentials and purge this account's cached private data.
    pub async fn sign_out(&self) -> CoreResult<()> {
        let key = self.account.lock().unwrap().clone();
        self.backend.remove().await?;
        if let Some(k) = key {
            let id = self.db.ensure_account(&k)?;
            self.db.purge_account(id)?;
        }
        self.set(AuthState::NoSession);
        Ok(())
    }
}

/// The listener has said which channel to use. Forgotten with every new sign-in, which begins with the first channel.
const CHANNEL_ASKED: &str = "account.channel_asked";

impl AuthManager<crate::remote::RustyPipeRemote> {
    pub fn channel_asked(&self) -> bool {
        self.db.get_setting(CHANNEL_ASKED).ok().flatten().as_deref() == Some("1")
    }
    /// The channels of the signed-in account.
    pub async fn channels(&self) -> CoreResult<Vec<Channel>> {
        self.session()?.require_auth()?;
        self.backend.channels().await
    }
    /// Use the library of this channel from now on (empty = the account's first one). What was listened to on this device stays with the
    /// listener: the statistics move along.
    pub async fn choose_channel(&self, id: &str) -> CoreResult<()> {
        let known = self.channels().await?;
        let c = known.iter().find(|c| c.id == id).ok_or(CoreError::NotFound("channel"))?;
        self.db.set_setting(CHANNEL_ASKED, "1")?;
        if c.chosen {
            return Ok(());
        }
        let before = self.session()?.account;
        self.backend.set_channel(Some(id.to_owned()).filter(|i| !i.is_empty())).await?;
        let after = self.session()?.account;
        self.db.move_listens(before, after)
    }
}

// ---------------------------------------------------------------------------
// Core services
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// Data replaced from the network.
    Applied,
    /// Still within TTL; nothing fetched.
    Fresh,
    /// A newer local mutation happened during the fetch; result discarded.
    Superseded,
}

/// Identifies one remote search round. Older tickets are discarded.
#[derive(Debug, Clone, Copy)]
pub struct SearchTicket(u64);

pub const LYRICS_CACHE_MAX: usize = 64;

impl Core<crate::remote::RustyPipeRemote> {
    /// Developer diagnostic (see `RustyPipeRemote::playlist_diag`).
    pub async fn playlist_diag(&self, id: &str) -> CoreResult<String> {
        self.remote.playlist_diag(id).await
    }
    /// Recommendation shelves from the provider's home page, kept for a while per account.
    pub async fn home_feed(&self, s: Session, force: bool) -> CoreResult<Vec<crate::discover::HomeShelf>> {
        if !force {
            if let Some((_, v)) = self.home_cache.lock().unwrap().get(&s.account).filter(|(at, _)| at.elapsed() < crate::recommend::REC_TTL) {
                return Ok(v.clone());
            }
        }
        let v = self.remote.home_feed().await?;
        self.db.cache_search_results(s.account, &SearchResults::from_items(v.iter().flat_map(|x| x.items.clone()).collect()))?;
        let mut c = self.home_cache.lock().unwrap();
        if c.len() >= 8 { c.clear(); }
        c.insert(s.account, (std::time::Instant::now(), v.clone()));
        Ok(v)
    }
}

pub struct Core<R: Remote> {
    pub db: Arc<Db>,
    pub(crate) remote: Arc<R>,
    mutations: tokio::sync::Mutex<()>,
    search_gen: AtomicU64,
    suggest_inflight: Mutex<Option<String>>,
    local_id: AtomicU64,
    album_cache: Mutex<HashMap<(i64, String), AlbumEntry>>,
    lyrics_cache: Mutex<Vec<(String, Option<TrackLyrics>)>>,
    home_cache: Mutex<HashMap<i64, (std::time::Instant, Vec<crate::discover::HomeShelf>)>>,
    pub(crate) rec_cache: Mutex<HashMap<i64, crate::recommend::RecEntry>>,
    pub ttl_secs: i64,
    pub debounce: Duration,
}

impl<R: Remote> Core<R> {
    pub fn new(db: Arc<Db>, remote: Arc<R>) -> Self {
        Self {
            db,
            remote,
            mutations: tokio::sync::Mutex::new(()),
            search_gen: AtomicU64::new(0),
            suggest_inflight: Mutex::new(None),
            local_id: AtomicU64::new(0),
            album_cache: Mutex::new(HashMap::new()),
            lyrics_cache: Mutex::new(Vec::new()),
            rec_cache: Mutex::new(HashMap::new()),
            home_cache: Mutex::new(HashMap::new()),
            ttl_secs: DEFAULT_TTL_SECS,
            debounce: Duration::from_millis(300),
        }
    }

    // ---- search (16.1-16.3) ---------------------------------------------------

    /// Immediate local results; also starts a new generation, superseding in-flight remote work.
    pub fn search_local(&self, s: Session, query: &str) -> CoreResult<(SearchTicket, SearchResults)> {
        let ticket = SearchTicket(self.search_gen.fetch_add(1, Ordering::SeqCst) + 1);
        Ok((ticket, self.db.search_local(s.account, query, 25)?))
    }

    /// Debounced remote search. `Ok(None)` = superseded by newer input, drop it.
    pub async fn search_remote(&self, s: Session, ticket: SearchTicket, query: &str) -> CoreResult<Option<SearchResults>> {
        tokio::time::sleep(self.debounce).await;
        if self.search_gen.load(Ordering::SeqCst) != ticket.0 || query.trim().is_empty() {
            return Ok(None);
        }
        let page = self.remote.search(query.trim(), None).await?;
        if self.search_gen.load(Ordering::SeqCst) != ticket.0 {
            return Ok(None);
        }
        let mut results = SearchResults::from_items(page.items);
        // The mixed endpoint can come back with only video-type items (dropped as non-audio), e.g. a song
        // whose top hit is its music video. Retry once as a typed Songs search before reporting nothing.
        if results.tracks.is_empty() && results.albums.is_empty() && results.artists.is_empty() && results.playlists.is_empty() {
            if let Ok(p) = self.remote.search(query.trim(), Some(SearchKind::Tracks)).await {
                if self.search_gen.load(Ordering::SeqCst) != ticket.0 {
                    return Ok(None);
                }
                results = SearchResults::from_items(p.items);
            }
        }
        self.db.cache_search_results(s.account, &results)?;
        Ok(Some(results))
    }

    /// Every category at once, debounced, joined with what this device knows. The provider's mixed page (`search_remote`) shows only a
    /// few items of it. `Ok(None)` = superseded; an error only when every category failed.
    pub async fn search_all(&self, s: Session, ticket: SearchTicket, query: &str) -> CoreResult<Option<SearchResults>> {
        let q = query.trim();
        let old = || self.search_gen.load(Ordering::SeqCst) != ticket.0;
        tokio::time::sleep(self.debounce).await;
        if old() || q.is_empty() {
            return Ok(None);
        }
        let get = |k| self.remote.search(q, Some(k));
        let (t, al, ar, p) = tokio::join!(get(SearchKind::Tracks), get(SearchKind::Albums), get(SearchKind::Artists), get(SearchKind::Playlists));
        if old() {
            return Ok(None);
        }
        let (mut items, mut failed) = (Vec::new(), Vec::new());
        for r in [t, al, ar, p] {
            match r { Ok(p) => items.extend(p.items), Err(e) => failed.push(e) }
        }
        if failed.len() == 4 {
            return Err(failed.swap_remove(0));
        }
        let found = SearchResults::from_items(items);
        let local = self.db.search_local(s.account, q, 15)?;
        self.db.cache_search_results(s.account, &found)?;
        Ok(Some(crate::find::merge(q, found, local)))
    }

    /// Songs like this one, in the provider's order.
    pub async fn radio(&self, video_id: &str) -> CoreResult<Vec<TrackMeta>> {
        self.remote.radio(video_id).await
    }

    /// Category-specific remote search with pagination (not debounced).
    pub async fn search_category(&self, s: Session, query: &str, kind: SearchKind) -> CoreResult<Page<SearchItem>> {
        let page = self.remote.search(query.trim(), Some(kind)).await?;
        self.db.cache_search_results(s.account, &SearchResults::from_items(page.items.clone()))?;
        Ok(page)
    }

    pub async fn search_more(&self, s: Session, c: &Continuation) -> CoreResult<Page<SearchItem>> {
        let page = self.remote.search_next(c).await?;
        self.db.cache_search_results(s.account, &SearchResults::from_items(page.items.clone()))?;
        Ok(page)
    }

    /// Call when the user submits a search.
    pub fn commit_search(&self, query: &str) -> CoreResult<()> {
        self.db.add_search_history(query)
    }

    /// Debounced suggestions; `Ok(None)` when superseded or an identical request is already running.
    pub async fn suggestions(&self, ticket: SearchTicket, query: &str) -> CoreResult<Option<Vec<String>>> {
        let q = query.trim().to_string();
        if q.is_empty() {
            return Ok(None);
        }
        tokio::time::sleep(self.debounce).await;
        if self.search_gen.load(Ordering::SeqCst) != ticket.0 {
            return Ok(None);
        }
        {
            let mut g = self.suggest_inflight.lock().unwrap();
            if g.as_deref() == Some(q.as_str()) {
                return Ok(None);
            }
            *g = Some(q.clone());
        }
        let r = self.remote.suggestions(&q).await;
        *self.suggest_inflight.lock().unwrap() = None;
        if self.search_gen.load(Ordering::SeqCst) != ticket.0 {
            return Ok(None);
        }
        r.map(Some)
    }

    // ---- refresh + pagination (14.4, 14.5) ----------------------------------------

    async fn refresh_scope<T, Fut>(
        &self,
        s: Session,
        scope: Scope,
        force: bool,
        fetch: impl FnOnce() -> Fut,
        apply: impl FnOnce(&Db, &RefreshToken, &[T], Option<&Continuation>) -> CoreResult<bool>,
    ) -> CoreResult<Refresh>
    where
        Fut: Future<Output = CoreResult<Page<T>>>,
    {
        // Public playlists (mood and search results) are readable without an account; every other scope is private.
        if !matches!(scope, Scope::Playlist(_)) { s.require_auth()?; }
        if !force && !self.db.is_stale(s.account, &scope, self.ttl_secs)? {
            return Ok(Refresh::Fresh);
        }
        let token = self.db.begin_refresh(s.account, &scope)?;
        // A failed fetch leaves cached data untouched.
        let page = fetch().await?;
        Ok(if apply(&self.db, &token, &page.items, page.next.as_ref())? { Refresh::Applied } else { Refresh::Superseded })
    }

    /// Load the next stored page. Ok(false) = nothing more.
    async fn more_scope<T, Fut>(
        &self,
        s: Session,
        scope: Scope,
        fetch: impl FnOnce(Continuation) -> Fut,
        apply: impl FnOnce(&Db, &RefreshToken, &Continuation, &[T], Option<&Continuation>) -> CoreResult<()>,
    ) -> CoreResult<bool>
    where
        Fut: Future<Output = CoreResult<Page<T>>>,
    {
        if !matches!(scope, Scope::Playlist(_)) { s.require_auth()?; }
        let state = self.db.fetch_state(s.account, &scope)?;
        let Some(c) = state.continuation.map(Continuation) else { return Ok(false) };
        let token = RefreshToken { account: s.account, scope, epoch: state.epoch };
        let page = fetch(c.clone()).await?;
        apply(&self.db, &token, &c, &page.items, page.next.as_ref())?;
        Ok(true)
    }

    pub async fn refresh_liked(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        self.refresh_scope(s, Scope::Liked, force, || self.remote.liked_tracks(), |d, t, i, n| d.apply_liked_first(t, i, n)).await
    }
    pub async fn more_liked(&self, s: Session) -> CoreResult<bool> {
        self.more_scope(s, Scope::Liked, |c| async move { self.remote.next_tracks(&c).await }, |d, t, u, i, n| d.apply_liked_next(t, u, i, n)).await
    }
    pub async fn refresh_saved_albums(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        self.refresh_scope(s, Scope::SavedAlbums, force, || self.remote.saved_albums(), |d, t, i, n| d.apply_albums_first(t, i, n)).await
    }
    pub async fn more_saved_albums(&self, s: Session) -> CoreResult<bool> {
        self.more_scope(s, Scope::SavedAlbums, |c| async move { self.remote.next_albums(&c).await }, |d, t, u, i, n| d.apply_albums_next(t, u, i, n)).await
    }
    pub async fn refresh_playlists(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        self.refresh_scope(s, Scope::Playlists, force, || self.remote.library_playlists(), |d, t, i, n| d.apply_playlists_first(t, i, n)).await
    }
    pub async fn more_playlists(&self, s: Session) -> CoreResult<bool> {
        self.more_scope(s, Scope::Playlists, |c| async move { self.remote.next_playlists(&c).await }, |d, t, u, i, n| d.apply_playlists_next(t, u, i, n)).await
    }
    pub async fn refresh_playlist(&self, s: Session, id: &str, force: bool) -> CoreResult<Refresh> {
        self.refresh_scope(s, Scope::Playlist(id.into()), force, || self.remote.playlist_tracks(id), |d, t, i, n| d.apply_entries_first(t, i, n)).await
    }
    pub async fn more_playlist(&self, s: Session, id: &str) -> CoreResult<bool> {
        self.more_scope(s, Scope::Playlist(id.into()), |c| async move { self.remote.next_tracks(&c).await }, |d, t, u, i, n| d.apply_entries_next(t, u, i, n)).await
    }
    // ---- full-collection refresh ---------------------------------------------------
    //
    // The remote returns collections ~100 rows at a time. `refresh_*` stores the first page and the
    // continuation; these wrappers follow the stored continuation until it is exhausted, so a 153-track
    // playlist is complete. A page that fails keeps what was stored (the continuation stays, so the next
    // call resumes). Also repairs a collection an older build left truncated: `Fresh` still resumes.

    /// Safety bound on continuation pages per collection (100 rows each).
    const MAX_PAGES: usize = 500;

    async fn drained<F, Fut>(first: Refresh, mut more: F) -> Refresh
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = CoreResult<bool>>,
    {
        if first == Refresh::Superseded {
            return first;
        }
        let mut got = false;
        for _ in 0..Self::MAX_PAGES {
            match more().await {
                Ok(true) => got = true,
                _ => break,
            }
        }
        if got { Refresh::Applied } else { first }
    }
    pub async fn refresh_liked_all(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        let first = self.refresh_liked(s, force).await?;
        Ok(Self::drained(first, || self.more_liked(s)).await)
    }
    pub async fn refresh_saved_albums_all(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        let first = self.refresh_saved_albums(s, force).await?;
        Ok(Self::drained(first, || self.more_saved_albums(s)).await)
    }
    pub async fn refresh_playlists_all(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        let first = self.refresh_playlists(s, force).await?;
        Ok(Self::drained(first, || self.more_playlists(s)).await)
    }
    pub async fn refresh_playlist_all(&self, s: Session, id: &str, force: bool) -> CoreResult<Refresh> {
        let first = self.refresh_playlist(s, id, force).await?;
        Ok(Self::drained(first, || self.more_playlist(s, id)).await)
    }

    pub async fn refresh_history(&self, s: Session, force: bool) -> CoreResult<Refresh> {
        self.refresh_scope(s, Scope::History, force, || self.remote.history(), |d, t, i, n| d.apply_history_first(t, i, n)).await
    }
    pub async fn more_history(&self, s: Session) -> CoreResult<bool> {
        self.more_scope(s, Scope::History, |c| async move { self.remote.next_history(&c).await }, |d, t, u, i, n| d.apply_history_next(t, u, i, n)).await
    }

    /// Record a genuine local play. Remote reporting is `Unsupported` (see `history`).
    pub fn record_play(&self, s: Session, track: &TrackMeta) -> CoreResult<()> {
        self.db.record_local_play(s.account, track)
    }

    pub async fn album(&self, s: Session, id: &str) -> CoreResult<(AlbumMeta, Vec<TrackMeta>)> {
        let key = (s.account, id.to_owned());
        if let Some((at, v)) = self.album_cache.lock().unwrap().get(&key) {
            if at.elapsed() < ALBUM_CACHE_TTL {
                return Ok(v.clone());
            }
        }
        let (a, t) = self.remote.album(id).await?;
        {
            let mut c = self.album_cache.lock().unwrap();
            if c.len() >= ALBUM_CACHE_MAX {
                c.retain(|_, (at, _)| at.elapsed() < ALBUM_CACHE_TTL);
                if c.len() >= ALBUM_CACHE_MAX {
                    c.clear();
                }
            }
            c.insert(key, (Instant::now(), (a.clone(), t.clone())));
        }
        self.db.cache_search_results(s.account, &SearchResults { tracks: t.clone(), albums: vec![a.clone()], ..Default::default() })?;
        Ok((a, t))
    }

    /// Resolve one track's real metadata by video id. The id is validated first
    /// (11 chars of `[A-Za-z0-9_-]`) so nothing else reaches the request body.
    pub async fn track(&self, s: Session, video_id: &str) -> CoreResult<TrackMeta> {
        if video_id.len() != 11 || !video_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(CoreError::Unsupported("invalid video id"));
        }
        let mut t = self.remote.track(video_id).await?;
        // The details endpoint can echo a different id (e.g. a video counterpart); play what was asked.
        t.id = video_id.to_owned();
        self.db.cache_search_results(s.account, &SearchResults { tracks: vec![t.clone()], ..Default::default() })?;
        Ok(t)
    }

    /// Lyrics for one track, fetched only when asked for (Theater Lyrics mode). Results (including "none")
    /// are cached in memory, newest last, bounded to `LYRICS_CACHE_MAX`; failures are not cached.
    /// The provider's own song-to-video pairing for a track, if it sent one (never guessed).
    pub async fn video_link(&self, video_id: &str) -> CoreResult<Option<crate::video::VideoLink>> {
        self.remote.video_link(video_id).await
    }

    /// Vetted alternative versions for manual selection (covers and unrelated uploads rejected; never "confirmed").
    /// Videos of this song to choose from when the provider links none, likely ones first.
    pub async fn other_videos(&self, track: &TrackMeta) -> CoreResult<Vec<crate::video::VideoCandidate>> {
        // "(2007 Remaster)" in a search finds nothing, but without "(feat. ...)" others are missed: look both ways.
        let (clean, artist) = (crate::lyrics_sync::clean_title(&track.title, &track.artist_name), crate::lyrics_sync::main_artist(&track.artist_name));
        let (a, b) = tokio::join!(self.video_alternatives(&clean, &artist, track.duration_s), async {
            if clean == track.title { Ok(Vec::new()) } else { self.video_alternatives(&track.title, &artist, track.duration_s).await }
        });
        let mut found = match (a, b) {
            (Err(e), Err(_)) => return Err(e),
            (a, b) => [a.unwrap_or_default(), b.unwrap_or_default()].concat(),
        };
        // Covers and re-uploads can fill the whole answer for a famous song. The word in brackets changes the search, not the checks.
        if found.is_empty() {
            found = self.video_alternatives(&format!("{clean} (official)"), &artist, track.duration_s).await.unwrap_or_default();
        }
        let mut seen = std::collections::HashSet::new();
        found.retain(|c| seen.insert(c.video_id.clone()));
        found.sort_by_key(|c| c.confidence != crate::video::Confidence::Likely);
        Ok(found)
    }

    pub async fn video_alternatives(&self, title: &str, artist: &str, duration_s: Option<u32>) -> CoreResult<Vec<crate::video::VideoCandidate>> {
        self.remote.video_alternatives(title, artist, duration_s).await
    }

    pub async fn lyrics(&self, video_id: &str) -> CoreResult<Option<TrackLyrics>> {
        if video_id.len() != 11 || !video_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(CoreError::Unsupported("invalid video id"));
        }
        if let Some((_, v)) = self.lyrics_cache.lock().unwrap().iter().find(|(k, _)| k == video_id) {
            return Ok(v.clone());
        }
        let v = self.remote.lyrics(video_id).await?;
        let mut c = self.lyrics_cache.lock().unwrap();
        if !c.iter().any(|(k, _)| k == video_id) {
            if c.len() >= LYRICS_CACHE_MAX { c.remove(0); }
            c.push((video_id.to_owned(), v.clone()));
        }
        Ok(v)
    }

    pub async fn artist(&self, s: Session, id: &str) -> CoreResult<crate::remote::ArtistPage> {
        let a = self.remote.artist(id).await?;
        self.db.cache_search_results(s.account, &SearchResults {
            tracks: a.tracks.clone(), albums: a.albums.clone(), artists: vec![a.artist.clone()], playlists: vec![], ..Default::default()
        })?;
        Ok(a)
    }

    // ---- Phase 7.1: moods, saved artists, playlist descriptions -----------------------

    /// Mood and genre buttons (works for guests; nothing is stored).
    pub async fn moods(&self) -> CoreResult<Vec<MoodCategory>> {
        self.remote.moods().await
    }

    pub async fn mood_playlists(&self, id: &str) -> CoreResult<Vec<MoodSection>> {
        self.remote.mood_playlists(id).await
    }

    /// Replace the local saved-artist list with the account's subscriptions. Guests: not authenticated.
    pub async fn refresh_saved_artists(&self, s: Session) -> CoreResult<usize> {
        if !s.authenticated {
            return Err(CoreError::NotAuthenticated);
        }
        let list = self.remote.saved_artists().await?;
        self.db.replace_saved_artists(s.account, &list)?;
        Ok(list.len())
    }

    pub fn saved_artists(&self, s: Session) -> CoreResult<Vec<ArtistMeta>> {
        self.db.saved_artists(s.account)
    }

    pub fn is_artist_saved(&self, s: Session, id: &str) -> CoreResult<bool> {
        self.db.is_artist_saved(s.account, id)
    }

    /// Subscribe or unsubscribe. The local row changes only after the remote call succeeded.
    pub async fn set_artist_saved(&self, s: Session, artist: &ArtistMeta, saved: bool) -> CoreResult<()> {
        if !s.authenticated {
            return Err(CoreError::NotAuthenticated);
        }
        self.remote.set_artist_subscribed(&artist.id, saved).await?;
        self.db.set_artist_saved_local(s.account, artist, saved)
    }

    /// Register a playlist opened outside the library so it can be loaded and cached.
    pub fn prepare_playlist(&self, s: Session, p: &PlaylistMeta) -> CoreResult<()> {
        self.db.ensure_public_playlist(s.account, p)
    }

    /// Cached description first; otherwise fetch once and cache (`''` = fetched, none).
    pub async fn playlist_description(&self, s: Session, id: &str) -> CoreResult<Option<String>> {
        if let Some(d) = self.db.playlist_description(s.account, id)? {
            return Ok(if d.is_empty() { None } else { Some(d) });
        }
        let d = self.remote.playlist_description(id).await?;
        self.db.set_playlist_description(s.account, id, d.as_deref().unwrap_or(""))?;
        Ok(d)
    }

    // ---- optimistic mutations (14.6) ---------------------------------------------
    //
    // Pattern: serialize (mutex) -> snapshot -> local write (bumps epoch so stale
    // refreshes are refused) -> remote call -> on failure restore snapshot. An
    // ambiguous failure (connection lost) also invalidates the scope so the next
    // refresh reconciles with the remote; nothing is retried blindly.

    fn fail(&self, s: Session, scope: Scope, e: CoreError) -> CoreError {
        if e.is_ambiguous() {
            let _ = self.db.invalidate(s.account, &scope);
            CoreError::MutationAmbiguous
        } else {
            e
        }
    }

    pub async fn set_liked(&self, s: Session, track: &TrackMeta, liked: bool) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let prev = self.db.local_set_liked(s.account, track, liked)?;
        if let Err(e) = self.remote.like(&track.id, liked).await {
            self.db.rollback_liked(s.account, track, prev)?;
            return Err(self.fail(s, Scope::Liked, e));
        }
        Ok(())
    }

    pub async fn set_album_saved(&self, s: Session, album: &AlbumMeta, saved: bool) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        // Saving needs the album's audio playlist id; resolve before touching local state.
        let pid = match &album.playlist_id {
            Some(p) => p.clone(),
            None => self.remote.album(&album.id).await?.0.playlist_id.ok_or(CoreError::Unsupported("album has no audio playlist"))?,
        };
        let mut album = album.clone();
        album.playlist_id = Some(pid.clone());
        let prev = self.db.local_set_album_saved(s.account, &album, saved)?;
        if let Err(e) = self.remote.save_album(&pid, saved).await {
            self.db.rollback_album_saved(s.account, &album, prev)?;
            return Err(self.fail(s, Scope::SavedAlbums, e));
        }
        Ok(())
    }

    /// Returns the service-assigned playlist id.
    pub async fn create_playlist(&self, s: Session, title: &str) -> CoreResult<String> {
        s.require_auth()?;
        if title.trim().is_empty() {
            return Err(CoreError::InvalidInput("empty title"));
        }
        let _g = self.mutations.lock().await;
        let temp = format!("local:{}", self.local_id.fetch_add(1, Ordering::SeqCst));
        let snap = self.db.snapshot_playlist(s.account, &temp)?;
        self.db.local_create_playlist(s.account, &temp, title.trim())?;
        match self.remote.create_playlist(title.trim()).await {
            Ok(real) => {
                self.db.rename_playlist_id(s.account, &temp, &real)?;
                Ok(real)
            }
            Err(e) => {
                self.db.restore_playlist(s.account, &snap)?;
                Err(self.fail(s, Scope::Playlists, e))
            }
        }
    }

    pub async fn rename_playlist(&self, s: Session, id: &str, title: &str) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let snap = self.db.snapshot_playlist(s.account, id)?;
        self.db.local_rename_playlist(s.account, id, title.trim())?;
        if let Err(e) = self.remote.rename_playlist(id, title.trim()).await {
            self.db.restore_playlist(s.account, &snap)?;
            return Err(self.fail(s, Scope::Playlists, e));
        }
        Ok(())
    }

    /// Callers must have confirmed with the user (section 16.4).
    pub async fn delete_playlist(&self, s: Session, id: &str) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let snap = self.db.snapshot_playlist(s.account, id)?;
        self.db.local_delete_playlist(s.account, id)?;
        if let Err(e) = self.remote.delete_playlist(id).await {
            self.db.restore_playlist(s.account, &snap)?;
            return Err(self.fail(s, Scope::Playlists, e));
        }
        Ok(())
    }

    /// Returns the local entry id of the new entry.
    pub async fn add_to_playlist(&self, s: Session, pid: &str, track: &TrackMeta) -> CoreResult<i64> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let snap = self.db.snapshot_playlist(s.account, pid)?;
        let entry = self.db.local_add_entry(s.account, pid, track)?;
        match self.remote.add_to_playlist(pid, &track.id).await {
            Ok(Some(sv)) => {
                self.db.set_entry_remote_id(entry, &sv)?;
                Ok(entry)
            }
            // Live finding: the service silently drops a song already in the playlist and
            // returns no entry id. Do not keep a phantom local entry.
            Ok(None) if snap_has_track(&self.db, s.account, pid, &track.id)? => {
                self.db.restore_playlist(s.account, &snap)?;
                Err(CoreError::Unsupported("service does not store duplicate playlist entries"))
            }
            Ok(None) => Ok(entry),
            Err(e) => {
                self.db.restore_playlist(s.account, &snap)?;
                Err(self.fail(s, Scope::Playlist(pid.into()), e))
            }
        }
    }

    /// Fetch remote entry identities for a playlist and attach them locally.
    pub async fn sync_entry_ids(&self, s: Session, pid: &str) -> CoreResult<usize> {
        s.require_auth()?;
        let ids = self.remote.playlist_entry_ids(pid).await?;
        self.db.set_remote_entry_ids(s.account, pid, &ids)
    }

    async fn entries_with_ids(&self, s: Session, pid: &str) -> CoreResult<Vec<PlaylistEntry>> {
        let e = self.db.playlist_entries(s.account, pid)?;
        if e.iter().all(|x| x.remote_set_video_id.is_some()) {
            return Ok(e);
        }
        self.sync_entry_ids(s, pid).await?;
        self.db.playlist_entries(s.account, pid)
    }

    /// Remove exactly one entry; other occurrences of the same song stay.
    pub async fn remove_entry(&self, s: Session, pid: &str, entry_id: i64) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let entries = self.entries_with_ids(s, pid).await?;
        let e = entries.iter().find(|e| e.entry_id == entry_id).ok_or(CoreError::NotFound("playlist entry"))?;
        let sv = e.remote_set_video_id.clone().ok_or(CoreError::Unsupported("remote entry id unavailable"))?;
        let vid = e.track.id.clone();
        let snap = self.db.snapshot_playlist(s.account, pid)?;
        self.db.local_remove_entry(s.account, pid, entry_id)?;
        if let Err(err) = self.remote.remove_from_playlist(pid, &vid, &sv).await {
            self.db.restore_playlist(s.account, &snap)?;
            return Err(self.fail(s, Scope::Playlist(pid.into()), err));
        }
        Ok(())
    }

    /// Explicit reorder only (sorting views never call this). `new_index` is the final 0-based index.
    pub async fn move_entry(&self, s: Session, pid: &str, entry_id: i64, new_index: usize) -> CoreResult<()> {
        s.require_auth()?;
        let _g = self.mutations.lock().await;
        let entries = self.entries_with_ids(s, pid).await?;
        let moved = entries.iter().find(|e| e.entry_id == entry_id).ok_or(CoreError::NotFound("playlist entry"))?;
        let sv = moved.remote_set_video_id.clone().ok_or(CoreError::Unsupported("remote entry id unavailable"))?;
        let rest: Vec<&PlaylistEntry> = entries.iter().filter(|e| e.entry_id != entry_id).collect();
        let successor = match rest.get(new_index.min(rest.len())) {
            Some(e) => Some(e.remote_set_video_id.clone().ok_or(CoreError::Unsupported("remote entry id unavailable"))?),
            None => None,
        };
        let snap = self.db.snapshot_playlist(s.account, pid)?;
        self.db.local_move_entry(s.account, pid, entry_id, new_index)?;
        if let Err(err) = self.remote.move_in_playlist(pid, &sv, successor.as_deref()).await {
            self.db.restore_playlist(s.account, &snap)?;
            return Err(self.fail(s, Scope::Playlist(pid.into()), err));
        }
        Ok(())
    }
}

/// True if the playlist (excluding the newest entry) already holds the track.
fn snap_has_track(db: &Db, acct: i64, pid: &str, track_id: &str) -> CoreResult<bool> {
    let e = db.playlist_entries(acct, pid)?;
    Ok(e.iter().rev().skip(1).any(|x| x.track.id == track_id))
}

// ---------------------------------------------------------------------------
// History reporting guard (15.2)
// ---------------------------------------------------------------------------

/// Evidence about a playback, supplied by the platform player.
#[derive(Debug, Clone, Copy)]
pub struct PlaybackEvidence {
    /// Milliseconds of audio actually rendered.
    pub played_ms: u64,
    /// Entry was only resolved / prefetched, never played.
    pub prefetched_only: bool,
}

/// Decides whether a play may be reported. Pure; no network.
pub fn may_report_history(s: &Session, setting_enabled: bool, ev: &PlaybackEvidence) -> bool {
    s.authenticated && setting_enabled && !ev.prefetched_only && ev.played_ms > 0
}

/// Reporting backend. BLOCKED (verified Milestone 3): rustypipe 0.11.4 neither calls
/// `stats/playback`/`stats/watchtime` nor surfaces `playbackTracking` URLs from the player
/// response, and the request format may not be invented (15.2). Callers get `Unsupported`
/// rather than a fake success. Unblock by exposing tracking URLs upstream/patching.
pub trait HistoryReporter {
    fn report(&self, track_id: &str, ev: &PlaybackEvidence) -> CoreResult<()>;
}

pub struct UnsupportedReporter;

impl HistoryReporter for UnsupportedReporter {
    fn report(&self, _track_id: &str, _ev: &PlaybackEvidence) -> CoreResult<()> {
        Err(CoreError::Unsupported("listening-history reporting not available upstream"))
    }
}
