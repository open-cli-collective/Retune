//! Playlist transactions shared by native and webview hosts.
use crate::{
    message::{MessageCode, UserMessage},
    persistence::WritePolicy,
    playlist_remote::{self as playlists, PlaylistAddError, PlaylistMutationError as Failure},
    playlist_state::{PlaylistOperation, PlaylistState, PlaylistStore},
    playlist_view::{playlist_list_view, PlaylistListView},
    playlists::PlaylistCache,
    spotify_session::SpotifySession,
};
use retune_core::model::Library;
use retune_spotify::{
    client::{HttpTransport, SpotifyClient, Transport},
    tokens::Tokens,
};
use std::sync::atomic::{AtomicBool, Ordering};

pub struct PlaylistLifecycle<'a, S, P, F> {
    pub state: &'a PlaylistState<S, P>,
    pub session: &'a SpotifySession,
    pub changed: F,
}

pub enum Edit<'a> {
    Create(&'a str),
    Unfollow(&'a str),
    Add {
        id: &'a str,
        uris: Vec<String>,
        library: &'a Library,
    },
    Reorder {
        generation: Option<u64>,
        id: &'a str,
        range_start: u32,
        insert_before: u32,
        range_length: u32,
    },
    Remove {
        generation: Option<u64>,
        id: &'a str,
        indices: &'a [u32],
    },
}
impl Edit<'_> {
    fn log_label(&self) -> String {
        match self {
            Edit::Create(_) => "create".into(),
            Edit::Unfollow(id) => format!("delete or unfollow id={id}"),
            Edit::Add { id, uris, .. } => format!("add id={id} tracks={}", uris.len()),
            Edit::Reorder { id, .. } => format!("reorder id={id}"),
            Edit::Remove { id, indices, .. } => format!("remove id={id} tracks={}", indices.len()),
        }
    }
}
impl<S: PlaylistStore, P: WritePolicy, F: Fn() -> Result<(), String> + Clone + Send + 'static>
    PlaylistLifecycle<'_, S, P, F>
{
    pub(crate) async fn save(
        &self,
        operation: PlaylistOperation,
        cache: PlaylistCache,
        revision: Option<u64>,
    ) -> Result<(), UserMessage> {
        let guard = match revision {
            Some(r) => Some(self.session.commit_revision(r).await?),
            None => None,
        };
        self.publish(operation, cache, guard).await
    }
    pub(crate) async fn publish(
        &self,
        operation: PlaylistOperation,
        cache: PlaylistCache,
        guard: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
    ) -> Result<(), UserMessage> {
        self.state
            .commit_guarded(operation, cache, guard, self.changed.clone())
            .await
            .map(|_| ())
    }
    pub async fn reorder_sidebar(&self, ids: &[String]) -> Result<(), UserMessage> {
        playlists::validate_playlist_ids(ids)?;
        let (operation, mut cache) = self.state.begin_mutation().await?;
        playlists::reorder_playlists(&mut cache, ids)?;
        self.save(operation, cache, None).await
    }
    pub async fn sync(
        &self,
        client: &SpotifyClient<HttpTransport>,
        notify: impl FnOnce(UserMessage),
    ) -> Result<(), UserMessage> {
        let revision = self.session.revision_for(client)?;
        let (operation, current) = self.state.begin_sync().await?;
        let result = if self.state.read_snapshot().is_err() {
            playlists::reconcile(client, &current).await
        } else {
            playlists::sync(client, &current).await
        };
        match result {
            Ok(next) => self.save(operation, next, Some(revision)).await,
            Err(error) => {
                let tokens = client.load_tokens().await.ok().flatten();
                let _guard = self.session.commit_revision(revision).await?;
                dispatch_playlist_error(&self.state.reauth_notified, error, tokens.as_ref(), notify)
                    .map_or(Ok(()), Err)
            }
        }
    }
    pub async fn add_album(
        &self,
        id: &str,
        album_uri: String,
        album_label: Option<&str>,
        library: &Library,
    ) -> Result<(), UserMessage> {
        playlists::validate_playlist_id(id)?;
        playlists::validate_playlist_uris(std::slice::from_ref(&album_uri))?;
        playlists::reject_local_uris(std::slice::from_ref(&album_uri), |_| {
            album_label.map(str::to_owned)
        })?;
        let client = self.session.provider()?;
        let revision = self.session.revision_for(&client)?;
        // Resolve before taking the playlist gate, then recheck the session in execute.
        let uris = album_uris(&client, &album_uri).await?;
        self.execute(&client, revision, Edit::Add { id, uris, library })
            .await
            .map(|_| ())
    }
    pub async fn edit(
        &self,
        client: &SpotifyClient<HttpTransport>,
        edit: Edit<'_>,
    ) -> Result<Option<PlaylistListView>, UserMessage> {
        self.execute(client, self.session.revision_for(client)?, edit)
            .await
    }
    async fn execute<T: Transport>(
        &self,
        client: &SpotifyClient<T>,
        revision: u64,
        edit: Edit<'_>,
    ) -> Result<Option<PlaylistListView>, UserMessage> {
        let label = edit.log_label();
        let result = self.execute_edit(client, revision, edit).await;
        match &result {
            Ok(_) => log::info!("Playlist change done: {label}"),
            Err(error) => log::warn!("Playlist change failed: {label}: {error}"),
        }
        result
    }
    async fn execute_edit<T: Transport>(
        &self,
        client: &SpotifyClient<T>,
        revision: u64,
        edit: Edit<'_>,
    ) -> Result<Option<PlaylistListView>, UserMessage> {
        match &edit {
            Edit::Create(name) => {
                playlists::validate_playlist_name(name)?;
            }
            Edit::Add { id, uris, .. } => {
                playlists::validate_playlist_id(id)?;
                playlists::validate_playlist_uris(uris)?;
            }
            Edit::Remove { id, .. } | Edit::Reorder { id, .. } | Edit::Unfollow(id) => {
                playlists::validate_playlist_id(id)?
            }
        }
        // Check positions only after any earlier edit has settled. Reject a
        // stale command before copying the cache or marking remote work begun.
        let (mut operation, snapshot) = self.state.begin_read().await?;
        if let Edit::Remove { generation, id, .. } | Edit::Reorder { generation, id, .. } = &edit {
            if let Some(expected) = generation {
                if self.state.versioned_snapshot()?.generation() != *expected {
                    return Err(MessageCode::PlaylistsOutdated.into());
                }
            }
            let playlist = snapshot
                .playlists
                .iter()
                .find(|row| row.id == *id)
                .ok_or(MessageCode::PlaylistNotFound)?;
            if !playlist.owned {
                return Err(MessageCode::PlaylistNotOwned.into());
            }
            if playlist.track_count != playlist.tracks.len() {
                return Err(MessageCode::PlaylistItemsUnsupported.into());
            }
        }
        let mut cache = snapshot.as_ref().clone();
        // The shared token store may change between batches. Keep the grant stable through publication.
        let guard = self.session.commit_revision(revision).await?;
        let creating = matches!(edit, Edit::Create(_));
        operation.remote_started();
        let result = match edit {
            Edit::Create(name) => playlists::create(client, &mut cache, name.trim())
                .await
                .map_err(Failure::Spotify),
            Edit::Unfollow(id) => playlists::unfollow(client, &mut cache, id)
                .await
                .map_err(Failure::Spotify),
            Edit::Add { id, uris, library } => {
                playlists::add(client, &mut cache, library, id, uris)
                    .await
                    .map_err(|e| match e {
                        PlaylistAddError::Local(m) => Failure::Other(m),
                        PlaylistAddError::Unknown => {
                            Failure::Other(MessageCode::PlaylistNotFound.into())
                        }
                        PlaylistAddError::ReadOnly => {
                            Failure::Other(MessageCode::PlaylistNotOwned.into())
                        }
                        PlaylistAddError::Spotify(e) => Failure::Spotify(e),
                        PlaylistAddError::Refresh(e) => Failure::Refresh(e),
                    })
            }
            Edit::Reorder {
                generation: _,
                id,
                range_start,
                insert_before,
                range_length,
            } => {
                playlists::reorder(
                    client,
                    &mut cache,
                    id,
                    range_start,
                    insert_before,
                    range_length,
                )
                .await
            }
            Edit::Remove { id, indices, .. } => {
                playlists::remove(client, &mut cache, id, indices).await
            }
        };
        match result {
            Ok(()) => {
                let created = creating.then(|| {
                    playlist_list_view(
                        cache.playlists.last().expect("create inserted playlist"),
                        &[],
                    )
                });
                self.publish(operation, cache, Some(guard)).await?;
                Ok(created)
            }
            Err(Failure::Reloaded) => {
                self.publish(operation, cache, Some(guard)).await?;
                Err(MessageCode::PlaylistReloaded.into())
            }
            Err(Failure::Refresh(error)) => Err(MessageCode::PlaylistsOutdated.saying(format!(
                "Refresh playlists before another change. {}",
                playlist_error(client, error).await
            ))),
            Err(Failure::Other(message)) => {
                operation.remote_resolved();
                Err(message)
            }
            Err(Failure::Spotify(error)) => {
                if !matches!(error, retune_spotify::Error::AmbiguousMutation { .. }) {
                    operation.remote_resolved();
                    return Err(playlist_error(client, error).await);
                }
                let message = playlist_error(client, error).await;
                let recovery = match playlists::reconcile(client, &cache).await {
                    Ok(next) => self.publish(operation, next, Some(guard)).await,
                    Err(error) => Err(error.into()),
                };
                Err(match recovery {
                    Ok(()) => message,
                    Err(e) => {
                        message.worded(|message| format!("{message} Reconciliation failed: {e}"))
                    }
                })
            }
        }
    }
}
async fn album_uris<T: Transport>(
    client: &SpotifyClient<T>,
    uri: &str,
) -> Result<Vec<String>, UserMessage> {
    let album = client
        .album(retune_spotify::spotify_id(uri, "album")?)
        .await?;
    let tracks = album
        .tracks
        .filter(|page| {
            page.next.is_none()
                && page.skipped == 0
                && !page.items.is_empty()
                && page.items.len() == page.total as usize
                && (album.total_tracks == 0 || album.total_tracks == page.total)
        })
        .ok_or_else(|| {
            MessageCode::SpotifyUnavailable
                .saying("Spotify returned incomplete album tracks. Try again later.")
        })?;
    Ok(tracks.items.into_iter().map(|t| t.uri).collect())
}

