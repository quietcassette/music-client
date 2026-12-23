package dev.music.client

import androidx.compose.foundation.clickable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Person
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import uniffi.music_android.AuthStatus
import uniffi.music_android.Preset
import uniffi.music_android.QualitySettings

@Composable
fun Toggle(on: Boolean, onChange: (Boolean) -> Unit) = Switch(
    on, onChange,
    colors = SwitchDefaults.colors(
        checkedTrackColor = LocalAccent.current, checkedThumbColor = Ui.onWhite, uncheckedTrackColor = Ui.tone2, uncheckedThumbColor = Color.White,
        uncheckedBorderColor = Color.Transparent, checkedBorderColor = Color.Transparent,
    ),
)

private fun LazyListScope.group(title: String, content: @Composable () -> Unit) = item(key = title) {
    Column(Modifier.fillMaxWidth().animateContentSize(Motion.normal()).padding(horizontal = Ui.gut, vertical = 14.dp), Arrangement.spacedBy(12.dp)) { Line(title, Ui.t2); content() }
}

@Composable
fun Choice(label: String, note: String, on: Boolean, onChange: (Boolean) -> Unit) = Row(verticalAlignment = Alignment.CenterVertically) {
    Column(Modifier.weight(1f).padding(end = 14.dp)) { Line(label, Ui.t3, lines = 2); Line(note, Ui.t4, lines = 4) }
    Toggle(on, onChange)
}

private val QUALITY = listOf(Preset.DATA_SAVER to "Data saver", Preset.NORMAL to "Normal", Preset.HIGH to "High", Preset.MAXIMUM to "Maximum")

@Composable
fun SettingsPage() {
    val vm = LocalVm.current
    val auth by vm.auth.collectAsStateWithLifecycle()
    val channels by vm.channels.collectAsStateWithLifecycle()
    val quality by vm.quality.collectAsStateWithLifecycle()
    val cache by vm.cacheMb.collectAsStateWithLifecycle()
    val similar by vm.similarOn.collectAsStateWithLifecycle()
    val timed by vm.timedLyrics.collectAsStateWithLifecycle()
    val local by vm.localStatus.collectAsStateWithLifecycle()
    val app = androidx.compose.ui.platform.LocalContext.current.app
    // A new version is the first thing on the page; decided when it opens, so that nothing moves under the finger.
    val updateFirst = remember { app.updates.state.value.let { it is Update.Available || it is Update.Loading || it is Update.Ready } }
    var cookie by remember { mutableStateOf("") }
    var manual by rememberSaveable { mutableStateOf(false) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 28.dp)) {
        item { PageHead("Settings", back = true) }
        if (updateFirst) group("Updates") { UpdateSettings() }
        group("Account") {
            val signedIn = auth == AuthStatus.AUTHENTICATED
            Line(
                when (auth) {
                    AuthStatus.AUTHENTICATED -> "Signed in"; AuthStatus.VALIDATING -> "Checking your sign-in…"; AuthStatus.INVALID_OR_EXPIRED -> "Your sign-in has expired"
                    AuthStatus.TEMPORARILY_UNAVAILABLE -> "Signed in, but YouTube Music can’t be reached"; else -> "Not signed in. Most songs need an account with Premium."
                }, Ui.t4, lines = 3,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Btn(if (signedIn) "Use another account" else "Sign in with Google", main = !signedIn) { vm.push(Dest.GoogleSignIn) }
                if (auth != AuthStatus.NO_SESSION && auth != AuthStatus.GUEST) Btn("Sign out") { vm.signOut() }
            }
            Line("You sign in on Google’s own page. Only the YouTube Music session is kept, encrypted on this phone.", Ui.t4, lines = 4)
            Btn(if (manual) "Hide" else "Paste a cookie instead") { manual = !manual }
            if (manual) {
                BasicTextField(
                    cookie, { cookie = it }, Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(Ui.r).background(Ui.tone2).padding(14.dp), textStyle = Ui.t4.copy(color = Ui.ink), maxLines = 3,
                    cursorBrush = SolidColor(LocalAccent.current), visualTransformation = PasswordVisualTransformation(),
                )
                Btn("Import", main = true, enabled = cookie.isNotBlank()) { vm.importCookies(cookie); cookie = "" }
            }
        }
        if (channels.isNotEmpty()) group("Channel") {
            Line("Each channel of your account has its own playlists and likes.", Ui.t4, lines = 3)
            ChannelList(channels) { vm.chooseChannel(it) }
        }
        group("Audio quality") {
            Line("On Wi-Fi", Ui.t4); Seg(QUALITY, quality.wifi) { vm.setQuality(QualitySettings(it, quality.cellular)) }
            Line("On mobile data", Ui.t4); Seg(QUALITY, quality.cellular) { vm.setQuality(QualitySettings(quality.wifi, it)) }
        }
        group("Playback") {
            Choice("Keep playing similar songs", "When little is left in the queue, songs like the one playing are added after yours.", similar) { vm.setSimilar(it) }
            Choice("Synced lyrics", "From LRCLIB. Sends the song’s title, artist, album and length.", timed) { vm.setTimedLyrics(it) }
        }
        group("Songs kept on this phone") {
            Line("Played songs start faster and use no data the next time.", Ui.t4, lines = 3)
            Seg(listOf(128L to "128 MB", 512L to "512 MB", 1024L to "1 GB", 2048L to "2 GB"), cache) { vm.setCacheMb(it) }
        }
        group("Local files") {
            Line(if (local.songs > 0u) "${local.songs} songs, ${local.albums} albums. Files are only read, never changed." else "Play the music files on this phone.", Ui.t4, lines = 3)
            Btn("Open Local files") { vm.selectTab(3) }
        }
        group("If music stops in the background") { Line("Open Android’s settings for this app and set Battery to Unrestricted.", Ui.t4, lines = 3) }
        if (!updateFirst) group("Updates") { UpdateSettings() }
        group("About") { Line("Not made by or connected with Google or YouTube.", Ui.t4, lines = 3) }
    }
}

