use super::*;
use crate::{
    api::{AppEvent, PlayerStateEvent},
    services::player::Player,
};
use retune_core::model::{Library, NewTrack};
use std::time::Duration;

fn services(dir: &std::path::Path, library: Library) -> Arc<Services> {
    Arc::new(Services::for_test(
        dir,
        library,
        Default::default(),
        crate::lastfm::connection::Service::new_for_test(dir, true, false),
        crate::lastfm::importer::Service::new(dir),
    ))
}

/// Files that are not there still make a queue. Only playing them fails.
fn library(count: u64) -> Library {
    let mut library = Library::new();
    library.add_all((0..count).map(|i| NewTrack {
        uri: format!("file:///missing/{i}.mp3"),
        name: format!("Song {i}"),
        art: format!("Artist {}", i % 3),
        alb: format!("Album {}", i % 5),
        track_no: Some(1),
        duration: Duration::from_secs(60 + i),
        ..Default::default()
    }));
    library
}

fn uris(list: &TrackList) -> Vec<String> {
    let uri = |row| list.get(row).unwrap().uri.to_owned();
    (0..list.len()).map(uri).collect()
}

#[tokio::test]
async fn streamed_queue_matches_the_collected_rows() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let music = services.track_list(ListSource::Library).await.unwrap();
    services.play_list(&music, Some(13)).await.unwrap();
    let queue = Queue(services.track_list(ListSource::Queue).await.unwrap());
    let rows: Vec<_> = (0..queue.0.len()).filter_map(|i| queue.0.get(i)).collect();
    assert_eq!(rows.len(), 4000);
    eprintln!("collected bytes {}", std::mem::size_of_val(rows.as_slice()));
    let expected =
        serde_json::json!({"index":13, "revision":queue.0.queue_revision(), "tracks":rows});
    let text = serde_json::to_string(&queue).unwrap();
    let actual = serde_json::from_str::<serde_json::Value>(&text).unwrap();
    assert_eq!(actual["index"], expected["index"]);
    assert_eq!(actual["revision"], expected["revision"]);
    assert_eq!(actual["tracks"].as_array().unwrap().len(), rows.len());
    for i in 0..rows.len() {
        assert_eq!(actual["tracks"][i], expected["tracks"][i]);
    }
}

#[tokio::test]
async fn every_list_plays_the_row_it_shows() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(20));
    let ids: Vec<_> = services
        .library
        .read_snapshot()
        .tracks()
        .iter()
        .map(|track| track.id.0)
        .collect();
    let mix = serde_json::json!({
        "id": "mix", "name": "Mix", "owned": true, "snapshot_id": "one",
        "tracks": ["file:///missing/7.mp3", "spotify:track:far", "file:///missing/7.mp3"],
        "spotify_tracks": [
            { "uri": "spotify:track:far", "name": "Far", "art": "Away", "alb": "Out", "duration": 30_000 },
        ],
    });
    let (operation, _) = services.playlists.begin_mutation().await.unwrap();
    let cache = serde_json::from_value(serde_json::json!({ "playlists": [mix] })).unwrap();
    drop(services.playlists.commit(operation, cache).await.unwrap());

    let empty = services.track_list(ListSource::Queue).await.unwrap();
    assert!(empty.is_empty() && empty.get(0).is_none());

    let music = services.track_list(ListSource::Library).await.unwrap();
    assert_eq!(music.len(), 20);
    assert_eq!(music.duration_secs(), 20 * 60 + 190);
    assert_eq!(music.queue_revision(), None);
    let current = || async { services.playback.queue().await };
    for start in [0, 13] {
        services.play_list(&music, Some(start)).await.unwrap();
        let queue = current().await;
        let playing = queue.get(queue.index().unwrap()).unwrap();
        assert_eq!(playing.uri, music.get(start).unwrap().uri);
    }

    let queue = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(uris(&queue), uris(&music));
    assert_eq!(queue.duration_secs(), music.duration_secs());
    assert_eq!(queue.queue_revision(), Some(current().await.revision()));
    assert_eq!(queue.get(4), music.get(4));
    for list in [&queue, &music] {
        let sixth = music.get(6).unwrap().uri;
        assert_eq!(list.position(sixth), Some(6));
        assert_eq!(list.position("file:///missing/20.mp3"), None);
    }
    services.play_list(&queue, Some(4)).await.unwrap();
    assert_eq!(current().await.index(), Some(4));

    let mix = ListSource::Playlist("mix".into());
    let mix = services.track_list(mix).await.unwrap();
    assert_eq!(mix.duration_secs(), 2 * 67 + 30);
    let far = mix.get(1).unwrap();
    assert_eq!(
        (far.id, far.name, far.art, far.alb),
        (None, "Far", "Away", "Out")
    );
    assert_eq!(mix.get(2).unwrap().id, Some(ids[7]));
    services.play_list(&mix, Some(2)).await.unwrap();
    let playing = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(uris(&playing), uris(&mix));
    assert_eq!(playing.get(1).unwrap().id, None, "not in the library");
    assert_eq!(current().await.index(), Some(2), "not the first repeat");
    let stale = services.play_list(&queue, Some(0)).await;
    assert!(stale.is_err(), "that queue was replaced");

    services
        .play_tracks(&[TrackRef::Id(ids[9]), TrackRef::Id(ids[3])], None)
        .await
        .unwrap();
    let chosen = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(
        uris(&chosen),
        ["file:///missing/9.mp3", "file:///missing/3.mp3"]
    );
}

