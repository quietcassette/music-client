package dev.music.client

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Sort
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.size
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.DownloadDone
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Tune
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
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import uniffi.music_android.Book
import uniffi.music_android.BookChapter
import uniffi.music_android.BookPage
import uniffi.music_android.BooksLink

/* Audiobooks from the user's own Audiobookshelf server (`music_core::books`). */

fun isBook(id: String?) = id != null && id.startsWith("book:")
/** The book a queue entry belongs to, and the number of its file. */
fun bookOf(track: String?): Pair<String, Int>? {
    if (track == null || !isBook(track) || track.startsWith("book:cover:")) return null
    val s = track.removePrefix("book:"); val n = s.substringAfterLast(':', "").toIntOrNull() ?: return null
    return s.substringBeforeLast(':') to n
}

/** "5 h 12 min", "12 min", "under a minute" */
fun span(ms: Long): String { val m = ms / 60_000; return if (m >= 60) "${m / 60} h ${m % 60} min" else if (m > 0) "$m min" else "under a minute" }

/** Letters as they are typed: without accents, dots and apostrophes. */
internal fun plain(s: String) = java.text.Normalizer.normalize(s, java.text.Normalizer.Form.NFD).replace(Regex("[\\u0300-\\u036f.'’]"), "").lowercase()
fun Book.has(words: String): Boolean { val all = plain("$title $author $series $narrator"); return plain(words).split(' ').all { it in all } }

enum class Which(val label: String) { All("All"), Begun("In progress"), Here("On this phone"), Finished("Finished") }
enum class BookSort(val label: String) { Heard("Last listened"), Title("Title"), Author("Author"), Added("Newest") }
enum class BookBy(val label: String, val find: String) {
    Series("Series", "Find a series"), Author("Authors", "Find an author"), Narrator("Narrators", "Find a narrator");
    fun of(b: Book) = when (this) { Author -> b.authors; Series -> b.inSeries.map { it.name }; Narrator -> b.narrators }
}
private fun byName(name: (Book) -> String) = Comparator<Book> { a, b -> java.text.Collator.getInstance().compare(name(a), name(b)) }
private fun inOrder(books: List<Book>, series: String) = books.sortedWith(compareBy<Book> { b -> b.inSeries.firstOrNull { it.name == series }?.number ?: Double.MAX_VALUE }.then(byName { it.title }))

/** One series, author or narrator, with the cover of the first book. */
data class BookGroup(val name: String, val cover: String, val count: Int)

/** What the Audiobooks page shows: the books, all series (`by`), or the books of one of them (`one`). */
data class BookView(val which: Which = Which.All, val words: String = "", val by: BookBy? = null, val one: String? = null, val sort: BookSort = BookSort.Heard) {
    /** Another view begins without the words typed for the one before. */
    fun to(by: BookBy?, one: String? = null) = copy(by = by, one = one, words = "")
    private fun tab(books: List<Book>) = books.filter { b -> when (which) { Which.All -> true; Which.Begun -> b.begun(); Which.Here -> b.kept || b.loading != null; Which.Finished -> b.finished } }
    /** A series is in its own order. */
    fun books(all: List<Book>): List<Book> {
        if (by != null && one == null) return emptyList()
        val list = tab(all).filter { b -> (by == null || one in by.of(b)) && b.has(words) }
        return when {
            by == BookBy.Series && one != null -> inOrder(list, one)
            sort == BookSort.Title -> list.sortedWith(byName { it.title })
            sort == BookSort.Author -> list.sortedWith(byName { it.author }.then(byName { it.title }))
            sort == BookSort.Added -> list.sortedWith(compareByDescending<Book> { it.added }.then(byName { it.title }))
            else -> list
        }
    }
    fun groups(all: List<Book>): List<BookGroup> {
        if (by == null || one != null) return emptyList()
        val w = plain(words).split(' ')
        val names = LinkedHashMap<String, MutableList<Book>>()
        for (b in tab(all)) for (n in by.of(b).distinct()) if (plain(n).let { p -> w.all { it in p } }) names.getOrPut(n) { ArrayList() }.add(b)
        return names.map { (n, l) -> BookGroup(n, (if (by == BookBy.Series) inOrder(l, n) else l).first().coverUrl, l.size) }.sortedWith { a, b -> java.text.Collator.getInstance().compare(a.name, b.name) }
    }
}
private fun count(n: Int) = if (n == 1) "1 book" else "$n books"
private fun Book.left() = (durationMs.toLong() - atMs.toLong()).coerceAtLeast(0)
fun Book.begun() = !finished && atMs > 0u
fun Book.state() = when { finished -> "Finished"; begun() -> "${span(left())} left"; else -> author.ifEmpty { span(durationMs.toLong()) } }

