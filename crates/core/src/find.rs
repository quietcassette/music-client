//! Forgiving matching for search: words in any order, across title, artist and album, ignoring case, accents and punctuation, with small
//! typos. Used for the music this device already knows; the provider's own order is kept for its results.

use crate::domain::{AlbumMeta, ArtistMeta, PlaylistMeta, SearchResults, TopHit, TrackMeta};
use std::collections::HashSet;

/// Lower-case words without accents and punctuation. An apostrophe joins ("don't" = "dont").
pub fn words(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for c in s.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'ì'..='ï' | 'ī' | 'ı' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ś' | 'š' | 'ş' => 's',
            'ź' | 'ż' | 'ž' => 'z',
            'ł' => 'l',
            c => c,
        };
        match plain {
            '\'' | '’' | '‘' | '`' | '.' | '\u{300}'..='\u{36f}' => {}
            c if c.is_alphanumeric() => out.last_mut().unwrap().push(c),
            _ if !out.last().unwrap().is_empty() => out.push(String::new()),
            _ => {}
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

/// At most `max` letters added, dropped, changed or swapped with their neighbour.
fn close(a: &[char], b: &[char], max: usize) -> bool {
    if a.len().abs_diff(b.len()) > max {
        return false;
    }
    let mut rows = [vec![0; b.len() + 1], (0..=b.len()).collect::<Vec<_>>(), vec![0; b.len() + 1]];
    for i in 1..=a.len() {
        rows[2][0] = i;
        for j in 1..=b.len() {
            let mut v = (rows[1][j] + 1).min(rows[2][j - 1] + 1).min(rows[1][j - 1] + (a[i - 1] != b[j - 1]) as usize);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(rows[0][j - 2] + 1);
            }
            rows[2][j] = v;
        }
        rows.rotate_left(1);
    }
    rows[1][b.len()] <= max
}

/// How well one typed word fits one word of a name: 0 (not) to 1 (the same).
fn fit(typed: &str, word: &str) -> f32 {
    if typed == word {
        return 1.0;
    }
    if word.starts_with(typed) {
        return 0.85;
    }
    let (a, b): (Vec<char>, Vec<char>) = (typed.chars().collect(), word.chars().collect());
    let slips = match a.len() { 0..=3 => 0, 4..=7 => 1, _ => 2 };
    if slips > 0 && a[0] == b[0] && close(&a, &b, slips) {
        return 0.7;
    }
    // Still typing the word, with a slip in it.
    if slips > 0 && a[0] == b[0] && b.len() > a.len() && close(&a, &b[..a.len()], slips) {
        return 0.55;
    }
    if a.len() >= 3 && word.contains(typed) { 0.5 } else { 0.0 }
}

/// Score of `fields` (most important first) for the typed words; `None` = no match. One word in three may be missing.
pub fn score(typed: &[String], fields: &[&str]) -> Option<f32> {
    if typed.is_empty() {
        return None;
    }
    let names: Vec<Vec<String>> = fields.iter().map(|f| words(f)).collect();
    let (mut sum, mut missed) = (0.0, 0);
    for t in typed {
        let best = names.iter().enumerate().flat_map(|(i, n)| n.iter().map(move |w| fit(t, w) * (1.0 - 0.12 * i as f32))).fold(0.0, f32::max);
        if best == 0.0 { missed += 1 } else { sum += best }
    }
    if missed > typed.len() / 3 {
        return None;
    }
    // The same words in a shorter name are the better answer.
    Some(sum / typed.len() as f32 - 0.004 * names[0].len().saturating_sub(typed.len()).min(20) as f32)
}

/// The best `limit` of `items`; equal ones in the order they came. A query of signs only ("%") is looked up as it is.
pub(crate) fn best<T>(query: &str, items: Vec<T>, limit: usize, fields: impl Fn(&T) -> Vec<&str>) -> Vec<T> {
    let typed = words(query);
    let rate = |i: &T| if typed.is_empty() { fields(i).iter().any(|f| f.contains(query.trim())).then_some(0.0) } else { score(&typed, &fields(i)) };
    let mut v: Vec<(f32, T)> = items.into_iter().filter_map(|i| rate(&i).map(|s| (s, i))).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().take(limit).map(|x| x.1).collect()
}

/// Share of words two names have in common, small typos allowed: 1 = the same words.
fn alike(typed: &[String], name: &str) -> f32 {
    let n = words(name);
    let both = typed.iter().filter(|t| n.iter().any(|w| fit(t, w) >= 0.7)).count() as f32;
    if n.is_empty() { 0.0 } else { both / (typed.len() as f32 + n.len() as f32 - both).max(1.0) }
}

