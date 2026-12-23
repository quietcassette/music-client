package dev.music.client

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import java.net.URI

/**
 * Pure rules for the in-app Google sign-in (JVM-testable). The app never sees the password: Google's own
 * page runs in a WebView and only the resulting `music.youtube.com` session cookies are read.
 */
object SignInPolicy {
    const val LOGIN_URL = "https://accounts.google.com/ServiceLogin?continue=https://music.youtube.com"
    const val MUSIC_URL = "https://music.youtube.com"
    private const val MUSIC_HOST = "music.youtube.com"
    private val TRUSTED = listOf("google.com", "youtube.com", "gstatic.com", "googleusercontent.com")

    /** YouTube Music sends phones on to its app in the store. By then the sign-in is done. */
    fun isStore(url: String?): Boolean {
        val u = try { URI(url ?: return false) } catch (_: Exception) { return false }
        return u.scheme == "market" || u.scheme == "intent" || u.host?.lowercase() == "play.google.com"
    }

    /** https only, no userinfo/port, host is a trusted domain or a subdomain of one. */
    fun hostAllowed(url: String?): Boolean {
        val u = try { URI(url ?: return false) } catch (_: Exception) { return false }
        if (u.scheme != "https" || u.userInfo != null || u.port != -1) return false
        val h = u.host?.lowercase() ?: return false
        return TRUSTED.any { h == it || h.endsWith(".$it") }
    }

    fun isMusicHost(url: String?): Boolean =
        try { URI(url ?: return false).let { it.scheme == "https" && it.host?.lowercase() == MUSIC_HOST } } catch (_: Exception) { false }

    /** `SAPISID` plus `__Secure-3PAPISID` or `SID`, all non-empty. */
    fun sessionComplete(cookieHeader: String?): Boolean {
        if (cookieHeader.isNullOrBlank()) return false
        val m = cookieHeader.split(';').mapNotNull {
            val i = it.indexOf('='); if (i <= 0) null else it.substring(0, i).trim() to it.substring(i + 1).trim()
        }.toMap()
        fun has(n: String) = !m[n].isNullOrEmpty()
        return has("SAPISID") && (has("__Secure-3PAPISID") || has("SID"))
    }
}

/** Wipe every trace the sign-in left in the WebView stack. Safe to call more than once. */
private fun wipeWebState(web: WebView?) {
    val cm = CookieManager.getInstance()
    cm.removeAllCookies(null)
    cm.removeSessionCookies(null)
    cm.flush()
    WebStorage.getInstance().deleteAllData()
    web?.apply {
        stopLoading()
        loadUrl("about:blank")
        clearHistory()
        clearCache(true)
        clearFormData()
        (parent as? ViewGroup)?.removeView(this)
        removeAllViews()
        destroy()
    }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
fun GoogleSignInScreen() {
    val vm = LocalVm.current
    val state = remember { object { var web: WebView? = null; var done = false } }
    DisposableEffect(Unit) {
        onDispose { wipeWebState(state.web); state.web = null }
    }
    // Back goes one step back in Google's pages first.
    var canGoBack by remember { mutableStateOf(false) }
    BackHandler(canGoBack) { state.web?.goBack() }
    Column(Modifier.fillMaxSize()) {
        PageHead("Sign in with Google", back = true)
        Text("Google’s own page. The app never sees your password.", Modifier.padding(horizontal = Ui.gut, vertical = 4.dp), style = Ui.t4)
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { ctx ->
                WebView(ctx).also { web ->
                    state.web = web
                    // Without a size of its own the page is laid out as if it had no height.
                    web.layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
                    // The WebView says what it is (no other browser's name), so Google sends its page for phones.
                    web.settings.apply {
                        javaScriptEnabled = true
                        domStorageEnabled = true
                        useWideViewPort = true
                        loadWithOverviewMode = true
                        allowFileAccess = false
                        allowContentAccess = false
                        setGeolocationEnabled(false)
                    }
                    val cm = CookieManager.getInstance()
                    cm.setAcceptCookie(true)
                    cm.setAcceptThirdPartyCookies(web, true)
                    fun check(url: String?) {
                        if (state.done || !SignInPolicy.isMusicHost(url) && !SignInPolicy.isStore(url)) return
                        val c = cm.getCookie(SignInPolicy.MUSIC_URL)
                        if (!SignInPolicy.sessionComplete(c)) return
                        state.done = true
                        // Cookie string goes straight to the core (Keystore-encrypted); then the WebView is wiped.
                        vm.completeSignIn(c!!)
                    }
                    web.webViewClient = object : WebViewClient() {
                        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                            val url = request.url.toString()
                            if (SignInPolicy.isStore(url)) { check(url); return true }
                            return !SignInPolicy.hostAllowed(url)
                        }
                        override fun onPageStarted(view: WebView, url: String?, favicon: Bitmap?) {
                            if (url != null && url != "about:blank" && !SignInPolicy.hostAllowed(url)) view.stopLoading()
                        }
                        override fun onPageFinished(view: WebView, url: String?) = check(url)
                        override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
                            canGoBack = view.canGoBack()
                            check(url)
                        }
                    }
                    // Start from a clean jar so no earlier account leaks into this session.
                    cm.removeAllCookies { web.loadUrl(SignInPolicy.LOGIN_URL) }
                }
            },
        )
    }
}
