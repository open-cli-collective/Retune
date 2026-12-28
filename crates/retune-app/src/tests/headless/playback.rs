//! Real controller, empty in-memory credentials and no physical output.
use crate::{
    library::{BrowseSnapshot, LibrarySession},
    message::{MessageCode, UserMessage},
    playback::{
        ListeningFact, PendingRetry, PlayOutcome, PlayRequest, Playback, PlaybackBackend,
        PlaybackDurableEffect, PlaybackEffect, PlaybackEffects, PlaybackRequests, PlaybackSources,
        QueueRequest, QueueTracks, SnapshotTrack,
    },
    playback_resources::{LibraryQueue, PlaybackResource, PlaylistQueue},
    playlists::{CachedPlaylist, PlaylistCache, PlaylistSession, PlaylistSnapshot},
    spotify_session::SpotifySession,
    Application,
};
use retune_spotify::tokens::{CachedTokenStore, InMemoryTokenStore, TokenStore};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct NativeSources<'a> {
    library: &'a LibrarySession,
    playlist: PlaylistSnapshot,
}

impl PlaybackSources for NativeSources<'_> {
    fn library(&self) -> BrowseSnapshot {
        self.library.browse_snapshot(None)
    }
    fn playlists(&self) -> Result<Arc<PlaylistCache>, UserMessage> {
        Ok(self.playlist.clone().into_cache())
    }
    async fn authorized_playlist(&self, id: &str) -> Result<PlaylistSnapshot, UserMessage> {
        if id != "offline" {
            return Err("No access to playlist".into());
        }
        Ok(self.playlist.clone())
    }
}

pub async fn exercise(
    queue: QueueTracks,
    index: usize,
    track: SnapshotTrack,
    application: &Application,
    library: &LibrarySession,
    selection: LibraryQueue,
    row: usize,
) -> Result<(), UserMessage> {
    let session = Arc::new(SpotifySession::default());
    let tokens: Box<dyn TokenStore> = Box::new(InMemoryTokenStore::default());
    let tokens = Arc::new(CachedTokenStore::new(tokens));
    let catalog = Arc::default();
    let player = Arc::new(Playback::default());
    player.set_requested_backend(PlaybackBackend::Local);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let resolver = session.clone();
    let sink = tx.clone();
    let listener = tokio::spawn(player.listen(
        move || resolver.provider(),
        move |event| {
            let _ = sink.send(event);
        },
    ));

    let start = Instant::now();
    session
        .reconfigure("offline", tokens.clone(), Arc::clone(&catalog))
        .await;
    let first = session.provider()?;
    let revision = session.revision_for(&first)?;
    let attempt = session.begin_oauth("replacement".into())?;
    let commit = attempt.commit_replacement("replacement").await?;
    session.publish_replacement(&commit, "replacement", tokens.clone(), Arc::clone(&catalog))?;
    drop(commit);
    drop(attempt);
    let client = session.provider()?;
    if session.revision_for(&first).is_ok() || session.commit_revision(revision).await.is_ok() {
        return Err("Stale Spotify client or revision".into());
    }
    println!("configure + replace {:?}", start.elapsed());

    let rows = library.snapshot().tracks();
    let playlist = PlaylistSession::new(PlaylistCache {
        playlists: vec![CachedPlaylist {
            id: "offline".into(),
            name: "Offline".into(),
            snapshot_id: "one".into(),
            owned: true,
            owner: None,
            shadow: None,
            track_count: 10_000,
            tracks: rows
                .iter()
                .take(10_000)
                .map(|t| t.uri.clone())
                .collect::<Vec<_>>()
                .into(),
            track_metadata_version: 0,
            spotify_tracks: Default::default(),
        }],
    });
    let sources = NativeSources {
        library,
        playlist: playlist.snapshot().unwrap(),
    };
    let requests = PlaybackRequests {
        application,
        player: &player,
        session: &session,
        sources: &sources,
        catalog: &catalog,
    };
    let start = Instant::now();
    let outcome = player
        .play_for_intent(Some(client), queue, Some(index), player.begin_play_intent())
        .await?;
    player
        .publish_outcome(&outcome, &session, |effect| {
            let _ = tx.send(effect);
        })
        .await;
    if !matches!(rx.try_recv(),Ok(PlaybackEffect::PlayerState { state, .. }) if state.uri.is_none())
        || !matches!(rx.try_recv(), Ok(PlaybackEffect::ConnectionRefresh))
        || !matches!(rx.try_recv(), Ok(PlaybackEffect::AuthorizationRequired(_)))
    {
        return Err("Expected ordered playback authorization effects".into());
    }
    println!("play to auth prompt {:?}", start.elapsed());

    let start = Instant::now();
    assert!(player.take_retry(true, false).is_none());
    let Some(PendingRetry::Authorized(retry)) = player.take_retry(true, true) else {
        return Err("Lost authorization retry".into());
    };
    let elapsed = start.elapsed();
    assert_eq!(retry.target().uri, track.uri);
    assert_eq!(retry.target().id, track.id);
    assert!(player.take_retry(true, true).is_none());
    println!("connection check + claim {elapsed:?}");

    // Simulate a grant notification without provisioning real credentials.
    let start = Instant::now();
    requests
        .resume(Some(PendingRetry::Authorized(retry)), |_| {})
        .await?;
    let elapsed = start.elapsed();
    assert!(player.pending_prompt().is_some());
    player.begin_play_intent();
    assert!(player.take_retry(true, true).is_none());
    println!("retry to auth prompt {elapsed:?}");

    exercise_requests(&requests, selection, row, &track).await?;

    let start = Instant::now();
    session.reconfigure("", tokens, catalog).await;
    if session.provider().is_ok() {
        return Err("Provider still configured".into());
    }
    println!("remove provider {:?}", start.elapsed());
    // Exercise the asynchronous reducer after removing the provider.
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let missing = SnapshotTrack {
        uri: retune_audio::file_uri(&dir.path().join("absent.wav")),
        ..track.clone()
    };
    let start = Instant::now();
    player
        .play_for_intent(None, vec![missing], Some(0), player.begin_play_intent())
        .await?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(event) = rx.recv().await {
            if let PlaybackEffect::OperationError { message: error, .. } = event {
                return if matches!(error.reason, MessageCode::TrackUnavailable { .. }) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
        }
        Err("Listener ended early".into())
    })
    .await
    .map_err(|_| "No missing-file effect")??;
    println!("missing file effect {:?}", start.elapsed());
    listener.abort();
    let _ = listener.await;
    simulate_completion(track).await
}

