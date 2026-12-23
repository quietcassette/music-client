@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.media.MediaCodec
import android.media.MediaDataSource
import android.media.MediaExtractor
import android.media.MediaFormat
import android.net.Uri
import androidx.media3.datasource.DataSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import uniffi.music_android.Moment
import uniffi.music_android.lineUp
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.coroutines.coroutineContext

/**
 * Where a song and a video line up, found by listening to both: small copies are downloaded, decoded to 8 kHz mono and compared in the
 * core, as on Windows. `null` = they do not match, or it could not be found out.
 */
suspend fun MusicApp.compare(song: String, video: String): List<Moment>? = coroutineScope {
    val a = async(Dispatchers.IO) { runCatching { samples(song) }.getOrNull() }
    val b = async(Dispatchers.IO) { runCatching { samples(video) }.getOrNull() }
    val x = a.await(); val y = b.await()
    if (x == null || y == null) null else withContext(Dispatchers.Default) { lineUp(x, y) }
}

private suspend fun MusicApp.samples(id: String): ByteArray {
    val src = core.sampleSource(id)
    if (src.url.startsWith("file:")) return decode(java.io.File(java.net.URI(src.url)).readBytes())
    val http = RangedDataSource()
    val data = ByteArrayOutputStream()
    try {
        http.open(DataSpec(Uri.parse(src.url)))
        val buf = ByteArray(64 * 1024)
        while (true) {
            coroutineContext.ensureActive()
            val n = http.read(buf, 0, buf.size)
            if (n < 0) break
            data.write(buf, 0, n)
        }
    } finally { http.close() }
    return decode(data.toByteArray())
}

private suspend fun decode(file: ByteArray): ByteArray {
    val ex = MediaExtractor()
    var codec: MediaCodec? = null
    try {
        ex.setDataSource(object : MediaDataSource() {
            override fun getSize() = file.size.toLong()
            override fun close() {}
            override fun readAt(at: Long, out: ByteArray, off: Int, len: Int): Int {
                if (at >= file.size) return -1
                val n = minOf(len.toLong(), file.size - at).toInt()
                System.arraycopy(file, at.toInt(), out, off, n)
                return n
            }
        })
        val track = (0 until ex.trackCount).first { ex.getTrackFormat(it).getString(MediaFormat.KEY_MIME)!!.startsWith("audio/") }
        val format = ex.getTrackFormat(track)
        ex.selectTrack(track)
        val c = MediaCodec.createDecoderByType(format.getString(MediaFormat.KEY_MIME)!!).also { codec = it }
        c.configure(format, null, null, 0)
        c.start()
        val info = MediaCodec.BufferInfo()
        val out = Downsampler()
        var rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE); var ch = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
        var fed = false
        while (true) {
            coroutineContext.ensureActive()
            if (!fed) {
                val i = c.dequeueInputBuffer(5_000)
                if (i >= 0) {
                    val n = ex.readSampleData(c.getInputBuffer(i)!!, 0)
                    if (n < 0) { c.queueInputBuffer(i, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM); fed = true } else { c.queueInputBuffer(i, 0, n, ex.sampleTime, 0); ex.advance() }
                }
            }
            val o = c.dequeueOutputBuffer(info, 5_000)
            if (o == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) { rate = c.outputFormat.getInteger(MediaFormat.KEY_SAMPLE_RATE); ch = c.outputFormat.getInteger(MediaFormat.KEY_CHANNEL_COUNT) }
            if (o >= 0) {
                c.getOutputBuffer(o)!!.let { it.position(info.offset); it.limit(info.offset + info.size); out.add(it, rate, ch) }
                c.releaseOutputBuffer(o, false)
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) return out.bytes()
            }
        }
    } finally {
        runCatching { codec?.stop() }; codec?.release(); ex.release()
    }
}

/** 16-bit sound of any rate to 8 kHz mono: the mean of the samples that fall into each step. */
class Downsampler {
    private val out = ByteArrayOutputStream()
    private var sum = 0L
    private var n = 0
    private var phase = 0L

    fun add(pcm: ByteBuffer, rate: Int, channels: Int) {
        val s = pcm.order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
        while (s.remaining() >= channels) {
            for (k in 0 until channels) sum += s.get()
            n += channels
            phase += RATE
            if (phase >= rate) {
                phase -= rate
                val v = (sum / n).toInt()
                out.write(v); out.write(v shr 8)
                sum = 0; n = 0
            }
        }
    }
    fun bytes(): ByteArray = out.toByteArray()
    private companion object { const val RATE = 8000 }
}
