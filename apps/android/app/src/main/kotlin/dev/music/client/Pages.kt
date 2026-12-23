package dev.music.client

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items as gridItems
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.LibraryAdd
import androidx.compose.material.icons.rounded.LibraryAddCheck
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Share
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import uniffi.music_android.Album
import uniffi.music_android.Playlist
import uniffi.music_android.Mix
import uniffi.music_android.Home
import uniffi.music_android.AuthStatus
import uniffi.music_android.Item
import uniffi.music_android.PlaybackCtx
import uniffi.music_android.Shelf
import uniffi.music_android.Track
import java.util.Calendar

private val BOTTOM = PaddingValues(bottom = 24.dp)

/** Anything a shelf can hold, as a card. */
@Composable
fun ItemCard(i: Item, modifier: Modifier = Modifier.size(width = 148.dp, height = 206.dp)) {
    val vm = LocalVm.current
    when (i) {
        is Item.Song -> Card(i.track.title, i.track.artistName, i.track.coverUrl, modifier = modifier, onLong = { vm.openMenu(i.track) }) { vm.playSong(i.track) }
        is Item.Record -> Card(i.album.title, i.album.artistName, i.album.coverUrl, modifier = modifier) { vm.push(Dest.AlbumDetail(i.album.id)) }
        is Item.Person -> Card(i.artist.name, "", i.artist.avatarUrl, round = true, modifier = modifier) { vm.push(Dest.ArtistDetail(i.artist.id)) }
        is Item.List -> Card(i.playlist.title, i.playlist.trackCount?.let { songs(it.toLong()) } ?: "Playlist", i.playlist.thumbnailUrl, modifier = modifier) { vm.push(Dest.PlaylistDetail(i.playlist.id, i.playlist.title, i.playlist.thumbnailUrl)) }
    }
}

private fun LazyListScope.shelf(s: Shelf) {
    item(key = "h:" + s.title) { SectionTitle(s.title) }
    item(key = "s:" + s.title) { Shelf(s.items) { ItemCard(it) } }
}

// ---- Home ---------------------------------------------------------------------------------------------

private fun greeting(): String = when (Calendar.getInstance().get(Calendar.HOUR_OF_DAY)) { in 5..11 -> "Good morning"; in 12..17 -> "Good afternoon"; else -> "Good evening" }


enum class HomeTab(val label: String) { You("For you"), Playlists("Playlists"), Albums("Albums"), History("History"), Moods("Moods") }

/** The same page as on Windows. What it shows is made from the listener's playlists, likes and plays (`music_core::home`). */
@Composable
fun HomePage() {
    val vm = LocalVm.current
    val home by vm.home.collectAsStateWithLifecycle()
    val recent by vm.recent.collectAsStateWithLifecycle()
    val playlists by vm.playlists.collectAsStateWithLifecycle()
    val saved by vm.albums.collectAsStateWithLifecycle()
    val moods by vm.moods.collectAsStateWithLifecycle()
    var tab by rememberSaveable { mutableStateOf(HomeTab.You) }
    // Albums played lately count as one's own, as on Windows.
    val albums = remember(saved, recent) {
        (saved + recent.map { it.track }.filter { it.albumId != null && it.albumTitle != null }.map { Album(it.albumId!!, null, it.albumTitle!!, it.artistName, it.artistId, null, it.coverUrl) }).distinctBy { it.id }
    }
    Column(Modifier.fillMaxSize()) {
        PageHead(greeting()) {
            Ib(Icons.Rounded.Refresh, "Refresh") { vm.refreshLibrary(true); vm.loadHome(true) }
            Ib(Icons.Rounded.Settings, "Settings") { vm.push(Dest.Settings) }
        }
        Tabs(HomeTab.entries.filter { it != HomeTab.Moods || moods.isNotEmpty() }.map { it to it.label }, tab, Modifier.padding(horizontal = Ui.gut)) { tab = it }
        Box(Modifier.fillMaxSize().appear(tab)) { when (tab) {
            HomeTab.You -> ForYou(home, recent.map { it.track }, albums, playlists) { tab = it }
            HomeTab.Playlists -> if (playlists.isEmpty()) Note("No playlists here yet.") else Grid { gridItems(playlists, key = { it.id }) { ItemCard(Item.List(it), Modifier) } }
            HomeTab.Albums -> if (albums.isEmpty()) Note("No albums here yet.") else Grid { gridItems(albums, key = { it.id }) { ItemCard(Item.Record(it), Modifier) } }
            HomeTab.History -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp)) {
                if (recent.isEmpty()) item { Note("No listening history yet.") }
                itemsIndexed(recent) { _, h -> TrackRow(h.track, sub = listOfNotNull(h.track.artistName, h.playedLabel).joinToString(" · ")) { vm.playSong(h.track) } }
            }
            HomeTab.Moods -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 16.dp, bottom = 24.dp)) {
                item { MoodButtons(moods.filter { it.isMood }) }
            }
        } }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MoodButtons(l: List<uniffi.music_android.Mood>) {
    val vm = LocalVm.current
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = Ui.gut), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) { l.forEach { m -> Btn(m.name) { vm.push(Dest.MoodDetail(m.id, m.name)) } } }
}

