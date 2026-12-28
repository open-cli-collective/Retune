//! Offline native host. No desktop state, credentials or output device required.
mod playback;
use crate::lastfm::storage::ImportSessionStore;
use crate::message::UserMessage;
use std::{env, fs, path::Path, time::Instant};

fn sandbox() -> std::io::Result<(tempfile::TempDir, fs::File)> {
    let mut builder = tempfile::Builder::new();
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        builder.permissions(fs::Permissions::from_mode(0o700));
        options.mode(0o600);
    }
    let dir = builder.prefix("retune-").tempdir()?;
    let file = options.open(dir.path().join("lastfm-import.json"))?;
    Ok((dir, file))
}

#[cfg(unix)]
#[test]
fn checkpoint_is_private_before_copying() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, file) = sandbox().unwrap();
    assert_eq!(
        fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

fn checkpoint(path: &Path, query: Option<String>) -> Result<(), UserMessage> {
    // Even loading can repair or set aside a bad checkpoint. Only ever touch a sandbox.
    let (dir, mut output) = sandbox().map_err(|e| e.to_string())?;
    let copy = dir.path().join("lastfm-import.json");
    use std::io;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected a regular file".into());
    }
    io::copy(&mut file, &mut output).map_err(|e| e.to_string())?;
    drop(output);
    let store = ImportSessionStore::new(dir.path());
    let start = Instant::now();
    let session = store.load()?.ok_or("No valid standalone checkpoint")?;
    println!("load {:?}", start.elapsed());
    if let Some(query) = query {
        // Simulate the original owner only inside the disposable offline copy.
        let mut session = session;
        session.resume_history(&session.lastfm_username.clone())?;
        if !crate::lastfm::review::review_phase_allowed(session.phase) {
            return Err("Expected a completed download for review".into());
        }
        use crate::lastfm::review::{QueueRequest, QueueRowHints, QueueSort, ReviewSession};
        let start = Instant::now();
        let page = QueueRowHints::default().all(&session, &[])?;
        let mut review = ReviewSession::default();
        let sort = QueueSort::Plays;
        let window = review.open(&session, page.items, sort, "", false, None);
        println!("review open {:?}", start.elapsed());
        let start = Instant::now();
        let result = review
            .read(
                &session,
                QueueRequest::Filter {
                    selected: None,
                    sort,
                    archived: false,
                    revision: window.revision,
                    query,
                    states: None,
                },
            )
            .map_err(|error| error.message)?;
        println!(
            "filter {:?}, hits {:?}",
            start.elapsed(),
            result.matches.map(|ids| ids.len())
        );
        return Ok(());
    }
    for _ in 0..5 {
        let start = Instant::now();
        store.save(&session)?;
        println!("save {:?}", start.elapsed());
    }
    println!(
        "bytes {}",
        fs::metadata(copy).map_err(|e| e.to_string())?.len()
    );
    Ok(())
}

/// Everything startup reads. Credentials stay behind.
const APP_DATA: [&str; 9] = [
    "library.json",
    "library-state-0.json",
    "library-state-1.json",
    "settings.json",
    "playlists.json",
    "spotify-library.json",
    "cooldowns.json",
    "spotify-sync-journal.json",
    "restore-journal.json",
];

/// Opens a real library the way the desktop does and browses it. Startup can
/// finish interrupted writes, so it only ever sees a private copy.
fn app_data(source: &Path, query: Option<String>) -> Result<(), UserMessage> {
    use crate::{
        library_view::{BrowseTracks, Projection},
        startup,
        store::{FsOverlayStore, LibraryState},
        Application, BrowseRequest, NavigationTarget,
    };
    if !source.join("library.json").is_file() {
        return Err("Expected a Retune app-data directory".into());
    }
    let (dir, _) = sandbox().map_err(|e| e.to_string())?;
    // Recovery compares accepted import mappings when a restore was interrupted.
    for name in APP_DATA.into_iter().chain(["lastfm-mappings.json"]) {
        match fs::copy(source.join(name), dir.path().join(name)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not copy {name}: {error}").into()),
        }
    }
    let start = Instant::now();
    let files = startup::load(dir.path(), Default::default()).map_err(|e| e.to_string())?;
    println!("startup {:?}", start.elapsed());
    if files.recovery_notice.is_some() {
        return Err("The library copy was unreadable".into());
    }
    println!(
        "tracks {}, saved albums {}, playlists {}",
        files.library.tracks().len(),
        files.spotify_library.saved_albums.len(),
        files.playlists.playlists.len()
    );
    let library = LibraryState::from_checkpoint(
        files.library,
        FsOverlayStore::new(dir.path()),
        Default::default(),
        files.fingerprints,
    );
    let start = Instant::now();
    let (app, initial) =
        Application::with_initial_music(library.browse_snapshot(None), Default::default());
    let music = initial.project();
    let BrowseTracks::Tracks(rows) = &music.view.tracks else {
        return Err("Expected full catalog".into());
    };
    println!("browse {:?}, rows {}", start.elapsed(), rows.len());
    if let Some(query) = query {
        let start = Instant::now();
        let snapshot = library.browse_snapshot(Some(music.stats_revision));
        let reply = app
            .navigate(
                &snapshot,
                BrowseRequest {
                    source: retune_core::model::SourceId::Music,
                    query: Some(query),
                    known_revision: music.view.queue_revision,
                    known_stats: Some(music.stats_revision),
                    sort: Default::default(),
                },
                NavigationTarget::Explicit(Default::default()),
                None,
                None,
            )
            .map_err(|_| "Navigation failed")?;
        let Projection::Matches(matches) = reply.view else {
            return Err("Expected cached search".into());
        };
        let source = music.view.source_order().ok_or("No source order")?;
        let hits = source.matching_rows(&matches).ok_or("Stale query")?;
        println!("search {:?}, hits {}", start.elapsed(), hits.len());
    }
    Ok(())
}

