package dev.music.client

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LinksTest {
    private fun ok(s: String) = Links.parse(s).getOrThrow()
    private fun err(s: String) = (Links.parse(s).exceptionOrNull() as LinkException).error

    @Test fun trackLinks() {
        assertEquals(LinkEntity.Track("dQw4w9WgXcQ"), ok("https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=abc&list=RDx"))
        assertEquals(LinkEntity.Track("dQw4w9WgXcQ"), ok("https://youtu.be/dQw4w9WgXcQ?si=zzz"))
        assertEquals(LinkEntity.Track("dQw4w9WgXcQ"), ok("  <https://www.youtube.com/watch?v=dQw4w9WgXcQ>  "))
    }
    @Test fun albumArtistPlaylist() {
        assertEquals(LinkEntity.Album("MPREb_abc123"), ok("https://music.youtube.com/browse/MPREb_abc123"))
        assertEquals(LinkEntity.Artist("UC" + "a".repeat(22)), ok("https://music.youtube.com/channel/UC" + "a".repeat(22)))
        assertEquals(LinkEntity.Playlist("PLabc"), ok("https://music.youtube.com/playlist?list=PLabc"))
        assertEquals(LinkEntity.Playlist("PLabc"), ok("https://music.youtube.com/browse/VLPLabc"))
    }
    @Test fun rejectsBadSchemeHostPathId() {
        assertEquals(LinkError.UnsupportedScheme, err("http://music.youtube.com/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedScheme, err("javascript://music.youtube.com/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedHost, err("https://evil.example/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedHost, err("https://music.youtube.com.evil.example/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedHost, err("https://user:pw@music.youtube.com/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedHost, err("https://music.youtube.com:8443/watch?v=dQw4w9WgXcQ"))
        assertEquals(LinkError.UnsupportedPath, err("https://www.youtube.com/feed/history"))
        assertEquals(LinkError.BadId, err("https://music.youtube.com/watch?v=short"))
        assertEquals(LinkError.BadId, err("https://music.youtube.com/watch?v=dQw4w9WgXc%2F"))
        assertEquals(LinkError.Malformed, err("not a link"))
    }
    @Test fun sharedTextTakesFirstUrl() {
        val t = "Listen to this song https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=x via app"
        assertEquals(LinkEntity.Track("dQw4w9WgXcQ"), Links.parseSharedText(t).getOrThrow())
        assertTrue(Links.parseSharedText("no url here").isFailure)
    }
    @Test fun publicLinksAreCleanAndValidated() {
        assertEquals("https://music.youtube.com/watch?v=dQw4w9WgXcQ", Links.publicLink(LinkEntity.Track("dQw4w9WgXcQ")))
        assertNull(Links.publicLink(LinkEntity.Track("bad")))
        assertEquals("https://music.youtube.com/playlist?list=PLabc", Links.publicLink(LinkEntity.Playlist("PLabc")))
    }
}