#[tokio::test]
async fn a_slow_search_does_not_replace_what_was_chosen_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(3));
    assert!(services.has_music());
    let file = |i: u64| TrackRef::Uri(format!("file:///missing/{i}.mp3"));
    for stops in [false, true] {
        let (found, album) = tokio::sync::oneshot::channel();
        let album = async { album.await.map_err(|error| error.to_string().into()) };
        let (slow, ()) = tokio::join!(services.play_tracks_from(album, None), async {
            services.play_tracks(&[file(1)], None).await.unwrap();
            if stops {
                services.stop().await.unwrap();
            }
            found.send(vec![file(2)]).unwrap();
        });
        slow.unwrap();
        let queue = services.track_list(ListSource::Queue).await.unwrap();
        assert_eq!(uris(&queue), ["file:///missing/1.mp3"]);
    }
}

#[test]
fn many_tracks_are_found_like_one() {
    let library = library(4);
    let track = &library.tracks()[2];
    let (id, uri) = (track.id.0, track.uri.clone());
    let far = "spotify:track:far".to_owned();
    let library = crate::library::LibrarySession::new(library).browse_snapshot(None);
    let found = |tracks| resources(&library, tracks).unwrap();
    found(vec![TrackRef::Uri(uri.clone())]);
    assert!(!library.has_uri_index());
    let rows = found(vec![
        TrackRef::Uri(far.clone()),
        TrackRef::Uri(uri.clone()),
        TrackRef::Id(id),
        TrackRef::Uri(far.clone()),
    ]);
    assert!(library.has_uri_index());
    let rows: Vec<_> = rows.into_iter().map(|row| (row.id, row.uri)).collect();
    let expected = [
        (OUTSIDE_LIBRARY, far.clone()),
        (id, uri.clone()),
        (id, uri.clone()),
        (OUTSIDE_LIBRARY + 3, far),
    ];
    assert_eq!(rows, expected);
    for one in [TrackRef::Uri(uri), TrackRef::Id(id)] {
        assert_eq!(found(vec![one])[0].id, id);
    }
    let unknown = vec![TrackRef::Id(id), TrackRef::Id(9_999)];
    assert!(resources(&library, unknown).is_err());
}

#[tokio::test]
async fn tracks_join_what_plays_in_the_order_given() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(6));
    let ids: Vec<_> = services
        .library
        .read_snapshot()
        .tracks()
        .iter()
        .map(|track| track.id.0)
        .collect();
    let queue = || async { uris(&services.track_list(ListSource::Queue).await.unwrap()) };
    let file = |i: u64| format!("file:///missing/{i}.mp3");

    services
        .play_tracks(&[TrackRef::Id(ids[0])], None)
        .await
        .unwrap();
    let more = [
        TrackRef::Uri(file(5)),
        TrackRef::Id(ids[0]),
        TrackRef::Id(ids[2]),
    ];
    services.add_to_queue(&more).await.unwrap();
    assert_eq!(queue().await, [file(0), file(5), file(0), file(2)]);
    let unknown = [TrackRef::Id(9_999)];
    assert!(services.add_to_queue(&unknown).await.is_err());

    // Disabled tracks only play when chosen.
    services.set_track_enabled(ids[3], false).await.unwrap();
    let album = [TrackRef::Id(ids[3]), TrackRef::Id(ids[4])];
    services.add_to_queue(&album).await.unwrap();
    services.add_to_queue(&album[..1]).await.unwrap();
    assert_eq!(queue().await[4..], [file(4), file(3)]);
}

