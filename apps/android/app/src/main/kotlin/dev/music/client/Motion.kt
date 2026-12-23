package dev.music.client

import androidx.compose.animation.core.animate
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.VectorConverter
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer

/**
 * How things move, the same as on Windows (`--motion-*` in `apps/windows/src/app.css`): one curve (another for pages), three lengths, and a spring for what
 * a finger holds. Android's own "Remove animations" setting turns all of it off, because Compose follows it.
 */
object Motion {
    val ease = CubicBezierEasing(.2f, .8f, .2f, 1f)
    /** Presses, colours, icons, and anything that leaves. */
    fun <T> fast() = tween<T>(140, easing = ease)
    /** Things that arrive or change place. */
    fun <T> normal() = tween<T>(240, easing = ease)
    /** The whole screen. */
    fun <T> slow() = tween<T>(380, easing = ease)
    /** Pages, and a whole screen that leaves: starts gently, or the first two frames would show most of it. */
    fun <T> page() = tween<T>(300, easing = CubicBezierEasing(.3f, 0f, .1f, 1f))
    /** What was let go. */
    fun <T> loose() = spring<T>(Spring.DampingRatioNoBouncy, Spring.StiffnessMediumLow)
}

/** A value a finger moves directly, and that glides back when it is let go. */
class Pull(private val scope: CoroutineScope) {
    var at by mutableFloatStateOf(0f)
    private var back: Job? = null
    fun by(d: Float, least: Float = Float.NEGATIVE_INFINITY) { back?.cancel(); at = (at + d).coerceAtLeast(least) }
    fun loose(speed: Float = 0f) { back?.cancel(); back = scope.launch { animate(at, 0f, speed, Motion.loose()) { v, _ -> at = v } } }
}

@Composable
fun rememberPull(): Pull { val scope = rememberCoroutineScope(); return remember { Pull(scope) } }

/** Gives way a little under the finger. */
@Composable
fun Modifier.press(source: InteractionSource, to: Float = .94f): Modifier {
    val held by source.collectIsPressedAsState()
    val s = animateFloatAsState(if (held) to else 1f, Motion.fast(), label = "press")
    return graphicsLayer { scaleX = s.value; scaleY = s.value }
}

/** Fades in whenever `key` changes; what is there from the start just stands there. */
@Composable
fun Modifier.appear(key: Any?): Modifier {
    val begun = remember { booleanArrayOf(false) }
    val a = remember(key) { Animatable(if (begun[0]) 0f else 1f) }
    LaunchedEffect(key) { begun[0] = true; a.animateTo(1f, Motion.normal()) }
    return graphicsLayer { alpha = a.value }
}

/** A page whose content has just come: it fades in over the placeholders instead of replacing them at once. */
@Composable
fun Modifier.arrive(ready: Boolean): Modifier {
    val a = animateFloatAsState(if (ready) 1f else 0f, Motion.normal(), label = "arrive")
    return graphicsLayer { alpha = if (ready) .3f + .7f * a.value else 1f }
}

/** Glides from one place to the next, but stands at the first one at once. `null` until there is one. */
@Composable
fun glide(to: Offset?): State<Offset>? {
    val at = remember { Animatable(Offset.Zero, Offset.VectorConverter) }
    var placed by remember { mutableStateOf(false) }
    LaunchedEffect(to) {
        if (to == null) return@LaunchedEffect
        if (placed) at.animateTo(to, Motion.normal()) else { at.snapTo(to); placed = true }
    }
    return if (placed) at.asState() else null
}