/** When to stop by itself. */
sealed interface Sleep {
    /** At this time of [android.os.SystemClock.elapsedRealtime]. */
    data class At(val elapsed: Long) : Sleep
    /** At this place in the book: the end of the chapter it was set in. */
    data class Place(val book: String, val ms: Long) : Sleep
}

// ---- the list -------------------------------------------------------------------------------------------

@Composable
fun BooksPage() {
    val vm = LocalVm.current
    val status by vm.booksStatus.collectAsStateWithLifecycle()
    val books by vm.books.collectAsStateWithLifecycle()
    val view by vm.bookList.collectAsStateWithLifecycle()
    val which = view.which
    val theater by vm.theater.collectAsStateWithLifecycle()
    val above = remember(view.by) { LazyGridState() } // the list stays where it was while one of it is open
    val inside = remember(view.one) { LazyGridState() }
    BackHandler(view.by != null && !theater) { vm.bookList.value = view.to(if (view.one != null) view.by else null) }
    var sorting by remember { mutableStateOf(false) }
    var options by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { vm.refreshBooks() }
    LaunchedEffect(books.any { it.loading != null }) { while (isActive && vm.books.value.any { it.loading != null }) { delay(800); vm.showBooks() } }
    val s = status
    Column(Modifier.fillMaxSize()) {
        PageHead("Audiobooks") {
            if (s != null && s.link != BooksLink.NONE) {
                Ib(Icons.Rounded.Refresh, "Refresh") { vm.refreshBooks(true) }
                Ib(Icons.Rounded.Tune, "Server") { options = true }
            }
        }
        if (s == null) return@Column
        if (s.link == BooksLink.NONE || s.link == BooksLink.EXPIRED && books.isEmpty()) return@Column SignIn(s.server, s.user)
        Tabs(Which.entries.map { it to it.label }, which, Modifier.padding(horizontal = Ui.gut)) { vm.bookList.value = view.copy(which = it) }
        val list = remember(books, view) { view.books(books) }
        val groups = remember(books, view) { view.groups(books) }
        LazyVerticalGrid(
            GridCells.Adaptive(148.dp), Modifier.fillMaxSize().appear(Triple(which, view.by, view.one)), if (view.one == null) above else inside, contentPadding = PaddingValues(start = Ui.gut, end = Ui.gut, top = 12.dp, bottom = 24.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            if (s.link == BooksLink.EXPIRED) item(span = { GridItemSpan(maxLineSpan) }) { Row(verticalAlignment = Alignment.CenterVertically) { Line("Your server wants you to sign in again.", Ui.t4, Modifier.weight(1f), lines = 2); Btn("Sign in", main = true) { options = true } } }
            if (s.link == BooksLink.AWAY) item(span = { GridItemSpan(maxLineSpan) }) { Line("Your server can’t be reached from here. Downloaded books still play, and your place is sent later.", Ui.t4, lines = 3) }
            val last = books.firstOrNull { it.begun() }
            if (which == Which.All && view.by == null && view.words.isBlank() && last != null) item(span = { GridItemSpan(maxLineSpan) }) {
                Box(Modifier.padding(horizontal = 0.dp)) { Resume(last) }
            }
            if (books.isNotEmpty()) item(key = "find", span = { GridItemSpan(maxLineSpan) }) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Seg(listOf<Pair<BookBy?, String>>(null to "Books") + BookBy.entries.map { it to it.label }, view.by) { vm.bookList.value = view.to(it) }
                    if (view.one == null) Row(verticalAlignment = Alignment.CenterVertically) {
                        Field(view.words, view.by?.find ?: "Title, author, series or narrator", Modifier.weight(1f)) { vm.bookList.value = view.copy(words = it) }
                        if (view.by == null) Ib(Icons.AutoMirrored.Rounded.Sort, "Sort: ${view.sort.label}", on = view.sort != BookSort.Heard) { sorting = true }
                    } else Row(verticalAlignment = Alignment.CenterVertically) {
                        Ib(Icons.AutoMirrored.Rounded.ArrowBack, "All ${view.by!!.label.lowercase()}", tint = Ui.ink) { vm.bookList.value = view.to(view.by) }
                        Column(Modifier.weight(1f)) { Line(view.one!!, Ui.t2, lines = 2); Line(count(list.size), Ui.t4) }
                        if (view.by != BookBy.Series) Ib(Icons.AutoMirrored.Rounded.Sort, "Sort: ${view.sort.label}", on = view.sort != BookSort.Heard) { sorting = true }
                    }
                }
            }
            if (list.isEmpty() && groups.isEmpty()) item(span = { GridItemSpan(maxLineSpan) }) {
                Line(if (books.isEmpty()) "No audiobooks on your server yet." else if (view.words.isNotBlank()) "Nothing matches." else when (which) {
                    Which.Begun -> "You haven’t started a book yet."; Which.Here -> "Download a book to listen without your server."; Which.Finished -> "No finished books yet."; else -> "Your books have no ${view.by?.label.orEmpty().lowercase()} on the server."
                }, Ui.t4, lines = 3)
            }
            items(groups, key = { "g:" + it.name }) { g ->
                Box {
                    Card(g.name, count(g.count), g.cover, round = view.by != BookBy.Series, modifier = Modifier) { vm.bookList.value = view.to(view.by, g.name) }
                    if (view.by == BookBy.Series) Box(Modifier.align(Alignment.TopEnd).padding(8.dp).clip(Ui.pill).background(Color(0xB3000000)).padding(horizontal = 9.dp, vertical = 3.dp)) { Line("${g.count}", Ui.t4, color = Color.White) }
                }
            }
            items(list, key = { it.id }) { b -> BookCard(b, view.one?.takeIf { view.by == BookBy.Series }) { vm.push(Dest.BookDetail(b.id)) } }
        }
    }
    if (options) ServerSheet { options = false }
    if (sorting) Sheet({ sorting = false }) { leave -> for (o in BookSort.entries) MenuRow(o.label, Icons.AutoMirrored.Rounded.Sort, on = view.sort == o) { vm.bookList.value = view.copy(sort = o); leave() } }
}

