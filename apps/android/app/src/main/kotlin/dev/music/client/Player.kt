package dev.music.client

import androidx.compose.material.icons.rounded.Forward30
import androidx.compose.material.icons.rounded.Replay10
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.Info
import androidx.compose.runtime.derivedStateOf
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.interaction.collectIsDraggedAsState
import androidx.compose.material3.ripple
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material.icons.rounded.Fullscreen
import androidx.compose.material.icons.rounded.FullscreenExit
import androidx.compose.material.icons.rounded.Videocam
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Shadow
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.PlaylistAdd
import androidx.compose.material.icons.automirrored.rounded.PlaylistPlay
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Album
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DragHandle
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.RepeatOne
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.SkipPrevious
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import uniffi.music_android.LyricLine
import uniffi.music_android.QueueItem
import uniffi.music_android.RepeatKind
import uniffi.music_android.Track
import kotlin.math.roundToInt

/** Where the song is, for things that have to move with it. Runs only while something on screen reads it. */
@Composable
fun playhead(everyMs: Long): Long {
    val vm = LocalVm.current
    val now by vm.playback.state.collectAsStateWithLifecycle()
    val told by vm.playback.progress.collectAsStateWithLifecycle()
    val q by vm.queue.collectAsStateWithLifecycle()
    var at by remember { mutableLongStateOf(vm.playback.positionMs) }
    LaunchedEffect(now.playing, told) {
        at = vm.playback.positionMs
        while (isActive && now.playing) { delay(everyMs); at = vm.playback.positionMs }
    }
    // Right after the app has started nothing is loaded yet: show where the restored song will go on.
    return if (at == 0L && !vm.playback.loaded) q?.positionMs?.toLong() ?: 0L else at
}

@Composable
private fun duration(track: Track?): Long {
    val p by LocalVm.current.playback.progress.collectAsStateWithLifecycle()
    return p.durationMs.takeIf { it > 0 } ?: (track?.durationS?.toLong() ?: 0L) * 1000
}

@Composable
private fun PlayButton(size: Int) {
    val vm = LocalVm.current
    val now by vm.playback.state.collectAsStateWithLifecycle()
    // Most songs start before a turning ring would say anything, so it waits a moment.
    var slow by remember { mutableStateOf(false) }
    LaunchedEffect(now.buffering) { if (now.buffering) delay(250); slow = now.buffering }
    val touch = remember { MutableInteractionSource() }
    Box(
        Modifier.size(size.dp).press(touch, .92f).clip(CircleShape).background(Color.White).clickable(touch, ripple(), onClickLabel = if (now.playing) "Pause" else "Play", role = Role.Button) { vm.toggle() },
        contentAlignment = Alignment.Center,
    ) {
        AnimatedContent(if (slow && now.buffering) Face.Wait else if (now.playing) Face.Pause else Face.Play, transitionSpec = { ContentTransform(fadeIn(Motion.fast()) + scaleIn(Motion.normal(), .6f), fadeOut(Motion.fast()) + scaleOut(Motion.fast(), .6f), sizeTransform = null) }, contentAlignment = Alignment.Center, label = "play") { f ->
            if (f == Face.Wait) CircularProgressIndicator(Modifier.size((size * .44f).dp), color = Ui.onWhite, strokeWidth = 2.5.dp)
            else Icon(if (f == Face.Pause) Icons.Rounded.Pause else Icons.Rounded.PlayArrow, if (f == Face.Pause) "Pause" else "Play", Modifier.size((size * .54f).dp), tint = Ui.onWhite)
        }
    }
}

private enum class Face { Play, Pause, Wait }

/** Name and artist. Another song's come in from the side it was fetched from. */
@Composable
private fun Names(track: Track, back: Boolean, modifier: Modifier = Modifier, content: @Composable (Track) -> Unit) = AnimatedContent(
    track, modifier, contentKey = { it.id }, label = "names",
    transitionSpec = { ContentTransform(fadeIn(Motion.normal()) + slideInHorizontally(Motion.normal()) { (if (back) -it else it) / 8 }, fadeOut(tween(90)), sizeTransform = null) },
) { t -> Column(Modifier.fillMaxWidth()) { content(t) } }

