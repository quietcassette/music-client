package dev.music.client

import androidx.media3.common.AudioAttributes
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.source.MergingMediaSource
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.exoplayer.ExoPlayer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.music_android.AdvanceResult
import uniffi.music_android.FailureClass
import uniffi.music_android.Moment
import uniffi.music_android.PreviousResult
import uniffi.music_android.RecoveryAction
import uniffi.music_android.StartResult
import uniffi.music_android.StreamSource
import uniffi.music_android.songTime
import uniffi.music_android.videoTime

/**
 * Drives the one ExoPlayer from the Rust core. The core owns the queue, shuffle/repeat, N+1
 * pre-resolution, bounded recovery and session persistence; this class only translates between
 * real Media3 player events and core calls. There is no Kotlin copy of the queue: the timeline holds
 * the current item plus at most one pre-resolved next item (gapless).
 */
@UnstableApi
class PlaybackCoordinator(
    private val context: Context,
    private val app: MusicApp,
    private val player: ExoPlayer,
    private val scope: CoroutineScope,
    /** Says on a car's screen what went wrong; the phone's own screen has it already. */
    private val tell: (String) -> Unit = {},
    private val stopService: () -> Unit,
) : Player.Listener {

    private val core get() = app.core

    /** Source loaded in the player now / pre-resolved next item appended behind it. */
    @Volatile var current: StreamSource? = null; private set
    private var appended: StreamSource? = null
    private var epoch = 0
    private var prefetchRequested = false
    private var tick: Job? = null
    private var pauseCleanup: Job? = null
    private var netWait: ConnectivityManager.NetworkCallback? = null
    private var waits = 0
    private var recordedKey: Pair<ULong, ULong>? = null
    private var preparing: Job? = null
    /** A song on its way into the player. */
    private var starting: Job? = null
    private val queueing = Mutex()
    /** Telling the core that the player went on to the next song by itself. */
    private var moving: Job? = null

    /** The song's own source while its video plays in its place, and that video. */
    private var song: StreamSource? = null
    private var shown: VideoState.On? = null
    private var opening: Job? = null
    private val matches = object : LinkedHashMap<Pair<String, String>, List<Moment>>() {
        override fun removeEldestEntry(e: MutableMap.MutableEntry<Pair<String, String>, List<Moment>>?) = size > 32
    }

    /** Position in the song, also while a video of it plays. */
    private fun songAt(): Long {
        val p = player.currentPosition.coerceAtLeast(0)
        return shown?.map?.takeIf { it.isNotEmpty() }?.let { songTime(it, p) } ?: p
    }

    init {
        player.addListener(this)
        tick = scope.launch { progressLoop() }
    }

    // ---- commands -----------------------------------------------------------------------------

    fun startEntry(entry: ULong, startMs: Long = 0, paused: Boolean = false) {
        val my = ++epoch
        forgetVideo()
        waits = 0
        cancelNetworkWait()
        clearAppended()
        starting = scope.launch {
            val r = withContext(Dispatchers.IO) {
                core.setNetwork(app.networkKind())
                runCatching { core.startEntry(entry, paused) }
            }
            if (my != epoch) return@launch
            val res = r.getOrElse {
                say(it.message ?: "playback failed")
                return@launch
            }
            when (res) {
                is StartResult.Source -> load(res.source, startMs, !paused)
                is StartResult.Failed -> handleFailure(entry, res.generation, startMs, res.kind, null, null)
            }
            app.refreshQueueBg()
        }
    }

    private fun say(message: String) { app.postError(message); tell(message) }

    /** Something else was chosen: a song that is still on its way does not begin any more. */
    fun dropStart() { if (starting?.isActive == true) { epoch++; starting?.cancel() } }

    /**
     * A line of the queue on a car's screen. The songs in between are skipped: the one that plays moves up to the chosen one, so Previous
     * goes back to what was heard and not to a song that was passed over. Nothing is taken out; a list that repeats still has them all.
     */
    fun goTo(entry: ULong) {
        scope.launch {
            if (queueing.withLock { withContext(Dispatchers.IO) { skipTo(entry) } }) startEntry(entry)
        }
    }
    private fun skipTo(entry: ULong): Boolean {
        val q = core.queueView(); val from = q.items.indexOfFirst { it.entryId == q.currentEntry }; val to = q.items.indexOfFirst { it.entryId == entry }
        if (from >= 0 && to > from + 1) core.moveQueueEntry(q.items[from].entryId, (to - 1).toUInt())
        return core.selectEntry(entry)
    }

    /** On (or back) by so much in a book; the end of one of its files is no border. */
    private fun skip(book: StreamSource, by: Long) {
        val pos = player.currentPosition.coerceAtLeast(0)
        scope.launch { withContext(Dispatchers.IO) { core.bookSkip(book.trackId, pos.toULong(), by) }?.let { jump(it) } }
    }
    private suspend fun jump(to: uniffi.music_android.BookSpot) {
        if (to.entryId == current?.entryId) player.seekTo(to.startMs.toLong())
        else if (withContext(Dispatchers.IO) { core.selectEntry(to.entryId) }) startEntry(to.entryId, to.startMs.toLong(), paused = !player.playWhenReady)
    }

    fun next() {
        current?.takeIf { isBook(it.trackId) }?.let { return skip(it, ON_MS) }
        scope.launch {
            when (val a = withContext(Dispatchers.IO) { core.next() }) {
                is AdvanceResult.Play -> startEntry(a.entryId)
                else -> stopPlayback()
            }
        }
    }

    fun previous() {
        current?.takeIf { isBook(it.trackId) }?.let { return skip(it, -BACK_MS) }
        scope.launch {
            val pos = player.currentPosition.coerceAtLeast(0)
            when (val r = withContext(Dispatchers.IO) { core.previous(pos.toULong()) }) {
                is PreviousResult.Play -> startEntry(r.entryId)
                else -> { player.seekTo(0); withContext(Dispatchers.IO) { core.noteSeek(0uL) } }
            }
        }
    }

    // ---- music video ----------------------------------------------------------------------------

    private fun forgetVideo() {
        opening?.cancel()
        song = null
        shown = null
        if (app.video.value != VideoState.Off) app.video.value = VideoState.Off
    }

    /**
     * Play a video of the current song in its place, with its own sound, from the same musical moment. The song goes on until the video
     * is ready. Picture and sound come from one player, so they cannot drift apart.
     */
    fun openVideo(videoId: String) {
        val cur = song ?: current ?: return
        opening?.cancel()
        app.video.value = VideoState.Preparing(videoId)
        opening = scope.launch {
            val track = withContext(Dispatchers.IO) { core.queueView().items.firstOrNull { it.entryId == cur.entryId }?.track } ?: return@launch
            val v = withContext(Dispatchers.IO) { runCatching { core.videoSource(cur.entryId, track.id, videoId, MAX_HEIGHT) } }.getOrElse {
                app.video.value = VideoState.Failed("This video could not be loaded.")
                return@launch
            }
            val key = track.id to videoId
            val map = v.map ?: matches[key] ?: withTimeoutOrNull(COMPARE_MS) { app.compare(track.id, videoId) }
            if (map != null) matches[key] = map
            if ((song ?: current)?.entryId != cur.entryId) return@launch
            val at = songAt()
            clearAppended()
            song = cur
            shown = VideoState.On(cur.entryId, videoId, v.width.toInt(), v.height.toInt(), map.orEmpty())
            current = v.sound.copy(entryId = cur.entryId, generation = cur.generation)
            val sound = ProgressiveMediaSource.Factory(DataSource.Factory { app.streams().createDataSource() }).createMediaSource(mediaItem(current!!, track))
            val picture = ProgressiveMediaSource.Factory(DataSource.Factory { app.pictures() }).createMediaSource(MediaItem.Builder().setUri(v.pictureUrl).setMimeType(v.pictureMime).build())
            val play = player.playWhenReady
            player.setMediaSource(MergingMediaSource(sound, picture), if (map != null) videoTime(map, at) else at)
            player.prepare()
            player.playWhenReady = play
            app.video.value = shown!!
        }
    }

    /** Back to the song's own sound, at the same moment. */
    fun closeVideo(message: String? = null) {
        val at = songAt(); val src = song
        forgetVideo()
        if (message != null) app.video.value = VideoState.Failed(message)
        if (src != null) { val play = player.playWhenReady; epoch++; scope.launch { load(src, at, play) } }
    }

    /** UI or voice mutated the core queue: the appended next item may be stale. */
    fun onQueueChanged() {
        clearAppended()
        app.refreshQueueBg()
        if (current != null && player.playWhenReady) follow()
    }

    /** Resumption path: the session loads [source] itself; the coordinator only tracks it. */
    suspend fun adoptForResumption(source: StreamSource, track: uniffi.music_android.Track?) {
        if (track != null) withContext(Dispatchers.IO) { fetchCover(track) }
        epoch++
        current = source
        appended = null
        prefetchRequested = false
        waits = 0
        voice(isBook(source.trackId))
        app.refreshQueueBg()
        follow()
    }

    fun stopPlayback() {
        epoch++
        forgetVideo()
        preparing?.cancel()
        cancelNetworkWait()
        player.stop()
        player.clearMediaItems()
        current = null
        appended = null
        app.refreshQueueBg()
    }

    /** Position is read on the main thread; the SQLite write runs on a background thread (never opens the core just to persist). */
    fun persistNow() {
        if (!app.coreReady) return
        val pos = songAt()
        app.launchBg { runCatching { app.core.saveSession(pos.toULong()) }; PlacesJob.plan(app) }
    }

    /** Android Auto / voice / external controller asked to play something: put it in the shared core queue and start it. Returns when it is loaded. */
    suspend fun play(req: PlayRequest) {
        val (entry, at) = queueing.withLock {
            withContext(Dispatchers.IO) {
                if (req.entry != null) req.entry.takeIf(::skipTo)?.let { it to 0L }
                else if (req.book != null) runCatching { core.bookPlay(req.book, req.atMs?.toULong()) }.getOrNull()?.let { it.entryId to it.startMs.toLong() }
                else runCatching { core.playTracks(req.tracks, req.index.toUInt(), req.ctx)?.also { if (req.shuffle) core.setShuffle(true) } }.getOrNull()?.let { it to 0L }
            }
        } ?: return say(if (req.book != null) "Your book server can’t be reached." else "This can’t be played.")
        app.refreshQueueBg()
        startEntry(entry, at)
        starting?.join()
    }

    /** The song that waited while a book played, where it was left. */
    suspend fun backToMusic() {
        val s = queueing.withLock { withContext(Dispatchers.IO) { runCatching { core.backToMusic() }.getOrNull() } } ?: return
        app.refreshQueueBg()
        app.booksChanged.tryEmit(Unit)
        startEntry(s.entryId, s.startMs.toLong())
        starting?.join()
    }

    fun release() {
        tick?.cancel()
        preparing?.cancel()
        pauseCleanup?.cancel()
        cancelNetworkWait()
        player.removeListener(this)
    }

    // ---- loading ------------------------------------------------------------------------------

    private suspend fun load(src: StreamSource, startMs: Long, play: Boolean) {
        val track = withContext(Dispatchers.IO) { core.queueView().items.firstOrNull { it.entryId == src.entryId }?.track?.also(::fetchCover) }
        current = src
        appended = null
        prefetchRequested = false
        waits = 0
        voice(isBook(src.trackId))
        player.setMediaItem(mediaItem(src, track), startMs.coerceAtLeast(0))
        player.prepare()
        player.playWhenReady = play
        if (play) follow()
    }

    /**
     * After a song has started: add similar songs when little is left in the queue, then fetch the next song's link and its first
     * seconds, so Next is immediate.
     */
    private fun follow() {
        preparing?.cancel()
        preparing = scope.launch {
            delay(PREPARE_AFTER_MS)
            val grown = withContext(Dispatchers.IO) { runCatching { core.fillSimilar() }.getOrDefault(false) }
            if (grown) {
                app.refreshQueueBg()
                // The queue ran out while they were on their way.
                if (player.playbackState == Player.STATE_ENDED) return@launch next()
            }
            withContext(Dispatchers.IO) {
                runCatching { core.nextTrackId()?.let { app.prepare(it) } }
            }
        }
    }

    private var speech = false
    /** Books have their own speed, and pause for a spoken announcement instead of going on quietly under it. */
    private fun voice(book: Boolean) {
        if (book) player.setPlaybackSpeed(app.bookSpeed) else if (speech) player.setPlaybackSpeed(1f)
        if (book == speech) return
        speech = book
        player.setAudioAttributes(AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(if (book) C.AUDIO_CONTENT_TYPE_SPEECH else C.AUDIO_CONTENT_TYPE_MUSIC).build(), true)
    }

    /** Track info for a resumption card: no URI, nothing is resolved or loaded. */
    fun metadataOnlyItem(entry: ULong, track: uniffi.music_android.Track?): MediaItem =
        MediaItem.Builder().setMediaId(entry.toString()).setMediaMetadata(
            MediaMetadata.Builder().setTitle(track?.title).setArtist(track?.artistName).setIsPlayable(true).setIsBrowsable(false).build(),
        ).build()

    fun itemFor(src: StreamSource, track: uniffi.music_android.Track?): MediaItem = mediaItem(src, track)

    /** Small pictures of own files for the notification and the lock screen. */
    private val covers = java.util.Collections.synchronizedMap(object : LinkedHashMap<String, ByteArray>() {
        override fun removeEldestEntry(e: MutableMap.MutableEntry<String, ByteArray>?) = size > 6
    })
    private fun fetchCover(t: uniffi.music_android.Track) {
        val a = t.coverUrl?.takeIf { isLocal(it) || isBook(it) } ?: return
        if (a in covers) return
        runCatching {
            val raw = app.ownPicture(a) ?: return
            val o = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
            android.graphics.BitmapFactory.decodeByteArray(raw, 0, raw.size, o)
            o.inJustDecodeBounds = false; o.inSampleSize = (minOf(o.outWidth, o.outHeight) / 512).coerceAtLeast(1)
            val b = android.graphics.BitmapFactory.decodeByteArray(raw, 0, raw.size, o) ?: return
            covers[a] = java.io.ByteArrayOutputStream().also { b.compress(android.graphics.Bitmap.CompressFormat.JPEG, 85, it) }.toByteArray()
        }
    }

    private fun mediaItem(src: StreamSource, track: uniffi.music_android.Track?): MediaItem {
        val md = MediaMetadata.Builder()
            .setTitle(track?.title)
            .setArtist(track?.artistName)
            .setAlbumTitle(track?.albumTitle)
            .setIsPlayable(true)
            .setIsBrowsable(false)
        // The system cannot open covers of own files by address, so it gets the picture itself.
        val own = track?.coverUrl?.takeIf { isLocal(it) || isBook(it) }
        src.authorization?.let { app.bookKey = src.url.substringBefore("/api/items/") to it }
        if (own != null) covers[own]?.let { md.setArtworkData(it, MediaMetadata.PICTURE_TYPE_FRONT_COVER) } else track?.coverUrl?.let { md.setArtworkUri(Uri.parse(it)) }
        return MediaItem.Builder()
            .setMediaId(src.entryId.toString())
            .setUri(src.url)
            // Stable track+format identity; never contains the signed URL (REQUIREMENTS.md 11.3).
            .setCustomCacheKey(src.cacheKey.ifEmpty { null })
            .setMimeType(src.mime.substringBefore(';').trim().ifEmpty { null })
            .setMediaMetadata(md.build())
            .build()
    }

    private fun clearAppended() {
        // Everything behind the item that is playing now (after a gapless transition the playing item is not at index 0).
        val from = player.currentMediaItemIndex + 1
        if (from in 1 until player.mediaItemCount) player.removeMediaItems(from, player.mediaItemCount)
        appended = null
        prefetchRequested = false
    }

    // ---- progress, pre-resolution --------------------------------------------------------------

    private suspend fun progressLoop() {
        while (scope.isActive) {
            delay(1000)
            val src = current ?: continue
            if (!player.isPlaying) continue
            val pos = player.currentPosition.coerceAtLeast(0)
            val songMs = songAt()
            val dur = player.duration.takeIf { it != C.TIME_UNSET && it > 0 }
            val my = epoch
            if (isBook(src.trackId)) when (val s = app.sleep.value) {
                is Sleep.At -> if (android.os.SystemClock.elapsedRealtime() >= s.elapsed) { app.sleep.value = null; player.pause(); continue }
                is Sleep.Place -> if (withContext(Dispatchers.IO) { core.bookSpot(s.book, s.ms.toULong()) }?.let { it.entryId == src.entryId && pos >= it.startMs.toLong() - 500 } == true) { app.sleep.value = null; player.pause(); continue }
                null -> {}
            }
            val want = withContext(Dispatchers.IO) {
                core.reportProgress(src.entryId, src.generation, songMs.toULong(), src.client)
                // A genuine local play (feeds Recently Played / Quick Picks): once per start, after a few seconds.
                val key = src.entryId to src.generation
                if (pos >= RECORD_AFTER_MS && recordedKey != key) {
                    recordedKey = key
                    core.queueView().items.firstOrNull { it.entryId == src.entryId }?.track?.let { runCatching { core.recordPlay(it) } }
                }
                !prefetchRequested && appended == null && core.shouldPrefetch(pos.toULong(), dur?.toULong())
            }
            if (want && my == epoch) {
                prefetchRequested = true
                scope.launch { prefetch(src, my) }
            }
        }
    }

    private suspend fun prefetch(cur: StreamSource, my: Int) {
        val next = withContext(Dispatchers.IO) { runCatching { core.prefetchNext(cur.entryId) }.getOrNull() } ?: return
        if (my != epoch || current?.entryId != cur.entryId || appended != null) return
        val stillNext = withContext(Dispatchers.IO) { core.peekNext() == next.entryId }
        if (!stillNext) return
        val track = withContext(Dispatchers.IO) { core.queueView().items.firstOrNull { it.entryId == next.entryId }?.track?.also(::fetchCover) }
        appended = next
        player.addMediaItem(mediaItem(next, track))
    }

    // ---- player events ------------------------------------------------------------------------

    override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
        if (reason != Player.MEDIA_ITEM_TRANSITION_REASON_AUTO || mediaItem == null) return
        val entry = mediaItem.mediaId.toULongOrNull() ?: return
        val my = ++epoch
        forgetVideo()
        moving = scope.launch {
            // Drop the finished item(s) so the timeline never grows and index 0 is always what plays.
            if (player.currentMediaItemIndex > 0) player.removeMediaItems(0, player.currentMediaItemIndex)
            val a = withContext(Dispatchers.IO) { core.onTrackEnded() }
            if (my != epoch) return@launch
            val next = appended
            if (a is AdvanceResult.Play && a.entryId == entry && next != null && next.entryId == entry) {
                val gen = withContext(Dispatchers.IO) { core.adoptEntry(entry) }
                current = next.copy(generation = gen)
                appended = null
                prefetchRequested = false
                app.refreshQueueBg()
                follow()
            } else if (a is AdvanceResult.Play) {
                startEntry(a.entryId) // queue changed under the gapless transition: follow the core
            } else {
                stopPlayback()
            }
        }
    }

    override fun onPlaybackStateChanged(state: Int) {
        // A player without a song also counts as "at the end" once it is told to get ready.
        if (state != Player.STATE_ENDED || current == null) return
        val my = ++epoch
        scope.launch {
            val a = withContext(Dispatchers.IO) { core.onTrackEnded() }
            if (my != epoch) return@launch
            if (a is AdvanceResult.Play) startEntry(a.entryId) else app.refreshQueueBg()
        }
    }

    override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
        val pos = songAt()
        val book = current?.takeIf { playWhenReady && isBook(it.trackId) }
        if (book != null) scope.launch {
            // While this phone was paused another device may have gone on.
            val to = withContext(Dispatchers.IO) { runCatching { core.bookCatchUp(book.trackId, pos.toULong()) }.getOrNull() }
            if (to != null && current?.entryId == book.entryId) jump(to)
        }
        scope.launch(Dispatchers.IO) { core.setPlaying(playWhenReady, pos.toULong()) }
        // A song that was loaded paused gets its followers when it begins.
        if (playWhenReady && current != null) follow()
        if (!playWhenReady && isBook(current?.trackId)) app.launchBg { delay(6_000); PlacesJob.plan(app) }
        pauseCleanup?.cancel()
        if (!playWhenReady && player.playbackState != Player.STATE_IDLE) {
            // Extended pause (23.6): persist, release the player, stop the service. Cancellable timer, no worker.
            pauseCleanup = scope.launch {
                delay(EXTENDED_PAUSE_MS)
                if (!player.playWhenReady) {
                    persistNow()
                    player.stop()
                    player.clearMediaItems()
                    current = null
                    stopService()
                }
            }
        }
    }

    override fun onPositionDiscontinuity(
        oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int,
    ) {
        if (reason == Player.DISCONTINUITY_REASON_SEEK) {
            val ms = songAt()
            scope.launch(Dispatchers.IO) { core.noteSeek(ms.toULong()) }
        }
    }

    override fun onPlayerError(error: PlaybackException) {
        if (shown != null) return closeVideo("This video stopped working.")
        val failingId = player.currentMediaItem?.mediaId
        val cur = current
        val src = cur ?: return
        if (failingId != null && failingId != src.entryId.toString()) {
            // The next song failed just as it began. The core must hear exactly once that the last one ended (the transition may be
            // telling it right now), then the song is started afresh; wherever the core is, playback follows it and never stands still.
            val entry = failingId.toULongOrNull() ?: return
            val my = ++epoch
            val told = moving
            scope.launch {
                told?.join()
                val at = withContext(Dispatchers.IO) { if (core.queueView().currentEntry == entry) entry else (core.onTrackEnded() as? AdvanceResult.Play)?.entryId }
                if (my == epoch) { if (at != null) startEntry(at) else stopPlayback() }
            }
            return
        }
        val pos = player.currentPosition.coerceAtLeast(0)
        handleFailure(src.entryId, src.generation, pos, classify(error), src.client, src.itag)
    }

    // ---- failure & recovery (8.3-8.5) ----------------------------------------------------------

    private fun handleFailure(entry: ULong, gen: ULong, pos: Long, kind: FailureClass, client: String?, itag: UInt?) {
        val my = epoch
        scope.launch {
            val action = withContext(Dispatchers.IO) {
                runCatching { core.reportFailure(entry, gen, pos.coerceAtLeast(0).toULong(), kind, client, itag) }
            }.getOrElse { say(it.message ?: "playback failed"); return@launch }
            if (my != epoch) return@launch
            when (action) {
                is RecoveryAction.Reload -> load(action.source, action.seekMs.toLong(), action.resume)
                is RecoveryAction.Ignore -> {}
                is RecoveryAction.WaitForConnectivity -> {
                    if (++waits > MAX_CONNECTIVITY_WAITS) {
                        say("No connection. Press play to try again.")
                        stopPlayback()
                    } else {
                        // Core answers Network/Timeout with "wait" without resolving. When the network is back, report a
                        // budget-spending kind so recovery really re-resolves instead of looping on "wait".
                        waitForNetwork { handleFailure(entry, gen, pos, FailureClass.EXPIRED_URL, client, itag) }
                    }
                }
                is RecoveryAction.Skip -> when (val a = action.advance) {
                    is AdvanceResult.Play -> startEntry(a.entryId)
                    else -> stopPlayback()
                }
                is RecoveryAction.Stop -> { say("Playback failed: ${action.reason}"); stopPlayback() }
            }
            app.refreshQueueBg()
        }
    }

    private fun classify(e: PlaybackException): FailureClass {
        var t: Throwable? = e.cause
        while (t != null) {
            if (t is HttpDataSource.InvalidResponseCodeException) {
                return when (t.responseCode) {
                    401, 403 -> FailureClass.HTTP403
                    404, 410 -> FailureClass.EXPIRED_URL
                    // 429/5xx are the server's answer, not an outage: they must spend recovery budget (8.3).
                    429, in 500..599 -> FailureClass.EXPIRED_URL
                    else -> FailureClass.EXPIRED_URL
                }
            }
            t = t.cause
        }
        return when (e.errorCode) {
            PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_FAILED -> FailureClass.NETWORK
            PlaybackException.ERROR_CODE_IO_NETWORK_CONNECTION_TIMEOUT -> FailureClass.TIMEOUT
            PlaybackException.ERROR_CODE_DECODING_FAILED,
            PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
            PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED -> FailureClass.DECODER_FAILURE
            PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
            PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED -> FailureClass.UNSUPPORTED_FORMAT
            else -> FailureClass.EXPIRED_URL // unknown: re-resolve, never counts against client health
        }
    }

    // ---- connectivity (only while waiting; no background monitoring, 29.5) ---------------------

    private fun waitForNetwork(retry: () -> Unit) {
        cancelNetworkWait()
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val cb = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                cm.unregisterNetworkCallback(this)
                netWait = null
                scope.launch { delay(RETRY_DELAY_MS); retry() }
            }
        }
        netWait = cb
        cm.registerDefaultNetworkCallback(cb)
    }

    private fun cancelNetworkWait() {
        val cb = netWait ?: return
        netWait = null
        runCatching { context.getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(cb) }
    }

    companion object {
        const val COMPARE_MS = 14_000L
        const val ON_MS = 30_000L
        const val BACK_MS = 10_000L
        val MAX_HEIGHT = 1080u
        const val RECORD_AFTER_MS = 5_000L
        const val PREPARE_AFTER_MS = 1_200L
        const val EXTENDED_PAUSE_MS = 12 * 60 * 1000L
        const val MAX_CONNECTIVITY_WAITS = 5
        const val RETRY_DELAY_MS = 2_000L
    }
}
