//! Links, and the first seconds of audio, prepared before they are needed, so a click starts at once: the next song, and whatever the pointer rests on.
//! RAM only, bounded, and shared: a click on a song whose link is still being fetched waits for that same request.

use crate::feed::Feeds;
use music_core::client_policy::PlayerClient;
use music_core::models::QualityPreset;
use music_core::resolver::{ResolveError, ResolveRequest, Resolver, RustyPipePlayer};
use music_core::service::Session;
use music_core::stream::ResolvedAudioSource;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{OnceCell, Semaphore};

const MAX: usize = 24;
const MAX_AGE: Duration = Duration::from_secs(45 * 60);
/// Moving the pointer down a long list must not turn into a burst of requests.
const HINTS_PER_MINUTE: usize = 40;

type Link = Arc<OnceCell<ResolvedAudioSource>>;

#[derive(Clone, PartialEq)]
struct Key {
    track: String,
    session: Session,
    preset: QualityPreset,
}

pub struct Ready {
    resolver: Arc<Resolver<RustyPipePlayer>>,
    links: Mutex<VecDeque<(Key, Instant, Link)>>,
    hints: Mutex<VecDeque<Instant>>,
    slots: Semaphore,
    feeds: Arc<Feeds>,
}

impl Ready {
    pub fn new(resolver: Arc<Resolver<RustyPipePlayer>>, feeds: Arc<Feeds>) -> Self {
        Self { resolver, links: Mutex::default(), hints: Mutex::default(), slots: Semaphore::new(3), feeds }
    }

    pub fn feeds(&self) -> &Feeds {
        &self.feeds
    }

    fn link(&self, key: &Key) -> Link {
        let mut l = self.links.lock().unwrap();
        l.retain(|(_, at, _)| at.elapsed() < MAX_AGE);
        if let Some((_, _, c)) = l.iter().find(|(k, _, _)| k == key) {
            return c.clone();
        }
        if l.len() >= MAX {
            l.pop_front();
        }
        let c = Link::default();
        l.push_back((key.clone(), Instant::now(), c.clone()));
        c
    }

    /// Forget a song's link, for example because playing it failed.
    pub fn forget(&self, track: &str) {
        self.links.lock().unwrap().retain(|(k, _, _)| k.track != track);
    }

    /// The link for `track`, prepared or fetched now. A failure is not kept.
    pub async fn get(&self, track: &str, session: Session, preset: QualityPreset) -> Result<ResolvedAudioSource, ResolveError> {
        let key = Key { track: track.into(), session, preset };
        let req = ResolveRequest::new(track, session.authenticated, preset);
        let cell = self.link(&key);
        let src = cell.get_or_try_init(|| self.resolver.resolve(&req)).await?.clone();
        if !src.needs_refresh(self.resolver.clock().as_ref()) {
            return Ok(src);
        }
        self.forget(track);
        self.resolver.resolve(&req).await
    }

    /// Prepare ahead without anyone waiting.
    pub async fn prepare(&self, track: &str, session: Session, preset: QualityPreset) {
        let Ok(_slot) = self.slots.acquire().await else { return };
        let Ok(src) = self.get(track, session, preset).await else { return };
        if let Some(url) = src.url() {
            self.feeds.song(url, src.descriptor().content_length); // starts fetching its beginning
        }
    }

    /// Whether the page may ask for another song right now.
    pub fn allow_hint(&self) -> bool {
        // Only the signed-in route is quick and cheap enough to use on a guess.
        if !self.resolver.health().is_available(PlayerClient::Desktop) {
            return false;
        }
        allow(&mut self.hints.lock().unwrap(), Instant::now())
    }
}

fn allow(h: &mut VecDeque<Instant>, now: Instant) -> bool {
    while h.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
        h.pop_front();
    }
    let ok = h.len() < HINTS_PER_MINUTE;
    if ok {
        h.push_back(now);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_are_limited_per_minute() {
        let (mut h, t) = (VecDeque::new(), Instant::now());
        assert_eq!((0..100).filter(|_| allow(&mut h, t)).count(), HINTS_PER_MINUTE);
        assert!(allow(&mut h, t + Duration::from_secs(61)));
    }
}
