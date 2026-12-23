//! Home made from the listener's own music.
//!
//! The provider's home page only knows what was played on YouTube; for an account without a history there it is the same for everybody.
//! So the taste is read from everything there is: playlists, liked songs, plays in this app and the account's history. The artists in
//! it are asked for their radio (songs that go with one song) and their page (albums, similar artists), and the answers are put
//! together the way listeners know it: quick picks, listen again, mixes, new releases, similar artists.
//!
//! Bounded: 8 radios and 6 artist pages, at most 4 requests at a time, kept for four hours and across restarts.

use crate::discover::HomeShelf;
use crate::domain::{AlbumMeta, ArtistMeta, PlaylistMeta, SearchItem, TrackMeta};
use crate::error::{CoreError, CoreResult};
use crate::recommend::{rank, variant_key, Cand, RecDiag, REC_LIMIT};
use crate::remote::{ArtistPage, Remote, RustyPipeRemote};
use crate::service::{Core, Session};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

const PREFIX: &str = "mix:";
const TTL_SECS: i64 = 4 * 3600;
const SEEDS: usize = 8;
const PAGES: usize = 6;
/// Playlists read for the taste, and mixes longer than this would only repeat themselves.
const MAX_LISTS: usize = 15;
const MIX_LEN: usize = 50;
/// With fewer own songs than this the provider's general shelves are as good a guess as any.
const KNOWN_WELL: usize = 15;

/// Mixes open like playlists; this tells them apart. No provider ID contains a colon.
pub fn is_mix(id: &str) -> bool {
    id.starts_with(PREFIX)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mix {
    pub id: String,
    pub title: String,
    /// Who is in it.
    pub sub: String,
    pub cover_url: Option<String>,
    pub tracks: Vec<TrackMeta>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Home {
    /// Songs to start with: own ones and new ones in turn.
    pub picks: Vec<TrackMeta>,
    /// Played lately and often.
    pub again: Vec<TrackMeta>,
    /// Songs that are new to the listener, best first.
    pub fresh: Vec<TrackMeta>,
    /// The artists listened to most.
    pub artists: Vec<ArtistMeta>,
    pub mixes: Vec<Mix>,
    pub shelves: Vec<HomeShelf>,
    /// Own songs known when this was made, and when that was.
    #[serde(default)]
    own: usize,
    #[serde(default)]
    at: i64,
}

fn artist_key(name: &str) -> String {
    let first = name.split(',').next().unwrap_or(name);
    first.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}
fn first_name(name: &str) -> String {
    name.split(',').next().unwrap_or(name).trim().to_string()
}

struct Artist {
    key: String,
    name: String,
    id: Option<String>,
    weight: f32,
}

/// What the listener has and how much it says about them.
#[derive(Default)]
struct Taste {
    own: Vec<(TrackMeta, f32)>,
    artists: Vec<Artist>,
    /// Newest first.
    recent: Vec<TrackMeta>,
}

/// A number in 0..1 that is the same all day for the same thing, so Home stays put when it is opened again.
fn chance(salt: u64, what: &str) -> f32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (salt, what).hash(&mut h);
    ((h.finish() >> 40) as f32 / (1u64 << 24) as f32).clamp(1e-6, 1.0 - 1e-6)
}

/// `n` of `list` by chance, the heavier the likelier (Efraimidis and Spirakis), each only once.
fn draw<'a, T>(list: impl IntoIterator<Item = &'a T>, n: usize, salt: u64, name: impl Fn(&T) -> &str, weight: impl Fn(&T) -> f32) -> Vec<&'a T> {
    let mut v: Vec<(f32, &T)> = list.into_iter().map(|x| (chance(salt, name(x)).ln() / weight(x).max(0.01), x)).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.into_iter().take(n).map(|x| x.1).collect()
}

