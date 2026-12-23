package dev.music.client

import androidx.media3.common.C
import androidx.media3.common.ForwardingSimpleBasePlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import uniffi.music_android.QueueItem

/**
 * What cars, watches and the system see of the player: the whole queue of the core around the song that plays. The player below holds
 * only this song and, shortly before it ends, the next one, so on its own the queue screen of Android Auto would show a single line.
 *
 * Only the list is another one. Everything that is asked of the player goes on to [core] below, except a tap on a line of the queue:
 * [goTo] tells the core which entry was meant.
 */
@UnstableApi
class QueuePlayer(private val app: MusicApp, private val core: Player, private val goTo: (ULong) -> Unit) : ForwardingSimpleBasePlayer(core) {

    private var lines: Pair<List<QueueItem>, List<MediaItemData>> = emptyList<QueueItem>() to emptyList()

    /** The queue has changed. */
    fun refresh() = invalidateState()

    override fun getState(): State {
        val state = super.getState()
        val now = core.currentMediaItem ?: return state
        val entry = now.mediaId.toULongOrNull() ?: return state
        val all = app.queue.value?.items ?: return state
        val at = all.indexOfFirst { it.entryId == entry }
        // In the moment of a change the player may already be further than the list, or the other way round.
        if (at < 0) return state
        val from = (at - BEFORE).coerceAtLeast(0)
        val part = all.subList(from, (at + AFTER + 1).coerceAtMost(all.size))
        if (lines.first != part) lines = part.toList() to part.map(::line)
        val list = lines.second.toMutableList()
        // The line of the song that plays is the player's own, with its real length, tracks and picture.
        list[at - from] = MediaItemData.Builder(entry).setMediaItem(now).setMediaMetadata(core.mediaMetadata).setTracks(core.currentTracks)
            .setDurationUs(if (core.duration == C.TIME_UNSET) C.TIME_UNSET else core.duration * 1000).setIsSeekable(core.isCurrentMediaItemSeekable).setIsDynamic(core.isCurrentMediaItemDynamic).build()
        return state.buildUpon().setPlaylist(list).setCurrentMediaItemIndex(at - from).build()
    }

    private fun line(i: QueueItem): MediaItemData {
        val t = i.track
        val md = MediaMetadata.Builder().setTitle(t.title).setArtist(t.artistName).setAlbumTitle(t.albumTitle).setArtworkUri(Covers.uri(app, t.coverUrl)).setIsPlayable(true).setIsBrowsable(false).build()
        return MediaItemData.Builder(i.entryId).setMediaItem(MediaItem.Builder().setMediaId(i.entryId.toString()).setMediaMetadata(md).build())
            .setDurationUs(t.durationS?.let { it.toLong() * 1_000_000 } ?: C.TIME_UNSET).setIsSeekable(true).build()
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        if (seekCommand != Player.COMMAND_SEEK_TO_MEDIA_ITEM) return super.handleSeek(mediaItemIndex, positionMs, seekCommand)
        val entry = if (mediaItemIndex in 0 until mediaItemCount) getMediaItemAt(mediaItemIndex).mediaId.toULongOrNull() else null
        when {
            entry != null && entry.toString() != core.currentMediaItem?.mediaId -> goTo(entry)
            positionMs == C.TIME_UNSET -> core.seekToDefaultPosition()
            else -> core.seekTo(positionMs)
        }
        return Futures.immediateVoidFuture()
    }

    private companion object {
        /** Some of what was played, and more than anyone scrolls through while driving. A long playlist would be sent whole at each change. */
        const val BEFORE = 10
        const val AFTER = 100
    }
}
