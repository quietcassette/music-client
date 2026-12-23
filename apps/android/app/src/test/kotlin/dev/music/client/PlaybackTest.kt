@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.os.Looper
import androidx.media3.common.Player
import androidx.media3.common.util.Clock
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.exoplayer.RenderersFactory
import androidx.media3.test.utils.FakeAudioRenderer
import androidx.media3.test.utils.FakeVideoRenderer
import com.sun.jna.platform.win32.Crypt32Util
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import uniffi.music_android.CredentialCipher
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Track
import java.io.File
import java.util.concurrent.TimeUnit

/** The Windows app's own (`secure.rs`); not a secret. */
private val SALT = "music-app/credentials/v1".toByteArray()

/** They take the data at the right time and make neither sound nor picture. */
private val SILENT = RenderersFactory { h, video, audio, _, _ -> Clock.DEFAULT.createHandler(h.looper, null).let { arrayOf(FakeAudioRenderer(it, audio), FakeVideoRenderer(it, video)) } }

/** Opens a copy of the Windows app's sign-in, in memory only. */
open class AccountApp : MusicApp() {
    override fun renderers() = SILENT
    override fun cipher(): CredentialCipher = object : CredentialCipher {
        override fun encrypt(plain: ByteArray): ByteArray = Crypt32Util.cryptProtectData(plain, SALT, 1, "", null)
        override fun decrypt(sealed: ByteArray): ByteArray = Crypt32Util.cryptUnprotectData(sealed, SALT, 1, null)
    }
    override fun onCreate() {
        super.onCreate()
        System.getenv("MUSIC_TEST_DATA")?.let { from ->
            val to = File(noBackupFilesDir, "music").apply { mkdirs() }
            File(from, "credentials.bin").copyTo(File(to, "credentials.bin"), overwrite = true)
        }
    }
}

