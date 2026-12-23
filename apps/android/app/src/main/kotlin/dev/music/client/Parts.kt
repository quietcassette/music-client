package dev.music.client

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.graphics.graphicsLayer
import kotlinx.coroutines.launch
import androidx.compose.animation.core.animateFloat
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.MusicNote
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.compose.AsyncImage
import uniffi.music_android.Track

/* The parts every screen is built from. Names follow the Windows components. */

val LocalVm = staticCompositionLocalOf<MainViewModel> { error("no view model") }

@Composable
fun Line(text: String, style: TextStyle, modifier: Modifier = Modifier, color: Color = style.color, lines: Int = 1, align: TextAlign? = null) =
    Text(text, modifier, color = color, style = style, maxLines = lines, overflow = TextOverflow.Ellipsis, textAlign = align)

@Composable
fun Cover(url: String?, size: Dp?, modifier: Modifier = Modifier, shape: Shape = if (size != null && size < 80.dp) Ui.rs else Ui.r, icon: ImageVector = Icons.Rounded.MusicNote, px: Int = 240, under: Int? = null) {
    Box((if (size != null) modifier.size(size) else modifier.aspectRatio(1f)).clip(shape).background(Ui.tone), contentAlignment = Alignment.Center) {
        if (url == null) Icon(icon, null, Modifier.size(if (size != null) size * .42f else 40.dp), tint = Ui.ink3)
        else {
            val m = Modifier.matchParentSize().then(if (boxed(url)) Modifier.scale(1.34f) else Modifier)
            // A smaller copy that is mostly in memory already stands there until the large one has come.
            if (under != null) AsyncImage(artUrl(url, under), null, m, contentScale = ContentScale.Crop)
            AsyncImage(artUrl(url, px), null, m, contentScale = ContentScale.Crop)
        }
    }
}

/** Accent-coloured heart tile for liked songs. */
@Composable
fun LikedCover(size: Dp?, modifier: Modifier = Modifier) {
    val a = LocalAccent.current
    val dark = Color(a.red * .42f, a.green * .3f, a.blue * .42f)
    Box((if (size != null) modifier.size(size) else modifier.aspectRatio(1f)).clip(if (size != null && size < 80.dp) Ui.rs else Ui.r).background(Brush.linearGradient(listOf(a, dark))), contentAlignment = Alignment.Center) {
        Icon(Icons.Rounded.Favorite, null, Modifier.size(if (size != null) size * .42f else 44.dp), tint = Color.White)
    }
}

/** The one white button is the main action; the others are quiet. */
@Composable
fun Btn(label: String, main: Boolean = false, icon: ImageVector? = null, enabled: Boolean = true, onClick: () -> Unit) {
    val ink = if (main) Ui.onWhite else Ui.ink
    val touch = remember { MutableInteractionSource() }
    Row(
        Modifier.height(42.dp).press(touch, .96f).clip(Ui.pill).background(if (main) Color.White.copy(alpha = if (enabled) 1f else .45f) else Ui.tone)
            .clickable(touch, ripple(), enabled, role = Role.Button, onClick = onClick).padding(horizontal = 19.dp),
        horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally), verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) Icon(icon, null, Modifier.size(20.dp), tint = ink)
        Line(label, Ui.t3.copy(fontSize = Ui.t4.fontSize), color = if (enabled) ink else ink.copy(alpha = .5f))
    }
}

@Composable
fun Ib(icon: ImageVector, label: String, on: Boolean = false, enabled: Boolean = true, size: Dp = 44.dp, glyph: Dp = 24.dp, tint: Color = if (on) LocalAccent.current else Ui.ink2, onClick: () -> Unit) {
    val touch = remember { MutableInteractionSource() }
    val ink by animateColorAsState(if (enabled) tint else tint.copy(alpha = .35f), Motion.fast(), label = "icon")
    Box(
        Modifier.size(size).press(touch, .88f).clip(CircleShape).clickable(touch, ripple(bounded = true), enabled, label, Role.Button, onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, label, Modifier.size(glyph), tint = ink) }
}

