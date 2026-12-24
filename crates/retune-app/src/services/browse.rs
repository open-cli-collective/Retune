//! Searching Spotify and saving what is found there.
use super::{AppEvent, Services};
use crate::{
    library::BrowseSnapshot,
    spotify_actions as actions,
    spotify_browse::{self as browse, AlbumPageView, ArtistPageView},
    spotify_membership::SpotifyActionFailure,
    spotify_provider::{format_resume_time, ArtistAlbumsPage, SearchResults},
    spotify_sync::PublishedMembership,
    unix_now,
};
use std::sync::Arc;

impl Services {
    fn saved_state(&self) -> (BrowseSnapshot, Arc<PublishedMembership>) {
        (
            self.library.browse_snapshot(None),
            self.spotify_membership.published(),
        )
    }

    pub async fn search_spotify(&self, query: &str, offset: u32) -> Result<SearchResults, String> {
        browse::search_page(
            &self.spotify_session,
            query,
            offset,
            |source| {
                let store = self.cooldown_store.clone();
                async move {
                    crate::tasks::spawn_blocking(move || {
                        store
                            .clear_quota_after_search(source, unix_now())
                            .map_err(|error| error.to_string())
                    })
                    .await
                    .map_err(|error| error.to_string())??;
                    let _ = self.emit(AppEvent::SyncStatusChanged);
                    Ok(())
                }
            },
            || self.saved_state(),
        )
        .await
    }

    pub async fn spotify_album(&self, uri: &str) -> Result<AlbumPageView, String> {
        browse::album_page(&self.spotify_session, uri, || self.saved_state()).await
    }

    pub async fn spotify_artist(&self, artist_id: &str) -> Result<ArtistPageView, String> {
        browse::artist_page(&self.spotify_session, artist_id).await
    }

    pub async fn spotify_artist_albums(
        &self,
        artist_id: &str,
        offset: u32,
    ) -> Result<ArtistAlbumsPage, String> {
        let display_now = chrono::Local::now();
        let page = browse::artist_albums(
            &self.spotify_session,
            &self.cooldown_store,
            artist_id,
            offset,
            unix_now(),
            |deadline| format_resume_time(deadline, display_now),
            || self.saved_state(),
        )
        .await;
        let _ = self.emit(AppEvent::SyncStatusChanged);
        page
    }

    pub async fn follows_artist(&self, artist_id: &str) -> Result<bool, String> {
        browse::artist_following(&self.spotify_session, artist_id, unix_now()).await
    }

    pub async fn follow_artist(&self, artist_id: &str, follow: bool) -> Result<(), String> {
        let (provider, _grant) = actions::mutation_client(&self.spotify_session).await?;
        browse::follow_artist(
            &self.spotify_session,
            provider.as_ref(),
            artist_id,
            follow,
            unix_now(),
        )
        .await
    }

    pub async fn save_spotify_album(
        &self,
        uri: &str,
        name: &str,
        artist: &str,
    ) -> Result<(), String> {
        let (provider, mut membership, _grant) =
            actions::membership_edit(&self.spotify_session, &self.spotify_membership).await?;
        actions::save_album_locked(
            provider.as_ref(),
            &mut membership,
            &self.library.owner(),
            &self.cooldown_store,
            uri,
            name,
            artist,
            unix_now(),
        )
        .await
        .map_err(SpotifyActionFailure::into_message)?;
        self.emit(AppEvent::LibraryChanged)
    }

    pub async fn unsave_spotify_album(&self, uri: String) -> Result<(), String> {
        let (provider, mut membership, grant) =
            actions::membership_edit(&self.spotify_session, &self.spotify_membership).await?;
        actions::remove_album(
            provider.as_ref(),
            &mut membership,
            &self.library.owner(),
            &self.cooldown_store,
            uri,
            unix_now,
        )
        .await
        .map_err(SpotifyActionFailure::into_message)?;
        drop(membership);
        drop(grant);
        self.emit(AppEvent::LibraryChanged)
    }

    /// Returns the library ID of each track, in order.
    pub async fn save_spotify_tracks(&self, uris: Vec<String>) -> Result<Vec<u64>, String> {
        actions::validate_spotify_track_uris(&uris)?;
        let cached = self.playlists.cached_library_tracks(&uris);
        let ids = actions::save_tracks(
            &self.spotify_session,
            &self.spotify_membership,
            &self.library.owner(),
            &self.cooldown_store,
            uris,
            cached,
            unix_now(),
        )
        .await
        .map_err(SpotifyActionFailure::into_message)?;
        self.emit(AppEvent::LibraryChanged)?;
        Ok(ids)
    }

    pub async fn unsave_spotify_track(&self, uri: String) -> Result<(), String> {
        let (provider, mut membership, grant) =
            actions::membership_edit(&self.spotify_session, &self.spotify_membership).await?;
        let excluded = actions::remove_track(
            provider.as_ref(),
            &mut membership,
            &self.library.owner(),
            &self.cooldown_store,
            uri,
            unix_now,
        )
        .await
        .map_err(SpotifyActionFailure::into_message)?;
        drop(membership);
        drop(grant);
        if let Some(id) = excluded {
            self.playback.exclude_track(id).await;
        }
        self.emit(AppEvent::LibraryChanged)
    }
}