#[tokio::test]
async fn played_and_rated_tracks_can_be_listed_and_played_apart() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4));
    let file = |i: u64| format!("file:///missing/{i}.mp3");
    services.library.record_play(&file(1), 7).unwrap();
    let id = services.library.read_snapshot().tracks()[2].id.0;
    services.click_track_star(id, 4).await.unwrap();

    let list = |played, rated| {
        let filter = TrackFilter {
            played,
            rated,
            ..Default::default()
        };
        let services = &services;
        async move {
            let page = services.tracks(filter.clone(), Sort::default()).await;
            let page = page.unwrap();
            let seconds: u64 = page.tracks.iter().map(|track| track.duration_secs).sum();
            assert_eq!(page.total_secs, seconds);
            let listed: Vec<_> = page.tracks.into_iter().map(|track| track.uri).collect();
            services
                .play_library(filter, Sort::default(), None)
                .await
                .unwrap();
            let queue = services.track_list(ListSource::Queue).await.unwrap();
            assert_eq!(uris(&queue), listed);
            listed
        }
    };
    assert_eq!(list(Some(true), None).await, [file(1)]);
    assert_eq!(list(Some(false), None).await.len(), 3);
    assert_eq!(list(None, Some(true)).await, [file(2)]);
    assert_eq!(list(Some(false), Some(false)).await.len(), 2);
}

#[tokio::test]
#[ignore = "release list timings"]
async fn list_timings_for_50_000_tracks() {
    let dir = tempfile::tempdir().unwrap();
    // After a removal, no ID matches its place.
    let mut library = library(50_001);
    library.remove_uris(&["file:///missing/0.mp3".into()]);
    let services = services(dir.path(), library);
    let timed = |name: &str, start: std::time::Instant| {
        println!("{name}: {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
    };
    for source in [ListSource::Library, ListSource::Queue] {
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let list = services.track_list(source.clone()).await.unwrap();
            timed(&format!("read {source:?}, {}", list.len()), start);
            let start = std::time::Instant::now();
            let last = list.position("file:///missing/49999.mp3");
            timed(&format!("find the last, {last:?}"), start);
            if source == ListSource::Library {
                let start = std::time::Instant::now();
                services.play_list(&list, Some(40_000)).await.unwrap();
                timed("play from it", start);
            }
        }
    }
    let list = services.track_list(ListSource::Queue).await.unwrap();
    let start = std::time::Instant::now();
    let known = (0..list.len()).filter(|&row| list.get(row).unwrap().id.is_some());
    assert_eq!(known.count(), 50_000);
    timed("get every row", start);
    let start = std::time::Instant::now();
    services.play_list(&list, Some(3)).await.unwrap();
    timed("jump in the queue", start);
}

#[tokio::test]
async fn only_the_current_track_is_toggled() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(2));
    let track = |uri: &str| TrackRef::Uri(uri.into());
    assert!(!services.toggle_if_current(&track("a")).await.unwrap());
    let mut player = PlayerStateEvent {
        uri: Some("a".into()),
        track_id: Some(1),
        ..Default::default()
    };
    // What another device plays is not the current track here.
    for external in [false, true] {
        player.external = external;
        Player::observe(&services.player, &AppEvent::Player(player.clone()));
        for current in [track("a"), TrackRef::Id(1)] {
            // There is nothing to pause, which only the current track finds out.
            let toggled = services.toggle_if_current(&current).await;
            assert_eq!(toggled != Ok(false), !external);
        }
        for other in [track("b"), TrackRef::Id(0)] {
            assert_eq!(services.toggle_if_current(&other).await, Ok(false));
        }
    }
}

async fn wire(
    services: &Arc<Services>,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    let request = crate::request::Request::read(method, params).unwrap();
    services.request(request, &|_| {}).await.unwrap()
}

