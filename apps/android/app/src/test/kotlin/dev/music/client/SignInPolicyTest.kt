package dev.music.client

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SignInPolicyTest {
    @Test fun navigationAllowlist() {
        for (u in listOf(
            "https://accounts.google.com/ServiceLogin", "https://music.youtube.com/", "https://www.gstatic.com/x",
            "https://lh3.googleusercontent.com/a", "https://consent.youtube.com/m",
        )) assertTrue(u, SignInPolicy.hostAllowed(u))
        for (u in listOf(
            "http://accounts.google.com/", "https://evilgoogle.com/", "https://google.com.evil.io/",
            "https://accounts.google.com:8443/", "https://u@accounts.google.com/", "file:///sdcard/x",
            "intent://x#Intent;end", "javascript:alert(1)", "https://example.com/", "", "not a url",
        )) assertFalse(u, SignInPolicy.hostAllowed(u))
        assertFalse(SignInPolicy.hostAllowed(null))
    }

    @Test fun musicHostOnly() {
        assertTrue(SignInPolicy.isMusicHost("https://music.youtube.com/library"))
        assertFalse(SignInPolicy.isMusicHost("https://www.youtube.com/"))
        assertFalse(SignInPolicy.isMusicHost("http://music.youtube.com/"))
        assertFalse(SignInPolicy.isMusicHost(null))
    }

    @Test fun theStoreIsNeverOpenedButEndsTheSignIn() {
        for (u in listOf("https://play.google.com/store/apps/details?id=x", "market://details?id=x", "intent://music.youtube.com/#Intent;scheme=vnd.youtube.music;end")) assertTrue(u, SignInPolicy.isStore(u))
        for (u in listOf("https://accounts.google.com/", "https://music.youtube.com/", "https://play.google.com.evil.io/", null)) assertFalse(SignInPolicy.isStore(u))
    }

    @Test fun sessionRule() {
        assertTrue(SignInPolicy.sessionComplete("SAPISID=a; __Secure-3PAPISID=b; X=1"))
        assertTrue(SignInPolicy.sessionComplete("SAPISID=a; SID=c"))
        assertFalse(SignInPolicy.sessionComplete("SAPISID=a"))
        assertFalse(SignInPolicy.sessionComplete("SID=c; __Secure-3PAPISID=b"))
        assertFalse(SignInPolicy.sessionComplete("SAPISID=; SID=c"))
        assertFalse(SignInPolicy.sessionComplete(null))
        assertFalse(SignInPolicy.sessionComplete(""))
    }
}
