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
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionResult
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.guava.future
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.music_android.StartResult

/**
 * The single authoritative playback service (REQUIREMENTS.md 23.1): one ExoPlayer inside one
 * MediaLibrarySession. Phone UI, notification, Bluetooth, headset and (Milestone 7) Android Auto all
 * talk to this session. Next/Previous are routed to the Rust queue, never to the player's timeline.
 */
@UnstableApi
class PlaybackService : MediaLibraryService() {

    private lateinit var player: ExoPlayer
    private lateinit var session: MediaLibrarySession
    private lateinit var coordinator: PlaybackCoordinator
    private lateinit var library: AutoLibrary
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

        coordinator = PlaybackCoordinator(this, app, player, scope) { pauseAllPlayersAndStopSelf() }

        val activity = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        session = MediaLibrarySession.Builder(this, CorePlayer(player), LibraryCallback(app))
            .setSessionActivity(activity)
            .build()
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
        private fun intercept(items: List<MediaItem>, startIndex: Int = 0): Boolean {
            if (items.isEmpty() || items.all { it.localConfiguration != null }) return false
            val item = items.getOrNull(startIndex) ?: items.first()
            scope.launch {
                val req = library.resolvePlay(item)
                if (req != null) coordinator.play(req) else app.postError("Nothing found to play.")
            }
            return true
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
            return Futures.immediateFuture(LibraryResult.ofItem(root, params))
        }

        override fun onGetChildren(
            session: MediaLibrarySession, browser: MediaSession.ControllerInfo, parentId: String, page: Int, pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = scope.future {
            val all = library.children(parentId)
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
                val n = library.searchTracks(query).size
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
            if (controller.packageName == packageName) when (customCommand.customAction) {
                ACTION_START_ENTRY -> coordinator.startEntry(args.getLong(ARG_ENTRY).toULong(), args.getLong(ARG_START_MS, 0), args.getBoolean(ARG_PAUSED, false))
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
            val track = view.items.firstOrNull { it.entryId == entry }?.track
            if (!isForPlayback) {
                return@future MediaSession.MediaItemsWithStartPosition(
                    ImmutableList.of(coordinator.metadataOnlyItem(entry, track)), 0, view.positionMs.toLong(),
                )
            }
            val start = withContext(Dispatchers.IO) { core.startEntry(entry, false) }
            val src = (start as? StartResult.Source)?.source ?: throw IllegalStateException("cannot resolve")
            coordinator.adoptForResumption(src)
            MediaSession.MediaItemsWithStartPosition(
                ImmutableList.of(coordinator.itemFor(src, track)), 0, view.positionMs.toLong(),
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
