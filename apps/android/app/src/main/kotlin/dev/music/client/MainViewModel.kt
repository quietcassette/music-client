package dev.music.client

import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.distinctUntilChanged
import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import uniffi.music_android.Album
import uniffi.music_android.AlbumView
import uniffi.music_android.Artist
import uniffi.music_android.ArtistView
import uniffi.music_android.LocalStatus
import uniffi.music_android.AuthStatus
import uniffi.music_android.FfiException
import uniffi.music_android.HistoryItem
import uniffi.music_android.Home
import uniffi.music_android.Lyrics
import uniffi.music_android.Mood
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Playlist
import uniffi.music_android.PlaylistEntry
import uniffi.music_android.Preset
import uniffi.music_android.QualitySettings
import uniffi.music_android.SearchResults
import uniffi.music_android.Shelf
import uniffi.music_android.Track
import uniffi.music_android.songTime
import uniffi.music_android.videoTime

/** In-tab navigation targets. Each primary tab keeps its own stack, so tab switches never lose place. */
sealed interface Dest {
    data object Liked : Dest
    data object Settings : Dest
    data object GoogleSignIn : Dest
    /** Title and cover for lists that are not in the library. */
    data class PlaylistDetail(val id: String, val title: String? = null, val cover: String? = null) : Dest
    data class AlbumDetail(val id: String) : Dest
    data class ArtistDetail(val id: String) : Dest
    data class BookDetail(val id: String) : Dest
    data class MoodDetail(val id: String, val name: String) : Dest
}

sealed interface Load<out T> {
    data object Loading : Load<Nothing>
    data class Failed(val message: String) : Load<Nothing>
    data class Ready<T>(val value: T) : Load<T>
}

data class SearchUi(
    val query: String = "",
    val results: SearchResults = EMPTY_RESULTS,
    val remoteLoading: Boolean = false,
    val remoteFailed: Boolean = false,
    val suggestions: List<String> = emptyList(),
) { companion object { val EMPTY_RESULTS = SearchResults(emptyList(), emptyList(), emptyList(), emptyList(), null) } }

class MainViewModel(application: Application) : AndroidViewModel(application) {
    private val app = application as MusicApp
    val playback = PlaybackClient(application)

    // ---- state -----------------------------------------------------------------------------------
    val auth = MutableStateFlow(AuthStatus.NO_SESSION)
    val liked = MutableStateFlow<List<Track>>(emptyList())
    val localLiked = MutableStateFlow<List<Track>>(emptyList())
    val likedIds: StateFlow<Set<String>> = combine(liked, localLiked) { a, b -> (a + b).mapTo(HashSet()) { it.id } as Set<String> }
        .stateIn(viewModelScope, SharingStarted.Eagerly, emptySet())
    val playlists = MutableStateFlow<List<Playlist>>(emptyList())
    val albums = MutableStateFlow<List<Album>>(emptyList())
    val recent = MutableStateFlow<List<HistoryItem>>(emptyList())
    val busy = MutableStateFlow(false)
    val quality = MutableStateFlow(QualitySettings(Preset.MAXIMUM, Preset.HIGH))
    val cacheMb = MutableStateFlow(app.cacheMb)
    /** `null` until there is something to show. */
    val home = MutableStateFlow<Home?>(null)
    val moods = MutableStateFlow<List<Mood>>(emptyList())
    val similarOn = MutableStateFlow(true)
    val timedLyrics = MutableStateFlow(true)

    val libraryTab = MutableStateFlow(LibTab.Playlists)

    /** The full player over the pages, and the menu of one song. */
    val theater = MutableStateFlow(false)
    val menu = MutableStateFlow<Pair<Track, List<MenuItem>>?>(null)
    fun openMenu(t: Track, extra: List<MenuItem> = emptyList()) { menu.value = t to extra }
    val queue get() = app.queue
    val message: StateFlow<String?> get() = app.errors

    // ---- navigation (state survives configuration changes) ---------------------------------------
    val tab = MutableStateFlow(0)
    private val stacks = List(5) { MutableStateFlow<List<Dest>>(emptyList()) }
    fun stack(tab: Int): StateFlow<List<Dest>> = stacks[tab]
    /** What is on screen. Tab and stack come together, so no page of the tab just left is shown in between. */
    val place: StateFlow<Place> = combine(tab, combine(stacks) { it.toList() }) { t, s -> Place(t, s[t].lastOrNull(), s[t].size) }.stateIn(viewModelScope, SharingStarted.Eagerly, Place(0, null, 0))
    fun selectTab(i: Int) { if (tab.value == i) stacks[i].value = emptyList() else tab.value = i }
    fun push(d: Dest, inTab: Int = tab.value) { tab.value = inTab; stacks[inTab].value = stacks[inTab].value + d }
    /** Pops the current tab's stack; false when already at the tab root. */
    fun pop(): Boolean {
        val s = stacks[tab.value]
        if (s.value.isEmpty()) return false
        s.value = s.value.dropLast(1)
        return true
    }

