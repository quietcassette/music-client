@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.net.Uri
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import uniffi.music_android.AuthStatus
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Track

/** What a browse/search media item means for the shared Rust queue. */
data class PlayRequest(val tracks: List<Track>, val index: Int, val ctx: PlaybackCtx, val shuffle: Boolean, val book: String? = null)

/**
 * Browse tree and voice search for Android Auto and other MediaBrowser clients (REQUIREMENTS.md 24).
 *
 * Four shallow roots (Quick Picks / Recently Played, Liked Songs, Playlists, Albums). Everything under the
 * roots is served from the local Rust SQLite cache, so the first connect never waits on the network. Only a
 * playlist/album that has never been cached, and a voice-search fallback, use the network, each bounded by a
 * timeout. Media ids are stateless strings; at play time the list behind the id is rebuilt from the cache and
 * handed to the core queue (the same queue and the same ExoPlayer as the phone UI).
 */
class AutoLibrary(private val app: MusicApp) {

    @Volatile private var lastSearch: Pair<String, List<Track>>? = null

    // ---- tree ---------------------------------------------------------------------------------

    fun rootItem(): MediaItem = folder(ROOT, "Music")

    suspend fun children(parent: String): List<MediaItem> = withContext(Dispatchers.IO) {
        when {
            parent == ROOT -> listOf(
                folder(QUICK, "Quick Picks"), folder(MIXES, "Mixed for you"), folder(LIKED, "Liked Songs"), folder(PLAYLISTS, "Playlists"), folder(ALBUMS, "Albums"),
            ) + (if (app.core.localStatus().songs > 0u) listOf(folder(LOCAL, "Local files")) else emptyList<MediaItem>()) + (if (app.core.books().isNotEmpty()) listOf(folder(BOOKS, "Audiobooks")) else emptyList())
            // Begun ones first; each goes on where any device left off.
            parent == BOOKS -> app.core.books().filter { !it.finished }.map { b ->
                MediaItem.Builder().setMediaId("$BK$SEP${b.id}").setMediaMetadata(MediaMetadata.Builder().setTitle(b.title).setArtist(b.author).setIsPlayable(true).setIsBrowsable(false).setMediaType(MediaMetadata.MEDIA_TYPE_AUDIO_BOOK).build()).build()
            }
            parent == LOCAL -> app.core.localPlaylists().map { folder("$PL$SEP${it.id}", it.title, "Playlist") } + app.core.localAlbums().map { folder("$AL$SEP${it.id}", it.title, it.artistName) }
            parent == RECENT -> quickPicks().take(1).map { track("quick", it) }
            parent == QUICK -> listOf(shuffleItem("quick", "Shuffle Quick Picks")) + quickPicks().map { track("quick", it) }
            parent == LIKED -> {
                val liked = app.core.likedCached()
                if (liked.isEmpty()) emptyList() else listOf(shuffleItem("liked", "Shuffle Liked Songs")) + liked.map { track("liked", it) }
            }
            parent == MIXES -> app.core.homeCached()?.mixes.orEmpty().map { folder("$PL$SEP${it.id}", it.title, it.sub) }
            parent == PLAYLISTS -> app.core.playlistsCached().map {
                folder("$PL$SEP${it.id}", it.title, it.trackCount?.let { n -> "$n songs" }, it.thumbnailUrl)
            }
            parent == ALBUMS -> app.core.savedAlbumsCached().map {
                folder("$AL$SEP${it.id}", it.title, it.artistName, it.coverUrl)
            }
            parent.startsWith("$PL$SEP") || parent.startsWith("$AL$SEP") -> {
                val ctx = ctxOf(parent)
                val tracks = contextTracks(ctx)
                if (tracks.isEmpty()) emptyList() else listOf(shuffleItem(ctx, "Shuffle play")) + tracks.map { track(ctx, it) }
            }
            else -> emptyList()
        }
    }

    suspend fun item(id: String): MediaItem? = withContext(Dispatchers.IO) {
        when (id) {
            ROOT -> rootItem()
            QUICK -> folder(QUICK, "Quick Picks")
            LIKED -> folder(LIKED, "Liked Songs")
            PLAYLISTS -> folder(PLAYLISTS, "Playlists")
            MIXES -> folder(MIXES, "Mixed for you")
            ALBUMS -> folder(ALBUMS, "Albums")
            LOCAL -> folder(LOCAL, "Local files")
            else -> {
                val p = id.split(SEP)
                if (p.size == 3 && p[0] == T) contextTracks(p[1]).firstOrNull { it.id == p[2] }?.let { track(p[1], it) } else null
            }
        }
    }

    // ---- playback requests -----------------------------------------------------------------------

    /** A browse item (or a voice request with only a search query) -> the list to put in the core queue. */
    suspend fun resolvePlay(item: MediaItem): PlayRequest? = withContext(Dispatchers.IO) {
        val q = item.requestMetadata.searchQuery
        if (!q.isNullOrBlank()) {
            val tracks = searchTracks(q)
            return@withContext if (tracks.isEmpty()) null else PlayRequest(tracks, 0, PlaybackCtx.Standalone, false)
        }
        val p = item.mediaId.split(SEP)
        when {
            // "play music" with no query and no id: Quick Picks.
            item.mediaId.isEmpty() || item.mediaId == QUICK || item.mediaId == RECENT || item.mediaId == ROOT ->
                quickPicks().takeIf { it.isNotEmpty() }?.let { PlayRequest(it, 0, PlaybackCtx.Standalone, false) }
            p.size == 2 && p[0] == BK -> PlayRequest(emptyList(), 0, PlaybackCtx.Standalone, false, book = p[1])
            p.size == 2 && p[0] == SH -> contextTracks(p[1]).takeIf { it.isNotEmpty() }
                ?.let { PlayRequest(it, it.indices.random(), playbackCtx(p[1]), true) }
            p.size == 3 && p[0] == T -> {
                val list = if (p[1] == "search") lastSearch?.second.orEmpty() else contextTracks(p[1])
                val i = list.indexOfFirst { it.id == p[2] }
                if (i < 0) null else PlayRequest(list, i, if (p[1] == "search") PlaybackCtx.Standalone else playbackCtx(p[1]), false)
            }
            // A folder id (e.g. "play this playlist"): play it from the top.
            p.size == 2 && (p[0] == PL || p[0] == AL) -> contextTracks(ctxOf(item.mediaId)).takeIf { it.isNotEmpty() }
                ?.let { PlayRequest(it, 0, playbackCtx(ctxOf(item.mediaId)), false) }
            else -> null
        }
    }

