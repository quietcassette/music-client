package dev.music.client

import androidx.activity.compose.LocalActivity
import android.content.pm.ActivityInfo
import android.graphics.Bitmap
import android.view.TextureView
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import uniffi.music_android.Moment
import uniffi.music_android.Track
import uniffi.music_android.VideoChoice
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** What the player shows of a video. Set by the playback side; the page only reads it. */
sealed interface VideoState {
    data object Off : VideoState
    /** The song keeps playing meanwhile. */
    data class Preparing(val videoId: String) : VideoState
    /** `map`: where song and video line up; empty = not known, so lyrics cannot follow. */
    data class On(val entry: ULong, val videoId: String, val width: Int, val height: Int, val map: List<Moment>) : VideoState
    data class Failed(val message: String) : VideoState
}

/** What there is to show for a song, before anything plays. */
sealed interface VideoPick {
    data object Looking : VideoPick
    data class Choose(val list: List<VideoChoice>) : VideoPick
    data object Opened : VideoPick
}

/**
 * Baked-in black bars. Old clips and film formats sit inside a larger black picture, and some videos change shape on the way. Fed with
 * small copies of the picture; picture is never cut off: the frame widens at once and only gets smaller when that holds for a while.
 */
class Bars {
    /** x, y, width, height of the picture, as fractions. */
    var part = FULL; private set
    private val seen = ArrayDeque<FloatArray>()

    /** Whether `part` has changed. */
    fun add(px: IntArray, w: Int, h: Int): Boolean {
        fun lit(c: Int) = ((c shr 16 and 255) * 54 + (c shr 8 and 255) * 183 + (c and 255) * 19) shr 8 > 24
        var x0 = w; var x1 = -1; var y0 = h; var y1 = -1
        for (y in 0 until h) for (x in 0 until w) if (lit(px[y * w + x])) { x0 = min(x0, x); x1 = max(x1, x); y0 = min(y0, y); y1 = max(y1, y) }
        // A dark scene says nothing about the shape.
        if (x1 < x0 || (x1 - x0 + 1) * (y1 - y0 + 1) < w * h * .18f) return false
        val box = floatArrayOf(x0 / w.toFloat(), y0 / h.toFloat(), (x1 + 1) / w.toFloat(), (y1 + 1) / h.toFloat())
        seen.addLast(box)
        if (seen.size > HOLD) seen.removeFirst()
        val u = floatArrayOf(seen.minOf { it[0] }, seen.minOf { it[1] }, seen.maxOf { it[2] }, seen.maxOf { it[3] })
        val cur = floatArrayOf(part[0], part[1], part[0] + part[2], part[1] + part[3])
        val out = box[0] < cur[0] - EDGE || box[1] < cur[1] - EDGE || box[2] > cur[2] + EDGE || box[3] > cur[3] + EDGE
        val smaller = seen.size == HOLD && (u[0] > cur[0] + EDGE || u[1] > cur[1] + EDGE || u[2] < cur[2] - EDGE || u[3] < cur[3] - EDGE)
        if (!out && !smaller) return false
        val b = if (out) floatArrayOf(min(u[0], cur[0]), min(u[1], cur[1]), max(u[2], cur[2]), max(u[3], cur[3])) else u
        // Bars thinner than this are not worth a different frame.
        for (i in 0..1) { if (b[i] < THIN) b[i] = 0f; if (b[i + 2] > 1 - THIN) b[i + 2] = 1f }
        val next = floatArrayOf(b[0], b[1], b[2] - b[0], b[3] - b[1])
        if ((0..3).all { abs(next[it] - part[it]) < .004f }) return false
        part = next
        return true
    }

    companion object {
        val FULL = floatArrayOf(0f, 0f, 1f, 1f)
        const val HOLD = 14
        private const val EDGE = .02f
        private const val THIN = .022f
    }
}

/** The video's colours, for the backdrop: each new picture is mixed into the last, so the light moves instead of jumping. */
private class Glow {
    private val at = FloatArray(N * N * 3)
    private var begun = false
    fun add(px: IntArray, w: Int, h: Int, part: FloatArray): ImageBitmap {
        val small = IntArray(N * N)
        for (y in 0 until N) for (x in 0 until N) {
            val sx = ((part[0] + part[2] * (x + .5f) / N) * w).toInt().coerceIn(0, w - 1); val sy = ((part[1] + part[3] * (y + .5f) / N) * h).toInt().coerceIn(0, h - 1)
            small[y * N + x] = px[sy * w + sx]
        }
        val soft = softCopy(small)
        for (i in soft.indices) for (c in 0..2) {
            val v = (soft[i] shr (16 - 8 * c) and 255).toFloat(); val k = i * 3 + c
            at[k] = if (begun) at[k] + (v - at[k]) * .3f else v
        }
        begun = true
        val out = IntArray(N * N) { i -> (255 shl 24) or (at[i * 3].toInt() shl 16) or (at[i * 3 + 1].toInt() shl 8) or at[i * 3 + 2].toInt() }
        return Bitmap.createBitmap(out, N, N, Bitmap.Config.ARGB_8888).asImageBitmap()
    }
}