    // ---- search ------------------------------------------------------------------------------------
    val search = MutableStateFlow(SearchUi())
    val searchHistory = MutableStateFlow<List<String>>(emptyList())
    private var searchJob: Job? = null

    init {
        playback.connect()
        app.warmUp()
        viewModelScope.launch(Dispatchers.IO) { app.likesChanged.collect { runCatching { liked.value = app.core.likedCached(); localLiked.value = app.core.localLiked() } } }
        io {
            // The core opens here, off the main thread; the restored session stays paused (no autoplay).
            auth.value = app.core.authStatus()
            app.refreshQueue()
            quality.value = app.core.quality()
            similarOn.value = app.core.getSetting("queue.similar") != "0"
            timedLyrics.value = app.core.getSetting("lyrics.lrclib") != "0"
            loadLocal()
            showLocal()
            if (mayReadAudio(app) && localStatus.value.roots.isNotEmpty()) lookForFiles()
            auth.value = app.core.validateSession()
            if (auth.value == AuthStatus.AUTHENTICATED) loadChannels()
            // The first link of a session needs YouTube's player script: load it now, with the song that is likely to be played first.
            viewModelScope.launch(Dispatchers.IO) {
                runCatching { (app.core.queueView().current() ?: recent.value.firstOrNull()?.track)?.let { app.prepare(it.id) } }
            }
            refreshLibrary(false)
            loadHome(false)
        }
    }

    private var homeJob: Job? = null
    /** Recommendations load on their own; Home shows what is there. */
    fun loadHome(force: Boolean) {
        homeJob?.cancel()
        homeJob = viewModelScope.launch(Dispatchers.IO) {
            val h = runCatching { app.core.home(force) }
            // Another account may have been chosen meanwhile.
            if (isActive) home.value = h.getOrNull() ?: home.value ?: Home(emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList())
            if (force) h.exceptionOrNull()?.let { app.postError(if (it is FfiException) describe(it) else "Recommendations could not be loaded.") }
        }
        if (moods.value.isEmpty()) viewModelScope.launch(Dispatchers.IO) { runCatching { moods.value = app.core.moods() } }
    }

    override fun onCleared() { playback.release() }

    private fun io(block: suspend () -> Unit) = on(Dispatchers.IO, block)

    /** What changes the queue happens one after the other, in the order it was asked for. */
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val oneByOne = Dispatchers.IO.limitedParallelism(1)
    private fun inOrder(block: suspend () -> Unit) = on(oneByOne, block)

    /** Counts what was asked to play. An album that was still loading does not interrupt what was chosen after it. */
    private val wish = java.util.concurrent.atomic.AtomicInteger()

    private fun on(where: kotlinx.coroutines.CoroutineDispatcher, block: suspend () -> Unit) = viewModelScope.launch(where) {
        try { block() } catch (e: FfiException) { app.postError(describe(e)) } catch (e: Exception) { app.postError(e.message ?: "error") }
    }

    private fun describe(e: FfiException): String = when (e) {
        is FfiException.NotAuthenticated -> "Sign in first (Settings)."
        is FfiException.SessionInvalid -> "Session expired. Import cookies again."
        is FfiException.Network -> "Network unavailable."
        is FfiException.CredentialKeyInvalid -> "Secure storage key was reset. Import your session again."
        is FfiException.Unsupported -> "Not supported: ${e.msg}"
        else -> e.message ?: "error"
    }

    /** Everything Home/Library show comes from the local SQLite cache first. */
    private fun loadLocal() {
        runCatching { home.value = app.core.homeCached() }
        runCatching { liked.value = app.core.likedCached() }
        runCatching { playlists.value = app.core.playlistsCached() }
        runCatching { albums.value = app.core.savedAlbumsCached() }
        runCatching { recent.value = app.core.historyCached(60u) }
        runCatching { searchHistory.value = app.core.searchHistory() }
    }

