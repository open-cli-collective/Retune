//! Offline native host. No desktop state, credentials or output device required.
use retune_app::lastfm::storage::ImportSessionStore;
use std::{env, fs, path::Path, time::Instant};

fn checkpoint(path: &Path) -> Result<(), String> {
    // Even loading can quarantine a bad checkpoint. Only ever touch a sandbox.
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let copy = dir.path().join("lastfm-import.json");
    fs::copy(path, &copy).map_err(|e| e.to_string())?;
    let store = ImportSessionStore::new(dir.path());
    let start = Instant::now();
    let session = store.load()?.ok_or("No valid standalone checkpoint")?;
    println!("load {:?}", start.elapsed());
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

fn player() -> Result<(), String> {
    use retune_app::{
        library::LibrarySession,
        library_view::{BrowseTracks, Projection},
        playback_resources::{LibraryOrder, LibraryQueue},
        track_selection::TrackSelection,
        Application, BrowseRequest, NavigationTarget,
    };
    use retune_core::model::{Library, NewTrack, SourceId, TrackId};
    let mut library = Library::new();
    library.add_all((0..50_000).rev().map(|i| NewTrack {
        uri: format!("file:///song-{i}"),
        art: format!("Artist {i:05}", i = i / 100),
        alb: "Album".into(),
        track_no: Some(i % 100 + 1),
        name: format!("Song {i}"),
        ..Default::default()
    }));
    let session = LibrarySession::new(library);
    let snapshot = session.browse_snapshot(Some(0));
    let start = Instant::now();
    let (app, initial) = Application::with_initial_music(session.browse_snapshot(None));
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
        order: LibraryOrder::Positions(visible),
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
    Ok(())
}

fn main() -> Result<(), String> {
    match env::args_os().nth(1) {
        Some(path) => checkpoint(Path::new(&path)),
        None => player(),
    }
}

#[test]
fn search_to_queue_without_ipc() {
    player().unwrap();
}
