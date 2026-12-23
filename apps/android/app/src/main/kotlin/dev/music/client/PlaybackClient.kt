@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.content.ComponentName
import android.content.Context
import android.os.Bundle
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

data class NowPlaying(
    val title: String? = null,
    val artist: String? = null,
    val artworkUrl: String? = null,
    val playing: Boolean = false,
    val buffering: Boolean = false,
    val connected: Boolean = false,
)

/** Position/duration live in their own flow so the 2 Hz progress tick only recomposes the progress bars. */
data class Progress(val positionMs: Long = 0, val durationMs: Long = 0)

/** Phone UI side of the session: a MediaController (transport) plus custom commands for core-queue actions. */
class PlaybackClient(private val context: Context) {
    private var future: ListenableFuture<MediaController>? = null
    private var controller: MediaController? = null
    private val pending = ArrayDeque<(MediaController) -> Unit>()

    private val _state = MutableStateFlow(NowPlaying())
    val state: StateFlow<NowPlaying> get() = _state
    private val _progress = MutableStateFlow(Progress())
    val progress: StateFlow<Progress> get() = _progress

    private val listener = object : Player.Listener {
        override fun onEvents(player: Player, events: Player.Events) = publish(player)
    }

    fun connect() {
        if (future != null) return
        val token = SessionToken(context, ComponentName(context, PlaybackService::class.java))
        val f = MediaController.Builder(context, token).buildAsync()
        future = f
        f.addListener({
            val c = runCatching { f.get() }.getOrNull()
            if (c == null) {
                future = null
            } else {
                controller = c
                c.addListener(listener)
                publish(c)
                while (pending.isNotEmpty()) pending.removeFirst()(c)
            }
        }, MoreExecutors.directExecutor())
    }

    fun release() {
        controller?.removeListener(listener)
        future?.let { MediaController.releaseFuture(it) }
        future = null
        controller = null
    }

    private val main = android.os.Handler(android.os.Looper.getMainLooper())

    /** A MediaController only answers on the main thread, and buttons do their work with the core on others: every command goes over here. */
    private fun run(block: (MediaController) -> Unit) {
        if (android.os.Looper.myLooper() != main.looper) { main.post { run(block) }; return }
        val c = controller
        if (c != null) block(c) else { pending.addLast(block); connect() }
    }

    private fun publish(p: Player) {
        val m: MediaMetadata = p.mediaMetadata
        _state.value = NowPlaying(
            title = m.title?.toString(), artist = m.artist?.toString(), artworkUrl = m.artworkUri?.toString(),
            playing = p.isPlaying, buffering = p.playbackState == Player.STATE_BUFFERING, connected = true,
        )
        publishProgress(p)
    }

    private fun publishProgress(p: Player) {
        _progress.value = Progress(p.currentPosition.coerceAtLeast(0), p.duration.coerceAtLeast(0))
    }

    /** Where the player is right now; the flow above only ticks twice a second. */
    val positionMs: Long get() = controller?.currentPosition?.coerceAtLeast(0) ?: _progress.value.positionMs
    /** A song is loaded, playing or paused (false right after the app has started). */
    val loaded: Boolean get() = (controller?.mediaItemCount ?: 0) > 0
    fun setSpeed(x: Float) = run { it.setPlaybackSpeed(x) }
    val speed: Float get() = controller?.playbackParameters?.speed ?: 1f

    /** Pictures of the screens without a player (tests). */
    internal fun show(now: NowPlaying, at: Progress) { _state.value = now; _progress.value = at }

    fun refreshPosition() { controller?.let { publishProgress(it) } }

    fun startEntry(entry: ULong, startMs: Long = 0, paused: Boolean = false) = run {
        it.sendCustomCommand(PlaybackService.CMD_START_ENTRY, Bundle().apply {
            putLong(PlaybackService.ARG_ENTRY, entry.toLong()); putLong(PlaybackService.ARG_START_MS, startMs); putBoolean(PlaybackService.ARG_PAUSED, paused)
        })
    }
    fun queueChanged() = run { it.sendCustomCommand(PlaybackService.CMD_QUEUE_CHANGED, Bundle.EMPTY) }
    fun stop() = run { it.sendCustomCommand(PlaybackService.CMD_STOP_PLAYBACK, Bundle.EMPTY) }
    /** Play this video in place of the song; `null` = the song again. */
    fun video(id: String?) = run { it.sendCustomCommand(PlaybackService.CMD_VIDEO, Bundle().apply { putString(PlaybackService.ARG_VIDEO, id) }) }
    fun setPicture(v: android.view.TextureView) = run { it.setVideoTextureView(v) }
    fun clearPicture(v: android.view.TextureView) { controller?.clearVideoTextureView(v) }
    fun showPicture(on: Boolean) {
        controller?.let { it.trackSelectionParameters = it.trackSelectionParameters.buildUpon().setTrackTypeDisabled(androidx.media3.common.C.TRACK_TYPE_VIDEO, !on).build() }
    }
    /** "Play … on Marlow", spoken to the phone. The service finds out what is meant, as it does in the car. */
    fun playSpoken(words: String, extras: Bundle?) = run {
        it.setMediaItem(MediaItem.Builder().setRequestMetadata(MediaItem.RequestMetadata.Builder().setSearchQuery(words).setExtras(extras).build()).build())
        it.prepare(); it.play()
    }
    fun toggle() = run { if (it.isPlaying) it.pause() else it.play() }
    fun next() = run { it.seekToNext() }
    fun previous() = run { it.seekToPrevious() }
    fun seekTo(ms: Long) = run { it.seekTo(ms) }
}
