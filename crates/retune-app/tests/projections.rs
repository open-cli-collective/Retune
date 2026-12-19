#[test]
#[ignore = "release projection timing"]
fn audit_projection_paths() {
    use retune_app::playlist_view::playlist_track_views;
    use retune_app::{
        browse::BrowseIndexes,
        library_view::{browse_view, SelectionDto},
    };
    use retune_app::{
        library::LibrarySession,
        playlists::{CachedTrack, PlaylistCache, PlaylistOrder},
    };
    use retune_core::model::{Library, NewTrack, SourceId};
    use std::sync::Arc;
    fn measure(name: &str, n: u32, mut run: impl FnMut() -> String) {
        use std::{
            hash::{DefaultHasher, Hash, Hasher},
            hint::black_box,
            time::Instant,
        };
        let mut hash = DefaultHasher::new();
        run().hash(&mut hash);
        let mut samples = (0..13)
            .map(|_| {
                let start = Instant::now();
                for _ in 0..n {
                    black_box(run());
                }
                start.elapsed() / n
            })
            .collect::<Vec<_>>();
        samples.sort();
        eprintln!("{name} {} ns {:x}", samples[6].as_nanos(), hash.finish());
    }
    let mut library = Library::new();
    library.add_all((0..50000).map(|i| NewTrack {
        uri: format!("spotify:track:{i:022}"),
        name: format!("Song {i}"),
        art: format!("Artist {}", i / 100),
        alb: format!("Album {}", i / 10),
        cat: format!("Genre {}", i / 1000),
        ..Default::default()
    }));
    let session = LibrarySession::new(library);
    let view = session.browse_snapshot(None);
    let indexes = BrowseIndexes::default();
    let full = |sel, known| {
        serde_json::to_string(&browse_view(
            view.library(),
            SourceId::Music,
            sel,
            None,
            1,
            known,
            Some(&indexes),
        ))
        .unwrap()
    };
    measure("full", 1, || full(SelectionDto::default(), None));
    measure("facet", 100, || {
        full(
            SelectionDto {
                cat: vec!["Genre 0".into()],
                ..Default::default()
            },
            Some(1),
        )
    });
    measure("album", 500, || {
        full(
            SelectionDto {
                alb: vec!["Album 1".into()],
                ..Default::default()
            },
            Some(1),
        )
    });
    let mut cache:PlaylistCache=serde_json::from_value(serde_json::json!({"playlists":[{"id":"p","name":"Mix","owned":true,"snapshot_id":"s","tracks":[]}]})).unwrap();
    let rows: Arc<[CachedTrack]> = view
        .library()
        .tracks()
        .iter()
        .take(10000)
        .map(|t| CachedTrack {
            uri: t.uri.clone(),
            name: t.name.clone(),
            art: t.art.clone(),
            alb: t.alb.clone(),
            duration: 180000,
            disc_no: None,
            track_no: None,
            release_date: None,
        })
        .collect();
    cache.playlists[0].tracks = PlaylistOrder::metadata(rows.clone());
    cache.playlists[0].spotify_tracks = rows;
    let empty = LibrarySession::new(Library::new()).browse_snapshot(None);
    for (name, snapshot, source) in [
        ("catalog", &view, Some(SourceId::Music)),
        ("fallback", &view, None),
        ("external", &empty, None),
    ] {
        measure(name, 3, || {
            serde_json::to_string(
                &playlist_track_views(&cache, snapshot, "p", source, |_| {}).unwrap(),
            )
            .unwrap()
        });
    }
}