    fun refreshLibrary(force: Boolean) = io {
        busy.value = true
        try {
            // Each refresh is independent: one failing scope must not hide the others.
            val errors = mutableListOf<Exception>()
            fun step(f: () -> Unit) { try { f() } catch (e: Exception) { errors += e } }
            step { liked.value = app.core.likedTracks(force) }
            step { playlists.value = app.core.playlists(force) }
            step { albums.value = app.core.savedAlbums(force) }
            step { app.core.refreshHistory(force) }
            runCatching { recent.value = app.core.historyCached(60u) }
            errors.firstOrNull()?.let { throw it }
        } finally { busy.value = false }
    }

    // ---- search flow (16.1): instant local, 300 ms debounced remote + suggestions -------------------------
    fun onQuery(q: String) {
        searchJob?.cancel()
        if (q.isBlank()) { search.value = SearchUi(query = q); localFound.value = SearchUi.EMPTY_RESULTS; return }
        search.value = search.value.copy(query = q, remoteLoading = true, remoteFailed = false)
        searchJob = viewModelScope.launch(Dispatchers.IO) {
            val local = runCatching { app.core.searchLocal(q) }.getOrNull()
            if (local != null) search.value = search.value.copy(query = q, results = local)
            runCatching { localFound.value = app.core.localSearch(q) }
            delay(DEBOUNCE_MS)
            // Suggestions first, then the remote search: both go through the core's single-ticket guard, so they are sequential.
            val sug = runCatching { app.core.searchSuggestions(q) }.getOrDefault(emptyList())
            search.value = search.value.copy(suggestions = sug)
            try {
                // null: a newer search has begun and answers for itself.
                app.core.search(q)?.let { r -> if (search.value.query == q) search.value = search.value.copy(results = r, remoteLoading = false, remoteFailed = false) }
            } catch (e: Exception) {
                search.value = search.value.copy(remoteLoading = false, remoteFailed = true)
            }
        }
    }

    fun commitSearch(q: String) = io {
        if (q.isBlank()) return@io
        app.core.commitSearch(q)
        searchHistory.value = app.core.searchHistory()
    }
    fun clearSearchHistory() = io { app.core.clearSearchHistory(); searchHistory.value = emptyList() }

    // ---- own files -------------------------------------------------------------------------------------------
    val localStatus = MutableStateFlow(LocalStatus(false, 0u, 0u, 0u, emptyList()))
    val localAlbums = MutableStateFlow<List<Album>>(emptyList())
    val localArtists = MutableStateFlow<List<Artist>>(emptyList())
    val localTracks = MutableStateFlow<List<Track>>(emptyList())
    val localLists = MutableStateFlow<List<Playlist>>(emptyList())
    val localFound = MutableStateFlow(SearchUi.EMPTY_RESULTS)
    private var looked = 0L

    private fun showLocal() {
        localStatus.value = app.core.localStatus()
        localAlbums.value = app.core.localAlbums(); localArtists.value = app.core.localArtists(); localTracks.value = app.core.localTracks()
        localLists.value = app.core.localPlaylists(); localLiked.value = app.core.localLiked()
    }
    private fun reading(work: () -> Unit) = io {
        val show = viewModelScope.launch(Dispatchers.IO) { while (true) { delay(500); localStatus.value = app.core.localStatus() } }
        try { work() } finally { show.cancel(); showLocal() }
    }
    /** The first time: all folders that look like music. */
    fun findMusic() = reading { app.core.localSetFolders(likelyMusic(musicFolders(app)).map { it.path }); looked = System.currentTimeMillis() }
    fun setFolders(paths: List<String>) = reading { app.core.localSetFolders(paths) }
    /** New and removed files, at most once a minute. */
    fun lookForFiles() {
        if (System.currentTimeMillis() - looked < 60_000) return
        looked = System.currentTimeMillis()
        io { if (app.core.localStatus().roots.isEmpty()) findMusic() else reading { app.core.localScan() } }
    }
    suspend fun localFolder(path: String?) = withContext(Dispatchers.IO) { runCatching { app.core.localFolder(path) }.getOrNull() }
    fun playBelow(path: String, shuffle: Boolean = false) = io { val t = app.core.localBelow(path); if (shuffle) playShuffled(t, PlaybackCtx.Collection("local")) else if (t.isNotEmpty()) play(t, 0, PlaybackCtx.Collection("local")) }
    fun shuffleLocal() = playShuffled(localTracks.value, PlaybackCtx.Collection("local"))
    fun createLocalList(title: String, first: Track? = null) = io {
        val id = app.core.localCreatePlaylist(title.trim())
        if (first != null) { app.core.addToPlaylist(id, first); app.postError("Added to playlist") }
        localLists.value = app.core.localPlaylists()
    }