async fn exercise_requests(
    requests: &PlaybackRequests<'_, NativeSources<'_>>,
    selection: LibraryQueue,
    row: usize,
    track: &SnapshotTrack,
) -> Result<(), UserMessage> {
    let sources = requests.sources;
    let rows = sources.library.snapshot().tracks();
    let player = requests.player;
    let session = requests.session;
    let positions: Vec<_> = (0..10_000).rev().collect();
    let storage = positions.as_ptr();
    let request = PlayRequest {
        queue: QueueRequest::Playlist(PlaylistQueue {
            id: "offline".into(),
            generation: sources.playlist.generation(),
            metadata: sources.library().metadata,
            positions: Some(positions),
        }),
        start: Some(42),
    };
    let start = Instant::now();
    assert_eq!(
        requests
            .start(request, Some(&rows[9957].uri), |_| panic!(
                "unexpected effect"
            ))
            .await?,
        PlayOutcome::Connect
    );
    let login = session
        .begin_login("replacement".into(), player)?
        .ok_or("Unexpected concurrent login")?;
    let pending = login.finish_login();
    let Some(PendingRetry::Connected(request, _)) = &pending else {
        return Err("Lost pending login".into());
    };
    let elapsed = start.elapsed();
    let QueueRequest::Playlist(order) = &request.queue else {
        return Err("Lost playlist".into());
    };
    assert_eq!(order.positions.as_ref().unwrap().as_ptr(), storage);
    assert_eq!(request.start, Some(42));
    println!("defer + reclaim 10k order {elapsed:?}");

    let start = Instant::now();
    requests.resume(pending, |_| {}).await?;
    let elapsed = start.elapsed();
    let Some(PendingRetry::Authorized(claim)) = player.take_retry(true, true) else {
        return Err("Missing playlist authorization".into());
    };
    assert_eq!(claim.target().uri, rows[9957].uri);
    assert_eq!(claim.playlist().unwrap().id, "offline");
    println!("cold 10k playlist to prompt {elapsed:?}");
    requests
        .resume(Some(PendingRetry::Authorized(claim)), |_| {})
        .await?;
    assert!(player.pending_prompt().is_some());

    let queues = [
        (
            "warm 10k playlist",
            QueueRequest::Playlist(PlaylistQueue {
                id: "offline".into(),
                generation: sources.playlist.generation(),
                metadata: sources.library().metadata,
                positions: Some((0..10_000).rev().collect()),
            }),
            42,
            rows[9957].id.0,
        ),
        (
            "filtered library",
            QueueRequest::Library(selection),
            row,
            track.id,
        ),
        (
            "one resource",
            QueueRequest::Resources(vec![PlaybackResource {
                id: 777,
                uri: track.uri.clone(),
            }]),
            0,
            777,
        ),
    ];
    for (label, queue, start, id) in queues {
        let timer = Instant::now();
        let mut prompt = false;
        requests
            .start(
                PlayRequest {
                    queue,
                    start: Some(start),
                },
                None,
                |effect| {
                    if matches!(effect, PlaybackEffect::AuthorizationRequired(_)) {
                        prompt = true;
                    }
                },
            )
            .await?;
        let elapsed = timer.elapsed();
        assert!(prompt);
        let Some(PendingRetry::Authorized(claim)) = player.take_retry(true, true) else {
            return Err("Missing request challenge".into());
        };
        assert_eq!(claim.target().id, id);
        player.discard_retry(claim);
        println!("{label} to prompt {elapsed:?}");
    }

    Ok(())
}

// No audio is played. Feed a known pair to the same ordered persistence worker
// the desktop uses, with a small in-memory library in place of its disk store.
async fn simulate_completion(track: SnapshotTrack) -> Result<(), UserMessage> {
    use retune_core::{model::NewTrack, Library};
    let mut library = Library::new();
    library.add(NewTrack {
        uri: track.uri.clone(),
        ..Default::default()
    });
    let (effects, worker) = PlaybackEffects::channel();
    let mut completed = None;
    let start = Instant::now();
    effects.submit(PlaybackDurableEffect::Listening(ListeningFact::Completed {
        generation: 1,
        track: track.clone(),
    }))?;
    effects.submit(PlaybackDurableEffect::RecordPlay(track.uri))?;
    let run = worker.run(|effect| {
        match effect {
            PlaybackDurableEffect::Listening(ListeningFact::Completed { track, .. }) => {
                completed = Some(track.uri)
            }
            PlaybackDurableEffect::RecordPlay(uri) if completed.as_ref() == Some(&uri) => {
                library.record_play(&uri, 42);
            }
            _ => {}
        }
        std::future::ready(())
    });
    let ((), drained) = tokio::join!(run, effects.shutdown());
    drained?;
    if library.tracks()[0].play_count != 1 {
        return Err("Playback effects lost or reordered".into());
    }
    println!("simulated completion + drain {:?}", start.elapsed());
    Ok(())
}