private fun tidy(n: Double) = if (n % 1 == 0.0) "${n.toLong()}" else "$n"

/** Names that lead to all books of theirs. */
@Composable
private fun Names(by: BookBy, before: String, names: List<Pair<String, String>>) {
    val vm = LocalVm.current
    if (names.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.Center) {
        for ((i, n) in names.withIndex()) Line((if (i == 0) before else "") + n.second + (if (i < names.size - 1) ", " else ""), Ui.t4, Modifier.clip(Ui.rs).clickable { vm.booksOf(by, n.first) }.padding(horizontal = 2.dp, vertical = 5.dp), lines = 2, align = TextAlign.Center)
    }
}

@Composable
private fun Resume(b: Book) {
    val vm = LocalVm.current
    Row(Modifier.fillMaxWidth().padding(vertical = 4.dp), Arrangement.spacedBy(18.dp), Alignment.CenterVertically) {
        Cover(b.coverUrl, 128.dp, Modifier.clip(Ui.r).clickable { vm.push(Dest.BookDetail(b.id)) }, px = 400)
        Column(Modifier.weight(1f)) {
            Line("Continue listening", Ui.t4); Line(b.title, Ui.t2.copy(fontSize = Ui.t1.fontSize * .84f), lines = 2); Line(b.state(), Ui.t4)
            Spacer(Modifier.height(10.dp))
            Btn("Continue", main = true, icon = Icons.Rounded.PlayArrow) { vm.playBook(b.id) }
        }
    }
}

