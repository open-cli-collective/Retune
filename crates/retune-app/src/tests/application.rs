//! A native host exercises navigation and playback without IPC or an async runtime.
use crate::{
    application::HistoryMiss,
    library::{LibrarySession, RowChange},
    library_view::{Projection, SelectionDto},
    playback_resources::{LibraryOrder, LibraryQueue},
    playlists::{PlaylistSession, RowPlan},
    track_order::{SortColumn, TrackSort},
    track_selection::TrackSelection,
    Application, BrowseRequest, NavigationTarget,
};
use retune_core::model::{Library, NewTrack, SourceId};

fn request() -> BrowseRequest {
    BrowseRequest {
        source: SourceId::Music,
        query: None,
        known_revision: None,
        known_stats: None,
        sort: Default::default(),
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
    let sort = TrackSort {
        column: Some(SortColumn::Artist),
        desc: true,
        ignore_leading_the: false,
    };
    let (app, initial) = Application::with_initial_music(session.browse_snapshot(None), sort);
    let first = initial.project();
    let revision = first.view.queue_revision.unwrap();
    let display = first.display.unwrap().revision;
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
fn a_filtered_and_sorted_lookup_queues_exactly_its_rows() {
    let mut library = Library::new();
    for (art, name) in [("Alice", "B"), ("Bob", "A"), ("Alice", "C"), ("Alice", "A")] {
        library.add(NewTrack {
            uri: format!("file:///{art}{name}"),
            art: art.into(),
            name: name.into(),
            ..Default::default()
        });
    }
    let session = LibrarySession::new(library);
    let app = Application::default();
    let queued = |sort, art: &[&str], query: Option<&str>| {
        let view = session.browse_snapshot(None);
        let request = BrowseRequest {
            sort,
            query: query.map(Into::into),
            ..request()
        };
        let filters = SelectionDto {
            art: art.iter().map(|art| art.to_string()).collect(),
            ..Default::default()
        };
        let queue = app
            .library_plan(&view, request, filters, None)
            .unwrap()
            .into_queue();
        let everything = matches!(queue.order, LibraryOrder::Source);
        let (tracks, _) = app.pin_library_queue(view, queue, None).unwrap()().unwrap();
        (tracks.library_positions().unwrap().to_vec(), everything)
    };
    let by_name = |desc| TrackSort {
        column: Some(SortColumn::Name),
        desc,
        ignore_leading_the: false,
    };
    let plain = TrackSort::default();
    // The whole library in its own order needs no list of rows.
    assert_eq!(queued(plain, &[], Some(" ")), (vec![0, 2, 3, 1], true));
    assert_eq!(queued(plain, &["Alice"], None), (vec![0, 2, 3], false));
    assert_eq!(queued(plain, &[], Some("bob")), (vec![1], false));
    let sorted = |desc, art: &[&str], query| queued(by_name(desc), art, query).0;
    assert_eq!(sorted(false, &["Alice"], None), [3, 0, 2]);
    assert_eq!(sorted(true, &["Alice"], None), [2, 0, 3]);
    assert_eq!(sorted(true, &[], Some("bob")), [1]);
}

#[test]
fn complete_rows_bring_their_complete_order() {
    let mut session = catalog();
    let app = Application::default();
    let sort = TrackSort {
        column: Some(SortColumn::Artist),
        desc: true,
        ignore_leading_the: false,
    };
    let shown = |session: &LibrarySession, known: Option<(u64, u64, u64)>| {
        let request = BrowseRequest {
            sort,
            known_revision: known.map(|known| known.0),
            known_stats: known.map(|known| known.1),
            ..request()
        };
        let view = session.browse_snapshot(request.known_stats);
        let target = NavigationTarget::Explicit(SelectionDto::default());
        let known_order = known.map(|known| known.2);
        let reply = app
            .navigate(&view, request, target, None, known_order)
            .unwrap();
        let revision = match &reply.view {
            Projection::Browse(view) => Some(view.revision),
            _ => None,
        };
        (revision, reply.display.unwrap())
    };
    let (revision, first) = shown(&session, None);
    assert_eq!(first.positions.as_deref(), Some(&[1, 0][..]));
    let known = Some((revision.unwrap(), 0, first.revision));
    let (rows, same) = shown(&session, known);
    assert!(rows.is_none() && same.positions.is_none());
    // Enough plays to forget what changed since that reply.
    for _ in 0..200 {
        let library = session.browse_snapshot(None).library().clone();
        session.publish_change(library, RowChange::Play(Some(0)));
    }
    let (rows, again) = shown(&session, known);
    assert_eq!(rows, revision);
    assert_eq!(again.positions, first.positions);
}

#[test]
#[ignore = "release comparison of direct and facade navigation"]
fn measure_navigation() {
    use crate::library_view::{LibraryNavigation, NavigationHistory};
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

#[test]
fn subscribing_after_the_last_reader_leaves_starts_at_the_current_revision() {
    let mut session = catalog();
    drop(session.subscribe());
    session.replace(Library::new());
    session.replace(Library::new());
    assert_eq!(session.subscribe().current().metadata, 2);
}

#[tokio::test]
async fn subscribers_can_lag_without_pinning_old_catalogs_or_losing_overlay_updates() {
    use crate::library::{LibraryRevision, RowChange};
    use std::sync::Arc;

    let mut session = catalog();
    let mut first = session.subscribe();
    let mut second = session.subscribe();
    let before = first.current();
    let app = Application::default();
    let snapshot = session.browse_snapshot(None);
    let Projection::Browse(view) = app
        .inspect(&snapshot, request(), SelectionDto::default())
        .view
    else {
        panic!("expected full rows")
    };
    let revision = view.revision;
    drop(snapshot);
    let old = Arc::downgrade(session.snapshot());
    for index in 0..2 {
        let mut next = session.snapshot().as_ref().clone();
        let id = next.tracks()[index].id;
        next.set_track_enabled(id, false).unwrap();
        session.publish_change(next, RowChange::Overlay(Arc::from([index])));
        assert_eq!(first.changed().await.unwrap().stats, index as u64 + 1);
    }
    assert!(old.upgrade().is_none());
    let latest = second.changed().await.unwrap();
    assert_eq!(
        latest,
        LibraryRevision {
            metadata: before.metadata,
            stats: before.stats + 2
        }
    );
    let snapshot = session.browse_snapshot(Some(before.stats));
    let delta = app.inspect(
        &snapshot,
        BrowseRequest {
            known_revision: Some(revision),
            known_stats: Some(before.stats),
            ..request()
        },
        SelectionDto::default(),
    );
    let updates = delta.overlay.unwrap().tracks;
    assert_eq!(updates.len(), 2);
    assert!(updates.iter().all(|(_, enabled, _)| !enabled));
    session.replace(Library::new());
    assert_eq!(
        second.changed().await,
        Some(LibraryRevision {
            metadata: latest.metadata + 1,
            stats: 0
        })
    );
    drop(session);
    assert_eq!(second.changed().await, None);
}

/// From a request to the JSON the window reads. The window's own share is to
/// parse it and to look up the rows.
#[test]
#[ignore = "release measurement of sorting a large library"]
fn measure_sorting() {
    use crate::library::RowChange;
    use retune_core::model::Rating;
    use std::time::Instant;
    let mut library = Library::new();
    library.add_all((0..50_000_u32).map(|i| {
        let shuffled = i.wrapping_mul(2_654_435_761) >> 8;
        NewTrack {
            uri: format!("file:///{i}"),
            name: format!("Song {shuffled}"),
            art: format!("The Artist {}", i / 20 % 2_500 * 7_919 % 2_500),
            alb: format!("Album {}", i / 10),
            track_no: Some(i % 10 + 1),
            ..Default::default()
        }
    }));
    let sort = |column, desc| TrackSort {
        column: Some(column),
        desc,
        ignore_leading_the: true,
    };
    let mut samples: Vec<(&str, Vec<f64>, usize, usize)> = vec![];
    for round in 0..12 {
        let mut session = LibrarySession::new(library.clone());
        let (app, initial) =
            Application::with_initial_music(session.browse_snapshot(None), TrackSort::default());
        let revision = initial.project().view.queue_revision;
        let mut known: (Option<u64>, Option<u64>) = (Some(0), None);
        let mut ask = |label, session: &LibrarySession, sort, query: Option<&str>| {
            let request = BrowseRequest {
                sort,
                query: query.map(Into::into),
                known_revision: revision,
                known_stats: known.0,
                ..request()
            };
            let target = NavigationTarget::Explicit(SelectionDto::default());
            let start = Instant::now();
            let view = session.browse_snapshot(known.0);
            let reply = app.navigate(&view, request, target, None, known.1);
            let reply = serde_json::to_vec(&reply.unwrap()).unwrap();
            let spent = start.elapsed().as_secs_f64() * 1e3;
            let answer: serde_json::Value = serde_json::from_slice(&reply).unwrap();
            let hits = answer["matchingIds"].as_array().map_or(0, Vec::len);
            known.0 = answer["statsRevision"].as_u64();
            known.1 = answer["display"]["revision"].as_u64().or(known.1);
            // The first round only warms the process.
            if round == 0 {
                samples.push((label, vec![], reply.len(), hits));
            } else if let Some(entry) = samples.iter_mut().find(|entry| entry.0 == label) {
                entry.1.push(spent);
            }
        };
        let name = sort(SortColumn::Name, false);
        ask("title, nothing prepared", &session, name, None);
        initial.prepare_sorting();
        ask(
            "title, reversed",
            &session,
            sort(SortColumn::Name, true),
            None,
        );
        ask(
            "artist, prepared",
            &session,
            sort(SortColumn::Artist, false),
            None,
        );
        ask(
            "plays, prepared",
            &session,
            sort(SortColumn::Plays, true),
            None,
        );
        ask("title, prepared", &session, name, None);
        ask("same order again", &session, name, None);
        ask("search in title order", &session, name, Some("song 1"));
        ask("back from the search", &session, name, None);
        let mut edited = (*session.browse_snapshot(None).library()).clone();
        let id = edited.tracks()[25_000].id;
        edited.set_track_rating(id, Rating::new(5)).unwrap();
        session.publish_change(edited, RowChange::Overlay([25_000].into()));
        ask("rate in title order", &session, name, None);
        ask(
            "rating order",
            &session,
            sort(SortColumn::Rating, true),
            None,
        );
        let mut edited = (*session.browse_snapshot(None).library()).clone();
        let id = edited.tracks()[30_000].id;
        edited.set_track_rating(id, Rating::new(4)).unwrap();
        session.publish_change(edited, RowChange::Overlay([30_000].into()));
        ask(
            "rate in rating order",
            &session,
            sort(SortColumn::Rating, true),
            None,
        );
    }
    for (label, mut times, bytes, hits) in samples {
        times.sort_by(f64::total_cmp);
        eprintln!(
            "{label}: {:.2} ms, {bytes} bytes, {hits} hits",
            times[times.len() / 2]
        );
    }
}
