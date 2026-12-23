@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.session.MediaConstants
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.music_android.Album
import uniffi.music_android.AuthStatus
import uniffi.music_android.Book
import uniffi.music_android.BooksLink
import uniffi.music_android.Item
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Playlist
import uniffi.music_android.Track

/** What a browse/search media item means for the shared Rust queue. */
data class PlayRequest(val tracks: List<Track>, val index: Int, val ctx: PlaybackCtx, val shuffle: Boolean, val book: String? = null, val atMs: Long? = null, val entry: ULong? = null)

/**
 * Browse tree and voice search for Android Auto and other MediaBrowser clients (REQUIREMENTS.md 24).
 *
 * Cars show at most four entries at the top: Home, Library, Audiobooks and Local files. Everything is served from what is on the phone,
 * so the first connect never waits for the network; [refresh] looks for news afterwards. Only a list that was never opened before, a
 * book's chapters and a search use the network, each for a limited time. Media ids are stateless strings; at play time the list behind
 * the id is rebuilt and handed to the core queue (the same queue and the same ExoPlayer as the phone UI).
 */
class AutoLibrary(private val app: MusicApp) {
    private val core get() = app.core

    // ---- tree ---------------------------------------------------------------------------------

    fun rootItem(): MediaItem = entry(ROOT, app.getString(R.string.app_name), open = true)