@Composable
private fun BookCard(b: Book, series: String?, onClick: () -> Unit) {
    val accent = LocalAccent.current
    val part = if (b.durationMs > 0u) (b.atMs.toFloat() / b.durationMs.toFloat()).coerceIn(0f, 1f) else 0f
    Box {
        Card(b.title, if (b.loading != null) "Downloading ${(b.loading!! * 100).toInt()} %" else b.inSeries.firstOrNull { it.name == series }?.number?.let { "#${tidy(it)} · " }.orEmpty() + b.state(), b.coverUrl, modifier = Modifier.drawWithContent {
            drawContent()
            // How far one is, along the lower edge of the cover (the picture is as high as it is wide).
            if (b.begun()) {
                val h = 4.dp.toPx(); val in0 = 8.dp.toPx(); val y = size.width - h - in0; val w = size.width - 2 * in0
                drawRoundRect(Color(0x99000000), Offset(in0, y), Size(w, h), CornerRadius(h)); drawRoundRect(accent, Offset(in0, y), Size(w * part, h), CornerRadius(h))
            }
        }, onClick = onClick)
        if (b.finished || b.kept) Box(Modifier.align(Alignment.TopEnd).padding(8.dp).clip(CircleShape).background(Color(0xB3000000)).padding(4.dp)) {
            androidx.compose.material3.Icon(if (b.finished) Icons.Rounded.CheckCircle else Icons.Rounded.DownloadDone, if (b.finished) "Finished" else "On this phone", Modifier.height(18.dp), tint = Color.White)
        }
    }
}

/** One line for the book to go on with, on Home. */
@Composable
fun ContinueBook(b: Book) {
    val vm = LocalVm.current
    val accent = LocalAccent.current
    val part = if (b.durationMs > 0u) (b.atMs.toFloat() / b.durationMs.toFloat()).coerceIn(0f, 1f) else 0f
    Row(
        Modifier.fillMaxWidth().padding(horizontal = Ui.gut).padding(top = 14.dp).clip(Ui.r).background(Ui.tone).clickable { vm.push(Dest.BookDetail(b.id)) }.padding(10.dp),
        Arrangement.spacedBy(14.dp), Alignment.CenterVertically,
    ) {
        Cover(b.coverUrl, 58.dp, px = 144)
        Column(Modifier.weight(1f)) {
            Line(b.title, Ui.t3); Line("Audiobook · ${b.state()}", Ui.t4)
            Box(Modifier.padding(top = 7.dp).fillMaxWidth().height(4.dp).clip(Ui.pill).background(Ui.tone2)) { Box(Modifier.fillMaxWidth(part).height(4.dp).clip(Ui.pill).background(accent)) }
        }
        Box(Modifier.size(42.dp).clip(CircleShape).background(Color.White).clickable(onClickLabel = "Continue ${b.title}") { vm.playBook(b.id) }, contentAlignment = Alignment.Center) {
            androidx.compose.material3.Icon(Icons.Rounded.PlayArrow, "Continue ${b.title}", Modifier.height(24.dp), tint = Ui.onWhite)
        }
    }
}

@Composable
fun BookRow(b: Book, onClick: () -> Unit) = Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = Ui.gut, end = 6.dp).height(62.dp), verticalAlignment = Alignment.CenterVertically) {
    val vm = LocalVm.current
    Cover(b.coverUrl, 48.dp, px = 144)
    Column(Modifier.weight(1f).padding(start = 14.dp, end = 8.dp)) { Line(b.title, Ui.t3); Line(listOf(b.author, b.state()).filter { it.isNotEmpty() }.distinct().joinToString(" · "), Ui.t4) }
    Ib(Icons.Rounded.PlayArrow, "Play ${b.title}") { vm.playBook(b.id) }
}

// ---- signing in -------------------------------------------------------------------------------------------

@Composable
private fun Input(value: String, hint: String, secret: Boolean = false, last: Boolean = false, onChange: (String) -> Unit) = Box(
    Modifier.fillMaxWidth().height(48.dp).clip(Ui.pill).background(Ui.tone2).padding(horizontal = 18.dp), contentAlignment = Alignment.CenterStart,
) {
    if (value.isEmpty()) Line(hint, Ui.t3.copy(fontWeight = Ui.t4.fontWeight), color = Ui.ink3)
    BasicTextField(
        value, onChange, Modifier.fillMaxWidth(), singleLine = true, textStyle = Ui.t3.copy(fontWeight = Ui.t4.fontWeight), cursorBrush = SolidColor(LocalAccent.current),
        visualTransformation = if (secret) VisualTransformation { t -> androidx.compose.ui.text.input.TransformedText(androidx.compose.ui.text.AnnotatedString("•".repeat(t.text.length)), androidx.compose.ui.text.input.OffsetMapping.Identity) } else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = if (secret) KeyboardType.Password else KeyboardType.Uri, imeAction = if (last) ImeAction.Done else ImeAction.Next),
    )
}

