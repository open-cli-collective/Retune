use crate::library::LibrarySession;
use retune_core::model::{Library, NewTrack};

#[test]
#[ignore = "release preload timings"]
fn audit_transport_playlist_lookup() {
    use std::{hint::black_box, time::Instant};
    let mut library = Library::new();
    library.add_all((0..50_000).map(|i| NewTrack {
        uri: format!("spotify:track:{i:05}"),
        ..Default::default()
    }));
    let session = LibrarySession::new(library);
    let view = session.browse_snapshot(None);
    for warm in [false, true] {
        if warm {
            assert_eq!(view.position_at_uri("spotify:track:49999"), Some(49999));
        }
        for uri in [
            "spotify:track:00000",
            "spotify:track:49999",
            "spotify:track:50000",
        ] {
            let lookup = || view.library().get_by_uri(black_box(uri));
            assert_eq!(lookup().is_some(), uri != "spotify:track:50000");
            let mut times = (0..25)
                .map(|_| {
                    let start = Instant::now();
                    for _ in 0..100 {
                        black_box(lookup());
                    }
                    start.elapsed() / 100
                })
                .collect::<Vec<_>>();
            times.sort();
            eprintln!(
                "warm={warm} {uri} median={:?} p95={:?}",
                times[12], times[23]
            );
        }
    }
}
