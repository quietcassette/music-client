//! Mood/genre browsing and playlist-description parsing (Phase 7.1). Pure functions over InnerTube browse
//! responses, so they are tested offline with small fixtures. Verified live (guest, no personal data) against
//! `FEmusic_moods_and_genres` and `FEmusic_moods_and_genres_category`, 2026-12-11.

use crate::domain::{AlbumMeta, ArtistMeta, MoodCategory, MoodSection, PlaylistMeta, SearchItem, TrackMeta};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MOODS_BROWSE_ID: &str = "FEmusic_moods_and_genres";
pub const MOOD_CATEGORY_BROWSE_ID: &str = "FEmusic_moods_and_genres_category";

pub fn moods_browse_id() -> &'static str {
    MOODS_BROWSE_ID
}

fn sections(v: &Value) -> Option<&Vec<Value>> {
    v.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")?.as_array()
}

fn runs_text(v: &Value) -> String {
    v.get("runs").and_then(|r| r.as_array()).map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect::<String>()).unwrap_or_default()
}

/// Moods & moments plus genres, in provider order. The first section ("Moods & moments") is flagged `is_mood`.
pub fn parse_moods(v: &Value) -> Vec<MoodCategory> {
    let mut out = Vec::new();
    for (i, s) in sections(v).into_iter().flatten().enumerate() {
        let Some(grid) = s.get("gridRenderer") else { continue };
        let title = runs_text(&grid["header"]["gridHeaderRenderer"]["title"]).to_lowercase();
        let is_mood = title.contains("mood") || (title.is_empty() && i == 0);
        for it in grid["items"].as_array().into_iter().flatten() {
            let b = &it["musicNavigationButtonRenderer"];
            let name = runs_text(&b["buttonText"]);
            let ep = &b["clickCommand"]["browseEndpoint"];
            let (Some(params), true) = (ep["params"].as_str(), !name.is_empty()) else { continue };
            if ep["browseId"].as_str() != Some(MOOD_CATEGORY_BROWSE_ID) {
                continue;
            }
            out.push(MoodCategory {
                id: params.to_string(),
                name,
                is_mood,
                color: b["solid"]["leftStripeColor"].as_u64().map(|c| c as u32),
            });
        }
    }
    out
}

