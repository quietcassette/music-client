package dev.music.client

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.ui.graphics.graphicsLayer
import android.graphics.Bitmap
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import coil3.SingletonImageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/**
 * One look for the whole app, the same as on Windows (`apps/windows/src/system.css`): white in three strengths over a backdrop made
 * from the current cover, two fills, one accent, two corner sizes, six text sizes, three weights. Screens use these values and the
 * parts in `Parts.kt` and bring none of their own.
 */
object Ui {
    val ink = Color.White
    val ink2 = Color(0xB0FFFFFF)
    val ink3 = Color(0x8CFFFFFF)
    val tone = Color(0x14FFFFFF)
    val tone2 = Color(0x26FFFFFF)
    val hair = Color(0x1AFFFFFF)
    val float = Color(0xFF1C181F)
    val onWhite = Color(0xFF161217)
    val base = Color(0xFF0E0B10)

    val rs = RoundedCornerShape(7.dp)
    val r = RoundedCornerShape(13.dp)
    val pill = RoundedCornerShape(50)
    val gut = 20.dp

    private fun plex(w: Int) = Font(R.font.plex, FontWeight(w), variationSettings = FontVariation.Settings(FontVariation.weight(w)))
    val font = FontFamily(plex(400), plex(600), plex(700))
    private fun type(size: Float, line: Float, weight: Int, tight: Float = 0f) =
        TextStyle(color = ink, fontFamily = font, fontSize = size.sp, lineHeight = (size * line).sp, fontWeight = FontWeight(weight), letterSpacing = tight.em)
    val t0 = type(33f, 1.1f, 700, -.04f)
    val t1 = type(28f, 1.15f, 700, -.035f)
    val t2 = type(20f, 1.25f, 700, -.025f)
    val t3 = type(15.5f, 1.35f, 600)
    val t4 = type(13.5f, 1.4f, 400).copy(color = ink2)
    val t5 = type(12f, 1.35f, 400).copy(color = ink2)
}

val LocalAccent = compositionLocalOf { Color(0xFFF37B86) }

/** What a cover gives the app: a tiny soft copy for the backdrop and an accent colour. */
class Art(val soft: ImageBitmap?, val accent: Color)

private val PLAIN = Art(null, Color(0xFFF37B86))
const val N = 24

@Composable
fun rememberArt(cover: String?): Art {
    val ctx = LocalContext.current
    var art by remember { mutableStateOf(PLAIN) }
    LaunchedEffect(cover) {
        if (cover == null) return@LaunchedEffect
        val res = SingletonImageLoader.get(ctx).execute(ImageRequest.Builder(ctx).data(artUrl(cover, 96)).size(96).allowHardware(false).build())
        val bmp = (res as? SuccessResult)?.image?.toBitmap() ?: return@LaunchedEffect
        art = withContext(Dispatchers.Default) { artOf(bmp) }
    }
    return art
}

fun artOf(src: Bitmap): Art {
    val s = Bitmap.createScaledBitmap(src, N, N, true)
    val px = IntArray(N * N).also { s.getPixels(it, 0, N, 0, 0, N, N) }
    val accent = accentOf(px)?.let(::readable) ?: Color(0xFFD9D5DE)
    return Art(Bitmap.createBitmap(softCopy(px), N, N, Bitmap.Config.ARGB_8888).asImageBitmap(), accent)
}

/** Blurred copy of a picture of N by N pixels. */
fun softCopy(px: IntArray): IntArray {
    var a = px
    repeat(3) { a = soften(soften(a, 1), N) }
    return a
}

/** Mean of five neighbours along one direction (`step` 1 = across, N = down). */
private fun soften(p: IntArray, step: Int): IntArray {
    val out = IntArray(p.size)
    for (i in p.indices) {
        val at = if (step == 1) i % N else i / N
        var r = 0; var g = 0; var b = 0
        for (d in -2..2) {
            val c = p[i + ((at + d).coerceIn(0, N - 1) - at) * step]
            r += c shr 16 and 255; g += c shr 8 and 255; b += c and 255
        }
        out[i] = (255 shl 24) or (r / 5 shl 16) or (g / 5 shl 8) or (b / 5)
    }
    return out
}

