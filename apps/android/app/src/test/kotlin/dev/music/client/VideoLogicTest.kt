package dev.music.client

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.music_android.Moment
import uniffi.music_android.lineUp
import uniffi.music_android.songTime
import uniffi.music_android.videoTime
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.sin
import kotlin.random.Random

class VideoLogicTest {
    private val w = 96
    private val h = 54

    /** A grey picture in columns `x0` until `x1` and rows `y0` until `y1`, black elsewhere. */
    private fun frame(x0: Int, y0: Int, x1: Int, y1: Int) = IntArray(w * h) { if (it % w in x0 until x1 && it / w in y0 until y1) 0x808080 else 0 }

    @Test fun barsAreTrimmedOnceTheyStayAndPictureIsNeverCutOff() {
        val b = Bars()
        repeat(Bars.HOLD - 1) { assertFalse(b.add(frame(12, 0, 84, 54), w, h)) }
        assertTrue("4:3 inside 16:9", b.add(frame(12, 0, 84, 54), w, h))
        assertArrayEquals(floatArrayOf(.125f, 0f, .75f, 1f), b.part, .001f)
        assertTrue("wider picture shows at once", b.add(frame(0, 7, 96, 47), w, h))
        assertEquals(1f, b.part[2], .001f)
        repeat(Bars.HOLD * 2) { b.add(frame(0, 7, 96, 47), w, h) }
        assertArrayEquals(floatArrayOf(0f, 7f / 54, 1f, 40f / 54), b.part, .001f)
    }

    @Test fun darkScenesSayNothing() {
        val b = Bars()
        repeat(60) { b.add(frame(40, 20, 50, 30), w, h); b.add(IntArray(w * h), w, h) }
        assertArrayEquals(Bars.FULL, b.part, 0f)
    }

    /** Music-like stereo sound at 48 kHz: a new chord every 180 to 420 ms. */
    private fun tune(seed: Int, secs: Int): ShortArray {
        val r = Random(seed); val out = ShortArray(secs * 48_000); var i = 0
        while (i < out.size) {
            val len = 48 * r.nextInt(180, 420); val f = List(3) { 220 * Math.pow(2.0, r.nextInt(40) / 12.0) }
            for (k in 0 until minOf(len, out.size - i)) { val t = k / 48_000.0; out[i + k] = (f.sumOf { sin(2 * Math.PI * it * t) } * Math.exp(-4 * t) * 5000).toInt().toShort() }
            i += len
        }
        return out
    }
    private fun pcm(mono: ShortArray): ByteArray {
        val b = ByteBuffer.allocate(mono.size * 4).order(ByteOrder.LITTLE_ENDIAN); for (s in mono) { b.putShort(s); b.putShort(s) }; b.flip()
        return Downsampler().also { it.add(b, 48_000, 2) }.bytes()
    }

    @Test fun aVideoWithAnIntroIsLinedUpWithItsSong() {
        val song = tune(1, 60); val video = tune(9, 7) + song
        val a = pcm(song); assertEquals(60 * 8000 * 2, a.size)
        val map = lineUp(a, pcm(video))!!
        assertTrue("7 s intro, got $map", abs(videoTime(map, 30_000) - 37_000) < 60)
        assertTrue(abs(songTime(map, 37_000) - 30_000) < 60)
        assertNull("another song", lineUp(a, pcm(tune(5, 60))))
        assertEquals(1234L, songTime(listOf(Moment(0, 0)), 1234))
    }

    @Test fun foldersWithMusicAreFoundAndMessagesLeftOut() {
        assertEquals("/storage/emulated/0/Music", topFolder("/storage/emulated/0/Music/Styx/a.mp3"))
        assertEquals("/storage/1A2B-3C4D/Albums", topFolder("/storage/1A2B-3C4D/Albums/a.mp3"))
        assertEquals(null, topFolder("/storage/emulated/0/a.mp3"))
        val l = listOf("Music", "WhatsApp", "Download", "Ringtones").map { MusicFolder("/storage/emulated/0/$it", it, 1) }
        assertEquals(listOf("Music", "Download"), likelyMusic(l).map { it.name })
    }
}