/** Where the chosen one of a row of words stands: x is its left edge, y its width. The mark behind it glides there. */
private fun Modifier.spot(on: Boolean, told: (Offset) -> Unit) = if (on) onPlaced { told(Offset(it.positionInParent().x, it.size.width.toFloat())) } else this

/** Places: underlined words. */
@Composable
fun <T> Tabs(items: List<Pair<T, String>>, value: T, modifier: Modifier = Modifier, onPick: (T) -> Unit) {
    val accent = LocalAccent.current
    var spot by remember { mutableStateOf<Offset?>(null) }
    val mark = glide(spot)
    Row(
        modifier.horizontalScroll(rememberScrollState()).drawBehind { mark?.value?.let { drawRoundRect(accent, Offset(it.x, size.height - 4.dp.toPx()), Size(it.y, 3.dp.toPx()), CornerRadius(3.dp.toPx())) } },
        horizontalArrangement = Arrangement.spacedBy(24.dp),
    ) {
        for ((k, label) in items) {
            val on = k == value
            val ink by animateColorAsState(if (on) Ui.ink else Ui.ink2, Motion.normal(), label = "tab")
            Text(label, style = Ui.t3, color = ink, modifier = Modifier.spot(on) { spot = it }.clickable(remember { MutableInteractionSource() }, null, role = Role.Tab) { onPick(k) }.padding(vertical = 10.dp))
        }
    }
}

