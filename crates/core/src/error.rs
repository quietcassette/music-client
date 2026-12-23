//! Typed domain errors (REQUIREMENTS.md sections 6.3, 14.3, 5.4).
//! Messages never embed upstream response text, cookies, URLs or account ids.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    /// No usable session; account mutations and private library are unavailable.
    #[error("not authenticated")]
    NotAuthenticated,
    /// Session rejected by the service. Reauthentication needed.
    #[error("session invalid or expired")]
    SessionInvalid,
    /// Connectivity problem. Never invalidates credentials.
    #[error("network unavailable")]
    Network,
    /// Service answered with an error status (code only).
    #[error("remote error (status {0})")]
    RemoteStatus(u16),
    /// Service returned data we could not interpret.
    #[error("unexpected remote response: {0}")]
    RemoteData(&'static str),
    /// Continuation token invalid, expired, or from a superseded query.
    #[error("continuation expired or stale")]
    StaleContinuation,
    /// Request outcome unknown (e.g. connection dropped after send). The
    /// scope was invalidated so the next refresh reconciles remote state.
    #[error("mutation outcome ambiguous; local state rolled back, refresh to reconcile")]
    MutationAmbiguous,
    /// Operation not supported by the verified upstream surface.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    #[error("not found: {0}")]
    NotFound(&'static str),
    #[error("invalid input: {0}")]
    InvalidInput(&'static str),
    #[error("database error: {0}")]
    Database(String),
    #[error("database full")]
    DiskFull,
    #[error("database corrupt")]
    DatabaseCorrupt,
    #[error("secure storage error: {0}")]
    SecureStorage(&'static str),
    /// Secure-storage key is gone/invalidated; user must re-import session.
    #[error("credential key invalidated; re-import session")]
    CredentialKeyInvalid,
}

pub type CoreResult<T> = Result<T, CoreError>;

impl From<rusqlite::Error> for CoreError {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ffi::ErrorCode::*;
        if let rusqlite::Error::SqliteFailure(f, _) = &e {
            match f.code {
                DiskFull => return CoreError::DiskFull,
                DatabaseCorrupt | NotADatabase => return CoreError::DatabaseCorrupt,
                _ => {}
            }
        }
        CoreError::Database(e.to_string())
    }
}

impl From<rustypipe::error::Error> for CoreError {
    fn from(e: rustypipe::error::Error) -> Self {
        use rustypipe::error::{AuthError, Error, ExtractionError};
        match e {
            Error::Auth(AuthError::NoLogin) => CoreError::SessionInvalid,
            Error::Auth(_) => CoreError::SessionInvalid,
            Error::Http(_) => CoreError::Network,
            Error::HttpStatus(401, _) | Error::HttpStatus(403, _) => CoreError::SessionInvalid,
            Error::HttpStatus(code, _) if code >= 500 || code == 429 || code == 408 => {
                CoreError::Network
            }
            Error::HttpStatus(code, _) => CoreError::RemoteStatus(code),
            Error::Extraction(ExtractionError::BadRequest(_)) => CoreError::StaleContinuation,
            Error::Extraction(ExtractionError::NotFound { .. }) => {
                CoreError::NotFound("remote item")
            }
            Error::Extraction(_) => CoreError::RemoteData("extraction failed"),
            Error::Other(_) => CoreError::RemoteData("upstream error"),
        }
    }
}

impl CoreError {
    /// True when the request may or may not have reached the server.
    pub fn is_ambiguous(&self) -> bool {
        matches!(self, CoreError::Network)
    }
}
