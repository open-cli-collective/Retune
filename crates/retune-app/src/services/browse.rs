//! Searching Spotify and saving what is found there.
use super::{AppEvent, Services};
use crate::{
    artwork::{self, authorized_local_artwork_path, Cover},
    library::BrowseSnapshot,
    message::{MessageCode, UserMessage},
    spotify_actions::{self as actions, writes::Edit},
    spotify_browse::{self as browse, AlbumPageView, ArtistPageView, SearchArtist},
    spotify_membership::SpotifyActionFailure,
    spotify_provider::{format_resume_time, spotify_id, ArtistAlbumsPage, SearchResults},
    spotify_sync::PublishedMembership,
    unix_now,
};
use retune_spotify::client::Track;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A confirmed interactive edit, scoped to the connection that performed it.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpotifyChange {
    pub session_revision: u64,
    pub update: SpotifyUpdate,
}

#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum SpotifyUpdate {
    Artist {
        id: String,
        following: bool,
    },
    Album {
        uri: String,
        saved: bool,
    },
    Track {
        uri: String,
        saved: bool,
        track_id: Option<u64>,
        removed_id: Option<u64>,
        enabled: bool,
    },
}

impl SpotifyUpdate {
    /// Apply an exact membership delta. Return true when the page needs
    /// reprojection, e.g. when adding or losing a local track identity.
    pub fn apply_to_album(&self, album: &mut AlbumPageView) -> bool {
        match self {
            Self::Artist { .. } => false,
            Self::Album { uri, saved } => {
                if *uri != album.uri {
                    return false;
                }
                album.saved_album = *saved;
                true
            }
            Self::Track {
                uri,
                saved,
                track_id,
                removed_id,
                enabled,
            } => {
                let mut reload = false;
                for row in &mut album.tracks {
                    if removed_id.is_some() && row.track_id == *removed_id {
                        reload = true;
                    }
                    if row.uri == *uri {
                        row.saved_individually = *saved;
                        if track_id.is_some() && row.track_id == *track_id {
                            row.enabled = *enabled;
                        } else {
                            reload = true;
                        }
                    } else if track_id.is_some() && row.track_id == *track_id {
                        row.enabled = *enabled;
                    }
                }
                reload
            }
        }
    }
}

impl Services {
    fn spotify_changed(&self, update: SpotifyUpdate) {
        // An observer failure cannot turn a committed edit into a retry.
        if let Err(error) = self.emit(AppEvent::SpotifyChanged(SpotifyChange {
            session_revision: self.spotify_session.published_revision(),
            update,
        })) {
            log::warn!("Could not publish Spotify edit: {error}");
        }
    }

    fn track_changed(&self, uri: String, saved: bool, affected: Option<u64>) {
        let library = self.library.read_snapshot();
        let track = affected.and_then(|id| library.get(retune_core::model::TrackId(id)));
        self.spotify_changed(SpotifyUpdate::Track {
            uri,
            saved,
            track_id: track.map(|t| t.id.0),
            removed_id: affected.filter(|_| track.is_none()),
            enabled: track.is_none_or(|t| t.enabled),
        });
    }
}

/// Where a track row can lead.
#[derive(Clone, Copy, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SpotifyDestination {
    Album,
    Artist,
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SpotifyNavigation {
    Album {
        uri: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        highlight: String,
    },
    Artist {
        id: String,
    },
}

fn track_destination(
    track: &Track,
    destination: SpotifyDestination,
) -> Result<SpotifyNavigation, UserMessage> {
    match destination {
        SpotifyDestination::Album => track
            .album
            .as_ref()
            .map(|album| SpotifyNavigation::Album {
                uri: album.uri.clone(),
                highlight: track.uri.clone(),
            })
            .ok_or_else(|| {
                MessageCode::SpotifyItemUnavailable.saying("Spotify album is unavailable.")
            }),
        SpotifyDestination::Artist => track
            .artists
            .first()
            .map(|artist| SpotifyNavigation::Artist {
                id: artist.id.clone(),
            })
            .ok_or_else(|| {
                MessageCode::SpotifyItemUnavailable.saying("Spotify artist is unavailable.")
            }),
    }
}

impl Services {
    fn saved_state(&self) -> (BrowseSnapshot, Arc<PublishedMembership>) {
        (
            self.library.browse_snapshot(None),
            self.spotify_membership.published(),
        )
    }

