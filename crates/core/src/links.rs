//! Stream links prepared before they are needed, so a tap starts at once. In memory only, bounded, and shared: starting a song whose
//! link is still being fetched waits for that same request.

use crate::models::QualityPreset;
use crate::resolver::{ResolveError, ResolveRequest, Resolver, RustyPipePlayer};
use crate::service::Session;
use crate::stream::ResolvedAudioSource;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

const MAX: usize = 48;
const MAX_AGE: Duration = Duration::from_secs(45 * 60);

type Link = Arc<OnceCell<ResolvedAudioSource>>;

#[derive(Clone, PartialEq)]
struct Key {
    track: String,
    session: Session,
    preset: QualityPreset,
}

pub struct Links {
    resolver: Arc<Resolver<RustyPipePlayer>>,
    links: Mutex<VecDeque<(Key, Instant, Link)>>,
}

impl Links {
    pub fn new(resolver: Arc<Resolver<RustyPipePlayer>>) -> Self {
        Self { resolver, links: Mutex::default() }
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
}
