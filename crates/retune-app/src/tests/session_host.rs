//! Exercise the public session API without a desktop runtime.
use crate::{
    library::{LibrarySession, RowChange},
    message::UserMessage,
    playback_resources::{resolve_playlist, PlaylistQueue, PlaylistResolution},
    playlists::{PlaylistCache, PlaylistSession, PlaylistSnapshot},
};
use retune_core::model::{Library, NewTrack};
use std::sync::{Arc, Mutex};

fn library(order: [&str; 2]) -> Library {
    let mut library = Library::new();
    for uri in order {
        library.add(NewTrack {
            uri: uri.into(),
            ..Default::default()
        });
    }
    library
}

#[test]
fn repeated_starts_follow_current_overlays_and_pinned_catalogs() {
    let a = "spotify:track:a";
    let b = "spotify:track:b";
    let mut session = LibrarySession::new(library([a, b]));
    let cache: PlaylistCache = serde_json::from_value(serde_json::json!({
        "playlists":[
            {"id":"one","name":"Mix","snapshot_id":"s","owned":true,"tracks":[a,b,a]},
            {"id":"two","name":"Mix","snapshot_id":"s","owned":true,"tracks":[b,a,b]}
        ]
    }))
    .unwrap();
    let mut playlists = PlaylistSession::new(cache.clone());
    let first = playlists.snapshot().unwrap();
    let mut request = PlaylistQueue {
        id: "one".into(),
        generation: first.generation(),
        metadata: 0,
        positions: None,
    };
    let catalog = Mutex::default();
    let plan = |session: &LibrarySession, snapshot: &PlaylistSnapshot, request: &PlaylistQueue| {
        let view = session.browse_snapshot(None);
        let PlaylistResolution::Indexed(queue, _) =
            resolve_playlist(request, snapshot, &view, None, &catalog)?
        else {
            panic!("expected a library queue")
        };
        Ok::<_, UserMessage>(queue.library_positions().unwrap().to_vec())
    };
    assert_eq!(plan(&session, &first, &request).unwrap(), [0, 1, 0]);
    request.positions = Some(vec![1, 1, 0]);
    assert!(plan(&session, &first, &request).is_err());
    request.positions = Some(vec![1, 0, 2]);
    assert_eq!(plan(&session, &first, &request).unwrap(), [1, 0, 0]);
    let mut next = session.snapshot().as_ref().clone();
    let id = next.tracks()[0].id;
    next.set_track_enabled(id, false).unwrap();
    session.publish_change(next, RowChange::Overlay(Arc::from([0])));
    assert_eq!(plan(&session, &first, &request).unwrap(), [1]);
    request.id = "two".into();
    assert_eq!(plan(&session, &first, &request).unwrap(), [1, 1]);
    let mut swapped = cache;
    swapped.playlists[1].tracks = vec![a.into(), a.into(), b.into()].into();
    // A different host can have exactly the same revision numbers.
    let other = PlaylistSession::new(swapped.clone()).snapshot().unwrap();
    assert_eq!(plan(&session, &other, &request).unwrap(), [1]);
    playlists.publish(swapped);
    let latest = playlists.snapshot().unwrap();
    assert!(plan(&session, &latest, &request).is_err());
    assert_eq!(plan(&session, &first, &request).unwrap(), [1, 1]);
    session.replace(library([b, a]));
    assert!(plan(&session, &first, &request).is_err());
    request.metadata = session.browse_snapshot(None).metadata;
    assert_eq!(plan(&session, &first, &request).unwrap(), [1, 0, 0]);
}
