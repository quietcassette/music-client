package dev.music.client

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInstaller
import android.os.Build
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.IntentCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONException
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.Closeable
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean

/** A published version that can be installed. */
data class Release(val version: String, val size: Long, val news: List<String>, val apk: String, val hash: String)

sealed interface Update {
    data object Idle : Update
    data object Checking : Update
    data object Latest : Update
    data class Available(val release: Release) : Update
    data class Loading(val release: Release, val percent: Int) : Update
    data class Ready(val release: Release) : Update
    data class Failed(val why: String) : Update
}

/** One answer from the web. */
class Reply(val code: Int, val location: String?, val body: InputStream) : Closeable { override fun close() = body.close() }

/** `MAJOR.MINOR.PATCH` and nothing else, as numbers. */
fun versionOf(s: String): List<Int>? =
    s.split('.').takeIf { p -> p.size == 3 && p.all { it.length in 1..6 && it.all { c -> c in '0'..'9' } && (it.length == 1 || it[0] != '0') } }?.map { it.toInt() }

fun newer(a: List<Int>, b: List<Int>): Boolean = a.zip(b).firstOrNull { (x, y) -> x != y }?.let { (x, y) -> x > y } ?: false

fun githubHost(h: String) = h == "github.com" || h.endsWith(".github.com") || h.endsWith(".githubusercontent.com")

/**
 * New versions from the releases on GitHub, by the same rules as on Windows: nothing is downloaded or installed until
 * the user taps, only GitHub's own addresses are used, and a file whose SHA-256 is not the published one is deleted.
 * Android itself refuses an update that was not signed with the key of the installed app.
 */
class Updates(private val app: MusicApp, private val installed: String = BuildInfo.version(app), private val open: (URL, String) -> Reply = ::ask) {
    private class Problem(message: String) : Exception(message)

    val state = MutableStateFlow<Update>(Update.Idle)
    private val busy = AtomicBoolean(false)
    @Volatile private var stop = false
    private val dir = File(app.cacheDir, "updates")
    private fun file(r: Release) = File(dir, "Marlow_${r.version}.apk")

    var daily: Boolean
        get() = app.prefs.getBoolean("update_daily", true)
        set(v) { app.prefs.edit().putBoolean("update_daily", v).apply() }

    /** When the app is opened: looks once a day. Builds from Android Studio have another key and could not be updated. */
    fun opened() {
        if (!daily || app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) return
        if (System.currentTimeMillis() - app.prefs.getLong("update_at", 0) in 0 until DAY) return
        app.launchBg {
            delay(5000) // the first screen comes first
            if (state.value != Update.Idle && state.value != Update.Latest) return@launchBg
            check(quiet = true)
            (state.value as? Update.Available)?.let { app.postError("Version ${it.release.version} is available. Get it in Settings.") }
        }
    }

    /** Blocking. `quiet`: nobody asked, so a failure is not shown. */
    fun check(quiet: Boolean = false) = alone {
        state.value = Update.Checking
        state.value = try {
            val r = latest()
            app.prefs.edit().putLong("update_at", System.currentTimeMillis()).apply()
            if (r == null) Update.Latest else if (file(r).length() == r.size) Update.Ready(r) else Update.Available(r)
        } catch (e: Exception) { if (quiet) Update.Idle else Update.Failed(why(e)) }
    }

    /** Blocking. */
    fun download() = alone {
        val r = (state.value as? Update.Available)?.release ?: return@alone
        stop = false
        state.value = Update.Loading(r, 0)
        val part = File(dir, "part")
        state.value = try {
            dir.deleteRecursively(); dir.mkdirs()
            val want = text(r.hash, 1024).trim().substringBefore(' ').lowercase()
            if (!Regex("[0-9a-f]{64}").matches(want)) throw Problem(UNUSABLE)
            val sum = MessageDigest.getInstance("SHA-256")
            var got = 0L
            get(r.apk, "application/octet-stream") { a ->
                part.outputStream().use { out ->
                    val b = ByteArray(64 * 1024)
                    while (!stop) {
                        val n = a.body.read(b); if (n < 0) break
                        got += n; if (got > r.size) throw Problem(DAMAGED)
                        sum.update(b, 0, n); out.write(b, 0, n)
                        state.value = Update.Loading(r, (got * 100 / r.size).toInt())
                    }
                }
            }
            if (stop) { part.delete(); Update.Available(r) }
            else if (got != r.size || sum.digest().joinToString("") { "%02x".format(it) } != want) throw Problem(DAMAGED)
            else if (!part.renameTo(file(r))) throw IOException("rename")
            else Update.Ready(r)
        } catch (e: Exception) { part.delete(); Update.Failed(why(e)) }
    }