async fn playlist_error<T: retune_spotify::client::Transport>(
    client: &retune_spotify::client::SpotifyClient<T>,
    error: retune_spotify::Error,
) -> UserMessage {
    let tokens = client.load_tokens().await.ok().flatten();
    match playlists::classify_error(error, tokens.as_ref()) {
        playlists::PlaylistFailure::ReconnectRequired => {
            MessageCode::SpotifyPermissionsMissing.into()
        }
        playlists::PlaylistFailure::Spotify(error) => error.into(),
    }
}

fn dispatch_playlist_error(
    notified: &AtomicBool,
    error: retune_spotify::Error,
    tokens: Option<&Tokens>,
    notify: impl FnOnce(UserMessage),
) -> Option<UserMessage> {
    match playlists::classify_error(error, tokens) {
        playlists::PlaylistFailure::Spotify(error) => Some(error.into()),
        playlists::PlaylistFailure::ReconnectRequired => {
            if !notified.swap(true, Ordering::Relaxed) {
                notify(MessageCode::SpotifyPermissionsMissing.into());
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_reconnect_hint_is_dispatched_once() {
        let notified = AtomicBool::new(false);
        let mut messages = vec![];
        let legacy = Tokens {
            access: String::new(),
            refresh: String::new(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: None,
        };
        let forbidden = || retune_spotify::Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 403,
            body: "Insufficient client scope".into(),
        };

        assert_eq!(
            dispatch_playlist_error(&notified, forbidden(), Some(&legacy), |message| {
                messages.push(message)
            }),
            None
        );
        assert_eq!(
            dispatch_playlist_error(&notified, forbidden(), Some(&legacy), |message| {
                messages.push(message)
            }),
            None
        );
        let hint = UserMessage::from(MessageCode::SpotifyPermissionsMissing);
        assert_eq!(messages, std::slice::from_ref(&hint));
        let unrelated = retune_spotify::Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 500,
            body: hint.message,
        };
        let expected = MessageCode::SpotifyRefused { status: 500 }.saying(unrelated.to_string());
        assert_eq!(
            dispatch_playlist_error(&notified, unrelated, Some(&legacy), |_| panic!()),
            Some(expected)
        );
    }

    use crate::playlists::{CachedPlaylist, TRACK_METADATA_VERSION};
    use retune_spotify::client::{fake_client, Response};
    use serde_json::json;
    fn cached() -> PlaylistCache {
        PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "playlist".into(),
                name: "Old name".into(),
                snapshot_id: "same".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["spotify:track:1".into(), "spotify:track:2".into()].into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        }
    }

    #[derive(Clone, Default)]
    struct Store {
        fail: bool,
    }
    impl PlaylistStore for Store {
        fn exists(&self) -> Result<bool, String> {
            Ok(false)
        }
        fn save(&self, _: &PlaylistCache) -> Result<(), String> {
            if self.fail {
                Err("disk".into())
            } else {
                Ok(())
            }
        }
        fn load(&self) -> Result<PlaylistCache, String> {
            unreachable!()
        }
    }
    #[derive(Default)]
    struct Policy;
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
            Ok(())
        }
        fn mark_recovery_required(&self) {
            panic!()
        }
    }
    #[tokio::test]
    async fn stale_positions_never_reach_spotify_or_poison_the_current_list() {
        let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
        let session = SpotifySession::default();
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let generation = Some(state.versioned_snapshot().unwrap().generation());
        let (operation, mut cache) = state.begin_mutation().await.unwrap();
        cache.playlists[0].name = "new".into();
        state.commit(operation, cache).await.unwrap();
        for edit in [
            Edit::Remove {
                id: "playlist",
                generation,
                indices: &[0],
            },
            Edit::Reorder {
                id: "playlist",
                generation,
                range_start: 0,
                insert_before: 2,
                range_length: 1,
            },
        ] {
            assert!(
                matches!(service.execute(&client,session.revision(),edit).await,Err(e) if e == MessageCode::PlaylistsOutdated.into())
            );
        }
        assert!(client.transport().requests().is_empty());
        assert_eq!(state.read_snapshot().unwrap().playlists[0].name, "new");
    }

    #[tokio::test]
    async fn failed_refresh_blocks_edits_without_replaying_the_write() {
        let library = Library::new();
        for edit in [
            Edit::Add {
                id: "playlist",
                uris: vec!["spotify:track:3".into()],
                library: &library,
            },
            Edit::Remove {
                generation: None,
                id: "playlist",
                indices: &[0],
            },
        ] {
            let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
            let session = SpotifySession::default();
            let service = PlaylistLifecycle {
                state: &state,
                session: &session,
                changed: || panic!(),
            };
            let client = fake_client(
                [
                    Response::json(200, json!({"snapshot_id":"new"})),
                    Response::json(403, json!({})),
                ],
                &retune_spotify::auth::SCOPES,
            );
            assert!(service
                .execute(&client, session.revision(), edit)
                .await
                .err()
                .unwrap()
                .message
                .contains("Refresh playlists"));
            assert!(state.read_snapshot().is_err());
            assert!(service
                .execute(&client, session.revision(), Edit::Unfollow("playlist"))
                .await
                .is_err());
            assert_eq!(client.transport().requests().len(), 2);
        }
    }
    #[tokio::test]
    async fn publication_follows_save_and_rejected_edits_preserve_reads() {
        for (status, fail) in [(403, false), (200, true), (200, false)] {
            let state =
                std::sync::Arc::new(PlaylistState::<_, Policy>::new(cached(), Store { fail }));
            let session = SpotifySession::default();
            let notified = std::sync::Arc::new(AtomicBool::new(false));
            let signal = notified.clone();
            let published = state.clone();
            let service = PlaylistLifecycle {
                state: &state,
                session: &session,
                changed: move || {
                    assert!(published.read_snapshot().unwrap().playlists.is_empty());
                    signal.store(true, Ordering::Relaxed);
                    Ok(())
                },
            };
            let client = fake_client(
                [Response::json(status, json!({}))],
                &retune_spotify::auth::SCOPES,
            );
            let ok = service
                .execute(&client, session.revision(), Edit::Unfollow("playlist"))
                .await
                .is_ok();
            assert_eq!(ok, status == 200 && !fail);
            assert_eq!(notified.load(Ordering::Relaxed), ok);
            assert_eq!(state.read_snapshot().is_err(), fail);
            assert_eq!(client.transport().requests().len(), 1);
        }
    }
    #[tokio::test]
    async fn queued_edit_must_still_belong_to_current_session() {
        let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
        let session = SpotifySession::default();
        let revision = session.revision();
        session.invalidate().await;
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        assert!(service
            .execute(&client, revision, Edit::Unfollow("playlist"))
            .await
            .is_err());
        assert!(client.transport().requests().is_empty());
        assert_eq!(*state.read_snapshot().unwrap(), cached());
    }

    #[tokio::test]
    async fn recovery_retains_local_shadows_but_hides_them_without_credentials() {
        let mut cache = cached();
        let mut shadow = cache.playlists[0].clone();
        shadow.owned = false;
        shadow.id = "shadow".into();
        shadow.shadow = Some(crate::playlists::Shadow {
            account: "user".into(),
            refreshed_at: 1,
            attempted_at: 1,
            error: None,
        });
        cache.playlists.push(shadow.clone());
        let state = PlaylistState::<_, Policy>::new(cache, Store::default());
        let session = SpotifySession::default();
        assert_eq!(state.list(&session, &[]).await.unwrap().len(), 1);
        assert!(state.authorized_playlist(&session, "shadow").await.is_err());
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        assert!(service.stop_shadowing("shadow".into()).await.is_err());
        assert_eq!(state.snapshot().unwrap().playlists.len(), 2);
        let (gate, _) = state.begin_mutation().await.unwrap();
        let removal = service.stop_shadowing("shadow".into());
        tokio::pin!(removal);
        tokio::select! {biased;
           _=&mut removal=>panic!("removal bypassed playlist gate"),
           _=tokio::task::yield_now()=>{}
        }
        session.invalidate().await;
        drop(gate);
        assert_eq!(
            removal.await.unwrap_err().reason,
            MessageCode::SpotifyConnectionChanged
        );
        assert_eq!(state.snapshot().unwrap().playlists.len(), 2);
        let (mut operation, _) = state.begin_mutation().await.unwrap();
        operation.remote_started();
        drop(operation);
        let (_guard, base) = state.begin_sync().await.unwrap();
        assert_eq!(base.playlists, [shadow]);
    }
    #[tokio::test]
    async fn album_add_requires_a_complete_ordered_track_list() {
        for total in [2, 3] {
            let client = fake_client(
                [Response::json(
                    200,
                    json!({"id":"abc","uri":"spotify:album:abc","name":"Album","tracks":{"next":null,"total":total,"items":[{"uri":"spotify:track:2","name":"Two"},{"uri":"spotify:track:1","name":"One"}]}}),
                )],
                &retune_spotify::auth::SCOPES,
            );
            let result = album_uris(&client, "spotify:album:abc").await;
            if total == 2 {
                assert_eq!(result.unwrap(), ["spotify:track:2", "spotify:track:1"]);
            } else {
                assert!(result.is_err());
            }
            assert_eq!(client.transport().requests().len(), 1);
        }
    }
    #[tokio::test]
    async fn partial_batch_failure_cannot_publish_a_stale_playlist() {
        let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
        let session = SpotifySession::default();
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        let client = fake_client(
            [
                Response::json(200, json!({"snapshot_id":"first"})),
                Response::json(403, json!({})),
                Response::json(200, json!({"id":"user"})),
                Response::json(200, json!({"items":[null],"next":null,"total":1})),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let edit = Edit::Add {
            id: "playlist",
            uris: vec!["spotify:track:3".into(); 101],
            library: &Library::new(),
        };
        let write = service.execute(&client, session.revision(), edit);
        tokio::pin!(write);
        // FakeTransport yields after recording each request.
        while client.transport().requests().len() < 2 {
            tokio::select! {biased;
              _=&mut write=>panic!("write ended before batch two"),
              _=tokio::task::yield_now()=>{}
            }
        }
        // Independent library publication must remain possible while network I/O is pending.
        let library_commit = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            session.commit_revision(session.revision()),
        )
        .await
        .unwrap()
        .unwrap();
        drop(library_commit);
        let invalidate = session.invalidate();
        tokio::pin!(invalidate);
        tokio::select! {biased;
           _=&mut invalidate=>panic!("session changed during a write"),
           result=&mut write=>assert!(result.is_err())
        }
        invalidate.await;
        assert!(state.read_snapshot().is_err());
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[2].method, retune_spotify::client::Method::Get);
    }

    #[tokio::test]
    async fn truncated_reconciliation_keeps_reads_blocked() {
        for next in [None, Some("next")] {
            let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
            let session = SpotifySession::default();
            let service = PlaylistLifecycle {
                state: &state,
                session: &session,
                changed: || panic!(),
            };
            let client = fake_client(
                [
                    Response::json(200, json!({"snapshot_id":"first"})),
                    Response::json(403, json!({})),
                    Response::json(200, json!({"id":"user"})),
                    Response::json(200, json!({"items":[],"next":next,"total":1})),
                ],
                &retune_spotify::auth::SCOPES,
            );
            let edit = Edit::Add {
                id: "playlist",
                uris: vec!["spotify:track:3".into(); 101],
                library: &Library::new(),
            };
            assert!(service
                .execute(&client, session.revision(), edit)
                .await
                .is_err());
            assert!(state.read_snapshot().is_err());
            assert_eq!(client.transport().requests().len(), 4);
        }
    }
    #[tokio::test]
    async fn truncated_track_refresh_after_write_blocks_reads() {
        let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
        let session = SpotifySession::default();
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        let client = fake_client(
            [
                Response::json(200, json!({"snapshot_id":"new"})),
                Response::json(200, json!({"items":[],"next":null,"total":1})),
            ],
            &retune_spotify::auth::SCOPES,
        );
        assert!(service
            .execute(
                &client,
                session.revision(),
                Edit::Remove {
                    generation: None,
                    id: "playlist",
                    indices: &[0]
                }
            )
            .await
            .is_err());
        assert!(state.read_snapshot().is_err());
        assert_eq!(client.transport().requests().len(), 2);
    }
    #[tokio::test]
    async fn malformed_success_needs_reconciliation() {
        let state = PlaylistState::<_, Policy>::new(cached(), Store::default());
        let session = SpotifySession::default();
        let service = PlaylistLifecycle {
            state: &state,
            session: &session,
            changed: || panic!(),
        };
        let client = fake_client(
            [
                Response::json(201, json!({})),
                Response::json(403, json!({})),
            ],
            &retune_spotify::auth::SCOPES,
        );
        assert!(service
            .execute(&client, session.revision(), Edit::Create("new"))
            .await
            .is_err());
        assert!(state.read_snapshot().is_err());
        assert_eq!(client.transport().requests().len(), 2);
    }
}
