package dev.music.client

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.provider.MediaStore
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.background
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items as gridItems
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Shuffle
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.decode.DataSource
import coil3.decode.ImageSource
import coil3.fetch.FetchResult
import coil3.fetch.Fetcher
import coil3.fetch.SourceFetchResult
import coil3.request.Options
import okio.Buffer
import uniffi.music_android.Item
import uniffi.music_android.LocalFolderView
import uniffi.music_android.PlaybackCtx
import java.io.File

/* Local files: the music on this phone. A place of its own; albums, artists, playlists and the player are the same as everywhere. */

fun isLocal(id: String?) = id != null && id.startsWith("local:")

val AUDIO_PERMISSION: String = if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_AUDIO else Manifest.permission.READ_EXTERNAL_STORAGE
fun mayReadAudio(c: Context) = ContextCompat.checkSelfPermission(c, AUDIO_PERMISSION) == PackageManager.PERMISSION_GRANTED

/** A folder at the top of the phone's storage (or of a memory card) with music in it. */
data class MusicFolder(val path: String, val name: String, val songs: Int)

private val NOT_MUSIC = setOf("ringtones", "notifications", "alarms", "recordings", "whatsapp", "telegram", "android", "podcasts", "audiobooks", "dcim", "movies", "pictures")

/** `/storage/emulated/0/Music/Styx/a.mp3` -> `/storage/emulated/0/Music`. Files lying directly in the storage have no folder to choose. */
fun topFolder(path: String): String? {
    val p = path.split('/').filter { it.isNotEmpty() }
    if (p.size < 3 || p[0] != "storage") return null
    val root = if (p[1] == "emulated") 3 else 2
    return if (p.size > root + 1) "/" + p.take(root + 1).joinToString("/") else null
}

/** What Android knows about audio files, by top folder. */
@Suppress("DEPRECATION") // the path is what the core works with
fun musicFolders(c: Context): List<MusicFolder> {
    val n = LinkedHashMap<String, Int>()
    runCatching {
        c.contentResolver.query(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, arrayOf(MediaStore.Audio.Media.DATA), null, null, null)?.use { q ->
            while (q.moveToNext()) q.getString(0)?.let(::topFolder)?.let { n.merge(it, 1, Int::plus) }
        }
    }
    return n.map { MusicFolder(it.key, File(it.key).name, it.value) }.sortedByDescending { it.songs }
}
/** Chosen by itself the first time: everything but sounds, messages and recordings. */
fun likelyMusic(l: List<MusicFolder>) = l.filter { it.name.lowercase() !in NOT_MUSIC }

/** The address of an own file's cover, for the image loader. */
data class OwnCover(val address: String)

/** Covers of own files come from the core. */
class OwnCoverFetcher(private val data: OwnCover, private val options: Options) : Fetcher {
    override suspend fun fetch(): FetchResult? {
        val b = options.context.app.ownPicture(data.address) ?: return null
        return SourceFetchResult(ImageSource(Buffer().write(b), options.fileSystem), null, DataSource.DISK)
    }
}
fun coil3.ComponentRegistry.Builder.ownCovers() = this
    .add(coil3.map.Mapper<String, OwnCover> { data, _ -> if (isLocal(data) || isBook(data)) OwnCover(data) else null })
    .add(coil3.key.Keyer<OwnCover> { data, _ -> data.address })
    .add(Fetcher.Factory<OwnCover> { data, options, _ -> OwnCoverFetcher(data, options) })

fun songs(n: Number) = if (n.toLong() == 1L) "1 song" else "$n songs"

enum class LocalTab(val label: String) { Albums("Albums"), Artists("Artists"), Songs("Songs"), Folders("Folders"), Playlists("Playlists") }