    // ---- detail loading ----------------------------------------------------------------------------------
    val albumView = MutableStateFlow<Pair<String, Load<AlbumView>>?>(null)
    val artistView = MutableStateFlow<Pair<String, Load<ArtistView>>?>(null)
    val playlistView = MutableStateFlow<Pair<String, Load<List<PlaylistEntry>>>?>(null)

    fun loadAlbum(id: String) = io {
        albumView.value = id to Load.Loading
        albumView.value = id to try { Load.Ready(app.core.album(id)) } catch (e: Exception) { Load.Failed(failText(e)) }
    }
    fun loadArtist(id: String) = io {
        artistView.value = id to Load.Loading
        artistView.value = id to try { Load.Ready(app.core.artist(id)) } catch (e: Exception) { Load.Failed(failText(e)) }
    }
    fun loadPlaylist(id: String, force: Boolean = false) = io {
        val cached = runCatching { app.core.playlistEntriesCached(id) }.getOrDefault(emptyList())
        playlistView.value = id to (if (cached.isNotEmpty()) Load.Ready(cached) else Load.Loading)
        try {
            playlistView.value = id to Load.Ready(app.core.playlistEntries(id, force))
        } catch (e: Exception) {
            if (cached.isEmpty()) playlistView.value = id to Load.Failed(failText(e))
            else app.postError("Could not refresh this playlist; showing the saved copy.")
        }
    }
    private fun failText(e: Exception) = if (e is FfiException) describe(e) else (e.message ?: "error")

    val moodView = MutableStateFlow<Pair<String, Load<List<Shelf>>>?>(null)
    fun loadMood(id: String) = io {
        moodView.value = id to Load.Loading
        moodView.value = id to try { Load.Ready(app.core.moodShelves(id)) } catch (e: Exception) { Load.Failed(failText(e)) }
    }

    // ---- lyrics of the current song ------------------------------------------------------------------------
    val lyrics = MutableStateFlow<Pair<String, Load<Lyrics?>>?>(null)
    fun loadLyrics(t: Track) {
        if (lyrics.value?.first == t.id && lyrics.value?.second !is Load.Failed) return
        lyrics.value = t.id to Load.Loading
        viewModelScope.launch(Dispatchers.IO) {
            // The length tells which recording it is; search results have none until the song has loaded.
            var d = t.durationS
            for (i in 0 until 20) {
                if (d != null) break
                delay(250)
                d = playback.progress.value.durationMs.takeIf { it > 0 }?.let { (it / 1000).toUInt() }
            }
            val r = try { Load.Ready(app.core.lyrics(t, d)) } catch (e: Exception) { Load.Failed(failText(e)) }
            if (lyrics.value?.first == t.id) lyrics.value = t.id to r
        }
    }

    // ---- music video ---------------------------------------------------------------------------------------
    val video get() = app.video
    val videoPick = MutableStateFlow<VideoPick>(VideoPick.Looking)
    private var looking: Job? = null

    /** Show the video of `t`: the linked one, the one picked before, or a list to pick from. */
    fun startVideo(t: Track, again: Boolean = false) {
        looking?.cancel()
        app.video.value.let { if (!again && it is VideoState.On && it.entry == queue.value?.currentEntry) return }
        app.video.value = VideoState.Off
        videoPick.value = VideoPick.Looking
        looking = viewModelScope.launch(Dispatchers.IO) {
            val before = app.prefs.getString("video:" + t.id, null)?.takeIf { !again }
            if (before != null) { videoPick.value = VideoPick.Opened; playback.video(before); return@launch }
            // Versions are matched by length, which search results do not have.
            val d = t.durationS ?: playback.progress.value.durationMs.takeIf { it > 0 }?.let { (it / 1000).toUInt() }
            val o = try { app.core.videoOptions(t.copy(durationS = d)) } catch (e: Exception) { app.video.value = VideoState.Failed(failText(e)); return@launch }
            val linked = o.linked
            if (linked != null) { videoPick.value = VideoPick.Opened; playback.video(linked) } else videoPick.value = VideoPick.Choose(o.choices)
        }
    }
    fun pickVideo(t: Track, id: String) { app.prefs.edit().putString("video:" + t.id, id).apply(); videoPick.value = VideoPick.Opened; playback.video(id) }
    fun chooseAgain(t: Track) { app.prefs.edit().remove("video:" + t.id).apply(); playback.video(null); startVideo(t, again = true) }
    fun stopVideo() { looking?.cancel(); if (app.video.value != VideoState.Off) playback.video(null) }