/// Playlist carousels of one mood or genre page. Only playlists (`VL...` browse ids); albums and others are skipped.
pub fn parse_mood_sections(v: &Value) -> Vec<MoodSection> {
    let mut out = Vec::new();
    for s in sections(v).into_iter().flatten() {
        let Some(c) = s.get("musicCarouselShelfRenderer") else { continue };
        let name = runs_text(&c["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
        let mut playlists = Vec::new();
        for it in c["contents"].as_array().into_iter().flatten() {
            let r = &it["musicTwoRowItemRenderer"];
            let Some(bid) = r["title"]["runs"][0]["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str() else { continue };
            let Some(id) = bid.strip_prefix("VL") else { continue };
            let thumbs = r["thumbnailRenderer"]["musicThumbnailRenderer"]["thumbnail"]["thumbnails"].as_array();
            let thumb = thumbs.and_then(|t| t.last()).and_then(|t| t["url"].as_str()).map(str::to_owned);
            playlists.push(PlaylistMeta { id: id.to_string(), title: runs_text(&r["title"]), thumbnail_url: thumb, track_count: None, owned: false });
        }
        if !name.is_empty() && !playlists.is_empty() {
            out.push(MoodSection { name, playlists });
        }
    }
    out
}

/// One shelf of the provider's home page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HomeShelf {
    pub title: String,
    pub items: Vec<SearchItem>,
}

/// Songs only: a row that says it is a video (or an episode) is left out, as everywhere in the app.
fn is_song(v: &Value) -> bool {
    crate::remote::find_key(v, "musicVideoType").is_none_or(|t| t == "MUSIC_VIDEO_TYPE_ATV")
}

fn tile(r: &Value) -> Option<SearchItem> {
    let title = runs_text(&r["title"]);
    if title.is_empty() {
        return None;
    }
    let cover = r.pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails").and_then(|t| t.as_array()).and_then(|t| t.last()).and_then(|t| t["url"].as_str()).map(str::to_owned);
    let by: Vec<(&str, &str)> = r["subtitle"]["runs"].as_array().into_iter().flatten()
        .filter_map(|x| Some((x["text"].as_str()?, x.pointer("/navigationEndpoint/browseEndpoint/browseId")?.as_str()?))).filter(|x| x.1.starts_with("UC")).collect();
    let names = by.iter().map(|x| x.0).collect::<Vec<_>>().join(", ");
    let last = |v: &Value| v["runs"].as_array().and_then(|r| r.last()).and_then(|r| r["text"].as_str()).unwrap_or_default().to_string();
    let artist_name = if names.is_empty() { last(&r["subtitle"]) } else { names };
    let artist_id = by.first().map(|x| x.1.to_string());
    let nav = &r["navigationEndpoint"];
    if let Some(id) = nav.pointer("/watchEndpoint/videoId").and_then(|v| v.as_str()) {
        return is_song(nav).then(|| SearchItem::Track(TrackMeta { id: id.into(), title, duration_s: None, artist_name, artist_id, album_id: None, album_title: None, cover_url: cover }));
    }
    let id = nav.pointer("/browseEndpoint/browseId")?.as_str()?;
    Some(if let Some(p) = id.strip_prefix("VL") {
        SearchItem::Playlist(PlaylistMeta { id: p.into(), title, thumbnail_url: cover, track_count: None, owned: false })
    } else if id.starts_with("MPREb_") {
        SearchItem::Album(AlbumMeta { id: id.into(), playlist_id: None, title, artist_name, artist_id, year: None, cover_url: cover })
    } else if id.starts_with("UC") {
        SearchItem::Artist(ArtistMeta { id: id.into(), name: title, avatar_url: cover })
    } else {
        return None;
    })
}

/// The shelves of one home page (or of a later part of it) and where the next part is. Shelves of fewer than three things are left out.
pub fn parse_home(v: &Value) -> (Vec<HomeShelf>, Option<String>) {
    let list = v.pointer("/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer").or_else(|| v.pointer("/continuationContents/sectionListContinuation"));
    let mut out = Vec::new();
    for s in list.and_then(|l| l["contents"].as_array()).into_iter().flatten() {
        let c = &s["musicCarouselShelfRenderer"];
        let title = runs_text(&c["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
        let items: Vec<SearchItem> = c["contents"].as_array().into_iter().flatten().filter_map(|i| match i.get("musicTwoRowItemRenderer") {
            Some(r) => tile(r),
            None if is_song(i) => crate::remote::parse_playlist_tracks(i).0.into_iter().next().map(SearchItem::Track),
            None => None,
        }).collect();
        if !title.is_empty() && items.len() >= 3 {
            out.push(HomeShelf { title, items });
        }
    }
    (out, list.and_then(|l| l.pointer("/continuations/0/nextContinuationData/continuation")).and_then(|t| t.as_str()).map(str::to_owned))
}

/// Playlist description (plain text, at most 4 KB) from a `VL<id>` browse response; `None` when the playlist has none.
pub fn parse_description(v: &Value) -> Option<String> {
    fn find(v: &Value) -> Option<String> {
        match v {
            Value::Object(o) => {
                if let Some(d) = o.get("musicDescriptionShelfRenderer") {
                    let t = runs_text(&d["description"]);
                    if !t.trim().is_empty() {
                        return Some(t);
                    }
                }
                o.values().find_map(find)
            }
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let mut t = find(v)?;
    if t.len() > 4096 {
        let mut n = 4096;
        while !t.is_char_boundary(n) {
            n -= 1;
        }
        t.truncate(n);
    }
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grid(title: &str, items: Vec<Value>) -> Value {
        json!({"gridRenderer": {"header": {"gridHeaderRenderer": {"title": {"runs": [{"text": title}]}}}, "items": items}})
    }
    fn btn(name: &str, params: &str) -> Value {
        json!({"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": name}]}, "solid": {"leftStripeColor": 4288988671u64},
            "clickCommand": {"browseEndpoint": {"browseId": MOOD_CATEGORY_BROWSE_ID, "params": params}}}})
    }
    fn wrap(contents: Vec<Value>) -> Value {
        json!({"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": contents}}}}]}}})
    }

    #[test]
    fn moods_and_genres_are_split_and_junk_is_skipped() {
        let v = wrap(vec![
            grid("Moods & moments", vec![btn("Chill", "p1"), btn("", "x"), json!({"other": 1})]),
            grid("Genres", vec![btn("Rock", "p2"), json!({"musicNavigationButtonRenderer": {"buttonText": {"runs": [{"text": "Bad"}]}, "clickCommand": {"browseEndpoint": {"browseId": "FEsomething_else", "params": "z"}}}})]),
        ]);
        let m = parse_moods(&v);
        assert_eq!(m.len(), 2);
        assert!(m[0].is_mood && m[0].id == "p1" && m[0].name == "Chill" && m[0].color == Some(4288988671));
        assert!(!m[1].is_mood && m[1].name == "Rock");
        assert!(parse_moods(&json!({})).is_empty());
    }

    #[test]
    fn mood_sections_keep_only_playlists() {
        let item = |bid: &str, name: &str| json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": name, "navigationEndpoint": {"browseEndpoint": {"browseId": bid}}}]},
            "thumbnailRenderer": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "u1"}, {"url": "u2"}]}}}}});
        let v = wrap(vec![
            json!({"musicCarouselShelfRenderer": {"header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": "Coffee shop"}]}}},
                "contents": [item("VLRDCLAK5uy_x", "Blend"), item("MPREb_albumid", "An album"), json!({"nope": 1})]}}),
            json!({"musicCarouselShelfRenderer": {"header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": "Empty"}]}}}, "contents": [item("MPREb_a", "x")]}}),
        ]);
        let s = parse_mood_sections(&v);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "Coffee shop");
        assert_eq!(s[0].playlists.len(), 1);
        assert_eq!(s[0].playlists[0].id, "RDCLAK5uy_x");
        assert_eq!(s[0].playlists[0].thumbnail_url.as_deref(), Some("u2"));
    }

    #[test]
    fn home_shelves_keep_what_the_app_can_open() {
        let tile = |nav: Value, name: &str| json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": name}]}, "navigationEndpoint": nav,
            "subtitle": {"runs": [{"text": "Album"}, {"text": " • "}, {"text": "Styx", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCstyx"}}}]}}});
        let browse = |id: &str| json!({"browseEndpoint": {"browseId": id}});
        let watch = |id: &str, kind: &str| json!({"watchEndpoint": {"videoId": id, "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": kind}}}});
        let shelf = |name: &str, items: Vec<Value>| json!({"musicCarouselShelfRenderer": {"header": {"musicCarouselShelfBasicHeaderRenderer": {"title": {"runs": [{"text": name}]}}}, "contents": items}});
        let mut v = wrap(vec![
            shelf("Mixed for you", vec![tile(browse("VLRDx"), "Mix"), tile(browse("MPREb_1"), "Equinox"), tile(browse("UCstyx"), "Styx"), tile(browse("FEmusic_podcast"), "No"),
                tile(watch("v1", "MUSIC_VIDEO_TYPE_ATV"), "Babe"), tile(watch("v2", "MUSIC_VIDEO_TYPE_UGC"), "No")]),
            shelf("Too little", vec![tile(browse("VLa"), "A")]),
        ]);
        v["contents"]["singleColumnBrowseResultsRenderer"]["tabs"][0]["tabRenderer"]["content"]["sectionListRenderer"]["continuations"] = json!([{"nextContinuationData": {"continuation": "tok"}}]);
        let (s, more) = parse_home(&v);
        assert_eq!((s.len(), more.as_deref()), (1, Some("tok")));
        assert!(matches!(&s[0].items[..], [SearchItem::Playlist(p), SearchItem::Album(a), SearchItem::Artist(_), SearchItem::Track(t)] if p.id == "RDx" && a.artist_name == "Styx" && t.id == "v1" && t.artist_id.as_deref() == Some("UCstyx")));
        let next = json!({"continuationContents": {"sectionListContinuation": {"contents": [shelf("More", vec![tile(browse("VLa"), "A"), tile(browse("VLb"), "B"), tile(browse("VLc"), "C")])]}}});
        assert_eq!(parse_home(&next).0[0].items.len(), 3);
        assert!(parse_home(&json!({})).0.is_empty());
    }

    #[test]
    fn description_is_joined_trimmed_and_capped() {
        let v = json!({"a": [{"musicResponsiveHeaderRenderer": {"description": {"musicDescriptionShelfRenderer": {"description": {"runs": [{"text": "Hello "}, {"text": "world"}]}}}}}]});
        assert_eq!(parse_description(&v).as_deref(), Some("Hello world"));
        assert!(parse_description(&json!({"x": {"musicDescriptionShelfRenderer": {"description": {"runs": [{"text": "  "}]}}}})).is_none());
        let long = "é".repeat(3000);
        let v = json!({"musicDescriptionShelfRenderer": {"description": {"runs": [{"text": long}]}}});
        let d = parse_description(&v).unwrap();
        assert!(d.len() <= 4096 && d.chars().all(|c| c == 'é'));
        assert!(parse_description(&json!({})).is_none());
    }
}