impl Taste {
    fn read(liked: &[TrackMeta], lists: &[Vec<TrackMeta>], history: &[TrackMeta]) -> Self {
        let mut own: Vec<(TrackMeta, f32)> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        let mut add = |t: &TrackMeta, w: f32| {
            if crate::local::is_local(&t.id) || t.artist_name.is_empty() {
                return;
            }
            let i = *at.entry(variant_key(t)).or_insert_with(|| {
                own.push((t.clone(), 0.0));
                own.len() - 1
            });
            own[i].1 += w;
        };
        for t in liked {
            add(t, 2.0);
        }
        for l in lists {
            for t in l {
                add(t, 1.0);
            }
        }
        for (i, t) in history.iter().enumerate() {
            add(t, 2.0 * 0.97f32.powi(i as i32));
        }
        let mut by: HashMap<String, Artist> = HashMap::new();
        for (t, w) in &own {
            let key = artist_key(&t.artist_name);
            // Channels that only collect songs of others say nothing.
            if key.is_empty() || key == "various artists" {
                continue;
            }
            let a = by.entry(key.clone()).or_insert_with(|| Artist { key, name: first_name(&t.artist_name), id: None, weight: 0.0 });
            a.weight += w.min(4.0);
            if a.id.is_none() {
                a.id = t.artist_id.clone().filter(|i| i.starts_with("UC"));
            }
        }
        // One favourite with many songs must not push everybody else out.
        let mut artists: Vec<Artist> = by.into_values().map(|a| Artist { weight: a.weight.powf(0.7), ..a }).collect();
        artists.sort_by(|a, b| b.weight.total_cmp(&a.weight).then(a.key.cmp(&b.key)));
        let mut seen = HashSet::new();
        let recent = history.iter().filter(|t| !crate::local::is_local(&t.id) && seen.insert(t.id.clone())).cloned().collect();
        Taste { own, artists, recent }
    }

    /// One song of each: the three favourite artists always, the rest by chance so every day brings others.
    fn seeds(&self, salt: u64) -> Vec<TrackMeta> {
        let (top, rest) = self.artists.split_at(self.artists.len().min(3));
        let mut out: Vec<&Artist> = top.iter().collect();
        out.extend(draw(rest.iter().take(40), SEEDS - top.len(), salt, |a| &a.key, |a| a.weight));
        out.iter().filter_map(|a| draw(self.own.iter().filter(|(t, _)| artist_key(&t.artist_name) == a.key), 1, salt, |x| &x.0.id, |x| x.1).first().map(|x| x.0.clone())).collect()
    }

    /// Artists whose page is read: the four favourites, others by chance.
    fn pages(&self, salt: u64) -> Vec<String> {
        let with: Vec<&Artist> = self.artists.iter().filter(|a| a.id.is_some()).collect();
        let (top, rest) = with.split_at(with.len().min(4));
        let mut out: Vec<&Artist> = top.to_vec();
        out.extend(draw(rest.iter().take(25), PAGES - top.len(), salt ^ 7, |a| a.key.as_str(), |a| a.weight).into_iter().copied());
        out.iter().filter_map(|a| a.id.clone()).collect()
    }
}

/// Songs without repeats (another release of the same recording counts as one) and with at most `cap` per artist.
struct Pick {
    seen: HashSet<String>,
    per: HashMap<String, usize>,
    cap: usize,
    out: Vec<TrackMeta>,
}
impl Pick {
    fn new(cap: usize) -> Self {
        Pick { seen: HashSet::new(), per: HashMap::new(), cap, out: Vec::new() }
    }
    fn add(&mut self, t: &TrackMeta, cap: usize) -> bool {
        let n = self.per.entry(artist_key(&t.artist_name)).or_insert(0);
        if *n >= cap || !self.seen.insert(variant_key(t)) {
            return false;
        }
        *n += 1;
        self.out.push(t.clone());
        true
    }
    /// The next one that fits.
    fn next<'a>(&mut self, from: &mut impl Iterator<Item = &'a TrackMeta>) -> bool {
        let cap = self.cap;
        from.any(|t| self.add(t, cap))
    }
}

fn names(tracks: &[TrackMeta], without: impl Fn(&str) -> bool) -> String {
    let mut n: HashMap<String, (usize, usize, String)> = HashMap::new();
    for (i, t) in tracks.iter().enumerate() {
        let k = artist_key(&t.artist_name);
        if !without(&k) {
            n.entry(k).or_insert((0, i, first_name(&t.artist_name))).0 += 1;
        }
    }
    let mut v: Vec<_> = n.into_values().collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().take(3).map(|x| x.2).collect::<Vec<_>>().join(", ")
}

