@file:OptIn(androidx.media3.common.util.UnstableApi::class)

package dev.music.client

import android.app.Application
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.ApplicationInfo
import android.os.Looper
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import coil3.disk.DiskCache
import coil3.memory.MemoryCache
import coil3.request.crossfade
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import androidx.media3.common.util.UnstableApi
import androidx.media3.database.StandaloneDatabaseProvider
import androidx.media3.datasource.cache.LeastRecentlyUsedCacheEvictor
import androidx.media3.datasource.cache.SimpleCache
import java.io.File
import okio.Path.Companion.toOkioPath
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.music_android.MusicCore
import uniffi.music_android.QueueView

/**
 * Process-wide owner of the single [MusicCore] (queue authority, auth, library), the single Media3
 * [SimpleCache] and the single Coil [ImageLoader]. The service and the UI share them; there is no second
 * queue, cache or image loader.
 *
 * Cold start: the core (SQLite, tokio runtime, RustyPipe build, Keystore decrypt) is opened ONLY on a
 * background thread. [warmUp] starts that open early; everything that needs the core runs on `Dispatchers.IO`.
 * Nothing the service needs to become ready (player, session, notification) depends on it: the cache cap
 * lives in plain SharedPreferences, not in the core's SQLite.
 */
open class MusicApp : Application(), SingletonImageLoader.Factory {
    private val bg = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** Small UI/service prefs that must be readable on the main thread without the core. */
    val prefs: SharedPreferences by lazy { getSharedPreferences("ui", MODE_PRIVATE) }

    override fun onCreate() {
        super.onCreate()
        instance = this
    }

    /** Tests on a PC have no Android Keystore. */
    protected open fun cipher(): uniffi.music_android.CredentialCipher = KeystoreCipher()

    /** Tests on a PC have no decoders. */
    @UnstableApi open fun renderers(): androidx.media3.exoplayer.RenderersFactory = androidx.media3.exoplayer.DefaultRenderersFactory(this)

    private val coreLazy = lazy {
        val dir = File(noBackupFilesDir, "music").apply { mkdirs() }
        MusicCore.open(dir.absolutePath, cipher())
    }

    /** Start opening the core on a background thread (idempotent; the lazy is synchronized). */
    fun warmUp() { if (!coreLazy.isInitialized()) bg.launch { runCatching { coreLazy.value } } }

    /** True once the core is open (used to avoid opening it just to persist on shutdown). */
    val coreReady: Boolean get() = coreLazy.isInitialized()

    /** Blocking: call only from a background thread. Debug builds fail fast if the main thread calls it. */
    val core: MusicCore
        get() {
            if (!coreLazy.isInitialized() && Looper.myLooper() == Looper.getMainLooper()) {
                val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
                check(!debuggable) { "MusicCore opened on the main thread" }
            }
            return coreLazy.value
        }

    /** Run [block] on a background thread (survives service/activity teardown; used for final persists). */
    fun launchBg(block: suspend () -> Unit) { bg.launch { block() } }

    private val _queue = MutableStateFlow<QueueView?>(null)
    val queue: StateFlow<QueueView?> get() = _queue
    /** Background thread only. */
    fun refreshQueue() { _queue.value = core.queueView(); parked.value = core.parkedTrack() }
    /** A song was liked, or not any more: on a page of the app, or in the car. */
    val likesChanged = kotlinx.coroutines.flow.MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    /** The song that waits while a book plays. */
    val parked = MutableStateFlow<uniffi.music_android.Track?>(null)
    /** Same, from any thread (main-thread callers must use this). */
    fun refreshQueueBg() { bg.launch { runCatching { refreshQueue() } } }

    /** The video in place of the song, if any. Written by the playback side only. */
    val video = MutableStateFlow<VideoState>(VideoState.Off)

    /** The user's own book server: the beginning of its addresses, and the header it wants. Only in memory. */
    @Volatile var bookKey: Pair<String, String>? = null
    val booksChanged = kotlinx.coroutines.flow.MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val sleep = MutableStateFlow<Sleep?>(null)
    val updates by lazy { Updates(this) }
    /** How fast books are read on this phone. Songs are not affected. */
    var bookSpeed: Float
        get() = prefs.getFloat("book_speed", 1f)
        set(v) { prefs.edit().putFloat("book_speed", v).apply() }
    /** Background thread only: the picture behind an address that is not on the web. */
    fun ownPicture(address: String): ByteArray? = if (isBook(address)) core.bookCover(address) else core.localCover(address)

    private val _errors = MutableStateFlow<String?>(null)
    /** Latest non-blocking user-facing message (shown as a snackbar, then cleared). */
    val errors: StateFlow<String?> get() = _errors
    fun postError(msg: String) { _errors.value = msg }
    fun clearError() { _errors.value = null }

    var cacheMb: Long
        get() = prefs.getLong(PREF_CACHE_MB, DEFAULT_CACHE_MB)
        set(v) { prefs.edit().putLong(PREF_CACHE_MB, v).apply() }

    @get:UnstableApi
    val mediaCache: SimpleCache by lazy {
        SimpleCache(
            File(cacheDir, "media3"),
            LeastRecentlyUsedCacheEvictor(cacheMb * 1024 * 1024),
            StandaloneDatabaseProvider(this),
        )
    }

    /** The one shared Coil loader (25.9): 100 MB disk cache, bounded memory cache; sizes are set per request. */
    override fun newImageLoader(context: PlatformContext): ImageLoader =
        ImageLoader.Builder(context)
            .memoryCache { MemoryCache.Builder().maxSizePercent(context, 0.08).build() }
            .diskCache {
                DiskCache.Builder().directory(File(cacheDir, "coil").toOkioPath()).maxSizeBytes(IMAGE_DISK_BYTES).build()
            }
            .components { ownCovers() }
            .crossfade(180) // not for pictures that are still in memory
            .build()

    companion object {
        const val PREF_CACHE_MB = "cache_mb"
        const val DEFAULT_CACHE_MB = 512L
        const val IMAGE_DISK_BYTES = 100L * 1024 * 1024
        lateinit var instance: MusicApp
            private set
    }
}

val Context.app: MusicApp get() = applicationContext as MusicApp