@Composable
private fun SignIn(server: String, name: String, onDone: () -> Unit = {}) {
    val vm = LocalVm.current
    var at by rememberSaveable { mutableStateOf(server) }
    var user by rememberSaveable { mutableStateOf(name) }
    // Not saveable: a password must not end up in the saved state on disk.
    var pw by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var wrong by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxWidth().padding(horizontal = Ui.gut, vertical = 14.dp), Arrangement.spacedBy(12.dp)) {
        Line("Connect your Audiobookshelf", Ui.t2, lines = 2)
        Line("Your books play from your own server, or from this phone once downloaded. Your place is the same on every device.", Ui.t4, lines = 4)
        Input(at, "Server, like 192.168.1.20:13378") { at = it }
        Input(user, "Name") { user = it }
        Input(pw, "Password", secret = true, last = true) { pw = it }
        fun connect(open: Boolean) { busy = true; wrong = null; vm.signInBooks(at, user, pw, open) { e -> busy = false; wrong = e; if (e == null) { pw = ""; onDone() } } }
        if (wrong == MainViewModel.PLAIN) {
            Line("This server isn’t encrypted", Ui.t3)
            Line("At home that is fine. Away from home, others on the way could read your password and take over your account there.", Ui.t4, lines = 4)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) { Btn("Connect anyway", main = true, enabled = !busy) { connect(true) }; Btn("Cancel") { wrong = null } }
        } else {
            wrong?.let { Line(it, Ui.t4, color = LocalAccent.current, lines = 3) }
            Btn(if (busy) "Connecting…" else "Connect", main = true, enabled = !busy && at.isNotBlank() && user.isNotBlank()) { connect(false) }
        }
        Line("The password is used once and not kept.", Ui.t5, lines = 2)
    }
}