@Composable
private fun ForYou(home: Home?, played: List<Track>, albums: List<Album>, playlists: List<Playlist>, go: (HomeTab) -> Unit) {
    val vm = LocalVm.current
    val auth by vm.auth.collectAsStateWithLifecycle()
    val book by vm.lastBook.collectAsStateWithLifecycle()
    val playing = bookOf(vm.queue.collectAsStateWithLifecycle().value?.current()?.id)?.first
    val last = played.firstOrNull { it.albumId != null && it.albumTitle != null }
    val lead = home?.mixes?.firstOrNull()
    val shelves = home?.shelves.orEmpty()
    fun open(m: Mix) = vm.push(Dest.PlaylistDetail(m.id, m.title, m.coverUrl))
    LazyColumn(Modifier.fillMaxSize().arrive(home != null), contentPadding = BOTTOM) {
        if (auth != AuthStatus.AUTHENTICATED && auth != AuthStatus.VALIDATING) item {
            Note(if (auth == AuthStatus.INVALID_OR_EXPIRED) "Your sign-in has expired." else "Sign in to play all songs and see your library.", "Sign in with Google") { vm.push(Dest.GoogleSignIn) }
        }
        book?.takeIf { it.id != playing }?.let { b -> item(key = "book") { ContinueBook(b) } }
        if (last != null) item {
            Lead("Pick up where you left off", last.albumTitle!!, last.artistName, last.coverUrl, onOpen = { vm.push(Dest.AlbumDetail(last.albumId!!)) }) {
                PlayShuffle(true, { vm.playAlbum(last.albumId!!) }, { vm.playAlbum(last.albumId!!, shuffle = true) })
            }
        } else if (lead != null) item {
            Lead("Made for you", lead.title, lead.sub, lead.coverUrl, onOpen = { open(lead) }) { PlayShuffle(true, { vm.playPlaylist(lead.id) }, { vm.playPlaylist(lead.id, shuffle = true) }) }
        }
        if (home == null) { item { Wait() }; return@LazyColumn }
        if (home.picks.isNotEmpty()) {
            item { SectionTitle("Quick picks", "Play all") { vm.play(home.picks, 0, PlaybackCtx.Collection("home:quick")) } }
            item { Picks(home.picks) }
        }
        if (home.again.isNotEmpty()) {
            item { SectionTitle("Listen again") }
            item { Shelf(home.again) { ItemCard(Item.Song(it)) } }
        }
        if (home.mixes.isNotEmpty()) {
            item { SectionTitle("Mixed for you") }
            item { Shelf(if (last == null) home.mixes.drop(1) else home.mixes) { m -> Card(m.title, m.sub, m.coverUrl, modifier = Modifier.size(width = 148.dp, height = 206.dp)) { open(m) } } }
        }
        if (home.fresh.isNotEmpty()) {
            item { SectionTitle("Recommended for you", "Play all") { vm.play(home.fresh, 0, PlaybackCtx.Collection("home:rec")) } }
            item { Picks(home.fresh.take(PICKS)) }
        }
        shelves.take(3).forEach { shelf(it) }
        if (albums.isNotEmpty()) {
            item { SectionTitle("Albums for you", "See all") { go(HomeTab.Albums) } }
            item { Shelf(albums.take(14)) { ItemCard(Item.Record(it)) } }
        }
        if (home.artists.isNotEmpty()) {
            item { SectionTitle("Familiar artists") }
            item { Shelf(home.artists) { ItemCard(Item.Person(it)) } }
        }
        if (playlists.isNotEmpty()) {
            item { SectionTitle("Your playlists", "See all") { go(HomeTab.Playlists) } }
            item { Shelf(playlists.take(14)) { ItemCard(Item.List(it)) } }
        }
        shelves.drop(3).forEach { shelf(it) }
    }
}
private const val PICKS = 20