/** The bar under every page: the song, and what is needed most. A tap opens Theater; a swipe sideways changes the song. */
@Composable
fun ControlBar() {
    val vm = LocalVm.current
    val q by vm.queue.collectAsStateWithLifecycle()
    val track = q?.current() ?: return
    val book = nowBook(track)
    val at = if (book != null) place(book) else playhead(500); val len = if (book != null) book.book.durationMs.toLong() else duration(track)
    val accent = LocalAccent.current
    // The name follows the finger and springs back; far enough, the song changes.
    val drag = rememberPull()
    var back by remember { mutableStateOf(false) }
    LaunchedEffect(track.id) { back = false }
    Column(Modifier.fillMaxWidth().padding(top = 4.dp)) {
        Canvas(Modifier.fillMaxWidth().padding(horizontal = Ui.gut).height(3.dp)) {
            drawRoundRect(Color(0x3DFFFFFF), cornerRadius = CornerRadius(size.height))
            if (len > 0) drawRoundRect(accent, size = Size(size.width * (at.toFloat() / len).coerceIn(0f, 1f), size.height), cornerRadius = CornerRadius(size.height))
        }
        Row(
            Modifier.fillMaxWidth().clickable(remember { MutableInteractionSource() }, null, onClickLabel = "Open player") { vm.theater.value = true }
                .pointerInput(Unit) {
                    detectHorizontalDragGestures(
                        onDragEnd = {
                            if (drag.at < -90f) vm.playback.next() else if (drag.at > 90f) { back = true; vm.playback.previous() }
                            drag.loose()
                        },
                        onDragCancel = { drag.loose() },
                    ) { _, d -> drag.by(d) }
                }.padding(start = Ui.gut, end = 8.dp).height(66.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Crossfade(track.coverUrl, animationSpec = Motion.normal(), label = "cover") { Cover(it, 46.dp, px = 144) }
            Names(track, back, Modifier.weight(1f).offset { IntOffset((drag.at * .3f).roundToInt(), 0) }.padding(horizontal = 13.dp)) { Line(it.albumTitle?.takeIf { _ -> isBook(it.id) } ?: it.title, Ui.t3); Line(book?.chapterAt(at)?.title?.ifEmpty { null } ?: it.artistName, Ui.t4) }
            if (!isBook(track.id)) LikeButton(track)
            Box(Modifier.padding(horizontal = 4.dp)) { PlayButton(42) }
            if (isBook(track.id)) Ib(Icons.Rounded.Forward30, "30 seconds on", tint = Ui.ink) { vm.playback.next() }
            else Ib(Icons.Rounded.SkipNext, "Next", tint = Ui.ink) { vm.playback.next() }
        }
    }
}

/** The book that `track` belongs to, once its chapters are known. */
@Composable
private fun nowBook(track: Track): uniffi.music_android.BookPage? {
    val b by LocalVm.current.nowBook.collectAsStateWithLifecycle()
    return b?.takeIf { it.book.id == bookOf(track.id)?.first }
}

@Composable
private fun Seek(at: Long, len: Long, onSeek: (Long) -> Unit) {
    var held by remember { mutableStateOf<Float?>(null) }
    var down by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val wait = remember { arrayOf<Job?>(null) }
    // The knob stays where it was let go until the player has followed; it used to jump back for a moment.
    fun letGo() { down = false; wait[0]?.cancel(); wait[0] = scope.launch { delay(350); held = null } }
    val knob by animateDpAsState(if (down) 9.dp else 6.5.dp, Motion.fast(), label = "knob")
    val part = held ?: if (len > 0) (at.toFloat() / len).coerceIn(0f, 1f) else 0f
    val accent = LocalAccent.current
    val seek by rememberUpdatedState(onSeek)
    Column {
        Canvas(
            Modifier.fillMaxWidth().height(34.dp)
                .semantics {
                    contentDescription = "Position"; progressBarRangeInfo = ProgressBarRangeInfo(part, 0f..1f)
                    setProgress { if (len > 0) seek((it * len).toLong()); len > 0 }
                }
                .pointerInput(len) { if (len > 0) detectTapGestures { held = (it.x / size.width).coerceIn(0f, 1f); seek((it.x / size.width * len).toLong().coerceIn(0, len)); letGo() } }
                .pointerInput(len) {
                    if (len > 0) detectHorizontalDragGestures(
                        onDragStart = { wait[0]?.cancel(); down = true; held = (it.x / size.width).coerceIn(0f, 1f) },
                        onDragEnd = { held?.let { h -> seek((h * len).toLong()) }; letGo() }, onDragCancel = { down = false; held = null },
                    ) { c, _ -> c.consume(); held = (c.position.x / size.width).coerceIn(0f, 1f) }
                },
        ) {
            val h = 4.dp.toPx(); val y = (size.height - h) / 2; val x = size.width * part
            drawRoundRect(Color(0x3DFFFFFF), Offset(0f, y), Size(size.width, h), CornerRadius(h))
            drawRoundRect(accent, Offset(0f, y), Size(x, h), CornerRadius(h))
            drawCircle(Color.White, knob.toPx(), Offset(x.coerceIn(6.dp.toPx(), size.width - 6.dp.toPx()), size.height / 2))
        }
        Row { Line(ViewTransforms.formatTime(((held ?: -1f).takeIf { it >= 0 }?.times(len)?.toLong()) ?: at), Ui.t5); Spacer(Modifier.weight(1f)); Line(if (len > 0) ViewTransforms.formatTime(len) else "", Ui.t5) }
    }
}

/** The full player. Song: artwork and lyrics together. Video: the picture and lyrics, or the whole screen when the phone lies sideways. */
@Composable
fun Theater(art: Art, open: Boolean) {
    val vm = LocalVm.current
    val q by vm.queue.collectAsStateWithLifecycle()
    val track = q?.current()
    var queueOpen by remember { mutableStateOf(false) }
    var options by remember { mutableStateOf(false) }
    // Always opens on the song.
    var video by remember { mutableStateOf(false) }
    var turned by remember { mutableStateOf(false) }
    var glow by remember { mutableStateOf<ImageBitmap?>(null) }
    var sleeping by remember { mutableStateOf(false) }
    val book = track?.let { nowBook(it) }
    val reads = isBook(track?.id)
    val parked by vm.parked.collectAsStateWithLifecycle()
    val lastBook by vm.lastBook.collectAsStateWithLifecycle()
    LaunchedEffect(reads) { if (reads) video = false }
    val shown by vm.video.collectAsStateWithLifecycle()
    val lyrics by vm.lyrics.collectAsStateWithLifecycle()
    LaunchedEffect(track?.id) { track?.takeIf { !isBook(it.id) }?.let { vm.loadLyrics(it) } }
    LaunchedEffect(track?.id, video) { if (track != null && video && !reads) vm.startVideo(track) else if (!video) vm.stopVideo() }
    DisposableEffect(Unit) { onDispose { vm.stopVideo() } }
    val state = lyrics?.takeIf { it.first == track?.id }?.second
    val words = (state as? Load.Ready)?.value?.lines.orEmpty()
    val wide = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    val full = wide && video && shown is VideoState.On
    // Pulled down it follows the finger. Let go early it springs back; far or fast enough it goes on down from there.
    val pull = rememberPull()
    val far = with(LocalDensity.current) { 84.dp.toPx() }
    LaunchedEffect(open) { if (open && pull.at > 0f) pull.loose() }
    val now by vm.playback.state.collectAsStateWithLifecycle()
    // Over a full-screen picture the controls leave after a moment.
    var controls by remember { mutableStateOf(true) }
    LaunchedEffect(full, controls, now.playing, options, queueOpen) { if (full && controls && now.playing && !options && !queueOpen) { delay(3000); controls = false } }
    LaunchedEffect(full) { controls = true }
    FullScreen(turn = turned && video, bare = full && !controls)
    BackHandler(turned) { turned = false }

    Box(Modifier.fillMaxSize().offset { IntOffset(0, pull.at.roundToInt()) }.clickable(remember { MutableInteractionSource() }, null) {}) {
        Backdrop(art, veil = false, glow = glow.takeIf { video })
        if (track == null) { Column(Modifier.systemBarsPadding()) { Ib(Icons.Rounded.KeyboardArrowDown, "Close player") { vm.theater.value = false }; Note("Nothing is playing.") }; return@Box }
        val close: Modifier = Modifier.draggable(
            rememberDraggableState { d -> pull.by(d, 0f) }, Orientation.Vertical,
            onDragStopped = { v -> if (pull.at > far && v > -far * 4 || pull.at > 0f && v > far * 20) vm.theater.value = false else pull.loose() },
        )
        val stage: @Composable (Modifier) -> Unit = { m -> VideoStage(track, full, m, onTap = { if (full) controls = !controls else vm.toggle() }, onDouble = { turned = !turned }) { glow = it } }
        val head: @Composable () -> Unit = {
            Row(Modifier.fillMaxWidth().then(close).height(52.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.offset(x = (-10).dp)) { Ib(Icons.Rounded.KeyboardArrowDown, "Close player", glyph = 30.dp, tint = Ui.ink) { if (turned) turned = false else vm.theater.value = false } }
                Box(Modifier.weight(1f), contentAlignment = Alignment.Center) { 
                    if (reads && parked == null) Line("Audiobook", Ui.t3)
                    else Tabs(listOfNotNull(0 to "Song", 1 to "Video", (2 to "Book").takeIf { reads || lastBook != null }), if (reads) 2 else if (video) 1 else 0) {
                        if (it == 2) { if (!reads) { video = false; turned = false; vm.toBook() } }
                        else { if (reads) vm.toMusic(); video = it == 1; if (it == 0) turned = false }
                    }
                }
                Box(Modifier.offset(x = 10.dp)) { if (reads) Ib(Icons.Rounded.Info, "About this book") { bookOf(track.id)?.let { vm.theater.value = false; vm.push(Dest.BookDetail(it.first), 4) } } else Ib(Icons.Rounded.MoreVert, "More") { vm.openMenu(track) } }
            }
        }
        val deck: @Composable () -> Unit = {
            Deck(track, wide, video && shown is VideoState.On, onFull = { turned = !turned }, onOptions = { options = true }, onQueue = { if (reads) sleeping = true else queueOpen = true })
        }
        if (full) {
            stage(Modifier.fillMaxSize())
            val lift by animateDpAsState(if (controls) 172.dp else 26.dp, Motion.normal(), label = "caption")
            if (words.isNotEmpty()) Caption(words, Modifier.align(Alignment.BottomCenter).offset { IntOffset(0, -lift.roundToPx()) })
            AnimatedVisibility(controls, enter = fadeIn(Motion.normal()), exit = fadeOut(Motion.normal())) {
                Column(Modifier.fillMaxSize().background(Brush.verticalGradient(0f to Color(0x99000000), .24f to Color.Transparent, .5f to Color.Transparent, 1f to Color(0xE0000000))).systemBarsPadding().padding(horizontal = 24.dp)) {
                    head(); Spacer(Modifier.weight(1f)); deck()
                }
            }
        } else Column(Modifier.fillMaxSize().systemBarsPadding().padding(horizontal = 24.dp)) {
            head()
            val room = if (reads) book?.chapters.isNullOrEmpty() else words.isEmpty() && state !is Load.Loading // without lyrics the picture takes the space
            if (wide) Row(Modifier.weight(1f).appear(video), Arrangement.spacedBy(30.dp)) {
                BoxWithConstraints(Modifier.weight(1f).then(close), contentAlignment = Alignment.Center) { if (video) stage(Modifier.fillMaxSize()) else Artwork(track, minOf(maxWidth, maxHeight)) }
                Box(Modifier.weight(1.15f)) { if (book != null) Chapters(book) else if (!reads) Words(words, state, .9f) }
            } else BoxWithConstraints(Modifier.weight(1f).appear(video)) {
                val side = if (room) minOf(maxWidth, maxHeight) else minOf(maxWidth, maxHeight * .54f)
                Column(Modifier.fillMaxSize(), if (room) Arrangement.Center else Arrangement.Top, Alignment.CenterHorizontally) {
                    if (video) stage(if (shown is VideoState.On) Modifier.fillMaxWidth().heightIn(max = side) else Modifier.fillMaxWidth().height(side)) else Box(close) { Artwork(track, side) }
                    if (!room) { Spacer(Modifier.height(14.dp)); Box(Modifier.weight(1f)) { if (book != null) Chapters(book) else Words(words, state, .8f) } }
                }
            }
            deck()
        }
    }
    if (queueOpen) QueueSheet { queueOpen = false }
    if (sleeping && book != null) SleepSheet(book) { sleeping = false }
    if (options) OptionsSheet(track?.takeIf { video && shown is VideoState.On }) { options = false }
}

/** Name, position and transport, the same in every view. */
@Composable
private fun Deck(track: Track, wide: Boolean, picture: Boolean, onFull: () -> Unit, onOptions: () -> Unit, onQueue: () -> Unit) {
    val vm = LocalVm.current
    val book = nowBook(track)
    val reads = isBook(track.id)
    // In a book the bar is the chapter: a whole book is too long to aim at.
    val inBook = if (book != null) place(book, 200) else 0L
    val chapter = book?.chapterAt(inBook)
    Row(Modifier.padding(top = if (wide) 2.dp else 14.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            if (book != null) { Line(book.book.title, Ui.t2); Line(chapter?.title?.ifEmpty { null } ?: book.book.author, Ui.t3.copy(fontWeight = Ui.t4.fontWeight), color = Ui.ink2) }
            else Names(track, back = false) { t ->
                Line(t.title, Ui.t2)
                Line(t.artistName, Ui.t3.copy(fontWeight = Ui.t4.fontWeight), t.artistId?.let { a -> Modifier.clickable(remember { MutableInteractionSource() }, null) { vm.theater.value = false; vm.push(Dest.ArtistDetail(a)) } } ?: Modifier, color = Ui.ink2)
            }
        }
        if (picture) Ib(if (wide) Icons.Rounded.FullscreenExit else Icons.Rounded.Fullscreen, if (wide) "Leave full screen" else "Full screen", onClick = onFull)
        if (!reads) LikeButton(track)
    }
    if (book != null) {
        val from = chapter?.startMs?.toLong() ?: 0L; val to = chapter?.endMs?.toLong() ?: book.book.durationMs.toLong()
        Seek((inBook - from).coerceAtLeast(0), to - from) { vm.goInBook(book.book.id, from + it) }
        if (!wide) Line("${span((book.book.durationMs.toLong() - inBook).coerceAtLeast(0))} left in the book", Ui.t5, Modifier.fillMaxWidth(), align = TextAlign.Center)
    } else { val at = playhead(200); val len = duration(track); Seek(at, len) { vm.playback.seekTo(it) } }
    Row(Modifier.fillMaxWidth().padding(top = if (wide) 0.dp else 6.dp, bottom = if (wide) 4.dp else 16.dp), Arrangement.SpaceBetween, Alignment.CenterVertically) {
        Ib(if (reads) Icons.Rounded.Speed else Icons.Rounded.Tune, if (reads) "Speed" else "Shuffle, repeat and speed", onClick = onOptions)
        Ib(if (reads) Icons.Rounded.Replay10 else Icons.Rounded.SkipPrevious, if (reads) "10 seconds back" else "Previous", size = 54.dp, glyph = 36.dp, tint = Ui.ink) { vm.playback.previous() }
        PlayButton(if (wide) 56 else 68)
        Ib(if (reads) Icons.Rounded.Forward30 else Icons.Rounded.SkipNext, if (reads) "30 seconds on" else "Next", size = 54.dp, glyph = 36.dp, tint = Ui.ink) { vm.playback.next() }
        val timer by vm.sleep.collectAsStateWithLifecycle()
        Ib(if (reads) Icons.Rounded.Bedtime else Icons.AutoMirrored.Rounded.QueueMusic, if (reads) "Sleep timer" else "Queue", on = reads && timer != null, onClick = onQueue)
    }
}

private fun lineAt(lines: List<LyricLine>, songMs: Long?): Int = if (songMs == null || lines.firstOrNull()?.ms == null) -1 else lines.indexOfLast { (it.ms ?: 0u).toLong() <= songMs + 150 }

/** The line being sung, over a full-screen picture. */
@Composable
private fun Caption(lines: List<LyricLine>, modifier: Modifier) {
    val text = lines.getOrNull(lineAt(lines, LocalVm.current.songMs(playhead(100))))?.text.orEmpty()
    Crossfade(text, modifier.padding(horizontal = 60.dp), Motion.normal(), label = "caption") { if (it.isNotBlank()) Text(it, style = Ui.t1.copy(fontSize = Ui.t1.fontSize * .86f, shadow = Shadow(Color(0xCC000000), Offset(0f, 2f), 18f)), textAlign = TextAlign.Center) }
}

@Composable
private fun Artwork(track: Track, side: androidx.compose.ui.unit.Dp) =
    Crossfade(track.coverUrl, Modifier.shadow(26.dp, Ui.r, clip = false), Motion.slow(), label = "artwork") { Cover(it, side, shape = Ui.r, px = 960, under = 144) }

/** Lyrics that follow the song; a tap goes to that line. Untimed ones only scroll by hand. */
@Composable
private fun Words(lines: List<LyricLine>, state: Load<*>?, scale: Float) {
    val vm = LocalVm.current
    if (lines.isEmpty()) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Line(if (state is Load.Loading) "Looking for lyrics…" else "No lyrics for this song", Ui.t4) }
        return
    }
    val timed = lines.first().ms != null
    val active = if (timed) lineAt(lines, vm.songMs(playhead(100))) else -1
    val list = rememberLazyListState()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val half = with(LocalDensity.current) { (maxHeight * .34f).roundToPx() }
        // Opening the player lands on the line being sung; after that the lines glide.
        var placed by remember(lines) { mutableStateOf(false) }
        // After a scroll by hand the lines wait a little before they follow the song again, as on Windows.
        val dragged by list.interactionSource.collectIsDraggedAsState()
        var free by remember { mutableStateOf(false) }
        LaunchedEffect(dragged) { if (dragged) free = true else if (free) { delay(4000); free = false } }
        LaunchedEffect(lines, active, half, free) {
            if (active < 0 || free) return@LaunchedEffect
            val at = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == active }
            if (!placed) { list.scrollToItem(active, -half); placed = true }
            else if (at != null) list.animateScrollBy((at.offset - half).toFloat(), tween(520, easing = Motion.ease))
            else list.animateScrollToItem(active, -half)
        }
        LazyColumn(
            Modifier.fillMaxSize().graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }.drawWithContent {
                drawContent()
                drawRect(Brush.verticalGradient(0f to Color.Transparent, .14f to Color.Black, .84f to Color.Black, 1f to Color.Transparent), blendMode = BlendMode.DstIn)
            },
            list, contentPadding = PaddingValues(top = 16.dp, bottom = maxHeight * .6f),
        ) {
            itemsIndexed(lines) { i, l ->
                val on = i == active || !timed
                val ink by animateColorAsState(if (on) Ui.ink else Color(0x80FFFFFF), Motion.slow(), label = "line")
                val grow = animateFloatAsState(if (on) 1f else .96f, Motion.slow(), label = "line size")
                Text(
                    l.text.ifBlank { "♪" }, style = Ui.t1.copy(fontSize = Ui.t1.fontSize * scale, lineHeight = Ui.t1.lineHeight * scale * 1.06f), color = ink,
                    modifier = Modifier.fillMaxWidth().graphicsLayer { scaleX = grow.value; scaleY = grow.value; transformOrigin = TransformOrigin(0f, .5f) }.then(l.ms?.let { ms -> Modifier.clickable(remember { MutableInteractionSource() }, null) { free = false; vm.seekSong(ms.toLong()) } } ?: Modifier).padding(vertical = 7.dp),
                )
            }
        }
    }
}