    /** The song's own time at a moment of what is playing, and back. `null` = a video whose timing is not known. */
    fun songMs(at: Long): Long? = (app.video.value as? VideoState.On)?.let { if (it.map.isEmpty()) null else songTime(it.map, at) } ?: if (app.video.value is VideoState.On) null else at
    fun seekSong(ms: Long) = playback.seekTo((app.video.value as? VideoState.On)?.map?.takeIf { it.isNotEmpty() }?.let { videoTime(it, ms) } ?: ms)

    // ---- playback ----------------------------------------------------------------------------------------
    /** While the app is on the screen: keep what unscrambles links at hand, so the first song after a break starts as fast as any other. */
    suspend fun stayReady() {
        refreshBooks()
        while (true) { withContext(Dispatchers.IO) { runCatching { app.core.warmUp(); if (app.core.booksUnsent()) app.core.booksSync() } }; delay(60_000) }
    }

    private val guesses = kotlinx.coroutines.sync.Semaphore(2)
    private val guessed = ArrayDeque<Long>()
    /** A song has been in view for a moment: fetch its link (not its sound), so a tap only has to open it. Bounded, like hovering on Windows. */
    suspend fun mayPlay(t: Track) {
        if (isLocal(t.id) || isBook(t.id) || t.id == queue.value?.current()?.id) return
        guesses.withPermit {
            val now = android.os.SystemClock.elapsedRealtime()
            synchronized(guessed) {
                while (guessed.isNotEmpty() && now - guessed.first() > 60_000) guessed.removeFirst()
                if (guessed.size >= GUESSES_PER_MINUTE) return
                guessed.addLast(now)
            }
            withContext(Dispatchers.IO) { app.prepare(t.id, head = false) }
        }
    }

    /** One song from search, Home or history: that song, and similar ones follow by themselves. */
    fun playSong(t: Track) {
        wish.incrementAndGet()
        inOrder {
            val entry = app.core.playSingle(t) ?: return@inOrder
            app.refreshQueue()
            playback.startEntry(entry)
        }
    }
    fun playAlbum(id: String, shuffle: Boolean = false) {
        val mine = wish.incrementAndGet()
        io {
            val v = app.core.album(id)
            if (mine != wish.get()) return@io
            if (shuffle) playShuffled(v.tracks, PlaybackCtx.Album(id)) else play(v.tracks, 0, PlaybackCtx.Album(id))
        }
    }
    fun playPlaylist(id: String, shuffle: Boolean = false) {
        val mine = wish.incrementAndGet()
        io {
            val t = app.core.playlistEntriesCached(id).ifEmpty { app.core.playlistEntries(id, false) }.map { it.track }
            if (mine != wish.get()) return@io
            if (t.isEmpty()) return@io app.postError("Nothing playable here.")
            if (shuffle) playShuffled(t, PlaybackCtx.Playlist(id)) else play(t, 0, PlaybackCtx.Playlist(id))
        }
    }
    /** Play in the bar: goes on, or starts the queue that was restored from last time. */
    fun toggle() {
        val q = queue.value
        val entry = q?.currentEntry
        val book = bookOf(q?.current()?.id)?.first
        // A book goes on where any device left off, not where this phone did.
        if (!playback.loaded && book != null) playBook(book)
        else if (!playback.loaded && entry != null) { playback.startEntry(entry, if (q.ended) 0 else q.positionMs.toLong()) } else playback.toggle()
    }
    fun clearUpcoming() = inOrder { app.core.clearUpcoming(); queueChanged() }
    fun play(tracks: List<Track>, index: Int, ctx: PlaybackCtx) {
        wish.incrementAndGet()
        inOrder {
            val entry = app.core.playTracks(tracks, index.toUInt(), ctx) ?: return@inOrder
            app.refreshQueue()
            playback.startEntry(entry)
        }
    }
    fun playShuffled(tracks: List<Track>, ctx: PlaybackCtx) {
        if (tracks.isEmpty()) return
        wish.incrementAndGet()
        inOrder {
            val entry = app.core.playTracks(tracks, tracks.indices.random().toUInt(), ctx) ?: return@inOrder
            app.core.setShuffle(true)
            app.refreshQueue()
            playback.startEntry(entry)
        }
    }
    fun playEntry(entryId: ULong) { wish.incrementAndGet(); inOrder { if (app.core.selectEntry(entryId)) { app.refreshQueue(); playback.startEntry(entryId) } } }
    fun addToQueue(t: Track) = inOrder { app.core.addToQueue(t); queueChanged(); app.postError("Added to queue") }
    fun playNext(t: Track) = inOrder { app.core.playNext(t); queueChanged(); app.postError("Playing next") }
    fun removeFromQueue(entryId: ULong) = inOrder {
        val r = app.core.removeFromQueue(entryId)
        app.refreshQueue()
        when (r) {
            is uniffi.music_android.RemoveResult.CurrentRemoved -> when (val a = r.advance) {
                is uniffi.music_android.AdvanceResult.Play -> playback.startEntry(a.entryId)
                else -> playback.stop()
            }
            else -> queueChanged()
        }
    }
    fun moveInQueue(entryId: ULong, newIndex: Int) = inOrder { app.core.moveQueueEntry(entryId, newIndex.toUInt()); queueChanged() }
    fun clearQueue() { wish.incrementAndGet(); inOrder { app.core.clearQueue(); app.refreshQueue(); playback.stop() } }
    fun setShuffle(on: Boolean) = inOrder { app.core.setShuffle(on); queueChanged() }
    fun setRepeat(m: uniffi.music_android.RepeatKind) = inOrder { app.core.setRepeat(m); queueChanged() }
    private fun queueChanged() { app.refreshQueue(); playback.queueChanged() }