/// Put Home together. Pure, so it is tested offline. `radios` are the seeds with the songs that go with them.
fn compose(t: &Taste, radios: &[(TrackMeta, Vec<TrackMeta>)], pages: &[ArtistPage], saved: &[AlbumMeta], salt: u64, year: u16) -> Home {
    let known: HashSet<String> = t.own.iter().map(|x| x.0.id.clone()).collect();
    let variants: HashSet<String> = t.own.iter().map(|x| variant_key(&x.0)).collect();
    let lately: HashSet<String> = t.recent.iter().take(40).map(variant_key).collect();
    let familiar: HashSet<&str> = t.artists.iter().map(|a| a.key.as_str()).collect();
    let mut home = Home { own: t.own.len(), ..Default::default() };

    // New songs, best first: high in the radio, by artists that are liked, several times found.
    let cands = radios.iter().enumerate().flat_map(|(i, (seed, l))| l.iter().enumerate().map(move |(r, x)| Cand { seed_idx: i, seed_title: seed.title.clone(), rank: r, of: l.len(), track: x.clone() })).collect();
    let fresh: Vec<TrackMeta> = rank(cands, &known, &variants, &HashMap::new(), &HashSet::new(), REC_LIMIT * 2, &mut RecDiag::default()).into_iter().map(|r| r.track).collect();
    let mine: Vec<TrackMeta> = draw(&t.own, t.own.len(), salt ^ 1, |x| &x.0.id, |x| x.1).into_iter().map(|x| x.0.clone()).collect();

    // Quick picks: own and new in turn.
    let mut p = Pick::new(2);
    let (mut a, mut b) = (mine.iter().filter(|x| !lately.contains(&variant_key(x))).chain(mine.iter()), fresh.iter());
    while p.out.len() < 20 {
        let got = p.next(&mut a) | p.next(&mut b);
        if !got {
            break;
        }
    }
    home.picks = p.out;
    let quick: HashSet<String> = home.picks.iter().map(variant_key).collect();
    home.fresh = fresh.iter().filter(|x| !quick.contains(&variant_key(x))).take(40).cloned().collect();
    home.artists = t.artists.iter().filter_map(|a| pages.iter().find(|g| a.id.as_deref() == Some(&g.artist.id))).map(|g| g.artist.clone()).collect();

    // Listen again: often and lately.
    let mut n: HashMap<&str, f32> = HashMap::new();
    for x in &t.own {
        *n.entry(&x.0.id).or_default() += x.1;
    }
    let mut again: Vec<(f32, &TrackMeta)> = t.recent.iter().enumerate().map(|(i, x)| (n.get(x.id.as_str()).copied().unwrap_or(1.0) + 3.0 / (1.0 + i as f32 / 8.0), x)).collect();
    again.sort_by(|a, b| b.0.total_cmp(&a.0));
    if again.len() >= 4 {
        home.again = again.into_iter().take(20).map(|x| x.1.clone()).collect();
    }

    // Mixes.
    let mut mix = |slug: &str, title: String, sub: String, cover: Option<String>, tracks: Vec<TrackMeta>| {
        if tracks.len() >= 10 {
            let cover_url = cover.or_else(|| tracks.iter().find_map(|t| t.cover_url.clone()));
            home.mixes.push(Mix { id: format!("{PREFIX}{slug}"), title, sub, cover_url, tracks });
        }
    };
    let mut p = Pick::new(5);
    let (mut a, mut b) = (mine.iter(), fresh.iter());
    while p.out.len() < MIX_LEN {
        let got = p.next(&mut a) | p.next(&mut a) | p.next(&mut b);
        if !got {
            break;
        }
    }
    mix(":super", "My supermix".into(), names(&p.out, |_| false), None, p.out);
    for (seed, radio) in radios {
        let key = artist_key(&seed.artist_name);
        // Other own songs in every mix, not the same ones in front each time.
        let mine: Vec<TrackMeta> = draw(&t.own, t.own.len(), salt ^ (chance(3, &key).to_bits() as u64), |x| &x.0.id, |x| x.1).into_iter().map(|x| x.0.clone()).collect();
        let near: HashSet<String> = radio.iter().map(|x| artist_key(&x.artist_name)).collect();
        let mut p = Pick::new(4);
        p.add(seed, 1);
        let mut by = mine.iter().filter(|x| artist_key(&x.artist_name) == key);
        let mut own = mine.iter().filter(|x| near.contains(&artist_key(&x.artist_name)) && artist_key(&x.artist_name) != key);
        let mut new = radio.iter();
        while p.out.len() < MIX_LEN {
            // The artist the mix is named after may come more often than the others.
            let got = p.next(&mut new) | by.any(|x| p.add(x, 12)) | p.next(&mut new) | p.next(&mut own);
            if !got {
                break;
            }
        }
        let face = pages.iter().find(|g| artist_key(&g.artist.name) == key).and_then(|g| g.artist.avatar_url.clone());
        mix(&key, format!("{} mix", first_name(&seed.artist_name)), names(&p.out, |k| k == key), face.or(seed.cover_url.clone()), p.out);
    }
    let mut p = Pick::new(3);
    let mut new = fresh.iter();
    while p.out.len() < MIX_LEN && p.next(&mut new) {}
    mix(":discover", "Discover mix".into(), names(&p.out, |k| familiar.contains(k)), None, p.out);
    let mut p = Pick::new(4);
    let mut old = mine.iter().rev().filter(|x| !lately.contains(&variant_key(x)));
    while p.out.len() < MIX_LEN && p.next(&mut old) {}
    let forgotten = p.out.clone();
    mix(":rediscover", "Rediscover mix".into(), names(&p.out, |_| false), None, p.out);
    // The supermix, two favourites, then something new, then the rest.
    if let Some(i) = home.mixes.iter().position(|m| m.id == "mix::discover") {
        let d = home.mixes.remove(i);
        home.mixes.insert(home.mixes.len().min(3), d);
    }

    let mut shelf = |title: String, items: Vec<SearchItem>| {
        if items.len() >= 3 {
            home.shelves.push(HomeShelf { title, items });
        }
    };
    let similar = |i: usize| -> Option<(String, Vec<SearchItem>)> {
        let (seed, l) = radios.get(i)?;
        let own = artist_key(&seed.artist_name);
        let mut p = Pick::new(2);
        let mut it = l.iter().filter(|x| artist_key(&x.artist_name) != own && !variants.contains(&variant_key(x)) && !quick.contains(&variant_key(x)));
        while p.out.len() < 16 && p.next(&mut it) {}
        Some((format!("Similar to {}", first_name(&seed.artist_name)), p.out.into_iter().map(SearchItem::Track).collect()))
    };
    let have: HashSet<&str> = saved.iter().map(|a| a.id.as_str()).collect();
    let owned_albums: HashSet<String> = t.own.iter().filter_map(|x| x.0.album_id.clone()).collect();
    // Albums of the artists in turn, newest first.
    let turns = |keep: &dyn Fn(&AlbumMeta) -> bool, per: usize| -> Vec<SearchItem> {
        let lists: Vec<Vec<&AlbumMeta>> = pages.iter().map(|g| { let mut l: Vec<&AlbumMeta> = g.albums.iter().filter(|a| !have.contains(a.id.as_str()) && keep(a)).collect(); l.sort_by_key(|a| std::cmp::Reverse(a.year)); l.truncate(per); l }).collect();
        (0..per).flat_map(|i| lists.iter().filter_map(move |l| l.get(i))).map(|a| SearchItem::Album((*a).clone())).take(16).collect()
    };
    let recent_year = |a: &AlbumMeta| a.year.is_some_and(|y| y + 1 >= year);

    if let Some((title, items)) = similar(0) {
        shelf(title, items);
    }
    shelf("New releases from your artists".into(), turns(&recent_year, 3));
    let mut found: Vec<(usize, usize, &ArtistMeta)> = Vec::new();
    for g in pages {
        for (i, a) in g.similar.iter().enumerate().filter(|(_, a)| !familiar.contains(artist_key(&a.name).as_str())) {
            match found.iter_mut().find(|f| f.2.id == a.id) {
                Some(f) => f.0 += 1,
                None => found.push((1, i, a)),
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    shelf("Artists you might like".into(), found.into_iter().take(16).map(|f| SearchItem::Artist(f.2.clone())).collect());
    if let Some((title, items)) = similar(1) {
        shelf(title, items);
    }
    shelf("Forgotten favorites".into(), forgotten.iter().filter(|x| !quick.contains(&variant_key(x))).take(16).cloned().map(SearchItem::Track).collect());
    shelf("More albums by your artists".into(), turns(&|a| !recent_year(a) && !owned_albums.contains(&a.id) && !extra(&a.title), 4));
    let mut seen = HashSet::new();
    let lists: Vec<SearchItem> = (0..4).flat_map(|i| pages.iter().filter_map(move |g| g.playlists.get(i))).filter(|p| seen.insert(p.id.clone())).take(16).cloned().map(|p: PlaylistMeta| SearchItem::Playlist(PlaylistMeta { owned: false, ..p })).collect();
    shelf("Playlists with your artists".into(), lists);
    for i in 2..5 {
        if let Some((title, items)) = similar(i) {
            shelf(title, items);
        }
    }
    home
}

/// Concerts, remixes and reissues: not what somebody looking for an album they have not heard wants first.
fn extra(title: &str) -> bool {
    title.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "live" | "remix" | "remixes" | "remixed" | "sessions" | "edition" | "anniversary" | "demos" | "unreleased" | "deluxe" | "remastered" | "instrumentals"))
}

/// Shelves the provider made from what this listener played. "Trending songs for you" and the like are the same for everybody around.
fn personal(title: &str) -> bool {
    let t = title.to_lowercase();
    ["listen again", "mixed for you", "similar to", "forgotten", "from your", "more like", "recommended"].iter().any(|w| t.contains(w))
}

impl Core<RustyPipeRemote> {
    /// Home as it was made last, without any request.
    pub fn home_cached(&self, s: Session) -> Option<Home> {
        serde_json::from_str(&self.db.get_setting(&key(s)).ok()??).ok()
    }

    /// Home from the listener's own music. `force` makes a new one with other songs.
    pub async fn home(&self, s: Session, force: bool) -> CoreResult<Home> {
        let now = crate::db::now_secs();
        let before = self.home_cached(s);
        if s.authenticated {
            // Each on its own: what cannot be read now is missing, nothing more.
            let _ = tokio::join!(self.refresh_playlists_all(s, false), self.refresh_liked(s, false), self.refresh_history(s, false));
            let lists: Vec<String> = self.db.library_playlists(s.account)?.into_iter().take(MAX_LISTS).map(|p| p.id).collect();
            for l in lists.chunks(3) {
                let one = |i: usize| async move { if let Some(id) = l.get(i) { let _ = self.refresh_playlist_all(s, id, false).await; } };
                tokio::join!(one(0), one(1), one(2));
            }
        }
        let liked = self.db.liked_tracks(s.account)?;
        let mut lists = Vec::new();
        for p in self.db.library_playlists(s.account)?.into_iter().take(MAX_LISTS) {
            lists.push(self.db.playlist_entries(s.account, &p.id)?.into_iter().map(|e| e.track).collect::<Vec<_>>());
        }
        let history: Vec<TrackMeta> = self.db.history(s.account, 200)?.into_iter().map(|h| h.track).collect();
        let t = Taste::read(&liked, &lists, &history);
        // Still good, unless much has been added since (right after signing in).
        if let Some(h) = before.filter(|h| !force && now - h.at < TTL_SECS && t.own.len() <= h.own + h.own / 4 + 10) {
            return Ok(h);
        }

        let salt = if force { now as u64 } else { (now / 86_400) as u64 };
        let (seeds, ids) = (t.seeds(salt), t.pages(salt));
        let mut radios = Vec::new();
        let mut pages = Vec::new();
        let mut failed = None;
        for c in seeds.chunks(4) {
            let one = |i: usize| async move { match c.get(i) { Some(x) => Some((x.clone(), self.remote.radio(&x.id).await)), None => None } };
            let (a, b, d, e) = tokio::join!(one(0), one(1), one(2), one(3));
            for (seed, r) in [a, b, d, e].into_iter().flatten() {
                match r {
                    Ok(l) if !l.is_empty() => radios.push((seed, l)),
                    Ok(_) => {}
                    Err(e) => failed = Some(e),
                }
            }
        }
        for c in ids.chunks(3) {
            let one = |i: usize| async move { match c.get(i) { Some(x) => self.remote.artist(x).await.ok(), None => None } };
            let (a, b, d) = tokio::join!(one(0), one(1), one(2));
            pages.extend([a, b, d].into_iter().flatten());
        }
        let saved = self.db.saved_albums(s.account)?;
        let mut h = compose(&t, &radios, &pages, &saved, salt, year(now));
        if let Ok(theirs) = self.home_feed(s, force).await {
            let well = t.own.len() >= KNOWN_WELL && !h.shelves.is_empty();
            let have: HashSet<String> = h.shelves.iter().map(|x| x.title.to_lowercase()).collect();
            h.shelves.extend(theirs.into_iter().filter(|x| (!well || personal(&x.title)) && !have.contains(&x.title.to_lowercase())).take(if well { 4 } else { 14 }));
        }
        if h.shelves.is_empty() && h.picks.is_empty() {
            return Err(failed.unwrap_or(CoreError::Network));
        }
        // An answer with failed parts is shown, but asked for again the next time.
        h.at = if failed.is_some() { 0 } else { now };
        let all = radios.iter().flat_map(|r| r.1.iter().cloned()).map(SearchItem::Track).collect();
        self.db.cache_search_results(s.account, &crate::domain::SearchResults::from_items(all))?;
        self.db.set_setting(&key(s), &serde_json::to_string(&h).map_err(|_| CoreError::RemoteData("home"))?)?;
        Ok(h)
    }

    /// The songs of a mix from the Home shown last.
    pub fn mix(&self, s: Session, id: &str) -> CoreResult<Mix> {
        self.home_cached(s).and_then(|h| h.mixes.into_iter().find(|m| m.id == id)).ok_or(CoreError::NotFound("mix"))
    }
}

fn key(s: Session) -> String {
    format!("home:{}", s.account)
}
fn year(secs: i64) -> u16 {
    (1970 + secs / 31_556_952) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(title: &str, artist: &str) -> TrackMeta {
        TrackMeta { id: format!("{artist}-{title}"), title: title.into(), duration_s: Some(200), artist_name: artist.into(), artist_id: Some(format!("UC{artist}")), album_id: None, album_title: None, cover_url: Some("c".into()) }
    }
    fn many(artist: &str, n: usize) -> Vec<TrackMeta> {
        (0..n).map(|i| t(&format!("{artist} {i}"), artist)).collect()
    }
    fn radio(tag: &str) -> Vec<TrackMeta> {
        (0..40).map(|i| t(&format!("{tag} new {i}"), &format!("{tag}{}", i % 20))).collect()
    }
    /// As the owner's account is: no history, no likes, a few playlists with one clear favourite.
    fn playlists_only() -> Taste {
        let mut a = many("Tame Impala", 60);
        a.extend(many("Styx", 14));
        let mut b = many("TV Girl", 12);
        b.extend((0..30).map(|i| t("Song", &format!("Artist {i}"))));
        b.push(t("Tame Impala 1", "Tame Impala"));
        Taste::read(&[], &[a, b], &[])
    }
    fn page(name: &str) -> ArtistPage {
        let al = |n: &str, y| AlbumMeta { id: format!("MPREb_{name}{n}"), playlist_id: None, title: n.into(), artist_name: name.into(), artist_id: None, year: Some(y), cover_url: None };
        ArtistPage {
            artist: ArtistMeta { id: format!("UC{name}"), name: name.into(), avatar_url: Some(format!("face of {name}")) },
            tracks: vec![], albums: vec![al("old", 1999), al("new", 2026)], playlists: vec![],
            similar: ["Pond", "Styx", name].iter().map(|n| ArtistMeta { id: format!("UC{n}"), name: n.to_string(), avatar_url: None }).chain([ArtistMeta { id: format!("UCx{name}"), name: format!("Like {name}"), avatar_url: None }]).collect(),
        }
    }

    #[test]
    fn playlists_alone_are_enough_for_a_taste() {
        let t = playlists_only();
        assert_eq!(t.artists.iter().take(3).map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Tame Impala", "Styx", "TV Girl"]);
        let s = t.seeds(1);
        assert_eq!(s.len(), SEEDS);
        assert_eq!(s.iter().map(|x| artist_key(&x.artist_name)).collect::<HashSet<_>>().len(), SEEDS, "one song per artist");
        assert_eq!(t.seeds(1), s, "the same all day");
        assert_ne!(t.seeds(2), s, "others the next day");
        assert_eq!(t.pages(1).len(), PAGES);
    }

    #[test]
    fn home_mixes_known_and_new_without_repeats() {
        let taste = playlists_only();
        let radios: Vec<_> = taste.seeds(1).into_iter().enumerate().map(|(i, s)| (s, radio(&format!("R{i}x")))).collect();
        let h = compose(&taste, &radios, &[page("Tame Impala"), page("TV Girl"), page("Styx")], &[], 1, 2026);
        let own: HashSet<String> = taste.own.iter().map(|x| x.0.id.clone()).collect();
        let mine = h.picks.iter().filter(|x| own.contains(&x.id)).count();
        assert!(h.picks.len() == 20 && (8..=12).contains(&mine), "{mine} own of {}", h.picks.len());
        assert!(h.picks.iter().filter(|x| x.artist_name == "Tame Impala").count() <= 2);
        for m in &h.mixes {
            assert_eq!(m.tracks.iter().map(variant_key).collect::<HashSet<_>>().len(), m.tracks.len(), "{} repeats a song", m.title);
            assert!(m.tracks.len() >= 10 && !m.sub.is_empty() && is_mix(&m.id));
        }
        assert_eq!(h.mixes.iter().take(4).map(|m| m.title.as_str()).collect::<Vec<_>>(), ["My supermix", "Tame Impala mix", "Styx mix", "Discover mix"]);
        let d = &h.mixes[3];
        assert!(d.tracks.len() == MIX_LEN && d.tracks.iter().all(|x| !own.contains(&x.id)), "only new songs");
        assert_eq!(h.mixes[1].cover_url.as_deref(), Some("face of Tame Impala"));
        assert_eq!(h.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Tame Impala", "Styx", "TV Girl"]);
        assert!(h.fresh.len() > 20 && h.fresh.iter().all(|x| !own.contains(&x.id) && !h.picks.contains(x)));
        assert!(h.again.is_empty(), "nothing was played yet");
        let shelf = |n: &str| h.shelves.iter().find(|s| s.title == n).unwrap_or_else(|| panic!("no {n} in {:?}", h.shelves.iter().map(|s| &s.title).collect::<Vec<_>>()));
        assert!(shelf("New releases from your artists").items.iter().all(|i| matches!(i, SearchItem::Album(a) if a.year == Some(2026))));
        let SearchItem::Artist(first) = &shelf("Artists you might like").items[0] else { panic!() };
        assert_eq!(first.name, "Pond", "named by most, and Styx is no news");
        assert!(shelf("Similar to Tame Impala").items.iter().all(|i| matches!(i, SearchItem::Track(x) if !own.contains(&x.id))));
    }

    #[test]
    fn plays_lead_to_listen_again_and_nothing_known_gives_nothing() {
        let h: Vec<_> = many("A", 6).into_iter().chain([t("A 3", "A"), TrackMeta { id: "local:t:1".into(), ..t("mine", "B") }]).collect();
        let x = Taste::read(&[], &[], &h);
        assert_eq!((x.recent.len(), x.own.len()), (6, 6), "own files are unknown to the provider");
        assert_eq!(compose(&x, &[], &[], &[], 1, 2026).again.len(), 6);
        let e = Taste::read(&[], &[], &[]);
        assert!(e.seeds(1).is_empty() && e.pages(1).is_empty());
        assert_eq!(compose(&e, &[], &[], &[], 1, 2026), Home::default());
    }
}