// ---- queue --------------------------------------------------------------------------------------------

@Composable
fun QueueSheet(onClose: () -> Unit) {
    val vm = LocalVm.current
    val q by vm.queue.collectAsStateWithLifecycle()
    val now by vm.playback.state.collectAsStateWithLifecycle()
    val items = q?.items.orEmpty()
    val cur = items.indexOfFirst { it.entryId == q?.currentEntry }
    // A dropped song stands in its new place at once; the queue itself follows a moment later.
    var placed by remember { mutableStateOf<List<QueueItem>?>(null) }
    LaunchedEffect(q) { placed = null }
    LaunchedEffect(placed) { if (placed != null) { delay(1500); placed = null } }
    val next = placed ?: items.drop(cur + 1)
    val cut = next.indexOfFirst { it.similar }
    val row = with(LocalDensity.current) { ROW.dp.toPx() }
    var held by remember { mutableStateOf<ULong?>(null) }
    var moved by remember { mutableFloatStateOf(0f) }
    /** The song just let go, sliding the rest of the way. */
    var landed by remember { mutableStateOf<ULong?>(null) }
    var rest by remember { mutableFloatStateOf(0f) }
    val scope = rememberCoroutineScope()
    val buzz = LocalHapticFeedback.current
    val from = next.indexOfFirst { it.entryId == held }
    LaunchedEffect(from) { if (from < 0) held = null }
    // Read as one number, so the list is only composed again when the song has moved by a whole row.
    val to by remember(from, next) { derivedStateOf { if (from < 0) -1 else (from + (moved / row).roundToInt()).coerceIn(0, next.lastIndex) } }
    val still = held != null || landed != null || placed != null
    val drop by rememberUpdatedState { keep: Boolean ->
        val id = held
        if (id != null && from >= 0) {
            val end = if (keep) to else from
            if (end != from) { placed = next.toMutableList().apply { add(end, removeAt(from)) }; vm.moveInQueue(id, cur + 1 + end) }
            rest = moved - (end - from) * row; landed = id; held = null
            scope.launch { animate(rest, 0f, animationSpec = Motion.loose()) { v, _ -> if (landed == id) rest = v }; if (landed == id) landed = null }
        }
    }
    Sheet(onClose, tall = true) {
        Row(Modifier.padding(start = Ui.gut, end = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Line("Up next", Ui.t2, Modifier.weight(1f))
            if (next.isNotEmpty()) Btn("Clear") { vm.clearUpcoming() }
        }
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp)) {
            items.getOrNull(cur)?.let { c ->
                item(key = "now") {
                    Row(Modifier.fillMaxWidth().padding(horizontal = Ui.gut).height(ROW.dp), verticalAlignment = Alignment.CenterVertically) {
                        Cover(c.track.coverUrl, 46.dp, px = 144)
                        Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(c.track.title, Ui.t3, color = LocalAccent.current); Line(c.track.artistName, Ui.t4) }
                        Eq(now.playing)
                    }
                }
            }
            if (next.isEmpty()) item { Note("Nothing is queued after this song.") }
            next.forEachIndexed { i, e ->
                if (i == cut) item(key = "similar") { Line("Similar songs", Ui.t3, Modifier.animateItem(placementSpec = if (still) null else Motion.normal()).padding(start = Ui.gut, top = 18.dp, bottom = 6.dp)) }
                item(key = e.entryId.toLong()) {
                    val mine = held == e.entryId
                    // The others make room for the song that is held.
                    val aside by animateFloatAsState(if (from < 0 || mine) 0f else if (i in from + 1..to) -row else if (i in to until from) row else 0f, Motion.normal(), label = "aside")
                    QueueRow(
                        e, mine || landed == e.entryId, { if (mine) moved else if (landed == e.entryId) rest else if (held != null) aside else 0f },
                        Modifier.animateItem(Motion.normal(), if (still) null else Motion.normal(), Motion.fast()),
                        Modifier.pointerInput(e.entryId) {
                            detectDragGesturesAfterLongPress(
                                onDragStart = { held = e.entryId; landed = null; moved = 0f; buzz.performHapticFeedback(HapticFeedbackType.LongPress) }, onDragCancel = { drop(false) }, onDragEnd = { drop(true) },
                            ) { c, d -> c.consume(); moved += d.y }
                        },
                    )
                }
            }
        }
    }
}
private const val ROW = 60

