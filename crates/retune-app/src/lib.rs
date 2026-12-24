//! Retune application services. Hosts supply a runtime, current provider
//! and effect handlers. No window, IPC or UI framework is required.

mod application;
pub use application::{Application, BrowseRequest, HistoryMiss, InitialMusic, NavigationTarget};

pub mod artwork;
pub mod backup;
pub mod browse;
pub mod durable_file;
pub mod fixture;
pub mod lastfm;
pub mod library;
pub mod library_view;
pub mod local_files;
pub mod persistence;
pub mod playback;
pub mod playback_resources;
pub mod playlist_lifecycle;
pub mod playlist_remote;
pub mod playlist_shadow;
pub mod playlist_state;
pub mod playlist_view;
pub mod playlists;
pub mod restore;
pub mod restore_latch;
pub mod services;
pub mod settings;
pub mod settings_session;
pub mod shadow_playlists;
pub mod spotify_actions;
pub mod spotify_browse;
pub mod spotify_membership;
pub mod spotify_provider;
pub mod spotify_session;
pub mod spotify_sync;
pub mod spotify_sync_commit;
pub mod startup;
pub mod store;
pub mod suggestions;
pub mod tasks;
pub mod track_edits;
pub mod track_order;
pub mod track_selection;
pub mod transaction;

/// Log target for messages that belong in a user's diagnostic report.
pub const DIAGNOSTICS_LOG_TARGET: &str = "retune::diagnostics";

/// Wall-clock seconds for persisted deadlines and timestamps.
pub fn unix_now() -> u64 {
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

/// Album search metadata before the provider supplies its tracks.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchAlbum {
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub year: Option<String>,
    pub image_url: Option<String>,
    pub album_type: Option<String>,
    pub track_count: u32,
    pub in_library: bool,
}