    // ---- library mutations (optimistic in core; failures roll back and surface a message) -----------------------
    fun toggleLike(t: Track) = io {
        val want = t.id !in likedIds.value
        app.core.setLiked(t, want)
        if (isLocal(t.id)) localLiked.value = app.core.localLiked() else liked.value = app.core.likedCached()
        app.likesChanged.tryEmit(Unit)
    }
    fun createPlaylist(title: String, first: Track? = null) = io {
        if (title.isBlank()) return@io
        val id = app.core.createPlaylist(title.trim())
        if (first != null) { app.core.addToPlaylist(id, first); app.postError("Added to playlist") }
        playlists.value = app.core.playlistsCached()
    }
    fun renamePlaylist(id: String, title: String) = io {
        if (title.isBlank()) return@io
        app.core.renamePlaylist(id, title.trim())
        playlists.value = app.core.playlistsCached(); localLists.value = app.core.localPlaylists()
    }
    fun deletePlaylist(id: String) = io {
        app.core.deletePlaylist(id)
        playlists.value = app.core.playlistsCached(); localLists.value = app.core.localPlaylists()
    }
    fun addToPlaylist(playlistId: String, t: Track) = io {
        app.core.addToPlaylist(playlistId, t)
        app.postError("Added to playlist")
        playlists.value = app.core.playlistsCached(); localLists.value = app.core.localPlaylists()
    }
    /** Removes exactly one playlist entry (by its entry id), never every occurrence of the song. */
    fun removeFromPlaylist(playlistId: String, entryId: Long) = io {
        app.core.removeFromPlaylist(playlistId, entryId)
        playlistView.value = playlistId to Load.Ready(app.core.playlistEntriesCached(playlistId))
    }
    fun moveInPlaylist(playlistId: String, entryId: Long, newIndex: Int) = io {
        app.core.moveInPlaylist(playlistId, entryId, newIndex.toUInt())
        playlistView.value = playlistId to Load.Ready(app.core.playlistEntriesCached(playlistId))
    }
    fun toggleAlbumSaved(a: Album, saved: Boolean) = io {
        app.core.setAlbumSaved(a, saved)
        albums.value = app.core.savedAlbumsCached()
        val cur = albumView.value
        if (cur != null && cur.first == a.id) (cur.second as? Load.Ready)?.let { albumView.value = cur.first to Load.Ready(it.value.copy(saved = saved)) }
    }

    // ---- links (17) ----------------------------------------------------------------------------------------
    /** Called for share intents and VIEW links. Nothing from the link is used except a validated entity id. */
    fun openSharedText(text: String) = handle(Links.parseSharedText(text))
    fun openLink(url: String) = handle(Links.parse(url))
    private fun handle(r: Result<LinkEntity>) {
        val e = r.getOrElse { app.postError((it as? LinkException)?.error?.message ?: "Unsupported link."); return }
        when (e) {
            is LinkEntity.Track -> playLinkedTrack(e.id)
            is LinkEntity.Album -> push(Dest.AlbumDetail(e.id), 2)
            is LinkEntity.Artist -> push(Dest.ArtistDetail(e.id), 2)
            is LinkEntity.Playlist ->
                if (e.id.startsWith("OLAK5uy_")) app.postError("Album playlist links are not supported; open the album instead.")
                else push(Dest.PlaylistDetail(e.id), 2)
        }
    }