/** Songs in columns of four that scroll sideways. */
@Composable
private fun Picks(tracks: List<Track>) {
    val vm = LocalVm.current
    Shelf(tracks.chunked(4)) { col ->
        Column(Modifier.size(width = 306.dp, height = 248.dp)) {
            col.forEach { t ->
                MayPlay(t)
                Row(Modifier.fillMaxWidth().height(62.dp).clip(Ui.rs).clickable { vm.playSong(t) }, verticalAlignment = Alignment.CenterVertically) {
                    Cover(t.coverUrl, 48.dp, px = 144)
                    Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(t.title, Ui.t3); Line(t.artistName, Ui.t4) }
                    Ib(Icons.Rounded.MoreVert, "More for ${t.title}", glyph = 20.dp) { vm.openMenu(t) }
                }
            }
        }
    }
}

// ---- Search -------------------------------------------------------------------------------------------

@Composable
fun Field(value: String, hint: String, modifier: Modifier = Modifier, focus: FocusRequester? = null, onDone: () -> Unit = {}, onChange: (String) -> Unit) {
    Row(modifier.fillMaxWidth().height(48.dp).clip(Ui.pill).background(Ui.tone2).padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Rounded.Search, null, Modifier.size(21.dp), tint = Ui.ink2)
        Box(Modifier.weight(1f).padding(horizontal = 11.dp), contentAlignment = Alignment.CenterStart) {
            if (value.isEmpty()) Line(hint, Ui.t3.copy(fontWeight = Ui.t4.fontWeight), color = Ui.ink3)
            BasicTextField(
                value, onChange, Modifier.fillMaxWidth().then(if (focus != null) Modifier.focusRequester(focus) else Modifier), singleLine = true,
                textStyle = Ui.t3.copy(fontWeight = Ui.t4.fontWeight), cursorBrush = SolidColor(LocalAccent.current),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions(onSearch = { onDone() }),
            )
        }
        if (value.isNotEmpty()) Ib(Icons.Rounded.Close, "Clear", size = 40.dp, glyph = 19.dp) { onChange("") }
    }
}

