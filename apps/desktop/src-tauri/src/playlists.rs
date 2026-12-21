pub(crate) use retune_app::playlist_remote::*;
pub(crate) use retune_app::playlists::{
    CachedPlaylist, CachedTrack, PlaylistCache, PlaylistOrder, TRACK_METADATA_VERSION,
};

#[cfg(test)]
mod tests {
    use retune_core::model::Library;
    use retune_spotify::{client::SpotifyClient, tokens::Tokens, Error};
    use std::sync::Arc;

    use crate::store::FsPlaylistStore;
    use retune_core::model::NewTrack;
    use retune_spotify::{
        client::{fake_client, FakeTransport, Method, Response},
        tokens::InMemoryTokenStore,
    };

    use super::*;

    fn cached() -> PlaylistCache {
        PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "playlist".into(),
                name: "Old name".into(),
                snapshot_id: "same".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["spotify:track:1".into(), "spotify:track:2".into()].into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        }
    }

    fn shadowed() -> PlaylistCache {
        let mut cache = cached();
        cache.playlists[0].owned = false;
        cache.playlists[0].shadow = Some(crate::shadow_playlists::Shadow {
            account: "user".into(),
            refreshed_at: 10,
            attempted_at: 10,
            error: None,
        });
        cache
    }

    #[test]
    fn shadow_failure_keeps_tracks_and_survives_disk_round_trip() {
        let mut cache = shadowed();
        let before = cache.playlists[0].clone();
        assert!(crate::shadow_playlists::apply_refresh(
            &mut cache.playlists[0],
            Err("offline".into()),
            30
        )
        .is_err());
        assert_eq!(cache.playlists[0].tracks, before.tracks);
        assert_eq!(cache.playlists[0].snapshot_id, before.snapshot_id);
        assert_eq!(cache.playlists[0].shadow.as_ref().unwrap().refreshed_at, 10);
        assert_eq!(
            cache.playlists[0].shadow.as_ref().unwrap().error.as_deref(),
            Some("offline")
        );
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();
        assert_eq!(store.load().unwrap(), cache);
        let mut legacy = serde_json::to_value(cached()).unwrap();
        legacy["playlists"][0]
            .as_object_mut()
            .unwrap()
            .remove("shadow");
        assert!(serde_json::from_value::<PlaylistCache>(legacy)
            .unwrap()
            .playlists[0]
            .shadow
            .is_none());
    }

    #[tokio::test]
    async fn web_sync_preserves_shadows_only_for_the_same_account() {
        for (user, summaries, expected) in [
            ("user", serde_json::json!([]), true),
            ("other", serde_json::json!([]), false),
            (
                "user",
                serde_json::json!([{
                    "id": "playlist", "name": "Web summary", "snapshot_id": "web",
                    "owner": {"id": "spotify"}, "tracks": {"total": 999}
                }]),
                true,
            ),
        ] {
            let client = fake_client(
                [
                    Response::json(200, serde_json::json!({"id": user})),
                    Response::json(200, serde_json::json!({"items": summaries, "next": null})),
                ],
                &retune_spotify::auth::SCOPES,
            );
            let current = shadowed();
            let synced = sync(&client, &current).await.unwrap();
            if expected {
                assert_eq!(synced, current);
            } else {
                assert!(synced.playlists.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn shadow_content_is_read_only() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = shadowed();
        assert!(matches!(
            add(
                &client,
                &mut cache,
                &Library::new(),
                "playlist",
                vec!["spotify:track:new".into()]
            )
            .await,
            Err(PlaylistAddError::ReadOnly)
        ));
        assert!(reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .is_err());
        assert!(remove(&client, &mut cache, "playlist", &[0]).await.is_err());
        assert!(client.transport().requests().is_empty());
    }

    fn ordered() -> PlaylistCache {
        let mut cache = cached();
        for id in ["second", "third"] {
            let mut playlist = cache.playlists[0].clone();
            playlist.id = id.into();
            playlist.name = id.into();
            cache.playlists.push(playlist);
        }
        cache
    }

    #[test]
    fn legacy_track_cache_deserializes_for_refresh() {
        let playlist: CachedPlaylist = serde_json::from_value(serde_json::json!({
            "id": "playlist",
            "name": "Playlist",
            "snapshot_id": "snapshot",
            "owned": true,
            "tracks": ["spotify:track:one"],
            "non_library_tracks": [{
                "uri": "spotify:track:one",
                "name": "Song",
                "art": "Artist",
                "alb": "Album",
                "duration": 180000
            }]
        }))
        .unwrap();

        assert_eq!(playlist.track_metadata_version, 0);
        assert_eq!(playlist.spotify_tracks[0].track_no, None);
    }

    #[test]
    fn playlist_reorder_validates_atomically_and_persists() {
        let mut cache = ordered();
        let before = serde_json::to_vec(&cache).unwrap();
        assert!(reorder_playlists(&mut cache, &["playlist".into(), "second".into()]).is_err());
        assert_eq!(serde_json::to_vec(&cache).unwrap(), before);
        assert!(reorder_playlists(
            &mut cache,
            &["playlist".into(), "second".into(), "second".into()]
        )
        .is_err());
        assert_eq!(serde_json::to_vec(&cache).unwrap(), before);

        reorder_playlists(
            &mut cache,
            &["third".into(), "playlist".into(), "second".into()],
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();
        assert_eq!(
            store
                .load()
                .unwrap()
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["third", "playlist", "second"]
        );
    }

    fn local_track(uri: &str, name: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: "Genre".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            name: name.into(),
            duration: std::time::Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    fn local_uri_guard_accepts_spotify_and_names_local_tracks() {
        assert_eq!(
            reject_local_uris(&["spotify:track:one".into()], |_| None),
            Ok(())
        );
        assert_eq!(
            reject_local_uris(&["file:///tmp/Fallback%20name.mp3".into()], |_| {
                Some("Library name".into())
            }),
            Err(
                "1 local file track can't be added to Spotify: Library name. Local files stay local."
                    .into()
            )
        );
    }

    #[test]
    fn local_uri_guard_bounds_reported_names() {
        let root = std::env::temp_dir();
        let uris = (1..=5)
            .map(|index| crate::localfiles::file_uri(&root.join(format!("Track {index}.mp3"))))
            .collect::<Vec<_>>();

        assert_eq!(
            reject_local_uris(&uris, |_| None),
            Err("5 local file tracks can't be added to Spotify: Track 1.mp3, Track 2.mp3, Track 3.mp3 + 2 more. Local files stay local.".into())
        );
    }

    #[test]
    fn forbidden_with_missing_scopes_is_typed_reconnect_regardless_of_body() {
        let tokens = Tokens {
            access: String::new(),
            refresh: String::new(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: None,
        };
        for body in ["Insufficient client scope", "different response wording"] {
            assert!(matches!(
                classify_error(
                    Error::Http {
                        endpoint: "/playlists/id/tracks".into(),
                        status: 403,
                        body: body.into(),
                    },
                    Some(&tokens),
                ),
                PlaylistFailure::ReconnectRequired
            ));
        }
    }

    #[test]
    fn spotify_failure_containing_reconnect_copy_remains_spotify_failure() {
        let error = Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 500,
            body: RECONNECT_HINT.into(),
        };

        assert!(matches!(
            classify_error(error, None),
            PlaylistFailure::Spotify(Error::Http { status: 500, body, .. })
                if body == RECONNECT_HINT
        ));
    }

    #[tokio::test]
    async fn add_rejects_mixed_local_uris_before_transport_or_playlist_validation() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut library = Library::new();
        library.add(local_track("file:///tmp/local.mp3", "Local song"));

        let error = add(
            &client,
            &mut PlaylistCache::default(),
            &library,
            "missing",
            vec!["spotify:track:one".into(), "file:///tmp/local.mp3".into()],
        )
        .await
        .unwrap_err();

        assert!(
            matches!(error, PlaylistAddError::Local(message) if message.contains("Local song"))
        );
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn playlist_ipc_limits_accept_large_ordered_add_and_reject_one_over_without_effects() {
        let responses = (0..MAX_PLAYLIST_VECTOR_ITEMS / 100)
            .map(|index| {
                Response::json(201, serde_json::json!({"snapshot_id": format!("s{index}")}))
            })
            .chain([Response::json(
                200,
                serde_json::json!({"items": [], "next": null, "total": 0}),
            )]);
        let client = fake_client(responses, &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        cache.playlists[0].track_count = 0;
        cache.playlists[0].tracks = Default::default();
        let uris = (0..MAX_PLAYLIST_VECTOR_ITEMS)
            .map(|index| format!("spotify:track:{index}"))
            .collect::<Vec<_>>();

        add(
            &client,
            &mut cache,
            &Library::new(),
            "playlist",
            uris.clone(),
        )
        .await
        .unwrap();

        let requests = client.transport().requests();
        assert_eq!(requests.len(), MAX_PLAYLIST_VECTOR_ITEMS / 100 + 1);
        let sent = requests[..MAX_PLAYLIST_VECTOR_ITEMS / 100]
            .iter()
            .flat_map(|request| {
                serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()["uris"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|uri| uri.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(sent, uris);

        let rejected_client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut rejected_cache = cached();
        let before = rejected_cache.clone();
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        store.save(&rejected_cache).unwrap();
        let error = add(
            &rejected_client,
            &mut rejected_cache,
            &Library::new(),
            "playlist",
            vec!["spotify:track:x".into(); MAX_PLAYLIST_VECTOR_ITEMS + 1],
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            PlaylistAddError::Spotify(Error::InvalidRequest(_))
        ));
        assert!(rejected_client.transport().requests().is_empty());
        assert_eq!(rejected_cache, before);
        assert_eq!(store.load().unwrap(), before);
    }

    #[tokio::test]
    async fn oversized_playlist_name_is_rejected_before_provider_or_cache_changes() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        let before = cache.clone();
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        store.save(&cache).unwrap();

        assert!(create(
            &client,
            &mut cache,
            &"n".repeat(MAX_PLAYLIST_NAME_BYTES + 1)
        )
        .await
        .is_err());

        assert!(client.transport().requests().is_empty());
        assert_eq!(cache, before);
        assert_eq!(store.load().unwrap(), before);
    }

    #[tokio::test]
    async fn oversized_reorder_and_remove_vectors_are_rejected_without_effects() {
        let mut reordered = ordered();
        let before_reorder = reordered.clone();
        assert!(reorder_playlists(
            &mut reordered,
            &vec!["playlist".into(); MAX_PLAYLIST_VECTOR_ITEMS + 1]
        )
        .is_err());
        assert_eq!(reordered, before_reorder);

        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut removed = cached();
        let before_remove = removed.clone();
        assert!(remove(
            &client,
            &mut removed,
            "playlist",
            &vec![0; MAX_PLAYLIST_VECTOR_ITEMS + 1]
        )
        .await
        .is_err());
        assert!(client.transport().requests().is_empty());
        assert_eq!(removed, before_remove);
    }

    #[tokio::test]
    async fn create_inserts_empty_owned_playlist_and_persists() {
        let client = fake_client(
            [Response::json(
                201,
                serde_json::json!({
                    "id": "new", "name": "Road Trip", "snapshot_id": "snapshot"
                }),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = PlaylistCache::default();

        create(&client, &mut cache, "Road Trip").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();

        assert_eq!(store.load().unwrap(), cache);
        assert!(cache.playlists[0].tracks.is_empty());
        assert!(cache.playlists[0].owned);
    }

    #[tokio::test]
    async fn legacy_playlist_cache_refreshes_spotify_metadata_for_all_tracks() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Collaborative", "snapshot_id": "same", "collaborative": true,
                            "owner": {"id": "other", "display_name": "Other"},
                            "items": {"total": 2}
                        }],
                        "next": null
                    }),
                ),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [
                            {"is_local": false, "item": {
                                "uri": "spotify:track:1", "name": "Library track",
                                "artists": [],
                                "album": {"id": "one", "uri": "spotify:album:one", "name": "Library Album", "release_date": "1999", "images": []},
                                "duration_ms": 1000, "disc_number": 2, "track_number": 7
                            }},
                            {"is_local": false, "item": {
                                "uri": "spotify:track:2", "name": "Followed track",
                                "artists": [{"id": "artist", "name": "Artist"}],
                                "album": {"id": "album", "uri": "spotify:album:album", "name": "Album", "release_date": "2024-03-01", "images": []},
                                "duration_ms": 2345, "disc_number": 1, "track_number": 3
                            }}
                        ],
                        "next": null, "total": 2
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;
        current.playlists[0].track_metadata_version = 0;

        let synced = sync(&client, &current).await.unwrap();

        let playlist = &synced.playlists[0];
        let snapshot = playlist.clone();
        assert!(Arc::ptr_eq(
            &playlist.spotify_tracks,
            &snapshot.spotify_tracks
        ));
        assert_eq!(playlist.track_count, 2);
        assert!(!playlist.owned);
        assert_eq!(
            playlist.tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:1", "spotify:track:2"]
        );
        assert_eq!(
            &*playlist.spotify_tracks,
            &[
                CachedTrack {
                    uri: "spotify:track:1".into(),
                    name: "Library track".into(),
                    art: String::new(),
                    alb: "Library Album".into(),
                    duration: 1000,
                    disc_no: Some(2),
                    track_no: Some(7),
                    release_date: Some("1999".into()),
                },
                CachedTrack {
                    uri: "spotify:track:2".into(),
                    name: "Followed track".into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 2345,
                    disc_no: Some(1),
                    track_no: Some(3),
                    release_date: Some("2024-03-01".into()),
                }
            ]
        );
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            url::Url::parse(&requests[2].url).unwrap().path(),
            "/v1/playlists/playlist/items"
        );
    }

    #[tokio::test]
    async fn unchanged_followed_playlist_snapshot_skips_track_fetch() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "New name", "snapshot_id": "same",
                            "owner": {"id": "other", "display_name": "Owner Name"},
                            "tracks": {"total": 2}
                        }],
                        "next": null
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;

        let synced = sync(&client, &current).await.unwrap();

        assert_eq!(synced.playlists[0].name, "New name");
        assert_eq!(synced.playlists[0].owner.as_deref(), Some("Owner Name"));
        assert!(!synced.playlists[0].owned);
        assert_eq!(synced.playlists[0].tracks.len(), 2);
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].url.ends_with("/me"));
        assert!(requests[1].url.contains("/me/playlists?"));
    }

    #[tokio::test]
    async fn unchanged_empty_followed_playlist_snapshot_skips_track_fetch() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Empty", "snapshot_id": "same",
                            "owner": {"id": "other"}, "tracks": {"total": 0}
                        }],
                        "next": null
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;
        current.playlists[0].track_count = 0;
        current.playlists[0].tracks = Default::default();

        let synced = sync(&client, &current).await.unwrap();

        assert!(synced.playlists[0].tracks.is_empty());
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].url.ends_with("/me"));
        assert!(requests[1].url.contains("/me/playlists?"));
    }

    #[tokio::test]
    async fn followed_playlist_with_empty_cache_does_not_request_forbidden_items() {
        let summary = || {
            Response::json(
                200,
                serde_json::json!({
                    "items": [{
                        "id": "playlist", "name": "Followed", "snapshot_id": "same",
                        "owner": {"id": "other", "display_name": "Other"},
                        "tracks": {"total": 3}
                    }],
                    "next": null
                }),
            )
        };
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                summary(),
                Response::json(200, serde_json::json!({"id": "user"})),
                summary(),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let current = PlaylistCache::default();

        let skipped = sync(&client, &current).await.unwrap();
        assert_eq!(skipped.playlists[0].track_count, 3);
        let synced_again = sync(&client, &skipped).await.unwrap();
        assert!(synced_again.playlists[0].tracks.is_empty());
        assert_eq!(
            client
                .transport()
                .requests()
                .iter()
                .filter(|request| {
                    url::Url::parse(&request.url)
                        .is_ok_and(|url| url.path() == "/v1/playlists/playlist/items")
                })
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn sync_keeps_cached_order_drops_missing_and_appends_new_in_spotify_order() {
        let mut current = ordered();
        current.playlists.swap(0, 1);
        let summaries = |items: serde_json::Value| {
            Response::json(
                200,
                serde_json::json!({
                    "items": items, "next": null
                }),
            )
        };
        let summary = |id: &str| {
            serde_json::json!({
                "id": id, "name": id, "snapshot_id": "same",
                "owner": {"id": "user"}, "tracks": {"total": 2}
            })
        };
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                summaries(serde_json::json!([
                    summary("playlist"),
                    summary("newa"),
                    summary("second"),
                    summary("newb")
                ])),
                Response::json(
                    200,
                    serde_json::json!({"items": [], "next": null, "total": 0}),
                ),
                Response::json(
                    200,
                    serde_json::json!({"items": [], "next": null, "total": 0}),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );

        let synced = sync(&client, &current).await.unwrap();

        assert_eq!(
            synced
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["second", "playlist", "newa", "newb"]
        );
    }

    #[tokio::test]
    async fn skipped_playlist_summary_retains_unmatched_cached_playlists() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Current name", "snapshot_id": "same",
                            "owner": {"id": "user"}, "tracks": {"total": 2}
                        }, null],
                        "next": null,
                        "total": 2
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );

        let synced = sync(&client, &ordered()).await.unwrap();

        assert_eq!(
            synced
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["playlist", "second", "third"]
        );
        assert_eq!(synced.playlists[0].name, "Current name");
    }

    #[tokio::test]
    async fn unfollow_removes_only_after_success() {
        for owned in [true, false] {
            let mut cache = cached();
            cache.playlists[0].owned = owned;
            let client = fake_client(
                [Response::json(200, serde_json::Value::Null)],
                &retune_spotify::auth::SCOPES,
            );
            unfollow(&client, &mut cache, "playlist").await.unwrap();
            assert!(cache.playlists.is_empty());
            let request = &client.transport().requests()[0];
            assert_eq!(request.method, Method::Delete);
            assert_eq!(
                url::Url::parse(&request.url).unwrap().path(),
                "/v1/me/library"
            );
        }

        for status in [403, 500] {
            let mut cache = cached();
            let before = serde_json::to_vec(&cache).unwrap();
            let responses = std::iter::repeat_n(
                Response::json(status, serde_json::json!({"error": {"message": "no"}})),
                3,
            );
            let client = fake_client(responses, &retune_spotify::auth::SCOPES);
            assert!(unfollow(&client, &mut cache, "playlist").await.is_err());
            assert_eq!(serde_json::to_vec(&cache).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn signed_out_unfollow_does_not_touch_transport_or_cache() {
        let mut cache = cached();
        let client = SpotifyClient::new(
            "client",
            FakeTransport::default(),
            InMemoryTokenStore::new(None),
        );

        assert!(matches!(
            unfollow(&client, &mut cache, "playlist").await,
            Err(Error::MissingToken)
        ));
        assert_eq!(cache, cached());
        assert!(client.transport().requests().is_empty());
    }

    fn stale_refresh_responses() -> [Response; 4] {
        [
            Response::json(
                409,
                serde_json::json!({"error": {"message": "Snapshot mismatch"}}),
            ),
            Response::json(200, serde_json::json!({"id": "user"})),
            Response::json(
                200,
                serde_json::json!({
                    "items": [{
                        "id": "playlist", "name": "Fresh", "snapshot_id": "fresh",
                        "owner": {"id": "user"}, "tracks": {"total": 1}
                    }],
                    "next": null
                }),
            ),
            Response::json(
                200,
                serde_json::json!({
                    "items": [{"is_local": false, "track": {
                        "uri": "spotify:track:fresh", "name": "Fresh",
                        "artists": [], "album": null, "duration_ms": 1000
                    }}],
                    "next": null, "total": 1
                }),
            ),
        ]
    }

    #[tokio::test]
    async fn stale_reorder_refreshes_tracks_and_reports_reload() {
        let client = fake_client(stale_refresh_responses(), &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(cache.playlists[0].owner.as_deref(), Some("user"));
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:fresh"]
        );
    }

    #[tokio::test]
    async fn ambiguous_reorder_refreshes_before_another_mutation_is_offered() {
        let mut responses = stale_refresh_responses();
        responses[0] = Response::json(500, serde_json::json!({}));
        let client = fake_client(responses, &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(client.transport().requests().len(), 4);
    }

    #[tokio::test]
    async fn successful_reorder_updates_cached_order_and_snapshot() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({"snapshot_id": "reordered"}),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();

        reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap();

        assert_eq!(cache.playlists[0].snapshot_id, "reordered");
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:2", "spotify:track:1"]
        );
    }

    #[tokio::test]
    async fn remove_refreshes_canonical_tracks_after_success() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"snapshot_id": "removed"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{"is_local": false, "track": {
                            "uri": "spotify:track:2", "name": "Two",
                            "artists": [], "album": null, "duration_ms": 1000
                        }}],
                        "next": null, "total": 1
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();

        remove(&client, &mut cache, "playlist", &[0]).await.unwrap();

        assert_eq!(cache.playlists[0].snapshot_id, "removed");
        assert_eq!(cache.playlists[0].track_count, 1);
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:2"]
        );
        let request = &client.transport().requests()[0];
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()["items"],
            serde_json::json!([{"uri": "spotify:track:1"}])
        );
    }

    #[tokio::test]
    async fn remove_rejects_unsafe_selections_before_writing() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[2]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        cache.playlists[0].owned = false;
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[0]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        cache.playlists[0].owned = true;
        cache.playlists[0].track_count = 3;
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[0]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn remove_rejects_unselected_duplicate_uri() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        cache.playlists[0].tracks = vec![cache.playlists[0].tracks[0].clone(); 2].into();

        let error = remove(&client, &mut cache, "playlist", &[0])
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Other(_)));
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn stale_remove_refreshes_tracks_and_reports_reload() {
        let client = fake_client(stale_refresh_responses(), &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = remove(&client, &mut cache, "playlist", &[0])
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:fresh"]
        );
    }

    #[tokio::test]
    async fn block_reorder_preserves_internal_order() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({"snapshot_id": "reordered"}),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();
        cache.playlists[0].track_count = 4;
        cache.playlists[0].tracks = ["1", "2", "3", "4"].map(String::from).to_vec().into();

        reorder(&client, &mut cache, "playlist", 1, 4, 2)
            .await
            .unwrap();

        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["1", "4", "2", "3"]
        );
    }
}