/** Choices: a row where the chosen one is white. */
@Composable
fun <T> Seg(items: List<Pair<T, String>>, value: T, onPick: (T) -> Unit) {
    var spot by remember { mutableStateOf<Offset?>(null) }
    val mark = glide(spot.takeIf { items.any { it.first == value } })
    Row(
        Modifier.horizontalScroll(rememberScrollState()).clip(Ui.pill).background(Ui.tone).padding(3.dp)
            .drawBehind { mark?.value?.let { drawRoundRect(Color.White, Offset(it.x, 0f), Size(it.y, size.height), CornerRadius(size.height / 2)) } },
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        for ((k, label) in items) {
            val on = k == value
            val ink by animateColorAsState(if (on) Ui.onWhite else Ui.ink2, Motion.normal(), label = "choice")
            Text(
                label, style = Ui.t4.copy(fontWeight = Ui.t3.fontWeight), color = ink,
                modifier = Modifier.spot(on) { spot = it }.clip(Ui.pill).clickable(role = Role.RadioButton) { onPick(k) }.padding(horizontal = 14.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
fun PageHead(title: String, back: Boolean = false, actions: @Composable RowScope.() -> Unit = {}) {
    val vm = LocalVm.current
    Row(Modifier.fillMaxWidth().padding(start = if (back) 8.dp else Ui.gut, end = 8.dp, top = 8.dp).heightIn(min = 52.dp), verticalAlignment = Alignment.CenterVertically) {
        if (back) Ib(Icons.AutoMirrored.Rounded.ArrowBack, "Back", tint = Ui.ink) { vm.pop() }
        Line(title, if (back) Ui.t2 else Ui.t1, Modifier.weight(1f).padding(start = if (back) 6.dp else 0.dp))
        actions()
    }
}

@Composable
fun SectionTitle(title: String, action: String? = null, onAction: () -> Unit = {}) {
    Row(Modifier.fillMaxWidth().padding(start = Ui.gut, end = 8.dp, top = 26.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Line(title, Ui.t2, Modifier.weight(1f))
        if (action != null) Text(action, Modifier.clip(Ui.pill).clickable(onClick = onAction).padding(horizontal = 12.dp, vertical = 8.dp), style = Ui.t4.copy(fontWeight = Ui.t3.fontWeight))
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Card(title: String, sub: String, img: String?, round: Boolean = false, liked: Boolean = false, modifier: Modifier = Modifier.width(148.dp), onLong: (() -> Unit)? = null, onClick: () -> Unit) {
    val touch = remember { MutableInteractionSource() }
    Column(modifier.press(touch, .97f).clip(Ui.r).combinedClickable(touch, ripple(), onLongClick = onLong, onClick = onClick)) {
        if (liked) LikedCover(null, Modifier.fillMaxWidth())
        else Cover(img, null, Modifier.fillMaxWidth(), shape = if (round) CircleShape else Ui.r, icon = if (round) Icons.Rounded.Person else Icons.Rounded.MusicNote, px = 360)
        Spacer(Modifier.height(8.dp))
        val align = if (round) TextAlign.Center else TextAlign.Start
        Line(title, Ui.t3, Modifier.fillMaxWidth(), align = align)
        if (sub.isNotEmpty()) Line(sub, Ui.t4, Modifier.fillMaxWidth(), align = align)
        // The round corner of the press area must not cut into the first letter.
        Spacer(Modifier.height(6.dp))
    }
}

@Composable
fun <T> Shelf(items: List<T>, content: @Composable (T) -> Unit) {
    LazyRow(contentPadding = PaddingValues(horizontal = Ui.gut), horizontalArrangement = Arrangement.spacedBy(14.dp)) { itemsIndexed(items) { _, i -> content(i) } }
}

/** The page's main thing: cover, name, and the white Play button. */
@Composable
fun Lead(kind: String, title: String, sub: String, cover: String?, round: Boolean = false, liked: Boolean = false, onOpen: () -> Unit, actions: @Composable RowScope.() -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = Ui.gut, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(18.dp), verticalAlignment = Alignment.CenterVertically) {
        val press = Modifier.clip(if (round) CircleShape else Ui.r).clickable(onClick = onOpen)
        if (liked) LikedCover(128.dp, press) else Cover(cover, 128.dp, press, shape = if (round) CircleShape else Ui.r, icon = if (round) Icons.Rounded.Person else Icons.Rounded.MusicNote, px = 400)
        Column(Modifier.weight(1f)) {
            Line(kind, Ui.t4)
            Line(title, Ui.t2.copy(fontSize = Ui.t1.fontSize * .84f), lines = 2)
            if (sub.isNotEmpty()) Line(sub, Ui.t4)
            Spacer(Modifier.height(10.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically, content = actions)
        }
    }
}

@Composable
fun PlayShuffle(enabled: Boolean, onPlay: () -> Unit, onShuffle: () -> Unit) {
    Btn("Play", main = true, icon = Icons.Rounded.PlayArrow, enabled = enabled, onClick = onPlay)
    Ib(Icons.Rounded.Shuffle, "Shuffle", enabled = enabled, onClick = onShuffle)
}

/** Three moving bars beside the song that plays. */
@Composable
fun Eq(playing: Boolean) {
    val a = LocalAccent.current
    // The bars sink when the song pauses. Nothing runs after that.
    val life = animateFloatAsState(if (playing) 1f else 0f, Motion.slow(), label = "eq life")
    val phase = if (playing) rememberInfiniteTransition(label = "eq").animateFloat(0f, 1f, infiniteRepeatable(tween(900), RepeatMode.Reverse), label = "eq") else null
    val last = remember { floatArrayOf(0f) }
    Box(Modifier.size(15.dp).drawBehind {
        phase?.let { last[0] = it.value }
        for (i in 0..2) {
            val h = size.height * (.3f + .7f * life.value * kotlin.math.abs(kotlin.math.sin((last[0] + i * .37f) * 3.1f)))
            drawRoundRect(a, Offset(i * 5.dp.toPx(), size.height - h), Size(3.dp.toPx(), h), CornerRadius(1.dp.toPx()))
        }
    })
}

/** This song can be tapped here: once it has stayed in view for a moment, its link is fetched. */
@Composable
fun MayPlay(t: Track) {
    val vm = LocalVm.current
    LaunchedEffect(t.id) { kotlinx.coroutines.delay(500); vm.mayPlay(t) }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TrackRow(track: Track, modifier: Modifier = Modifier, number: Int? = null, sub: String = track.artistName, onLong: (() -> Unit)? = null, menuExtra: List<MenuItem> = emptyList(), onClick: () -> Unit) {
    val vm = LocalVm.current
    val queue by vm.queue.collectAsStateWithLifecycle()
    val now by vm.playback.state.collectAsStateWithLifecycle()
    val current = queue?.let { q -> q.items.firstOrNull { it.entryId == q.currentEntry }?.track?.id } == track.id
    MayPlay(track)
    Row(
        modifier.fillMaxWidth().combinedClickable(onLongClick = onLong ?: { vm.openMenu(track, menuExtra) }, onClick = onClick).padding(start = Ui.gut, end = 6.dp).height(62.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (number != null) Box(Modifier.width(30.dp)) { if (current) Eq(now.playing) else Line("$number", Ui.t4) }
        else Cover(track.coverUrl, 48.dp, px = 144)
        Column(Modifier.weight(1f).padding(start = if (number != null) 4.dp else 14.dp, end = 8.dp)) {
            Line(track.title, Ui.t3, color = if (current) LocalAccent.current else Ui.ink)
            if (sub.isNotEmpty()) Line(sub, Ui.t4)
        }
        if (current && number == null) Eq(now.playing)
        Ib(Icons.Rounded.MoreVert, "More for ${track.title}", glyph = 20.dp) { vm.openMenu(track, menuExtra) }
    }
}

@Composable
fun LikeButton(track: Track, size: Dp = 44.dp) {
    val vm = LocalVm.current
    val liked by vm.likedIds.collectAsStateWithLifecycle()
    val on = track.id in liked
    // The heart jumps when it is tapped, not when a song comes that is liked already.
    val beat = remember(track.id) { Animatable(1f) }
    val scope = rememberCoroutineScope()
    Box(Modifier.graphicsLayer { scaleX = beat.value; scaleY = beat.value }) { Ib(if (on) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder, if (on) "Unlike" else "Like", on = on, size = size) {
        vm.toggleLike(track)
        if (!on) scope.launch { beat.animateTo(1.28f, Motion.fast()); beat.animateTo(1f, spring(.45f, Spring.StiffnessMedium)) }
    } }
}

data class MenuItem(val label: String, val icon: ImageVector, val run: () -> Unit)

@Composable
fun MenuRow(label: String, icon: ImageVector, on: Boolean = false, end: @Composable () -> Unit = {}, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = Ui.gut).height(52.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, null, Modifier.size(22.dp), tint = if (on) LocalAccent.current else Ui.ink2)
        Line(label, Ui.t3, Modifier.weight(1f).padding(start = 16.dp))
        end()
    }
}

/** `leave`, given to the content, lets the sheet slide away before `onClose` takes it off the screen. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun Sheet(onClose: () -> Unit, tall: Boolean = false, content: @Composable (leave: () -> Unit) -> Unit) {
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    val closed by rememberUpdatedState(onClose)
    val leave: () -> Unit = remember { { scope.launch { state.hide(); closed() } } }
    ModalBottomSheet(
        onDismissRequest = onClose, sheetState = state, containerColor = Ui.float, contentColor = Ui.ink,
        scrimColor = Color(0x99000000), tonalElevation = 0.dp,
        dragHandle = { Box(Modifier.padding(top = 10.dp, bottom = 6.dp).size(36.dp, 4.dp).clip(Ui.pill).background(Ui.tone2)) },
    ) { Column(if (tall) Modifier.fillMaxWidth().height(620.dp) else Modifier.fillMaxWidth().padding(bottom = 14.dp)) { content(leave) } }
}

/** What to show when there is nothing, or when loading failed. */
@Composable
fun Note(text: String, action: String? = null, onAction: () -> Unit = {}) {
    Column(Modifier.fillMaxWidth().padding(horizontal = Ui.gut, vertical = 18.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text(text, style = Ui.t4)
        if (action != null) Btn(action, onClick = onAction)
    }
}

@Composable
fun Wait() {
    val breath = rememberInfiniteTransition(label = "wait").animateFloat(1f, .45f, infiniteRepeatable(tween(900), RepeatMode.Reverse), label = "wait")
    Column(Modifier.graphicsLayer { alpha = breath.value }.fillMaxWidth().padding(horizontal = Ui.gut, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        repeat(5) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(48.dp).clip(Ui.rs).background(Ui.tone))
                Column(Modifier.padding(start = 14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Box(Modifier.size(180.dp, 11.dp).clip(Ui.pill).background(Ui.tone)); Box(Modifier.size(110.dp, 9.dp).clip(Ui.pill).background(Ui.tone))
                }
            }
        }
    }
}
