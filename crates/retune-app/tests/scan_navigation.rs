use retune_app::{
    browse::BrowseSession,
    library::LibrarySession,
    library_view::{LibraryNavigation, SelectionDto},
};
use retune_core::model::{Library, NewTrack, SourceId};
use std::sync::{Mutex, OnceLock};

#[test]
#[ignore = "release fallback navigation timing"]
fn audit_scan_navigation() {
    let mut library = Library::new();
    library.add_all((0..50000).map(|i| NewTrack {
        uri: i.to_string(),
        cat: format!("Genre {}", i / 1000),
        art: format!("Artist {}", i / 100),
        alb: format!("Album {}", i / 10),
        ..Default::default()
    }));
    let snapshot = LibrarySession::new(library).browse_snapshot(Some(0));
    let source = SourceId::Music;
    let mut state = BrowseSession::default();
    let rev = state.version_for(&snapshot, source);
    let slot: &OnceLock<_> = &state.indexes().navigation;
    assert!(slot.set(None).is_ok());
    let session = Mutex::new(state);
    let mut navigation = LibraryNavigation::new(
        source,
        SelectionDto {
            alb: vec!["Album 10".into()],
            ..Default::default()
        },
        None,
    );
    let mut samples = (0..25)
        .map(|_| {
            let start = std::time::Instant::now();
            let reply = navigation.project(&snapshot, &session, Some(rev), Some(0));
            assert!(reply.selection_reset.is_none());
            std::hint::black_box(reply);
            start.elapsed()
        })
        .collect::<Vec<_>>();
    samples.sort();
    eprintln!("fallback median {:?}", samples[12]);
}