/// Songs, albums, artists and playlists from the provider, in its order, with what this device knows added behind (own playlists in
/// front: the provider's search does not know them). The first result is the first item whose name is closest to what was typed.
pub fn merge(query: &str, remote: SearchResults, local: SearchResults) -> SearchResults {
    fn join<T>(a: Vec<T>, b: Vec<T>, id: impl Fn(&T) -> String) -> Vec<T> {
        let mut seen = HashSet::new();
        a.into_iter().chain(b).filter(|x| seen.insert(id(x))).collect()
    }
    let q = words(query);
    let mut r = SearchResults {
        tracks: join(remote.tracks, local.tracks, |t: &TrackMeta| t.id.clone()),
        albums: join(remote.albums, local.albums, |a: &AlbumMeta| a.id.clone()),
        artists: join(remote.artists, local.artists, |a: &ArtistMeta| a.id.clone()),
        playlists: join(local.playlists, remote.playlists, |p: &PlaylistMeta| p.id.clone()),
        top: None,
    };
    let pair = |title: &str, artist: &str| alike(&q, title).max(alike(&q, &format!("{title} {artist}")));
    let mut top: Option<(f32, TopHit)> = None;
    let mut offer = |s: f32, kind: &str, id: &str| {
        if top.as_ref().is_none_or(|t| s > t.0) {
            top = Some((s, TopHit { kind: kind.into(), id: id.into() }));
        }
    };
    if let Some(a) = r.artists.first() { offer(alike(&q, &a.name), "artist", &a.id) }
    if let Some(t) = r.tracks.first() { offer(pair(&t.title, &t.artist_name), "track", &t.id) }
    if let Some(a) = r.albums.first() { offer(pair(&a.title, &a.artist_name), "album", &a.id) }
    if let Some(p) = r.playlists.first() { offer(alike(&q, &p.title) - 0.2, "playlist", &p.id) }
    r.top = top.map(|t| t.1);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(q: &str, fields: &[&str]) -> bool {
        score(&words(q), fields).is_some()
    }

    #[test]
    fn words_match_in_any_order_across_fields_with_slips() {
        let song = ["Lonely People", "Styx", "Paradise Theatre"];
        for q in ["styx lonely", "lonely styx", "LONELY  people", "lonley people", "paradise lonely", "lone", "styx lonely peo", "that lonely people"] {
            assert!(hit(q, &song), "{q}");
        }
        for q in ["genesis", "sty genesis", "xyz", ""] {
            assert!(!hit(q, &song), "{q}");
        }
        assert!(hit("beyonce dont", &["Don’t Hurt Yourself", "Beyoncé"]) && hit("acdc", &["Thunderstruck", "AC.DC"]));
        assert!(!hit("cat", &["Car", "Bat"]), "short words must be right");
    }

    #[test]
    fn better_matches_come_first() {
        let s = |t: &str, a: &str| score(&words("babe"), &[t, a]).unwrap();
        assert!(s("Babe", "Styx") > s("Babe I'm Gonna Leave You", "Led Zeppelin"));
        assert!(s("Babe I'm Gonna Leave You", "Led Zeppelin") > s("Babel", "Mumford"));
        assert!(s("Babel", "Mumford") > s("Song", "Babes"));
    }

    fn t(id: &str, title: &str, artist: &str) -> TrackMeta {
        TrackMeta { id: id.into(), title: title.into(), duration_s: None, artist_name: artist.into(), artist_id: None, album_id: None, album_title: None, cover_url: None }
    }

    #[test]
    fn the_first_result_is_what_was_named_and_known_music_is_kept() {
        let artist = |n: &str| ArtistMeta { id: n.into(), name: n.into(), avatar_url: None };
        let list = |id: &str| PlaylistMeta { id: id.into(), title: id.into(), thumbnail_url: None, track_count: None, owned: true };
        let remote = || SearchResults { tracks: vec![t("1", "Lonely People", "Styx"), t("2", "Lonely Child", "Styx")], artists: vec![artist("Styx")], playlists: vec![list("far")], ..Default::default() };
        let local = || SearchResults { tracks: vec![t("2", "Lonely Child", "Styx"), t("3", "Lonely Boy", "Styx")], playlists: vec![list("mine")], ..Default::default() };
        let r = merge("styx lonely", remote(), local());
        assert_eq!(r.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        assert_eq!(r.playlists[0].id, "mine");
        assert_eq!(r.top.unwrap().id, "1");
        assert_eq!(merge("styxx", remote(), local()).top.unwrap().kind, "artist");
        assert!(merge("x", SearchResults::default(), SearchResults::default()).top.is_none());
    }
}