@Composable
private fun ServerSheet(onClose: () -> Unit) {
    val vm = LocalVm.current
    val s = vm.booksStatus.collectAsStateWithLifecycle().value ?: return
    var leaving by remember { mutableStateOf(false) }
    Sheet(onClose) { leave ->
        if (s.link == BooksLink.EXPIRED) SignIn(s.server, s.user, leave)
        else Column(Modifier.padding(horizontal = Ui.gut, vertical = 6.dp), Arrangement.spacedBy(10.dp)) {
            Line("Audiobookshelf", Ui.t2); Line("${s.user} on ${s.server.substringAfter("://")}", Ui.t4, lines = 2)
            if (leaving) Line("Downloaded books are removed from this phone. Your books and places stay on the server.", Ui.t4, lines = 3)
            Btn(if (leaving) "Sign out and remove" else "Sign out", main = leaving) { if (leaving) { vm.signOutBooks(); leave() } else leaving = true }
        }
    }
}

// ---- one book ---------------------------------------------------------------------------------------------

@Composable
fun BookDetailPage(id: String) {
    val vm = LocalVm.current
    LaunchedEffect(id) { vm.loadBook(id) }
    val v by vm.bookView.collectAsStateWithLifecycle()
    val books by vm.books.collectAsStateWithLifecycle()
    val l = v?.takeIf { it.first == id }?.second
    val b = books.firstOrNull { it.id == id } ?: (l as? Load.Ready)?.value?.book
    val nowId by vm.nowBook.collectAsStateWithLifecycle()
    var all by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(b?.loading != null) { while (isActive && vm.books.value.any { it.id == id && it.loading != null }) { delay(500); vm.showBooks() } }
    LazyColumn(Modifier.fillMaxSize().arrive(l is Load.Ready), contentPadding = PaddingValues(bottom = 24.dp)) {
        item { PageHead("", back = true) }
        if (b != null) item {
            Column(Modifier.fillMaxWidth().padding(horizontal = Ui.gut), horizontalAlignment = Alignment.CenterHorizontally) {
                Cover(b.coverUrl, 212.dp, shape = Ui.r, px = 640)
                Spacer(Modifier.height(16.dp))
                Line(b.title, Ui.t1, lines = 3, align = TextAlign.Center)
                Names(BookBy.Author, "", b.authors.map { it to it })
                Names(BookBy.Series, "", b.inSeries.map { s -> s.name to s.name + (s.number?.let { " #${tidy(it)}" } ?: "") })
                Names(BookBy.Narrator, "Read by ", b.narrators.map { it to it })
                Line(span(b.durationMs.toLong()), Ui.t4)
                if (b.begun()) Line(b.state(), Ui.t4, Modifier.padding(top = 4.dp), color = LocalAccent.current)
                Row(Modifier.padding(top = 10.dp, bottom = 10.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                    Btn(if (b.begun()) "Continue" else if (b.finished) "Listen again" else "Play", main = true, icon = Icons.Rounded.PlayArrow) { vm.playBook(id) }
                    when {
                        b.loading != null -> Btn("${(b.loading!! * 100).toInt()} %", icon = Icons.Rounded.Close) { vm.removeBook(id) }
                        b.kept -> Btn("Remove download", icon = Icons.Rounded.DownloadDone) { vm.removeBook(id) }
                        else -> Btn("Download", icon = Icons.Rounded.Download) { vm.downloadBook(id) }
                    }
                    Ib(Icons.Rounded.Check, if (b.finished) "Mark as not finished" else "Mark as finished", on = b.finished) { vm.finishBook(id, !b.finished) }
                }
            }
        }
        when (l) {
            is Load.Ready -> {
                val p = l.value
                if (p.about.isNotEmpty()) item { Line(p.about, Ui.t4, Modifier.fillMaxWidth().padding(horizontal = Ui.gut, vertical = 8.dp).clickable { all = !all }, lines = if (all) 200 else 4) }
                if (p.chapters.isNotEmpty()) item { SectionTitle("Chapters") }
                itemsIndexed(p.chapters) { i, c ->
                    val here = nowId?.book?.id != id && b != null && b.begun() && b.atMs in c.startMs until c.endMs
                    if (nowId?.book?.id == id) PlayingChapter(p, i, c) else ChapterRow(i, c, here) { vm.playBook(id, c.startMs.toLong()) }
                }
            }
            is Load.Failed -> item { Note(l.message, "Retry") { vm.loadBook(id) } }
            else -> item { Wait() }
        }
    }
}

@Composable
private fun PlayingChapter(p: BookPage, i: Int, c: BookChapter) {
    val vm = LocalVm.current
    val at = place(p)
    ChapterRow(i, c, at >= c.startMs.toLong() && at < c.endMs.toLong()) { vm.goInBook(p.book.id, c.startMs.toLong()) }
}

@Composable
private fun ChapterRow(i: Int, c: BookChapter, here: Boolean, onClick: () -> Unit) {
    val ink by animateColorAsState(if (here) LocalAccent.current else Ui.ink, Motion.normal(), label = "chapter")
    Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = Ui.gut).heightIn(min = 50.dp), verticalAlignment = Alignment.CenterVertically) {
        Line(c.title.ifEmpty { "Chapter ${i + 1}" }, Ui.t3, Modifier.weight(1f).padding(end = 12.dp, top = 6.dp, bottom = 6.dp), color = ink, lines = 2)
        Line(ViewTransforms.formatTime((c.endMs - c.startMs).toLong()), Ui.t4)
    }
}

// ---- in the player ------------------------------------------------------------------------------------------

/** The place in the whole book right now. */
@Composable
fun place(p: BookPage, everyMs: Long = 500): Long {
    val vm = LocalVm.current
    val q by vm.queue.collectAsStateWithLifecycle()
    val n = bookOf(q?.current()?.id)?.takeIf { it.first == p.book.id }?.second ?: 0
    return (p.files.getOrNull(n)?.toLong() ?: 0L) + playhead(everyMs)
}
fun BookPage.chapterAt(ms: Long): BookChapter? = chapters.lastOrNull { it.startMs.toLong() <= ms }

