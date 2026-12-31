//! Retune application services. Hosts supply a runtime, current provider
//! and effect handlers. No window, IPC or UI framework is required.
//!
//! A frontend uses `api` and `tasks`. Everything else is free to change.
// What the API returns, a frontend must be able to name.
#![warn(unnameable_types)]

mod application;
pub(crate) use application::{Application, BrowseRequest, InitialMusic, NavigationTarget};

pub mod api;
mod archive;
mod artwork;
mod backup;
mod browse;
mod durable_file;
mod fixture;
mod handover;
mod lastfm;
mod library;
mod library_view;
mod local_files;
#[cfg(feature = "media-keys")]
mod media_keys;
mod message;
mod persistence;
mod playback;
mod playback_resources;
mod playlist_lifecycle;
mod playlist_remote;
mod playlist_shadow;
mod playlist_state;
mod playlist_view;
mod playlists;
mod relink;
mod request;
mod restore;
mod restore_latch;
mod serve;
mod services;
mod settings;
mod settings_session;
mod shadow_playlists;
mod spotify_actions;
mod spotify_browse;
mod spotify_membership;
mod spotify_provider;
mod spotify_session;
mod spotify_sync;
mod spotify_sync_commit;
mod startup;
mod store;
mod suggestions;
pub mod tasks;
#[cfg(test)]
mod tests;
mod track_edits;
mod track_order;
mod track_selection;
mod transaction;

pub(crate) use api::DIAGNOSTICS_LOG_TARGET;

/// Wall-clock seconds for persisted deadlines and timestamps.
pub(crate) fn unix_now() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Process-local cache identity. Never persisted or used for authorization.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SessionId(u64);

impl Default for SessionId {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}
