//! Exercise the public controller through a plain Tokio host without a
//! webview, a Spotify session, or a physical audio output device.
use std::{sync::Arc, time::Duration};

use crate::{
    library::{BrowseSnapshot, LibrarySession},
    message::{MessageCode, UserMessage},
    playback::{
        PlayOutcome, PlayRequest, Playback, PlaybackEffect, PlaybackRequests, PlaybackSources,
        QueueRequest,
    },
    playback_resources::{LibraryOrder, LibraryQueue, PlaylistQueue},
    playlists::{PlaylistCache, PlaylistSession, PlaylistSnapshot},
    spotify_session::SpotifySession,
    Application,
};
use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, TokenStore};

struct Sources {
    library: LibrarySession,
    playlists: PlaylistSession,
    allowed: bool,
}
impl PlaybackSources for Sources {
    fn library(&self) -> BrowseSnapshot {
        self.library.browse_snapshot(None)
    }
    fn playlists(&self) -> Result<Arc<PlaylistCache>, UserMessage> {
        Ok(self.playlists.snapshot().unwrap().into_cache())
    }
    async fn authorized_playlist(&self, id: &str) -> Result<PlaylistSnapshot, UserMessage> {
        if !self.allowed || id != "mix" {
            return Err("Access denied".into());
        }
        Ok(self.playlists.snapshot().unwrap())
    }
}
use retune_core::{model::NewTrack, Library};

#[tokio::test]
async fn a_host_receives_reduced_file_errors_for_catalog_queues() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    library.add(NewTrack {
        name: "Missing song".into(),
        uri: retune_audio::file_uri(&dir.path().join("missing.wav")),
        ..Default::default()
    });
    let sources = Sources {
        library: LibrarySession::new(library),
        playlists: PlaylistSession::new(PlaylistCache::default()),
        allowed: false,
    };
    let (application, initial) =
        Application::with_initial_music(sources.library(), Default::default());
    let revision = initial.project().view.queue_revision.unwrap();
    let request = PlayRequest {
        queue: QueueRequest::Library(LibraryQueue {
            revision,
            order: LibraryOrder::Source,
        }),
        start: Some(0),
    };
    let player = Arc::new(Playback::default());
    let (send, mut errors) = tokio::sync::mpsc::unbounded_channel();
    let task = tokio::spawn(player.listen(
        || Err("offline".into()),
        move |effect| {
            if let PlaybackEffect::OperationError { message, .. } = effect {
                send.send(message).unwrap();
            }
        },
    ));
    let requests = PlaybackRequests {
        player: &player,
        application: &application,
        session: &SpotifySession::default(),
        catalog: &Arc::default(),
        sources: &sources,
    };
    let outcome = requests
        .start(request, Some("file:///missing.wav"), |_| {
            panic!("unexpected grant")
        })
        .await
        .unwrap();
    assert_eq!(outcome, PlayOutcome::Started);
    let message = tokio::time::timeout(Duration::from_secs(3), errors.recv())
        .await
        .unwrap();
    let name = "Missing song".into();
    assert_eq!(
        message.map(|message| message.reason),
        Some(MessageCode::TrackUnavailable { name })
    );
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn playlist_retries_recheck_access_and_generation_and_ignore_superseded_errors() {
    let mut library = Library::new();
    library.add(NewTrack {
        uri: "spotify:track:a".into(),
        ..Default::default()
    });
    let cache:PlaylistCache = serde_json::from_value(serde_json::json!({
        "playlists":[{"id":"mix","name":"Mix","owned":true,"snapshot_id":"one","tracks":["spotify:track:a"]}]
    })).unwrap();
    let mut sources = Sources {
        library: LibrarySession::new(library),
        playlists: PlaylistSession::new(cache.clone()),
        allowed: true,
    };
    let token_store: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::default());
    let catalog = Arc::default();
    let session = SpotifySession::configured(
        "offline",
        Arc::new(CachedTokenStore::new(token_store)),
        Arc::clone(&catalog),
    );
    let application = Application::default();
    let player = Playback::default();
    player.set_requested_backend(crate::playback::PlaybackBackend::Local);
    for scenario in ["denied", "changed", "superseded"] {
        sources.allowed = true;
        let queue = PlaylistQueue {
            id: "mix".into(),
            generation: sources.playlists.snapshot().unwrap().generation(),
            metadata: sources.library().metadata,
            positions: None,
        };
        let requests = PlaybackRequests {
            application: &application,
            player: &player,
            session: &session,
            catalog: &catalog,
            sources: &sources,
        };
        let outcome = requests
            .start(
                PlayRequest {
                    queue: QueueRequest::Playlist(queue),
                    start: None,
                },
                None,
                |_| {},
            )
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            PlayOutcome::PlaybackAuthorizationRequired(_)
        ));
        let claim = player.take_retry(true, true).unwrap();
        if scenario == "changed" {
            sources.playlists.publish(cache.clone());
        } else {
            sources.allowed = false;
            if scenario == "superseded" {
                player.begin_play_intent();
            }
        }
        let requests = PlaybackRequests {
            application: &application,
            player: &player,
            session: &session,
            catalog: &catalog,
            sources: &sources,
        };
        let result = requests
            .resume(Some(claim), |_| panic!("invalid retry produced effects"))
            .await;
        match scenario {
            "denied" => assert_eq!(result.unwrap_err().message, "Access denied"),
            "changed" => assert_eq!(result.unwrap_err().reason, MessageCode::PlaylistChanged),
            _ => result.unwrap(),
        }
        assert!(player.pending_prompt().is_none());
    }
}
