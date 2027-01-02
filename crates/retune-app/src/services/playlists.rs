//! Spotify playlists and read-only copies of other people's.
use super::Services;
use crate::{
    message::{MessageCode, UserMessage},
    playback::PlaybackSources,
    playback_resources::PlaylistQueue,
    playlist_lifecycle::Edit,
    playlist_view::{playlist_track_views, PlaylistListView, PlaylistRow, PlaylistTracksReply},
    playlists::RowPlan,
    shadow_playlists::{Candidate, Progress, Reader},
    track_order::{playlist_order, TrackSort},
};

impl Services {
    /// Each playlist says whether it contains all of `uris`.
    pub async fn list_playlists(
        &self,
        uris: &[String],
    ) -> Result<Vec<PlaylistListView>, UserMessage> {
        self.playlists.list(&self.spotify_session, uris).await
    }

    /// Reads one playlist on a worker thread and hands the borrowed rows to
    /// `project`. There are no rows when `known` is still current. `preview`
    /// gets the first rows of a long playlist early.
    pub async fn playlist_tracks<T: Send + 'static>(
        &self,
        id: String,
        known: Option<&str>,
        catalog: Option<(u64, u64)>,
        preview: impl FnOnce(&[PlaylistRow<'_>]) + Send + 'static,
        project: impl FnOnce(PlaylistTracksReply<'_>) -> Result<T, String> + Send + 'static,
    ) -> Result<T, UserMessage> {
        let snapshot = self
            .authorized_playlist(&id)
            .await
            .inspect_err(|error| log::warn!("Could not load playlist id={id}: {error}"))?;
        let generation = snapshot.generation();
        // Only validate session-local rows after checking authority and ownership.
        let view = self.library.browse_snapshot(None);
        let (revision, plan) = self
            .application
            .plan_playlist(&id, &snapshot, &view, known, catalog);
        let queue = PlaylistQueue {
            positions: None,
            id: id.clone(),
            generation,
            metadata: view.metadata,
        };
        match plan {
            RowPlan::Reuse => Ok(project(PlaylistTracksReply {
                revision,
                queue,
                rows: None,
                library: view.shared_library(),
                snapshot: &view,
            })?),
            RowPlan::Project(source) => crate::tasks::spawn_blocking(move || {
                let rows = playlist_track_views(snapshot.cache(), &view, &id, source, preview)?;
                Ok(project(PlaylistTracksReply {
                    revision,
                    queue,
                    rows: Some(rows),
                    library: view.shared_library(),
                    snapshot: &view,
                })?)
            })
            .await
            .map_err(|error| error.to_string())?,
        }
    }

    /// Where each row of a playlist reply goes when it is sorted.
    pub async fn playlist_order(
        &self,
        queue: PlaylistQueue,
        sort: TrackSort,
    ) -> Result<Vec<u32>, UserMessage> {
        let snapshot = self.authorized_playlist(&queue.id).await?;
        let view = self.library.browse_snapshot(None);
        if !queue.is_current(&snapshot, &view) {
            return Err(MessageCode::PlaylistChanged.saying("The playlist changed."));
        }
        crate::tasks::spawn_blocking(move || {
            let rows = playlist_track_views(snapshot.cache(), &view, &queue.id, None, |_| {})?;
            Ok(playlist_order(&rows, sort))
        })
        .await
        .map_err(|error| error.to_string())?
    }

    pub async fn reorder_playlists(&self, ids: &[String]) -> Result<(), UserMessage> {
        self.playlist_lifecycle().reorder_sidebar(ids).await
    }

    async fn edit_playlist(&self, edit: Edit<'_>) -> Result<Option<PlaylistListView>, UserMessage> {
        self.playlist_lifecycle()
            .edit(self.provider()?.as_ref(), edit)
            .await
    }

    pub async fn create_playlist(&self, name: &str) -> Result<PlaylistListView, UserMessage> {
        self.edit_playlist(Edit::Create(name))
            .await?
            .ok_or_else(|| "Playlist was not created.".into())
    }

    /// Deletes an owned playlist, or stops following someone else's.
    pub async fn unfollow_playlist(&self, id: &str) -> Result<(), UserMessage> {
        self.edit_playlist(Edit::Unfollow(id)).await.map(|_| ())
    }

    pub async fn add_to_playlist(&self, id: &str, uris: Vec<String>) -> Result<(), UserMessage> {
        let library = self.library.read_snapshot();
        self.edit_playlist(Edit::Add {
            id,
            uris,
            library: &library,
        })
        .await
        .map(|_| ())
    }

    pub async fn add_album_to_playlist(
        &self,
        id: &str,
        album_uri: String,
        album_label: Option<&str>,
    ) -> Result<(), UserMessage> {
        let library = self.library.read_snapshot();
        self.playlist_lifecycle()
            .add_album(id, album_uri, album_label, &library)
            .await
    }

    pub async fn move_in_playlist(
        &self,
        id: &str,
        range_start: u32,
        insert_before: u32,
        range_length: u32,
    ) -> Result<(), UserMessage> {
        self.move_in_playlist_at(id, range_start, insert_before, range_length, None)
            .await
    }

    pub async fn move_in_playlist_at(
        &self,
        id: &str,
        range_start: u32,
        insert_before: u32,
        range_length: u32,
        generation: Option<u64>,
    ) -> Result<(), UserMessage> {
        self.edit_playlist(Edit::Reorder {
            generation,
            id,
            range_start,
            insert_before,
            range_length,
        })
        .await
        .map(|_| ())
    }

    pub async fn remove_from_playlist(&self, id: &str, indices: &[u32]) -> Result<(), UserMessage> {
        self.remove_from_playlist_at(id, indices, None).await
    }

    pub async fn remove_from_playlist_at(
        &self,
        id: &str,
        indices: &[u32],
        generation: Option<u64>,
    ) -> Result<(), UserMessage> {
        self.edit_playlist(Edit::Remove {
            id,
            indices,
            generation,
        })
        .await
        .map(|_| ())
    }

    /// Playlists of other people that can be copied.
    pub async fn shadow_candidates(&self) -> Result<Vec<Candidate>, UserMessage> {
        self.playlist_lifecycle().discover::<Reader>().await
    }

    pub async fn shadow_playlist(
        &self,
        id: String,
        account: Option<String>,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> Result<(), UserMessage> {
        self.playlist_lifecycle()
            .shadow::<Reader>(id, account, progress)
            .await
    }

    pub async fn stop_shadowing(&self, id: String) -> Result<(), UserMessage> {
        self.playlist_lifecycle().stop_shadowing(id).await
    }

    /// Updates one copy, or all of them. Recent ones are skipped unless forced.
    pub async fn refresh_shadows(
        &self,
        id: Option<String>,
        force: bool,
        progress: impl Fn(Progress) + Send + Sync,
    ) -> Result<(), UserMessage> {
        self.playlist_lifecycle()
            .refresh::<Reader>(id, force, crate::unix_now, progress)
            .await
    }
}
