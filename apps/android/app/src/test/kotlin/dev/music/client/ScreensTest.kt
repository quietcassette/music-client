package dev.music.client

import android.app.Dialog
import android.content.ComponentName
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Binder
import android.os.Looper
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import uniffi.music_android.AuthStatus
import uniffi.music_android.CredentialCipher
import uniffi.music_android.HistoryItem
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Playlist
import java.io.File
import java.util.concurrent.TimeUnit

class PlainCipher : CredentialCipher {
    override fun encrypt(plain: ByteArray) = plain
    override fun decrypt(sealed: ByteArray) = sealed
}

val loaded = java.util.concurrent.atomic.AtomicInteger()
val failed = java.util.concurrent.atomic.AtomicInteger()

class PcApp : AccountApp() {
    override fun newImageLoader(context: coil3.PlatformContext) = super.newImageLoader(context).newBuilder().eventListener(object : coil3.EventListener() {
        override fun onSuccess(request: coil3.request.ImageRequest, result: coil3.request.SuccessResult) { loaded.incrementAndGet() }
        override fun onError(request: coil3.request.ImageRequest, result: coil3.request.ErrorResult) { if (failed.incrementAndGet() < 4) println("cover Error: ${result.throwable}") }
    }).build()
}

/**
 * Draws the real app on a PC, with the real core and guest data from YouTube Music, and saves pictures. Not a check by itself: run it
 * with `MUSIC_SHOTS=<folder>` and look at them. Needs the network, so it is skipped otherwise.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], application = PcApp::class, qualifiers = "w411dp-h891dp-420dpi")
class ScreensTest {
    private val out = System.getenv("MUSIC_SHOTS")?.let(::File)
    private lateinit var act: ComponentActivity
    private lateinit var vm: MainViewModel

    private fun wait(ms: Long, until: () -> Boolean = { false }) {
        val end = System.currentTimeMillis() + ms
        while (System.currentTimeMillis() < end && !until()) { Thread.sleep(16); shadowOf(Looper.getMainLooper()).idleFor(16, TimeUnit.MILLISECONDS) }
    }

    private fun picture(v: View, name: String) {
        val b = Bitmap.createBitmap(v.width, v.height, Bitmap.Config.ARGB_8888)
        v.draw(Canvas(b))
        File(out, "$name.png").outputStream().use { b.compress(Bitmap.CompressFormat.PNG, 90, it) }
        println("picture $name ${v.width}x${v.height}")
    }
    private fun paint() {
        val v = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView ?: act.window.decorView
        v.draw(Canvas(Bitmap.createBitmap(v.width, v.height, Bitmap.Config.ARGB_8888)))
    }
    private fun shot(name: String, settle: Long = 1500) {
        wait(settle)
        println("cover requests done: ${loaded.get()}, failed: ${failed.get()}")
        // A phone paints all the time; here somebody has to, and covers and scrolling wait for it.
        repeat(4) { paint(); wait(700) }
        val d: Dialog? = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }
        picture(d?.window?.decorView ?: act.window.decorView, name)
    }

    /** A drag from `y0` to `y1`, or a tap when they are the same place. */
    private fun swipe(v: View, y0: Float, y1: Float, x: Float = 540f, tapY: Float? = null) {
        val t = android.os.SystemClock.uptimeMillis()
        fun send(a: Int, y: Float, dt: Long) = android.view.MotionEvent.obtain(t, t + dt, a, x, y, 0).let { v.dispatchTouchEvent(it); it.recycle() }
        val from = tapY ?: y0; val to = tapY ?: y1
        send(0, from, 0)
        if (tapY == null) for (i in 1..12) { send(2, from + (to - from) * i / 12, i * 16L); wait(16) }
        send(1, to, 220); wait(500)
    }

    private fun tap(x: Float, y: Float) = swipe(act.window.decorView, 0f, 0f, x, y)

    @Test fun pictures() {
        assumeTrue(out != null)
        out!!.mkdirs()
        val c = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        act = c.get()
        // There is no player here; the pictures show a paused one.
        shadowOf(act.application).setComponentNameAndServiceForBindService(ComponentName(act, PlaybackService::class.java), Binder())
        vm = MainViewModel(act.application)
        act.setContent { App(vm) }
        wait(15000) { vm.queue.value != null && vm.home.value != null && vm.moods.value.isNotEmpty() }
        println("home ${vm.home.value?.shelves?.size} moods ${vm.moods.value.size} message ${vm.message.value}")

        // Home of a real account (`MUSIC_TEST_DATA`), as it is right after signing in on a new phone.
        if (System.getenv("MUSIC_TEST_DATA") != null) {
            wait(30000) { vm.home.value?.mixes.orEmpty().isNotEmpty() && vm.playlists.value.isNotEmpty() }
            println("cover mixes ${vm.home.value?.mixes?.map { it.title }} message ${vm.message.value}")
            fun down(n: Int) = repeat(n) { swipe(act.window.decorView, 1700f, 500f) }
            shot("01-home"); for (i in 2..4) { down(2); shot("0$i-home") }
            vm.home.value!!.mixes[1].let { vm.push(Dest.PlaylistDetail(it.id, it.title, it.coverUrl)) }; wait(3000) { vm.playlistView.value?.second is Load.Ready }; shot("05-mix")
            return
        }

        // A library and a history for the pictures; everything else is what the app fetched itself.
        val core = (act.application as MusicApp).core
        var songs = emptyList<uniffi.music_android.Track>(); var found: uniffi.music_android.SearchResults? = null
        val t = Thread {
            found = core.search("styx lonely")
            songs = listOf("genesis duchess", "tame impala let it happen", "daft punk one more time", "phil collins").flatMap { core.search(it)!!.tracks.take(5) } + found!!.tracks.take(5)
            core.playTracks(listOf(found!!.tracks[0]), 0u, PlaybackCtx.Standalone); core.fillSimilar(); core.addToQueue(songs[1])
            songs.take(6).forEach { core.recordPlay(it) }
        }.apply { start() }
        wait(40000) { !t.isAlive }
        (act.application as MusicApp).refreshQueueBg()
        vm.auth.value = AuthStatus.AUTHENTICATED
        vm.recent.value = songs.map { HistoryItem(it, "Today") }
        vm.liked.value = songs; vm.albums.value = found!!.albums
        vm.playlists.value = found!!.playlists.take(5).map { Playlist(it.id, it.title, it.thumbnailUrl, it.trackCount, true) }
        if (System.getenv("MUSIC_TEST_DATA") == null) { vm.home.value = null; vm.loadHome(true) }; wait(20000) { vm.home.value?.mixes.orEmpty().isNotEmpty() }
        println("cover mixes ${vm.home.value?.mixes?.map { it.title }} queue ${vm.queue.value?.items?.size}")
        vm.playback.show(NowPlaying(title = "x", playing = false, connected = true), Progress(84_000, 321_000))
        val l = found!!.tracks[0]
        vm.playback.show(NowPlaying(title = "x", playing = false, connected = true), Progress(84_000, (l.durationS?.toLong() ?: 230) * 1000))
        val want = System.getenv("MUSIC_ONLY")?.toRegex()
        fun page(name: String, settle: Long = 600, go: () -> Unit) { if (want == null || want.containsMatchIn(name)) { go(); shot(name, settle) } }
        page("01-home") {}
        page("02-home-more") { act.window.decorView.let { v -> repeat(3) { swipe(v, 1700f, 500f) } } }
        page("03-results") { vm.selectTab(1); vm.onQuery("styx lonely"); wait(6000) { !vm.search.value.remoteLoading } }
        page("04-album") { vm.selectTab(2); vm.push(Dest.AlbumDetail(found!!.albums[0].id)); wait(6000) { vm.albumView.value?.second is Load.Ready } }
        page("05-artist") { vm.push(Dest.ArtistDetail(songs[0].artistId!!)); wait(6000) { vm.artistView.value?.second is Load.Ready } }
        page("06-library") { vm.selectTab(2); vm.selectTab(2) }
        page("07-theater", 1200) {
            vm.theater.value = true; wait(12000) { vm.lyrics.value?.second is Load.Ready }
            val w = (vm.lyrics.value?.second as? Load.Ready)?.value
            println("lyrics ${w?.source} ${w?.lines?.size} lines, first ${w?.lines?.take(3)?.map { it.ms }}, line at 1:24 is ${w?.lines?.indexOfLast { (it.ms ?: 0u) <= 84_150u }}")
        }
        page("09-video-pick") {
            vm.theater.value = true; wait(800); vm.loadLyrics(l); tap(600f, 70f); wait(9000) { vm.videoPick.value is VideoPick.Choose || vm.video.value != VideoState.Off }
            println("cover pick ${vm.videoPick.value.javaClass.simpleName} ${(vm.videoPick.value as? VideoPick.Choose)?.list?.size} ${vm.video.value}")
        }
        page("10-video") { vm.video.value = VideoState.On(vm.queue.value!!.currentEntry!!, "x", 1920, 1080, listOf(uniffi.music_android.Moment(0, 0))) }
        val files = System.getenv("MUSIC_FILES")
        if (files != null) {
            shadowOf(act.application).grantPermissions(AUDIO_PERMISSION)
            vm.theater.value = false; vm.setFolders(listOf(files)); wait(8000) { vm.localTracks.value.isNotEmpty() }
            println("cover local ${vm.localStatus.value}")
            fun tabTap(i: Int) = tap(listOf(100f, 290f, 480f, 660f, 870f)[i], 235f)
            page("11-local") { vm.selectTab(3) }
            page("12-local-artists") { tabTap(1) }
            page("13-local-folders") { tabTap(3); tap(500f, 380f) }
            page("14-local-lists") { vm.createLocalList("Road trip", vm.localTracks.value[3]); tabTap(4) }
            page("15-local-album") { vm.push(Dest.AlbumDetail(vm.localAlbums.value.first { it.title == "Equinox" }.id)); wait(3000) { vm.albumView.value?.second is Load.Ready } }
            page("16-local-search") { vm.selectTab(1); vm.onQuery("styx"); wait(6000) { !vm.search.value.remoteLoading } }
        }
        page("08-queue") { vm.theater.value = false; wait(600); vm.theater.value = true; wait(600); swipe(act.window.decorView, 0f, 0f, 1010f, 2190f) }
        c.pause().stop().destroy()
    }

    /** Pictures 48 ms apart, side by side, of what follows `go`: a still picture says nothing about movement. */
    private fun strip(name: String, frames: Int = 8, each: Long = 48, go: () -> Unit) {
        fun view() = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView ?: act.window.decorView
        val w = 206; val h = 446
        val all = Bitmap.createBitmap((w + 4) * frames, h, Bitmap.Config.ARGB_8888); val c = Canvas(all)
        go()
        for (i in 0 until frames) {
            val v = view(); c.save(); c.translate(i * (w + 4f), 0f); c.scale(w / v.width.toFloat(), h / v.height.toFloat()); v.draw(c); c.restore()
            // Movement only goes on when somebody paints.
            repeat((each / 16).toInt()) { shadowOf(Looper.getMainLooper()).idleFor(16, TimeUnit.MILLISECONDS); paint() }
        }
        File(out, "$name.png").outputStream().use { all.compress(Bitmap.CompressFormat.PNG, 90, it) }
        println("picture $name")
        wait(900)
    }

    /** How pages, the player and the queue move. Run with `MUSIC_SHOTS=<folder>`. */
    @Test fun motion() {
        assumeTrue(out != null)
        out!!.mkdirs()
        // Otherwise Robolectric draws all frames of an animation at once, moving its clock along with them.
        org.robolectric.shadows.ShadowChoreographer.setPaused(true)
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
        val c = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        act = c.get()
        shadowOf(act.application).setComponentNameAndServiceForBindService(ComponentName(act, PlaybackService::class.java), Binder())
        vm = MainViewModel(act.application)
        act.setContent { App(vm) }
        wait(15000) { vm.queue.value != null }
        val core = (act.application as MusicApp).core
        var found: uniffi.music_android.SearchResults? = null
        val t = Thread { found = core.search("styx lonely"); core.playTracks(found!!.tracks.take(8), 0u, PlaybackCtx.Standalone) }.apply { start() }
        wait(40000) { !t.isAlive }
        (act.application as MusicApp).refreshQueueBg()
        wait(15000) { vm.queue.value?.items.orEmpty().isNotEmpty() && vm.home.value != null }
        vm.playback.show(NowPlaying(title = "x", playing = false, connected = true), Progress(84_000, 230_000))
        val album = found!!.albums[0].id; val v = act.window.decorView
        fun send(a: Int, y: Float, dt: Long, on: View = v, x: Float = 540f) = android.view.MotionEvent.obtain(1000, 1000 + dt, a, x, y, 0).let { on.dispatchTouchEvent(it); it.recycle() }
        repeat(3) { paint(); wait(500) }
        vm.push(Dest.AlbumDetail(album)); wait(6000) { vm.albumView.value?.second is Load.Ready }; repeat(2) { paint(); wait(400) }; vm.pop(); wait(600)
        strip("m1-push") { vm.push(Dest.AlbumDetail(album)) }
        strip("m2-pop") { vm.pop() }
        strip("m3-tab") { vm.selectTab(1) }
        vm.selectTab(0); wait(500)
        strip("m4-open") { vm.theater.value = true }
        wait(9000) { vm.lyrics.value?.second is Load.Ready }; repeat(3) { paint(); wait(400) }
        // Pulled down and let go, first too little, then far enough.
        fun pull(px: Float) { send(0, 500f, 0); for (i in 1..12) { send(2, 500f + px * i / 12, i * 60L); wait(16) }; wait(200); send(2, 500f + px, 1500); send(1, 500f + px, 1600) }
        strip("m5-back") { pull(150f) }; check(vm.theater.value) { "a short pull closed the player" }
        strip("m6-close") { pull(700f) }; check(!vm.theater.value) { "a long pull did not close the player" }
        vm.theater.value = true; wait(900)
        strip("m7-video") { tap(600f, 70f) }
        tap(470f, 70f)
        strip("m8-next") { core.next(); (act.application as MusicApp).refreshQueueBg(); wait(60) }
        swipe(v, 0f, 0f, 1010f, 2190f); wait(1200)
        val sheet = ShadowDialog.getLatestDialog()?.takeIf { it.isShowing }?.window?.decorView
        if (sheet != null) {
            repeat(3) { paint(); wait(300) }
            val before = vm.queue.value!!.items.map { it.entryId }
            // Row of 60 dp = 158 px; the handle is at the right edge.
            send(0, 1368f, 0, sheet, 1010f); repeat(50) { wait(16); paint() }
            for (i in 1..12) { send(2, 1368f + 330f * i / 12, 800 + i * 16L, sheet, 1010f); wait(16); paint() }
            strip("m9-held", 3) {}
            strip("m10-drop") { send(1, 1698f, 2200, sheet, 1010f) }
            println("play order changed: ${before != vm.queue.value!!.items.map { it.entryId }}")
        } else println("cover no queue sheet")
        c.pause().stop().destroy()
    }

    /** The Audiobooks screens. Run with `MUSIC_SHOTS=<folder>` and `MUSIC_BOOKS=<address of the stand-in server>`. */
    @Test fun books() {
        val at = System.getenv("MUSIC_BOOKS"); assumeTrue(out != null && at != null)
        out!!.mkdirs()
        val c = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        act = c.get()
        shadowOf(act.application).setComponentNameAndServiceForBindService(ComponentName(act, PlaybackService::class.java), Binder())
        vm = MainViewModel(act.application)
        act.setContent { App(vm) }
        wait(15000) { vm.queue.value != null }
        vm.channels.value = listOf(uniffi.music_android.AccountChannel("", "First Channel", "@first", null, true), uniffi.music_android.AccountChannel("1", "Second Channel", "@second", null, false))
        vm.askChannel.value = true; shot("b0-channel", 700); vm.askChannel.value = false; vm.push(Dest.Settings); shot("b0-settings", 600); vm.pop(); wait(900)
        (act.application as MusicApp).updates.state.value = Update.Available(Release("9.9.9", 19_000_000, listOf("Something is new.", "Something else was fixed."), "", ""))
        vm.push(Dest.Settings); shot("b0-update", 600); vm.pop(); (act.application as MusicApp).updates.state.value = Update.Idle
        vm.selectTab(4); shot("b1-signin", 500)
        var done = false; vm.signInBooks(at!!, "sam", "test-only") { done = it == null }; wait(8000) { done && vm.books.value.size >= 2 }
        val a = vm.books.value.first { it.title.startsWith("The Long") }.id
        val core = (act.application as MusicApp).core
        fun bg(f: () -> Unit) { val t = Thread(f).apply { start() }; wait(8000) { !t.isAlive } }
        bg { core.bookPlay(a, 52_000u); core.reportProgress(core.queueView().currentEntry!!, core.currentGeneration(), 52_000u, null); core.bookDownload(vm.books.value.first { it.id != a }.id) }
        vm.refreshBooks(true); wait(1500); shot("b2-list", 500)
        if (vm.books.value.size > 2) { vm.bookList.value = BookView().to(BookBy.Series); shot("b2-allseries", 600); vm.bookList.value = BookView().to(BookBy.Author); shot("b2-authors", 600); vm.booksOf(BookBy.Series, "Roads"); shot("b2-series", 600); vm.bookList.value = BookView(words = "zoe"); shot("b2-words", 600); vm.bookList.value = BookView() }
        vm.push(Dest.BookDetail(a)); wait(3000) { vm.bookView.value?.second is Load.Ready }; shot("b3-book", 400)
        (act.application as MusicApp).refreshQueueBg(); wait(4000) { vm.nowBook.value != null }
        vm.playback.show(NowPlaying(title = "x", playing = false, connected = true), Progress(52_000, 90_000))
        shot("b4-bar", 300); vm.theater.value = true; shot("b5-player", 900)
        vm.theater.value = false; vm.selectTab(4)
        val song = arrayOfNulls<uniffi.music_android.Track>(1)
        bg { song[0] = core.search("styx lonely")!!.tracks[0]; core.playSingle(song[0]!!); core.bookPlay(a, 52_000u) }
        (act.application as MusicApp).refreshQueueBg(); wait(1500); vm.theater.value = true; shot("b6-tabs", 900)
        vm.theater.value = false; bg { core.backToMusic() }; (act.application as MusicApp).refreshQueueBg(); vm.selectTab(0); wait(9000) { vm.home.value != null }; shot("b7-home", 900)
        vm.selectTab(1); vm.onQuery("long road"); wait(6000) { !vm.search.value.remoteLoading }; shot("b8-search", 700)
        c.pause().stop().destroy()
    }
}
