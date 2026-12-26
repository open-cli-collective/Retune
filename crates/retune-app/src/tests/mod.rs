//! Several parts of the backend together. They live inside the crate, because
//! only its API is public.
mod application;
mod browse_views;
mod contracts;
mod headless;
mod lastfm_deferred;
mod lastfm_history_worker;
mod lastfm_host;
mod lastfm_service;
mod lastfm_storage;
mod lastfm_transaction;
mod lastfm_worker;
mod playback_host;
mod projections;
mod scan_navigation;
mod session_host;
mod settings_changes;
mod settings_session;
mod spotify_navigation;
mod spotify_state;
mod spotify_sync;
mod startup_host;
mod track_merges;