/**
 * The real player and the real core with real streams, on a PC: only the decoders are stand-ins. Live, needs an account
 * (`MUSIC_TEST_DATA` = a folder with a copy of `credentials.bin`), so it is skipped otherwise.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = AccountApp::class)
class PlaybackTest {
    private val silent = SILENT

    private fun wait(ms: Long, until: () -> Boolean): Long {
        val t = System.currentTimeMillis()
        while (System.currentTimeMillis() - t < ms && !until()) { Thread.sleep(5); shadowOf(Looper.getMainLooper()).idleFor(5, TimeUnit.MILLISECONDS) }
        return System.currentTimeMillis() - t
    }
    private fun <T> bg(f: () -> T): T {
        var r: Result<T>? = null
        Thread { r = runCatching(f) }.start()
        wait(30_000) { r != null }
        return r!!.getOrThrow()
    }

    @Test fun aSongItsNextAndItsVideo() {
        assumeTrue(System.getenv("MUSIC_TEST_DATA") != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val core = bg { app.core }
        println("play account ${bg { core.validateSession() }}")
        val player = ExoPlayer.Builder(app, silent)
            .setMediaSourceFactory(DefaultMediaSourceFactory(androidx.media3.datasource.DataSource.Factory { app.streams().createDataSource() })).build()
        val c = PlaybackCoordinator(app, app, player, CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)) {}
        val runs = { player.playbackState == Player.STATE_READY && player.isPlaying && player.currentPosition > 50 }
        fun now(): Track = bg { core.queueView() }.current()!!
        fun report(what: String, ms: Long) = println("play $what: ${ms}ms, ${player.playbackState} at ${player.currentPosition} of ${player.duration}, ${c.current?.client} itag ${c.current?.itag}, error ${player.playerError?.errorCodeName} ${app.errors.value}")

        val song = bg { core.search("tame impala lost in yesterday") }!!.tracks[0]
        bg { core.prepare(core.search("styx babe")!!.tracks[0].id) } // what the app does when it opens
        c.startEntry(bg { core.playSingle(song) }!!)
        report("first song", wait(20_000, runs)); assertTrue(runs())

        wait(12_000) { bg { core.queueView() }.items.size > 5 }
        val q = bg { core.queueView() }
        println("play queue ${q.items.size}, similar ${q.items.count { it.similar }}, next ${q.items[1].track.title}")
        assertTrue(q.items.size > 5)
        val key = bg { core.prepare(q.items[1].track.id) }!!.cacheKey
        wait(8_000) { app.mediaCache.getCachedBytes(key, 0, 384 * 1024) >= 384 * 1024 }
        println("play next song kept: ${app.mediaCache.getCachedBytes(key, 0, 384 * 1024)} bytes")

        // Its linked video, from the same moment, and back.
        player.seekTo(60_000); wait(6_000) { player.isPlaying && player.currentPosition > 60_100 }
        val t = now(); val o = bg { core.videoOptions(t) }
        player.setVideoSurface(android.view.Surface(android.graphics.SurfaceTexture(0)))
        c.openVideo(o.linked!!)
        report("video", wait(25_000) { app.video.value is VideoState.On && runs() }); println("play ${app.video.value}, picture ${player.videoSize.width}x${player.videoSize.height}, tracks ${player.currentTracks.groups.size}")
        assertTrue(app.video.value is VideoState.On && runs())
        assertEquals("sound and picture", 2, player.currentTracks.groups.size)
        assertTrue("goes on where the song was: ${player.currentPosition}", player.currentPosition in 58_000..100_000)
        // Several jumps, which is when servers go silent.
        for (to in listOf(120_000L, 30_000L, 200_000L)) { player.seekTo(to); report("video jump to $to", wait(12_000) { player.isPlaying && player.currentPosition > to + 40 && player.currentPosition < to + 5_000 }); assertTrue(player.isPlaying) }
        player.seekTo(80_000); wait(8_000, runs)
        c.closeVideo()
        report("song again", wait(15_000) { app.video.value == VideoState.Off && player.currentTracks.groups.size == 1 && runs() }); assertTrue(player.currentPosition in 58_000..110_000)

        val first = player.currentMediaItem!!.mediaId
        c.next()
        report("next", wait(10_000) { player.currentMediaItem?.mediaId != first && runs() }); assertTrue(runs() && player.currentMediaItem?.mediaId != first)

        // To the very end of a song: the following one starts by itself.
        val second = player.currentMediaItem!!.mediaId
        wait(4_000) { false }
        player.seekTo(player.duration - 6_000)
        report("end of a song", wait(25_000) { player.currentMediaItem?.mediaId != second && runs() }); assertTrue(player.currentMediaItem?.mediaId != second)
        c.release(); player.release()
    }

    /** Another channel of the account has another library, and its songs play. Needs an account with two channels. */
    @Test fun anotherChannelHasItsOwnLibrary() {
        assumeTrue(System.getenv("MUSIC_TEST_DATA") != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val core = bg { app.core }
        bg { core.validateSession() }
        val all = bg { core.channels() }
        assumeTrue(all.size > 1)
        println("play channels ${all.size}, asked before: ${core.channelAsked()}")
        val before = bg { core.playlists(true) }.map { it.id }.toSet()
        bg { core.chooseChannel(all.first { !it.chosen }.id) }
        assertTrue(core.channelAsked() && bg { core.channels() }.count { it.chosen } == 1)
        val lists = bg { core.playlists(true) }
        assertTrue("the same playlists as before", lists.isNotEmpty() && lists.none { it.id in before && it.owned })
        val sizes = lists.filter { it.owned }.map { l -> bg { core.playlistEntries(l.id, true) } }
        println("play channel playlists ${sizes.map { it.size }}, likes ${bg { core.likedTracks(true) }.size}")
        // YouTube sends lists a hundred at a time; one that ends there was cut.
        assertTrue("a playlist was cut", sizes.none { it.size == 100 })
        val player = ExoPlayer.Builder(app, silent).setMediaSourceFactory(DefaultMediaSourceFactory(androidx.media3.datasource.DataSource.Factory { app.streams().createDataSource() })).build()
        val c = PlaybackCoordinator(app, app, player, CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)) {}
        c.startEntry(bg { core.playSingle(sizes.maxBy { it.size }.first().track) }!!)
        val ms = wait(20_000) { player.isPlaying && player.currentPosition > 50 }
        println("play channel song: ${ms}ms, error ${player.playerError?.errorCodeName}")
        assertTrue(player.isPlaying)
        c.release(); player.release()
    }

    /** How long a tap on a song nobody prepared takes, step by step. Needs an account. */
    @Test fun howLongATapTakes() {
        assumeTrue(System.getenv("MUSIC_TEST_DATA") != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val core = bg { app.core }
        bg { core.validateSession() }
        val player = ExoPlayer.Builder(app, silent)
            .setLoadControl(androidx.media3.exoplayer.DefaultLoadControl.Builder().setBufferDurationsMs(15_000, 50_000, 400, 1_500).build())
            .setMediaSourceFactory(DefaultMediaSourceFactory(androidx.media3.datasource.DataSource.Factory { app.streams().createDataSource() })).build()
        val c = PlaybackCoordinator(app, app, player, CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)) {}
        val songs = listOf("styx babe", "tv girl lovers rock", "tame impala borderline", "queen bohemian rhapsody", "daft punk one more time", "radiohead creep", "abba dancing queen", "toto africa", "a-ha take on me", "gorillaz feel good inc", "coldplay yellow", "nirvana lithium")
            .mapNotNull { q -> bg { core.search(q) }?.tracks?.firstOrNull() }
        println("play script loaded in ${kotlin.system.measureTimeMillis { bg { core.warmUp() } }} ms") // done when the app comes to the screen
        // The last four have been in view before, so their links are there.
        val seen = songs.takeLast(4)
        seen.forEach { s -> bg { app.prepare(s.id, head = false) } }
        val all = songs.mapIndexed { i, s ->
            val entry = bg { core.playSingle(s) }!!
            val t = System.currentTimeMillis()
            c.startEntry(entry)
            wait(20_000) { c.current?.entryId == entry }
            val link = System.currentTimeMillis() - t
            wait(20_000) { player.currentMediaItem?.mediaId == entry.toString() && player.playbackState == Player.STATE_READY }
            val ready = System.currentTimeMillis() - t
            println("play tap $i${if (s in seen) " (seen)" else ""}: link $link ms, sound ${ready - link} ms, together $ready ms")
            wait(2_500) { false }
            ready
        }
        fun sum(what: String, l: List<Long>) = println("play taps $what: median ${l.sorted()[l.size / 2]} ms, worst ${l.max()} ms")
        sum("unseen", all.dropLast(4)); sum("seen", all.takeLast(4))
        c.release(); player.release()
    }

    /** Own files in every common format, no account and no network needed: `MUSIC_FILES` is a folder with some. */
    @Test fun ownFilesPlayInEveryFormat() {
        val from = System.getenv("MUSIC_FILES"); assumeTrue(from != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val core = bg { app.core }
        bg { core.localSetFolders(listOf(from!!)) }
        val player = ExoPlayer.Builder(app, silent).setMediaSourceFactory(DefaultMediaSourceFactory(androidx.media3.datasource.DataSource.Factory { app.streams().createDataSource() })).build()
        val c = PlaybackCoordinator(app, app, player, CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)) {}
        for (a in bg { core.localAlbums() }) {
            val t = bg { core.album(a.id) }.tracks
            c.startEntry(bg { core.playTracks(t, 0u, PlaybackCtx.Album(a.id)) }!!)
            val ms = wait(6_000) { c.current?.trackId == t[0].id && player.isPlaying && player.currentPosition > 30 }
            val f = c.current?.url?.substringAfterLast('.')
            println("play own $f ${a.artistName} / ${a.title}: ${ms}ms, ${player.duration} ms long, error ${player.playerError?.errorCodeName}")
            assertTrue("$f", player.isPlaying && c.current?.trackId == t[0].id)
        }
        // On to the next by itself, past a damaged file, and to similar own songs at the end.
        val eq = bg { core.localAlbums() }.first { it.title == "Equinox" }; val t = bg { core.album(eq.id) }.tracks
        c.startEntry(bg { core.playTracks(t.takeLast(2), 0u, PlaybackCtx.Album(eq.id)) }!!)
        wait(6_000) { c.current?.trackId == t[t.size - 2].id && player.isPlaying }; wait(2_500) { false }
        println("play own queue: ${bg { core.queueView() }.items.map { it.track.title + if (it.similar) "*" else "" }.take(5)}")
        player.seekTo(player.duration - 1_500)
        val first = c.current!!.trackId
        val began = System.currentTimeMillis()
        player.addListener(object : Player.Listener {
            fun say(w: String) = println("play own +${System.currentTimeMillis() - began} $w, item ${player.currentMediaItem?.mediaId} of ${player.mediaItemCount}, core ${c.current?.entryId}")
            override fun onPlayerError(e: androidx.media3.common.PlaybackException) = say("error ${e.errorCodeName}")
            override fun onPlaybackStateChanged(state: Int) = say("state $state")
            override fun onMediaItemTransition(m: androidx.media3.common.MediaItem?, reason: Int) = say("transition $reason")
        })
        wait(12_000) { player.isPlaying && c.current != null && c.current!!.trackId != first && player.currentPosition > 500 }
        val now = bg { core.queueView() }.current()!!
        println("play own after a damaged file: ${now.title}, notification picture ${player.mediaMetadata.artworkData?.size} bytes")
        assertTrue(player.isPlaying && now.title != "broken" && isLocal(now.id))
        c.release(); player.release()
    }

    /** A second of quiet sound per `seconds`, 8 kHz, one channel. */
    private fun wav(f: File, seconds: Int) {
        val n = 8000 * seconds
        val b = java.nio.ByteBuffer.allocate(44 + n).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        b.put("RIFF".toByteArray()).putInt(36 + n).put("WAVEfmt ".toByteArray()).putInt(16).putShort(1).putShort(1).putInt(8000).putInt(8000).putShort(1).putShort(8).put("data".toByteArray()).putInt(n)
        while (b.hasRemaining()) b.put((128 + b.position() % 3).toByte())
        f.parentFile!!.mkdirs(); f.writeBytes(b.array())
    }

    /** From the button to the player, through everything in between: view model, media controller, service, coordinator, core. */
    /** Books through the real service, from a stand-in for Audiobookshelf (`MUSIC_BOOKS` = its address, `scripts/fake-audiobookshelf.py`). */
    @Test fun aBookIsReadOnTwoDevices() {
        val at = System.getenv("MUSIC_BOOKS"); assumeTrue(at != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val core = bg { app.core }
        fun ask(path: String, body: String? = null) = bg {
            val c = java.net.URL("http://$at/_test$path").openConnection() as java.net.HttpURLConnection
            if (body != null) { c.doOutput = true; c.requestMethod = "POST"; c.outputStream.use { it.write(body.toByteArray()) } }
            org.json.JSONObject(c.inputStream.reader().readText())
        }
        fun there(id: String) = ask("").getJSONObject("progress").optJSONArray(id)?.getDouble(0)
        val service = org.robolectric.Robolectric.buildService(PlaybackService::class.java).create()
        val name = android.content.ComponentName(app, PlaybackService::class.java)
        shadowOf(app).setComponentNameAndServiceForBindService(name, service.get().onBind(android.content.Intent(androidx.media3.session.MediaLibraryService.SERVICE_INTERFACE).setComponent(name)))
        val vm = MainViewModel(app)
        wait(8_000) { vm.playback.state.value.connected }
        val on = { vm.playback.state.value.playing }
        val file = { bookOf(vm.queue.value?.current()?.id)?.second }
        val pos = { vm.playback.positionMs }
        fun step(what: String, limit: Long = 6_000, go: () -> Unit, until: () -> Boolean) {
            var ok = false; go(); val ms = wait(limit) { until().also { ok = it } }
            println("play book $what: ${ms}ms, file ${file()} at ${pos()}, playing ${on()}, message ${app.errors.value}")
            assertTrue("$what after $ms ms: file ${file()} at ${pos()}, ${app.errors.value}", ok)
        }
        var said: String? = "-"
        step("wrong password", go = { vm.signInBooks(at!!, "sam", "nope") { said = it } }) { said == "Wrong name or password." }
        step("sign in", go = { vm.signInBooks(at!!, "sam", "test-only") { said = it } }) { said == null && vm.books.value.size == 2 }
        val a = vm.books.value.first { it.title.startsWith("The Long") }.id; val b = vm.books.value.first { it.id != a }.id
        step("play", go = { vm.playBook(a, 0) }) { on() && file() == 0 && pos() > 1500 }
        step("chapters", go = {}) { vm.nowBook.value?.chapters?.size == 4 }
        step("30 seconds on", go = { vm.playback.next() }) { on() && pos() in 30_000..36_000 }
        step("over the end of a file", go = { vm.goInBook(a, 80_000); wait(600) { false }; vm.playback.next() }) { on() && file() == 1 && pos() in 19_000..26_000 }
        step("back over it", go = { vm.goInBook(a, 93_000); wait(600) { false }; vm.playback.previous() }) { on() && file() == 0 && pos() in 82_000..89_000 }
        step("speed", go = { vm.setSpeed(1.5f) }) { vm.playback.speed == 1.5f }
        step("into the next file by itself", 12_000, go = {}) { on() && file() == 1 && pos() > 300 }
        assertEquals("the speed stays in the next file", 1.5f, vm.playback.speed)
        step("a chapter", go = { vm.goInBook(a, 40_000) }) { on() && file() == 0 && pos() in 40_000..46_000 }
        step("pause is sent", go = { vm.toggle() }) { !on() && there(a)?.let { it in 39.0..48.0 } == true }
        ask("/set", """{"id":"$a","at":125}""")
        wait(20_500) { false }
        step("the other device's place", go = { vm.toggle() }) { on() && file() == 1 && pos() in 34_000..44_000 }
        ask("/expire")
        step("the key is renewed", go = { vm.goInBook(a, 10_000) }) { on() && file() == 0 && pos() in 10_000..17_000 }
        vm.sleep.value = Sleep.At(android.os.SystemClock.elapsedRealtime() + 1_000)
        step("the sleep timer", go = {}) { !on() && vm.sleep.value == null }
        bg { core.bookDownload(b) }
        ask("/down")
        step("without the server", go = { vm.playBook(b, 30_000) }) { on() && pos() in 30_500..37_000 }
        assertEquals("file", android.net.Uri.parse(bg { (core.startEntry(vm.queue.value!!.currentEntry!!, false) as uniffi.music_android.StartResult.Source).source.url }).scheme)
        step("paused without it", go = { vm.toggle() }) { !on() }
        assertTrue("nothing came through", there(b) == null)
        ask("/up")
        step("sent later", go = { vm.refreshBooks(true) }) { there(b)?.let { it > 30 } == true }
        val files = File(app.noBackupFilesDir, "music/books/files")
        assertTrue(files.isDirectory)
        step("signed out", go = { vm.signOutBooks() }) { vm.booksStatus.value?.link == uniffi.music_android.BooksLink.NONE && vm.books.value.isEmpty() && vm.queue.value!!.items.isEmpty() }
        assertTrue("downloads are gone", !files.exists() && !File(app.noBackupFilesDir, "music/books.bin").exists())
        assertTrue("no plays in the music history", bg { core.historyCached(10u) }.isEmpty())
        service.destroy()
    }

    /** Music and a book share the player without losing their places. Same server as above, own files as music. */
    @Test fun musicWaitsForABook() {
        val at = System.getenv("MUSIC_BOOKS"); assumeTrue(at != null)
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val music = File(app.cacheDir, "own/Band/Record")
        for (i in 1..3) wav(File(music, "0$i - Song $i.wav"), 40)
        val core = bg { app.core }
        bg { core.setSetting("queue.similar", "0"); core.localSetFolders(listOf(music.parentFile!!.parent!!)) }
        val songs = bg { core.localTracks() }.sortedBy { it.title }
        val service = org.robolectric.Robolectric.buildService(PlaybackService::class.java).create()
        val name = android.content.ComponentName(app, PlaybackService::class.java)
        shadowOf(app).setComponentNameAndServiceForBindService(name, service.get().onBind(android.content.Intent(androidx.media3.session.MediaLibraryService.SERVICE_INTERFACE).setComponent(name)))
        val vm = MainViewModel(app)
        wait(8_000) { vm.playback.state.value.connected }
        val on = { vm.playback.state.value.playing }
        val id = { vm.queue.value?.current()?.id }
        val pos = { vm.playback.positionMs }
        fun step(what: String, go: () -> Unit, until: () -> Boolean) {
            var ok = false; go(); val ms = wait(6_000) { until().also { ok = it } }
            println("play book side $what: ${ms}ms, ${id()?.takeLast(8)} at ${pos()}, playing ${on()}, waiting ${vm.parked.value?.title}, message ${app.errors.value}")
            assertTrue("$what after $ms ms: ${id()} at ${pos()}, ${app.errors.value}", ok)
        }
        var said: String? = "-"
        step("asks first", { vm.signInBooks("https://$at", "sam", "test-only") { said = it } }) { said == MainViewModel.PLAIN }
        step("then connects", { vm.signInBooks("https://$at", "sam", "test-only", open = true) { said = it } }) { said == null && vm.books.value.size == 2 }
        val a = vm.books.value.first { it.title.startsWith("The Long") }.id
        step("music", { vm.play(songs, 1, PlaybackCtx.Collection("local")) }) { on() && id() == songs[1].id && pos() > 300 }
        step("its place", { vm.playback.seekTo(15_000) }) { on() && pos() in 16_200..20_000 }
        step("the book", { vm.playBook(a, 50_000) }) { on() && isBook(id()) && pos() in 51_500..56_000 && vm.parked.value?.title == "Song 2" }
        step("a song is added meanwhile", { vm.addToQueue(songs[0]) }) { vm.queue.value!!.items.all { isBook(it.track.id) } }
        wait(1_200) { false }
        step("back to music", { vm.toMusic() }) { on() && id() == songs[1].id && pos() in 15_500..21_500 && vm.parked.value == null && vm.queue.value!!.items.size == 4 }
        assertEquals("songs are not sped up", 1f, vm.playback.speed)
        step("back to the book", { vm.toBook() }) { on() && isBook(id()) && pos() in 51_000..58_000 }
        step("paused", { vm.toggle() }) { !on() }
        step("music stays paused", { vm.toMusic() }) { id() == songs[1].id && pos() > 15_000 && !on() }
        wait(700) { false }; assertTrue("it began to play", !on())
        step("new music", { vm.play(songs, 0, PlaybackCtx.Collection("local")) }) { on() && id() == songs[0].id && vm.parked.value == null }
        // Heard while the server is away: a job waits until it may be there again.
        val jobs = app.getSystemService(android.app.job.JobScheduler::class.java)
        fun ask(path: String) = bg { java.net.URL("http://$at/_test$path").openStream().close() }
        step("the book once more", { vm.playBook(a, 20_000) }) { on() && isBook(id()) && pos() > 21_500 }
        ask("/down"); wait(2_000) { false }
        step("paused without the server", { vm.toggle() }) { !on() }
        wait(9_000) { jobs.getPendingJob(7302) != null }
        assertTrue("nothing waits to be sent", bg { core.booksUnsent() } && jobs.getPendingJob(7302) != null)
        assertEquals("only in a home network", android.app.job.JobInfo.NETWORK_TYPE_UNMETERED, jobs.getPendingJob(7302)!!.networkType)
        ask("/up")
        val job = org.robolectric.Robolectric.buildService(PlacesJob::class.java).create().get()
        runCatching { job.onStartJob(org.robolectric.shadow.api.Shadow.newInstanceOf(android.app.job.JobParameters::class.java)) }
        step("the job sends it", {}) { !bg { core.booksUnsent() } }
        service.destroy()
    }

    @Test fun everyButtonReachesThePlayer() {
        val app = RuntimeEnvironment.getApplication() as AccountApp
        val music = File(app.cacheDir, "own/Band/Record")
        for (i in 1..4) wav(File(music, "0$i - Song $i.wav"), 40)
        val core = bg { app.core }
        bg { core.setSetting("queue.similar", "0"); core.localSetFolders(listOf(music.parentFile!!.parent!!)) }
        val songs = bg { core.localTracks() }.sortedBy { it.title }
        val service = org.robolectric.Robolectric.buildService(PlaybackService::class.java).create()
        val name = android.content.ComponentName(app, PlaybackService::class.java)
        shadowOf(app).setComponentNameAndServiceForBindService(name, service.get().onBind(android.content.Intent(androidx.media3.session.MediaLibraryService.SERVICE_INTERFACE).setComponent(name)))
        val vm = MainViewModel(app)
        wait(8_000) { vm.playback.state.value.connected }
        fun title() = vm.playback.state.value.title
        fun step(what: String, go: () -> Unit, until: () -> Boolean) {
            var ok = false; go(); val ms = wait(6_000) { until().also { ok = it } }
            println("play button $what: ${ms}ms, ${title()} playing ${vm.playback.state.value.playing}, message ${app.errors.value}")
            assertTrue("$what after $ms ms: ${title()}, ${app.errors.value}", ok)
        }
        val on = { vm.playback.state.value.playing }
        step("play", { vm.play(songs, 0, PlaybackCtx.Collection("local")) }) { on() && title() == "Song 1" }
        step("pause", { vm.toggle() }) { !on() }
        step("play again", { vm.toggle() }) { on() }
        step("next", { vm.playback.next() }) { on() && title() == "Song 2" }
        step("previous", { vm.playback.previous() }) { on() && title() == "Song 1" }
        step("seek", { vm.seekSong(20_000) }) { vm.playback.positionMs in 20_000..26_000 && on() }
        step("speed", { vm.playback.setSpeed(1.25f) }) { vm.playback.speed == 1.25f }
        step("from the queue", { vm.playEntry(vm.queue.value!!.items[2].entryId) }) { on() && title() == "Song 3" }
        step("play next", { vm.playNext(songs[0]) }) { vm.queue.value!!.items.let { l -> l.size == 5 && l[3].track.title == "Song 1" } }
        step("add to queue", { vm.addToQueue(songs[1]) }) { vm.queue.value!!.items.size == 6 }
        step("remove the playing one", { vm.removeFromQueue(vm.queue.value!!.currentEntry!!) }) { on() && title() == "Song 1" }
        step("shuffle", { vm.setShuffle(true) }) { vm.queue.value!!.shuffle }
        step("repeat", { vm.setRepeat(uniffi.music_android.RepeatKind.ALL) }) { vm.queue.value!!.repeat == uniffi.music_android.RepeatKind.ALL }
        step("clear what follows", { vm.clearUpcoming() }) { vm.queue.value!!.items.size == 1 }
        step("a single song", { vm.playSong(songs[3]) }) { on() && title() == "Song 4" }
        step("a folder", { vm.playBelow(bg { core.localFolder(null) }.let { it.folders.firstOrNull()?.path ?: it.path }) }) { on() && title() == "Song 1" && vm.queue.value!!.let { it.items.size == 4 && it.current()?.title == "Song 1" } }
        step("shuffle all", { vm.lookForFiles(); vm.playShuffled(songs, PlaybackCtx.Collection("local")) }) { on() && vm.queue.value!!.let { it.shuffle && it.current()?.title == title() } }
        // Two taps at once: the later one counts, always.
        for (n in 1..10) step("two taps, $n", { vm.play(songs, 1, PlaybackCtx.Collection("local")); vm.playSong(songs[n % 4]) }) { on() && title() == songs[n % 4].title && vm.queue.value!!.items.size == 1 }
        step("play and at once empty", { vm.play(songs, 0, PlaybackCtx.Collection("local")); vm.clearQueue(); wait(400) { false } }) { !on() && vm.queue.value!!.items.isEmpty() }
        step("play once more", { vm.play(songs, 0, PlaybackCtx.Collection("local")) }) { on() && title() == "Song 1" }
        step("empty the queue", { vm.clearQueue() }) { !on() && vm.queue.value!!.items.isEmpty() }
        service.destroy()
    }
}