enum class Kind(val label: String) { All("All"), Songs("Songs"), Albums("Albums"), Artists("Artists"), Playlists("Playlists") }

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SearchPage() {
    val vm = LocalVm.current
    val s by vm.search.collectAsStateWithLifecycle()
    val history by vm.searchHistory.collectAsStateWithLifecycle()
    val moods by vm.moods.collectAsStateWithLifecycle()
    val own by vm.localFound.collectAsStateWithLifecycle()
    val books by vm.books.collectAsStateWithLifecycle()
    var kind by rememberSaveable { mutableStateOf(Kind.All) }
    val focus = LocalFocusManager.current
    val list = rememberLazyListState()
    LaunchedEffect(s.query, kind) { list.scrollToItem(0) }
    val r = s.results
    val none = r.tracks.isEmpty() && r.albums.isEmpty() && r.artists.isEmpty() && r.playlists.isEmpty()
    fun run(q: String) { vm.onQuery(q); vm.commitSearch(q); focus.clearFocus() }
    fun picked() { vm.commitSearch(s.query); focus.clearFocus() }

    Column(Modifier.fillMaxSize()) {
        PageHead("Search")
        Field(s.query, "Songs, artists, albums", Modifier.padding(horizontal = Ui.gut, vertical = 6.dp), onDone = { picked() }) { if (Links.parse(it).isSuccess) { vm.onQuery(""); vm.openLink(it) } else vm.onQuery(it) }
        if (s.query.isNotBlank()) Tabs(Kind.entries.map { it to it.label }, kind, Modifier.padding(horizontal = Ui.gut)) { kind = it }
        LazyColumn(Modifier.fillMaxSize(), list, contentPadding = BOTTOM) {
            if (s.query.isBlank()) {
                if (history.isNotEmpty()) {
                    item { SectionTitle("Recent searches", "Clear") { vm.clearSearchHistory() } }
                    itemsIndexed(history.take(8)) { _, h -> MenuRow(h, Icons.Rounded.History) { run(h) } }
                }
                for ((flag, label) in listOf(true to "Moods", false to "Genres")) {
                    val l = moods.filter { it.isMood == flag }
                    if (l.isNotEmpty()) {
                        item { SectionTitle(label) }
                        item {
                            MoodButtons(l)
                        }
                    }
                }
                return@LazyColumn
            }
            if (own.tracks.isNotEmpty() && (kind == Kind.All || kind == Kind.Songs)) {
                item { SectionTitle("On this phone") }
                itemsIndexed(own.tracks.take(if (kind == Kind.All) 3 else 20), key = { _, t -> t.id }) { _, t -> TrackRow(t) { picked(); vm.playSong(t) } }
            }
            if (own.albums.isNotEmpty() && kind == Kind.Albums) { item { SectionTitle("On this phone") }; item { Shelf(own.albums) { ItemCard(Item.Record(it)) } } }
            val read = if (kind == Kind.All && s.query.trim().length > 1) books.filter { it.has(s.query) }.take(3) else emptyList()
            if (read.isNotEmpty()) {
                item { SectionTitle("Audiobooks") }
                itemsIndexed(read, key = { _, b -> "b" + b.id }) { _, b -> BookRow(b) { picked(); vm.push(Dest.BookDetail(b.id)) } }
            }
            if (none && (own.tracks.isNotEmpty() || read.isNotEmpty())) return@LazyColumn
            if (none) {
                if (s.remoteLoading) item { Wait() }
                else item { Note(if (s.remoteFailed) "Search failed. Check your connection." else "No results for “${s.query}”.", if (s.remoteFailed) "Retry" else null) { vm.onQuery(s.query) } }
                return@LazyColumn
            }
            if (kind == Kind.All) r.top?.let { top ->
                item {
                    when (top) {
                        is Item.Song -> Lead("Top result", top.track.title, top.track.artistName, top.track.coverUrl, onOpen = { picked(); vm.playSong(top.track) }) { Btn("Play", true, Icons.Rounded.PlayArrow) { picked(); vm.playSong(top.track) }; LikeButton(top.track) }
                        is Item.Record -> Lead("Top result", top.album.title, top.album.artistName, top.album.coverUrl, onOpen = { picked(); vm.push(Dest.AlbumDetail(top.album.id)) }) { PlayShuffle(true, { picked(); vm.playAlbum(top.album.id) }, { picked(); vm.playAlbum(top.album.id, true) }) }
                        is Item.Person -> Lead("Top result", top.artist.name, "Artist", top.artist.avatarUrl, round = true, onOpen = { picked(); vm.push(Dest.ArtistDetail(top.artist.id)) }) { Btn("Open", true) { picked(); vm.push(Dest.ArtistDetail(top.artist.id)) } }
                        is Item.List -> Lead("Top result", top.playlist.title, "Playlist", top.playlist.thumbnailUrl, onOpen = { picked(); vm.push(Dest.PlaylistDetail(top.playlist.id)) }) { PlayShuffle(true, { picked(); vm.playPlaylist(top.playlist.id) }, { picked(); vm.playPlaylist(top.playlist.id, true) }) }
                    }
                }
            }
            val all = kind == Kind.All
            if (r.tracks.isNotEmpty() && (all || kind == Kind.Songs)) {
                if (all) item { SectionTitle("Songs", if (r.tracks.size > 5) "See all" else null) { kind = Kind.Songs } }
                itemsIndexed(if (all) r.tracks.take(5) else r.tracks, key = { _, t -> "t" + t.id }) { _, t -> TrackRow(t) { picked(); vm.playSong(t) } }
            }
            if (all) {
                if (r.artists.isNotEmpty()) { item { SectionTitle("Artists") }; item { Shelf(r.artists) { ItemCard(Item.Person(it)) } } }
                if (r.albums.isNotEmpty()) { item { SectionTitle("Albums", if (r.albums.size > 3) "See all" else null) { kind = Kind.Albums } }; item { Shelf(r.albums) { ItemCard(Item.Record(it)) } } }
                if (r.playlists.isNotEmpty()) { item { SectionTitle("Playlists", if (r.playlists.size > 3) "See all" else null) { kind = Kind.Playlists } }; item { Shelf(r.playlists) { ItemCard(Item.List(it)) } } }
            } else {
                val cards = when (kind) { Kind.Albums -> r.albums.map { Item.Record(it) }; Kind.Artists -> r.artists.map { Item.Person(it) }; Kind.Playlists -> r.playlists.map { Item.List(it) }; else -> emptyList() }
                itemsIndexed(cards.chunked(2)) { _, pair ->
                    Row(Modifier.padding(horizontal = Ui.gut, vertical = 9.dp), Arrangement.spacedBy(14.dp)) {
                        pair.forEach { ItemCard(it, Modifier.weight(1f)) }
                        if (pair.size == 1) Spacer(Modifier.weight(1f))
                    }
                }
                if (cards.isEmpty() && kind != Kind.Songs) item { Note("No ${kind.label.lowercase()} for “${s.query}”.") }
            }
        }
    }
}