    fun cancel() { stop = true }

    /** Blocking. Hands the file to Android, which asks the user and then replaces the app. */
    fun install() = alone {
        val r = (state.value as? Update.Ready)?.release ?: return@alone
        val f = file(r)
        if (f.length() != r.size) { state.value = Update.Available(r); return@alone } // Android cleared the cache
        try {
            val pi = app.packageManager.packageInstaller
            pi.mySessions.forEach { runCatching { pi.abandonSession(it.sessionId) } }
            val id = pi.createSession(PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply { setAppPackageName(app.packageName); setSize(r.size) })
            pi.openSession(id).use { s ->
                s.openWrite("music", 0, r.size).use { out -> f.inputStream().use { it.copyTo(out) }; s.fsync(out) }
                // Android adds its answer to the intent, so it has to be changeable; it can only reach our own receiver.
                val change = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                s.commit(PendingIntent.getBroadcast(app, id, Intent(app, UpdateAnswer::class.java), PendingIntent.FLAG_UPDATE_CURRENT or change).intentSender)
            }
        } catch (e: Exception) { state.value = Update.Failed("Android didn’t accept the update. Try again.") }
    }

    fun answered(status: Int) {
        when (status) {
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> {} // Said no: the file stays for later.
            PackageInstaller.STATUS_FAILURE_CONFLICT -> state.value = Update.Failed("This app came from another source and can’t be updated. Uninstall it, then install the version from GitHub.")
            PackageInstaller.STATUS_FAILURE_STORAGE -> state.value = Update.Failed("There is not enough free space for the update.")
            else -> state.value = Update.Failed("Android didn’t install the update. Try again.")
        }
    }

    private fun alone(block: () -> Unit) { if (busy.compareAndSet(false, true)) try { block() } finally { busy.set(false) } }

    private fun latest(): Release? {
        val mine = versionOf(installed) ?: throw Problem(UNUSABLE)
        val o = JSONObject(text("https://api.github.com/repos/$REPO/releases/latest", 256 * 1024))
        val v = o.getString("tag_name").removePrefix("v")
        if (o.optBoolean("draft") || o.optBoolean("prerelease")) throw Problem(UNUSABLE)
        if (!newer(versionOf(v) ?: throw Problem(UNUSABLE), mine)) return null
        val files = o.getJSONArray("assets").let { a -> (0 until a.length()).map(a::getJSONObject) }.associateBy { it.getString("name") }
        val name = "Marlow_${v}_android.apk"
        val apk = files[name] ?: throw Problem(UNUSABLE)
        val hash = files["$name.sha256"] ?: throw Problem(UNUSABLE)
        val size = apk.getLong("size")
        if (size !in 1..MOST) throw Problem(UNUSABLE)
        // The notes also say how to install; only the list of changes is of use here.
        val news = o.optString("body").lines().filter { it.startsWith("- ") }.map { it.drop(2).replace("**", "").trim().take(300) }.take(8)
        return Release(v, size, news, apk.getString("browser_download_url"), hash.getString("browser_download_url"))
    }

    private fun text(url: String, most: Int): String = get(url, if ("api." in url) "application/vnd.github+json" else "application/octet-stream") { a ->
        val out = ByteArrayOutputStream(); val b = ByteArray(8192)
        while (true) { val n = a.body.read(b); if (n < 0) break; out.write(b, 0, n); if (out.size() > most) throw Problem(UNUSABLE) }
        out.toString("UTF-8")
    }

