//! Ratings, track edits and the local decisions about duplicates.
use super::{AppEvent, Services};
use crate::{
    library_view::TrackInfoView,
    message::UserMessage,
    spotify_sync::PublishedMembership,
    track_edits::{
        notify_edit, validate_metadata, DecisionTrack, GetInfoEdit, GetInfoTargets, MergeEdit,
        TrackEdits, TrackMergePreview,
    },
};
use retune_core::model::{AlbumKey, NewTrack, Rating, SourceId, TrackId};
use std::{future::Future, sync::Arc};

fn rating(stars: u8) -> Result<Rating, String> {
    Rating::new(stars).ok_or_else(|| "rating must be 1 through 5".to_string())
}

impl Services {
    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> Result<T, String> + Send + 'static,
    ) -> Result<T, UserMessage> {
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || work(&services))
            .await
            .map_err(|error| error.to_string())?
            .map_err(Into::into)
    }

    async fn publish_edit<T, E: From<String> + Into<UserMessage>>(
        &self,
        edit: impl Future<Output = Result<T, E>>,
    ) -> Result<T, UserMessage> {
        notify_edit(&self.library, edit, || self.emit(AppEvent::LibraryChanged))
            .await
            .map_err(Into::into)
    }

    fn edits(
        &self,
    ) -> TrackEdits<
        '_,
        crate::store::FsOverlayStore,
        crate::restore_latch::RestoreMutationState,
        impl Fn() -> Arc<PublishedMembership> + '_,
    > {
        TrackEdits {
            library: &self.library,
            membership: || self.spotify_membership.published(),
            playback: &self.playback,
        }
    }

    pub async fn track_info(self: &Arc<Self>, id: u64) -> Result<TrackInfoView, UserMessage> {
        self.blocking(move |services| {
            let membership = services.spotify_membership.published();
            let library = services.library.read_snapshot();
            let track = library
                .get(TrackId(id))
                .ok_or_else(|| format!("unknown track id {id}"))?;
            Ok(TrackInfoView::from_track(&library, track, &membership))
        })
        .await
    }

    /// Clicking the current rating clears it. Emits no event: the caller
    /// already knows which row changed.
    pub async fn click_track_star(self: &Arc<Self>, id: u64, stars: u8) -> Result<(), UserMessage> {
        let rating = rating(stars)?;
        self.blocking(move |services| services.library.click_track_star(TrackId(id), rating))
            .await
    }

    /// `None` clears the album's rating. Emits no event, as above.
    pub async fn rate_album(
        self: &Arc<Self>,
        source: SourceId,
        art: String,
        alb: String,
        stars: Option<u8>,
    ) -> Result<(), UserMessage> {
        validate_metadata("Artist", &art)?;
        validate_metadata("Album", &alb)?;
        let rating = stars.map(rating).transpose()?;
        self.blocking(move |services| {
            services
                .library
                .set_album_rating(AlbumKey { source, art, alb }, rating)
        })
        .await
    }

    /// A track that is off is skipped, including in the current queue. Emits
    /// no event, as above.
    pub async fn set_track_enabled(
        self: &Arc<Self>,
        id: u64,
        enabled: bool,
    ) -> Result<(), UserMessage> {
        self.blocking(move |services| services.library.set_track_enabled(TrackId(id), enabled))
            .await?;
        if !enabled {
            self.playback.exclude_track(id).await;
        }
        Ok(())
    }

    pub async fn edit_tracks(
        self: &Arc<Self>,
        targets: GetInfoTargets,
        edit: GetInfoEdit,
    ) -> Result<(), UserMessage> {
        self.publish_edit(
            self.blocking(move |services| services.library.save_get_info(targets, edit)),
        )
        .await
    }

    async fn lookup(&self, id: String) -> Result<NewTrack, String> {
        let provider = self.provider()?;
        let revision = self.spotify_session.revision_for(&provider)?;
        let track = match provider.track(&id).await {
            Ok(track) => track,
            Err(error) => {
                use crate::spotify_actions::ActionErrors;
                return Err(self
                    .cooldown_store
                    .failure(error, None)
                    .await
                    .into_message());
            }
        };
        let _grant = self.spotify_session.commit_revision(revision).await?;
        Ok(retune_spotify::normalize::track(&track, None, None))
    }

    /// Its revision goes back in `merge_tracks`, which refuses if a track
    /// changed in between.
    pub async fn preview_merge(
        &self,
        ids: Vec<u64>,
        target_uri: Option<String>,
    ) -> Result<TrackMergePreview, UserMessage> {
        self.edits()
            .preview(ids, target_uri, |id| self.lookup(id))
            .await
            .map_err(Into::into)
    }

    pub async fn merge_tracks(
        &self,
        ids: Vec<u64>,
        target_uri: String,
        edit: MergeEdit,
        expected_revision: String,
    ) -> Result<u64, UserMessage> {
        let edits = self.edits();
        self.publish_edit(edits.merge(ids, target_uri, edit, expected_revision, |id| {
            self.lookup(id)
        }))
        .await
    }

    pub async fn undo_merge(&self, id: u64) -> Result<(), UserMessage> {
        let edits = self.edits();
        self.publish_edit(edits.undo(id)).await
    }

    /// Removes tracks from Retune only. Nothing changes on Spotify or on disk.
    pub async fn remove_tracks(&self, ids: Vec<u64>) -> Result<(), UserMessage> {
        let edits = self.edits();
        self.publish_edit(edits.remove(ids)).await
    }

    pub async fn removed_tracks(&self) -> Result<Vec<DecisionTrack>, UserMessage> {
        self.edits().removed().await.map_err(Into::into)
    }

    pub async fn restore_track(&self, uri: String) -> Result<u64, UserMessage> {
        let edits = self.edits();
        self.publish_edit(edits.restore(uri)).await
    }
}
