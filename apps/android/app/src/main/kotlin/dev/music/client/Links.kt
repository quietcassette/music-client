package dev.music.client

import java.net.URI
import java.net.URLDecoder

/**
 * YouTube / YouTube Music link handling (REQUIREMENTS.md 17): strict scheme, host, path and id validation
 * (port of the Windows `links.rs`). A link is only ever turned into an entity id the core resolves through its
 * normal API; nothing here fetches anything or carries credentials/session headers. Pure JVM: unit-tested.
 */
sealed interface LinkEntity {
    val id: String
    data class Track(override val id: String) : LinkEntity
    data class Album(override val id: String) : LinkEntity
    data class Playlist(override val id: String) : LinkEntity
    data class Artist(override val id: String) : LinkEntity
}

enum class LinkError(val message: String) {
    Malformed("That is not a valid link."),
    UnsupportedScheme("Only https YouTube links are supported."),
    UnsupportedHost("Only YouTube and YouTube Music links are supported."),
    UnsupportedPath("This kind of YouTube link is not supported (songs, albums, playlists and artists are)."),
    BadId("The link contains an invalid id."),
}

class LinkException(val error: LinkError) : Exception(error.message)

object Links {
    private val HOSTS = setOf("music.youtube.com", "www.youtube.com", "youtube.com", "m.youtube.com", "youtu.be")
    private val URL_IN_TEXT = Regex("""https?://[^\s<>"']+""", RegexOption.IGNORE_CASE)

    private fun idChars(s: String) = s.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' || it == '_' }
    fun validVideoId(s: String) = s.length == 11 && idChars(s)
    fun validPlaylistId(s: String) = s.length in 2..80 && idChars(s)
    fun validAlbumId(s: String) = s.startsWith("MPREb_") && s.length <= 64 && idChars(s)
    fun validChannelId(s: String) = s.length == 24 && s.startsWith("UC") && idChars(s)

    /** Share-sheet text may carry a title around the link: take the first URL in it. */
    fun parseSharedText(text: String): Result<LinkEntity> {
        val url = URL_IN_TEXT.find(text.trim())?.value ?: return Result.failure(LinkException(LinkError.Malformed))
        return parse(url)
    }

    fun parse(input: String): Result<LinkEntity> = try {
        Result.success(parseOrThrow(input))
    } catch (e: LinkException) {
        Result.failure(e)
    }

    private fun parseOrThrow(input: String): LinkEntity {
        val t = input.trim().trim('<', '>', '"', '\'')
        if (t.length > 2048 || t.isEmpty()) throw LinkException(LinkError.Malformed)
        val u = try { URI(t) } catch (_: Exception) { throw LinkException(LinkError.Malformed) }
        if (u.scheme?.lowercase() != "https") {
            throw LinkException(if (u.scheme == null) LinkError.Malformed else LinkError.UnsupportedScheme)
        }
        if (u.rawUserInfo != null || u.port != -1) throw LinkException(LinkError.UnsupportedHost)
        val host = u.host?.lowercase() ?: throw LinkException(LinkError.Malformed)
        if (host !in HOSTS) throw LinkException(LinkError.UnsupportedHost)
        val segs = (u.rawPath ?: "").split('/').filter { it.isNotEmpty() }
        val q = queryOf(u.rawQuery)
        if (host == "youtu.be") {
            return when (segs.size) {
                1 -> if (validVideoId(segs[0])) LinkEntity.Track(segs[0]) else throw LinkException(LinkError.BadId)
                else -> throw LinkException(LinkError.UnsupportedPath)
            }
        }
        return when {
            segs == listOf("watch") -> {
                q["v"]?.let { return if (validVideoId(it)) LinkEntity.Track(it) else throw LinkException(LinkError.BadId) }
                val l = q["list"] ?: throw LinkException(LinkError.UnsupportedPath)
                if (validPlaylistId(l)) LinkEntity.Playlist(l) else throw LinkException(LinkError.BadId)
            }
            segs == listOf("playlist") -> {
                val l = q["list"] ?: throw LinkException(LinkError.UnsupportedPath)
                if (validPlaylistId(l)) LinkEntity.Playlist(l) else throw LinkException(LinkError.BadId)
            }
            segs.size == 2 && segs[0] == "browse" -> {
                val id = segs[1]
                when {
                    validAlbumId(id) -> LinkEntity.Album(id)
                    validChannelId(id) -> LinkEntity.Artist(id)
                    id.startsWith("VL") && validPlaylistId(id.removePrefix("VL")) -> LinkEntity.Playlist(id.removePrefix("VL"))
                    else -> throw LinkException(LinkError.BadId)
                }
            }
            segs.size == 2 && segs[0] == "channel" ->
                if (validChannelId(segs[1])) LinkEntity.Artist(segs[1]) else throw LinkException(LinkError.BadId)
            else -> throw LinkException(LinkError.UnsupportedPath)
        }
    }

    private fun queryOf(raw: String?): Map<String, String> {
        if (raw.isNullOrEmpty()) return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (p in raw.split('&')) {
            val i = p.indexOf('=')
            if (i <= 0) continue
            val k = decode(p.substring(0, i))
            if (k !in out) out[k] = decode(p.substring(i + 1))
        }
        return out
    }

    private fun decode(s: String) = try { URLDecoder.decode(s, "UTF-8") } catch (_: Exception) { s }

    /** Clean public link (no credentials, no tracking parameters), or null when the id is not valid. */
    fun publicLink(e: LinkEntity): String? = when (e) {
        is LinkEntity.Track -> if (validVideoId(e.id)) "https://music.youtube.com/watch?v=${e.id}" else null
        is LinkEntity.Album -> if (validAlbumId(e.id)) "https://music.youtube.com/browse/${e.id}" else null
        is LinkEntity.Playlist -> if (validPlaylistId(e.id)) "https://music.youtube.com/playlist?list=${e.id}" else null
        is LinkEntity.Artist -> if (validChannelId(e.id)) "https://music.youtube.com/channel/${e.id}" else null
    }
}