    // ---- search (24.3) ----------------------------------------------------------------------------

    /** Local SQLite first; RustyPipe only when local has little, bounded by a timeout. Never throws. */
    suspend fun searchTracks(query: String): List<Track> = withContext(Dispatchers.IO) {
        lastSearch?.takeIf { it.first == query }?.let { return@withContext it.second }
        val local = runCatching { app.core.localSearch(query).tracks.take(10) + app.core.searchLocal(query).tracks }.getOrDefault(emptyList())
        val tracks = if (local.size >= 5) local else {
            val remote = try {
                withTimeout(REMOTE_TIMEOUT_MS) { runCatching { app.core.search(query)?.tracks.orEmpty() }.getOrDefault(emptyList()) }
            } catch (_: TimeoutCancellationException) { emptyList() }
            (local + remote).distinctBy { it.id }
        }
        lastSearch = query to tracks
        tracks
    }

    suspend fun searchItems(query: String): List<MediaItem> = searchTracks(query).map { track("search", it) }

    // ---- data ---------------------------------------------------------------------------------------

    private fun quickPicks(): List<Track> {
        val recent = runCatching { app.core.historyCached(60u) }.getOrDefault(emptyList()).map { it.track }
        val liked = runCatching { app.core.likedCached() }.getOrDefault(emptyList())
        return (recent + liked).distinctBy { it.id }.take(QUICK_LIMIT)
    }

    private suspend fun contextTracks(ctx: String): List<Track> {
        return when {
            ctx == "quick" -> quickPicks()
            ctx == "liked" -> app.core.likedCached()
            ctx.startsWith("$PL:") -> {
                val id = ctx.removePrefix("$PL:")
                val cached = app.core.playlistEntriesCached(id).map { it.track }
                if (cached.isNotEmpty() || app.core.authStatus() != AuthStatus.AUTHENTICATED) cached
                else bounded { app.core.playlistEntries(id, false).map { it.track } }
            }
            ctx.startsWith("$AL:") -> bounded { app.core.album(ctx.removePrefix("$AL:")).tracks }
            else -> emptyList()
        }
    }

    private suspend fun <T> bounded(block: () -> List<T>): List<T> = try {
        withTimeout(REMOTE_TIMEOUT_MS) { runCatching(block).getOrDefault(emptyList()) }
    } catch (_: TimeoutCancellationException) { emptyList() }

    // ---- ids & items ---------------------------------------------------------------------------------

    private fun ctxOf(folderId: String): String {
        val p = folderId.split(SEP)
        return "${p[0]}:${p[1]}"
    }

    private fun playbackCtx(ctx: String): PlaybackCtx = when {
        ctx == "liked" -> PlaybackCtx.LikedSongs
        ctx.startsWith("$PL:") -> PlaybackCtx.Playlist(ctx.removePrefix("$PL:"))
        ctx.startsWith("$AL:") -> PlaybackCtx.Album(ctx.removePrefix("$AL:"))
        else -> PlaybackCtx.Standalone
    }

    private fun folder(id: String, title: String, subtitle: String? = null, art: String? = null) = MediaItem.Builder()
        .setMediaId(id)
        .setMediaMetadata(
            MediaMetadata.Builder().setTitle(title).setSubtitle(subtitle).setIsBrowsable(true).setIsPlayable(false)
                .setMediaType(MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)
                .apply { art?.let { setArtworkUri(Uri.parse(it)) } }.build(),
        ).build()

    private fun shuffleItem(ctx: String, title: String) = MediaItem.Builder()
        .setMediaId("$SH$SEP$ctx")
        .setMediaMetadata(
            MediaMetadata.Builder().setTitle(title).setIsBrowsable(false).setIsPlayable(true)
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC).build(),
        ).build()

    private fun track(ctx: String, t: Track) = MediaItem.Builder()
        .setMediaId("$T$SEP$ctx$SEP${t.id}")
        .setMediaMetadata(
            MediaMetadata.Builder().setTitle(t.title).setArtist(t.artistName).setAlbumTitle(t.albumTitle)
                .setIsBrowsable(false).setIsPlayable(true).setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .apply { t.coverUrl?.takeIf { !isLocal(it) && !isBook(it) }?.let { setArtworkUri(Uri.parse(it)) } }.build(),
        ).build()

    companion object {
        const val ROOT = "root"
        const val RECENT = "recent"
        const val QUICK = "quick"
        const val LIKED = "liked"
        const val PLAYLISTS = "playlists"
        const val MIXES = "mixes"
        const val ALBUMS = "albums"
        const val LOCAL = "localfiles"
        const val BOOKS = "books"
        const val BK = "bk"
        const val PL = "pl"
        const val AL = "al"
        const val T = "t"
        const val SH = "sh"
        const val SEP = "|"
        const val QUICK_LIMIT = 40
        const val REMOTE_TIMEOUT_MS = 6_000L
    }
}