    private fun <T> get(url: String, accept: String, read: (Reply) -> T): T {
        var at = URL(url)
        repeat(6) {
            if (at.protocol != "https" || !githubHost(at.host)) throw Problem("The update pointed at an address that is not allowed and was refused.")
            open(at, accept).use { a ->
                when (a.code) {
                    200 -> return read(a)
                    301, 302, 303, 307, 308 -> at = URL(at, a.location ?: throw IOException("no address"))
                    403, 429 -> throw Problem("GitHub asks to wait. Try again later.")
                    404 -> throw Problem("No update has been published yet.")
                    else -> throw IOException("answer ${a.code}")
                }
            }
        }
        throw IOException("too many redirects")
    }

    private fun why(e: Exception) = when (e) {
        is Problem -> e.message!!
        is JSONException -> UNUSABLE
        else -> if (state.value is Update.Loading) "The download stopped. Check your connection and free space." else "GitHub can’t be reached. Check your connection."
    }

    companion object {
        /** Your own repository, if you publish your own version. */
        const val REPO = "quietcassette/music-client"
        private const val DAY = 24L * 60 * 60 * 1000
        private const val MOST = 200_000_000L
        private const val UNUSABLE = "The latest release has no update for this app."
        private const val DAMAGED = "The download was damaged and has been deleted. Try again."

        private fun ask(url: URL, accept: String): Reply {
            val c = url.openConnection() as HttpURLConnection
            c.instanceFollowRedirects = false // every address is checked first
            c.connectTimeout = 15_000; c.readTimeout = 30_000
            c.setRequestProperty("Accept", accept)
            c.setRequestProperty("User-Agent", "music-client") // instead of the model of the phone
            val code = c.responseCode
            return Reply(code, c.getHeaderField("Location"), if (code == 200) c.inputStream else ByteArray(0).inputStream())
        }
    }
}

/** What Android says about the installation. */
class UpdateAnswer : BroadcastReceiver() {
    override fun onReceive(c: Context, i: Intent) {
        val status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status != PackageInstaller.STATUS_PENDING_USER_ACTION) return c.app.updates.answered(status)
        val question = IntentCompat.getParcelableExtra(i, Intent.EXTRA_INTENT, Intent::class.java) ?: return
        runCatching { c.startActivity(question.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.onFailure { c.app.updates.answered(PackageInstaller.STATUS_FAILURE) }
    }
}

@Composable
fun UpdateSettings() {
    val app = LocalContext.current.app
    val s by app.updates.state.collectAsStateWithLifecycle()
    var daily by remember { mutableStateOf(app.updates.daily) }
    Line("You have version ${BuildInfo.version(app)}. Nothing downloads or installs until you tap.", Ui.t4, lines = 3)
    when (val u = s) {
        Update.Idle -> {}
        Update.Checking -> Line("Checking for updates…", Ui.t4)
        Update.Latest -> Line("You’re up to date.", Ui.t4)
        is Update.Available -> { Line("Version ${u.release.version} is available (${u.release.size / 1_000_000} MB).", Ui.t3, lines = 2); u.release.news.forEach { Line("• $it", Ui.t4, lines = 6) } }
        is Update.Loading -> Line("Downloading version ${u.release.version}: ${u.percent}%", Ui.t4)
        is Update.Ready -> Line("Version ${u.release.version} is ready. Android asks you first, and the app closes while it updates. Open it again afterwards.", Ui.t4, lines = 4)
        is Update.Failed -> Line(u.why, Ui.t4, lines = 4)
    }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        when (s) {
            is Update.Available -> Btn("Download", main = true) { app.launchBg { app.updates.download() } }
            is Update.Loading -> Btn("Cancel") { app.updates.cancel() }
            is Update.Ready -> Btn("Install", main = true) { app.launchBg { app.updates.install() } }
            else -> Btn("Check for updates", enabled = s != Update.Checking) { app.launchBg { app.updates.check() } }
        }
    }
    Choice("Check once a day", "Asks GitHub when you open the app.", daily) { daily = it; app.updates.daily = it }
}