@Composable
fun LocalPage() {
    val vm = LocalVm.current
    val ctx = LocalContext.current
    val s by vm.localStatus.collectAsStateWithLifecycle()
    var allowed by remember { mutableStateOf(mayReadAudio(ctx)) }
    var tab by rememberSaveable { mutableStateOf(LocalTab.Albums) }
    var choosing by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok -> allowed = ok; if (ok) vm.findMusic() else vm.postMessage("Without this permission the app cannot see your music files.") }
    LaunchedEffect(allowed) { if (allowed) vm.lookForFiles() }

    Column(Modifier.fillMaxSize()) {
        PageHead("Local files") {
            if (s.songs > 0u) Ib(Icons.Rounded.Shuffle, "Shuffle all") { vm.shuffleLocal() }
            if (allowed) Ib(Icons.Rounded.Tune, "Folders") { choosing = true }
        }
        if (!allowed) return@Column Intro("Play the music on this phone", "Albums, artists and covers are sorted out by themselves. Your files are only read, never changed.", "Allow access to music") { ask.launch(AUDIO_PERMISSION) }
        if (s.songs == 0u && !s.scanning) return@Column Intro("No music found yet", "Copy songs to the Music folder of this phone, or choose where they are.", "Choose folders") { choosing = true }
        Tabs(LocalTab.entries.map { it to it.label }, tab, Modifier.padding(horizontal = Ui.gut)) { tab = it }
        if (s.scanning) Line("Reading your files… ${s.done}", Ui.t4, Modifier.padding(horizontal = Ui.gut, vertical = 6.dp))
        Box(Modifier.fillMaxSize().appear(tab)) { when (tab) {
            LocalTab.Albums -> {
                val l by vm.localAlbums.collectAsStateWithLifecycle()
                Cards(l, { listOf(it.title, it.artistName) }, "an album") { a -> Card(a.title, listOfNotNull(a.artistName, a.year?.toString()).joinToString(" · "), a.coverUrl, modifier = Modifier) { vm.push(Dest.AlbumDetail(a.id)) } }
            }
            LocalTab.Artists -> {
                val l by vm.localArtists.collectAsStateWithLifecycle()
                Cards(l, { listOf(it.name) }, "an artist") { a -> Card(a.name, "", a.avatarUrl, round = true, modifier = Modifier) { vm.push(Dest.ArtistDetail(a.id)) } }
            }
            LocalTab.Songs -> { val l by vm.localTracks.collectAsStateWithLifecycle(); Songs(l, PlaybackCtx.Collection("local"), "No songs yet.") }
            LocalTab.Folders -> Folders()
            LocalTab.Playlists -> Lists()
        } }
    }
    if (choosing) FolderSheet { choosing = false }
}

@Composable
private fun Intro(title: String, text: String, action: String, onAction: () -> Unit) = Column(Modifier.padding(horizontal = Ui.gut, vertical = 20.dp), Arrangement.spacedBy(12.dp)) {
    Line(title, Ui.t2, lines = 2); Line(text, Ui.t4, lines = 5); Btn(action, main = true, onClick = onAction)
}

