package dev.music.client

import java.io.File
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.music_android.AdvanceResult
import uniffi.music_android.AuthStatus
import uniffi.music_android.CredentialCipher
import uniffi.music_android.FfiException
import uniffi.music_android.MusicCore
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.PreviousResult
import uniffi.music_android.RepeatKind
import uniffi.music_android.Track
import uniffi.music_android.corePing

/**
 * Exercises the generated Kotlin bindings against the real Rust library (host build, x86_64) with a
 * Kotlin-implemented CredentialCipher. Proves the UniFFI contract and callbacks; the arm64 build of the
 * same crate is verified separately and on a device (see PROGRESS.md).
 */
class CoreBridgeTest {
    private class SoftCipher : CredentialCipher {
        var decrypts = 0
        private val key = SecretKeySpec(ByteArray(32) { it.toByte() }, "AES")
        override fun encrypt(plain: ByteArray): ByteArray {
            val c = Cipher.getInstance("AES/GCM/NoPadding"); val iv = ByteArray(12) { 7 }
            c.init(Cipher.ENCRYPT_MODE, key, GCMParameterSpec(128, iv)); return iv + c.doFinal(plain)
        }
        override fun decrypt(sealed: ByteArray): ByteArray {
            decrypts++
            try {
                val c = Cipher.getInstance("AES/GCM/NoPadding")
                c.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, 12))
                return c.doFinal(sealed, 12, sealed.size - 12)
            } catch (e: AEADBadTagException) { throw FfiException.CredentialKeyInvalid() }
        }
    }

    private fun dir(n: String) = File(System.getProperty("java.io.tmpdir"), "music-kt-$n-${System.nanoTime()}").apply { mkdirs() }
    private fun track(id: String) = Track(id, "T $id", 200u, "A", null, null, null, null)

    @Test fun nativeLibraryLoadsAndAnswers() {
        assertTrue(corePing().startsWith("music_core ok"))
    }

    @Test fun queueSessionRoundTripThroughKotlin() {
        val d = dir("q")
        val c1 = MusicCore.open(d.absolutePath, SoftCipher())
        assertEquals(AuthStatus.NO_SESSION, c1.authStatus())
        val cur = c1.playTracks(listOf(track("a"), track("b"), track("c")), 1u, PlaybackCtx.Album("alb"))!!
        val v = c1.queueView()
        assertEquals(3, v.items.size)
        assertEquals(cur, v.currentEntry)
        assertTrue(c1.next() is AdvanceResult.Play)
        assertTrue(c1.previous(1000u) is PreviousResult.Play)
        c1.setRepeat(RepeatKind.ALL)
        c1.saveSession(42_000u)
        c1.close()

        val c2 = MusicCore.open(d.absolutePath, SoftCipher())
        assertTrue(c2.wasSessionRestored())
        val r = c2.queueView()
        assertEquals(3, r.items.size)
        assertEquals(42_000uL, r.positionMs)
        assertEquals(RepeatKind.ALL, r.repeat)
        d.deleteRecursively()
    }

    @Test fun duplicateTracksAreDistinctEntries() {
        val d = dir("d")
        val c = MusicCore.open(d.absolutePath, SoftCipher())
        val a = c.addToQueue(track("x")); val b = c.addToQueue(track("x"))
        assertNotEquals(a, b)
        d.deleteRecursively()
    }

    @Test fun unauthenticatedMutationThrowsTypedException() {
        val d = dir("u")
        val c = MusicCore.open(d.absolutePath, SoftCipher())
        try { c.createPlaylist("x"); throw AssertionError("expected NotAuthenticated") } catch (e: FfiException.NotAuthenticated) {}
        d.deleteRecursively()
    }

    @Test fun invalidatedKeyDoesNotBrickTheCore() {
        // 6.5: a credentials blob the Keystore cipher rejects (key reset / tampered) must open as "no session"
        // so the UI can ask for a re-import, never fail the whole app.
        val d = dir("k")
        File(d, "credentials.bin").writeBytes(ByteArray(64) { 1 })
        val cipher = SoftCipher()
        val c = MusicCore.open(d.absolutePath, cipher)
        assertTrue("decrypt callback must cross the FFI", cipher.decrypts > 0)
        assertTrue(c.authStatus() == AuthStatus.NO_SESSION || c.authStatus() == AuthStatus.INVALID_OR_EXPIRED)
        d.deleteRecursively()
    }
}
