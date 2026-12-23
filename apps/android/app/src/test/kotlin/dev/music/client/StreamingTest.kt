@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.HttpDataSource
import androidx.media3.datasource.TransferListener
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.IOException
import java.net.SocketTimeoutException

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class StreamingTest {
    private val file = ByteArray(2_600_000) { (it * 31 + it / 977).toByte() }
    private val asked = ArrayList<String>()

    /** Serves `file`; `fail(n)` may break the n-th request, before or after 1000 bytes. */
    private fun server(fail: (Int) -> IOException?) = { _: Int ->
        object : DataSource {
            var pos = 0; var end = 0; var broken: IOException? = null; var sent = 0; var u: Uri? = null
            override fun addTransferListener(l: TransferListener) {}
            override fun open(s: DataSpec): Long {
                asked += "${s.uri.host!!.substringBefore('.')} ${s.position}+${s.length}"
                broken = fail(asked.size); u = s.uri
                if (broken is HttpDataSource.InvalidResponseCodeException) throw broken!!
                pos = s.position.toInt(); end = (s.position + s.length).toInt()
                return s.length
            }
            override fun read(b: ByteArray, o: Int, n: Int): Int {
                if (broken != null && sent >= 1000) throw broken!!
                if (pos == end) return C.RESULT_END_OF_INPUT
                val k = minOf(n, end - pos, if (broken != null) 1000 else 50_000)
                System.arraycopy(file, pos, b, o, k); pos += k; sent += k
                return k
            }
            override fun getUri() = u
            override fun close() {}
        }
    }
    private val link = Uri.parse("https://rr1---sn-aaa.googlevideo.com/videoplayback?clen=${file.size}&mn=sn-aaa,sn-bbb&fvip=4")

    private fun readAll(d: DataSource, from: Long): ByteArray {
        assertEquals(file.size - from, d.open(DataSpec.Builder().setUri(link).setPosition(from).build()))
        val out = java.io.ByteArrayOutputStream(); val b = ByteArray(70_000)
        while (true) { val n = d.read(b, 0, b.size); if (n < 0) break; out.write(b, 0, n) }
        d.close()
        return out.toByteArray()
    }

    @Test fun aSilentServerIsLeftAndNothingIsLostOrRepeated() {
        val got = readAll(RangedDataSource(server { if (it == 2 || it == 4) SocketTimeoutException("Read timed out") else null }), 500)
        assertArrayEquals(file.copyOfRange(500, file.size), got)
        assertEquals(listOf("rr1---sn-aaa 500+1048576", "rr1---sn-aaa 1049076+1048576", "rr4---sn-bbb 1050076+1048576", "rr1---sn-aaa 2098652+501348", "rr4---sn-bbb 2099652+500348"), asked)
    }

    /** The first server takes the request and says nothing for a while; the second one answers. */
    @Test fun aSlowServerIsNotWaitedFor() {
        val closed = java.util.Collections.synchronizedList(ArrayList<String>())
        val plain = server { null }
        val slowFirst = { t: Int -> object : DataSource by plain(t) {
            val d = plain(t); var host = ""
            override fun open(s: DataSpec): Long { host = s.uri.host!!.substringBefore('-'); if (host == "rr1") Thread.sleep(900); return d.open(s) }
            override fun read(b: ByteArray, o: Int, n: Int) = d.read(b, o, n)
            override fun close() { closed += host }
        } }
        val from = file.size - 400_000L
        val d = RangedDataSource(slowFirst)
        val t = System.nanoTime()
        d.open(DataSpec.Builder().setUri(link).setPosition(from).build())
        val ms = (System.nanoTime() - t) / 1_000_000
        assertTrue("took $ms ms", ms in RangedDataSource.DOUBLE_AFTER - 20..700)
        d.close()
        assertArrayEquals(file.copyOfRange(from.toInt(), file.size), readAll(RangedDataSource(slowFirst), from))
        Thread.sleep(1_300)
        assertEquals("the late ones close themselves", 2, closed.count { it == "rr1" })
        // Leaving the song while it opens ends the wait at once.
        val never = RangedDataSource { object : DataSource by plain(0) { override fun open(s: DataSpec): Long { Thread.sleep(3_000); return 1 } } }
        var why: Throwable? = null
        val w = Thread { why = runCatching { never.open(DataSpec(link)) }.exceptionOrNull() }.apply { start() }
        Thread.sleep(400); w.interrupt(); w.join(500)
        assertTrue("$why", !w.isAlive && why is java.io.InterruptedIOException)
    }

    @Test fun aRefusalIsPassedOnAtOnceAndADeadConnectionInTheEnd() {
        val no = HttpDataSource.InvalidResponseCodeException(403, null, null, emptyMap(), DataSpec(link), ByteArray(0))
        assertThrows(HttpDataSource.InvalidResponseCodeException::class.java) { readAll(RangedDataSource(server { no }), 0) }
        assertEquals(1, asked.size)
        asked.clear()
        assertThrows(IOException::class.java) { readAll(RangedDataSource { Dead(asked) }, 0) }
        assertEquals(4, asked.size)
    }
}

private class Dead(val asked: MutableList<String>) : DataSource {
    override fun addTransferListener(l: TransferListener) {}
    override fun open(s: DataSpec): Long { asked += "x"; throw SocketTimeoutException() }
    override fun read(b: ByteArray, o: Int, n: Int) = -1
    override fun getUri(): Uri? = null
    override fun close() {}
}
