//! Retune application services. Hosts supply a runtime, current provider
//! and effect handlers. No window, IPC or UI framework is required.

mod application;
pub use application::{Application, BrowseRequest, HistoryMiss, InitialMusic, NavigationTarget};

pub mod browse;
pub mod lastfm;
pub mod library;
pub mod library_view;
pub mod persistence;
pub mod playback;
pub mod playback_resources;
pub mod playlist_view;
pub mod playlists;
pub mod settings;
pub mod settings_session;
pub mod track_selection;
pub mod transaction;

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