/** In place of the lyrics. */
@Composable
fun Chapters(p: BookPage) {
    val vm = LocalVm.current
    val at = place(p)
    val now = p.chapters.indexOfLast { it.startMs.toLong() <= at }
    val list = rememberLazyListState((now - 1).coerceAtLeast(0))
    LazyColumn(Modifier.fillMaxSize(), list, contentPadding = PaddingValues(bottom = 24.dp)) {
        itemsIndexed(p.chapters) { i, c ->
            val ink by animateColorAsState(if (i == now) Ui.ink else Color(0x80FFFFFF), Motion.normal(), label = "chapter")
            Row(Modifier.fillMaxWidth().clickable { vm.goInBook(p.book.id, c.startMs.toLong()) }.padding(vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
                Line(c.title.ifEmpty { "Chapter ${i + 1}" }, Ui.t2, Modifier.weight(1f).padding(end = 12.dp), color = ink, lines = 2)
                Line(ViewTransforms.formatTime((c.endMs - c.startMs).toLong()), Ui.t4, color = ink)
            }
        }
    }
}

// ---- places that wait -----------------------------------------------------------------------------------------

/** Sends what was heard without the server once it may be there again, also when the app is not open. Runs only while something waits. */
class PlacesJob : android.app.job.JobService() {
    override fun onStartJob(p: android.app.job.JobParameters): Boolean {
        val a = app
        a.launchBg { runCatching { a.core.booksSync() }; plan(a, again = true); jobFinished(p, false) }
        return true
    }
    override fun onStopJob(p: android.app.job.JobParameters) = true

    companion object {
        private const val ID = 7302
        /** Background thread only. Away on another Wi-Fi it looks again every quarter of an hour. */
        fun plan(a: MusicApp, again: Boolean = false) {
            if (!a.coreReady || !runCatching { a.core.booksUnsent() }.getOrDefault(false)) return
            val net = if (a.core.booksAtHomeOnly()) android.app.job.JobInfo.NETWORK_TYPE_UNMETERED else android.app.job.JobInfo.NETWORK_TYPE_ANY
            a.getSystemService(android.app.job.JobScheduler::class.java).schedule(
                android.app.job.JobInfo.Builder(ID, android.content.ComponentName(a, PlacesJob::class.java)).setRequiredNetworkType(net).setMinimumLatency(if (again) 15 * 60_000L else 1_000L).build(),
            )
        }
    }
}

// ---- downloads ----------------------------------------------------------------------------------------------

/** Fetches books one after the other, also while the phone lies locked. What was fetched stays when it is interrupted; the next try goes on from there. */
class BookDownloads : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val waiting = ArrayDeque<String>()
    private var running = false

    override fun onBind(i: Intent?): IBinder? = null

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Audiobook downloads", NotificationManager.IMPORTANCE_LOW))
        if (Build.VERSION.SDK_INT >= 29) startForeground(ID, card("Audiobook", 0), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(ID, card("Audiobook", 0))
        i?.getStringExtra(BOOK)?.let { if (it !in waiting) waiting += it }
        if (!running) { running = true; scope.launch(Dispatchers.Main) { work(manager) } }
        return START_NOT_STICKY
    }

    private suspend fun work(manager: NotificationManager) {
        val awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "music:books")
        awake.acquire(3 * 60 * 60 * 1000L)
        try {
            while (true) {
                val id = waiting.removeFirstOrNull() ?: break
                val job = scope.launch {
                    runCatching { app.core.bookDownload(id) }.onFailure { app.postError("The download stopped. Try again when your server can be reached.") }
                }
                while (job.isActive) {
                    val b = kotlinx.coroutines.withContext(Dispatchers.IO) { runCatching { app.core.books().firstOrNull { it.id == id } }.getOrNull() }
                    if (b != null) manager.notify(ID, card(b.title, ((b.loading ?: 0f) * 100).toInt()))
                    kotlinx.coroutines.withTimeoutOrNull(1000) { job.join() }
                }
                app.booksChanged.tryEmit(Unit)
            }
        } finally {
            if (awake.isHeld) awake.release()
            running = false
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    /** Android allows this kind of work for some hours a day only. */
    override fun onTimeout(startId: Int, type: Int) { waiting.clear(); stopSelf() }
    override fun onDestroy() { scope.cancel(); super.onDestroy() }

    private fun card(title: String, percent: Int): Notification = Notification.Builder(this, CHANNEL).setSmallIcon(android.R.drawable.stat_sys_download).setContentTitle(title).setContentText("$percent %")
        .setProgress(100, percent, percent == 0).setOngoing(true).setOnlyAlertOnce(true)
        .setContentIntent(PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)).build()

    companion object {
        private const val CHANNEL = "books"
        private const val ID = 7301
        private const val BOOK = "book"
        fun start(c: Context, id: String) { c.startForegroundService(Intent(c, BookDownloads::class.java).putExtra(BOOK, id)) }
    }
}
