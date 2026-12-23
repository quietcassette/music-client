package dev.music.client

import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.ProviderException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import uniffi.music_android.CredentialCipher
import uniffi.music_android.FfiException

/**
 * Seals the Rust core's credential blob with an AES-256-GCM key that lives in the Android Keystore and
 * can never be exported (REQUIREMENTS.md 6.5). Only ciphertext reaches disk (in noBackupFilesDir).
 *
 * Blob layout: [version=1][iv(12)][ciphertext+tag]. A missing, invalidated or mismatching key is
 * reported as [FfiException.CredentialKeyInvalid] so the UI asks for a session re-import.
 */
class KeystoreCipher(private val alias: String = "music.credentials.v1") : CredentialCipher {

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun createKey(): SecretKey {
        fun spec(strongBox: Boolean) = KeyGenParameterSpec.Builder(
            alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .apply { if (strongBox && Build.VERSION.SDK_INT >= 28) setIsStrongBoxBacked(true) }
            .build()
        val gen = javax.crypto.KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        if (Build.VERSION.SDK_INT >= 28) {
            try {
                gen.init(spec(true))
                return gen.generateKey()
            } catch (e: GeneralSecurityException) {
                // fall through to a TEE-backed key
            } catch (e: ProviderException) {
                // StrongBoxUnavailableException is a ProviderException: this device has no StrongBox
            }
        }
        gen.init(spec(false))
        return gen.generateKey()
    }

    /** Existing key, or a new one. An unusable stored key (UnrecoverableKeyException etc.) is replaced. */
    private fun keyForEncrypt(): SecretKey {
        val ks = keyStore()
        val existing = try {
            ks.getKey(alias, null) as? SecretKey
        } catch (e: GeneralSecurityException) {
            runCatching { ks.deleteEntry(alias) }
            null
        }
        return existing ?: createKey()
    }

    private fun sealOnce(plain: ByteArray): ByteArray {
        val c = Cipher.getInstance(TRANSFORM)
        c.init(Cipher.ENCRYPT_MODE, keyForEncrypt())
        return byteArrayOf(VERSION) + c.iv + c.doFinal(plain)
    }

    override fun encrypt(plain: ByteArray): ByteArray {
        try {
            return try {
                sealOnce(plain)
            } catch (e: KeyPermanentlyInvalidatedException) {
                // Re-import after an invalidated key (lock-screen reset): replace the key, then seal again.
                runCatching { keyStore().deleteEntry(alias) }
                sealOnce(plain)
            }
        } catch (e: GeneralSecurityException) {
            throw FfiException.Storage("keystore encrypt")
        } catch (e: ProviderException) {
            throw FfiException.Storage("keystore encrypt")
        }
    }

    override fun decrypt(sealed: ByteArray): ByteArray {
        if (sealed.size < 1 + IV_LEN + 16 || sealed[0] != VERSION) throw FfiException.CredentialKeyInvalid()
        try {
            val key = keyStore().getKey(alias, null) as? SecretKey ?: throw FfiException.CredentialKeyInvalid()
            val c = Cipher.getInstance(TRANSFORM)
            c.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 1, IV_LEN))
            return c.doFinal(sealed, 1 + IV_LEN, sealed.size - 1 - IV_LEN)
        } catch (e: FfiException) {
            throw e
        } catch (e: KeyPermanentlyInvalidatedException) {
            throw FfiException.CredentialKeyInvalid()
        } catch (e: AEADBadTagException) {
            throw FfiException.CredentialKeyInvalid() // tampered blob or a different key
        } catch (e: GeneralSecurityException) {
            throw FfiException.CredentialKeyInvalid() // UnrecoverableKey / invalid key after lock-screen reset
        } catch (e: ProviderException) {
            throw FfiException.CredentialKeyInvalid()
        }
    }

    companion object {
        private const val TRANSFORM = "AES/GCM/NoPadding"
        private const val IV_LEN = 12
        private const val VERSION: Byte = 1
    }
}