@Composable
fun MoodPage(id: String, name: String) {
    val vm = LocalVm.current
    LaunchedEffect(id) { if (vm.moodView.value?.first != id) vm.loadMood(id) }
    val v by vm.moodView.collectAsStateWithLifecycle()
    LazyColumn(Modifier.fillMaxSize().arrive(v?.takeIf { it.first == id }?.second is Load.Ready), contentPadding = BOTTOM) {
        item { PageHead(name, back = true) }
        when (val l = v?.takeIf { it.first == id }?.second) {
            is Load.Ready -> l.value.forEach { shelf(it) }
            is Load.Failed -> item { Note(l.message, "Retry") { vm.loadMood(id) } }
            else -> item { Wait() }
        }
    }
}

// ---- Library ------------------------------------------------------------------------------------------

enum class LibTab(val label: String) { Playlists("Playlists"), Albums("Albums"), Songs("Songs"), History("History") }

@Composable
fun LibraryPage() {
    val vm = LocalVm.current
    val tab by vm.libraryTab.collectAsStateWithLifecycle()
    val playlists by vm.playlists.collectAsStateWithLifecycle()
    val albums by vm.albums.collectAsStateWithLifecycle()
    val liked by vm.liked.collectAsStateWithLifecycle()
    val recent by vm.recent.collectAsStateWithLifecycle()
    var naming by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize()) {
        PageHead("Library") {
            if (tab == LibTab.Playlists) Ib(Icons.Rounded.Add, "New playlist") { naming = true }
            Ib(Icons.Rounded.Settings, "Settings") { vm.push(Dest.Settings) }
        }
        Tabs(LibTab.entries.map { it to it.label }, tab, Modifier.padding(horizontal = Ui.gut)) { vm.libraryTab.value = it }
        Box(Modifier.fillMaxSize().appear(tab)) { when (tab) {
            LibTab.Playlists -> Grid {
                item { Card("Liked songs", songs(liked.size), null, liked = true, modifier = Modifier) { vm.push(Dest.Liked) } }
                gridItems(playlists, key = { it.id }) { ItemCard(Item.List(it), Modifier.animateItem()) }
            }
            LibTab.Albums -> if (albums.isEmpty()) Note("No saved albums yet.") else Grid { gridItems(albums, key = { it.id }) { ItemCard(Item.Record(it), Modifier) } }
            LibTab.Songs -> Songs(liked, PlaybackCtx.LikedSongs, "No liked songs yet.")
            LibTab.History -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 8.dp, bottom = 24.dp)) {
                if (recent.isEmpty()) item { Note("Nothing played yet.") }
                itemsIndexed(recent) { _, h -> TrackRow(h.track, sub = listOfNotNull(h.track.artistName, h.playedLabel).joinToString(" · ")) { vm.playSong(h.track) } }
            }
        } }
    }
    if (naming) NameSheet("New playlist", "", { naming = false }) { vm.createPlaylist(it) }
}