@Composable
private fun QueueRow(e: QueueItem, held: Boolean, dy: () -> Float, place: Modifier, handle: Modifier) {
    val lift by animateFloatAsState(if (held) 1f else 0f, Motion.fast(), label = "lift")
    val vm = LocalVm.current
    Row(
        place.zIndex(if (held) 1f else 0f).graphicsLayer { translationY = dy() }.background(Color(0xFF2B262F).copy(alpha = lift))
            .fillMaxWidth().clickable { vm.playEntry(e.entryId) }.padding(start = Ui.gut, end = 6.dp).height(ROW.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Cover(e.track.coverUrl, 46.dp, px = 144)
        Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(e.track.title, Ui.t3); Line(e.track.artistName, Ui.t4) }
        Ib(Icons.Rounded.Close, "Remove ${e.track.title}", size = 40.dp, glyph = 18.dp) { vm.removeFromQueue(e.entryId) }
        Box(handle.size(40.dp), contentAlignment = Alignment.Center) { Icon(Icons.Rounded.DragHandle, "Hold to move ${e.track.title}", Modifier.size(20.dp), tint = Ui.ink3) }
    }
}

@Composable
private fun OptionsSheet(video: Track?, onClose: () -> Unit) {
    val vm = LocalVm.current
    val q by vm.queue.collectAsStateWithLifecycle()
    var speed by remember { mutableFloatStateOf(vm.playback.speed) }
    Sheet(onClose) { leave ->
        if (video != null) MenuRow("Choose another video", Icons.Rounded.Videocam) { leave(); vm.chooseAgain(video) }
        val reads = isBook(q?.current()?.id)
        if (!reads) MenuRow("Shuffle", Icons.Rounded.Shuffle, on = q?.shuffle == true, end = { Toggle(q?.shuffle == true) { vm.setShuffle(it) } }) { vm.setShuffle(q?.shuffle != true) }
        val rep = q?.repeat ?: RepeatKind.OFF
        if (!reads) MenuRow("Repeat", if (rep == RepeatKind.ONE) Icons.Rounded.RepeatOne else Icons.Rounded.Repeat, on = rep != RepeatKind.OFF, end = {
            Seg(listOf(RepeatKind.OFF to "Off", RepeatKind.ALL to "All", RepeatKind.ONE to "One"), rep) { vm.setRepeat(it) }
        }) { vm.setRepeat(if (rep == RepeatKind.OFF) RepeatKind.ALL else RepeatKind.OFF) }
        Line("Speed", Ui.t3, Modifier.padding(start = Ui.gut, top = 12.dp, bottom = 8.dp))
        Box(Modifier.padding(horizontal = Ui.gut)) { Seg(listOfNotNull(.75f to "0.75x", 1f to "1x", (1.1f to "1.1x").takeIf { reads }, 1.25f to "1.25x", 1.5f to "1.5x", (1.75f to "1.75x").takeIf { reads }, 2f to "2x"), speed) { speed = it; vm.setSpeed(it) } }
        Spacer(Modifier.height(14.dp))
    }
}