    pub async fn search_spotify(
        &self,
        query: &str,
        offset: u32,
    ) -> Result<SearchResults, UserMessage> {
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

    pub async fn spotify_album(&self, uri: &str) -> Result<AlbumPageView, UserMessage> {
        browse::album_page(&self.spotify_session, uri, || self.saved_state()).await
    }

    pub async fn spotify_artist(&self, artist_id: &str) -> Result<ArtistPageView, UserMessage> {
        browse::artist_page(&self.spotify_session, artist_id).await
    }

    pub async fn spotify_artist_albums(
        &self,
        artist_id: &str,
        offset: u32,
    ) -> Result<ArtistAlbumsPage, UserMessage> {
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

    pub async fn follows_artist(&self, artist_id: &str) -> Result<bool, UserMessage> {
        browse::artist_following(&self.spotify_session, artist_id, unix_now()).await
    }

    /// Everyone the user follows, by name.
    pub async fn followed_artists(&self) -> Result<Arc<[SearchArtist]>, UserMessage> {
        let connection = self.connection().await?;
        if !connection.connected {
            return Err(MessageCode::SpotifyDisconnected.into());
        }
        let missing = connection.missing_scopes;
        if missing.iter().any(|scope| scope == "user-follow-read") {
            return Err(MessageCode::SpotifyPermissionsMissing
                .saying("Connect Spotify again to see the artists you follow."));
        }
        browse::followed_artists(&self.spotify_session, unix_now()).await
    }

    pub async fn follow_artist(&self, artist_id: &str, follow: bool) -> Result<(), UserMessage> {
        let revision = self.spotify_session.revision();
        let id = spotify_id(artist_id, "artist")?;
        self.spotify_session
            .writes
            .follow(revision, id, follow, async {
                let (provider, _grant) =
                    actions::mutation_client(&self.spotify_session, revision).await?;
                browse::follow_artist(
                    &self.spotify_session,
                    provider.as_ref(),
                    artist_id,
                    follow,
                    unix_now(),
                )
                .await?;
                self.spotify_changed(SpotifyUpdate::Artist {
                    id: id.to_owned(),
                    following: follow,
                });
                Ok(())
            })
            .await
    }

    pub async fn save_spotify_album(
        &self,
        uri: &str,
        name: &str,
        artist: &str,
    ) -> Result<(), UserMessage> {
        self.change_spotify_membership(Edit::SaveAlbum {
            uri: uri.to_owned(),
            name: name.to_owned(),
            artist: artist.to_owned(),
        })
        .await
        .map(drop)
    }

    pub async fn unsave_spotify_album(&self, uri: String) -> Result<(), UserMessage> {
        self.change_spotify_membership(Edit::RemoveAlbum(uri))
            .await
            .map(drop)
    }

    pub async fn unsave_spotify_track(&self, uri: String) -> Result<(), UserMessage> {
        self.change_spotify_membership(Edit::RemoveTrack(uri))
            .await
            .map(drop)
    }

    /// Returns one library ID per distinct URI, in first-occurrence order.
    pub async fn save_spotify_tracks(&self, uris: Vec<String>) -> Result<Vec<u64>, UserMessage> {
        actions::validate_spotify_track_uris(&uris)?;
        let revision = self.spotify_session.revision();
        let edit = match uris.as_slice() {
            [uri] => Some(Edit::SaveTrack(uri.clone())),
            _ => None,
        };
        self.spotify_session
            .writes
            .run(revision, edit.clone(), async {
                let (ids, membership, grant) = actions::save_tracks(
                    &self.spotify_session,
                    &self.spotify_membership,
                    &self.library.owner(),
                    &self.cooldown_store,
                    uris,
                    |missing| self.playlists.cached_library_tracks(missing),
                    revision,
                )
                .await
                .map_err(SpotifyActionFailure::into_message)?;
                if let Some(Edit::SaveTrack(uri)) = edit {
                    self.track_changed(uri, true, ids.first().copied());
                }
                drop(membership);
                drop(grant);
                self.emit(AppEvent::LibraryChanged)?;
                Ok(ids)
            })
            .await
    }

    /// Single-row edits from native views and command hosts use the same
    /// admission and completion path. Only a track save returns library IDs.
    pub async fn change_spotify_membership(&self, edit: Edit) -> Result<Vec<u64>, UserMessage> {
        if let Edit::SaveTrack(uri) = edit {
            return self.save_spotify_tracks(vec![uri]).await;
        }
        let revision = self.spotify_session.revision();
        self.spotify_session
            .writes
            .run(revision, Some(edit.clone()), async {
                let (provider, mut membership, grant) = actions::membership_edit(
                    &self.spotify_session,
                    revision,
                    &self.spotify_membership,
                )
                .await?;
                let owner = self.library.owner();
                let target = edit.uri().to_string();
                let album = edit.is_album();
                let saved = edit.saved();
                let excluded = match edit {
                    Edit::SaveAlbum { uri, name, artist } => {
                        actions::save_album_locked(
                            provider.as_ref(),
                            &mut membership,
                            &owner,
                            &self.cooldown_store,
                            &uri,
                            &name,
                            &artist,
                            unix_now(),
                        )
                        .await
                        .map_err(SpotifyActionFailure::into_message)?;
                        None
                    }
                    Edit::RemoveAlbum(uri) => {
                        actions::remove_album(
                            provider.as_ref(),
                            &mut membership,
                            &owner,
                            &self.cooldown_store,
                            uri,
                            unix_now,
                        )
                        .await
                        .map_err(SpotifyActionFailure::into_message)?;
                        None
                    }
                    Edit::RemoveTrack(uri) => actions::remove_track(
                        provider.as_ref(),
                        &mut membership,
                        &owner,
                        &self.cooldown_store,
                        uri,
                        unix_now,
                    )
                    .await
                    .map_err(SpotifyActionFailure::into_message)?,
                    Edit::SaveTrack(_) => {
                        unreachable!("track saves prepare metadata before taking the grant")
                    }
                };
                if album {
                    self.spotify_changed(SpotifyUpdate::Album { uri: target, saved });
                } else {
                    self.track_changed(target, saved, excluded);
                }
                drop(membership);
                drop(grant);
                if let Some(id) = excluded {
                    self.playback.exclude_track(id).await;
                }
                self.emit(AppEvent::LibraryChanged)?;
                Ok(vec![])
            })
            .await
    }

    /// The album or first artist of a Spotify track.
    pub async fn track_destination(
        &self,
        uri: &str,
        destination: SpotifyDestination,
    ) -> Result<SpotifyNavigation, UserMessage> {
        let id = spotify_id(uri, "track").map_err(|_| MessageCode::NotFromSpotify)?;
        let track = self
            .provider()?
            .track(id)
            .await
            .map_err(|error| error.to_string())?;
        track_destination(&track, destination)
    }

    /// The cover for a library or Spotify track. A smaller width may return a
    /// reduced copy.
    pub async fn artwork(&self, uri: &str, min_width: u32) -> Result<Option<Cover>, UserMessage> {
        let local = authorized_local_artwork_path(&self.library.read_snapshot(), uri)?;
        let client = self.provider().ok();
        artwork::cover(
            client.as_deref(),
            &self.local_artwork_cache,
            local,
            uri,
            min_width,
        )
        .await
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connected_client_reconfiguration_publishes_the_next_edit_revision() {
        use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, Tokens};
        let dir = tempfile::tempdir().unwrap();
        let mut services = Services::for_test(
            dir.path(),
            retune_core::model::Library::new(),
            Default::default(),
            crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
            crate::lastfm::importer::Service::new(dir.path()),
        );
        let tokens = Tokens {
            access: "test".into(),
            refresh: "test".into(),
            expires_at: 0,
            scopes: String::new(),
            playback_credentials: None,
        };
        services.token_store = Arc::new(CachedTokenStore::new(Box::new(InMemoryTokenStore::new(
            Some(tokens),
        ))));
        let (tx, rx) = std::sync::mpsc::channel();
        services.events = Arc::new(move |event| {
            tx.send(event).unwrap();
            Ok(())
        });
        let old = services.connection().await.unwrap();
        assert!(old.connected);
        services
            .update_settings(crate::settings::SettingsPatch {
                spotify_client_id: Some("replacement".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        services.spotify_changed(SpotifyUpdate::Artist {
            id: "artist".into(),
            following: true,
        });
        let revisions = rx
            .try_iter()
            .filter_map(|event| match event {
                AppEvent::ConnectionChanged(state) if state.connected => {
                    Some(("connection", state.session_revision))
                }
                AppEvent::SpotifyChanged(change) => Some(("edit", change.session_revision)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let revision = services.connection().await.unwrap().session_revision;
        assert!(revision > old.session_revision);
        assert_eq!(
            revisions,
            vec![("connection", revision), ("edit", revision)]
        );
    }

    #[test]
    fn track_destinations_are_canonical() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "uri": "spotify:track:track1", "name": "Song", "artists": [{"id": "artist1", "name": "Artist"}],
            "album": {"id": "album1", "uri": "spotify:album:album1", "name": "Album"}
        })).unwrap();
        assert_eq!(
            track_destination(&track, SpotifyDestination::Album).unwrap(),
            SpotifyNavigation::Album {
                uri: "spotify:album:album1".into(),
                highlight: "spotify:track:track1".into()
            }
        );
        assert_eq!(
            track_destination(&track, SpotifyDestination::Artist).unwrap(),
            SpotifyNavigation::Artist {
                id: "artist1".into()
            }
        );
    }

    #[tokio::test]
    async fn artwork_for_files_outside_the_library_is_refused_before_reading() {
        let dir = tempfile::tempdir().unwrap();
        let services = Services::for_test(
            dir.path(),
            retune_core::model::Library::new(),
            Default::default(),
            crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
            crate::lastfm::importer::Service::new(dir.path()),
        );
        assert!(services.artwork("file:///etc/passwd", 64).await.is_err());
        assert!(!dir.path().join("artwork-cache").exists());
    }
}