#[tokio::test]
async fn native_library_and_request_hosts_agree_on_filter_order_and_playback() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(20));
    let source = services.track_list(ListSource::Library).await.unwrap();
    let Rows::Library(plan) = &source.rows else {
        panic!()
    };
    assert!(plan.uses_source_order());
    for desc in [false, true] {
        let sort = Sort {
            column: Some(SortColumn::Time),
            desc,
        };
        let filter = TrackFilter {
            query: Some("Song 1".into()),
            played: Some(false),
            ..Default::default()
        };
        let native = services.library_list(filter, sort).await.unwrap();
        let json = wire(
            &services,
            "listTracks",
            serde_json::json!({
                "filter": {"query":"Song 1", "played":false}, "sort":{"column":"time","desc":desc}
            }),
        )
        .await;
        let rows = json["tracks"].as_array().unwrap();
        assert_eq!(native.len(), 11);
        assert_eq!(native.len(), rows.len());
        assert_eq!(json["totalSecs"], native.duration_secs());
        for (i, row) in rows.iter().enumerate() {
            let shown = native.get(i).unwrap();
            assert_eq!(row["uri"], shown.uri);
            assert_eq!(
                source.get(native.source_row(i).unwrap()).unwrap().uri,
                shown.uri
            );
        }
        assert_eq!(native.source_row(native.len()), None);
        assert!(native.get(usize::MAX).is_none());
        services.play_list(&native, Some(3)).await.unwrap();
        let playing = services.track_list(ListSource::Queue).await.unwrap();
        assert_eq!(uris(&playing), uris(&native));
        assert_eq!(services.playback.queue().await.index(), Some(3));
    }
}

#[tokio::test]
async fn native_playlist_and_request_hosts_preserve_duplicate_and_external_positions() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(8));
    let (operation, _) = services.playlists.begin_mutation().await.unwrap();
    let cache = serde_json::from_value(serde_json::json!({ "playlists": [{
        "id":"mix", "name":"Mix", "owned":true, "snapshot_id":"one",
        "tracks":["file:///missing/7.mp3", "spotify:track:far","file:///missing/7.mp3"],
        "spotify_tracks":[{"uri":"spotify:track:far","name":"Far","art":"Away","alb":"Out","duration":30_000}]
    }] })).unwrap();
    drop(services.playlists.commit(operation, cache).await.unwrap());
    let sort = Sort {
        column: Some(SortColumn::Time),
        desc: false,
    };
    let native = services.playlist_list("mix".into(), sort).await.unwrap();
    let wire_rows = wire(
        &services,
        "listPlaylistTracks",
        serde_json::json!({"id":"mix","sort":{"column":"time"}}),
    )
    .await;
    let page = wire(
        &services,
        "openPlaylist",
        serde_json::json!({"id":"mix","sort":{"column":"time"}}),
    )
    .await;
    assert_eq!(page["generation"], native.playlist_generation().unwrap());
    assert_eq!(page["rows"], wire_rows);
    assert_eq!(wire_rows.as_array().unwrap().len(), 3);
    for (at, original) in [1, 0, 2].into_iter().enumerate() {
        assert_eq!(native.source_row(at), Some(original));
        assert_eq!(wire_rows[at]["position"], original);
        assert_eq!(wire_rows[at]["uri"], native.get(at).unwrap().uri);
    }
    assert_eq!(native.get(0).unwrap().id, None);
    assert!(native.library_track(0).is_none());
    let mut songs = services.playlist_songs("mix".into(), sort).await.unwrap();
    let mut browser = SongBrowser::default();
    browser.navigate(SongView::Playlist("mix".into()));
    let read = browser.begin_read().load(&services).await;
    browser
        .finish(read, Default::default(), None)
        .unwrap()
        .unwrap();
    browser.sort_by(Some(SortColumn::Name));
    let read = browser.begin_read().load(&services).await;
    let focus = browser
        .finish(read, Default::default(), Some(2))
        .unwrap()
        .unwrap();
    assert_eq!(
        focus.track,
        Some(2),
        "second copy stays selected after sorting"
    );
    browser.playback(focus.track).play(&services).await.unwrap();
    assert_eq!(services.playback.queue().await.index(), Some(2));
    let filtered = browser.filter(
        SongQuery {
            text: "Song",
            ..Default::default()
        },
        focus.track,
    );
    assert_eq!(filtered.track, Some(1));
    browser
        .playback(filtered.track)
        .play(&services)
        .await
        .unwrap();
    let subset = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(
        uris(&subset),
        ["file:///missing/7.mp3", "file:///missing/7.mp3"]
    );
    assert_eq!(services.playback.queue().await.index(), Some(1));
    assert_eq!(songs.get(0).unwrap().name, "Far");
    assert!(matches!(
        songs.get(0).unwrap().reference(),
        TrackRef::Uri(_)
    ));
    let pinned = native.library_track(1).unwrap();
    services.click_track_star(pinned.id, 4).await.unwrap();
    assert_eq!(songs.refresh(&services), Some(true));
    for i in [1, 2] {
        assert_eq!(songs.get(i).unwrap().stars, 4);
    }
    assert_eq!(songs.get(0).unwrap().stars, 0);
    assert_eq!(native.library_track(2).unwrap(), pinned);
    assert_ne!(services.track(pinned.id).unwrap().rating, pinned.rating);
    assert_eq!(native.source_row(3), None);
    services.play_list(&native, Some(2)).await.unwrap();
    let playing = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(uris(&playing), uris(&native));
    assert_eq!(services.playback.queue().await.index(), Some(2));
}