    /** Resolves real metadata for a shared video id; falls back to a neutral title only if the lookup fails (offline/removed). */
    private fun playLinkedTrack(id: String) {
        val mine = wish.incrementAndGet()
        io {
            val t = try { app.core.trackMeta(id) } catch (_: FfiException) { Track(id, "Shared song", null, "", null, null, null, null) }
            if (mine == wish.get()) playSong(t)
        }
    }

    // ---- auth & settings -------------------------------------------------------------------------------------
    fun importCookies(text: String) = io {
        busy.value = true
        try {
            auth.value = app.core.importCookies(text)
            loadChannels()
            refreshLibrary(true)
            // Until now Home was a guest's.
            home.value = null
            loadHome(false)
        } finally { busy.value = false }
    }
    /** Called by the sign-in WebView with the music.youtube.com cookie header; leaves the screen first so the WebView is wiped. */
    fun completeSignIn(cookie: String) {
        pop()
        importCookies(cookie)
    }
    /** The channels of the account, when there is a choice. */
    val channels = MutableStateFlow<List<uniffi.music_android.AccountChannel>>(emptyList())
    val askChannel = MutableStateFlow(false)
    private fun loadChannels() {
        runCatching { app.core.channels() }.onSuccess { channels.value = if (it.size > 1) it else emptyList(); askChannel.value = it.size > 1 && !app.core.channelAsked() }
    }
    fun chooseChannel(id: String) = io {
        val changes = channels.value.firstOrNull { it.chosen }?.id != id
        askChannel.value = false
        app.core.chooseChannel(id)
        channels.value = channels.value.map { it.copy(chosen = it.id == id) }
        if (!changes) return@io
        liked.value = emptyList(); playlists.value = emptyList(); albums.value = emptyList(); recent.value = emptyList(); home.value = null
        loadLocal()
        app.postError("This is ${channels.value.first { it.chosen }.name}’s library now.")
        refreshLibrary(true); loadHome(true)
    }
    fun signOut() = io {
        channels.value = emptyList(); askChannel.value = false
        app.core.signOut()
        auth.value = app.core.authStatus()
        liked.value = emptyList(); playlists.value = emptyList(); albums.value = emptyList(); recent.value = emptyList()
        home.value = null
        loadHome(false)
    }
    fun setQuality(q: QualitySettings) = io { app.core.setQuality(q); quality.value = q }
    fun setCacheMb(mb: Long) {
        app.cacheMb = mb
        cacheMb.value = mb
        app.postError("Cache limit applies after the app restarts.")
    }
    fun setSimilar(on: Boolean) = io { app.core.setSetting("queue.similar", if (on) "1" else "0"); similarOn.value = on; queueChanged() }
    fun setTimedLyrics(on: Boolean) = io { app.core.setSetting("lyrics.lrclib", if (on) "1" else "0"); timedLyrics.value = on; lyrics.value = null }
    fun dismissMessage() = app.clearError()
    /** Non-blocking snackbar text. */
    // ---- audiobooks ----------------------------------------------------------------------------------------
    val booksStatus = MutableStateFlow<uniffi.music_android.BooksStatus?>(null)
    val books = MutableStateFlow<List<uniffi.music_android.Book>>(emptyList())
    val bookList = MutableStateFlow(BookView())
    /** The Audiobooks page with all books of one author, series or reader. */
    fun booksOf(by: BookBy, name: String) { bookList.value = BookView(by = by, one = name); stacks[4].value = emptyList(); tab.value = 4 }
    val bookView = MutableStateFlow<Pair<String, Load<uniffi.music_android.BookPage>>?>(null)
    /** The book in the player. */
    val nowBook = MutableStateFlow<uniffi.music_android.BookPage?>(null)
    private var booksAsked = 0L

