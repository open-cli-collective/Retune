//! A native host exercises navigation and playback without IPC or an async runtime.
use retune_app::{
    library::LibrarySession,
    library_view::{Projection, SelectionDto},
    playback_resources::{LibraryOrder, LibraryQueue},
    playlists::{PlaylistSession, RowPlan},
    track_selection::TrackSelection,
    Application, BrowseRequest, HistoryMiss, NavigationTarget,
};
use retune_core::model::{Library, NewTrack, SourceId};

fn request() -> BrowseRequest {
    BrowseRequest {
        source: SourceId::Music,
        query: None,
        known_revision: None,
        known_stats: None,
    }
}

fn catalog() -> LibrarySession {
    let mut library = Library::new();
    for art in ["Alice", "Bob"] {
        library.add(NewTrack {
            uri: format!("file:///{art}"),
            art: art.into(),
            ..Default::default()
        });
    }
    LibrarySession::new(library)
}

#[test]
fn inspection_preserves_history_and_navigation_repairs_track_selection() {
    let app = Application::default();
    let snapshot = catalog().browse_snapshot(None);
    let ids = snapshot
        .library()
        .tracks()
        .iter()
        .map(|t| t.id)
        .collect::<Vec<_>>();
    let filters = SelectionDto {
        art: vec!["Bob".into()],
        ..Default::default()
    };
    let selection = TrackSelection {
        ids: ids.clone(),
        anchor: Some(ids[0]),
    };
    let first = app
        .navigate(
            &snapshot,
            request(),
            NavigationTarget::Explicit(filters),
            Some(selection),
            None,
        )
        .unwrap();
    assert_eq!(first.track_selection.unwrap().ids, vec![ids[1]]);
    let token = first.history_revision.unwrap();
    app.inspect(&snapshot, request(), SelectionDto::default());
    let restore = || {
        app.navigate(
            &snapshot,
            request(),
            NavigationTarget::Saved(token),
            None,
            None,
        )
    };
    assert_eq!(restore().unwrap().history_revision, Some(token));
    app.navigate(
        &snapshot,
        request(),
        NavigationTarget::Explicit(SelectionDto::default()),
        None,
        None,
    )
    .unwrap();
    assert!(matches!(restore(), Err(HistoryMiss)));
}

#[test]
fn queue_keeps_clicked_order_after_navigation_changes_the_live_source() {
    let session = catalog();
    let (app, initial) = Application::with_initial_music(session.browse_snapshot(None));
    let revision = initial.project().view.queue_revision.unwrap();
    let display = app.set_display_order(revision, None, vec![1, 0]).unwrap();
    let queue = || LibraryQueue {
        revision,
        order: LibraryOrder::Display(display),
    };
    let prepare = || app.pin_library_queue(session.browse_snapshot(None), queue(), Some(0));
    let job = prepare().unwrap();
    let playlist = PlaylistSession::new(Default::default()).snapshot().unwrap();
    let view = session.browse_snapshot(None);
    let plan = || {
        app.plan_playlist("mix", &playlist, &view, None, Some((revision, view.stats)))
            .1
    };
    assert_eq!(plan(), RowPlan::Project(Some(SourceId::Music)));
    let other = BrowseRequest {
        source: SourceId::Podcasts,
        ..request()
    };
    assert!(matches!(
        app.inspect(&view, other, SelectionDto::default()).view,
        Projection::Browse(_)
    ));
    assert_eq!(plan(), RowPlan::Project(None));
    assert!(prepare().is_err());
    let (tracks, start) = job().unwrap();
    assert_eq!(tracks.library_positions().unwrap(), &[1, 0]);
    assert_eq!(start, 0);
}

#[test]
#[ignore = "release comparison of direct and facade navigation"]
fn measure_navigation() {
    use retune_app::library_view::{LibraryNavigation, NavigationHistory};
    use std::{hint::black_box, sync::Mutex, time::Instant};
    let mut library = Library::new();
    library.add_all((0..50_000).map(|i| NewTrack {
        uri: format!("file:///{i}"),
        art: format!("Artist {}", i / 100),
        alb: format!("Album {}", i / 10),
        name: format!("Song {i}"),
        ..Default::default()
    }));
    let view = LibrarySession::new(library).browse_snapshot(Some(0));
    let app = Application::default();
    let session = Mutex::default();
    let history = Mutex::new(NavigationHistory::default());
    let run = |facade| {
        let filters = SelectionDto {
            art: vec!["Artist 101".into()],
            ..Default::default()
        };
        if facade {
            app.navigate(
                &view,
                BrowseRequest {
                    known_revision: Some(1),
                    known_stats: Some(0),
                    ..request()
                },
                NavigationTarget::Explicit(filters),
                None,
                None,
            )
            .unwrap()
        } else {
            let mut nav = LibraryNavigation::new(SourceId::Music, filters, None);
            let mut result = nav.project(&view, &session, Some(1), Some(0));
            result.history_revision = history.lock().unwrap().remember(&nav);
            result
        }
    };
    assert_eq!(
        serde_json::to_value(run(false)).unwrap(),
        serde_json::to_value(run(true)).unwrap()
    );
    let mut times = [vec![], vec![]];
    for i in 0..21 {
        for variant in [i % 2, 1 - i % 2] {
            let start = Instant::now();
            for _ in 0..500 {
                black_box(run(variant == 1));
            }
            times[variant].push(start.elapsed() / 500);
        }
    }
    for (label, mut samples) in ["direct", "facade"].into_iter().zip(times) {
        samples.sort();
        eprintln!("{label} {:?}", samples[10]);
    }
}