    /** The fixed places of the tree. */
    private fun place(id: String): MediaItem? = when (id) {
        ROOT -> rootItem()
        HOME -> entry(HOME, "Home", open = true, icon = R.drawable.car_home)
        LIBRARY -> entry(LIBRARY, "Library", open = true, icon = R.drawable.car_library)
        BOOKS -> entry(BOOKS, "Audiobooks", open = true, icon = R.drawable.car_books, extras = Bundle().apply { putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM) })
        LOCAL -> entry(LOCAL, "Local files", open = true, icon = R.drawable.car_folder)
        UP_NEXT -> symbol(UP_NEXT, "Up next", R.drawable.car_list)
        LIKED -> symbol(LIKED, "Liked Songs", R.drawable.car_heart)
        HISTORY -> symbol(HISTORY, "Recently played", R.drawable.car_recent)
        ALBUMS -> symbol(ALBUMS, "Albums", R.drawable.car_album)
        CHAPTERS -> symbol(CHAPTERS, "Chapters", R.drawable.car_list, "Browse")
        ALL_BOOKS -> symbol(ALL_BOOKS, "All books", R.drawable.car_books, "Browse")
        AUTHORS -> symbol(AUTHORS, "Authors", R.drawable.car_person, "Browse")
        SERIES -> symbol(SERIES, "Series", R.drawable.car_library, "Browse")
        HERE -> symbol(HERE, "On this phone", R.drawable.car_here, "Browse")
        DONE -> symbol(DONE, "Finished", R.drawable.car_done, "Browse")
        OWN_LIKED -> symbol(OWN_LIKED, "Liked", R.drawable.car_heart)
        OWN_ALBUMS -> symbol(OWN_ALBUMS, "Albums", R.drawable.car_album)
        OWN_ARTISTS -> symbol(OWN_ARTISTS, "Artists", R.drawable.car_person)
        OWN_SONGS -> symbol(OWN_SONGS, "Songs", R.drawable.car_note)
        FOLDERS -> symbol(FOLDERS, "Folders", R.drawable.car_folder)
        else -> null
    }

    suspend fun children(parent: String): List<MediaItem> = withContext(Dispatchers.IO) {
        when {
            parent == ROOT -> listOfNotNull(HOME, LIBRARY, BOOKS.takeIf { books().isNotEmpty() }, LOCAL.takeIf { core.localStatus().songs > 0u }).map { place(it)!! }
            parent == RECENT -> quickPicks().take(1).map { track(QUICK, it) }
            parent == HOME -> home()
            parent == UP_NEXT -> upcoming().take(LONGEST_QUEUE).map { entry("$Q$SEP${it.entryId}", it.track.title, it.track.artistName, it.track.coverUrl, group = if (it.similar) "Similar songs" else "Your queue") }
            parent == LIBRARY -> listOfNotNull(LIKED.takeIf { core.likedCached().isNotEmpty() }, HISTORY.takeIf { history().isNotEmpty() }, ALBUMS.takeIf { core.savedAlbumsCached().isNotEmpty() }).map { place(it)!! } +
                core.playlistsCached().map { playlist(it, "Playlists") }
            parent == ALBUMS -> core.savedAlbumsCached().map { album(it) }
            parent == BOOKS -> {
                // What is being read is one touch away; everything else is a short way through names, never one long page of covers.
                val all = books(); val begun = all.filter { it.begun() }
                begun.take(SHORT).map { book(it, "Continue listening") } + listOfNotNull(
                    CHAPTERS.takeIf { begun.isNotEmpty() }, ALL_BOOKS, AUTHORS.takeIf { all.any { it.authors.isNotEmpty() } }, SERIES.takeIf { all.any { it.inSeries.isNotEmpty() } },
                    HERE.takeIf { all.any { it.kept } }, DONE.takeIf { all.any { it.finished } },
                ).map { place(it)!! }
            }
            // In the order of the alphabet, so the car can offer its letters to jump to.
            parent == ALL_BOOKS -> BookView(sort = BookSort.Title).books(books()).map { book(it) }
            parent == HERE -> BookView(Which.Here, sort = BookSort.Title).books(books()).filter { it.kept }.map { book(it) }
            parent == DONE -> BookView(Which.Finished, sort = BookSort.Title).books(books()).map { book(it) }
            parent == AUTHORS || parent == SERIES -> (if (parent == AUTHORS) BookBy.Author else BookBy.Series).let { by ->
                BookView(by = by).groups(books()).map { entry("$BY$SEP$by$SEP${Uri.encode(it.name)}", it.name, if (it.count == 1) "1 book" else "${it.count} books", it.cover, open = true, extras = lines()) }
            }
            parent.startsWith("$BY$SEP") -> {
                val by = BookBy.valueOf(parent.split(SEP)[1]); val name = Uri.decode(parent.substringAfterLast(SEP))
                BookView(by = by, one = name, sort = BookSort.Title).books(books()).map { b ->
                    val n = if (by == BookBy.Series) b.inSeries.firstOrNull { it.name == name }?.number else null
                    book(b, sub = n?.let { "Book ${if (it % 1.0 == 0.0) it.toLong().toString() else it.toString()} · ${b.state()}" })
                }
            }
            // The chapters of the one book that is being read, or first which book.
            parent == CHAPTERS -> books().filter { it.begun() }.let { l -> if (l.size == 1) chapters(l[0].id) else l.map { entry("$CH$SEP${it.id}", it.title, it.state(), it.coverUrl, open = true, extras = lines()) } }
            parent.startsWith("$CH$SEP") -> chapters(parent.substringAfter(SEP))
            parent == LOCAL -> listOf(shuffleItem(OWN_SONGS, "Shuffle all")) + listOfNotNull(OWN_ALBUMS, OWN_ARTISTS, OWN_SONGS, FOLDERS, OWN_LIKED.takeIf { core.localLiked().isNotEmpty() }).map { place(it)!! } +
                core.localPlaylists().map { playlist(it, "Playlists") }
            parent == OWN_ALBUMS -> core.localAlbums().map { album(it) }
            parent == OWN_ARTISTS -> core.localArtists().map { entry("$AR$SEP${it.id}", it.name, art = it.avatarUrl, open = true) }
            parent == FOLDERS || parent.startsWith("$FD$SEP") -> {
                val v = core.localFolder(parent.takeIf { it != FOLDERS }?.let { Uri.decode(it.substringAfter(SEP)) })
                v.folders.map { entry("$FD$SEP${Uri.encode(it.path)}", it.name, songs(it.songs.toLong()), open = true, icon = R.drawable.car_folder) } + songList("$FD:${Uri.encode(v.path)}", v.tracks)
            }
            parent in SONGS -> songList(parent, contextTracks(parent))
            LISTS.any { parent.startsWith("$it$SEP") } -> ctxOf(parent).let { songList(it, contextTracks(it)) }
            else -> emptyList()
        }
    }

    private fun home(): List<MediaItem> {
        val h = core.homeCached()
        val picks = quickPicks()
        // The book comes first: it is what a drive goes on with, and it has to be there without looking for it.
        return books().filter { it.begun() }.take(2).map { book(it, "Continue listening") } + listOfNotNull(place(UP_NEXT).takeIf { upcoming().isNotEmpty() }) +
            (if (picks.isEmpty()) emptyList() else listOf(shuffleItem(QUICK, "Shuffle quick picks", "Quick picks")) + picks.take(SHORT).map { track(QUICK, it, "Quick picks") }) +
            h?.mixes.orEmpty().map { entry("$PL$SEP${it.id}", it.title, it.sub, it.coverUrl, open = true, group = "Mixed for you") } +
            h?.again.orEmpty().take(SHORT).map { track(AGAIN, it, "Listen again") } +
            h?.fresh.orEmpty().take(SHORT).map { track(FRESH, it, "New for you") }
    }

    private suspend fun chapters(id: String): List<MediaItem> {
        val p = bounded { core.bookPage(id) } ?: return emptyList()
        val at = p.book.atMs
        return listOf(book(p.book).buildUpon().let { b -> b.setMediaMetadata(p.book.meta().setTitle(if (p.book.begun()) "Continue" else "Play from the beginning").build()).build() }) +
            p.chapters.map { c ->
                val heard = when { p.book.finished || at >= c.endMs -> 1.0; at > c.startMs -> (at - c.startMs).toDouble() / (c.endMs - c.startMs).toDouble(); else -> 0.0 }
                entry("$CP$SEP$id$SEP${c.startMs}", c.title, span((c.endMs - c.startMs).toLong()), p.book.coverUrl, extras = progress(heard))
            }
    }

    suspend fun item(id: String): MediaItem? = withContext(Dispatchers.IO) {
        place(id) ?: when {
            id.startsWith("$T$SEP") -> contextTracks(ctxIn(id)).firstOrNull { it.id == id.substringAfterLast(SEP) }?.let { track(ctxIn(id), it) }
            id.startsWith("$BK$SEP") -> books().firstOrNull { it.id == id.substringAfter(SEP) }?.let { book(it) }
            else -> null
        }
    }

    /** Nothing is on this phone and nobody is signed in: the car can only say so. */
    suspend fun nothingYet(): Boolean = withContext(Dispatchers.IO) { !signedIn() && children(ROOT).size == 2 && home().isEmpty() }

    // ---- news -----------------------------------------------------------------------------------

    private val looked = java.util.concurrent.ConcurrentHashMap<String, Long>()

    /** Ask YouTube Music or the book server for news about a place that was just opened, at most every few minutes. True when it shows something else now. */
    suspend fun refresh(parent: String): Boolean = withContext(Dispatchers.IO) {
        if (parent !in listOf(HOME, LIBRARY, BOOKS)) return@withContext false
        val now = android.os.SystemClock.elapsedRealtime()
        if (now - (looked[parent] ?: -REFRESH_MS) < REFRESH_MS) return@withContext false
        looked[parent] = now
        val before = children(parent)
        when (parent) {
            BOOKS -> readBooks()
            HOME -> { readBooks(); runCatching { if (signedIn()) core.refreshHistory(false) }; runCatching { core.home(false) } }
            else -> if (signedIn()) { runCatching { core.likedTracks(false) }; runCatching { core.playlists(false) }; runCatching { core.savedAlbums(false) } }
        }
        fun shown(l: List<MediaItem>) = l.map { Triple(it.mediaId, it.mediaMetadata.title.toString(), it.mediaMetadata.subtitle?.toString()) }
        shown(children(parent)) != shown(before)
    }

    /** The places in the books, also those from other devices. */
    private fun readBooks() {
        if (core.booksStatus().link == BooksLink.NONE) return
        runCatching { core.booksRefresh() }.onSuccess { app.booksChanged.tryEmit(Unit) }
    }

    // ---- playback requests -----------------------------------------------------------------------

    /** A browse item (or a voice request with only a search query) -> the list to put in the core queue. */
    suspend fun resolvePlay(item: MediaItem): PlayRequest? = withContext(Dispatchers.IO) {
        val q = item.requestMetadata.searchQuery
        if (!q.isNullOrBlank()) return@withContext spoken(q, item.requestMetadata.extras)
        val id = item.mediaId
        when {
            // "play music" with no query and no id: Quick picks.
            id.isEmpty() || id == RECENT || id == ROOT || id == HOME -> list(QUICK)
            id in SONGS -> list(id)
            id.startsWith("$BK$SEP") -> bookAt(id.substringAfter(SEP))
            id.startsWith("$CP$SEP") -> bookAt(id.substringAfter(SEP).substringBeforeLast(SEP), id.substringAfterLast(SEP).toLongOrNull())
            id.startsWith("$Q$SEP") -> id.substringAfter(SEP).toULongOrNull()?.let { PlayRequest(emptyList(), 0, PlaybackCtx.Standalone, false, entry = it) }
            id.startsWith("$SH$SEP") -> list(id.substringAfter(SEP), shuffle = true)
            id.startsWith("$T$SEP") -> {
                val ctx = ctxIn(id)
                val tracks = contextTracks(ctx)
                val i = tracks.indexOfFirst { it.id == id.substringAfterLast(SEP) }
                // A song of a mixed list plays by itself and similar ones follow, as on the phone; a list of the user's own goes on.
                if (i < 0) null else if (ctx in SINGLES) one(tracks[i]) else PlayRequest(tracks, i, playbackCtx(ctx), false)
            }
            // A folder id (e.g. "play this playlist"): play it from the top.
            LISTS.any { id.startsWith("$it$SEP") } -> list(ctxOf(id))
            else -> null
        }
    }

    private fun one(t: Track) = PlayRequest(listOf(t), 0, PlaybackCtx.Standalone, false)
    private fun bookAt(id: String, ms: Long? = null) = PlayRequest(emptyList(), 0, PlaybackCtx.Standalone, false, id, ms)
    private suspend fun list(ctx: String, shuffle: Boolean = false): PlayRequest? =
        contextTracks(ctx).takeIf { it.isNotEmpty() }?.let { PlayRequest(it, if (shuffle) it.indices.random() else 0, playbackCtx(ctx), shuffle) }

    /** "Play …": a book, the liked songs or a playlist by its name, else what a search finds first. */
    private suspend fun spoken(query: String, extras: Bundle?): PlayRequest? {
        val said = plain(query).trim()
        val words = said.replace(Regex("\\b(the )?(audio ?book|book)\\b"), " ").replace(Regex("\\s+"), " ").trim()
        books().let { all -> all.firstOrNull { plain(it.title) == said || plain(it.title) == words } ?: all.takeIf { words != said && words.isNotEmpty() }?.firstOrNull { it.has(words) } }?.let { return bookAt(it.id) }
        if (said.removePrefix("my ") in listOf("liked songs", "liked music", "likes")) list(LIKED, shuffle = true)?.let { return it }
        val wanted = listOfNotNull(extras?.getString(MediaStore.EXTRA_MEDIA_PLAYLIST)?.let(::plain), said, said.removePrefix("my ").removePrefix("playlist ").removeSuffix(" playlist"))
        val lists = core.playlistsCached().map { it.id to it.title } + core.localPlaylists().map { it.id to it.title } + core.homeCached()?.mixes.orEmpty().map { it.id to it.title }
        lists.firstOrNull { plain(it.second) in wanted }?.let { l -> list("$PL:${l.first}")?.let { return it } }
        // An own file with just this title does not wait for the network.
        core.localSearch(query).tracks.filter { plain(it.title) == said }.firstOrNull()?.let { return one(it) }
        val f = find(query)
        val best = when (val t = f.top) {
            is Item.Person -> "$AR:${t.artist.id}"
            is Item.Record -> "$AL:${t.album.id}"
            is Item.List -> "$PL:${t.playlist.id}"
            else -> null
        }
        return best?.let { list(it) } ?: f.tracks.firstOrNull()?.let(::one)
    }

    // ---- search (24.3) ----------------------------------------------------------------------------

    private class Found(val tracks: List<Track>, val albums: List<Album>, val playlists: List<Playlist>, val books: List<Book>, val top: Item?)
    /** The last search and until when it counts. Without an answer from the web it is soon asked again. */
    private var last: Triple<String, Found, Long>? = null
    private val searching = Mutex()

    /** YouTube Music for a limited time, and whatever this phone has. Never throws. */
    private suspend fun find(query: String): Found = searching.withLock {
        val now = android.os.SystemClock.elapsedRealtime()
        last?.takeIf { it.first == query && now < it.third }?.let { return it.second }
        withContext(Dispatchers.IO) {
            val own = runCatching { core.localSearch(query) }.getOrNull()
            val known = runCatching { core.searchLocal(query) }.getOrNull()
            val web = bounded { core.search(query) }
            val said = plain(query)
            // An own file with just this title needs no network.
            val (mine, others) = own?.tracks.orEmpty().partition { plain(it.title) == said }
            Found(
                (mine + (web ?: known)?.tracks.orEmpty() + others).distinctBy { it.id },
                ((web ?: known)?.albums.orEmpty() + own?.albums.orEmpty()).distinctBy { it.id },
                ((web ?: known)?.playlists.orEmpty() + own?.playlists.orEmpty()).distinctBy { it.id },
                books().filter { it.has(query) }, web?.top,
            ).also { last = Triple(query, it, android.os.SystemClock.elapsedRealtime() + if (web != null) 10 * 60_000 else 8_000) }
        }
    }

    suspend fun searchItems(query: String): List<MediaItem> {
        val f = find(query)
        found = f.tracks
        return f.tracks.take(20).map { track(SEARCH, it, "Songs") } + f.books.take(5).map { book(it, "Audiobooks") } +
            f.albums.take(8).map { album(it, "Albums") } + f.playlists.take(8).map { playlist(it, "Playlists") }
    }
    @Volatile private var found: List<Track> = emptyList()

    // ---- data ---------------------------------------------------------------------------------------

    private fun signedIn() = core.authStatus().let { it == AuthStatus.AUTHENTICATED || it == AuthStatus.VALIDATING || it == AuthStatus.TEMPORARILY_UNAVAILABLE }
    private fun books(): List<Book> = runCatching { core.books() }.getOrDefault(emptyList())
    /** What comes after the song that plays. A book has no such list. */
    private fun upcoming() = core.queueView().let { q -> q.items.drop(q.items.indexOfFirst { it.entryId == q.currentEntry } + 1).takeIf { q.currentEntry != null }.orEmpty().filter { !isBook(it.track.id) } }
    private fun history(): List<Track> = runCatching { core.historyCached(60u) }.getOrDefault(emptyList()).map { it.track }.distinctBy { it.id }

    private fun quickPicks(): List<Track> {
        val liked = runCatching { core.likedCached() }.getOrDefault(emptyList())
        return (core.homeCached()?.picks.orEmpty() + history() + liked).distinctBy { it.id }.take(QUICK_LIMIT)
    }

    private suspend fun contextTracks(ctx: String): List<Track> = when {
        ctx == QUICK -> quickPicks()
        ctx == AGAIN -> core.homeCached()?.again.orEmpty()
        ctx == FRESH -> core.homeCached()?.fresh.orEmpty()
        ctx == LIKED -> core.likedCached()
        ctx == HISTORY -> history()
        ctx == SEARCH -> found
        ctx == OWN_SONGS -> core.localTracks()
        ctx == OWN_LIKED -> core.localLiked()
        ctx.startsWith("$FD:") -> core.localFolder(Uri.decode(ctx.substringAfter(':'))).tracks
        ctx.startsWith("$PL:") -> ctx.substringAfter(':').let { id -> core.playlistEntriesCached(id).ifEmpty { bounded { core.playlistEntries(id, false) }.orEmpty() }.map { it.track } }
        ctx.startsWith("$AL:") -> bounded { core.album(ctx.substringAfter(':')).tracks }.orEmpty()
        ctx.startsWith("$AR:") -> bounded { core.artist(ctx.substringAfter(':')).tracks }.orEmpty()
        else -> emptyList()
    }

    /** Calls into the core cannot be interrupted: after this time the answer is no longer waited for. */
    private suspend fun <R : Any> bounded(block: () -> R?): R? {
        val answer = calls.async { runCatching(block).getOrNull() }
        return withTimeoutOrNull(REMOTE_TIMEOUT_MS) { answer.await() }
    }
    private val calls = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    // ---- ids & items ---------------------------------------------------------------------------------

    private fun ctxOf(folderId: String) = folderId.substringBefore(SEP) + ":" + folderId.substringAfter(SEP)
    /** `t|<list>|<song>` -> the list */
    private fun ctxIn(id: String) = id.substringAfter(SEP).substringBeforeLast(SEP)

    private fun playbackCtx(ctx: String): PlaybackCtx = when {
        ctx == LIKED -> PlaybackCtx.LikedSongs
        ctx == OWN_SONGS || ctx == OWN_LIKED || ctx.startsWith("$FD:") -> PlaybackCtx.Collection("local")
        ctx.startsWith("$PL:") -> PlaybackCtx.Playlist(ctx.substringAfter(':'))
        ctx.startsWith("$AL:") -> PlaybackCtx.Album(ctx.substringAfter(':'))
        ctx.startsWith("$AR:") -> PlaybackCtx.Artist(ctx.substringAfter(':'))
        else -> PlaybackCtx.Standalone
    }

    private fun drawable(id: Int): Uri = Uri.Builder().scheme("android.resource").authority(app.packageName).appendPath("drawable").appendPath(app.resources.getResourceEntryName(id)).build()

    private fun entry(
        id: String, title: String, sub: String? = null, art: String? = null, open: Boolean = false, group: String? = null, icon: Int? = null, extras: Bundle = Bundle(),
        type: Int = if (open) MediaMetadata.MEDIA_TYPE_FOLDER_MIXED else MediaMetadata.MEDIA_TYPE_MUSIC,
    ): MediaItem {
        if (group != null) extras.putString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE, group)
        return MediaItem.Builder().setMediaId(id).setMediaMetadata(
            MediaMetadata.Builder().setTitle(title).setSubtitle(sub?.ifEmpty { null }).setArtist(sub?.ifEmpty { null }).setIsBrowsable(open).setIsPlayable(!open)
                .setMediaType(type).setArtworkUri(icon?.let(::drawable) ?: Covers.uri(app, art)).setExtras(extras).build(),
        ).build()
    }
    /** A line with a drawn symbol instead of a cover. */
    private fun symbol(id: String, title: String, icon: Int, group: String? = null) = entry(id, title, open = true, icon = icon, group = group, extras = Bundle().apply { putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_SINGLE_ITEM, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_CATEGORY_LIST_ITEM) })

    /** Names to read, not covers to search through. */
    private fun lines() = Bundle().apply { putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_SINGLE_ITEM, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM) }

    private fun playlist(p: Playlist, group: String? = null) = entry("$PL$SEP${p.id}", p.title, p.trackCount?.let { songs(it.toLong()) }, p.thumbnailUrl, open = true, group = group)
    private fun album(a: Album, group: String? = null) = entry("$AL$SEP${a.id}", a.title, a.artistName, a.coverUrl, open = true, group = group)
    private fun shuffleItem(ctx: String, title: String, group: String? = null) = entry("$SH$SEP$ctx", title, icon = R.drawable.car_shuffle, group = group)
    private fun track(ctx: String, t: Track, group: String? = null) = entry("$T$SEP$ctx$SEP${t.id}", t.title, t.artistName, t.coverUrl, group = group)
    /** Playing takes the whole list; a car shows its beginning. */
    private fun songList(ctx: String, l: List<Track>) = if (l.isEmpty()) emptyList() else listOf(shuffleItem(ctx, "Shuffle play")) + l.take(LONGEST).map { track(ctx, it) }

    private fun progress(part: Double) = Bundle().apply {
        putInt(MediaConstants.EXTRAS_KEY_COMPLETION_STATUS, if (part >= 1) MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_FULLY_PLAYED else if (part > 0) MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_PARTIALLY_PLAYED else MediaConstants.EXTRAS_VALUE_COMPLETION_STATUS_NOT_PLAYED)
        if (part > 0 && part < 1) putDouble(MediaConstants.EXTRAS_KEY_COMPLETION_PERCENTAGE, part)
    }
    private fun book(b: Book, group: String? = null, sub: String? = null) = entry(
        "$BK$SEP${b.id}", b.title, sub ?: if (b.begun()) b.state() else b.author, b.coverUrl, group = group, type = MediaMetadata.MEDIA_TYPE_AUDIO_BOOK,
        extras = progress(if (b.finished) 1.0 else if (b.durationMs > 0u) b.atMs.toDouble() / b.durationMs.toDouble() else 0.0),
    )
    private fun Book.meta() = book(this).mediaMetadata.buildUpon()

    companion object {
        const val ROOT = "root"
        const val RECENT = "recent"
        const val HOME = "home"
        const val LIBRARY = "library"
        const val BOOKS = "books"
        const val LOCAL = "localfiles"
        const val QUICK = "quick"
        const val AGAIN = "again"
        const val FRESH = "fresh"
        const val LIKED = "liked"
        const val UP_NEXT = "upnext"
        const val Q = "q"
        const val HISTORY = "history"
        const val ALBUMS = "albums"
        const val SEARCH = "search"
        const val CHAPTERS = "chapters"
        const val ALL_BOOKS = "allbooks"
        const val AUTHORS = "authors"
        const val SERIES = "series"
        const val HERE = "herebooks"
        const val DONE = "donebooks"
        const val BY = "by"
        const val OWN_LIKED = "ownliked"
        const val OWN_ALBUMS = "ownalbums"
        const val OWN_ARTISTS = "ownartists"
        const val OWN_SONGS = "ownsongs"
        const val FOLDERS = "folders"
        const val BK = "bk"
        const val CH = "ch"
        const val CP = "cp"
        const val PL = "pl"
        const val AL = "al"
        const val AR = "ar"
        const val FD = "fd"
        const val T = "t"
        const val SH = "sh"
        const val SEP = "|"
        /** Places that are a list of songs, and the kinds of ids that open one. */
        private val SONGS = setOf(QUICK, AGAIN, FRESH, LIKED, HISTORY, OWN_SONGS, OWN_LIKED)
        private val SINGLES = setOf(QUICK, AGAIN, FRESH, HISTORY, SEARCH)
        private val LISTS = listOf(PL, AL, AR, FD)
        const val SHORT = 8
        const val LONGEST = 500
        const val LONGEST_QUEUE = 100
        const val QUICK_LIMIT = 40
        const val REFRESH_MS = 5 * 60_000L
        const val REMOTE_TIMEOUT_MS = 6_000L
    }
}