fn player() -> Result<(), UserMessage> {
    use crate::{
        library::LibrarySession,
        library_view::{BrowseTracks, Projection},
        playback_resources::{LibraryOrder, LibraryQueue},
        track_selection::TrackSelection,
        Application, BrowseRequest, NavigationTarget,
    };
    use retune_core::model::{Library, NewTrack, SourceId, TrackId};
    let mut library = Library::new();
    library.add_all((0..50_000).rev().map(|i| NewTrack {
        uri: format!("spotify:track:song{i}"),
        art: format!("Artist {i:05}", i = i / 100),
        alb: "Album".into(),
        track_no: Some(i % 100 + 1),
        name: format!("Song {i}"),
        ..Default::default()
    }));
    let session = LibrarySession::new(library);
    let snapshot = session.browse_snapshot(Some(0));
    let start = Instant::now();
    let (app, initial) =
        Application::with_initial_music(session.browse_snapshot(None), Default::default());
    let catalog = initial.project();
    let revision = catalog.view.queue_revision.ok_or("No queue revision")?;
    let BrowseTracks::Tracks(rows) = &catalog.view.tracks else {
        return Err("Expected full catalog".into());
    };
    let source = catalog.view.source_order().ok_or("No source order")?;
    println!("catalog + source positions {:?}", start.elapsed());
    let start = Instant::now();
    let result = app
        .navigate(
            &snapshot,
            BrowseRequest {
                source: SourceId::Music,
                query: Some("Artist 00234".into()),
                known_revision: Some(revision),
                known_stats: Some(catalog.stats_revision),
                sort: Default::default(),
            },
            NavigationTarget::Explicit(Default::default()),
            None,
            None,
        )
        .map_err(|_| "Navigation failed")?;
    let Projection::Matches(matches) = result.view else {
        return Err("Expected cached search".into());
    };
    let visible = source.matching_rows(&matches).ok_or("Stale query")?;
    let order: Vec<_> = visible
        .iter()
        .map(|&i| TrackId(rows.get(i).unwrap().id))
        .collect();
    if order.len() != 100 {
        return Err("Unexpected search results".into());
    }
    let mut stale = matches;
    stale.revision += 1;
    if source.matching_rows(&stale).is_some() {
        return Err("Accepted stale hits".into());
    }
    let mut selected = TrackSelection::default();
    selected.select(&order, order[7], false, false);
    let clicked = selected.anchor.ok_or("Selection lost")?;
    let row = order
        .iter()
        .position(|&id| id == clicked)
        .ok_or("Track missing")?;
    println!("search + selection {:?}", start.elapsed());
    let start = Instant::now();
    let queue = LibraryQueue {
        revision,
        order: LibraryOrder::Positions(visible.clone()),
    };
    let (tracks, index) =
        app.pin_library_queue(session.browse_snapshot(None), queue, Some(row))?()?;
    let storage = tracks
        .library_positions()
        .ok_or("Expected indexed playback")?;
    if snapshot.library().tracks()[storage[index]].track_no != Some(8)
        || storage.len() != order.len()
        || snapshot.library().tracks()[storage[index]].id != clicked
    {
        return Err("Queue lost the selected track".into());
    }
    println!("queue {:?}", start.elapsed());
    let selected = crate::playback::SnapshotTrack::from_library(
        clicked.0,
        &snapshot.library().tracks()[storage[index]],
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(playback::exercise(
            tracks,
            index,
            selected,
            &app,
            &session,
            LibraryQueue {
                revision,
                order: LibraryOrder::Positions(visible),
            },
            row,
        ))
}

/// `RETUNE_PERF_DATA` is an app-data directory or a standalone importer
/// checkpoint. Only a private copy is opened.
#[test]
#[ignore = "release timings on real data"]
fn real_data() {
    let path = env::var_os("RETUNE_PERF_DATA").expect("a folder or checkpoint");
    let (path, query) = (Path::new(&path), env::var("RETUNE_PERF_QUERY").ok());
    if path.is_dir() {
        app_data(path, query).unwrap();
    } else {
        checkpoint(path, query).unwrap();
    }
}

#[test]
fn search_to_queue_without_ipc() {
    player().unwrap();
}
