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
