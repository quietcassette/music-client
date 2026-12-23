package dev.music.client

import androidx.compose.material.icons.automirrored.rounded.MenuBook
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.ContentTransform
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.core.tween
import android.Manifest
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.imePadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.LibraryMusic
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val vm: MainViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(SystemBarStyle.dark(0), SystemBarStyle.dark(0))
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) handleIntent(intent)
        lifecycleScope.launch { repeatOnLifecycle(Lifecycle.State.STARTED) { vm.stayReady() } }
        setContent {
            val notif = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
            LaunchedEffect(Unit) { if (Build.VERSION.SDK_INT >= 33) notif.launch(Manifest.permission.POST_NOTIFICATIONS) }
            App(vm)
        }
    }

    override fun onStart() { super.onStart(); app.updates.opened() }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    /** Share sheet text or a supported https link. Anything else is ignored; the link is validated again in [Links]. */
    private fun handleIntent(i: Intent?) {
        when (i?.action) {
            Intent.ACTION_SEND -> i.getStringExtra(Intent.EXTRA_TEXT)?.let { vm.openSharedText(it) }
            android.provider.MediaStore.INTENT_ACTION_MEDIA_PLAY_FROM_SEARCH -> vm.playback.playSpoken(i.getStringExtra(android.app.SearchManager.QUERY).orEmpty(), i.extras)
            Intent.ACTION_VIEW -> i.dataString?.let { vm.openLink(it) }
        }
        // A handled intent must not replay after rotation or recreation.
        i?.action = null
    }
}

private val PLACES = listOf("Home" to Icons.Rounded.Home, "Search" to Icons.Rounded.Search, "Library" to Icons.Rounded.LibraryMusic, "Local" to Icons.Rounded.FolderOpen, "Books" to Icons.AutoMirrored.Rounded.MenuBook)

/** The whole app: one backdrop, the pages on it, one control bar, and Theater over them. */
@Composable
fun App(vm: MainViewModel) {
    val tab by vm.tab.collectAsStateWithLifecycle()
    val place by vm.place.collectAsStateWithLifecycle()
    val theater by vm.theater.collectAsStateWithLifecycle()
    val queue by vm.queue.collectAsStateWithLifecycle()
    val message by vm.message.collectAsStateWithLifecycle()
    val snack = remember { SnackbarHostState() }
    LaunchedEffect(message) { message?.let { snack.showSnackbar(it); vm.dismissMessage() } }
    val art = rememberArt(queue?.current()?.coverUrl)
    BackHandler(enabled = place.depth > 0 || theater) { if (theater) vm.theater.value = false else vm.pop() }

    MusicTheme(art.accent) {
        CompositionLocalProvider(LocalVm provides vm) {
            Box(Modifier.fillMaxSize()) {
                Backdrop(art, veil = true)
                Column(Modifier.fillMaxSize().statusBarsPadding().imePadding()) {
                    // Each destination keeps its own state (scroll position, filters) while it is on a back stack.
                    val holder = rememberSaveableStateHolder()
                    val top = place.top
                    Box(Modifier.weight(1f)) {
                        AnimatedContent(place, Modifier.fillMaxSize(), { turn(initialState, targetState) }, contentKey = { it.key }, label = "page") { p ->
                            holder.SaveableStateProvider(p.key) { Destination(p.tab, p.top) }
                        }
                        SnackbarHost(snack, Modifier.align(Alignment.BottomCenter)) { Snackbar(it, shape = Ui.r, containerColor = Ui.float, contentColor = Ui.ink) }
                    }
                    // Google's page gets all the room, above all with the keyboard open.
                    if (top == Dest.GoogleSignIn) Spacer(Modifier.navigationBarsPadding()) else {
                        ControlBar()
                        Row(Modifier.fillMaxWidth().navigationBarsPadding()) {
                            PLACES.forEachIndexed { i, (label, icon) ->
                                val on = tab == i
                                val tint by animateColorAsState(if (on) LocalAccent.current else Ui.ink2, Motion.normal(), label = "tab")
                                val word by animateColorAsState(if (on) Ui.ink else Ui.ink2, Motion.normal(), label = "tab name")
                                val touch = remember { MutableInteractionSource() }
                                Column(
                                    Modifier.weight(1f).press(touch).clickable(touch, null, role = Role.Tab) { vm.selectTab(i) }.padding(top = 7.dp, bottom = 8.dp),
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                ) {
                                    Icon(icon, null, Modifier.size(25.dp), tint = tint)
                                    Line(label, Ui.t5.copy(fontWeight = Ui.t3.fontWeight), color = word)
                                }
                            }
                        }
                    }
                }
                AnimatedVisibility(theater, enter = slideInVertically(Motion.slow()) { it }, exit = slideOutVertically(Motion.page()) { it }) { Theater(art, theater) }
                TrackMenu()
                ChannelSheet()
            }
        }
    }
}

/** The page on screen: the open tab and what lies on top of it. */
data class Place(val tab: Int, val top: Dest?, val depth: Int) { val key get() = "$tab/$top/$depth" }

/** Deeper comes from the right, back from the left, another tab only fades. The old page is gone almost at once. */
private fun turn(from: Place, to: Place): ContentTransform {
    // Google's page is a web view: it does not take part.
    if (from.top == Dest.GoogleSignIn || to.top == Dest.GoogleSignIn) return ContentTransform(EnterTransition.None, ExitTransition.None, sizeTransform = null)
    val side = if (from.tab != to.tab) 0 else if (to.depth >= from.depth) 1 else -1
    return ContentTransform(fadeIn(Motion.page()) + slideInHorizontally(Motion.page()) { side * it / 8 }, fadeOut(tween(110)), sizeTransform = null)
}

@Composable
private fun Destination(tab: Int, top: Dest?) {
    when (top) {
        null -> when (tab) { 0 -> HomePage(); 1 -> SearchPage(); 2 -> LibraryPage(); 3 -> LocalPage(); else -> BooksPage() }
        Dest.Settings -> SettingsPage()
        Dest.GoogleSignIn -> GoogleSignInScreen()
        Dest.Liked -> LikedPage()
        is Dest.PlaylistDetail -> PlaylistPage(top.id, top.title, top.cover)
        is Dest.AlbumDetail -> AlbumPage(top.id)
        is Dest.ArtistDetail -> ArtistPage(top.id)
        is Dest.BookDetail -> BookDetailPage(top.id)
        is Dest.MoodDetail -> MoodPage(top.id, top.name)
    }
}