/** The strongest colour that is not grey, as on Windows (`palette.rs`): twelve hue groups weighted by saturation. */
fun accentOf(px: IntArray): Color? {
    val w = FloatArray(12)
    val sum = Array(12) { FloatArray(3) }
    val hsv = FloatArray(3)
    for (c in px) {
        val rgb = floatArrayOf((c shr 16 and 255) / 255f, (c shr 8 and 255) / 255f, (c and 255) / 255f)
        val hi = max(rgb[0], max(rgb[1], rgb[2])); val lo = min(rgb[0], min(rgb[1], rgb[2])); val l = (hi + lo) / 2
        val s = if (hi == lo) 0f else (hi - lo) / (1 - abs(2 * l - 1))
        if (s < .18f || l < .12f || l > .9f) continue
        hue(rgb, hi, lo, hsv)
        val k = (hsv[0] / 30).toInt().coerceIn(0, 11); val weight = s * max(.05f, 1 - abs(l - .5f) * 1.4f)
        w[k] += weight
        for (i in 0..2) sum[k][i] += rgb[i] * weight
    }
    val k = w.indices.maxBy { w[it] }
    if (w[k] < px.size * .006f) return null
    return Color(sum[k][0] / w[k], sum[k][1] / w[k], sum[k][2] / w[k])
}

private fun hue(c: FloatArray, hi: Float, lo: Float, out: FloatArray) {
    val d = hi - lo
    out[0] = 60 * when (hi) {
        c[0] -> ((c[1] - c[2]) / d).mod(6f)
        c[1] -> (c[2] - c[0]) / d + 2
        else -> (c[0] - c[1]) / d + 4
    }
}

/** Bright enough to read on the dark backdrop. */
private fun readable(c: Color): Color {
    var x = c
    repeat(12) {
        if (.2126f * x.red + .7152f * x.green + .0722f * x.blue > .52f) return x
        x = Color(x.red + (1 - x.red) * .12f, x.green + (1 - x.green) * .12f, x.blue + (1 - x.blue) * .12f)
    }
    return x
}

/** The one background: the current cover, soft and large, behind everything. Pages lie on it with a darker veil. */
@Composable
fun Backdrop(art: Art, veil: Boolean, modifier: Modifier = Modifier, glow: ImageBitmap? = null) {
    Box(modifier.fillMaxSize().background(Ui.base)) {
        // Beside a video, its own colours, moving with it. They come and go slowly over the cover's.
        var last by remember { mutableStateOf<ImageBitmap?>(null) }
        if (glow != null) last = glow
        val lit by animateFloatAsState(if (glow != null) 1f else 0f, tween(700), label = "glow")
        if (lit > 0f) last?.let { g -> Canvas(Modifier.fillMaxSize()) { drawImage(g, dstSize = IntSize(size.width.toInt(), size.height.toInt()), alpha = .66f * lit, filterQuality = FilterQuality.High) } }
        if (lit < 1f) Crossfade(art.soft, Modifier.graphicsLayer { alpha = 1f - lit }, tween(700), label = "backdrop") { soft ->
            if (soft != null) Canvas(Modifier.fillMaxSize()) {
                scale(1.5f) {
                    // Fill the window with the square cover, cut at the longer side.
                    val side = max(size.width, size.height).toInt()
                    drawImage(
                        soft, dstSize = IntSize(side, side), alpha = .62f, filterQuality = FilterQuality.High,
                        dstOffset = androidx.compose.ui.unit.IntOffset(((size.width - side) / 2).toInt(), ((size.height - side) / 2).toInt()),
                    )
                }
            }
        }
        Canvas(Modifier.fillMaxSize()) {
            drawRect(Brush.verticalGradient(listOf(Color(0x66000000), Color(0x44000000), Color(0x99000000))), size = Size(size.width, size.height))
            if (veil) drawRect(Color(0x700B090D))
        }
    }
}

@Composable
fun MusicTheme(accent: Color, content: @Composable () -> Unit) {
    val scheme = darkColorScheme(
        primary = accent, onPrimary = Ui.onWhite, background = Ui.base, onBackground = Ui.ink, surface = Ui.base, onSurface = Ui.ink, onSurfaceVariant = Ui.ink2,
        surfaceContainer = Ui.float, surfaceContainerLow = Ui.float, surfaceContainerHigh = Ui.float, outline = Ui.hair, outlineVariant = Ui.hair,
        inverseSurface = Ui.float, inverseOnSurface = Ui.ink, inversePrimary = accent,
    )
    MaterialTheme(colorScheme = scheme, typography = MaterialTheme.typography) { CompositionLocalProvider(LocalAccent provides accent, content = content) }
}

/** The usual thumbnail address in another size. */
fun artUrl(url: String, px: Int): String = SIZE.replace(url, "=w$px-h$px-l90-rj")
private val SIZE = Regex("""=w\d+-h\d+.*$""")

/** 16:9 pictures inside a 4:3 image with black bars. */
fun boxed(url: String) = url.contains("/hqdefault") || url.contains("/sddefault") || url.contains("/default.jpg")
