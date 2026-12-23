//! Shared core boundary. Platform-neutral: no UI, no audio engine, no Tauri/Android types.
//! Modules are added only when implemented (see REQUIREMENTS.md section 36).

pub mod bootstrap;
pub mod client_policy;
pub mod clock;
pub mod db;
pub mod discover;
pub mod domain;
pub mod error;
pub mod models;
pub mod potoken;
pub mod queue;
pub mod align;
pub mod find;
pub mod home;
pub mod links;
pub mod books;
pub mod local;
pub mod lyrics_sync;
pub mod player_js;
pub mod similar;
pub mod recommend;
pub mod recovery;
pub mod remote;
pub mod resolver;
pub mod secure;
pub mod service;
pub mod signed_in;
pub mod stats;
pub mod store;
pub mod video;
pub mod stream;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod playback_tests;