#[tokio::test]
async fn complete_library_lists_reuse_source_rows_after_a_removal() {
    let dir = tempfile::tempdir().unwrap();
    let mut catalog = library(50_001);
    catalog.remove_uris(&["file:///missing/0.mp3".into()]);
    let services = services(dir.path(), catalog);
    let first = services.track_list(ListSource::Library).await.unwrap();
    let second = services.track_list(ListSource::Library).await.unwrap();
    let (Rows::Library(a), Rows::Library(b)) = (&first.rows, &second.rows) else {
        panic!()
    };
    assert_eq!(first.len(), 50_000);
    assert!(a.uses_source_order() && b.uses_source_order());
    assert!(a.shares_source(b));
    assert_eq!(
        first.get(49_999).unwrap().uri,
        second.get(49_999).unwrap().uri
    );
}

#[tokio::test]
async fn live_cursors_coalesce_activity_and_reopen_when_order_or_catalog_changes() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let mut watch = services.library_changes();
    let list = services.track_list(ListSource::Library).await.unwrap();
    let mut first = list.cursor().unwrap();
    let mut second = list.cursor().unwrap();
    let mut sorted = services
        .library_list(
            TrackFilter::default(),
            Sort {
                column: Some(SortColumn::Plays),
                desc: true,
            },
        )
        .await
        .unwrap()
        .cursor()
        .unwrap();
    let mut filtered = services
        .library_list(
            TrackFilter {
                played: Some(true),
                ..Default::default()
            },
            Sort::default(),
        )
        .await
        .unwrap()
        .cursor()
        .unwrap();
    let track = list.get(173).unwrap();
    let id = track.id.unwrap();
    services.library.record_play(track.uri, 7).unwrap();
    assert!(watch.changed().await.is_some());
    assert_eq!(
        services.track_updates(&mut first).unwrap()[&id].play_count,
        1
    );
    services.library.record_play(track.uri, 8).unwrap();
    services.click_track_star(id, 4).await.unwrap();
    for cursor in [&mut first, &mut second] {
        let delta = services.track_updates(cursor).unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[&id].play_count, 2);
        assert_eq!(delta[&id].rating.unwrap().stars, 4);
        assert!(services.track_updates(cursor).unwrap().is_empty());
    }
    assert!(services.track_updates(&mut sorted).is_none());
    assert!(services.track_updates(&mut filtered).is_none());
    services.set_track_enabled(id, false).await.unwrap();
    assert!(!services.track_updates(&mut first).unwrap()[&id].enabled);
    services
        .library
        .mutate(|library| Ok(library.remove_uris(&[track.uri.to_string()])))
        .unwrap();
    assert!(services.track_updates(&mut first).is_none());
}

