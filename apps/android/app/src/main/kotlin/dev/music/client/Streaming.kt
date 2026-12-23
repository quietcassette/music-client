@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import androidx.media3.common.C
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.DefaultHttpDataSource
import androidx.media3.datasource.FileDataSource
import androidx.media3.datasource.HttpDataSource
import androidx.media3.datasource.TransferListener
import androidx.media3.datasource.cache.CacheDataSource
import androidx.media3.datasource.cache.CacheWriter
import java.io.IOException
import java.io.InterruptedIOException
import java.net.SocketTimeoutException
import java.util.concurrent.Executors
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.min
import uniffi.music_android.NetworkKind

/**
 * Reads a stream in requests of at most 1 MiB. YouTube's media servers slow down longer ones; the Windows app does the same
 * (`feed.rs`). The full length comes from the link itself (`clen`); a link without one is read in a single request.
 *
 * Now and then a server takes a request and never answers. Then the read goes on from the same place after a short wait, in turn on the
 * second server the link names. Refusals (403 and the like) are passed on at once: the core decides what happens then.
 *
 * Most of that waiting never happens: when a server has not begun to answer after [DOUBLE_AFTER], the other one is asked as well and
 * the first answer is used. A song starts that much sooner, and the same goes for every later piece.
 */
class RangedDataSource(private val http: (timeoutMs: Int) -> DataSource = ::plainHttp) : DataSource {
    private val listeners = ArrayList<TransferListener>()
    private var source: DataSource? = null
    private var spec: DataSpec? = null
    private var other: Uri? = null
    private var at = 0L
    private var left = 0L
    private var inChunk = 0L
    private var tries = 0

    override fun addTransferListener(l: TransferListener) { listeners += l }

    override fun open(dataSpec: DataSpec): Long {
        val known = dataSpec.uri.getQueryParameterOrNull("clen")?.toLongOrNull()
        left = when {
            dataSpec.length != UNSET -> dataSpec.length
            known != null && known > dataSpec.position -> known - dataSpec.position
            else -> UNSET
        }
        spec = dataSpec
        other = secondServer(dataSpec.uri)
        at = 0
        tries = 0
        val total = left
        return if (total == UNSET) connect(dataSpec) else { insist { next() }; total }
    }

    private fun connect(s: DataSpec): Long {
        shut()
        val d = http(TIMEOUTS[tries.coerceAtMost(TIMEOUTS.lastIndex)])
        listeners.forEach(d::addTransferListener)
        source = d
        return d.open(s)
    }

    private fun next() {
        shut()
        inChunk = min(CHUNK, left)
        val part = spec!!.subrange(at, inChunk)
        val second = other?.let { part.withUri(it) } ?: part
        source = if (tries % 2 == 1) race(second, part) else race(part, second)
    }

    /** [first], and [second] too when the first stays silent. Whoever comes too late closes itself on its own thread. */
    private fun race(first: DataSpec, second: DataSpec): DataSource {
        val timeout = TIMEOUTS[tries.coerceAtMost(TIMEOUTS.lastIndex)]
        val decided = AtomicBoolean()
        val answers = LinkedBlockingQueue<Any>()
        fun ask(s: DataSpec) = RACERS.execute {
            val d = http(timeout)
            try {
                listeners.forEach(d::addTransferListener)
                d.open(s)
                if (decided.compareAndSet(false, true)) answers.put(d) else runCatching { d.close() }
            } catch (e: Throwable) {
                runCatching { d.close() }
                answers.put(Failed(s === first, e as? IOException ?: IOException(e)))
            }
        }
        try {
            ask(first)
            var running = 1
            var doubled = false
            var why: IOException? = null
            while (running > 0) {
                val a = (if (doubled) answers.take() else answers.poll(DOUBLE_AFTER, TimeUnit.MILLISECONDS))
                    ?: run { doubled = true; running++; ask(second); null } ?: continue
                if (a is DataSource) return a
                a as Failed
                running--
                // The first server's word counts: its refusal at once, its error rather than the second one's.
                if (a.first && a.why is HttpDataSource.InvalidResponseCodeException) { giveUp(decided, answers); throw a.why }
                if (a.first || why == null) why = a.why
            }
            throw why!!
        } catch (e: InterruptedException) {
            giveUp(decided, answers)
            throw InterruptedIOException()
        }
    }

    private class Failed(val first: Boolean, val why: IOException)

    /** Nobody wants an answer any more. One that has just come is closed here. */
    private fun giveUp(decided: AtomicBoolean, answers: LinkedBlockingQueue<Any>) {
        if (decided.compareAndSet(false, true)) return
        RACERS.execute { while (true) { val a = answers.take(); if (a is DataSource) { runCatching { a.close() }; break } } }
    }