@Composable
private fun Grid(content: androidx.compose.foundation.lazy.grid.LazyGridScope.() -> Unit) = LazyVerticalGrid(
    GridCells.Adaptive(148.dp), Modifier.fillMaxSize(), contentPadding = PaddingValues(start = Ui.gut, end = Ui.gut, top = 16.dp, bottom = 24.dp),
    horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(18.dp), content = content,
)

/** A list of songs with a filter, for lists that can be long. */
@Composable
fun Songs(tracks: List<Track>, ctx: PlaybackCtx, empty: String) {
    val vm = LocalVm.current
    var filter by rememberSaveable { mutableStateOf("") }
    val view = remember(tracks, filter) { ViewTransforms.apply(tracks, SortMode.Default, filter) { it } }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(top = 10.dp, bottom = 24.dp)) {
        if (tracks.isEmpty()) { item { Note(empty) }; return@LazyColumn }
        item { Row(Modifier.padding(horizontal = Ui.gut, vertical = 4.dp)) { PlayShuffle(view.isNotEmpty(), { vm.play(view, 0, ctx) }, { vm.playShuffled(view, ctx) }) } }
        if (tracks.size > 12) item { Field(filter, "Find in this list", Modifier.padding(horizontal = Ui.gut, vertical = 8.dp)) { filter = it } }
        itemsIndexed(view) { i, t -> TrackRow(t) { vm.play(view, i, ctx) } }
    }
}

@Composable
fun LikedPage() {
    val vm = LocalVm.current
    val liked by vm.liked.collectAsStateWithLifecycle()
    Column(Modifier.fillMaxSize()) { PageHead("Liked songs", back = true); Songs(liked, PlaybackCtx.LikedSongs, "No liked songs yet.") }
}

// ---- albums, playlists, artists -----------------------------------------------------------------------

@Composable
private fun Head(cover: String?, round: Boolean, title: String, sub: String, onSub: (() -> Unit)? = null, actions: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = Ui.gut), horizontalAlignment = Alignment.CenterHorizontally) {
        Cover(cover, 212.dp, shape = if (round) CircleShape else Ui.r, icon = if (round) Icons.Rounded.Person else Icons.Rounded.PlayArrow, px = 640, under = 360)
        Spacer(Modifier.height(16.dp))
        Line(title, Ui.t1, lines = 3, align = TextAlign.Center)
        if (sub.isNotEmpty()) Line(sub, Ui.t4, (if (onSub != null) Modifier.clip(Ui.pill).clickable(onClick = onSub) else Modifier).padding(horizontal = 10.dp, vertical = 5.dp), align = TextAlign.Center)
        Row(Modifier.padding(top = 8.dp, bottom = 10.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically, actions)
    }
}

private fun length(t: List<Track>): String {
    val s = t.sumOf { it.durationS?.toLong() ?: 0L }
    val n = "${t.size} ${if (t.size == 1) "song" else "songs"}"
    return if (s < 60) n else if (s < 3600) "$n · ${s / 60} min" else "$n · ${s / 3600} h ${s % 3600 / 60} min"
}

@Composable
private fun Share(link: LinkEntity) {
    if (isLocal(link.id) || link.id.startsWith("mix:")) return
    val ctx = LocalContext.current
    Ib(Icons.Rounded.Share, "Share") { share(ctx, link) }
}

