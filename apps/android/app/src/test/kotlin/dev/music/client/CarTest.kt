@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.content.ComponentName
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Bundle
import android.os.Looper
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.session.CommandButton
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaBrowser
import androidx.media3.session.MediaConstants
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionToken
import coil3.imageDecoderEnabled
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ServiceController
import org.robolectric.annotation.Config
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.RepeatKind
import uniffi.music_android.Track
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.TimeUnit

/** Android Auto without a car: whether it can find the app, what it is shown, and what happens when something in it is touched. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = AccountApp::class)
class CarTest {
    private val app get() = RuntimeEnvironment.getApplication() as AccountApp
    private val car = MediaSession.ControllerInfo.createTestOnlyControllerInfo("com.google.android.projection.gearhead", 1, 1, 0, 0, false, Bundle.EMPTY, true)
    private val stranger = MediaSession.ControllerInfo.createTestOnlyControllerInfo("com.example.other", 1, 2, 0, 0, false, Bundle.EMPTY, true)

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
    private fun <T> ask(f: ListenableFuture<T>): T { wait(15_000) { f.isDone }; return f.get(1, TimeUnit.SECONDS) }

    private fun wav(f: File, seconds: Int) {
        val n = 8000 * seconds
        val b = java.nio.ByteBuffer.allocate(44 + n).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        b.put("RIFF".toByteArray()).putInt(36 + n).put("WAVEfmt ".toByteArray()).putInt(16).putShort(1).putShort(1).putInt(8000).putInt(8000).putShort(1).putShort(8).put("data".toByteArray()).putInt(n)
        while (b.hasRemaining()) b.put((128 + b.position() % 3).toByte())
        f.parentFile!!.mkdirs(); f.writeBytes(b.array())
    }
    /** Four own songs with a cover; no account and no network. */
    private fun songs(): List<Track> {
        val music = File(app.cacheDir, "own/Band/Record")
        for (i in 1..4) wav(File(music, "0$i - Song $i.wav"), 40)
        File(music, "cover.jpg").outputStream().use { Bitmap.createBitmap(900, 900, Bitmap.Config.ARGB_8888).apply { eraseColor(0xFF336699.toInt()) }.compress(Bitmap.CompressFormat.JPEG, 90, it) }
        bg { app.core.setSetting("queue.similar", "0"); app.core.localSetFolders(listOf(music.parentFile!!.parent!!)) }
        return bg { app.core.localTracks() }.sortedBy { it.title }
    }
    /** A test that fails must not leave its service behind: the next one could not open a session. */
    private var running: ServiceController<PlaybackService>? = null
    @org.junit.After fun stopService() { running?.let { runCatching { it.destroy() } } }

    private fun service(): ServiceController<PlaybackService> {
        val s = Robolectric.buildService(PlaybackService::class.java).create()
        running = s
        val name = ComponentName(app, PlaybackService::class.java)
        shadowOf(app).setComponentNameAndServiceForBindService(name, s.get().onBind(Intent(MediaLibraryService.SERVICE_INTERFACE).setComponent(name)))
        return s
    }
    private fun browser() = ask(MediaBrowser.Builder(app, SessionToken(app, ComponentName(app, PlaybackService::class.java))).buildAsync())
    private fun PlaybackService.session() = onGetSession(car)
    private fun PlaybackService.library() = callback as MediaLibraryService.MediaLibrarySession.Callback

    @Test fun androidAutoFindsTheApp() {
        val info = app.packageManager.getApplicationInfo(app.packageName, android.content.pm.PackageManager.GET_META_DATA)
        val xml = app.resources.getXml(info.metaData.getInt("com.google.android.gms.car.application"))
        val uses = ArrayList<String>()
        while (xml.next() != org.xmlpull.v1.XmlPullParser.END_DOCUMENT) if (xml.eventType == org.xmlpull.v1.XmlPullParser.START_TAG && xml.name == "uses") uses += xml.getAttributeValue(null, "name")
        assertEquals(listOf("media"), uses)
        for (action in listOf("android.media.browse.MediaBrowserService", MediaLibraryService.SERVICE_INTERFACE))
            assertEquals(1, app.packageManager.queryIntentServices(Intent(action).setPackage(app.packageName), 0).size)
        assertEquals(1, app.packageManager.queryIntentActivities(Intent("android.media.action.MEDIA_PLAY_FROM_SEARCH").setPackage(app.packageName), 0).size)
    }

    @Test fun theCarMayBrowseAndPressAndOthersMayNot() {
        val s = service(); val it = s.get()
        val buttons = listOf(PlaybackService.ACTION_LIKE, PlaybackService.ACTION_SHUFFLE, PlaybackService.ACTION_REPEAT, PlaybackService.ACTION_BACK, PlaybackService.ACTION_ON).map { a -> SessionCommand(a, Bundle.EMPTY) }
        val forCar = it.callback.onConnect(it.session(), car).availableSessionCommands
        assertTrue(buttons.all { b -> forCar.contains(b) } && forCar.contains(SessionCommand.COMMAND_CODE_LIBRARY_GET_CHILDREN) && forCar.contains(SessionCommand.COMMAND_CODE_LIBRARY_SEARCH))
        assertFalse(forCar.contains(PlaybackService.CMD_START_ENTRY) || forCar.contains(PlaybackService.CMD_STOP_PLAYBACK) || forCar.contains(PlaybackService.CMD_VIDEO))
        val forOthers = it.callback.onConnect(it.session(), stranger).availableSessionCommands
        assertFalse(buttons.any { b -> forOthers.contains(b) } || forOthers.contains(SessionCommand.COMMAND_CODE_LIBRARY_GET_CHILDREN))
        stopService(); running = null
    }

    /** Opens everything there is, and asks for each thing that can be played. */
    private fun walk(library: AutoLibrary): Map<String, List<MediaItem>> {
        val seen = LinkedHashMap<String, List<MediaItem>>()
        fun open(id: String, depth: Int) {
            if (id in seen) return
            assertTrue("too deep: $id", depth <= 6)
            val l = runBlocking { library.children(id) }
            seen[id] = l
            assertEquals("the same twice in $id", l.size, l.distinctBy { it.mediaId }.size)
            // Lines of one heading have to stand together, or the car shows the heading again.
            val heads = l.map { it.mediaMetadata.extras?.getString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE) }
            assertEquals("headings of $id", heads.distinct().size, heads.filterIndexed { i, h -> i == 0 || heads[i - 1] != h }.size)
            for (m in l) {
                val d = m.mediaMetadata
                assertFalse("no name: ${m.mediaId}", d.title.isNullOrBlank())
                assertTrue("neither or both: ${m.mediaId}", d.isBrowsable!! != d.isPlayable!!)
                d.artworkUri?.let { u -> assertTrue("a car cannot open $u", u.scheme == "content" || u.scheme == "android.resource" && app.resources.getIdentifier(u.pathSegments[1], u.pathSegments[0], u.authority) != 0) }
                if (d.isBrowsable!!) open(m.mediaId, depth + 1)
                else runBlocking { library.resolvePlay(MediaItem.Builder().setMediaId(m.mediaId).build()) }.let { r ->
                    assertTrue("cannot be played: ${m.mediaId}", r != null && (r.book != null || r.tracks[r.index].let { t -> m.mediaId.startsWith("sh|") || t.title == d.title.toString() }))
                }
            }
        }
        open(AutoLibrary.ROOT, 0)
        return seen
    }

    @Test fun everyMenuOpensAndEverySongInItPlays() {
        val songs = songs()
        bg { app.core.setLiked(songs[1], true); app.core.localCreatePlaylist("Road").let { app.core.addToPlaylist(it, songs[2]) }; app.core.recordPlay(songs[0]) }
        val seen = bg { walk(AutoLibrary(app)) }
        println("play car menus ${seen.map { (k, v) -> "${k.take(24)}: ${v.size}" }}")
        val root = seen.getValue(AutoLibrary.ROOT)
        assertEquals(listOf("Home", "Library", "Local files"), root.map { it.mediaMetadata.title.toString() })
        assertTrue(root.all { it.mediaMetadata.isBrowsable!! && it.mediaMetadata.artworkUri != null })
        for (id in listOf(AutoLibrary.OWN_ALBUMS, AutoLibrary.OWN_ARTISTS, AutoLibrary.OWN_SONGS, AutoLibrary.OWN_LIKED, AutoLibrary.FOLDERS)) assertTrue(id, seen.getValue(id).isNotEmpty())
        assertEquals("Song 3", seen.getValue(seen.keys.first { it.startsWith("pl|") })[1].mediaMetadata.title.toString())
        // By voice, without network.
        fun said(q: String) = bg { runBlocking { AutoLibrary(app).resolvePlay(MediaItem.Builder().setRequestMetadata(MediaItem.RequestMetadata.Builder().setSearchQuery(q).build()).build()) } }
        assertEquals("Song 4", said("song 4")!!.let { it.tracks[it.index].title })
        assertEquals("Song 3", said("my Road playlist")!!.let { it.tracks[it.index].title })
    }

    /** The same with books, from the stand-in server. */
    @Test fun aBookAndItsChaptersAreInTheCar() {
        val at = System.getenv("MUSIC_BOOKS"); assumeTrue(at != null)
        bg { app.core.booksSignIn("http://$at", "sam", "test-only", true); app.core.booksRefresh() }
        val a = bg { app.core.books() }.first { it.title.startsWith("The Long") }
        bg { app.core.bookPlay(a.id, 50_000uL); app.core.saveSession(50_000uL); app.core.noteSeek(50_000uL); app.core.setPlaying(false, 50_000uL) }
        val library = AutoLibrary(app)
        val seen = bg { walk(library) }
        println("play book car menus ${seen.map { (k, v) -> "${k.take(24)}: ${v.map { it.mediaMetadata.title }}" }}")
        assertTrue(seen.getValue(AutoLibrary.ROOT).any { it.mediaId == AutoLibrary.BOOKS })
        val chapters = seen.getValue(AutoLibrary.CHAPTERS)
        assertEquals(5, chapters.size)
        assertEquals(50_000L.let { bg { app.core.bookPage(a.id) }.chapters[2].startMs.toLong() }, bg { runBlocking { library.resolvePlay(chapters[3]) } }!!.atMs)
        // What is being read first, then short ways to everything else.
        val page = seen.getValue(AutoLibrary.BOOKS)
        assertEquals("bk|${a.id}", page[0].mediaId); assertTrue("${page.size} lines", page.size <= 8 + 6)
        val all = bg { app.core.books() }
        fun names(id: String) = seen.getValue(id).map { it.mediaMetadata.title.toString() }
        assertEquals(all.map { it.title }.sortedWith(java.text.Collator.getInstance()), names(AutoLibrary.ALL_BOOKS))
        assertEquals(all.flatMap { it.authors }.toSet(), names(AutoLibrary.AUTHORS).toSet())
        for (l in seen.getValue(AutoLibrary.AUTHORS)) assertEquals(all.filter { b -> l.mediaMetadata.title.toString() in b.authors }.map { it.title }.toSet(), names(l.mediaId).toSet())
        if (all.any { it.inSeries.isNotEmpty() }) println("play book car series ${seen.getValue(AutoLibrary.SERIES).map { s -> s.mediaMetadata.title to seen.getValue(s.mediaId).map { "${it.mediaMetadata.title} (${it.mediaMetadata.subtitle})" } }}")
        val cover = seen.getValue(AutoLibrary.BOOKS).first { it.mediaId == "bk|${a.id}" }.mediaMetadata.artworkUri!!
        assertTrue("no cover", bg { picture(cover) }.width in 1..400)
        fun said(q: String) = bg { runBlocking { library.resolvePlay(MediaItem.Builder().setRequestMetadata(MediaItem.RequestMetadata.Builder().setSearchQuery(q).build()).build()) } }
        assertEquals(a.id, said(a.title)!!.book); assertEquals(a.id, said("the audiobook The Long")!!.book)

        // Played from the car: a chapter, and the two buttons.
        val s = service(); val b = browser()
        b.setMediaItem(MediaItem.Builder().setMediaId(chapters[2].mediaId).build()); b.prepare(); b.play()
        val from = bg { app.core.bookPage(a.id) }.chapters[1].startMs.toLong()
        wait(8_000) { b.isPlaying && b.currentPosition > from + 200 }
        assertTrue("chapter at ${b.currentPosition}, ${app.errors.value}", b.isPlaying && b.currentPosition in from..from + 6_000)
        wait(3_000) { b.mediaButtonPreferences.size == 2 }
        assertEquals(listOf(CommandButton.ICON_SKIP_BACK_10, CommandButton.ICON_SKIP_FORWARD_30), b.mediaButtonPreferences.map { it.icon })
        val was = b.currentPosition
        b.mediaButtonPreferences[0].let { ask(b.sendCustomCommand(it.sessionCommand!!, Bundle.EMPTY)) }
        wait(4_000) { b.currentPosition < was - 6_000 }
        assertTrue("back: $was, ${b.currentPosition}", b.currentPosition in was - 11_000..was - 5_000)
        assertTrue("the wheel's keys", b.isCommandAvailable(Player.COMMAND_SEEK_TO_NEXT) && b.isCommandAvailable(Player.COMMAND_SEEK_TO_PREVIOUS))
        b.release(); stopService(); running = null
    }

    /** From the music to the book and back with one touch each, and a place that another device has moved on. */
    @Test fun theBookIsOneTouchAway() {
        val at = System.getenv("MUSIC_BOOKS"); assumeTrue(at != null)
        fun there(path: String, body: String) = bg {
            val c = java.net.URL("http://$at/_test$path").openConnection() as java.net.HttpURLConnection
            c.doOutput = true; c.requestMethod = "POST"; c.outputStream.use { it.write(body.toByteArray()) }; c.inputStream.close()
        }
        val songs = songs()
        bg { app.core.booksSignIn("http://$at", "sam", "test-only", true); app.core.booksRefresh() }
        val a = bg { app.core.books() }.first { it.title.startsWith("The Long") }
        there("/set", """{"id":"${a.id}","at":50}"""); bg { app.core.booksRefresh() }
        val s = service(); val b = browser()
        fun home() = ask(b.getChildren(AutoLibrary.HOME, 0, Int.MAX_VALUE, null)).value!!
        assertEquals("first on Home", "bk|${a.id}", home()[0].mediaId)
        fun names() = b.mediaButtonPreferences.map { it.displayName.toString() }
        fun press(name: String) = ask(b.sendCustomCommand(b.mediaButtonPreferences.first { it.displayName.toString() == name }.sessionCommand!!, Bundle.EMPTY))
        fun until(what: String, go: () -> Boolean) { var ok = false; val ms = wait(8_000) { go().also { ok = it } }; println("play book car $what: ${ms}ms, ${b.mediaMetadata.title} at ${b.currentPosition}, ${names()}"); assertTrue("$what: ${b.mediaMetadata.title} at ${b.currentPosition}, ${names()}, ${app.errors.value}", ok) }

        b.setMediaItem(MediaItem.Builder().setMediaId("t|${AutoLibrary.OWN_SONGS}|${songs[1].id}").build()); b.prepare(); b.play()
        until("music") { b.isPlaying && b.mediaMetadata.title.toString() == "Song 2" && b.currentPosition > 300 && names().getOrNull(1) == "Continue ${a.title}" }
        b.seekTo(15_000); until("music further on") { b.currentPosition > 15_300 }
        press("Continue ${a.title}")
        until("the book") { b.isPlaying && isBook(bg { app.core.queueView() }.current()?.id) && b.currentPosition in 50_000..56_000 && names().getOrNull(2) == "Back to Song 2" }
        press("Back to Song 2")
        until("the music again") { b.isPlaying && b.mediaMetadata.title.toString() == "Song 2" && b.currentPosition in 15_000..22_000 && "Continue ${a.title}" in names() }

        // Heard elsewhere meanwhile: opening Home notices it.
        wait(1_500) { false }
        there("/set", """{"id":"${a.id}","at":100}""")
        val library = AutoLibrary(app)
        assertTrue("no news", bg { runBlocking { library.refresh(AutoLibrary.HOME) } } || bg { app.core.books() }.first { it.id == a.id }.atMs == 100_000uL)
        assertEquals(100_000uL, bg { app.core.books() }.first { it.id == a.id }.atMs)
        press("Continue ${a.title}")
        until("where the other device was") { b.isPlaying && isBook(bg { app.core.queueView() }.current()?.id) && b.currentPosition in 9_000..16_000 }
        b.release(); stopService(); running = null
    }

    private fun picture(u: Uri): Bitmap = app.contentResolver.openFileDescriptor(u, "r")!!.use { BitmapFactory.decodeFileDescriptor(it.fileDescriptor) }

    @Test fun coversOpenOnlyWithASignature() {
        val cover = songs()[0].coverUrl!!
        Robolectric.setupContentProvider(Covers::class.java, "${app.packageName}.covers")
        val u = Covers.uri(app, cover)!!
        assertEquals(400, bg { picture(u) }.width)
        assertEquals("from the phone the second time", 1, File(app.cacheDir, "car-covers").list()!!.size)
        fun refused(x: Uri) = bg { try { app.contentResolver.openFileDescriptor(x, "r")!!.close(); false } catch (_: FileNotFoundException) { true } }
        val other = Covers.uri(app, "https://example.com/a.jpg")!!
        assertTrue("another address with a foreign signature", refused(u.buildUpon().path("/${u.pathSegments[0]}/${other.pathSegments[1]}").build()))
        assertTrue(refused(u.buildUpon().path("/${u.pathSegments[1]}").build()))
        assertTrue(Covers.uri(app, "http://192.168.1.1/x") == null && Covers.uri(app, "file:///data/x") == null)
    }

    @Test fun onlyTheChosenSongBegins() {
        val songs = songs()
        // What was in the queue the last time.
        bg { app.core.playTracks(songs.take(2), 0u, PlaybackCtx.Collection("local")); app.refreshQueue() }
        val s = service(); val player = s.get().session().player
        val began = ArrayList<String>()
        player.addListener(object : Player.Listener { override fun onIsPlayingChanged(on: Boolean) { if (on) began += player.mediaMetadata.title.toString() } })
        // Just as Media3 does it for a car: all three at once.
        fun tap(id: String) { player.setMediaItems(mutableListOf(MediaItem.Builder().setMediaId(id).build()), 0, 0); if (player.playbackState == Player.STATE_IDLE) player.prepare() else if (player.playbackState == Player.STATE_ENDED) player.seekToDefaultPosition(); player.play() }
        fun plays(what: String, title: String, more: () -> Boolean = { true }) {
            var ok = false
            val ms = wait(8_000) { (player.isPlaying && player.mediaMetadata.title.toString() == title && player.currentPosition > 200 && more()).also { ok = it } }
            println("play car $what: ${ms}ms, ${player.mediaMetadata.title}, began $began, message ${app.errors.value}")
            assertTrue("$what: ${player.mediaMetadata.title}, ${app.errors.value}", ok)
        }
        val own = AutoLibrary.OWN_SONGS
        tap("t|$own|${songs[2].id}")
        plays("cold, with an old queue", "Song 3"); assertEquals(listOf("Song 3"), began)
        player.pause(); wait(300) { false }; began.clear()
        tap("t|$own|${songs[3].id}")
        plays("while another one is paused", "Song 4"); assertEquals(listOf("Song 4"), began)
        player.pause(); wait(300) { false }; began.clear()
        tap("t|$own|${songs[0].id}"); tap("t|$own|${songs[1].id}")
        plays("two taps", "Song 2"); assertEquals(listOf("Song 2"), began)
        // Nothing there: the car is told, and what played goes on.
        tap("t|$own|local:none"); wait(500) { false }
        assertEquals("Nothing found to play.", app.errors.value); plays("goes on after a wrong one", "Song 2")
        // The car's queue screen: the whole list, the right line marked, and a tap on any line goes there.
        tap("al|" + bg { app.core.localAlbums() }[0].id); plays("an album", "Song 1")
        fun shown() = (0 until player.mediaItemCount).map { player.getMediaItemAt(it).mediaMetadata.title.toString() }
        assertEquals(listOf("Song 1", "Song 2", "Song 3", "Song 4"), shown()); assertEquals(0, player.currentMediaItemIndex)
        assertEquals("length of the song that plays", 40_000.0, player.duration.toDouble(), 500.0)
        assertEquals("content", player.getMediaItemAt(2).mediaMetadata.artworkUri?.scheme)
        // The song that plays is always the first line; what lay in between is skipped.
        fun top() = player.currentMediaItemIndex == 0 && shown().first() == player.mediaMetadata.title.toString()
        player.seekToDefaultPosition(2)
        plays("a line of the queue", "Song 3") { top() && shown() == listOf("Song 3", "Song 4") && bg { app.core.queueView() }.current()?.title == "Song 3" }
        player.seekToPrevious(); plays("back to what was heard, not to a skipped one", "Song 1") { top() && shown() == listOf("Song 1", "Song 3", "Song 4") }
        player.seekToNext(); plays("the wheel's next", "Song 3") { top() }
        assertEquals("nothing is lost", 4, bg { app.core.queueView() }.items.size)
        // Into the next one by itself: it moves up to the top.
        player.seekTo(37_000); plays("by itself", "Song 4") { top() && shown() == listOf("Song 4") }
        bg { app.core.addToQueue(songs[0]); app.refreshQueue() }; wait(3_000) { shown().size == 2 }
        assertEquals("an added song", listOf("Song 4", "Song 1"), shown())
        // The same in a shuffled list.
        tap("sh|" + own); wait(3_000) { false }; plays("shuffled", player.mediaMetadata.title.toString()) { shown().size == 4 && top() }
        val order = shown(); player.seekToDefaultPosition(3)
        plays("the last line, shuffled", order[3]) { top() && shown() == listOf(order[3]) }
        player.seekToPrevious(); plays("and back", order[0]) { shown() == listOf(order[0], order[3]) }
        stopService(); running = null
    }

    @Test fun likeShuffleAndRepeatOnTheCarsScreen() {
        val songs = songs()
        val s = service(); val b = browser()
        val menu = ask(b.getChildren(AutoLibrary.OWN_SONGS, 0, Int.MAX_VALUE, null))
        assertEquals(LibraryResult.RESULT_SUCCESS, menu.resultCode); assertEquals(5, menu.value!!.size)
        b.setMediaItem(MediaItem.Builder().setMediaId(menu.value!![1].mediaId).build()); b.prepare(); b.play()
        wait(8_000) { b.isPlaying && b.mediaButtonPreferences.size == 3 }
        assertTrue(b.isPlaying)
        fun icons() = b.mediaButtonPreferences.map { it.icon }
        fun press(i: Int, until: () -> Boolean) { ask(b.sendCustomCommand(b.mediaButtonPreferences[i].sessionCommand!!, Bundle.EMPTY)); wait(4_000, until); println("play car button $i: ${b.mediaButtonPreferences.map { it.displayName }}"); assertTrue("button $i: ${b.mediaButtonPreferences.map { it.displayName }}", until()) }
        assertEquals(listOf(CommandButton.ICON_HEART_UNFILLED, CommandButton.ICON_SHUFFLE_OFF, CommandButton.ICON_REPEAT_OFF), icons())
        val now = bg { app.core.queueView() }.current()!!
        press(0) { icons()[0] == CommandButton.ICON_HEART_FILLED && bg { app.core.localLiked() }.any { it.id == now.id } }
        press(1) { icons()[1] == CommandButton.ICON_SHUFFLE_ON && bg { app.core.queueView() }.shuffle }
        press(2) { icons()[2] == CommandButton.ICON_REPEAT_ALL }
        press(2) { icons()[2] == CommandButton.ICON_REPEAT_ONE && bg { app.core.queueView() }.repeat == RepeatKind.ONE }
        press(2) { icons()[2] == CommandButton.ICON_REPEAT_OFF }
        press(0) { icons()[0] == CommandButton.ICON_HEART_UNFILLED && bg { app.core.localLiked() }.isEmpty() }
        // On the phone, seen in the car; and the other way round.
        val vm = MainViewModel(app); wait(8_000) { vm.playback.state.value.connected && vm.localTracks.value.isNotEmpty() }
        vm.toggleLike(now); wait(4_000) { icons()[0] == CommandButton.ICON_HEART_FILLED }; assertEquals(CommandButton.ICON_HEART_FILLED, icons()[0])
        press(0) { now.id !in vm.likedIds.value }
        assertTrue("still plays", b.isPlaying)
        b.release(); stopService(); running = null
    }

    /** With an account: similar songs follow what was picked in the car. */
    @Test fun similarSongsFollowInTheCar() {
        assumeTrue(System.getenv("MUSIC_TEST_DATA") != null)
        val s = service(); val b = browser()
        bg { app.core.validateSession(); app.core.home(false) }
        fun queue() = bg { app.core.queueView() }
        fun pick(what: String, item: MediaItem) {
            val before = b.currentMediaItem?.mediaId
            b.setMediaItem(item); b.prepare(); b.play()
            wait(20_000) { b.isPlaying && b.currentMediaItem?.mediaId.let { it != before && !it.isNullOrEmpty() } }
            val ms = wait(15_000) { queue().items.any { it.similar } }
            val q = queue(); println("play car queue after $what: ${q.items.size} songs, ${q.items.count { it.similar }} similar after $ms ms, repeat ${q.repeat}, message ${app.errors.value}")
            assertTrue("$what: ${q.items.size} songs, none similar", q.items.any { it.similar } && q.items.size < 40)
            val next = ask(b.getChildren(AutoLibrary.UP_NEXT, 0, Int.MAX_VALUE, null)).value!!
            assertEquals(q.items.drop(1).map { it.track.title }, next.map { it.mediaMetadata.title.toString() })
            wait(3_000) { b.mediaItemCount == q.items.size }
            assertEquals("the car's own queue screen", q.items.map { it.track.title }, (0 until b.mediaItemCount).map { b.getMediaItemAt(it).mediaMetadata.title.toString() })
        }
        val home = ask(b.getChildren(AutoLibrary.HOME, 0, Int.MAX_VALUE, null)).value!!
        for (ctx in listOf(AutoLibrary.QUICK, AutoLibrary.AGAIN, AutoLibrary.FRESH)) home.firstOrNull { it.mediaId.startsWith("t|$ctx|") }?.let { pick(ctx, MediaItem.Builder().setMediaId(it.mediaId).build()) }
        pick("a spoken song", MediaItem.Builder().setRequestMetadata(MediaItem.RequestMetadata.Builder().setSearchQuery("lost in yesterday").build()).build())
        // Its music video, asked for by the phone's screen: picture and song go through the same session as the car's queue.
        val song = queue().current()!!
        bg { app.core.videoOptions(song) }.linked?.let { v ->
            val size = b.mediaItemCount
            val screen = android.view.Surface(android.graphics.SurfaceTexture(0)); b.setVideoSurface(screen)
            ask(b.sendCustomCommand(PlaybackService.CMD_VIDEO, Bundle().apply { putString(PlaybackService.ARG_VIDEO, v) }))
            wait(30_000) { app.video.value is VideoState.On && b.isPlaying && b.videoSize.width > 0 }
            println("play car video of ${song.title}: ${app.video.value.javaClass.simpleName}, ${b.videoSize.width}x${b.videoSize.height}, ${b.mediaItemCount} lines")
            assertTrue("no picture: ${app.video.value}", app.video.value is VideoState.On && b.videoSize.width > 0); assertEquals(size, b.mediaItemCount)
            ask(b.sendCustomCommand(PlaybackService.CMD_VIDEO, Bundle.EMPTY)); wait(15_000) { app.video.value == VideoState.Off && b.isPlaying }
            assertEquals(VideoState.Off, app.video.value)
            b.clearVideoSurface(); screen.release()
        }
        // The last of them, from the list, and then on by itself: a recommended song really plays.
        val third = ask(b.getChildren(AutoLibrary.UP_NEXT, 0, Int.MAX_VALUE, null)).value!![2]
        b.setMediaItem(MediaItem.Builder().setMediaId(third.mediaId).build()); b.prepare(); b.play()
        wait(20_000) { b.isPlaying && b.mediaMetadata.title.toString() == third.mediaMetadata.title.toString() }
        assertEquals(third.mediaMetadata.title.toString(), b.mediaMetadata.title.toString())
        val after = queue().let { q -> q.items[q.items.indexOfFirst { it.entryId == q.currentEntry } + 1].track.title }
        b.seekTo(b.duration - 4_000); wait(25_000) { b.isPlaying && b.mediaMetadata.title.toString() == after }
        println("play car went on by itself to: ${b.mediaMetadata.title}"); assertEquals(after, b.mediaMetadata.title.toString())
        b.release(); stopService(); running = null
    }

    /** With an account: the menus, and what is said aloud. */
    @Test fun aRealLibraryInTheCar() {
        assumeTrue(System.getenv("MUSIC_TEST_DATA") != null)
        // The PC has no ImageDecoder.
        coil3.SingletonImageLoader.setUnsafe(app.newImageLoader(app).newBuilder().imageDecoderEnabled(false).build())
        Robolectric.setupContentProvider(Covers::class.java, "${app.packageName}.covers")
        val s = service(); val b = browser()
        assertNotNull(ask(b.getLibraryRoot(null)).value)
        bg { app.core.validateSession(); app.core.home(false) }
        for (p in listOf(AutoLibrary.HOME, AutoLibrary.LIBRARY)) {
            ask(b.getChildren(p, 0, Int.MAX_VALUE, null)); wait(20_000) { bg { app.core.playlistsCached() }.isNotEmpty() }
            val l = ask(b.getChildren(p, 0, Int.MAX_VALUE, null)).value!!
            println("play car $p: ${l.groupBy { it.mediaMetadata.extras?.getString(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_GROUP_TITLE) }.map { "${it.key} ${it.value.size}" }}")
            assertTrue(p, l.size > 3)
            l.first { it.mediaMetadata.artworkUri?.scheme == "content" }.let { m -> val w = bg { picture(m.mediaMetadata.artworkUri!!) }.width; println("play car cover from the web $w"); assertTrue(w in 100..400) }
        }
        for (q in listOf("tame impala", "lost in yesterday")) {
            val t = System.currentTimeMillis(); val before = b.currentMediaItem?.mediaId
            b.setMediaItem(MediaItem.Builder().setRequestMetadata(MediaItem.RequestMetadata.Builder().setSearchQuery(q).build()).build()); b.prepare(); b.play()
            wait(20_000) { b.isPlaying && b.currentMediaItem?.mediaId.let { it != before && !it.isNullOrEmpty() } && b.currentPosition > 100 }
            println("play car says \"$q\": ${System.currentTimeMillis() - t} ms, ${b.mediaMetadata.title} by ${b.mediaMetadata.artist}, message ${app.errors.value}")
            assertTrue(b.isPlaying && b.mediaMetadata.artist.toString().contains("Tame Impala"))
            wait(1_500) { false }
        }
        b.release(); stopService(); running = null
    }
}