@Composable
private fun <T> Cards(all: List<T>, words: (T) -> List<String>, what: String, card: @Composable (T) -> Unit) {
    var filter by rememberSaveable(what) { mutableStateOf("") }
    val f = filter.trim()
    val l = if (f.isEmpty()) all else all.filter { x -> f.split(' ').all { w -> words(x).any { it.contains(w, ignoreCase = true) } } }
    LazyVerticalGrid(
        GridCells.Adaptive(148.dp), Modifier.fillMaxSize(), contentPadding = PaddingValues(start = Ui.gut, end = Ui.gut, top = 12.dp, bottom = 24.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        if (all.size > 12) item(span = { GridItemSpan(maxLineSpan) }) { Field(filter, "Find $what") { filter = it } }
        gridItems(l) { card(it) }
    }
}

@Composable
private fun Folders() {
    val vm = LocalVm.current
    val s by vm.localStatus.collectAsStateWithLifecycle()
    var path by rememberSaveable { mutableStateOf<String?>(null) }
    var v by remember { mutableStateOf<LocalFolderView?>(null) }
    LaunchedEffect(path, s) { v = vm.localFolder(path) ?: vm.localFolder(null).also { path = null } }
    androidx.activity.compose.BackHandler(path != null) { path = v?.up }
    val f = v ?: return
    LazyColumn(Modifier.fillMaxSize().appear(f.path), contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp)) {
        if (path != null) item {
            Row(Modifier.fillMaxWidth().padding(start = 8.dp, end = 10.dp), Arrangement.spacedBy(2.dp), Alignment.CenterVertically) {
                Ib(Icons.AutoMirrored.Rounded.ArrowBack, "Up one folder", tint = Ui.ink) { path = f.up }
                Line(f.name, Ui.t2, Modifier.weight(1f))
                Ib(Icons.Rounded.Shuffle, "Shuffle") { vm.playBelow(f.path, shuffle = true) }
                Btn("Play", main = true, icon = Icons.Rounded.PlayArrow) { vm.playBelow(f.path) }
            }
        }
        itemsIndexed(f.folders, key = { _, d -> d.path }) { _, d ->
            Row(Modifier.fillMaxWidth().clickable { path = d.path }.padding(start = Ui.gut, end = 6.dp).height(62.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(48.dp).clip(Ui.rs).background(Ui.tone), contentAlignment = Alignment.Center) { Icon(Icons.Rounded.Folder, null, Modifier.size(22.dp), tint = Ui.ink2) }
                Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(d.name, Ui.t3); Line(songs(d.songs.toInt()), Ui.t4) }
                Ib(Icons.Rounded.PlayArrow, "Play ${d.name}") { vm.playBelow(d.path) }
            }
        }
        itemsIndexed(f.tracks) { i, t -> TrackRow(t) { vm.play(f.tracks, i, PlaybackCtx.Collection("local")) } }
    }
}

@Composable
private fun Lists() {
    val vm = LocalVm.current
    val lists by vm.localLists.collectAsStateWithLifecycle()
    val liked by vm.localLiked.collectAsStateWithLifecycle()
    var naming by remember { mutableStateOf(false) }
    LazyVerticalGrid(
        GridCells.Adaptive(148.dp), Modifier.fillMaxSize(), contentPadding = PaddingValues(start = Ui.gut, end = Ui.gut, top = 12.dp, bottom = 24.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        item(span = { GridItemSpan(maxLineSpan) }) { Row { Btn("New playlist", icon = Icons.Rounded.Add) { naming = true } } }
        item { Card("Liked songs", songs(liked.size), null, liked = true, modifier = Modifier) { vm.push(Dest.PlaylistDetail(LOCAL_LIKED)) } }
        gridItems(lists, key = { it.id }) { ItemCard(Item.List(it), Modifier) }
        if (lists.isEmpty()) item(span = { GridItemSpan(maxLineSpan) }) { Line("Playlists of your own files stay on this phone. Add songs from their menu.", Ui.t4, lines = 3) }
    }
    if (naming) NameSheet("New playlist", "", { naming = false }) { vm.createLocalList(it) }
}
const val LOCAL_LIKED = "local:pl:liked"

/** Which folders are shown. The files themselves are never touched. */
@Composable
private fun FolderSheet(onClose: () -> Unit) {
    val vm = LocalVm.current
    val ctx = LocalContext.current
    val s by vm.localStatus.collectAsStateWithLifecycle()
    val all = remember { musicFolders(ctx) }
    var on by remember { mutableStateOf(s.roots.toSet()) }
    val paths = (all.map { it.path } + on).distinct()
    Sheet({ onClose(); if (on != s.roots.toSet()) vm.setFolders(on.toList()) }) { leave ->
        Line("Folders with music", Ui.t2, Modifier.padding(horizontal = Ui.gut, vertical = 6.dp))
        if (paths.isEmpty()) Note("Android knows of no music files on this phone yet. Copy some over, then come back.")
        paths.forEach { p ->
            val f = all.firstOrNull { it.path == p }
            val label = File(p).name + (f?.let { " (${it.songs})" } ?: "")
            MenuRow(label, Icons.Rounded.Folder, end = { Toggle(p in on) { on = if (it) on + p else on - p } }) { on = if (p in on) on - p else on + p }
        }
        Row(Modifier.padding(horizontal = Ui.gut, vertical = 12.dp), Arrangement.spacedBy(8.dp)) { Btn("Look for new songs") { if (on == s.roots.toSet()) vm.setFolders(on.toList()); leave() } }
    }
}
