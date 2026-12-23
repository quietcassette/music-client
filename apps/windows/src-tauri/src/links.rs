//! YouTube / YouTube Music link handling (spec 17): strict validation, entity recognition and
//! clean public link generation. Never fetches anything and never forwards credentials: a link
//! is only ever turned into an entity id that the core resolves through its normal API.

use serde::Serialize;
use url::Url;

pub const SCHEME: &str = "ytmusic-client";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum Entity {
    Track(String),
    Album(String),
    Playlist(String),
    Artist(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    Malformed,
    UnsupportedScheme,
    UnsupportedHost,
    UnsupportedPath,
    BadId,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            LinkError::Malformed => "That is not a valid link.",
            LinkError::UnsupportedScheme => "Only https YouTube links are supported.",
            LinkError::UnsupportedHost => "Only YouTube and YouTube Music links are supported.",
            LinkError::UnsupportedPath => "This kind of YouTube link is not supported (songs, albums, playlists and artists are).",
            LinkError::BadId => "The link contains an invalid id.",
        })
    }
}

const HOSTS: &[&str] = &["music.youtube.com", "www.youtube.com", "youtube.com", "m.youtube.com", "youtu.be"];

fn id_chars(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn valid_video_id(s: &str) -> bool {
    s.len() == 11 && id_chars(s)
}
pub fn valid_playlist_id(s: &str) -> bool {
    (2..=80).contains(&s.len()) && id_chars(s)
}
pub fn valid_album_id(s: &str) -> bool {
    s.starts_with("MPREb_") && s.len() <= 64 && id_chars(s)
}
pub fn valid_channel_id(s: &str) -> bool {
    s.len() == 24 && s.starts_with("UC") && id_chars(s)
}

fn query<'a>(u: &'a Url, key: &str) -> Option<String> {
    u.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
}

/// Parse a user-supplied link: pasted text, clipboard, or a custom-URI launch argument.
pub fn parse(input: &str) -> Result<Entity, LinkError> {
    let t = input.trim().trim_matches(|c| c == '<' || c == '>' || c == '"' || c == '\'');
    if t.len() > 2048 {
        return Err(LinkError::Malformed);
    }
    let u = Url::parse(t).map_err(|_| LinkError::Malformed)?;
    if u.scheme() == SCHEME {
        return parse_custom(&u);
    }
    parse_web(&u)
}

/// `ytmusic-client://open?url=<https link>` or the shorthand `ytmusic-client://watch?v=ID` etc.
fn parse_custom(u: &Url) -> Result<Entity, LinkError> {
    if let Some(inner) = query(u, "url") {
        let i = Url::parse(&inner).map_err(|_| LinkError::Malformed)?;
        return parse_web(&i);
    }
    let host = u.host_str().ok_or(LinkError::Malformed)?;
    let rebuilt = format!("https://music.youtube.com/{host}{}{}", u.path().trim_end_matches('/'), u.query().map(|q| format!("?{q}")).unwrap_or_default());
    parse_web(&Url::parse(&rebuilt).map_err(|_| LinkError::Malformed)?)
}

fn parse_web(u: &Url) -> Result<Entity, LinkError> {
    if u.scheme() != "https" {
        return Err(LinkError::UnsupportedScheme);
    }
    if !u.username().is_empty() || u.password().is_some() || u.port().is_some() {
        return Err(LinkError::UnsupportedHost);
    }
    let host = u.host_str().ok_or(LinkError::Malformed)?.to_ascii_lowercase();
    if !HOSTS.contains(&host.as_str()) {
        return Err(LinkError::UnsupportedHost);
    }
    let segs: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
    if host == "youtu.be" {
        return match segs.as_slice() {
            [id] if valid_video_id(id) => Ok(Entity::Track((*id).into())),
            [_] => Err(LinkError::BadId),
            _ => Err(LinkError::UnsupportedPath),
        };
    }
    match segs.as_slice() {
        ["watch"] => {
            if let Some(v) = query(u, "v") {
                return valid_video_id(&v).then_some(Entity::Track(v)).ok_or(LinkError::BadId);
            }
            let l = query(u, "list").ok_or(LinkError::UnsupportedPath)?;
            valid_playlist_id(&l).then_some(Entity::Playlist(l)).ok_or(LinkError::BadId)
        }
        ["playlist"] => {
            let l = query(u, "list").ok_or(LinkError::UnsupportedPath)?;
            valid_playlist_id(&l).then_some(Entity::Playlist(l)).ok_or(LinkError::BadId)
        }
        ["browse", id] => {
            if valid_album_id(id) {
                Ok(Entity::Album((*id).into()))
            } else if valid_channel_id(id) {
                Ok(Entity::Artist((*id).into()))
            } else if let Some(p) = id.strip_prefix("VL").filter(|p| valid_playlist_id(p)) {
                Ok(Entity::Playlist(p.into()))
            } else {
                Err(LinkError::BadId)
            }
        }
        ["channel", id] => valid_channel_id(id).then(|| Entity::Artist((*id).into())).ok_or(LinkError::BadId),
        _ => Err(LinkError::UnsupportedPath),
    }
}