@Composable
fun AlbumPage(id: String) {
    val vm = LocalVm.current
    LaunchedEffect(id) { if (vm.albumView.value?.first != id) vm.loadAlbum(id) }
    val v by vm.albumView.collectAsStateWithLifecycle()
    LazyColumn(Modifier.fillMaxSize().arrive(v?.takeIf { it.first == id }?.second is Load.Ready), contentPadding = BOTTOM) {
        item { PageHead("", back = true) { Share(LinkEntity.Album(id)) } }
        when (val l = v?.takeIf { it.first == id }?.second) {
            is Load.Ready -> {
                val a = l.value.album; val t = l.value.tracks; val ctx = PlaybackCtx.Album(id)
                item {
                    Head(a.coverUrl, false, a.title, listOfNotNull(a.artistName, a.year?.toString()).joinToString(" · "), a.artistId?.let { ar -> { vm.push(Dest.ArtistDetail(ar)) } }) {
                        PlayShuffle(t.isNotEmpty(), { vm.play(t, 0, ctx) }, { vm.playShuffled(t, ctx) })
                        if (!isLocal(id)) Ib(if (l.value.saved) Icons.Rounded.LibraryAddCheck else Icons.Rounded.LibraryAdd, if (l.value.saved) "Remove from library" else "Add to library", on = l.value.saved) { vm.toggleAlbumSaved(a, !l.value.saved) }
                    }
                }
                itemsIndexed(t) { i, x -> TrackRow(x, number = i + 1, sub = if (x.artistName == a.artistName) "" else x.artistName) { vm.play(t, i, ctx) } }
                item { Line(length(t), Ui.t4, Modifier.padding(horizontal = Ui.gut, vertical = 14.dp)) }
            }
            is Load.Failed -> item { Note(l.message, "Retry") { vm.loadAlbum(id) } }
            else -> item { Wait() }
        }
    }
}

@Composable
fun ArtistPage(id: String) {
    val vm = LocalVm.current
    LaunchedEffect(id) { if (vm.artistView.value?.first != id) vm.loadArtist(id) }
    val v by vm.artistView.collectAsStateWithLifecycle()
    LazyColumn(Modifier.fillMaxSize().arrive(v?.takeIf { it.first == id }?.second is Load.Ready), contentPadding = BOTTOM) {
        item { PageHead("", back = true) { Share(LinkEntity.Artist(id)) } }
        when (val l = v?.takeIf { it.first == id }?.second) {
            is Load.Ready -> {
                val a = l.value; val ctx = PlaybackCtx.Artist(id)
                item { Head(a.artist.avatarUrl, true, a.artist.name, "Artist") { PlayShuffle(a.tracks.isNotEmpty(), { vm.play(a.tracks, 0, ctx) }, { vm.playShuffled(a.tracks, ctx) }) } }
                if (a.tracks.isNotEmpty()) item { SectionTitle("Songs") }
                itemsIndexed(a.tracks) { i, t -> TrackRow(t, sub = t.albumTitle ?: t.artistName) { vm.play(a.tracks, i, ctx) } }
                if (a.albums.isNotEmpty()) { item { SectionTitle("Albums") }; item { Shelf(a.albums) { ItemCard(Item.Record(it)) } } }
                if (a.playlists.isNotEmpty()) { item { SectionTitle("Playlists") }; item { Shelf(a.playlists) { ItemCard(Item.List(it)) } } }
            }
            is Load.Failed -> item { Note(l.message, "Retry") { vm.loadArtist(id) } }
            else -> item { Wait() }
        }
    }
}