@Composable
private fun SleepSheet(book: uniffi.music_android.BookPage, onClose: () -> Unit) {
    val vm = LocalVm.current
    val now by vm.sleep.collectAsStateWithLifecycle()
    val at = place(book)
    Sheet(onClose) { leave ->
        Line("Stop playing", Ui.t2, Modifier.padding(horizontal = Ui.gut, vertical = 6.dp))
        val left = (now as? Sleep.At)?.let { (it.elapsed - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0) / 60_000 + 1 }
        if (now != null) MenuRow(if (left != null) "Off (stops in $left min)" else "Off (stops at the end of the chapter)", Icons.Rounded.Close, on = true) { vm.sleep.value = null; leave() }
        for (m in listOf(10, 20, 30, 45, 60)) MenuRow("In $m minutes", Icons.Rounded.Bedtime) { vm.sleep.value = Sleep.At(android.os.SystemClock.elapsedRealtime() + m * 60_000L); leave() }
        book.chapterAt(at)?.let { c -> MenuRow("At the end of this chapter", Icons.Rounded.Bedtime) { vm.sleep.value = Sleep.Place(book.book.id, c.endMs.toLong()); leave() } }
    }
}

// ---- the menu of one song -----------------------------------------------------------------------------

fun share(ctx: Context, link: LinkEntity) {
    val url = Links.publicLink(link) ?: return
    ctx.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url), null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
}

