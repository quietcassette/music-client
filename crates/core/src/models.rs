//! Initial shared data models (REQUIREMENTS.md sections 7.4, 12.1).
//! Secrets (cookies, PO tokens, signed URLs) must never be fields of persisted models.

/// Unique per queue slot; distinguishes duplicate songs (section 12.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct QueueEntryId(pub u64);

/// YouTube video/track ID.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackId(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

/// Quality ceilings (section 10.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    DataSaver,
    Normal,
    High,
    Maximum,
}

/// Auth states (section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    NoSession,
    Validating,
    Authenticated,
    TemporarilyUnavailable,
    InvalidOrExpired,
    Guest,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_entry_ids_distinguish_duplicate_tracks() {
        assert_ne!(QueueEntryId(1), QueueEntryId(2));
        assert_eq!(TrackId("a".into()), TrackId("a".into()));
    }
}