    suspend fun showBooks() = withContext(Dispatchers.IO) { booksStatus.value = app.core.booksStatus(); runCatching { books.value = app.core.books() }; Unit }
    /** What is known at once, then what the server says. */
    fun refreshBooks(now: Boolean = false) = io {
        showBooks()
        val t = android.os.SystemClock.elapsedRealtime()
        if (booksStatus.value?.link == uniffi.music_android.BooksLink.NONE || !now && booksAsked != 0L && t - booksAsked < 30_000) return@io
        booksAsked = t
        // An unreachable server is not worth a message: the page says so itself.
        try { app.core.booksRefresh() } catch (e: FfiException) { if (now) app.postError(if (e is FfiException.SessionInvalid) "Sign in to your server again." else "Your server can’t be reached.") } finally { showBooks() }
    }
    /** [open]: use a server without encryption. [done] gets `null` when it worked, [PLAIN] when that has to be asked first, else what went wrong. */
    fun signInBooks(server: String, user: String, password: String, open: Boolean = false, done: (String?) -> Unit) = viewModelScope.launch {
        val e = withContext(Dispatchers.IO) { runCatching { app.core.booksSignIn(server, user, password, open) }.exceptionOrNull() }
        done(when (e) { null -> null; is FfiException.Unsupported -> PLAIN; is FfiException.InvalidInput -> e.msg; is FfiException.Network -> "Nothing answers at this address. Check it, and that this phone is on the same network."; else -> "Your server did not accept this." })
        if (e == null) refreshBooks(true)
    }
    fun signOutBooks() = io {
        if (isBook(queue.value?.current()?.id)) { playback.stop(); app.core.clearQueue(); app.refreshQueue() }
        app.core.booksSignOut(); app.bookKey = null; nowBook.value = null; bookView.value = null; showBooks()
    }
    fun loadBook(id: String) = io {
        if ((bookView.value?.takeIf { it.first == id }?.second) !is Load.Ready) bookView.value = id to Load.Loading
        showBooks()
        bookView.value = id to try { Load.Ready(app.core.bookPage(id)) } catch (e: FfiException) { Load.Failed(if (e is FfiException.Network) "Your server can’t be reached." else describe(e)) }
    }
    /** From where any device left off, or from [at]. */
    fun playBook(id: String, at: Long? = null, paused: Boolean = false) {
        wish.incrementAndGet()
        inOrder {
            val s = try { app.core.bookPlay(id, at?.toULong()) } catch (e: FfiException.Network) { app.postError("Your server can’t be reached. Downloaded books play without it."); null } ?: return@inOrder
            app.refreshQueue()
            playback.startEntry(s.entryId, s.startMs.toLong(), paused)
        }
    }
    /** The song that waits while a book plays. */
    val parked get() = app.parked
    /** The book to go on with: the one heard last that is not finished. */
    val lastBook: StateFlow<uniffi.music_android.Book?> = books.map { l -> l.firstOrNull { !it.finished && it.atMs > 0u } }.stateIn(viewModelScope, SharingStarted.Eagerly, null)
    /** Between music and book: each goes on at its own place. What was paused stays paused. */
    fun toMusic() {
        val paused = !playback.state.value.playing
        wish.incrementAndGet()
        inOrder { val s = app.core.backToMusic() ?: return@inOrder; app.refreshQueue(); playback.startEntry(s.entryId, s.startMs.toLong(), paused); showBooks() }
    }
    fun toBook() { lastBook.value?.let { playBook(it.id, paused = !playback.state.value.playing) } }
    /** Another place in the book that plays. */
    fun goInBook(id: String, ms: Long) {
        val loaded = playback.loaded // only the main thread may ask the player
        inOrder {
            val s = app.core.bookSpot(id, ms.coerceAtLeast(0).toULong()) ?: return@inOrder
            if (s.entryId == queue.value?.currentEntry && loaded) playback.seekTo(s.startMs.toLong())
            else if (app.core.selectEntry(s.entryId)) { app.refreshQueue(); playback.startEntry(s.entryId, s.startMs.toLong()) }
        }
    }
    fun downloadBook(id: String) { BookDownloads.start(app, id); viewModelScope.launch { delay(400); showBooks() } }
    fun removeBook(id: String) = io { app.core.bookRemove(id); delay(200); showBooks() }
    fun finishBook(id: String, on: Boolean) = io { app.core.bookFinished(id, on); showBooks() }
    fun setSpeed(x: Float) { if (isBook(queue.value?.current()?.id)) app.bookSpeed = x; playback.setSpeed(x) }
    val sleep get() = app.sleep

    init {
        viewModelScope.launch { app.booksChanged.collect { showBooks() } }
        viewModelScope.launch {
            queue.map { bookOf(it?.current()?.id)?.first }.distinctUntilChanged().collect { id ->
                app.sleep.value = null
                nowBook.value = id?.let { withContext(Dispatchers.IO) { runCatching { app.core.bookPage(it) }.getOrNull() } }
            }
        }
    }

    fun postMessage(msg: String) = app.postError(msg)

    companion object { const val PLAIN = "unencrypted"; const val DEBOUNCE_MS = 300L; const val GUESSES_PER_MINUTE = 40 }
}

/** The song that is current in the core's queue. */
fun uniffi.music_android.QueueView.current(): Track? = items.firstOrNull { it.entryId == currentEntry }?.track