@Composable
fun PlaylistPage(id: String, title: String? = null, cover: String? = null) {
    val vm = LocalVm.current
    LaunchedEffect(id) { vm.loadPlaylist(id) }
    val v by vm.playlistView.collectAsStateWithLifecycle()
    val playlists by vm.playlists.collectAsStateWithLifecycle()
    val own by vm.localLists.collectAsStateWithLifecycle()
    val meta = (if (isLocal(id)) own else playlists).firstOrNull { it.id == id }
    var more by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    var filter by rememberSaveable { mutableStateOf("") }
    LazyColumn(Modifier.fillMaxSize().arrive(v?.takeIf { it.first == id }?.second is Load.Ready), contentPadding = BOTTOM) {
        item { PageHead("", back = true) { Share(LinkEntity.Playlist(id)); if (meta?.owned == true) Ib(Icons.Rounded.MoreVert, "More") { more = true } } }
        when (val l = v?.takeIf { it.first == id }?.second) {
            is Load.Ready -> {
                val entries = l.value; val ctx = PlaybackCtx.Playlist(id)
                val view = ViewTransforms.apply(entries, SortMode.Default, filter) { it.track }
                val t = view.map { it.track }
                item {
                    Head(meta?.thumbnailUrl ?: cover ?: entries.firstOrNull()?.track?.coverUrl, false, meta?.title ?: title ?: if (id == LOCAL_LIKED) "Liked songs" else "Playlist", length(entries.map { it.track })) {
                        PlayShuffle(t.isNotEmpty(), { vm.play(t, 0, ctx) }, { vm.playShuffled(t, ctx) })
                    }
                }
                if (entries.size > 12) item { Field(filter, "Find in this playlist", Modifier.padding(horizontal = Ui.gut, vertical = 6.dp)) { filter = it } }
                itemsIndexed(view, key = { _, e -> e.entryId }) { i, e ->
                    val extra = if (meta?.owned != true) emptyList() else listOfNotNull(
                        MenuItem("Move up", Icons.Rounded.ArrowUpward) { vm.moveInPlaylist(id, e.entryId, i - 1) }.takeIf { filter.isBlank() && i > 0 },
                        MenuItem("Move down", Icons.Rounded.ArrowDownward) { vm.moveInPlaylist(id, e.entryId, i + 1) }.takeIf { filter.isBlank() && i < view.lastIndex },
                        MenuItem("Remove from this playlist", Icons.Rounded.Delete) { vm.removeFromPlaylist(id, e.entryId) },
                    )
                    TrackRow(e.track, Modifier.animateItem(fadeInSpec = null, placementSpec = Motion.normal(), fadeOutSpec = Motion.fast()), menuExtra = extra) { vm.play(t, i, ctx) }
                }
                if (entries.isEmpty()) item { Note("This playlist is empty.") }
            }
            is Load.Failed -> item { Note(l.message, "Retry") { vm.loadPlaylist(id, true) } }
            else -> item { Wait() }
        }
    }
    if (more) Sheet({ more = false }) {
        MenuRow("Rename", Icons.Rounded.Edit) { more = false; renaming = true }
        MenuRow("Delete playlist", Icons.Rounded.Delete) { more = false; deleting = true }
    }
    if (renaming) NameSheet("Rename playlist", meta?.title ?: "", { renaming = false }) { vm.renamePlaylist(id, it) }
    if (deleting) Sheet({ deleting = false }) { leave ->
        Line("Delete “${meta?.title}”?", Ui.t2, Modifier.padding(horizontal = Ui.gut, vertical = 6.dp), lines = 2)
        Note(if (isLocal(id)) "Your files stay. The playlist cannot be brought back." else "It is deleted from your YouTube Music account too. This cannot be undone.")
        Row(Modifier.padding(horizontal = Ui.gut), Arrangement.spacedBy(8.dp)) { Btn("Delete", main = true) { deleting = false; vm.deletePlaylist(id); vm.pop() }; Btn("Cancel", onClick = leave) }
    }
}

@Composable
fun NameSheet(title: String, old: String, onClose: () -> Unit, onName: (String) -> Unit) {
    var name by remember { mutableStateOf(old) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    Sheet(onClose) { leave ->
        fun done() { if (name.isNotBlank()) { onName(name.trim()); leave() } }
        Column(Modifier.padding(horizontal = Ui.gut, vertical = 6.dp), Arrangement.spacedBy(16.dp)) {
            Line(title, Ui.t2)
            Field(name, "Name", focus = focus, onDone = { done() }) { name = it }
            Btn("Save", main = true, icon = Icons.Rounded.Check, enabled = name.isNotBlank()) { done() }
        }
    }
}