#[tokio::test]
async fn native_songs_borrow_the_snapshot_and_only_refresh_stable_orders() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let mut songs = services
        .library_songs(Default::default(), Sort::default())
        .await
        .unwrap();
    let mut sorted = services
        .library_songs(
            Default::default(),
            Sort {
                column: Some(SortColumn::Plays),
                desc: true,
            },
        )
        .await
        .unwrap();
    let mut filtered = services
        .library_songs(
            TrackFilter {
                played: Some(false),
                ..Default::default()
            },
            Sort::default(),
        )
        .await
        .unwrap();
    assert_eq!(songs.len(), 4000);
    let song = songs.get(3999).unwrap();
    let id = song.id.unwrap();
    let uri = song.uri.to_owned();
    let catalog = services.library.read_snapshot();
    let original = catalog.get(retune_core::model::TrackId(id)).unwrap();
    assert!(std::ptr::eq(song.name, original.name.as_str()));
    assert!(std::ptr::eq(song.uri, original.uri.as_str()));
    assert_eq!(songs.refresh(&services), Some(false));
    services.library.record_play(&uri, 7).unwrap();
    assert_eq!(songs.get(3999).unwrap().plays, 0);
    assert_eq!(songs.refresh(&services), Some(true));
    assert_eq!(songs.get(3999).unwrap().plays, 1);
    assert_eq!(songs.get(3999).unwrap().last_played, Some(7));
    assert_eq!(filtered.refresh(&services), None);
    assert_eq!(sorted.refresh(&services), None);
    services
        .library
        .mutate(|l| Ok(l.remove_uris(&[uri])))
        .unwrap();
    assert_eq!(songs.refresh(&services), None);
    assert_eq!(songs.get(3999).unwrap().id, Some(id));
}

#[tokio::test]
async fn song_groups_keep_list_order_and_repair_vanished_choices() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let songs = services
        .library_songs(Default::default(), Sort::default())
        .await
        .unwrap();
    let mut selected = SongSelection {
        artist: Some("Artist 1".into()),
        album: Some("Album 3".into()),
        ..Default::default()
    };
    let page = songs.groups(&mut selected, "", true, true);
    assert_eq!(page.artists.iter().map(|(_, n)| n).sum::<usize>(), 4000);
    assert_eq!(page.albums.len(), 5);
    assert!(page.rows.windows(2).all(|pair| pair[0] < pair[1]));
    let expected: Vec<_> = (0..songs.len())
        .filter(|&i| {
            let t = songs.get(i).unwrap();
            t.artist == "Artist 1" && t.album == "Album 3"
        })
        .collect();
    assert_eq!(page.rows, expected);
    let one = songs.groups(&mut selected, " sOnG 3999 ", false, true);
    assert_eq!(one.rows.len(), 1);
    assert_eq!(one.secs, 4059);
    assert!(selected.album.is_none() && selected.artist.is_none());
    assert!(songs
        .groups(&mut selected, "uncategorized", true, true)
        .rows
        .is_empty());
}

#[tokio::test]
async fn song_navigation_rejects_superseded_reads_and_owns_focus() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let mut browser = SongBrowser::default();
    let late = browser.begin_read().load(&services).await;
    browser.navigate(SongView::Never);
    let fresh = browser.begin_read().load(&services).await;
    assert!(browser
        .finish(late, Default::default(), None)
        .unwrap()
        .is_none());
    let focus = browser
        .finish(fresh, Default::default(), None)
        .unwrap()
        .unwrap();
    assert_eq!(focus, SongFocus::default());
    assert_eq!(browser.groups().artist_tracks, 4000);
    // NewTrack's default genre is the empty string, distinct from the placeholder.
    assert_eq!(browser.groups().genres, [""]);
    assert_eq!(browser.groups().named_genres, 1);
    browser.select(SongFacet::Artist, Some(1));
    let focus = browser.filter(Default::default(), None);
    assert_eq!(focus.artist, Some(1));
    assert_eq!(browser.song(0).unwrap().artist, "Artist 1");
    browser.visible_facets(true, false, true);
    let focus = browser.filter(Default::default(), None);
    assert_eq!(focus.artist, None);
    assert_eq!(browser.groups().rows.len(), 4000);
    for expected in [60, 4059] {
        browser.sort_by(Some(SortColumn::Time));
        let reply = browser.begin_read().load(&services).await;
        let focus = browser
            .finish(reply, Default::default(), Some(0))
            .unwrap()
            .unwrap();
        assert_eq!(browser.song(3999).unwrap().secs, expected);
        assert!(focus.track.is_some());
    }
    browser.navigate(SongView::Played);
    assert!(browser.song(0).is_none());
    let reply = browser.begin_read().load(&services).await;
    browser
        .finish(reply, Default::default(), None)
        .unwrap()
        .unwrap();
    assert_eq!(browser.groups().rows.len(), 0);
}