@Composable
private fun ChannelList(all: List<uniffi.music_android.AccountChannel>, onPick: (String) -> Unit) = Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
    for (c in all) Row(Modifier.fillMaxWidth().clip(Ui.rs).clickable(role = androidx.compose.ui.semantics.Role.RadioButton) { onPick(c.id) }.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Cover(c.photo, 44.dp, shape = androidx.compose.foundation.shape.CircleShape, icon = Icons.Rounded.Person, px = 144)
        Column(Modifier.weight(1f).padding(start = 14.dp)) { Line(c.name, Ui.t3, color = if (c.chosen) LocalAccent.current else Ui.ink); Line(c.handle, Ui.t4) }
        if (c.chosen) androidx.compose.material3.Icon(Icons.Rounded.Check, "Chosen", tint = LocalAccent.current)
    }
}

/** Asked once after signing in, when the account has more than one channel. */
@Composable
fun ChannelSheet() {
    val vm = LocalVm.current
    val ask by vm.askChannel.collectAsStateWithLifecycle()
    val all by vm.channels.collectAsStateWithLifecycle()
    if (!ask || all.isEmpty()) return
    // Closed without an answer: the one in use stays.
    Sheet({ vm.chooseChannel(all.first { it.chosen }.id) }) {
        Column(Modifier.padding(horizontal = Ui.gut, vertical = 6.dp), Arrangement.spacedBy(12.dp)) {
            Line("Which channel do you use for music?", Ui.t2, lines = 2)
            Line("Your account has ${all.size} channels, and each has its own playlists and likes. You can change this later in Settings.", Ui.t4, lines = 4)
            ChannelList(all) { vm.chooseChannel(it) }
        }
    }
}

object BuildInfo { fun version(c: android.content.Context): String = runCatching { c.packageManager.getPackageInfo(c.packageName, 0).versionName }.getOrNull() ?: "" }