/// Clean public link for an entity (no credentials, no tracking parameters).
pub fn public_link(e: &Entity) -> Result<String, LinkError> {
    match e {
        Entity::Track(id) if valid_video_id(id) => Ok(format!("https://music.youtube.com/watch?v={id}")),
        Entity::Album(id) if valid_album_id(id) => Ok(format!("https://music.youtube.com/browse/{id}")),
        Entity::Playlist(id) if valid_playlist_id(id) => Ok(format!("https://music.youtube.com/playlist?list={id}")),
        Entity::Artist(id) if valid_channel_id(id) => Ok(format!("https://music.youtube.com/channel/{id}")),
        _ => Err(LinkError::BadId),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Entity {
        parse(s).unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    #[test]
    fn tracks() {
        let want = Entity::Track("dQw4w9WgXcQ".into());
        assert_eq!(t("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RDAMVMdQw4w9WgXcQ"), want);
        assert_eq!(t("https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=abc"), want);
        assert_eq!(t("https://youtu.be/dQw4w9WgXcQ?si=x"), want);
        assert_eq!(t("  <https://m.youtube.com/watch?v=dQw4w9WgXcQ>  "), want);
    }

    #[test]
    fn playlists_albums_artists() {
        assert_eq!(t("https://music.youtube.com/playlist?list=PLabc123_-xyz"), Entity::Playlist("PLabc123_-xyz".into()));
        assert_eq!(t("https://music.youtube.com/browse/VLPLabc123"), Entity::Playlist("PLabc123".into()));
        assert_eq!(t("https://music.youtube.com/browse/MPREb_abcDEF123"), Entity::Album("MPREb_abcDEF123".into()));
        let ch = "UCabcdefghijklmnopqrstuv";
        assert_eq!(ch.len(), 24);
        assert_eq!(t(&format!("https://music.youtube.com/channel/{ch}")), Entity::Artist(ch.into()));
        assert_eq!(t(&format!("https://music.youtube.com/browse/{ch}")), Entity::Artist(ch.into()));
    }

    #[test]
    fn rejects_bad_scheme_host_path_and_ids() {
        assert_eq!(parse("http://music.youtube.com/watch?v=dQw4w9WgXcQ"), Err(LinkError::UnsupportedScheme));
        assert_eq!(parse("https://evil.example/watch?v=dQw4w9WgXcQ"), Err(LinkError::UnsupportedHost));
        assert_eq!(parse("https://music.youtube.com.evil.example/watch?v=dQw4w9WgXcQ"), Err(LinkError::UnsupportedHost));
        assert_eq!(parse("https://user:pw@music.youtube.com/watch?v=dQw4w9WgXcQ"), Err(LinkError::UnsupportedHost));
        assert_eq!(parse("https://music.youtube.com:8443/watch?v=dQw4w9WgXcQ"), Err(LinkError::UnsupportedHost));
        assert_eq!(parse("https://music.youtube.com/feed/history"), Err(LinkError::UnsupportedPath));
        assert_eq!(parse("https://music.youtube.com/watch?v=short"), Err(LinkError::BadId));
        assert_eq!(parse("https://music.youtube.com/watch?v=dQw4w9Wg%2FQ"), Err(LinkError::BadId));
        assert_eq!(parse("javascript:alert(1)"), Err(LinkError::UnsupportedScheme));
        assert_eq!(parse("just some text"), Err(LinkError::Malformed));
    }

    #[test]
    fn custom_uri() {
        let want = Entity::Track("dQw4w9WgXcQ".into());
        assert_eq!(t("ytmusic-client://watch?v=dQw4w9WgXcQ"), want);
        assert_eq!(t("ytmusic-client://open?url=https%3A%2F%2Fmusic.youtube.com%2Fwatch%3Fv%3DdQw4w9WgXcQ"), want);
        assert_eq!(parse("ytmusic-client://open?url=https%3A%2F%2Fevil.example%2Fwatch%3Fv%3DdQw4w9WgXcQ"), Err(LinkError::UnsupportedHost));
    }

    #[test]
    fn public_links_are_clean() {
        assert_eq!(public_link(&Entity::Track("dQw4w9WgXcQ".into())).unwrap(), "https://music.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(public_link(&Entity::Playlist("PLabc".into())).unwrap(), "https://music.youtube.com/playlist?list=PLabc");
        assert_eq!(public_link(&Entity::Album("MPREb_x1".into())).unwrap(), "https://music.youtube.com/browse/MPREb_x1");
        assert!(public_link(&Entity::Track("bad id".into())).is_err());
    }
}