#[tokio::test]
async fn full_source_sorts_and_activity_filters_match_serialized_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = library(4001);
    lib.remove_uris(&["file:///missing/7.mp3".into()]);
    let services = services(dir.path(), lib);
    services
        .library
        .record_play("file:///missing/100.mp3", 7)
        .unwrap();
    let base = services.track_list(ListSource::Library).await.unwrap();
    services
        .click_track_star(base.get(12).unwrap().id.unwrap(), 4)
        .await
        .unwrap();
    for (column, played, rated) in [
        (Some(SortColumn::Name), None, None),
        (Some(SortColumn::Time), Some(false), None),
        (Some(SortColumn::Rating), None, Some(true)),
        (None, Some(true), None),
        (Some(SortColumn::Album), None, None),
    ] {
        let filter = TrackFilter {
            played,
            rated,
            ..Default::default()
        };
        let sort = Sort { column, desc: true };
        let page = services.tracks(filter.clone(), sort).await.unwrap();
        let list = services.library_list(filter, sort).await.unwrap();
        assert_eq!(list.len(), page.tracks.len());
        for (i, t) in page.tracks.iter().enumerate() {
            assert_eq!(list.get(i).unwrap().uri, t.uri);
            assert_eq!(
                base.get(list.source_row(i).unwrap()).unwrap().id,
                Some(t.id)
            );
        }
    }
}

#[test]
fn playlist_navigation_borrows_ids_and_preserves_the_view_on_denial() {
    let mut playlists: Vec<_> = (0..4000)
        .map(|i| crate::api::PlaylistListView {
            id: i.to_string(),
            name: "Same name".into(),
            owned: false,
            owner: None,
            contains: false,
            track_count: 1,
            items_available: i != 0,
            shadow: None,
        })
        .collect();
    let mut browser = SongBrowser::default();
    assert!(browser.choose_playlist(&playlists[3999]));
    assert!(!browser.choose_playlist(&playlists[0]));
    assert_eq!(browser.playlist_position(&playlists), Some(3999));
    playlists.swap(1, 3999);
    assert_eq!(browser.playlist_position(&playlists), Some(1));
    playlists.remove(1);
    assert_eq!(browser.playlist_position(&playlists), None);
}

#[tokio::test]
async fn song_playback_pins_the_clicked_order_before_the_next_filter() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(4000));
    let mut browser = SongBrowser::default();
    let read = browser.begin_read().load(&services).await;
    browser
        .finish(read, Default::default(), None)
        .unwrap()
        .unwrap();
    assert_eq!(browser.groups().rows.len(), 4000);
    let first = browser.song(3999).unwrap().id.unwrap();
    let all = browser.playback(Some(3999));
    browser.sort_by(Some(SortColumn::Time));
    let read = browser.begin_read().load(&services).await;
    browser
        .finish(
            read,
            SongQuery {
                text: "Song 32",
                ..Default::default()
            },
            None,
        )
        .unwrap()
        .unwrap();
    let selected = browser.playback(Some(1));
    let visible: Vec<_> = (0..browser.groups().rows.len())
        .map(|i| browser.song(i).unwrap().uri.to_owned())
        .collect();
    assert_eq!(visible.len(), 111);
    assert!(browser.song(0).unwrap().secs > browser.song(1).unwrap().secs);
    browser.navigate(SongView::Never);
    all.play(&services).await.unwrap();
    let queue = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(queue.len(), 4000);
    assert_eq!(queue.get(3999).unwrap().id, Some(first));
    assert_eq!(services.playback.queue().await.index(), Some(3999));
    selected.play(&services).await.unwrap();
    let queue = services.track_list(ListSource::Queue).await.unwrap();
    assert_eq!(uris(&queue), visible);
    assert_eq!(services.playback.queue().await.index(), Some(1));
}

#[tokio::test]
async fn spotify_search_wire_and_native_hosts_agree_without_a_connection() {
    let dir = tempfile::tempdir().unwrap();
    let services = services(dir.path(), library(0));
    let native = services.search_spotify(" ", 0).await.unwrap();
    let json = wire(&services, "searchSpotify", serde_json::json!({"query":" "})).await;
    assert_eq!(json, serde_json::to_value(native).unwrap());
    for key in ["albums", "tracks", "artists"] {
        assert_eq!(
            json[key],
            serde_json::json!({"items":[], "nextOffset":null, "total":0})
        );
    }
}
