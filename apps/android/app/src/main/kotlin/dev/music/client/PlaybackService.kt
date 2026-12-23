package dev.music.client

import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.datasource.DataSource
import androidx.media3.session.CommandButton
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.mapLatest
import kotlinx.coroutines.flow.onStart
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.music_android.AuthStatus
import uniffi.music_android.QueueView
import uniffi.music_android.RepeatKind
import uniffi.music_android.StartResult

/**
 * The single authoritative playback service (REQUIREMENTS.md 23.1): one ExoPlayer inside one
 * MediaLibrarySession. Phone UI, notification, Bluetooth, headset and (Milestone 7) Android Auto all
 * talk to this session. Next/Previous are routed to the Rust queue, never to the player's timeline.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@UnstableApi
class PlaybackService : MediaLibraryService() {

    private lateinit var player: ExoPlayer
    private lateinit var session: MediaLibrarySession
    private lateinit var coordinator: PlaybackCoordinator
    private lateinit var library: AutoLibrary
    internal lateinit var callback: MediaLibrarySession.Callback
        private set
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    override fun onCreate() {
        super.onCreate()
        val app = application as MusicApp
        // Cold start (23.1): open the core (SQLite, tokio, RustyPipe, Keystore) on a background thread while the
        // player and session are built here. Nothing below needs it; the session is ready without it.
        app.warmUp()
        library = AutoLibrary(app)

        // The factory runs on ExoPlayer's playback thread, so the single SimpleCache (11.4) is opened there, not on main.
        val cacheFactory = DataSource.Factory { app.streams().createDataSource() }

        player = ExoPlayer.Builder(this, app.renderers())
            .setMediaSourceFactory(DefaultMediaSourceFactory(cacheFactory))
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                /* handleAudioFocus = */ true,
            )
            .setHandleAudioBecomingNoisy(true)
            .setWakeMode(C.WAKE_MODE_NETWORK)
            .setLoadControl(DefaultLoadControl.Builder().setBufferDurationsMs(15_000, 50_000, 400, 1_500).build())
            .build()

        coordinator = PlaybackCoordinator(this, app, player, scope, ::tellCar) { pauseAllPlayersAndStopSelf() }

        val activity = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        callback = LibraryCallback(app)
        session = MediaLibrarySession.Builder(this, CorePlayer(player), callback)
            .setSessionActivity(activity)
            .build()
        showButtons(app)
    }

    /** What went wrong, for the screen of a car or a watch. */
    private fun tellCar(message: String) { if (::session.isInitialized) session.sendError(SessionError(SessionError.ERROR_UNKNOWN, message)) }

    // ---- buttons beside play and pause (car, notification) ---------------------------------------------------

    /** What the buttons show. `liked` is null when the song cannot be liked. */
    private data class Look(val book: Boolean, val liked: Boolean?, val shuffle: Boolean, val repeat: RepeatKind, val other: Other? = null)
    /** The other side of the player: the book to go on with while music plays, or the song that waits while a book does. */
    private data class Other(val id: String, val title: String)
    private var look: Look? = null
    private var upNext = false
    /** Shown at once, while YouTube Music is still being told. */
    private val wanted = MutableStateFlow<Pair<String, Boolean>?>(null)

    private fun showButtons(app: MusicApp) {
        scope.launch {
            combine(app.queue, app.likesChanged.onStart { emit(Unit) }, wanted, app.booksChanged.onStart { emit(Unit) }) { q, _, w, _ -> q to w }.mapLatest { (q, w) -> withContext(Dispatchers.IO) { lookOf(app, q, w) } }.distinctUntilChanged().collect {
                look = it
                session.setMediaButtonPreferences(buttons(it))
            }
        }
        // "Up next" on the car's screen, and its place on Home, follow the queue.
        scope.launch {
            app.queue.map { q -> q?.items.orEmpty().map { it.entryId } to q?.currentEntry }.distinctUntilChanged().collect { (ids, now) ->
                val left = if (now == null) 0 else ids.size - 1 - ids.indexOf(now)
                session.notifyChildrenChanged(AutoLibrary.UP_NEXT, left, null)
                if ((left > 0) != upNext) { upNext = left > 0; session.notifyChildrenChanged(AutoLibrary.HOME, Int.MAX_VALUE, null) }
            }
        }
    }
    private fun lookOf(app: MusicApp, q: QueueView?, w: Pair<String, Boolean>?): Look? {
        val t = q?.current() ?: return null
        if (isBook(t.id)) return Look(true, null, false, RepeatKind.OFF, runCatching { app.core.parkedTrack() }.getOrNull()?.let { Other(it.id, it.title) })
        val liked = runCatching {
            when {
                w?.first == t.id -> w.second
                isLocal(t.id) -> app.core.localLiked().any { it.id == t.id }
                app.core.authStatus() in SIGNED_IN -> app.core.likedCached().any { it.id == t.id }
                else -> null
            }
        }.getOrNull()
        return Look(false, liked, q.shuffle, q.repeat, runCatching { app.core.books().firstOrNull { it.begun() } }.getOrNull()?.let { Other(it.id, it.title) })
    }
    private fun buttons(l: Look?): List<CommandButton> {
        fun button(icon: Int, name: String, what: String, slot: Int) = CommandButton.Builder(icon).setDisplayName(name).setSessionCommand(SessionCommand(what, Bundle.EMPTY)).setSlots(slot, CommandButton.SLOT_OVERFLOW).build()
        fun drawn(icon: Int, name: String, what: String) = CommandButton.Builder(CommandButton.ICON_UNDEFINED).setCustomIconResId(icon).setDisplayName(name).setSessionCommand(SessionCommand(what, Bundle.EMPTY)).setSlots(CommandButton.SLOT_OVERFLOW).build()
        return when {
            l == null -> emptyList()
            // Previous and Next do the same in a book, so the keys on the steering wheel work too; these say so.
            l.book -> listOfNotNull(
                button(CommandButton.ICON_SKIP_BACK_10, "Back 10 seconds", ACTION_BACK, CommandButton.SLOT_BACK_SECONDARY),
                button(CommandButton.ICON_SKIP_FORWARD_30, "On 30 seconds", ACTION_ON, CommandButton.SLOT_FORWARD_SECONDARY),
                l.other?.let { drawn(R.drawable.car_note, "Back to ${it.title}", ACTION_MUSIC) },
            )
            else -> listOfNotNull(
                l.liked?.let { button(if (it) CommandButton.ICON_HEART_FILLED else CommandButton.ICON_HEART_UNFILLED, if (it) "Remove from liked songs" else "Like", ACTION_LIKE, CommandButton.SLOT_BACK_SECONDARY) },
                // Second, so it is not hidden behind the dots.
                l.other?.let { drawn(R.drawable.car_books, "Continue ${it.title}", ACTION_BOOK) },
                button(if (l.shuffle) CommandButton.ICON_SHUFFLE_ON else CommandButton.ICON_SHUFFLE_OFF, if (l.shuffle) "Shuffle is on" else "Shuffle is off", ACTION_SHUFFLE, CommandButton.SLOT_FORWARD_SECONDARY),
                when (l.repeat) {
                    RepeatKind.OFF -> button(CommandButton.ICON_REPEAT_OFF, "Repeat is off", ACTION_REPEAT, CommandButton.SLOT_OVERFLOW)
                    RepeatKind.ALL -> button(CommandButton.ICON_REPEAT_ALL, "Repeat all", ACTION_REPEAT, CommandButton.SLOT_OVERFLOW)
                    RepeatKind.ONE -> button(CommandButton.ICON_REPEAT_ONE, "Repeat this song", ACTION_REPEAT, CommandButton.SLOT_OVERFLOW)
                },
            )
        }
    }

    /** The newest request wins, whether from a list, a voice or a button. */
    private fun ask(work: suspend () -> Unit) {
        asked?.cancel()
        coordinator.dropStart()
        asked = scope.launch { work() }
    }

    private fun pressed(what: String) {
        val app = application as MusicApp
        val now = app.queue.value ?: return
        val track = now.current() ?: return
        val l = look ?: return
        when (what) {
            ACTION_BACK -> if (l.book) coordinator.previous()
            ACTION_ON -> if (l.book) coordinator.next()
            ACTION_BOOK -> if (!l.book) l.other?.let { b -> ask { coordinator.play(PlayRequest(emptyList(), 0, uniffi.music_android.PlaybackCtx.Standalone, false, book = b.id)) } }
            ACTION_MUSIC -> if (l.book) ask { coordinator.backToMusic() }
            ACTION_LIKE -> l.liked?.let { was ->
                wanted.value = track.id to !was
                scope.launch {
                    val done = withContext(Dispatchers.IO) { runCatching { app.core.setLiked(track, !was) }.isSuccess }
                    if (!done) { app.postError("This could not be saved."); tellCar("This could not be saved.") }
                    app.likesChanged.emit(Unit)
                    wanted.compareAndSet(track.id to !was, null)
                }
            }
            ACTION_SHUFFLE, ACTION_REPEAT -> if (!l.book) scope.launch {
                withContext(Dispatchers.IO) {
                    if (what == ACTION_SHUFFLE) app.core.setShuffle(!l.shuffle)
                    else app.core.setRepeat(when (l.repeat) { RepeatKind.OFF -> RepeatKind.ALL; RepeatKind.ALL -> RepeatKind.ONE; RepeatKind.ONE -> RepeatKind.OFF })
                }
                coordinator.onQueueChanged()
            }
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession = session

    override fun onTaskRemoved(rootIntent: Intent?) {
        // 23.5: keep playing while actively playing/buffering with play intent; otherwise persist and stop.
        val active = player.playWhenReady && (player.playbackState == Player.STATE_READY || player.playbackState == Player.STATE_BUFFERING)
        if (!active) {
            coordinator.persistNow()
            pauseAllPlayersAndStopSelf()
        }
    }

    override fun onDestroy() {
        coordinator.persistNow()
        coordinator.release()
        session.release()
        player.release()
        scope.cancel()
        super.onDestroy()
    }

    /** Finding and starting what a car, a voice or another device asked for. */
    private var asked: Job? = null

    /** Next/Previous (buttons, notification, headset, Auto) go to the core queue, not the timeline. */
    private inner class CorePlayer(p: Player) : ForwardingPlayer(p) {
        private val routed = setOf(
            COMMAND_SEEK_TO_NEXT, COMMAND_SEEK_TO_PREVIOUS, COMMAND_SEEK_TO_NEXT_MEDIA_ITEM, COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
        )
        override fun getAvailableCommands(): Player.Commands =
            super.getAvailableCommands().buildUpon().addAll(*routed.toIntArray()).build()
        override fun isCommandAvailable(command: Int): Boolean = command in routed || super.isCommandAvailable(command)

        // ExoPlayer announces its own list of commands whenever its timeline changes, without the ones added here. Everyone listening
        // would then take Next for unavailable, because the timeline rarely holds a next song. They get the list of this player instead.
        private val listeners = java.util.IdentityHashMap<Player.Listener, Player.Listener>()
        override fun addListener(listener: Player.Listener) = super.addListener(listeners.getOrPut(listener) {
            java.lang.reflect.Proxy.newProxyInstance(Player.Listener::class.java.classLoader, arrayOf(Player.Listener::class.java)) { _, m, args ->
                val a = if (m.parameterTypes.singleOrNull() == Player.Commands::class.java) arrayOf<Any?>(availableCommands) else args.orEmpty()
                try { m.invoke(listener, *a) } catch (e: java.lang.reflect.InvocationTargetException) { throw e.targetException }
            } as Player.Listener
        })
        override fun removeListener(listener: Player.Listener) { listeners.remove(listener)?.let { super.removeListener(it) } }
        override fun hasNextMediaItem(): Boolean = true
        override fun hasPreviousMediaItem(): Boolean = true
        override fun seekToNext() = coordinator.next()
        override fun seekToNextMediaItem() = coordinator.next()
        override fun seekToPrevious() = coordinator.previous()
        override fun seekToPreviousMediaItem() = coordinator.previous()

        // External controllers (Android Auto, voice, Bluetooth, Assistant) hand us items that only carry a media id or a
        // search query. They never reach the ExoPlayer timeline: the core builds the queue and resolves a fresh stream.
        // Items WITH a uri come from our own `onPlaybackResumption` and load normally.
        // The newest request wins.
        private fun intercept(items: List<MediaItem>, startIndex: Int = 0): Boolean {
            if (items.isEmpty() || items.all { it.localConfiguration != null }) return false
            val item = items.getOrNull(startIndex) ?: items.first()
            ask {
                val req = runCatching { library.resolvePlay(item) }.onFailure { if (it is kotlinx.coroutines.CancellationException) throw it }.getOrNull()
                if (req != null) coordinator.play(req) else { app.postError("Nothing found to play."); tellCar("Nothing found to play.") }
            }
            return true
        }
        // Whoever asks for a song also says "get ready" and "play" at once. The player does not have the song yet and would go on with
        // the one before; the coordinator starts the new one by itself.
        private val waiting get() = asked?.isActive == true
        override fun prepare() { if (!waiting) super.prepare() }
        override fun play() { if (!waiting) super.play() }
        override fun setPlayWhenReady(playWhenReady: Boolean) { if (!waiting || !playWhenReady) super.setPlayWhenReady(playWhenReady) }
        override fun seekToDefaultPosition() { if (!waiting) super.seekToDefaultPosition() }
        // A line of the queue: the core has to know which song plays.
        override fun seekToDefaultPosition(mediaItemIndex: Int) = seekTo(mediaItemIndex, 0)
        override fun seekTo(mediaItemIndex: Int, positionMs: Long) {
            val entry = if (mediaItemIndex in 0 until mediaItemCount && mediaItemIndex != currentMediaItemIndex) getMediaItemAt(mediaItemIndex).mediaId.toULongOrNull() else null
            if (entry != null) coordinator.goTo(entry) else super.seekTo(mediaItemIndex, positionMs)
        }
        override fun setMediaItems(mediaItems: MutableList<MediaItem>, resetPosition: Boolean) {
            if (!intercept(mediaItems)) super.setMediaItems(mediaItems, resetPosition)
        }
        override fun setMediaItems(mediaItems: MutableList<MediaItem>, startIndex: Int, startPositionMs: Long) {
            if (!intercept(mediaItems, startIndex)) super.setMediaItems(mediaItems, startIndex, startPositionMs)
        }
        override fun setMediaItem(mediaItem: MediaItem) {
            if (!intercept(listOf(mediaItem))) super.setMediaItem(mediaItem)
        }
        override fun setMediaItem(mediaItem: MediaItem, startPositionMs: Long) {
            if (!intercept(listOf(mediaItem))) super.setMediaItem(mediaItem, startPositionMs)
        }
        override fun setMediaItem(mediaItem: MediaItem, resetPosition: Boolean) {
            if (!intercept(listOf(mediaItem))) super.setMediaItem(mediaItem, resetPosition)
        }
        override fun addMediaItem(mediaItem: MediaItem) { if (mediaItem.localConfiguration != null) super.addMediaItem(mediaItem) }
        override fun addMediaItems(mediaItems: MutableList<MediaItem>) {
            if (mediaItems.all { it.localConfiguration != null }) super.addMediaItems(mediaItems)
        }
    }

    private inner class LibraryCallback(private val app: MusicApp) : MediaLibrarySession.Callback {
        override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
            val own = controller.packageName == packageName
            // The service has to be open for Android Auto, headsets and the system. Playlists and liked songs are only shown to those that
            // need them; any other app can press play and pause, as with every player.
            val browses = own || controller.isTrusted || controller.packageName in BROWSERS || session.isAutoCompanionController(controller) || session.isAutomotiveController(controller)
            val cmds = (if (browses) MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS else MediaSession.ConnectionResult.DEFAULT_SESSION_COMMANDS).buildUpon().apply {
                if (browses) for (a in BUTTONS) add(SessionCommand(a, Bundle.EMPTY))
                if (own) { add(CMD_START_ENTRY); add(CMD_QUEUE_CHANGED); add(CMD_STOP_PLAYBACK); add(CMD_VIDEO) }
            }.build()
            return MediaSession.ConnectionResult.AcceptedResultBuilder(session).setAvailableSessionCommands(cmds).build()
        }

        // ---- Android Auto browse tree and voice search (24) -------------------------------------------------------

        override fun onGetLibraryRoot(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            val root = if (params?.isRecent == true) {
                MediaItem.Builder().setMediaId(AutoLibrary.RECENT)
                    .setMediaMetadata(MediaMetadata.Builder().setTitle("Recent").setIsBrowsable(true).setIsPlayable(false).build()).build()
            } else library.rootItem()
            // A car is about to be used: have the account and the first song's link ready.
            app.launchBg { runCatching { if (app.core.authStatus() == AuthStatus.VALIDATING) app.core.validateSession(); app.core.warmUp() } }
            // Songs in lines, everything with a cover that opens in a grid.
            val style = Bundle().apply {
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_LIST_ITEM)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, MediaConstants.EXTRAS_VALUE_CONTENT_STYLE_GRID_ITEM)
            }
            return Futures.immediateFuture(LibraryResult.ofItem(root, LibraryParams.Builder().setRecent(params?.isRecent == true).setExtras(style).build()))
        }

        override fun onGetChildren(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, parentId: String, page: Int, pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
            if (parentId == AutoLibrary.HOME && library.nothingYet()) return@future LibraryResult.ofError(SessionError(SessionError.ERROR_SESSION_AUTHENTICATION_EXPIRED, "Open Marlow on your phone and sign in."))
            val all = library.children(parentId)
            scope.launch { if (library.refresh(parentId)) session.notifyChildrenChanged(parentId, Int.MAX_VALUE, params) }
            val from = (page.toLong() * pageSize).coerceAtMost(all.size.toLong()).toInt()
            val to = (from.toLong() + pageSize).coerceAtMost(all.size.toLong()).toInt()
            LibraryResult.ofItemList(ImmutableList.copyOf(all.subList(from, to)), params)
        }

        override fun onGetItem(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> = scope.future {
            library.item(mediaId)?.let { LibraryResult.ofItem(it, null) } ?: LibraryResult.ofError(androidx.media3.session.SessionError.ERROR_BAD_VALUE)
        }

        override fun onSubscribe(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, parentId: String, params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> = Futures.immediateFuture(LibraryResult.ofVoid())

        override fun onSearch(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, query: String, params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> {
            // Answer at once, then notify when the (local-first, time-bounded) search is done.
            scope.launch {
                val n = library.searchItems(query).size
                session.notifySearchResultChanged(browser, query, n, params)
            }
            return Futures.immediateFuture(LibraryResult.ofVoid())
        }

        override fun onGetSearchResult(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, query: String, page: Int, pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
            val all = library.searchItems(query)
            val from = (page.toLong() * pageSize).coerceAtMost(all.size.toLong()).toInt()
            val to = (from.toLong() + pageSize).coerceAtMost(all.size.toLong()).toInt()
            LibraryResult.ofItemList(ImmutableList.copyOf(all.subList(from, to)), params)
        }

        /** Pass-through: ids/queries are resolved by [CorePlayer] so the core queue stays the only queue. */
        override fun onAddMediaItems(
            mediaSession: MediaSession, controller: MediaSession.ControllerInfo, mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(mediaItems)

        override fun onCustomCommand(
            session: MediaSession, controller: MediaSession.ControllerInfo, customCommand: SessionCommand, args: Bundle,
        ): ListenableFuture<SessionResult> {
            // Media3 lets through only what `onConnect` has given to this controller.
            if (customCommand.customAction in BUTTONS) pressed(customCommand.customAction)
            else if (controller.packageName != packageName) return Futures.immediateFuture(SessionResult(SessionError.ERROR_PERMISSION_DENIED))
            else when (customCommand.customAction) {
                ACTION_START_ENTRY -> {
                    asked?.cancel()
                    coordinator.startEntry(args.getLong(ARG_ENTRY).toULong(), args.getLong(ARG_START_MS, 0), args.getBoolean(ARG_PAUSED, false))
                }
                ACTION_QUEUE_CHANGED -> coordinator.onQueueChanged()
                ACTION_STOP -> coordinator.stopPlayback()
                ACTION_VIDEO -> args.getString(ARG_VIDEO)?.let { coordinator.openVideo(it) } ?: coordinator.closeVideo()
            }
            return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
        }

        /**
         * Media-button / "resume" after the service was gone (23.8): restore the persisted core queue
         * and resolve a FRESH source. Persisted data never contains a stream URL. A metadata-only request
         * (system "resume" card, `isForPlayback == false`) returns the track info without resolving anything.
         */
        override fun onPlaybackResumption(
            mediaSession: MediaSession, controller: MediaSession.ControllerInfo, isForPlayback: Boolean,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> = scope.future {
            val core = withContext(Dispatchers.IO) { app.core } // opens the core off the main thread if not warm yet
            val view = withContext(Dispatchers.IO) { core.queueView() }
            val entry = view.currentEntry ?: throw IllegalStateException("nothing to resume")
            val at = if (view.ended) 0L else view.positionMs.toLong()
            val track = view.items.firstOrNull { it.entryId == entry }?.track
            if (!isForPlayback) {
                return@future MediaSession.MediaItemsWithStartPosition(
                    ImmutableList.of(coordinator.metadataOnlyItem(entry, track)), 0, at,
                )
            }
            val start = withContext(Dispatchers.IO) { core.setNetwork(app.networkKind()); runCatching { core.startEntry(entry, false) }.getOrNull() }
            val src = (start as? StartResult.Source)?.source ?: run { tellCar("This can’t be played right now."); throw IllegalStateException("cannot resolve") }
            coordinator.adoptForResumption(src, track)
            MediaSession.MediaItemsWithStartPosition(
                ImmutableList.of(coordinator.itemFor(src, track)), 0, at,
            )
        }
    }

    companion object {
        /** Android Auto, the Google app (voice), Android's own settings and media controls, Wear. */
        private val BROWSERS = setOf(
            "com.google.android.projection.gearhead", "com.google.android.googlequicksearchbox", "com.google.android.carassistant", "com.google.android.wearable.app",
            "com.android.systemui", "com.android.bluetooth", "com.google.android.bluetooth",
        )
        const val ACTION_START_ENTRY = "dev.music.START_ENTRY"
        const val ACTION_QUEUE_CHANGED = "dev.music.QUEUE_CHANGED"
        const val ACTION_STOP = "dev.music.STOP"
        const val ACTION_VIDEO = "dev.music.VIDEO"
        const val ACTION_LIKE = "dev.music.LIKE"
        const val ACTION_SHUFFLE = "dev.music.SHUFFLE"
        const val ACTION_REPEAT = "dev.music.REPEAT"
        const val ACTION_BACK = "dev.music.BACK"
        const val ACTION_ON = "dev.music.ON"
        const val ACTION_BOOK = "dev.music.BOOK"
        const val ACTION_MUSIC = "dev.music.BACK_TO_MUSIC"
        private val BUTTONS = listOf(ACTION_LIKE, ACTION_SHUFFLE, ACTION_REPEAT, ACTION_BACK, ACTION_ON, ACTION_BOOK, ACTION_MUSIC)
        private val SIGNED_IN = listOf(AuthStatus.AUTHENTICATED, AuthStatus.VALIDATING, AuthStatus.TEMPORARILY_UNAVAILABLE)
        const val ARG_VIDEO = "video"
        const val ARG_ENTRY = "entry"
        const val ARG_START_MS = "startMs"
        const val ARG_PAUSED = "paused"
        val CMD_START_ENTRY = SessionCommand(ACTION_START_ENTRY, Bundle.EMPTY)
        val CMD_QUEUE_CHANGED = SessionCommand(ACTION_QUEUE_CHANGED, Bundle.EMPTY)
        val CMD_VIDEO = SessionCommand(ACTION_VIDEO, Bundle.EMPTY)
        val CMD_STOP_PLAYBACK = SessionCommand(ACTION_STOP, Bundle.EMPTY)
    }
}
