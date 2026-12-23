package dev.music.client

import android.content.pm.PackageInstaller
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.io.File
import java.io.IOException
import java.security.MessageDigest

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = MusicApp::class)
class UpdatesTest {
    private val app get() = RuntimeEnvironment.getApplication() as MusicApp
    private val apk = ByteArray(300_000) { (it * 7).toByte() }
    private val good = MessageDigest.getInstance("SHA-256").digest(apk).joinToString("") { "%02x".format(it) }
    private val asked = ArrayList<String>()

    private fun release(v: String, host: String = "github.com", size: Int = apk.size) = """{"tag_name":"v$v","draft":false,"prerelease":false,"body":"**New**\n\n- One **thing**\n- Another\n\nInstall it.","assets":[
        {"name":"Marlow_${v}_android.apk","size":$size,"browser_download_url":"https://$host/a.apk"},{"name":"Marlow_${v}_android.apk.sha256","size":65,"browser_download_url":"https://$host/a.sha256"}]}"""

    private fun updates(json: String, hash: String = good, mine: String = "0.3.2", moved: String = "https://release-assets.githubusercontent.com/x", code: Int = 200) = Updates(app, mine) { u, _ ->
        asked += u.toString()
        when {
            u.host == "api.github.com" -> Reply(code, null, json.byteInputStream())
            u.path == "/a.sha256" -> Reply(200, null, "$hash  file\n".byteInputStream())
            u.path == "/a.apk" -> Reply(302, moved, "".byteInputStream())
            u.path == "/x" -> Reply(200, null, apk.inputStream())
            else -> throw IOException("unexpected $u")
        }
    }
    private fun left() = File(app.cacheDir, "updates").list().orEmpty().toList()

    @Test fun versionsAreCompared() {
        assertTrue(newer(versionOf("0.3.10")!!, versionOf("0.3.9")!!)); assertTrue(newer(versionOf("1.0.0")!!, versionOf("0.9.9")!!))
        assertFalse(newer(versionOf("0.3.2")!!, versionOf("0.3.2")!!)); assertFalse(newer(versionOf("0.2.9")!!, versionOf("0.3.0")!!))
        for (bad in listOf("", "1.2", "1.2.3.4", "1.2.03", "1.2.3-beta", "a.b.c")) assertEquals(bad, null, versionOf(bad))
    }

    @Test fun aNewerVersionIsFoundLoadedAndGivenToAndroid() {
        val u = updates(release("0.3.3")); u.check()
        val r = (u.state.value as Update.Available).release
        assertEquals("0.3.3", r.version); assertEquals(listOf("One thing", "Another"), r.news); assertEquals("nothing loaded unasked", 1, asked.size)
        u.download(); assertEquals(Update.Ready(r), u.state.value); assertEquals(listOf("Marlow_0.3.3.apk"), left())
        u.install(); assertEquals(Update.Ready(r), u.state.value); assertEquals(1, app.packageManager.packageInstaller.mySessions.size)
        u.answered(PackageInstaller.STATUS_FAILURE_ABORTED); assertEquals(Update.Ready(r), u.state.value)
        u.answered(PackageInstaller.STATUS_FAILURE_CONFLICT); assertTrue(u.state.value is Update.Failed)
        // Asked again later: the file is still there.
        u.check(); assertEquals(Update.Ready(r), u.state.value)
    }

    @Test fun nothingNewerIsNoUpdate() {
        for (v in listOf("0.3.2", "0.3.1")) { val u = updates(release(v)); u.check(); assertEquals(Update.Latest, u.state.value) }
    }

    @Test fun badFilesAreDeleted() {
        val cases = listOf(updates(release("0.3.3"), hash = "0".repeat(64)), updates(release("0.3.3", size = apk.size - 1)), updates(release("0.3.3", size = apk.size + 1)), updates(release("0.3.3"), hash = "none"),
            updates(release("0.3.3", host = "example.com")), updates(release("0.3.3"), moved = "https://example.com/x"), updates(release("0.3.3"), moved = "http://github.com/x"))
        for ((i, u) in cases.withIndex()) {
            u.check(); assertTrue("$i", u.state.value is Update.Available); u.download()
            assertTrue("$i ${u.state.value}", u.state.value is Update.Failed); assertEquals("$i", emptyList<String>(), left())
        }
        assertFalse(asked.any { "example.com" in it || it.startsWith("http:") })
    }

    @Test fun troubleIsToldOnlyWhenAsked() {
        for (u in listOf(updates("not json"), updates("{}"), updates(release("0.3.3"), code = 403), updates("""{"tag_name":"v0.3.3","assets":[]}"""))) {
            u.check(quiet = true); assertEquals(Update.Idle, u.state.value)
            u.check(); assertTrue(u.state.value is Update.Failed)
        }
    }

    /** The real releases: MUSIC_LIVE_UPDATE=1. */
    @Test fun theRealReleaseLoads() {
        assumeTrue(System.getenv("MUSIC_LIVE_UPDATE") != null)
        val u = Updates(app, "0.3.1"); u.check(); println("    live check ${u.state.value}")
        val r = (u.state.value as Update.Available).release
        u.download(); println("    live file ${left()} of ${r.size}, ${u.state.value::class.simpleName}")
        assertEquals(Update.Ready(r), u.state.value)
        val p = app.packageManager.getPackageArchiveInfo(File(app.cacheDir, "updates/Marlow_${r.version}.apk").path, 0)
        println("    live package ${p?.packageName} ${p?.versionName}")
        val now = Updates(app, r.version); now.check(); assertEquals(Update.Latest, now.state.value)
    }
}
