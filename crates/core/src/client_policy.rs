//! Centralized player-client priority and RAM-only health (7.3, 8.6).
//! Windows and Android must not define their own ordering.

use crate::clock::Clock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlayerClient {
    Tv,
    Ios,
    Android,
    Desktop,
}

/// Spec priority was TV, iOS, Android, Desktop. Changed 2026-12-10 (docs/decisions.md): Android first because it is
/// the only client whose URLs currently stream to the end (muxed itag 18); iOS audio-only URLs stop after ~1.1 MB.
pub const PRIORITY: [PlayerClient; 4] =
    [PlayerClient::Android, PlayerClient::Tv, PlayerClient::Ios, PlayerClient::Desktop];

impl PlayerClient {
    pub fn to_rustypipe(self) -> rustypipe::client::ClientType {
        use rustypipe::client::ClientType as C;
        match self {
            Self::Tv => C::Tv,
            Self::Ios => C::Ios,
            Self::Android => C::Android,
            Self::Desktop => C::Desktop,
        }
    }
    pub fn from_rustypipe(c: rustypipe::client::ClientType) -> Self {
        use rustypipe::client::ClientType as C;
        match c {
            C::Tv => Self::Tv,
            C::Ios => Self::Ios,
            C::Android => Self::Android,
            _ => Self::Desktop,
        }
    }
    /// Streams of this client are muxed audio+video (itag 18), used because its adaptive audio URLs are PO-token gated.
    pub fn muxed_audio(self) -> bool {
        matches!(self, Self::Android)
    }
    /// Web clients need a PO token (rustypipe `needs_po_token`).
    pub fn needs_po_token(self) -> bool {
        matches!(self, Self::Desktop)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientPolicy {
    /// True only when rustypipe-botguard is configured; Desktop is skipped otherwise.
    pub botguard_available: bool,
}

impl ClientPolicy {
    pub fn order(&self) -> Vec<PlayerClient> {
        PRIORITY.iter().copied().filter(|c| !c.needs_po_token() || self.botguard_available).collect()
    }
}

pub const COOLDOWN_THRESHOLD: u32 = 2;
pub const COOLDOWN_MS: u64 = 15 * 60 * 1000;

#[derive(Default)]
struct Entry {
    consecutive_403: u32,
    cooldown_until_ms: u64,
}

/// Lazily evaluated, never persisted, no background task.
pub struct ClientHealth {
    clock: Arc<dyn Clock>,
    inner: Mutex<HashMap<PlayerClient, Entry>>,
}

impl ClientHealth {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock, inner: Mutex::new(HashMap::new()) }
    }

    pub fn is_available(&self, c: PlayerClient) -> bool {
        let now = self.clock.now_ms();
        let mut m = self.inner.lock().unwrap();
        match m.get_mut(&c) {
            Some(e) if e.cooldown_until_ms > 0 => {
                if now >= e.cooldown_until_ms {
                    *e = Entry::default();
                    true
                } else {
                    false
                }
            }
            _ => true,
        }
    }

    /// Returns true if this failure started a cooldown. Only qualifying 403s belong here;
    /// network outages must not be recorded.
    pub fn record_403(&self, c: PlayerClient) -> bool {
        let now = self.clock.now_ms();
        let mut m = self.inner.lock().unwrap();
        let e = m.entry(c).or_default();
        e.consecutive_403 += 1;
        if e.consecutive_403 >= COOLDOWN_THRESHOLD && e.cooldown_until_ms == 0 {
            e.cooldown_until_ms = now + COOLDOWN_MS;
            return true;
        }
        false
    }

    pub fn record_success(&self, c: PlayerClient) {
        let mut m = self.inner.lock().unwrap();
        if let Some(e) = m.get_mut(&c) {
            if e.cooldown_until_ms == 0 {
                e.consecutive_403 = 0;
            }
        }
    }
}
