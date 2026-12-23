package dev.music.client

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.util.Base64
import coil3.SingletonImageLoader
import coil3.request.CachePolicy
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File
import java.io.FileNotFoundException
import java.security.MessageDigest
import java.security.SecureRandom
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Covers for the lists in Android Auto, which opens pictures only from the phone and never from the web. Any app may ask, so each address
 * carries a signature made with a key of this installation: nobody can have other addresses fetched, or guess the covers of a library.
 */
class Covers : ContentProvider() {
    override fun onCreate() = true
    override fun getType(uri: Uri) = "image/jpeg"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val c = context ?: throw FileNotFoundException()
        val address = if (mode == "r") read(c, uri) else null
        if (address == null) throw FileNotFoundException()
        val dir = File(c.cacheDir, "car-covers")
        val f = File(dir, hex(MessageDigest.getInstance("SHA-256").digest(address.toByteArray())))
        if (!f.isFile) {
            val b = load(c, address) ?: throw FileNotFoundException()
            dir.mkdirs()
            val part = File.createTempFile("new", null, dir)
            part.outputStream().use { b.compress(Bitmap.CompressFormat.JPEG, 85, it) }
            if (!part.renameTo(f)) part.delete()
            tidy(dir)
        }
        return ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_ONLY)
    }

    /** Through the app's one image loader, which also knows the covers of own files and books. */
    private fun load(c: Context, address: String): Bitmap? = runBlocking {
        val r = ImageRequest.Builder(c).data(address).size(SIZE).allowHardware(false).memoryCachePolicy(CachePolicy.DISABLED).build()
        (withTimeoutOrNull(WAIT_MS) { SingletonImageLoader.get(c).execute(r) } as? SuccessResult)?.image?.toBitmap()
    }

    private fun tidy(dir: File) {
        val all = dir.listFiles().orEmpty()
        if (all.size > KEEP) all.sortedBy { it.lastModified() }.take(all.size - KEEP * 3 / 4).forEach { it.delete() }
    }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, order: String?) = null
    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0

    companion object {
        private const val SIZE = 400
        private const val KEEP = 400
        private const val WAIT_MS = 10_000L
        private const val FLAGS = Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING

        private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }

        @Volatile private var key: ByteArray? = null
        private fun key(c: Context): ByteArray = key ?: synchronized(this) {
            val p = c.app.prefs
            key ?: (p.getString("covers_key", null)?.let { Base64.decode(it, FLAGS) }
                ?: ByteArray(32).also { SecureRandom().nextBytes(it); p.edit().putString("covers_key", Base64.encodeToString(it, FLAGS)).apply() }).also { key = it }
        }
        private fun sign(c: Context, address: String): String =
            hex(Mac.getInstance("HmacSHA256").apply { init(SecretKeySpec(key(c), "HmacSHA256")) }.doFinal(address.toByteArray()))

        /** What to hand to the car for this cover. */
        fun uri(c: Context, address: String?): Uri? {
            if (address == null || !(isLocal(address) || isBook(address) || address.startsWith("https://"))) return null
            return Uri.Builder().scheme("content").authority("${c.packageName}.covers")
                .appendPath(sign(c, address)).appendPath(Base64.encodeToString(address.toByteArray(), FLAGS)).build()
        }
        private fun read(c: Context, uri: Uri): String? {
            val (sign, at) = uri.pathSegments.takeIf { it.size == 2 } ?: return null
            val address = runCatching { String(Base64.decode(at, FLAGS)) }.getOrNull() ?: return null
            return address.takeIf { MessageDigest.isEqual(sign(c, it).toByteArray(), sign.toByteArray()) }
        }
    }
}