/** The picture in a frame of its own shape, or what stands in for it. `onGlow` gets the light around it. */
@Composable
fun VideoStage(track: Track, full: Boolean, modifier: Modifier = Modifier, onTap: () -> Unit, onDouble: () -> Unit, onGlow: (ImageBitmap?) -> Unit) {
    val vm = LocalVm.current
    val state by vm.video.collectAsStateWithLifecycle()
    val pick by vm.videoPick.collectAsStateWithLifecycle()
    val on = state as? VideoState.On
    val bars = remember(on?.videoId) { Bars() }
    var part by remember(on?.videoId) { mutableStateOf(Bars.FULL) }
    var view by remember { mutableStateOf<TextureView?>(null) }
    val now by vm.playback.state.collectAsStateWithLifecycle()

    LaunchedEffect(view, on?.videoId, now.playing) {
        val tv = view ?: return@LaunchedEffect
        if (on == null) return@LaunchedEffect
        val glow = Glow(); val shot = Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888); val px = IntArray(W * H)
        while (isActive) {
            if (tv.isAvailable) {
                tv.getBitmap(shot)
                val light = withContext(Dispatchers.Default) {
                    shot.getPixels(px, 0, W, 0, 0, W, H)
                    if (bars.add(px, W, H)) part = bars.part
                    if (px.any { it and 0xFFFFFF != 0 }) glow.add(px, W, H, bars.part) else null
                }
                if (light != null) onGlow(light)
            }
            if (!now.playing) break
            delay(130)
        }
    }
    DisposableEffect(Unit) { onDispose { onGlow(null) } }
    // Nobody sees the picture while the app is in the background: only the sound goes on.
    LifecycleStartEffect(Unit) { vm.playback.showPicture(true); onStopOrDispose { vm.playback.showPicture(false) } }

    BoxWithConstraints(modifier, contentAlignment = Alignment.Center) {
        if (on == null) { Standin(track, state, pick); return@BoxWithConstraints }
        val shape by animateFloatAsState(on.width * part[2] / (on.height * part[3]), tween(260), label = "shape")
        val x by animateFloatAsState(part[0], tween(260), label = "x"); val y by animateFloatAsState(part[1], tween(260), label = "y")
        val w by animateFloatAsState(part[2], tween(260), label = "w"); val h by animateFloatAsState(part[3], tween(260), label = "h")
        val fw = minOf(maxWidth, maxHeight * shape); val fh = fw / shape
        Box(Modifier.size(fw, fh).clip(if (full) RectangleShape else Ui.r).background(Color.Black).clipToBounds().pointerInput(Unit) { detectTapGestures(onDoubleTap = { onDouble() }) { onTap() } }) {
            AndroidView(
                { c -> TextureView(c).also { view = it; vm.playback.setPicture(it) } },
                // The whole picture is laid out larger than the frame, so that only the part inside the bars is in it.
                Modifier.layout { m, c ->
                    val pw = (c.maxWidth / w).roundToInt(); val ph = (c.maxHeight / h).roundToInt()
                    val p = m.measure(Constraints.fixed(pw, ph))
                    layout(c.maxWidth, c.maxHeight) { p.place(-(pw * x).roundToInt(), -(ph * y).roundToInt()) }
                },
                onRelease = { vm.playback.clearPicture(it); view = null },
            )
        }
    }
}
private const val W = 96
private const val H = 54

@Composable
private fun Standin(track: Track, state: VideoState, pick: VideoPick) {
    val vm = LocalVm.current
    Column(Modifier.fillMaxSize(), Arrangement.spacedBy(12.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
        when {
            state is VideoState.Failed -> { Line("No video right now", Ui.t2); Line(state.message, Ui.t4, lines = 3, align = TextAlign.Center); Btn("Try again") { vm.startVideo(track, again = true) } }
            pick is VideoPick.Choose && pick.list.isEmpty() -> { Line("No video found", Ui.t2); Line("There’s no matching video for this song.", Ui.t4) }
            pick is VideoPick.Choose -> {
                Line("Pick a video", Ui.t2)
                Line("YouTube Music doesn’t link a video to this song. The one you pick plays with its own sound.", Ui.t4, lines = 3, align = TextAlign.Center)
                LazyColumn {
                    items(pick.list, key = { it.videoId }) { c ->
                        Row(Modifier.fillMaxWidth().clip(Ui.rs).clickable { vm.pickVideo(track, c.videoId) }.padding(vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
                            Box(Modifier.size(104.dp, 58.dp).clip(Ui.rs).background(Ui.tone)) { c.thumbnail?.let { coil3.compose.AsyncImage(it, null, Modifier.fillMaxSize(), contentScale = androidx.compose.ui.layout.ContentScale.Crop) } }
                            Column(Modifier.padding(start = 14.dp)) { Line(c.title, Ui.t3, lines = 2); Line(listOfNotNull(c.channel, c.durationS?.let { ViewTransforms.formatTime(it.toLong() * 1000) }).joinToString(" · "), Ui.t4) }
                        }
                    }
                }
            }
            else -> { CircularProgressIndicator(Modifier.size(32.dp), color = Color.White, strokeWidth = 3.dp); Line(if (state is VideoState.Preparing) "Matching the video to the song…" else "Looking for the video…", Ui.t4) }
        }
    }
}

/** Full screen: the phone turned sideways without system bars. Undone when it leaves the screen. */
@Composable
fun FullScreen(turn: Boolean, bare: Boolean) {
    val act = LocalActivity.current ?: return
    DisposableEffect(turn) {
        act.requestedOrientation = if (turn) ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE else ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        onDispose { act.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED }
    }
    DisposableEffect(bare) {
        val c = WindowCompat.getInsetsController(act.window, act.window.decorView)
        c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (bare) c.hide(WindowInsetsCompat.Type.systemBars()) else c.show(WindowInsetsCompat.Type.systemBars())
        onDispose { c.show(WindowInsetsCompat.Type.systemBars()) }
    }
}