    /** Try again from the same place while there is hope. */
    private fun <T> insist(f: () -> T): T {
        while (true) {
            try { return f() } catch (e: HttpDataSource.InvalidResponseCodeException) { throw e } catch (e: IOException) {
                if (Thread.currentThread().isInterrupted || e is InterruptedIOException && e !is SocketTimeoutException || ++tries >= TIMEOUTS.size) throw e
                inChunk = 0
            }
        }
    }

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        if (length == 0) return 0
        if (left == 0L) return C.RESULT_END_OF_INPUT
        if (left == UNSET) return source!!.read(buffer, offset, length)
        return insist {
            if (inChunk == 0L) next()
            val n = source!!.read(buffer, offset, min(length.toLong(), inChunk).toInt())
            if (n == C.RESULT_END_OF_INPUT) throw IOException("the server stopped early")
            at += n; left -= n; inChunk -= n
            tries = 0
            n
        }
    }

    override fun getUri(): Uri? = source?.uri
    override fun getResponseHeaders(): Map<String, List<String>> = source?.responseHeaders.orEmpty()
    private fun shut() { source?.let { source = null; runCatching { it.close() } } }
    override fun close() = shut()

    companion object {
        const val CHUNK = 1L shl 20
        private const val UNSET = C.LENGTH_UNSET.toLong()
        /** Longer each time, for connections that really are slow. */
        private val TIMEOUTS = intArrayOf(1_200, 2_500, 6_000, 10_000)
        /** A healthy server answers well within this, also on mobile data. */
        const val DOUBLE_AFTER = 250L
        private val RACERS = Executors.newCachedThreadPool { r -> Thread(r, "stream-open").apply { isDaemon = true } }
    }
}

/** The same file on the second server the link names (`mn=first,second`, node `fvip`), as in `feed.rs`. */
fun secondServer(link: Uri): Uri? {
    val second = link.getQueryParameterOrNull("mn")?.split(',')?.getOrNull(1) ?: return null
    val node = link.getQueryParameterOrNull("fvip") ?: return null
    if (link.host?.endsWith(".googlevideo.com") != true || node.isEmpty() || !node.all { it in '0'..'9' } || second.isEmpty() || !second.all { it in 'a'..'z' || it in '0'..'9' || it == '-' }) return null
    return link.buildUpon().encodedAuthority("rr$node---$second.googlevideo.com").build()
}

private fun plainHttp(timeoutMs: Int): DataSource =
    DefaultHttpDataSource.Factory().setConnectTimeoutMs(timeoutMs + 2_000).setReadTimeoutMs(timeoutMs).setAllowCrossProtocolRedirects(false).createDataSource()

private fun Uri.getQueryParameterOrNull(k: String) = if (isHierarchical) getQueryParameter(k) else null

/** Everything the player reads goes through the one on-disk cache. Built on a background thread: the cache opens here. */
fun MusicApp.streams(): DataSource.Factory {
    val online = online()
    return DataSource.Factory { EitherSource(this, online::createDataSource) }
}

/** Own files are read where they are, books come from the user's own server, everything else goes through the cache. */
private class EitherSource(private val app: MusicApp, private val online: () -> DataSource) : DataSource {
    private val listeners = ArrayList<TransferListener>()
    private var now: DataSource? = null
    override fun addTransferListener(l: TransferListener) { listeners += l }
    override fun open(s: DataSpec): Long = source(s.uri).also { d -> listeners.forEach(d::addTransferListener); now = d }.open(s)
    private fun source(u: Uri): DataSource {
        if (u.scheme == "file") return FileDataSource()
        val (server, key) = app.bookKey?.takeIf { u.toString().startsWith(it.first + "/") } ?: return online()
        return DefaultHttpDataSource.Factory().setConnectTimeoutMs(8_000).setReadTimeoutMs(15_000).setDefaultRequestProperties(mapOf("Authorization" to key)).createDataSource().also { check(server.isNotEmpty()) }
    }
    override fun read(b: ByteArray, offset: Int, length: Int) = now!!.read(b, offset, length)
    override fun getUri(): Uri? = now?.uri
    override fun getResponseHeaders(): Map<String, List<String>> = now?.responseHeaders.orEmpty()
    override fun close() { now?.let { now = null; it.close() } }
}

private fun MusicApp.online(): CacheDataSource.Factory {
    return CacheDataSource.Factory()
        .setCache(mediaCache)
        .setUpstreamDataSourceFactory { RangedDataSource() }
        .setFlags(CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)
}

/** A video's picture is read directly: it would push the songs out of the cache. */
fun MusicApp.pictures(): DataSource = RangedDataSource()

/** The first seconds of a song that is likely to be played next. Background thread only; failures do not matter. */
fun MusicApp.warm(url: String, key: String) {
    val spec = DataSpec.Builder().setUri(url).setKey(key).setLength(HEAD).build()
    runCatching { CacheWriter(online().createDataSource(), spec, null, null).cache() }
}
private const val HEAD = 384L * 1024

/** Fetch the link of a song that may be played soon, in the quality this network gets, and with [head] its beginning too. Background thread only. */
fun MusicApp.prepare(id: String, head: Boolean = true) {
    runCatching {
        core.setNetwork(networkKind())
        val s = core.prepare(id) ?: return
        if (head) warm(s.url, s.cacheKey)
    }
}

fun MusicApp.networkKind(): NetworkKind {
    val cm = getSystemService(ConnectivityManager::class.java)
    val caps = cm.getNetworkCapabilities(cm.activeNetwork)
    return if (caps != null && caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) &&
        !caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) &&
        !caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)
    ) NetworkKind.CELLULAR else NetworkKind.WIFI
}