@Composable
fun TrackMenu() {
    val vm = LocalVm.current
    val menu by vm.menu.collectAsStateWithLifecycle()
    val (t, extra) = menu ?: return
    val ctx = LocalContext.current
    val liked by vm.likedIds.collectAsStateWithLifecycle()
    val own = isLocal(t.id)
    val playlists by (if (own) vm.localLists else vm.playlists).collectAsStateWithLifecycle()
    var choosing by remember(t) { mutableStateOf(false) }
    var naming by remember(t) { mutableStateOf(false) }
    fun close() { vm.menu.value = null }
    if (naming) return NameSheet("New playlist", "", { close() }) { if (own) vm.createLocalList(it, t) else vm.createPlaylist(it, t) }
    Sheet({ close() }, tall = choosing) { leave ->
        Row(Modifier.padding(horizontal = Ui.gut, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Cover(t.coverUrl, 52.dp, px = 144)
            Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(t.title, Ui.t3); Line(t.artistName, Ui.t4) }
        }
        if (choosing) {
            LazyColumn(Modifier.fillMaxSize()) {
                item { MenuRow("New playlist", Icons.Rounded.Add) { naming = true } }
                itemsIndexed(playlists.filter { it.owned }) { _, p -> MenuRow(p.title, Icons.AutoMirrored.Rounded.PlaylistAdd) { vm.addToPlaylist(p.id, t); leave() } }
            }
            return@Sheet
        }
        fun act(f: () -> Unit) = { leave(); f() }
        extra.forEach { MenuRow(it.label, it.icon, onClick = act(it.run)) }
        MenuRow("Play next", Icons.AutoMirrored.Rounded.PlaylistPlay, onClick = act { vm.playNext(t) })
        MenuRow("Add to queue", Icons.AutoMirrored.Rounded.QueueMusic, onClick = act { vm.addToQueue(t) })
        MenuRow("Add to playlist", Icons.AutoMirrored.Rounded.PlaylistAdd) { choosing = true }
        val on = t.id in liked
        MenuRow(if (on) "Unlike" else "Like", if (on) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder, on = on, onClick = act { vm.toggleLike(t) })
        t.artistId?.let { a -> MenuRow("Go to artist", Icons.Rounded.Person, onClick = act { vm.theater.value = false; vm.push(Dest.ArtistDetail(a)) }) }
        t.albumId?.let { a -> MenuRow("Go to album", Icons.Rounded.Album, onClick = act { vm.theater.value = false; vm.push(Dest.AlbumDetail(a)) }) }
        if (!own) MenuRow("Share", Icons.Rounded.Share, onClick = act { share(ctx, LinkEntity.Track(t.id)) })
    }
}
