use super::service::ImportOwnerPhase;
use super::*;
use crate::lastfm::page_window::FetchFailure;
use crate::message::{MessageCode, UserMessage};
use crate::{
    spotify_membership::SpotifyMembership,
    store::{FsSpotifyLibraryStore, SavedAlbumRecord, SpotifyLibraryState},
};
use retune_core::model::SourceId;
use retune_spotify::{
    client::{fake_client, Response},
    tokens::{TokenStore, Tokens},
};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(target_os = "macos")]
#[path = "memory_experiment.rs"]
mod memory_experiment;

struct SaveHookReleaseOnDrop(Option<Arc<crate::store::SaveHook>>);

impl SaveHookReleaseOnDrop {
    fn new(hook: Arc<crate::store::SaveHook>) -> Self {
        Self(Some(hook))
    }

    fn release(&mut self) {
        if let Some(hook) = self.0.take() {
            hook.release();
        }
    }
}

impl Drop for SaveHookReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
}

// Opt-in synthetic evidence for docs/lastfm-interaction-audit.md.
#[tokio::test]
#[ignore = "local acceptance benchmark; set RETUNE_APPLY_FIXTURE to a copied session JSON"]
async fn audit_apply_acceptance_cost() {
    use std::time::Instant;
    let path = std::env::var("RETUNE_APPLY_FIXTURE").expect("copied session JSON path");
    let session: LastFmImportSessionV2 = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let sync = LastFmSyncState::default();
    let queue = queue_page_view(Some(&session), &sync.apply_queue, 0, 1000).unwrap();
    let page = queue
        .items
        .iter()
        .filter(|item| item.remaining)
        .find_map(|item| {
            let batch = session
                .batches
                .iter()
                .find(|batch| batch.page == item.page)?;
            if !batch.source_ids.iter().all(|id| {
                session
                    .matches
                    .get(id)
                    .and_then(|result| matched_track_uri(result, id))
                    .is_some()
            }) {
                return None;
            }
            println!(
                "APPLY_FIXTURE matched_batch={} selected_rows={}",
                item.page,
                batch.source_ids.len()
            );
            let page = page_view(Some(&session), &sync, item.page, &item.artist, &item.album)?;
            build_apply_plan(
                &session,
                session.spotify_account_id.as_deref()?,
                item.page,
                &item.artist,
                &item.album,
                &page
                    .options
                    .selected_track_ids
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>(),
                true,
                page.options.clone(),
            )
            .ok()?;
            Some(page)
        })
        .expect("an actionable matched batch");
    for sample in 0..3 {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new(directory.path());
        service.install_session_for_test(session.clone()).await;
        let start = Instant::now();
        super::apply::apply_page(
            &service,
            page.batch_id,
            (&page.artist, &page.album),
            &page
                .options
                .selected_track_ids
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            true,
            false,
            page.controls.clone(),
        )
        .await
        .unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(
            service.incremental_store.load().unwrap().apply_queue.len(),
            1
        );
        println!(
            "APPLY_ACCEPTANCE sample={sample} rows={} batches={} elapsed_ms={elapsed:.3}",
            session.rows.len(),
            session.batches.len()
        );
    }
}

#[tokio::test]
#[ignore = "audit benchmark; run with --release --ignored --nocapture"]
async fn audit_lastfm_interaction_costs() {
    use std::time::Instant;
    for batches in [100, 1000, 5000] {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new(directory.path());
        let (template, _, _) = selected_release_session();
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
        session.phase = ImportPhase::Review;
        for index in 0..batches {
            let album = format!("Release {index}");
            for original in &template.rows {
                let mut row = original.clone();
                row.album = album.clone();
                row.stable_id = source_id(&row.artist, &row.album, &row.track);
                let mut matched = template.matches[&original.stable_id].clone();
                matched.source_id = row.stable_id.clone();
                matched.selected_uri = matched.selected_uri.map(|uri| format!("{uri}-{index}"));
                for candidate in matched.candidates_mut() {
                    candidate.uri = format!("{}-{index}", candidate.uri);
                    for uri in &mut candidate.track_uris {
                        *uri = format!("{uri}-{index}");
                    }
                }
                matched.track_matches = matched
                    .track_matches
                    .into_values()
                    .map(|uri| (row.stable_id.clone(), format!("{uri}-{index}")))
                    .collect();
                session.matches.insert(row.stable_id.clone(), matched);
                session.rows.push(row);
            }
            let mut batch = template.batches[0].clone();
            batch.page = index + 1;
            batch.source_ids = session
                .rows
                .iter()
                .rev()
                .take(3)
                .map(|row| row.stable_id.clone())
                .collect();
            batch.representative_album = Some(album.clone());
            batch.album_labels = vec![album];
            session.batches.push(batch);
        }
        let batch = session.batches[0].clone();
        let row = session
            .rows
            .iter()
            .find(|row| batch.source_ids.contains(&row.stable_id))
            .unwrap();
        let artist = row.artist.clone();
        let album = row.album.clone();
        let bytes = serde_json::to_vec(&session).unwrap().len();
        service.save(session).await.unwrap();
        let mut measurements = Vec::new();
        for iteration in 0..3 {
            let start = Instant::now();
            std::hint::black_box(service.snapshot().await);
            let snapshot = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            let page = service.page(batch.page, &artist, &album).await.unwrap();
            let page_ms = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            std::hint::black_box(service.queue_page(0, 1000).await.unwrap());
            let queue_ms = start.elapsed().as_secs_f64() * 1000.0;
            let mut options = page.options;
            options.genre = Some(format!("Audit {iteration}"));
            let start = Instant::now();
            service
                .update_options(
                    "user",
                    "spotify",
                    batch.page,
                    &artist,
                    &album,
                    options.clone(),
                )
                .await
                .unwrap();
            let save_ms = start.elapsed().as_secs_f64() * 1000.0;
            let start = Instant::now();
            service
                .update_options("user", "spotify", batch.page, &artist, &album, options)
                .await
                .unwrap();
            let noop_ms = start.elapsed().as_secs_f64() * 1000.0;
            measurements.push([snapshot, page_ms, queue_ms, save_ms, noop_ms]);
        }
        let medians: Vec<_> = (0..5)
            .map(|column| {
                let mut values: Vec<_> = measurements.iter().map(|row| row[column]).collect();
                values.sort_by(f64::total_cmp);
                values[1]
            })
            .collect();
        println!("AUDIT batches={batches} rows={} json_bytes={bytes} median_ms snapshot/page/queue1000/options_save/options_noop={medians:.3?}", batches * 3);
    }
}

#[test]
#[ignore = "responsiveness benchmark; run with --release --ignored --nocapture"]
fn audit_collection_projection_cost() {
    use std::time::Instant;

    let rows = (0..1_000)
        .map(|index| {
            let title = (index as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .rotate_left(17);
            collection_test_row(&format!("{title:016x}"))
        })
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    let batch_id = session.batches[0].page;
    let albums = (0..8)
        .map(|album| {
            let start = album * 25;
            collection_album_for_rows(
                &format!("spotify:album:collection-{album}"),
                &rows,
                &(start..start + 25).collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    session.collection_album_matches.insert(
        batch_id,
        CollectionAlbumMatchState {
            cached_candidates: albums,
            selected_album_uris: (0..4)
                .map(|album| format!("spotify:album:collection-{album}"))
                .collect(),
            ..CollectionAlbumMatchState::default()
        },
    );
    let row_refs = rows.iter().collect::<Vec<_>>();
    let run = || collection_match_view(&session, batch_id, &row_refs);
    let expected = run();
    assert_eq!(expected.coverage.matched, 100);
    assert_eq!(expected.coverage.ambiguous, 0);
    assert_eq!(expected.coverage.unresolved, 900);
    assert_eq!(expected.coverage.selected_albums.len(), 4);
    assert_eq!(expected.coverage.previews.len(), 8);
    let mut samples = (0..5)
        .map(|_| {
            let start = Instant::now();
            let result = std::hint::black_box(run());
            let elapsed = start.elapsed().as_secs_f64() * 1_000.0;
            assert_eq!(result, expected);
            elapsed
        })
        .collect::<Vec<_>>();
    samples.sort_by(f64::total_cmp);
    println!(
        "COLLECTION_PROJECTION rows=1000 cached_albums=8 selected_albums=4 median_ms={:.3} min_ms={:.3} max_ms={:.3}",
        samples[2], samples[0], samples[4]
    );
}

fn test_spotify_membership(path: &Path) -> Arc<SpotifyMembership> {
    Arc::new(SpotifyMembership::new(
        SpotifyLibraryState::default(),
        FsSpotifyLibraryStore::new(path),
    ))
}

fn album_summary_json(id: &str, name: &str, artist: &str, track_count: u32) -> Value {
    serde_json::json!({
        "id": id,
        "uri": format!("spotify:album:{id}"),
        "name": name,
        "artists": [{"id": "artist", "name": artist}],
        "release_date": "2024",
        "total_tracks": track_count
    })
}

fn album_response(id: &str, name: &str, artist: &str, track_names: &[&str]) -> Response {
    let tracks = track_names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            serde_json::json!({
                "uri": format!("spotify:track:{id}-{index}"),
                "name": name,
                // Keep album hydration focused on album requests.  An artist
                // id here would make provider enrichment issue an unrelated
                // /artists request for every hydrated album.
                "artists": [{"id": "", "name": artist}],
                "track_number": index + 1,
                "duration_ms": 180000
            })
        })
        .collect::<Vec<_>>();
    Response::json(
        200,
        serde_json::json!({
            "id": id,
            "uri": format!("spotify:album:{id}"),
            "name": name,
            "artists": [{"id": "", "name": artist}],
            "release_date": "2024",
            "total_tracks": track_names.len(),
            "tracks": {"items": tracks, "next": null, "total": track_names.len()}
        }),
    )
}

fn album_search_response(items: Vec<Value>) -> Response {
    Response::json(
        200,
        serde_json::json!({
            "albums": {"items": items, "next": null, "total": 0}
        }),
    )
}

fn scrobble(artist: &str, album: &str, track: &str, timestamp: u64) -> ParsedScrobble {
    ParsedScrobble {
        artist: artist.into(),
        album: album.into(),
        track: track.into(),
        timestamp,
    }
}

fn collection_test_row(track: &str) -> SourceRow {
    SourceRow {
        stable_id: source_id("Artist", "", track),
        artist: "Artist".into(),
        album: String::new(),
        track: track.into(),
        variants: Vec::new(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    }
}

fn collection_album(uri: &str, artist: &str, tracks: &[(&str, &str)]) -> CollectionAlbumCandidate {
    CollectionAlbumCandidate {
        matching: AlbumCandidate {
            uri: uri.into(),
            name: uri.rsplit(':').next().unwrap_or(uri).into(),
            artist: artist.into(),
            in_library: false,
            track_uris: tracks.iter().map(|(_, uri)| (*uri).into()).collect(),
            track_names: tracks.iter().map(|(name, _)| (*name).into()).collect(),
            track_artists: tracks.iter().map(|_| artist.into()).collect(),
            track_albums: tracks.iter().map(|_| uri.into()).collect(),
            track_durations: vec![180; tracks.len()],
            relation: None,
        },
        total_tracks: tracks.len() as u32,
        track_numbers: (1..=tracks.len())
            .map(|number| Some(number as u32))
            .collect(),
        ..CollectionAlbumCandidate::default()
    }
}

fn collection_album_for_rows(
    uri: &str,
    rows: &[SourceRow],
    indices: &[usize],
) -> CollectionAlbumCandidate {
    let mut candidate = CollectionAlbumCandidate {
        matching: AlbumCandidate {
            uri: uri.into(),
            name: uri.rsplit(':').next().unwrap_or(uri).into(),
            artist: "Artist".into(),
            ..AlbumCandidate::default()
        },
        ..CollectionAlbumCandidate::default()
    };
    for index in indices {
        let row = &rows[*index];
        candidate.matching.track_uris.push(format!(
            "spotify:track:{}-{}",
            uri.rsplit(':').next().unwrap_or(uri),
            index
        ));
        candidate.matching.track_names.push(row.track.clone());
        candidate.matching.track_artists.push(row.artist.clone());
        candidate
            .matching
            .track_albums
            .push(candidate.matching.name.clone());
    }
    candidate.total_tracks = candidate.matching.track_uris.len() as u32;
    candidate.track_numbers = (1..=candidate.total_tracks).map(Some).collect();
    candidate.matching.track_durations = vec![180; candidate.total_tracks as usize];
    candidate
}

fn exact_collection_track(row: &SourceRow, uri: &str) -> AlbumCandidate {
    AlbumCandidate {
        uri: uri.into(),
        name: row.track.clone(),
        artist: row.artist.clone(),
        track_uris: vec![uri.into()],
        track_names: vec![row.track.clone()],
        track_artists: vec![row.artist.clone()],
        track_albums: vec![String::new()],
        ..AlbumCandidate::default()
    }
}

#[test]
fn collection_album_preview_requires_all_declared_tracks() {
    let mut album: retune_spotify::client::Album = serde_json::from_value(serde_json::json!({
        "id": "album",
        "uri": "spotify:album:album",
        "name": "Album",
        "total_tracks": 2,
        "tracks": {
            "items": [
                {"uri": "spotify:track:one", "name": "One"},
                {"uri": "spotify:track:two", "name": "Two"}
            ],
            "next": null,
            "total": 2
        }
    }))
    .unwrap();
    assert!(album_tracks_complete(&album));
    album.total_tracks = 3;
    assert!(!album_tracks_complete(&album));
    album.tracks = None;
    assert!(!album_tracks_complete(&album));
}

fn collection_match(row: &SourceRow) -> MatchResult {
    MatchResult {
        source_id: row.stable_id.clone(),
        search_term: track_search_term(&row.artist, &row.track),
        confidence: None,
        selected_uri: None,
        candidates: Default::default(),
        track_matches: BTreeMap::new(),
    }
}

fn collection_session(rows: &[SourceRow]) -> LastFmImportSessionV2 {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
    session.rows = rows.to_vec();
    session.batches = build_review_batches(&session.rows);
    session.phase = ImportPhase::Review;
    for row in rows {
        session
            .matches
            .insert(row.stable_id.clone(), collection_match(row));
    }
    session
}

fn release_test_rows() -> Vec<SourceRow> {
    ["One", "Two", "Three"]
        .into_iter()
        .map(|track| SourceRow {
            stable_id: source_id("Artist", "Release", track),
            artist: "Artist".into(),
            album: "Release".into(),
            track: track.into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        })
        .collect()
}

fn selected_release_session() -> (LastFmImportSessionV2, Vec<SourceRow>, String) {
    let rows = release_test_rows();
    let release_uri = "spotify:album:seed".to_owned();
    let release = AlbumCandidate {
        uri: release_uri.clone(),
        name: "Seed Release".into(),
        artist: "Artist".into(),
        track_uris: [
            "spotify:track:one",
            "spotify:track:two",
            "spotify:track:three",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        track_names: rows.iter().map(|row| row.track.clone()).collect(),
        track_artists: rows.iter().map(|row| row.artist.clone()).collect(),
        track_albums: vec!["Seed Release".into(); rows.len()],
        track_durations: Vec::new(),
        relation: Some(AlbumRelation::BestMatch),
        ..AlbumCandidate::default()
    };
    let mut session = collection_session(&rows);
    session.batches = vec![ImportBatch {
        page: 1,
        source_ids: rows.iter().map(|row| row.stable_id.clone()).collect(),
        custom: false,
        presentation_name: None,
        collection_shaped: Some(false),
        representative_artist: Some("Artist".into()),
        representative_album: Some("Release".into()),
        album_labels: vec!["Release".into()],
    }];
    session.page_options.insert(
        batch_options_key(1),
        PageOptions {
            import_content: true,
            include_historical_play_counts: true,
            whole_album: true,
            ..PageOptions::default()
        },
    );
    for (index, row) in rows.iter().enumerate() {
        let explicit = index == 0;
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: album_search_term(&row.artist, &row.album),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(release_uri.clone()),
                candidates: vec![release.clone()].into(),
                track_matches: BTreeMap::from([(
                    row.stable_id.clone(),
                    if explicit {
                        "spotify:track:manual".into()
                    } else {
                        release.track_uris[index].clone()
                    },
                )]),
            },
        );
    }
    (session, rows, release_uri)
}

#[tokio::test]
async fn activating_release_batch_is_local_idempotent_and_persisted() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let (session, rows, release_uri) = selected_release_session();
    service.save(session).await.unwrap();
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([(
            source_id("Artist", "Release", "Two"),
            "spotify:track:mapped".into(),
        )]),
        ..LastFmMappings::default()
    };

    service
        .activate_collection_batch(
            "user",
            "spotify",
            1,
            "Artist",
            "Release",
            &CollectionMembership::default(),
            &mappings,
        )
        .await
        .unwrap();
    let activated = service.snapshot().await.unwrap();
    let state = &activated.collection_album_matches[&1];
    assert_eq!(state.selected_album_uris, vec![release_uri.clone()]);
    assert_eq!(state.cached_candidates.len(), 1);
    assert!(!activated.page_options[&batch_options_key(1)].whole_album);
    assert_eq!(
        activated.matches[&rows[0].stable_id]
            .selected_uri
            .as_deref(),
        Some("spotify:track:manual")
    );
    assert_eq!(
        activated.matches[&rows[0].stable_id].track_matches[&rows[0].stable_id],
        "spotify:track:manual"
    );
    assert_eq!(
        activated.matches[&rows[1].stable_id].track_matches[&rows[1].stable_id],
        "spotify:track:mapped"
    );
    assert_eq!(
        activated.matches[&rows[2].stable_id].track_matches[&rows[2].stable_id],
        "spotify:track:three"
    );
    let page = service.page(1, "Artist", "Release").await.unwrap();
    assert!(page.collection.is_some());
    assert!(!page.options.whole_album);

    service
        .activate_collection_batch(
            "user",
            "spotify",
            1,
            "Artist",
            "Release",
            &CollectionMembership::default(),
            &mappings,
        )
        .await
        .unwrap();
    let retried = service.snapshot().await.unwrap();
    assert_eq!(
        retried.collection_album_matches[&1].selected_album_uris,
        vec![release_uri]
    );
    assert_eq!(
        retried.collection_album_matches[&1].cached_candidates.len(),
        1
    );
    service.wait_for_queued_writes().await;
    let reloaded = Service::new(directory.path());
    assert_eq!(reloaded.snapshot().await.unwrap(), retried);
}

#[test]
fn converted_collection_activation_drops_release_candidates_and_album_targets() {
    let (mut session, rows, _) = selected_release_session();
    activate_collection_session(
        &mut session,
        1,
        "Artist",
        "Release",
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    assert!(session.matches.values().all(|result| {
        result
            .candidates
            .iter()
            .all(|candidate| !candidate.uri.starts_with("spotify:album:"))
    }));

    let source_id = rows[0].stable_id.clone();
    session
        .rows
        .iter_mut()
        .find(|row| row.stable_id == source_id)
        .unwrap()
        .track = "Seed Release".into();
    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .clear();
    let result = session.matches.get_mut(&source_id).unwrap();
    result.selected_uri = None;
    result.track_matches.clear();
    rerank_collection_session(
        &mut session,
        1,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();

    assert!(session.matches.values().all(|result| {
        result
            .track_matches
            .values()
            .all(|uri| uri.starts_with("spotify:track:"))
    }));
    assert!(session.matches[&source_id].track_matches.is_empty());
    let options = PageOptions {
        import_content: true,
        include_historical_play_counts: true,
        selected_track_ids: BTreeSet::from([source_id.clone()]),
        ..PageOptions::default()
    };
    assert!(build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "Release",
        std::slice::from_ref(&source_id),
        false,
        options.clone(),
    )
    .unwrap_err()
    .message
    .contains("Every selected source track needs a supported Spotify match"));

    session.page_options.insert(batch_options_key(1), options);
    let batch = session.batches[0].clone();
    let rows_by_id = source_row_map(&session);
    let queue_rows = batch_rows(&batch, &rows_by_id);
    let queue = queue_item(&session, &batch, &queue_rows, None).unwrap();
    assert_eq!(queue.album_entities, 0);
    assert_eq!(queue.track_entities, 0);
}

#[tokio::test]
async fn converted_collection_rejects_release_match_write_atomically() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let (session, rows, _) = selected_release_session();
    service.save(session).await.unwrap();
    service
        .activate_collection_batch(
            "user",
            "spotify",
            1,
            "Artist",
            "Release",
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    let before = service.snapshot().await.unwrap();
    let release = before.collection_album_matches[&1].cached_candidates[0]
        .matching
        .clone();
    let result = MatchResult {
        source_id: rows[0].stable_id.clone(),
        search_term: album_search_term("Artist", "Release"),
        confidence: Some(Confidence::Exact),
        selected_uri: Some(release.uri.clone()),
        candidates: vec![release].into(),
        track_matches: BTreeMap::new(),
    };
    let error = service
        .set_matches("user", "spotify", 1, vec![result], None)
        .await
        .unwrap_err();
    assert!(error.message.contains("Release matching is unavailable"));
    assert_eq!(service.snapshot().await.unwrap(), before);
}

#[tokio::test]
async fn activation_rejects_wrong_account_and_stale_batch_atomically() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let (session, _, _) = selected_release_session();
    service.save(session).await.unwrap();
    let before = service.snapshot().await.unwrap();
    let empty_membership = CollectionMembership::default();
    let empty_mappings = LastFmMappings::default();

    assert!(service
        .activate_collection_batch(
            "user",
            "other-spotify",
            1,
            "Artist",
            "Release",
            &empty_membership,
            &empty_mappings,
        )
        .await
        .is_err());
    assert_eq!(service.snapshot().await.unwrap(), before);

    assert!(service
        .activate_collection_batch(
            "user",
            "spotify",
            99,
            "Artist",
            "Release",
            &empty_membership,
            &empty_mappings,
        )
        .await
        .is_err());
    assert_eq!(service.snapshot().await.unwrap(), before);

    assert!(service
        .activate_collection_batch(
            "user",
            "spotify",
            1,
            "Artist",
            "Different Release",
            &empty_membership,
            &empty_mappings,
        )
        .await
        .is_err());
    assert_eq!(service.snapshot().await.unwrap(), before);
}

#[test]
fn native_empty_album_collection_keeps_whole_album_acceptance() {
    let rows = [
        collection_test_row("One"),
        collection_test_row("Two"),
        collection_test_row("Three"),
    ];
    let mut session = collection_session(&rows);
    session.batches = vec![ImportBatch {
        page: 1,
        source_ids: rows.iter().map(|row| row.stable_id.clone()).collect(),
        custom: false,
        presentation_name: None,
        collection_shaped: None,
        representative_artist: None,
        representative_album: None,
        album_labels: Vec::new(),
    }];
    let album = collection_album(
        "spotify:album:native",
        "Artist",
        &[
            ("One", "spotify:track:one"),
            ("Two", "spotify:track:two"),
            ("Three", "spotify:track:three"),
        ],
    );
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![album.clone()],
            selected_album_uris: vec![album.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    session.page_options.insert(
        batch_options_key(1),
        PageOptions {
            import_content: true,
            include_historical_play_counts: true,
            whole_album: true,
            selected_track_ids: rows.iter().map(|row| row.stable_id.clone()).collect(),
            ..PageOptions::default()
        },
    );
    for (row, uri) in rows.iter().zip(album.matching.track_uris.iter()) {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches = BTreeMap::from([(row.stable_id.clone(), uri.clone())]);
    }

    assert!(session.options_for_batch(1, "Artist", "").whole_album);
    let selected = rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected,
        false,
        session.options_for_batch(1, "Artist", ""),
    )
    .unwrap();
    assert_eq!(
        plan.membership,
        ApplyMembership::Album {
            uri: "spotify:album:native".into(),
            name: "native".into(),
            artist: "Artist".into(),
        }
    );
}

#[test]
fn converted_johnny_mathis_union_reranks_and_restores_ambiguities() {
    let source_album = "For Christmas";
    let artist = "Johnny Mathis";
    let titles = [
        "Seed Song One",
        "Seed Song Two",
        "Seed Song Three",
        "Seed Song Four",
        "Seed Song Five",
        "The Little Drummer Boy",
        "Have Yourself a Merry Little Christmas",
        "Do You Hear What I Hear?",
        "The Lord's Prayer",
        "Jingle Bell Rock",
        "Santa Claus Is Comin' To Town",
        "Calypso Noel",
    ];
    let rows = titles
        .into_iter()
        .map(|track| SourceRow {
            stable_id: source_id(artist, source_album, track),
            artist: artist.into(),
            album: source_album.into(),
            track: track.into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        })
        .collect::<Vec<_>>();
    let seed_uri = "spotify:album:6fZ4ArAO5YCnY8Zf8PE55G";
    let second_uri = "spotify:album:5BOyiCrvMOMgPFSiFzGQXV";
    let seed_tracks = [
        ("Seed Song One", "spotify:track:sounds-1"),
        ("Seed Song Two", "spotify:track:sounds-2"),
        ("Seed Song Three", "spotify:track:sounds-3"),
        ("Seed Song Four", "spotify:track:sounds-4"),
        ("Seed Song Five", "spotify:track:sounds-5"),
        ("The Little Drummer Boy", "spotify:track:sounds-drummer"),
        (
            "Have Yourself a Merry Little Christmas",
            "spotify:track:sounds-have-yourself",
        ),
    ];
    let second_tracks = [
        ("The Little Drummer Boy", "spotify:track:love-drummer"),
        (
            "Have Yourself a Merry Little Christmas",
            "spotify:track:love-have-yourself",
        ),
        ("Do You Hear What I Hear?", "spotify:track:love-do-you-hear"),
        ("The Lord's Prayer", "spotify:track:love-lords-prayer"),
        ("Jingle Bell Rock", "spotify:track:love-jingle-bell"),
        (
            "Santa Claus Is Comin' To Town",
            "spotify:track:love-santa-claus",
        ),
        ("Calypso Noel", "spotify:track:love-calypso"),
    ];
    let mut seed = collection_album(seed_uri, artist, &seed_tracks);
    seed.matching.name = "Sounds of Christmas".into();
    seed.matching.track_albums = vec![seed.matching.name.clone(); seed_tracks.len()];
    let mut second = collection_album(second_uri, artist, &second_tracks);
    second.matching.name = "Give Me Your Love For Christmas".into();
    second.matching.track_albums = vec![second.matching.name.clone(); second_tracks.len()];

    let mut session = collection_session(&rows);
    session.batches = vec![ImportBatch {
        page: 1,
        source_ids: rows.iter().map(|row| row.stable_id.clone()).collect(),
        custom: false,
        presentation_name: None,
        collection_shaped: None,
        representative_artist: None,
        representative_album: None,
        album_labels: Vec::new(),
    }];
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![seed.clone(), second.clone()],
            selected_album_uris: vec![seed_uri.into()],
            ..CollectionAlbumMatchState::default()
        },
    );
    let source_refs = rows.iter().collect::<Vec<_>>();
    let coverage =
        |session: &LastFmImportSessionV2| collection_match_view(session, 1, &source_refs).coverage;

    rerank_collection_session(
        &mut session,
        1,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    let baseline = coverage(&session);
    assert_eq!(
        (baseline.matched, baseline.ambiguous, baseline.unresolved),
        (7, 0, 5)
    );

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris = vec![seed_uri.into(), second_uri.into()];
    rerank_collection_session(
        &mut session,
        1,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    let union = coverage(&session);
    assert_eq!(
        (union.matched, union.ambiguous, union.unresolved),
        (10, 2, 0)
    );
    for title in [
        "The Little Drummer Boy",
        "Have Yourself a Merry Little Christmas",
    ] {
        let result = &session.matches[&source_id(artist, source_album, title)];
        assert!(result.selected_uri.is_none());
        assert!(result.track_matches.is_empty());
    }

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris = vec![seed_uri.into()];
    rerank_collection_session(
        &mut session,
        1,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    let removed = coverage(&session);
    assert_eq!(
        (removed.matched, removed.ambiguous, removed.unresolved),
        (7, 0, 5)
    );

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris = vec![seed_uri.into(), second_uri.into()];
    rerank_collection_session(
        &mut session,
        1,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    let restored = coverage(&session);
    assert_eq!(
        (restored.matched, restored.ambiguous, restored.unresolved),
        (10, 2, 0)
    );

    let ambiguous_id = source_id(artist, source_album, "The Little Drummer Boy");
    let selected_ids = vec![ambiguous_id.clone()];
    let options = PageOptions {
        import_content: true,
        include_historical_play_counts: true,
        selected_track_ids: BTreeSet::from([ambiguous_id.clone()]),
        ..PageOptions::default()
    };
    assert!(build_apply_plan(
        &session,
        "spotify",
        1,
        artist,
        source_album,
        &selected_ids,
        false,
        options.clone(),
    )
    .unwrap_err()
    .message
    .contains("Every selected source track needs a supported Spotify match"));

    select_match_in_session(&mut session, 1, &ambiguous_id, "spotify:track:love-drummer").unwrap();
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        artist,
        source_album,
        &selected_ids,
        false,
        options,
    )
    .unwrap();
    assert_eq!(plan.mappings[0].target_uri, "spotify:track:love-drummer");
}

#[test]
fn converted_collection_apply_rejects_whole_album_and_does_not_write_album_mapping() {
    let (mut session, rows, release_uri) = selected_release_session();
    activate_collection_session(
        &mut session,
        1,
        "Artist",
        "Release",
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    )
    .unwrap();
    let selected = rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    let mut options = PageOptions {
        import_content: true,
        include_historical_play_counts: true,
        whole_album: false,
        ..PageOptions::default()
    };
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "Release",
        &selected,
        false,
        options.clone(),
    )
    .unwrap();
    assert!(plan
        .mappings
        .iter()
        .all(|mapping| mapping.album_uri.is_none()));
    let ApplyMembership::Tracks(track_uris) = &plan.membership else {
        panic!("converted collection should import selected tracks");
    };
    assert_eq!(
        track_uris.iter().cloned().collect::<BTreeSet<_>>(),
        plan.mappings
            .iter()
            .map(|mapping| mapping.target_uri.clone())
            .collect()
    );
    options.whole_album = true;
    assert!(build_apply_plan(
        &session, "spotify", 1, "Artist", "Release", &selected, false, options,
    )
    .unwrap_err()
    .message
    .contains("Whole-album import is unavailable"));
    assert_eq!(
        session.collection_album_matches[&1].selected_album_uris,
        vec![release_uri]
    );
}

#[test]
fn collection_apply_saves_pressed_album_and_uncovered_matches_as_tracks() {
    let rows = vec![
        collection_test_row("One"),
        collection_test_row("Two"),
        collection_test_row("Three"),
    ];
    let mut full = collection_album(
        "spotify:album:full",
        "Artist",
        &[
            ("One", "spotify:track:one"),
            ("Two", "spotify:track:two"),
            ("Bonus", "spotify:track:bonus"),
        ],
    );
    full.matching.in_library = true;
    let partial = collection_album(
        "spotify:album:partial",
        "Artist",
        &[("Three", "spotify:track:three")],
    );
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![full.clone(), partial.clone()],
            selected_album_uris: vec![full.matching.uri.clone(), partial.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    for (row, uri) in rows.iter().zip([
        "spotify:track:one",
        "spotify:track:two",
        "spotify:track:three",
    ]) {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches = BTreeMap::from([(row.stable_id.clone(), uri.into())]);
    }
    let row_refs = rows.iter().collect::<Vec<_>>();
    assert_eq!(
        collection_match_view(&session, 1, &row_refs).full_album_uris,
        BTreeSet::from([full.matching.uri.clone()])
    );

    let selected = rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected,
        false,
        PageOptions::default(),
    )
    .unwrap();
    assert_eq!(
        plan.membership,
        ApplyMembership::AlbumsAndTracks {
            albums: vec![model::ApplyAlbum {
                uri: full.matching.uri.clone(),
                name: full.matching.name.clone(),
                artist: full.matching.artist.clone(),
            }],
            tracks: vec!["spotify:track:three".into()],
        }
    );
    assert_eq!(
        plan.mappings
            .iter()
            .map(|mapping| mapping.album_uri.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("spotify:album:full"), Some("spotify:album:full"), None,]
    );
    assert!(plan
        .metadata_uris
        .contains(&"spotify:track:bonus".to_owned()));

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .full_album_choices
        .insert(full.matching.uri, false);
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected,
        false,
        PageOptions::default(),
    )
    .unwrap();
    assert_eq!(
        plan.membership,
        ApplyMembership::Tracks(vec![
            "spotify:track:one".into(),
            "spotify:track:three".into(),
            "spotify:track:two".into(),
        ])
    );
}

#[tokio::test]
async fn converted_collection_picker_accepts_cached_track_outside_row_candidates() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let (session, rows, _) = selected_release_session();
    service.save(session).await.unwrap();
    service
        .activate_collection_batch(
            "user",
            "spotify",
            1,
            "Artist",
            "Release",
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();

    let source_id = rows[1].stable_id.clone();
    let mut converted = service.snapshot().await.unwrap();
    let result = converted.matches.get_mut(&source_id).unwrap();
    result.candidates_mut().clear();
    result.selected_uri = None;
    result.track_matches.clear();
    service.save(converted).await.unwrap();

    service
        .select_match("user", "spotify", 1, &source_id, "spotify:track:two")
        .await
        .unwrap();
    service.wait_for_queued_writes().await;
    let selected = service.snapshot().await.unwrap();
    let result = &selected.matches[&source_id];
    assert_eq!(result.selected_uri.as_deref(), Some("spotify:track:two"));
    assert_eq!(
        result.track_matches.get(&source_id).map(String::as_str),
        Some("spotify:track:two")
    );
    assert_eq!(
        Service::new(directory.path()).snapshot().await,
        Some(selected)
    );
}

fn event(artist: &str, album: &str, track: &str, timestamp: u64) -> ExternalScrobble {
    ExternalScrobble {
        artist: artist.into(),
        album: album.into(),
        track: track.into(),
        timestamp,
        submitted: None,
    }
}

fn quarantined_file(dir: &Path, prefix: &str) -> PathBuf {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .expect("expected a quarantined persistence file")
}

#[tokio::test]
async fn corrupt_incremental_state_is_quarantined_before_fresh_state_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lastfm-sync.json");
    fs::write(&path, b"not json").unwrap();

    let service = Service::new(dir.path());
    assert!(service
        .state()
        .await
        .sync_problem
        .unwrap()
        .message
        .contains("The old file is kept as lastfm-"));
    let quarantined = quarantined_file(dir.path(), "lastfm-sync.json.quarantine-");
    assert_eq!(fs::read(quarantined).unwrap(), b"not json");
    assert!(!path.exists());

    service.mutate_sync(|_| Ok(())).await.unwrap();
    assert!(path.is_file());
    assert_ne!(fs::read(path).unwrap(), b"not json");
}

#[tokio::test]
async fn unsupported_incremental_state_is_quarantined_before_fresh_state_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lastfm-sync.json");
    let unsupported = LastFmSyncState {
        version: LASTFM_SYNC_VERSION.saturating_add(1),
        ..LastFmSyncState::default()
    };
    let bytes = serde_json::to_vec(&unsupported).unwrap();
    fs::write(&path, &bytes).unwrap();

    let service = Service::new(dir.path());
    assert!(service
        .state()
        .await
        .sync_problem
        .unwrap()
        .message
        .contains("The old file is kept as lastfm-"));
    let quarantined = quarantined_file(dir.path(), "lastfm-sync.json.quarantine-");
    assert_eq!(fs::read(quarantined).unwrap(), bytes);
    assert!(!path.exists());

    service.mutate_sync(|_| Ok(())).await.unwrap();
    assert!(path.is_file());
    assert_ne!(fs::read(path).unwrap(), bytes);
}

#[tokio::test]
async fn corrupt_mappings_are_quarantined_before_fresh_mappings_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lastfm-mappings.json");
    fs::write(&path, b"not json").unwrap();

    let service = Service::new(dir.path());
    assert!(service
        .state()
        .await
        .sync_problem
        .unwrap()
        .message
        .contains("The old file is kept as lastfm-"));
    let quarantined = quarantined_file(dir.path(), "lastfm-mappings.json.quarantine-");
    assert_eq!(fs::read(quarantined).unwrap(), b"not json");
    assert!(!path.exists());

    service
        .save_mappings_for("user", Some("spotify"), LastFmMappings::default())
        .await
        .unwrap();
    assert!(path.is_file());
    assert_ne!(fs::read(path).unwrap(), b"not json");
}

#[tokio::test]
async fn unsupported_mappings_are_quarantined_before_fresh_mappings_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lastfm-mappings.json");
    let unsupported = PersistedLastFmMappings {
        version: LASTFM_MAPPINGS_VERSION.saturating_add(1),
        ..PersistedLastFmMappings::default()
    };
    let bytes = serde_json::to_vec(&unsupported).unwrap();
    fs::write(&path, &bytes).unwrap();

    let service = Service::new(dir.path());
    assert!(service
        .state()
        .await
        .sync_problem
        .unwrap()
        .message
        .contains("The old file is kept as lastfm-"));
    let quarantined = quarantined_file(dir.path(), "lastfm-mappings.json.quarantine-");
    assert_eq!(fs::read(quarantined).unwrap(), bytes);
    assert!(!path.exists());

    service
        .save_mappings_for("user", Some("spotify"), LastFmMappings::default())
        .await
        .unwrap();
    assert!(path.is_file());
    assert_ne!(fs::read(path).unwrap(), bytes);
}

#[tokio::test]
async fn active_incremental_review_preserves_backlog_for_completion() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let backlog = vec![event("Artist", "Album", "Song", 10)];
    service
        .mutate_sync(|state| {
            state.lastfm_username = Some("user".into());
            state.spotify_account_id = Some("spotify".into());
            state.active = Some(IncrementalRange {
                from: 10,
                to: 20,
                query_from: 9,
                query_to: 21,
                cache_id: incremental_cache_id("user", 10, 20),
                next_page: 1,
                ..IncrementalRange::default()
            });
            state.backlog = backlog.clone();
            Ok(())
        })
        .await
        .unwrap();

    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();

    let state = service.sync_snapshot().await;
    assert_eq!(state.backlog, backlog);
    assert!(state.active.is_some());
    assert_eq!(
        service
            .snapshot()
            .await
            .unwrap()
            .incremental_source_keys
            .len(),
        1
    );
}

#[tokio::test]
async fn bulk_ignore_is_atomic_and_persists_reusable_mappings() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let rows = [
        collection_test_row("One"),
        collection_test_row("Two"),
        collection_test_row("Three"),
    ];
    let mut session = collection_session(&rows);
    session.batches = vec![
        ImportBatch {
            page: 1,
            source_ids: vec![rows[0].stable_id.clone(), rows[1].stable_id.clone()],
            custom: false,
            presentation_name: None,
            collection_shaped: None,
            representative_artist: None,
            representative_album: None,
            album_labels: Vec::new(),
        },
        ImportBatch {
            page: 2,
            source_ids: vec![rows[2].stable_id.clone()],
            custom: false,
            presentation_name: None,
            collection_shaped: None,
            representative_artist: None,
            representative_album: None,
            album_labels: Vec::new(),
        },
    ];
    service.save(session.clone()).await.unwrap();

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::IgnoreAlbum,
            "Artist",
            "",
        )
        .await
        .unwrap();
    let saved = service.snapshot().await.unwrap();
    assert_eq!(
        saved.decisions[&rows[0].stable_id].status,
        RowStatus::IgnoredAlbum
    );
    assert_eq!(
        saved.decisions[&rows[1].stable_id].status,
        RowStatus::IgnoredAlbum
    );
    assert_eq!(
        default_decision(&saved, &rows[2].stable_id).status,
        RowStatus::IgnoredAlbum
    );
    assert!(service
        .export_mappings()
        .await
        .mappings
        .ignored_albums
        .contains(&source_album_key("Artist", "")));
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap();
    assert_eq!(queue.items[0].status, Some(QueueStatus::IgnoredAlbum));
    assert!(!queue.items[0].remaining);

    let reloaded = Service::new(dir.path());
    let reloaded_session = reloaded.snapshot().await.unwrap();
    assert_eq!(
        reloaded_session.decisions[&rows[0].stable_id].status,
        RowStatus::IgnoredAlbum
    );
    assert_eq!(
        reloaded_session.decisions[&rows[1].stable_id].status,
        RowStatus::IgnoredAlbum
    );
}

fn receipt(
    corrected: (&str, &str, &str),
    submitted: (&str, &str, &str),
    timestamp: u64,
) -> AcceptedScrobbleReceipt {
    AcceptedScrobbleReceipt {
        corrected: ScrobbleMetadata {
            artist: corrected.0.into(),
            album: corrected.1.into(),
            track: corrected.2.into(),
        },
        submitted: ScrobbleMetadata {
            artist: submitted.0.into(),
            album: submitted.1.into(),
            track: submitted.2.into(),
        },
        timestamp,
    }
}

fn seed_lastfm_files(directory: &Path, accepted: &[AcceptedScrobbleReceipt]) {
    fs::write(
        directory.join("dev-lastfm-session.json"),
        br#"{"username":"user","key":"session"}"#,
    )
    .unwrap();
    fs::write(
        directory.join("lastfm-scrobbles.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 2,
            "pending": [],
            "accepted": accepted,
            "owner": "user"
        }))
        .unwrap(),
    )
    .unwrap();
}

fn library_with_count(play_count: u32) -> Library {
    let mut library = Library::new();
    library.add(retune_core::model::NewTrack {
        uri: "spotify:track:one".into(),
        name: "Song".into(),
        source: SourceId::Music,
        ..retune_core::model::NewTrack::default()
    });
    library.merge_history_absolute("spotify:track:one", Some(play_count as u64), None, None);
    library
}

fn recent_tracks_response(page: u32, total_pages: u32, entries: Value) -> Value {
    serde_json::json!({
        "recenttracks": {
            "track": entries,
            "@attr": {
                "page": page.to_string(),
                "totalPages": total_pages.to_string(),
                "total": "0"
            }
        }
    })
}

struct TestHost {
    library: crate::store::LibraryState,
    spotify_membership: SpotifyMembership,
    settings: crate::store::SettingsState,
    cooldown_store: crate::store::FsCooldownStore,
    token_store: Box<dyn TokenStore>,
    lastfm: Arc<crate::lastfm::connection::Service>,
    lastfm_import: Arc<Service>,
}

fn test_host(
    directory: &Path,
    library: Library,
    spotify_library: SpotifyLibraryState,
    lastfm: Arc<crate::lastfm::connection::Service>,
    lastfm_import: Arc<Service>,
) -> TestHost {
    let restore = lastfm_import.restore_mutations();
    TestHost {
        library: crate::store::LibraryState::new_with_restore_state(
            library,
            crate::store::FsOverlayStore::new(directory),
            Arc::clone(&restore),
        ),
        spotify_membership: SpotifyMembership::new_with_restore_state(
            spotify_library,
            FsSpotifyLibraryStore::new(directory),
            Arc::clone(&restore),
        ),
        settings: crate::store::SettingsState::new_with_restore_state(
            crate::store::Settings::default(),
            crate::store::FsSettingsStore::new(directory),
            restore,
        ),
        cooldown_store: crate::store::FsCooldownStore::new(directory),
        token_store: Box::new(crate::store::FsTokenStore::new(directory)),
        lastfm,
        lastfm_import,
    }
}

fn test_app_state(
    directory: &Path,
    library: Library,
    accepted: &[AcceptedScrobbleReceipt],
) -> (
    Arc<crate::lastfm::connection::Service>,
    Arc<Service>,
    TestHost,
) {
    seed_lastfm_files(directory, accepted);
    let lastfm = crate::lastfm::connection::Service::new_for_test(directory, true, false);
    let service = Service::new(directory);
    let state = test_host(
        directory,
        library,
        SpotifyLibraryState::default(),
        Arc::clone(&lastfm),
        Arc::clone(&service),
    );
    (lastfm, service, state)
}

fn test_app_state_with_lastfm_executor(
    directory: &Path,
    library: Library,
) -> (
    Arc<crate::lastfm::connection::Service>,
    Arc<crate::lastfm::connection::FakeRequestExecutor>,
    Arc<Service>,
    TestHost,
) {
    seed_lastfm_files(directory, &[]);
    let (lastfm, executor) =
        crate::lastfm::connection::Service::new_with_fake_executor(directory, true, false);
    let service = Service::new(directory);
    let state = test_host(
        directory,
        library,
        SpotifyLibraryState::default(),
        Arc::clone(&lastfm),
        Arc::clone(&service),
    );
    (lastfm, executor, service, state)
}

#[tokio::test]
async fn review_use_case_persists_without_waiting_for_backlog_reconciliation() {
    {
        let directory = tempfile::tempdir().unwrap();
        let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
        state.spotify_membership.set_for_test(SpotifyLibraryState {
            account_id: "spotify".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        });
        let mut session =
            LastFmImportSessionV2::new_with_defaults("user".into(), 10, ImportDefaults::default());
        aggregate_scrobbles(&mut session.rows, &[scrobble("Artist", "Album", "Song", 1)]);
        session.phase = ImportPhase::Review;
        session.spotify_account_id = Some("spotify".into());
        session.batches = build_review_batches(&session.rows);
        let id = session.rows[0].stable_id.clone();
        service.save(session).await.unwrap();

        let _blocked_reconciliation = service.reconciliation_lock.lock().await;
        let view = tokio::time::timeout(
            Duration::from_secs(5),
            review_import(
                &service,
                lastfm.as_ref(),
                &state.spotify_membership,
                &state.library,
                &|| {
                    Err::<Arc<crate::spotify_session::Provider>, _>(
                        "provider should not be needed".into(),
                    )
                },
                || Ok(true),
                ReviewBatchKey {
                    batch_id: 1,
                    artist: "Artist".into(),
                    album: "Album".into(),
                },
                ReviewAction::IgnoreAlbum,
                |sweep| {
                    assert!(!sweep);
                    42
                },
            ),
        )
        .await
        .expect("review must not wait for a backlog sweep")
        .unwrap();

        let (view, revision) = view;
        assert_eq!(revision, 42);
        assert_eq!(view.pending_review, 0);
        let reloaded = Service::new(directory.path()).snapshot().await.unwrap();
        assert_eq!(reloaded.decisions[&id].status, RowStatus::IgnoredAlbum);
        assert!(Service::new(directory.path())
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .ignored_albums
            .contains(&source_album_key("Artist", "Album")));
    }
}

#[tokio::test]
async fn count_mode_use_case_persists_session_and_reusable_mapping_default() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 10, ImportDefaults::default());
    aggregate_scrobbles(&mut session.rows, &[scrobble("Artist", "Album", "Song", 1)]);
    session.phase = ImportPhase::Review;
    session.spotify_account_id = Some("spotify".into());
    session.batches = build_review_batches(&session.rows);
    service.save(session).await.unwrap();

    let view = update_import_count_mode(
        service.as_ref(),
        lastfm.as_ref(),
        &state.spotify_membership,
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("provider should not be needed".into()),
        || Ok(true),
        "spotify:track:one",
        CountMode::Overwrite,
    )
    .await
    .unwrap();

    assert_eq!(view.phase, Some(ImportPhase::Review));
    assert_eq!(
        service.snapshot().await.unwrap().default_count_mode,
        CountMode::Overwrite
    );
    assert_eq!(
        service.export_mappings().await.mappings.default_count_mode,
        CountMode::Overwrite
    );
    tokio::time::timeout(Duration::from_secs(5), service.wait_for_queued_writes())
        .await
        .expect("queued review save should finish");
    let reloaded = Service::new(directory.path());
    assert_eq!(
        reloaded.snapshot().await.unwrap().default_count_mode,
        CountMode::Overwrite
    );
    assert_eq!(
        reloaded
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .default_count_mode,
        CountMode::Overwrite
    );
}

#[tokio::test]
async fn only_a_different_connected_account_stops_an_import() {
    let known = |id: &str, complete| SpotifyLibraryState {
        account_id: id.into(),
        complete,
        ..SpotifyLibraryState::default()
    };
    for (lastfm_user, spotify, readable) in [
        (Some("user"), known("spotify", true), true),
        (Some("user"), known("spotify", false), true),
        (Some("user"), known("", false), true),
        (None, known("spotify", true), true),
        (None, known("", false), true),
        (Some("other"), known("spotify", true), false),
        (Some("user"), known("other", false), false),
    ] {
        for phase in [ImportPhase::Review, ImportPhase::Suspended] {
            let directory = tempfile::tempdir().unwrap();
            if let Some(username) = lastfm_user {
                fs::write(
                    directory.path().join("dev-lastfm-session.json"),
                    serde_json::json!({"username": username, "key": "session"}).to_string(),
                )
                .unwrap();
            }
            let lastfm =
                crate::lastfm::connection::Service::new_for_test(directory.path(), true, false);
            assert_eq!(lastfm.state().await.username.as_deref(), lastfm_user);
            let membership = test_spotify_membership(directory.path());
            membership.set_for_test(spotify.clone());
            let service = Service::new(directory.path());
            let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
            aggregate_scrobbles(
                &mut session.rows,
                &[scrobble("Artist", "Album", "Track", 1)],
            );
            session.total_pages = Some(1);
            session.downloaded_pages = 1;
            session.phase = phase;
            service.save(session).await.unwrap();

            assert_eq!(
                ensure_import_readable(&service, &lastfm, &membership)
                    .await
                    .unwrap(),
                readable
            );
            let saved = service.snapshot().await.unwrap();
            assert_eq!(
                saved.phase,
                if readable {
                    ImportPhase::Review
                } else {
                    ImportPhase::Suspended
                },
                "{lastfm_user:?} {spotify:?}"
            );
            assert_eq!(saved.rows.len(), 1);
        }
    }
}

#[tokio::test]
async fn account_binding_resolves_provider_after_membership_gate_acquisition() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 10, ImportDefaults::default());
    session.phase = ImportPhase::Review;
    session.spotify_account_id = Some("spotify".into());
    service.save(session).await.unwrap();
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let provider = || {
        calls.fetch_add(1, Ordering::SeqCst);
        Err::<Arc<crate::spotify_session::Provider>, _>("provider resolved after gate".into())
    };

    let gate = state.spotify_membership.lock().await;
    let mut pending = Box::pin(update_import_search_terms(
        service.as_ref(),
        lastfm.as_ref(),
        &state.spotify_membership,
        &provider,
        || Ok(true),
        false,
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), &mut pending)
            .await
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    state
        .spotify_membership
        .set_for_test(SpotifyLibraryState::default());
    drop(gate);

    assert_eq!(
        pending.await.unwrap_err().message,
        "provider resolved after gate"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn collection_removal_publishes_immediately_and_survives_queued_save() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let candidate = collection_album(
        "spotify:album:album",
        "Artist",
        &[("One", "spotify:track:one")],
    );
    service
        .save(collection_session(&[collection_test_row("One")]))
        .await
        .unwrap();
    service
        .cache_collection_album("user", "spotify", 1, "Artist", candidate.clone())
        .await
        .unwrap();
    service
        .add_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            &candidate.matching.uri,
            None,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();

    let (page, _) = remove_collection_album(
        service.as_ref(),
        lastfm.as_ref(),
        &state.spotify_membership,
        &state.library,
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("provider should not be needed".into()),
        || Ok(true),
        1,
        "Artist",
        &candidate.matching.uri,
    )
    .await
    .unwrap();

    assert!(page
        .unwrap()
        .collection
        .unwrap()
        .selected_album_uris
        .is_empty());
    service.wait_for_queued_writes().await;
    assert!(Service::new(directory.path())
        .snapshot()
        .await
        .unwrap()
        .collection_album_matches[&1]
        .selected_album_uris
        .is_empty());
}

#[test]
fn remove_snapshot_is_idempotent_and_surfaces_non_directory_targets() {
    let directory = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(directory.path());

    store.remove_snapshot("missing").unwrap();

    let snapshot = store.cache_path("complete").unwrap();
    fs::create_dir_all(&snapshot).unwrap();
    fs::write(snapshot.join("page-1.json"), b"cached").unwrap();
    store.remove_snapshot("complete").unwrap();
    assert!(!snapshot.exists());
    store.remove_snapshot("complete").unwrap();

    fs::create_dir_all(store.cache_root()).unwrap();
    let not_a_directory = store.cache_path("not-a-directory").unwrap();
    fs::write(&not_a_directory, b"cached").unwrap();
    let error = store.remove_snapshot("not-a-directory").unwrap_err();
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    assert!(not_a_directory.is_file());
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_sync_state_save_finishes_disk_and_memory_publication() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let before = service.committed_sync().await;
    let hook = crate::store::SaveHook::new(false);
    service.incremental_store.arm_save(Arc::clone(&hook));
    let mutation = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .mutate_sync(|state| {
                    state.sync_problem = Some("after".into());
                    Ok(())
                })
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();

    let unrelated = tokio::spawn(async { 7 });
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(50), unrelated)
            .await
            .unwrap()
            .unwrap(),
        7
    );
    assert!(!mutation.is_finished());
    assert!(Arc::ptr_eq(&before, &service.committed_sync().await));
    assert_ne!(
        service
            .sync_snapshot()
            .await
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("after")
    );

    mutation.abort();
    hook.release();
    assert!(mutation.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if service
                .sync_snapshot()
                .await
                .sync_problem
                .as_ref()
                .map(|problem| problem.message.as_str())
                == Some("after")
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!Arc::ptr_eq(&before, &service.committed_sync().await));
    assert_ne!(
        before
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("after")
    );
    assert_eq!(
        service.incremental_store.load().unwrap(),
        service.sync_snapshot().await
    );
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_import_session_save_finishes_disk_and_memory_publication() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.phase = ImportPhase::Review;
    session.search_terms = false;
    service.save(session).await.unwrap();
    let hook = crate::store::SaveHook::new(false);
    service.store.arm_save(Arc::clone(&hook));
    let mutation = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .mutate_session(|session| {
                    let mut session = session.unwrap();
                    session.search_terms = true;
                    Ok((Some(session), ()))
                })
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    let mut hook_release = SaveHookReleaseOnDrop::new(Arc::clone(&hook));
    let reads = tokio::time::timeout(Duration::from_millis(250), async {
        let snapshot = service.snapshot().await.unwrap();
        let page = service.page_for_work(1, "Artist", "Album").await?;
        let queue = service.queue_page(0, 1).await?;
        Ok::<_, UserMessage>((snapshot, page, queue))
    })
    .await;
    hook_release.release();
    let (snapshot, _page, _queue) = reads
        .expect("resident snapshot, page, and queue reads should bypass blocked disk writes")
        .expect("resident snapshot, page, and queue reads should succeed");
    assert!(!snapshot.search_terms);

    mutation.abort();
    assert!(mutation.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        while !service.snapshot().await.unwrap().search_terms {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    service
        .set_search_terms("user", "spotify", true)
        .await
        .unwrap();
    assert!(
        ImportSessionStore::new(directory.path())
            .load()
            .unwrap()
            .unwrap()
            .search_terms
    );
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_mapping_save_finishes_disk_and_memory_publication() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let hook = crate::store::SaveHook::new(false);
    service.mappings_store.arm_save(Arc::clone(&hook));
    let mutation = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .save_mappings_for(
                    "user",
                    Some("spotify"),
                    LastFmMappings {
                        default_count_mode: CountMode::Zero,
                        ..LastFmMappings::default()
                    },
                )
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    assert_eq!(
        service.export_mappings().await.mappings.default_count_mode,
        CountMode::Sum
    );

    mutation.abort();
    hook.release();
    assert!(mutation.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        while service.export_mappings().await.mappings.default_count_mode != CountMode::Zero {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        MappingsStore::new(directory.path())
            .load()
            .unwrap()
            .mappings
            .default_count_mode,
        CountMode::Zero
    );
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_dormant_mapping_activation_finishes_disk_and_memory_publication() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let dormant = PersistedLastFmMappings {
        version: LASTFM_MAPPINGS_VERSION,
        lastfm_username: Some("user".into()),
        spotify_account_id: Some("spotify".into()),
        dormant: true,
        mappings: LastFmMappings::default(),
    };
    service.mappings_store.save(&dormant).unwrap();
    *service.mappings.lock().await = dormant;
    let hook = crate::store::SaveHook::new(false);
    service.mappings_store.arm_save(Arc::clone(&hook));
    let activation = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.mappings_for("user", Some("spotify")).await })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    assert!(service.export_mappings().await.dormant);

    activation.abort();
    hook.release();
    assert!(activation.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(1), async {
        while service.export_mappings().await.dormant {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!MappingsStore::new(directory.path()).load().unwrap().dormant);
}

#[tokio::test]
async fn stale_incremental_runner_cannot_replace_the_connected_account() {
    let directory = tempfile::tempdir().unwrap();
    let (_, executor, service, state) =
        test_app_state_with_lastfm_executor(directory.path(), Library::new());
    service
        .mutate_sync(|s| {
            s.lastfm_username = Some("user".into());
            s.synced_through = Some(10);
            s.backlog.push(event("Artist", "Album", "Title", 9));
            Ok(())
        })
        .await
        .unwrap();
    let before = service.sync_snapshot().await;
    let error = run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "stale-user",
    )
    .await
    .unwrap_err();
    assert!(error.message.contains("account changed"));
    assert_eq!(service.incremental_store.load().unwrap(), before);
    assert!(executor.requests().is_empty());
}

#[tokio::test]
async fn incremental_account_switch_keeps_old_identity_when_cache_cleanup_fails() {
    let directory = tempfile::tempdir().unwrap();
    let (_lastfm, _executor, service, state) =
        test_app_state_with_lastfm_executor(directory.path(), Library::new());
    let cache_id = incremental_cache_id("old-user", 10, 20);
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("old-user".into());
            sync.synced_through = Some(10);
            sync.active = Some(IncrementalRange {
                cache_id: cache_id.clone(),
                from: 10,
                to: 20,
                next_page: 1,
                ..IncrementalRange::default()
            });
            Ok(())
        })
        .await
        .unwrap();
    let before = service.sync_snapshot().await;
    fs::create_dir_all(service.store.cache_root()).unwrap();
    fs::write(
        service.store.cache_path(&cache_id).unwrap(),
        b"not a directory",
    )
    .unwrap();

    let error = run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "user",
    )
    .await
    .unwrap_err();

    assert!(error
        .message
        .contains("Could not remove the previous Last.fm account cache"));
    assert_eq!(service.sync_snapshot().await, before);
    assert_eq!(Service::new(directory.path()).sync_snapshot().await, before);
}

#[tokio::test]
async fn three_remote_plays_and_one_local_receipt_publish_plus_three_once_without_review() {
    let directory = tempfile::tempdir().unwrap();
    let accepted = receipt(("Artist", "Album", "Song"), ("Artist", "Album", "Song"), 12);
    let (lastfm, service, state) = test_app_state(
        directory.path(),
        library_with_count(100),
        std::slice::from_ref(&accepted),
    );
    service
        .save_mappings_for(
            "user",
            None,
            LastFmMappings {
                track_mappings: BTreeMap::from([(
                    source_id("Artist", "Album", "Song"),
                    "spotify:track:one".into(),
                )]),
                ..LastFmMappings::default()
            },
        )
        .await
        .unwrap();
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.synced_through = Some(10);
            sync.active = Some(IncrementalRange {
                from: 10,
                to: 20,
                query_from: 9,
                query_to: 21,
                cache_id: incremental_cache_id("user", 10, 20),
                next_page: 1,
                total_pages: Some(1),
                ..IncrementalRange::default()
            });
            Ok(())
        })
        .await
        .unwrap();
    service
        .checkpoint_incremental_page(
            "user",
            1,
            parsed_page(
                1,
                1,
                vec![
                    scrobble("Artist", "Album", "Song", 11),
                    scrobble("Artist", "Album", "Song", 12),
                    scrobble("Artist", "Album", "Song", 14),
                    scrobble("ARTIST", "Album", "Song", 13),
                ],
            ),
        )
        .await
        .unwrap();

    let mut changes = state.library.subscribe();
    let before = changes.current();
    apply_completed_incremental_range(
        &state.library,
        &state.lastfm,
        &state.spotify_membership,
        &service,
        "user",
    )
    .await
    .unwrap();

    let after = changes.current();
    assert_ne!(before, after);
    assert!(!service.has_session().await);
    assert!(!directory.path().join("lastfm-import.json").exists());
    let restarted = Service::new(directory.path());
    apply_completed_incremental_range(
        &state.library,
        &state.lastfm,
        &state.spotify_membership,
        &restarted,
        "user",
    )
    .await
    .unwrap();
    assert_eq!(changes.current(), after);
    assert_eq!(restarted.sync_snapshot().await.synced_through, Some(20));
    let snapshot = state.library.read_snapshot();
    assert_eq!(snapshot.tracks()[0].play_count, 103);
    assert_eq!(snapshot.tracks()[0].last_played_at, Some(14));
    let sync = service.sync_snapshot().await;
    assert_eq!(sync.synced_through, Some(20));
    assert!(sync.active.is_none());
    assert!(sync.journal.is_none());
    assert!(sync.backlog.is_empty());
    assert!(lastfm.accepted_receipts().await.is_empty());
    let ledger: Value =
        serde_json::from_slice(&fs::read(directory.path().join("lastfm-scrobbles.json")).unwrap())
            .unwrap();
    assert!(ledger["accepted"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn backlog_mapping_sweep_checks_both_owners_before_applying_counts() {
    for (user, account, expected) in [
        ("other", "spotify", 100),
        ("user", "other", 100),
        ("user", "spotify", 103),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (_, service, state) = test_app_state(dir.path(), library_with_count(100), &[]);
        service
            .save_mappings_for(
                "user",
                Some("spotify"),
                LastFmMappings {
                    track_mappings: BTreeMap::from([(
                        source_id("Artist", "Album", "Song"),
                        "spotify:track:one".into(),
                    )]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        service
            .mutate_sync(|sync| {
                sync.lastfm_username = Some(user.into());
                sync.spotify_account_id = Some(account.into());
                sync.backlog = (1..=3)
                    .map(|n| event("Artist", "Album", "Song", n))
                    .collect();
                Ok(())
            })
            .await
            .unwrap();
        for _ in 0..2 {
            service
                .sweep_backlog_with_mappings(&state.library, "user", "spotify")
                .await
                .unwrap();
            assert_eq!(
                state.library.read_snapshot().tracks()[0].play_count,
                expected,
                "{user}/{account}"
            );
            assert_eq!(
                service.committed_sync().await.backlog.len(),
                if expected == 100 { 3 } else { 0 }
            );
            assert!(!service.has_session().await);
        }
    }
}

#[tokio::test]
#[ignore = "release timing from complete page cache through durable sync"]
async fn audit_incremental_transaction() {
    for (tracks, plays) in [(10_000usize, 0u64), (50_000, 0), (10_000, 3), (50_000, 3)] {
        let directory = tempfile::tempdir().unwrap();
        let mut library = library_with_count(100);
        library.add_all((1..tracks).map(|i| retune_core::model::NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Track {i}"),
            source: SourceId::Music,
            ..Default::default()
        }));
        use crate::store::{FsOverlayStore, OverlayStore};
        let store = FsOverlayStore::new(directory.path());
        let start = std::time::Instant::now();
        store.save(&library).unwrap();
        let save = start.elapsed().as_nanos();
        let bytes = fs::metadata(directory.path().join("library.json"))
            .unwrap()
            .len();
        let prior = crate::store::LibraryState::new(library, store.clone());
        assert!(prior.record_play("spotify:track:500", 5).unwrap());
        drop(prior);
        let start = std::time::Instant::now();
        let files = crate::startup::load(directory.path(), Default::default()).unwrap();
        let load = start.elapsed().as_nanos();
        let (_, service, mut state) = test_app_state(directory.path(), Library::new(), &[]);
        state.library = crate::store::LibraryState::from_checkpoint(
            files.library,
            store.clone(),
            service.restore_mutations(),
            files.fingerprints,
        );
        assert_eq!(state.library.read_snapshot().tracks()[500].play_count, 1);
        eprintln!(
            "RESTART tracks={tracks} plays={plays} save_ns={save} load_ns={load} bytes={bytes}"
        );
        service
            .save_mappings_for(
                "user",
                None,
                LastFmMappings {
                    track_mappings: BTreeMap::from([(
                        source_id("Artist", "Album", "Song"),
                        "spotify:track:one".into(),
                    )]),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let mut times = Vec::new();
        for n in 1..=12u64 {
            let from = n * 10;
            let to = from + 10;
            service
                .mutate_sync(|sync| {
                    sync.lastfm_username = Some("user".into());
                    sync.synced_through = Some(from);
                    sync.active = Some(IncrementalRange {
                        from,
                        to,
                        query_from: from - 1,
                        query_to: to + 1,
                        cache_id: incremental_cache_id("user", from, to),
                        next_page: 1,
                        total_pages: Some(1),
                        ..Default::default()
                    });
                    Ok(())
                })
                .await
                .unwrap();
            service
                .checkpoint_incremental_page(
                    "user",
                    1,
                    parsed_page(
                        1,
                        1,
                        (0..plays)
                            .map(|i| scrobble("Artist", "Album", "Song", from + i))
                            .collect(),
                    ),
                )
                .await
                .unwrap();
            let start = std::time::Instant::now();
            apply_completed_incremental_range(
                &state.library,
                &state.lastfm,
                &state.spotify_membership,
                &service,
                "user",
            )
            .await
            .unwrap();
            times.push(start.elapsed().as_nanos());
            assert_eq!(
                state.library.read_snapshot().tracks()[0].play_count,
                100 + (n * plays) as u32
            );
            let saved = service.incremental_store.load().unwrap();
            assert_eq!(saved.synced_through, Some(to));
            assert!(saved.journal.is_none() && saved.active.is_none() && saved.backlog.is_empty());
            assert!(!service.has_session().await);
        }
        assert_eq!(store.load().unwrap().unwrap(), state.library.snapshot());
        let cold = times.remove(0);
        times.sort_unstable();
        eprintln!(
            "RANGE_TX cold_ns={cold} tracks={tracks} plays={plays} median_ns={}",
            times[5]
        );
    }
}

async fn recover_persisted_journal(library: Library) -> (Library, Value) {
    let directory = tempfile::tempdir().unwrap();
    let accepted = receipt(("Artist", "Album", "Song"), ("Artist", "Album", "Song"), 20);
    let (lastfm, service, state) =
        test_app_state(directory.path(), library, std::slice::from_ref(&accepted));
    let before = library_with_count(100);
    let mut after = before.clone();
    apply_incremental_updates(
        &mut after,
        &BTreeMap::from([(String::from("spotify:track:one"), 1)]),
        &BTreeMap::from([(String::from("spotify:track:one"), 19)]),
    );
    let backlog_before = vec![event("Artist", "Album", "Song", 10)];
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.synced_through = Some(10);
            sync.active = Some(IncrementalRange {
                from: 10,
                to: 20,
                cache_id: incremental_cache_id("user", 10, 20),
                next_page: 0,
                ..IncrementalRange::default()
            });
            sync.backlog = backlog_before.clone();
            sync.journal = Some(LastFmApplicationJournal {
                library: crate::lastfm::LibraryTransition::Full {
                    before_library: before.clone(),
                    after_library: after.clone(),
                },
                checkpoint_before: Some(10),
                checkpoint_after: Some(20),
                backlog_before,
                backlog_after: Vec::new(),
                consumed_receipts: vec![accepted],
            });
            Ok(())
        })
        .await
        .unwrap();

    recover_pending_incremental_journal(
        &state.library,
        &state.lastfm,
        &state.spotify_membership,
        &service,
    )
    .await
    .unwrap();
    let sync = service.sync_snapshot().await;
    assert_eq!(sync.synced_through, Some(20));
    assert!(sync.active.is_none());
    assert!(sync.journal.is_none());
    assert!(sync.backlog.is_empty());
    assert!(lastfm.accepted_receipts().await.is_empty());

    recover_pending_incremental_journal(
        &state.library,
        &state.lastfm,
        &state.spotify_membership,
        &service,
    )
    .await
    .unwrap();
    let ledger: Value =
        serde_json::from_slice(&fs::read(directory.path().join("lastfm-scrobbles.json")).unwrap())
            .unwrap();
    let library = state.library.lock().unwrap().clone();
    (library, ledger)
}

#[tokio::test]
async fn recover_pending_incremental_journal_applies_library_before_exactly_once() {
    let (library, ledger) = recover_persisted_journal(library_with_count(100)).await;
    assert_eq!(library.tracks()[0].play_count, 101);
    assert!(ledger["accepted"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn recover_pending_incremental_journal_finalizes_library_after_exactly_once() {
    let mut after = library_with_count(100);
    apply_incremental_updates(
        &mut after,
        &BTreeMap::from([(String::from("spotify:track:one"), 1)]),
        &BTreeMap::from([(String::from("spotify:track:one"), 19)]),
    );
    let (library, ledger) = recover_persisted_journal(after).await;
    assert_eq!(library.tracks()[0].play_count, 101);
    assert!(ledger["accepted"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn incremental_pro_requirement_keeps_the_checkpoint_and_scrobbling_session() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, executor, service, state) =
        test_app_state_with_lastfm_executor(directory.path(), Library::new());
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.synced_through = Some(100);
            Ok(())
        })
        .await
        .unwrap();
    executor.queue_json(serde_json::json!({"error":33, "message":"Pro Required"}));
    let error = run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "user",
    )
    .await
    .unwrap_err();
    assert!(error.message.contains("Pro subscription") && error.message.contains("API key"));
    let sync = service.sync_snapshot().await;
    assert_eq!(sync.synced_through, Some(100));
    assert_eq!(sync.active.unwrap().from, 100);
    assert_eq!(executor.requests().len(), 1);
    assert!(lastfm.state().await.connected);
}

#[tokio::test]
#[ignore = "release sync with fake Last.fm responses and durable stores"]
async fn audit_incremental_download() {
    for case in ["activate", "empty", "resume"] {
        let mut times = vec![];
        for _ in 0..12 {
            let directory = tempfile::tempdir().unwrap();
            let (_, executor, service, state) =
                test_app_state_with_lastfm_executor(directory.path(), Library::new());
            let from = crate::unix_now() - 1000;
            if case != "activate" {
                service
                    .mutate_sync(|s| {
                        s.lastfm_username = Some("user".into());
                        s.synced_through = Some(from);
                        if case == "resume" {
                            s.active = Some(IncrementalRange {
                                from,
                                to: from + 100,
                                query_from: from - 1,
                                query_to: from + 101,
                                cache_id: incremental_cache_id("user", from, from + 100),
                                next_page: 1,
                                total_pages: Some(1),
                                ..Default::default()
                            });
                        }
                        Ok(())
                    })
                    .await
                    .unwrap();
                executor.queue_json(recent_tracks_response(1, 1, serde_json::json!([])));
            }
            let start = std::time::Instant::now();
            run_incremental_sync(
                &state.library,
                &state.spotify_membership,
                &state.lastfm,
                &service,
                "user",
            )
            .await
            .unwrap();
            times.push(start.elapsed().as_nanos());
            let saved = service.incremental_store.load().unwrap();
            assert_eq!(saved.lastfm_username.as_deref(), Some("user"));
            assert!(
                saved.synced_through.unwrap() > from
                    && saved.active.is_none()
                    && saved.journal.is_none()
            );
            assert_eq!(executor.requests().len(), usize::from(case != "activate"));
            if case == "resume" {
                assert_eq!(saved.synced_through, Some(from + 100));
            }
        }
        times.remove(0);
        times.sort_unstable();
        eprintln!("DOWNLOAD_TX case={case} median_ns={}", times[5]);
    }
}

#[tokio::test]
async fn incremental_runner_activates_at_now_then_downloads_padded_range_without_spotify() {
    let directory = tempfile::tempdir().unwrap();
    let (_lastfm, executor, service, state) =
        test_app_state_with_lastfm_executor(directory.path(), Library::new());

    run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "user",
    )
    .await
    .unwrap();
    let first = service.sync_snapshot().await;
    assert!(first.synced_through.is_some());
    assert_eq!(first.last_synced_at, first.synced_through);
    assert!(executor.requests().is_empty());

    let from = crate::unix_now().saturating_sub(1000);
    service
        .mutate_sync(|sync| {
            sync.synced_through = Some(from);
            sync.last_synced_at = None;
            sync.active = None;
            Ok(())
        })
        .await
        .unwrap();
    let empty_page = recent_tracks_response(1, 1, serde_json::json!([]));
    executor.queue_json(empty_page);

    run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "user",
    )
    .await
    .unwrap();

    let requests = executor.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests.iter().all(|params| {
        params
            .iter()
            .any(|(key, value)| key == "method" && value == "user.getRecentTracks")
    }));
    for params in &requests {
        assert_eq!(
            params.iter().find(|(key, _)| key == "from").unwrap().1,
            (from - 1).to_string()
        );
    }
    let query_to = requests[0]
        .iter()
        .find(|(key, _)| key == "to")
        .unwrap()
        .1
        .parse::<u64>()
        .unwrap();
    assert!(requests.iter().all(|params| {
        params.iter().find(|(key, _)| key == "to").unwrap().1 == query_to.to_string()
    }));
    assert!(query_to - 1 <= crate::lastfm::reconciliation::settled_through(crate::unix_now()));
    let final_state = service.sync_snapshot().await;
    assert_eq!(final_state.synced_through, Some(query_to - 1));
    assert!(final_state.active.is_none());
}

#[tokio::test]
async fn restored_mappings_activate_only_for_the_exact_backup_identities() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let imported = PersistedLastFmMappings {
        version: LASTFM_MAPPINGS_VERSION,
        lastfm_username: Some("user".into()),
        spotify_account_id: Some("spotify-a".into()),
        dormant: false,
        mappings: LastFmMappings {
            track_mappings: BTreeMap::from([(
                source_id("Artist", "Album", "Song"),
                "spotify:track:one".into(),
            )]),
            ..LastFmMappings::default()
        },
    };
    {
        let mut guard = service.begin_mappings_restore().await.unwrap();
        let mappings = normalize_restored_mappings(imported).unwrap();
        crate::lastfm::storage::save_mappings_for_recovery(directory.path(), &mappings).unwrap();
        guard.install_recovered(mappings);
    }

    assert!(service
        .mappings_for("other", Some("spotify-a"))
        .await
        .unwrap()
        .track_mappings
        .is_empty());
    assert!(service
        .mappings_for("user", Some("spotify-b"))
        .await
        .unwrap()
        .track_mappings
        .is_empty());
    assert!(service.export_mappings().await.dormant);

    let active = service
        .mappings_for("user", Some("spotify-a"))
        .await
        .unwrap();
    let source_key = source_id("Artist", "Album", "Song");
    assert_eq!(active.track_mappings[&source_key], "spotify:track:one");
    assert!(!service.export_mappings().await.dormant);
    assert_eq!(
        service.mappings_for("user", Some("spotify-a")).await,
        Ok(active)
    );
}

#[test]
fn reconciliation_receipts_are_matched_and_consumed_as_a_multiset() {
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([(
            source_id("Artist", "Album", "Song"),
            "spotify:track:one".into(),
        )]),
        ..LastFmMappings::default()
    };
    let events = vec![event("Artist", "Album", "Song", 10); 2];
    let one = reconcile_incremental(
        &events,
        &[receipt(
            ("Corrected", "Album", "Song"),
            ("Artist", "Album", "Song"),
            10,
        )],
        &mappings,
        &BTreeSet::from(["spotify:track:one".into()]),
        0,
        20,
    );
    assert_eq!(one.increments["spotify:track:one"], 1);
    assert_eq!(one.consumed_receipts.len(), 1);

    let two = reconcile_incremental(
        &events,
        &[
            receipt(
                ("Corrected", "Album", "Song"),
                ("Artist", "Album", "Song"),
                10,
            ),
            receipt(
                ("Corrected", "Album", "Song"),
                ("Artist", "Album", "Song"),
                10,
            ),
        ],
        &mappings,
        &BTreeSet::from(["spotify:track:one".into()]),
        0,
        20,
    );
    assert!(two.increments.is_empty());
    assert_eq!(two.consumed_receipts.len(), 2);
}

#[test]
fn reconciliation_matches_corrected_and_submitted_metadata() {
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([(
            source_id("Artist", "Album", "Song"),
            "spotify:track:one".into(),
        )]),
        ..LastFmMappings::default()
    };
    let result = reconcile_incremental(
        &[ExternalScrobble {
            artist: "Corrected Artist".into(),
            album: "Corrected Album".into(),
            track: "Corrected Song".into(),
            timestamp: 10,
            submitted: Some(ScrobbleMetadata {
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Song".into(),
            }),
        }],
        &[receipt(
            ("Corrected Artist", "Corrected Album", "Corrected Song"),
            ("Artist", "Album", "Song"),
            10,
        )],
        &mappings,
        &BTreeSet::from(["spotify:track:one".into()]),
        0,
        20,
    );
    assert!(result.increments.is_empty());
    assert_eq!(result.consumed_receipts.len(), 1);
}

#[test]
fn reconciliation_prefers_track_mapping_and_sums_aliases() {
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([
            (
                source_id("Artist", "Album", "Song"),
                "spotify:track:explicit".into(),
            ),
            (
                source_id("Artist", "Album", "Song (Live)"),
                "spotify:track:shared".into(),
            ),
        ]),
        album_mappings: BTreeMap::from([(
            source_album_key("Artist", "Album"),
            LastFmAlbumMapping {
                spotify_album_uri: "spotify:album:one".into(),
                track_uris_by_name: BTreeMap::from([(
                    normalize_for_match("Song"),
                    "spotify:track:album".into(),
                )]),
            },
        )]),
        ..LastFmMappings::default()
    };
    let result = reconcile_incremental(
        &[
            event("Artist", "Album", "Song", 10),
            event("Artist", "Album", "Song (Live)", 20),
            event("Artist", "Album", "Song (Live)", 30),
        ],
        &[],
        &mappings,
        &BTreeSet::from([
            "spotify:track:explicit".into(),
            "spotify:track:shared".into(),
        ]),
        0,
        40,
    );
    assert_eq!(result.increments["spotify:track:explicit"], 1);
    assert_eq!(result.increments["spotify:track:shared"], 2);
    assert_eq!(result.latest["spotify:track:shared"], 30);

    let album_only = LastFmMappings {
        album_mappings: mappings.album_mappings.clone(),
        ..LastFmMappings::default()
    };
    let album_result = reconcile_incremental(
        &[event("Artist", "Album", "Song", 10)],
        &[],
        &album_only,
        &BTreeSet::from(["spotify:track:album".into()]),
        0,
        20,
    );
    assert_eq!(album_result.increments["spotify:track:album"], 1);
}

#[test]
fn reconciliation_ignores_and_unresolved_targets_are_independent() {
    let known = source_id("Known", "Album", "Song");
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([
            (known, "spotify:track:known".into()),
            (
                source_id("Unavailable", "Album", "Song"),
                "spotify:track:unavailable".into(),
            ),
        ]),
        ignored_albums: BTreeSet::from([source_album_key("Album ignored", "Album")]),
        ignored_artists: BTreeSet::from([normalize_for_match("Artist ignored")]),
        ..LastFmMappings::default()
    };
    let result = reconcile_incremental(
        &[
            event("Known", "Album", "Song", 10),
            event("Missing", "Album", "Song", 11),
            event("Unavailable", "Album", "Song", 11),
            event("Ignored", "Album", "Song", 12),
            event("Ignored", "Album", "Song", 12),
            event("Album ignored", "Album", "Song", 13),
            event("Artist ignored", "Other", "Song", 14),
            event("Known", "Album", "Song", 99),
        ],
        &[],
        &mappings,
        &BTreeSet::from(["spotify:track:known".into()]),
        0,
        50,
    );
    assert_eq!(result.increments["spotify:track:known"], 1);
    assert_eq!(
        result.unresolved,
        vec![
            event("Missing", "Album", "Song", 11),
            event("Unavailable", "Album", "Song", 11),
            event("Ignored", "Album", "Song", 12),
            event("Ignored", "Album", "Song", 12),
        ]
    );
    assert!(
        reconcile_incremental(&[], &[], &mappings, &BTreeSet::new(), 0, 100,)
            .increments
            .is_empty()
    );
}

#[test]
fn reconciliation_reprocessing_a_committed_window_is_a_no_op() {
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([(
            source_id("Artist", "Album", "Song"),
            "spotify:track:one".into(),
        )]),
        ..LastFmMappings::default()
    };
    let result = reconcile_incremental(
        &[event("Artist", "Album", "Song", 10)],
        &[],
        &mappings,
        &BTreeSet::from(["spotify:track:one".into()]),
        20,
        30,
    );
    assert!(result.increments.is_empty());
    assert!(result.latest.is_empty());
    assert!(result.unresolved.is_empty());
}

#[tokio::test]
async fn source_page_window_overlaps_fetches_and_checkpoints_in_descending_order() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 100, None).await.unwrap();
    service.set_metadata(4, 4).await.unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let completed = Arc::new(Mutex::new(Vec::new()));
    let releases = Arc::new(
        (0..5)
            .map(|_| Arc::new(tokio::sync::Notify::new()))
            .collect::<Vec<_>>(),
    );
    let fetch = {
        let barrier = Arc::clone(&barrier);
        let started = Arc::clone(&started);
        let completed = Arc::clone(&completed);
        let releases = Arc::clone(&releases);
        move |page| {
            let barrier = Arc::clone(&barrier);
            let started = Arc::clone(&started);
            let completed = Arc::clone(&completed);
            let release = Arc::clone(&releases[page as usize]);
            async move {
                started.fetch_add(1, Ordering::SeqCst);
                barrier.wait().await;
                release.notified().await;
                completed.lock().await.push(page);
                Ok(parsed_page(
                    page,
                    4,
                    vec![scrobble("Artist", "Album", "Track", page as u64)],
                ))
            }
        }
    };

    let runner = tokio::spawn(download_page_window(Arc::clone(&service), 4, 4, fetch));
    while started.load(Ordering::SeqCst) < 4 {
        tokio::task::yield_now().await;
    }
    assert_eq!(started.load(Ordering::SeqCst), 4);

    for (index, page) in [1_u32, 2, 3, 4].into_iter().enumerate() {
        releases[page as usize].notify_one();
        loop {
            if completed.lock().await.len() > index {
                break;
            }
            tokio::task::yield_now().await;
        }
    }

    assert_eq!(completed.lock().await.as_slice(), &[1, 2, 3, 4]);
    assert!(matches!(
        runner.await.unwrap().unwrap(),
        SourceWindowOutcome::Complete(pages) if pages == vec![4, 3, 2, 1]
    ));
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.downloaded_pages, 4);
    assert_eq!(session.next_page, 0);
    assert_eq!(session.phase, ImportPhase::Aggregating);
}

#[tokio::test]
async fn source_page_window_keeps_only_the_contiguous_prefix_and_resumes_at_failure() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 100, None).await.unwrap();
    service.set_metadata(4, 4).await.unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let requested = Arc::new(Mutex::new(Vec::new()));
    let error = download_page_window(Arc::clone(&service), 4, 4, {
        let barrier = Arc::clone(&barrier);
        let requested = Arc::clone(&requested);
        move |page| {
            let barrier = Arc::clone(&barrier);
            let requested = Arc::clone(&requested);
            async move {
                requested.lock().await.push(page);
                barrier.wait().await;
                if page == 3 {
                    Err(FetchFailure::Permanent("failed page 3".into()))
                } else {
                    Ok(parsed_page(
                        page,
                        4,
                        vec![scrobble("Artist", "Album", "Track", page as u64)],
                    ))
                }
            }
        }
    })
    .await
    .unwrap_err();

    assert_eq!(error.message, "failed page 3");
    assert_eq!(
        requested
            .lock()
            .await
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([1, 2, 3, 4])
    );
    let partial = service.snapshot().await.unwrap();
    assert_eq!(partial.downloaded_pages, 1);
    assert_eq!(partial.next_page, 3);
    assert_eq!(partial.phase, ImportPhase::Downloading);
    assert_eq!(source_runner_step(&partial), SourceRunnerStep::Page(3));
    let manifest = service.store.read_manifest(&partial).unwrap().unwrap();
    assert_eq!(manifest.pages.keys().copied().collect::<Vec<_>>(), vec![4]);

    let resumed = download_page_window(
        Arc::clone(&service),
        partial.next_page,
        4,
        move |page| async move {
            Ok(parsed_page(
                page,
                4,
                vec![scrobble("Artist", "Album", "Track", page as u64)],
            ))
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        resumed,
        SourceWindowOutcome::Complete(pages) if pages == vec![3, 2, 1]
    ));
}

#[tokio::test]
async fn source_page_window_retryable_failure_preserves_prefix_and_retry_owner() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 100, None).await.unwrap();
    service.set_metadata(4, 4).await.unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let outcome = download_page_window(Arc::clone(&service), 4, 4, {
        let barrier = Arc::clone(&barrier);
        move |page| {
            let barrier = Arc::clone(&barrier);
            async move {
                barrier.wait().await;
                if page == 3 {
                    Err(FetchFailure::Retryable("rate limited page 3".into()))
                } else {
                    Ok(parsed_page(
                        page,
                        4,
                        vec![scrobble("Artist", "Album", "Track", page as u64)],
                    ))
                }
            }
        }
    })
    .await
    .unwrap();

    assert!(matches!(outcome, SourceWindowOutcome::Retryable));
    let partial = service.snapshot().await.unwrap();
    assert_eq!(partial.downloaded_pages, 1);
    assert_eq!(partial.next_page, 3);
    assert_eq!(source_runner_step(&partial), SourceRunnerStep::Page(3));
    assert_eq!(source_page_window(partial.next_page, 4), vec![3, 2, 1]);
    assert_eq!(
        partial.retryable_error,
        Some(RetryableError {
            problem: "rate limited page 3".into(),
            attempt: 1,
            retryable: true,
        })
    );
    let manifest = service.store.read_manifest(&partial).unwrap().unwrap();
    assert_eq!(manifest.pages.keys().copied().collect::<Vec<_>>(), vec![4]);
}

#[tokio::test]
async fn incremental_outer_retry_is_woken_by_lastfm_lifecycle_change() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, executor) =
        crate::lastfm::connection::Service::new_with_fake_executor(directory.path(), true, true);
    executor.queue_json(serde_json::json!({"token": "pending"}));
    lastfm.connect().await.unwrap();
    executor.queue_json(serde_json::json!({
        "session": {"name": "user", "key": "session"}
    }));
    lastfm.finish().await.unwrap();
    let service = Service::new(directory.path());
    let retry = {
        let lastfm = Arc::clone(&lastfm);
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            crate::lastfm::download::wait_for_retry(
                service.as_ref(),
                &super::source::LastFmPageSource {
                    lastfm,
                    delay: Duration::from_secs(300),
                },
                "user",
                "temporary error".into(),
            )
            .await
        })
    };
    while service.sync_snapshot().await.sync_problem.is_none() {
        tokio::task::yield_now().await;
    }

    lastfm.disconnect().await.unwrap();

    let error = tokio::time::timeout(Duration::from_secs(1), retry)
        .await
        .expect("disconnect must wake the incremental outer retry")
        .unwrap()
        .unwrap_err();
    assert!(error.message.contains("disconnected"));
}

#[tokio::test]
async fn incremental_cache_resumes_and_filters_the_padded_query_window() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .mutate_sync(|state| {
            state.lastfm_username = Some("user".into());
            state.synced_through = Some(10);
            state.active = Some(IncrementalRange {
                from: 10,
                to: 20,
                query_from: 9,
                query_to: 21,
                cache_id: incremental_cache_id("user", 10, 20),
                next_page: 2,
                total_pages: Some(2),
                downloaded_pages: 0,
                total_scrobbles: 6,
            });
            Ok(())
        })
        .await
        .unwrap();

    let page = parsed_page(
        1,
        2,
        vec![
            scrobble("Artist", "Album", "Before", 8),
            scrobble("Artist", "Album", "Inside", 11),
            scrobble("Artist", "Album", "After", 20),
        ],
    );
    assert!(service
        .checkpoint_incremental_page("user", 1, page.clone())
        .await
        .is_err());
    assert!(service
        .store
        .read_manifest(&incremental_cache_session(&service.sync_snapshot().await, "user").unwrap())
        .unwrap()
        .is_none());

    service
        .checkpoint_incremental_page(
            "user",
            2,
            parsed_page(
                2,
                2,
                vec![
                    scrobble("Artist", "Album", "Before", 9),
                    scrobble("Artist", "Album", "Inside", 10),
                    scrobble("Artist", "Album", "After", 21),
                ],
            ),
        )
        .await
        .unwrap();
    assert_eq!(service.sync_snapshot().await.active.unwrap().next_page, 1);
    service
        .checkpoint_incremental_page("user", 1, page)
        .await
        .unwrap();

    let events = crate::lastfm::transaction::read_incremental_events(
        &service.store,
        &service.sync_snapshot().await,
        "user",
    )
    .await
    .unwrap();
    assert_eq!(
        events
            .iter()
            .map(|event| event.timestamp)
            .collect::<Vec<_>>(),
        vec![10, 11]
    );
    let cache_id = service.sync_snapshot().await.active.unwrap().cache_id;
    service.store.remove_snapshot(&cache_id).unwrap();
    service
        .mutate_sync(|state| {
            state.active = None;
            state.synced_through = Some(20);
            Ok(())
        })
        .await
        .unwrap();
    assert!(crate::lastfm::transaction::read_incremental_events(
        &service.store,
        &service.sync_snapshot().await,
        "user"
    )
    .await
    .unwrap()
    .is_empty());
}

#[tokio::test]
async fn backlog_rehydration_rebuilds_incremental_rows_without_double_counting() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let backlog = vec![event("Artist", "Album", "Song", 10); 2];
    service
        .mutate_sync(|state| {
            state.lastfm_username = Some("user".into());
            state.backlog = backlog.clone();
            Ok(())
        })
        .await
        .unwrap();

    service
        .sync_backlog_into_review("user", None)
        .await
        .unwrap();
    let first = service.snapshot().await.unwrap();
    assert_eq!(first.rows[0].play_count, 2);
    assert!(first.spotify_account_id.is_none());
    service
        .mutate_sync(|sync| {
            sync.spotify_account_id = Some("spotify".into());
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    let second = service.snapshot().await.unwrap();
    assert_eq!(second.rows[0].play_count, 2);
    assert_eq!(second.spotify_account_id.as_deref(), Some("spotify"));
    assert_eq!(Service::new(dir.path()).snapshot().await.unwrap(), second);
    service
        .mutate_sync(|state| {
            state.backlog[1].timestamp = 99;
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    assert_eq!(service.snapshot().await.unwrap().rows[0].latest, 99);
    service
        .mutate_sync(|state| {
            state.backlog.clear();
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    assert!(service.snapshot().await.unwrap().rows.is_empty());
}

#[tokio::test]
async fn structural_backlog_layout_survives_removal_readdition_and_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    let track = event("Artist", "Release", "First", 10);
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.backlog = vec![track.clone()];
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    let mut base = service.snapshot().await.unwrap();
    let id = base.rows[0].stable_id.clone();
    base.archived_source_ids.insert(id.clone());
    base.decisions.insert(
        id.clone(),
        RowDecision {
            status: RowStatus::Skipped,
        },
    );
    base.page_options
        .insert("batch:1".into(), PageOptions::default());
    base.collection_album_matches.insert(1, Default::default());
    // Make the immutable portion large enough to take the layout path.
    for i in 0..200 {
        base.count_modes
            .insert(format!("spotify:track:{i}"), CountMode::Sum);
    }
    service.save(base.clone()).await.unwrap();
    let file = dir.path().join("lastfm-import.json");
    let original = fs::read(&file).unwrap();
    let layout = dir.path().join("lastfm-import-layout.json");
    let other = event("Artist", "Release", "Second", 11);
    for backlog in [
        vec![track.clone(), other.clone()],
        vec![other.clone()],
        vec![track, other],
    ] {
        service
            .mutate_sync(|sync| {
                sync.backlog = backlog;
                Ok(())
            })
            .await
            .unwrap();
        service
            .sync_backlog_into_review("user", Some("spotify"))
            .await
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        assert!(layout.is_file());
        let expected = service.snapshot().await.unwrap();
        assert_eq!(
            ImportSessionStore::new(dir.path()).load().unwrap().unwrap(),
            expected
        );
        assert!(expected.archived_source_ids.is_empty());
        assert!(expected.page_options.is_empty());
        assert!(expected.collection_album_matches.is_empty());
    }
    let expected = service.snapshot().await.unwrap();
    assert!(expected.decisions.is_empty());
    let startup = Service::new_unhydrated_with_restore_state(
        dir.path(),
        Arc::new(crate::restore_latch::RestoreMutationState::default()),
    );
    startup.set_importer_window_open(true);
    startup.hydrate().await.unwrap();
    assert_eq!(startup.snapshot().await.unwrap(), expected);
    startup.close_importer_window_and_park().await.unwrap();
    startup.set_importer_window_open(true);
    assert_eq!(startup.snapshot().await.unwrap(), expected);
    let stale = fs::read(&layout).unwrap();
    for corrupt in ["missing", "duplicate", "unknown", "duplicate row"] {
        let mut record: serde_json::Value = serde_json::from_slice(&stale).unwrap();
        let body = &mut record["layout"];
        match corrupt {
            "missing" => body["batches"] = serde_json::json!([]),
            "duplicate" => {
                body["batches"][0]["sourceIds"][1] = body["batches"][0]["sourceIds"][0].clone()
            }
            "unknown" => body["batches"][0]["sourceIds"][0] = serde_json::json!("missing"),
            _ => body["rows"][1] = body["rows"][0].clone(),
        }
        fs::write(&layout, serde_json::to_vec(&record).unwrap()).unwrap();
        let mut problems = Vec::new();
        let loaded = ImportSessionStore::new(dir.path())
            .load_reporting(&mut problems)
            .unwrap()
            .unwrap();
        assert_eq!(loaded, base, "{corrupt}");
        assert_eq!(problems.len(), 1, "{corrupt}");
        assert!(!layout.exists());
    }
    fs::write(&layout, &stale).unwrap();
    // A failed replacement must preserve the prior durable and live layouts.
    service
        .mutate_sync(|sync| {
            sync.backlog.push(event("Artist", "Release", "Third", 12));
            Ok(())
        })
        .await
        .unwrap();
    let hook = crate::store::SaveHook::new(true);
    service.store.arm_save(Arc::clone(&hook));
    let writer = Arc::clone(&service);
    let task = tokio::spawn(async move {
        writer
            .sync_backlog_into_review("user", Some("spotify"))
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    hook.wait_until_reached();
    hook.release();
    assert!(task.await.unwrap().is_err());
    assert_eq!(service.snapshot().await.unwrap(), expected);
    assert_eq!(fs::read(&layout).unwrap(), stale);
    startup.save(base.clone()).await.unwrap();
    assert!(!layout.exists());
    // Simulate a crash between checkpoint replacement and removing the old layout.
    fs::write(layout, stale).unwrap();
    assert_eq!(
        ImportSessionStore::new(dir.path()).load().unwrap().unwrap(),
        base
    );
}

#[tokio::test]
async fn repeat_counts_recover_from_the_committed_backlog_without_rewriting_review() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    let account = Some("spotify");
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = account.map(str::to_owned);
            sync.backlog = vec![
                event("Artist", "Greatest Hits", "Song", 10),
                event("Artist", "Greatest Hits Live", "Song", 20),
            ];
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", account)
        .await
        .unwrap();
    let store = ImportSessionStore::new(dir.path());
    let original = fs::read(store.path()).unwrap();
    let open = || service.queue_view(projection_open(), None);
    assert_eq!(open().await.unwrap().unwrap().items[0].play_count, 2);
    let first = service.snapshot().await.unwrap();
    assert_eq!(
        first.batches[0].representative_album.as_deref(),
        Some("Greatest Hits Live")
    );
    service
        .mutate_sync(|sync| {
            sync.backlog
                .push(event("ARTIST", "Greatest Hits", "Song", 30));
            Ok(())
        })
        .await
        .unwrap();

    // Restart between the durable sync write and publishing the live projection.
    let startup = Service::new_unhydrated_with_restore_state(
        dir.path(),
        Arc::new(crate::restore_latch::RestoreMutationState::default()),
    );
    startup.set_importer_window_open(true);
    startup.hydrate().await.unwrap();
    let recovered = startup.snapshot().await.unwrap();
    assert_eq!(recovered.rows[0].play_count, 2);
    assert_eq!(recovered.rows[0].latest, 30);
    assert_eq!(recovered.rows[0].variants.len(), 2);
    assert_eq!(
        recovered.batches[0].representative_album.as_deref(),
        Some("Greatest Hits")
    );

    service
        .sync_backlog_into_review("user", account)
        .await
        .unwrap();
    let refreshed = open().await.unwrap().unwrap();
    assert_eq!(refreshed.items[0].play_count, 3);
    assert_eq!(refreshed.items[0].latest, 30);
    assert_eq!(refreshed.items[0].album, "Greatest Hits");
    assert_eq!(service.snapshot().await.unwrap(), recovered);
    service.close_importer_window_and_park().await.unwrap();
    service.set_importer_window_open(true);
    assert_eq!(service.snapshot().await.unwrap(), recovered);
    assert_eq!(fs::read(store.path()).unwrap(), original);

    // A normal review edit checkpoints the projected totals. Replaying is absolute.
    service
        .mutate_session(|current| {
            let mut session = current.unwrap();
            session.batches[0].presentation_name = Some("Favorites".into());
            Ok((Some(session), ()))
        })
        .await
        .unwrap();
    let checkpoint = store.load().unwrap().unwrap();
    assert_eq!(checkpoint.rows, recovered.rows);
    assert_eq!(
        Service::new(dir.path()).snapshot().await.unwrap(),
        checkpoint
    );
}

#[tokio::test]
async fn backlog_replay_requires_both_owners_and_the_same_source_membership() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = event("Artist", "Album", "Song", 10);
    crate::lastfm::reconciliation::rebuild_backlog(&mut session, std::slice::from_ref(&play));
    ImportSessionStore::new(dir.path()).save(&session).unwrap();
    for (username, account, extra) in [
        ("other", Some("spotify"), false),
        ("user", Some("other"), false),
        ("user", None, false),
        ("user", Some("spotify"), true),
    ] {
        let mut backlog = vec![play.clone(), play.clone()];
        if extra {
            backlog.push(event("Artist", "Album", "New", 20));
        }
        super::store::IncrementalStore::new(dir.path())
            .save(&LastFmSyncState {
                version: LASTFM_SYNC_VERSION,
                lastfm_username: Some(username.into()),
                spotify_account_id: account.map(str::to_owned),
                backlog,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(Service::new(dir.path()).snapshot().await.unwrap(), session);
    }
}

#[test]
fn v2_session_without_downloaded_through_loads_safely() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    let mut json = serde_json::to_value(&session).unwrap();
    json.as_object_mut().unwrap().remove("downloadedThrough");
    fs::write(store.path(), serde_json::to_vec(&json).unwrap()).unwrap();

    assert_eq!(store.load().unwrap().unwrap().downloaded_through, None);
}

#[tokio::test]
async fn downloaded_through_advances_monotonically_and_survives_reload() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 500, None).await.unwrap();
    service.set_metadata(3, 3).await.unwrap();
    service
        .checkpoint_page(
            3,
            parsed_page(3, 3, vec![scrobble("Artist", "Album", "Track", 300)]),
        )
        .await
        .unwrap();
    assert_eq!(
        service.snapshot().await.unwrap().downloaded_through,
        Some(300)
    );
    service
        .checkpoint_page(
            2,
            parsed_page(2, 3, vec![scrobble("Artist", "Album", "Track", 200)]),
        )
        .await
        .unwrap();
    assert_eq!(
        service.snapshot().await.unwrap().downloaded_through,
        Some(300)
    );
    service
        .checkpoint_page(
            1,
            parsed_page(1, 3, vec![scrobble("Artist", "Album", "Track", 400)]),
        )
        .await
        .unwrap();
    let complete = service.snapshot().await.unwrap();
    assert_eq!(complete.downloaded_through, Some(400));
    assert_eq!(state_view(Some(&complete)).history_to, Some(500));
    assert_eq!(
        Service::new(dir.path())
            .snapshot()
            .await
            .unwrap()
            .downloaded_through,
        Some(400)
    );
}

#[test]
fn cached_spotify_identity_survives_a_partial_sync_but_not_an_unknown_account() {
    let mut library = SpotifyLibraryState {
        account_id: "spotify-a".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    };
    assert_eq!(
        cached_spotify_identity_matches("spotify-a", &library),
        Some(true)
    );
    assert_eq!(
        cached_spotify_identity_matches("spotify-b", &library),
        Some(false)
    );

    library.complete = false;
    assert_eq!(
        cached_spotify_identity_matches("spotify-a", &library),
        Some(true)
    );
    assert_eq!(
        cached_spotify_identity_matches("spotify-b", &library),
        Some(false)
    );

    library.account_id.clear();
    assert_eq!(cached_spotify_identity_matches("spotify-a", &library), None);
}

#[test]
fn owner_account_matching_requires_bound_identity_for_owned_mutations() {
    let mut owner = ImportOwnerPhase {
        cache_id: "cache".into(),
        lastfm_username: "lastfm-user".into(),
        spotify_account_id: Some("spotify-a".into()),
        phase: ImportPhase::Review,
    };
    assert!(owner_account_matches(
        &owner,
        "lastfm-user",
        "spotify-a",
        true
    ));
    assert!(!owner_account_matches(
        &owner,
        "lastfm-user",
        "spotify-b",
        true
    ));

    owner.spotify_account_id = None;
    assert!(!owner_account_matches(
        &owner,
        "lastfm-user",
        "spotify-a",
        true
    ));
    assert!(owner_account_matches(
        &owner,
        "lastfm-user",
        "spotify-a",
        false
    ));
}

#[test]
fn source_and_review_phases_choose_the_correct_account_boundary() {
    let mut session = LastFmImportSessionV2::new_with_defaults(
        "lastfm-user".into(),
        1,
        ImportDefaults::default(),
    );
    assert!(!requires_spotify_ownership(&session));
    session.total_pages = Some(1);
    session.phase = ImportPhase::Aggregating;
    assert!(!requires_spotify_ownership(&session));

    session.phase = ImportPhase::Review;
    assert!(!requires_spotify_ownership(&session));
    session.spotify_account_id = Some("spotify-a".into());
    assert!(requires_spotify_ownership(&session));
    session.phase = ImportPhase::Done;
    assert!(requires_spotify_ownership(&session));
    session.phase = ImportPhase::Suspended;
    assert!(requires_spotify_ownership(&session));
    session.spotify_account_id = None;
    assert!(!requires_spotify_ownership(&session));
}

fn parsed_page(page: u32, total_pages: u32, tracks: Vec<ParsedScrobble>) -> ParsedRecentTracksPage {
    ParsedRecentTracksPage {
        page,
        total_pages: Some(total_pages),
        total: Some(tracks.len() as u64),
        tracks,
        ..ParsedRecentTracksPage::default()
    }
}

async fn start_bound(service: &Service, username: &str, spotify: &str, history_to: u64) {
    service
        .start_or_resume(username, history_to, None)
        .await
        .unwrap();
    let mut session = service.snapshot().await.unwrap();
    session.spotify_account_id = Some(spotify.into());
    service.save(session).await.unwrap();
}

#[tokio::test]
async fn completed_v2_sessions_backfill_reusable_mappings_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(&mut session.rows, &[scrobble("Artist", "Album", "Song", 1)]);
    let row = session.rows[0].clone();
    session.phase = ImportPhase::Done;
    session.decisions.insert(
        row.stable_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.matches.insert(
        row.stable_id.clone(),
        MatchResult {
            source_id: row.stable_id.clone(),
            search_term: "Song".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:album:album".into()),
            candidates: vec![AlbumCandidate {
                uri: "spotify:album:album".into(),
                name: "Album".into(),
                artist: "Artist".into(),
                track_uris: vec!["spotify:track:song".into()],
                track_names: vec!["Song".into()],
                ..AlbumCandidate::default()
            }]
            .into(),
            track_matches: BTreeMap::from([(row.stable_id.clone(), "spotify:track:song".into())]),
        },
    );
    session.page_options.insert(
        "accepted".into(),
        PageOptions {
            selected_track_ids: BTreeSet::from([row.stable_id.clone()]),
            ..PageOptions::default()
        },
    );
    service.save(session).await.unwrap();

    service.backfill_completed_mappings().await.unwrap();
    service.backfill_completed_mappings().await.unwrap();
    let mappings = service.mappings_for("user", Some("spotify")).await.unwrap();
    assert_eq!(
        mappings.track_mappings[&row.stable_id],
        "spotify:track:song"
    );
    assert_eq!(
        mappings.album_mappings[&source_album_key("Artist", "Album")].track_uris_by_name
            [&normalize_for_match("Song")],
        "spotify:track:song"
    );
}

#[test]
fn a_damaged_page_downloads_again_from_that_page() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    session.total_pages = Some(2);
    session.next_page = 2;
    let orphan = store.page_path(&session.cache_id, 2).unwrap();
    fs::create_dir_all(orphan.parent().unwrap()).unwrap();
    fs::write(&orphan, b"orphan").unwrap();
    assert!(store.validate_cache(&session).is_ok());

    store
        .write_page(
            &session,
            &parsed_page(2, 2, vec![scrobble("Artist", "Album", "Track", 2)]),
        )
        .unwrap();
    assert!(store.validate_cache(&session).is_ok());
    fs::remove_file(&orphan).unwrap();
    session.downloaded_pages = 1;
    session.next_page = 1;
    store.save(&session).unwrap();
    let kept = store.load().unwrap().unwrap();
    assert_eq!((kept.downloaded_pages, kept.next_page), (0, 2));

    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    session.total_pages = Some(1);
    session.next_page = 0;
    store
        .write_page(
            &session,
            &parsed_page(1, 1, vec![scrobble("Artist", "Album", "Track", 2)]),
        )
        .unwrap();
    session.downloaded_pages = 1;
    store.save(&session).unwrap();
    let page_path = store.page_path(&session.cache_id, 1).unwrap();
    let damaged = CachedRawPage {
        lastfm_username: session.lastfm_username.clone(),
        history_to: 43,
        total_pages: 1,
        parsed: parsed_page(1, 1, vec![scrobble("Artist", "Album", "Track", 2)]),
    };
    fs::write(&page_path, serde_json::to_vec(&damaged).unwrap()).unwrap();
    let kept = store.load().unwrap().unwrap();
    assert_eq!((kept.downloaded_pages, kept.next_page), (0, 1));
}

#[test]
fn cache_validation_rejects_skipped_acknowledged_pages_and_malformed_cursors() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut skipped = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    skipped.total_pages = Some(3);
    skipped.downloaded_pages = 2;
    skipped.next_page = 1;
    for page in [3, 1] {
        store
            .write_page(
                &skipped,
                &parsed_page(
                    page,
                    3,
                    vec![scrobble("Artist", "Album", "Track", page as u64)],
                ),
            )
            .unwrap();
    }
    assert!(store.validate_cache(&skipped).is_err());
    store.save(&skipped).unwrap();
    let kept = store.load().unwrap().unwrap();
    assert_eq!((kept.downloaded_pages, kept.next_page), (1, 2));

    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut malformed = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    malformed.total_pages = Some(3);
    malformed.downloaded_pages = 2;
    malformed.next_page = 0;
    for page in [3, 2] {
        store
            .write_page(
                &malformed,
                &parsed_page(
                    page,
                    3,
                    vec![scrobble("Artist", "Album", "Track", page as u64)],
                ),
            )
            .unwrap();
    }
    assert!(store.validate_cache(&malformed).is_err());
    store.save(&malformed).unwrap();
    let kept = store.load().unwrap().unwrap();
    assert_eq!((kept.downloaded_pages, kept.next_page), (2, 1));
}

#[tokio::test]
async fn suspended_completed_source_revalidates_cache_before_aggregation() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 500, None).await.unwrap();
    service.set_metadata(2, 2).await.unwrap();
    for page in [2, 1] {
        service
            .checkpoint_page(
                page,
                parsed_page(
                    page,
                    2,
                    vec![scrobble("Artist", "Album", "Track", page as u64)],
                ),
            )
            .await
            .unwrap();
    }
    assert_eq!(
        service.snapshot().await.unwrap().phase,
        ImportPhase::Aggregating
    );
    service.suspend_for_account_mismatch().await.unwrap();
    let suspended = service.snapshot().await.unwrap();
    let store = ImportSessionStore::new(dir.path());
    fs::remove_file(store.page_path(&suspended.cache_id, 1).unwrap()).unwrap();

    let reloaded = Service::new(dir.path());
    reloaded.start_or_resume("user", 500, None).await.unwrap();
    let fresh = reloaded.snapshot().await.unwrap();
    assert_eq!(fresh.phase, ImportPhase::Downloading);
    assert_eq!(fresh.downloaded_pages, 1);
    assert_eq!(fresh.included_scrobbles, 1);
    assert_eq!(fresh.next_page, 1);
}

#[tokio::test]
async fn suspended_source_revalidates_cache_but_review_survives_deleted_raw_cache() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.start_or_resume("user", 500, None).await.unwrap();
    service.set_metadata(2, 2).await.unwrap();
    service
        .checkpoint_page(
            2,
            parsed_page(2, 2, vec![scrobble("Artist", "Album", "Track", 2)]),
        )
        .await
        .unwrap();
    service.suspend_for_account_mismatch().await.unwrap();
    let suspended = service.snapshot().await.unwrap();
    let store = ImportSessionStore::new(dir.path());
    fs::remove_file(store.page_path(&suspended.cache_id, 2).unwrap()).unwrap();

    service.start_or_resume("user", 500, None).await.unwrap();
    let restarted = service.snapshot().await.unwrap();
    assert_eq!(restarted.phase, ImportPhase::Downloading);
    assert_eq!(restarted.downloaded_pages, 0);
    assert_eq!(restarted.next_page, 2);

    let review_dir = tempfile::tempdir().unwrap();
    let review_service = Service::new(review_dir.path());
    review_service
        .start_or_resume("user", 500, None)
        .await
        .unwrap();
    review_service.set_metadata(1, 1).await.unwrap();
    review_service
        .checkpoint_page(
            1,
            parsed_page(1, 1, vec![scrobble("Artist", "Album", "Track", 2)]),
        )
        .await
        .unwrap();
    review_service.aggregate_cached(None).await.unwrap();
    review_service.suspend_for_account_mismatch().await.unwrap();
    assert_eq!(
        Service::new(review_dir.path())
            .snapshot()
            .await
            .unwrap()
            .phase,
        ImportPhase::Suspended
    );
}

#[tokio::test]
async fn retry_state_round_trips_without_advancing_the_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .start_or_resume("lastfm-user", 500, None)
        .await
        .unwrap();
    service.set_metadata(3, 600).await.unwrap();
    service
        .set_retryable_error(Some(RetryableError {
            problem: "temporary".into(),
            attempt: 4,
            retryable: true,
        }))
        .await
        .unwrap();

    let session = Service::new(dir.path()).snapshot().await.unwrap();
    assert_eq!(session.next_page, 3);
    assert_eq!(session.downloaded_pages, 0);
    assert_eq!(session.retryable_error.unwrap().attempt, 4);
}

#[tokio::test]
async fn spotify_binding_waits_for_the_first_review_match() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .start_or_resume("lastfm-user", 500, None)
        .await
        .unwrap();
    assert_eq!(service.snapshot().await.unwrap().spotify_account_id, None);
    service.set_metadata(1, 1).await.unwrap();
    service
        .checkpoint_page(
            1,
            parsed_page(1, 1, vec![scrobble("Artist", "Album", "Track", 10)]),
        )
        .await
        .unwrap();
    service.aggregate_cached(None).await.unwrap();
    let source_id = service.snapshot().await.unwrap().rows[0].stable_id.clone();
    service
        .set_match(
            "lastfm-user",
            "spotify-user",
            1,
            MatchResult {
                source_id,
                search_term: "track search".into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:target".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        service
            .snapshot()
            .await
            .unwrap()
            .spotify_account_id
            .as_deref(),
        Some("spotify-user")
    );
}

#[tokio::test]
async fn legacy_spotify_profile_id_migrates_persisted_import_bindings() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .save(LastFmImportSessionV2::new(
            "lastfm-user".into(),
            "legacy-profile".into(),
            500,
        ))
        .await
        .unwrap();
    service
        .mutate_sync(|state| {
            state.spotify_account_id = Some("legacy-profile".into());
            Ok(())
        })
        .await
        .unwrap();
    service
        .save_mappings_for(
            "lastfm-user",
            Some("legacy-profile"),
            LastFmMappings::default(),
        )
        .await
        .unwrap();

    let mut waiting = apply_test_plan(&apply_test_session());
    waiting.spotify_account_id = "legacy-profile".into();
    service.deferred_saves.add(waiting).await.unwrap();

    service
        .migrate_spotify_account_id("legacy-profile", "immutable-account")
        .await
        .unwrap();

    let reloaded = Service::new(dir.path());
    let (_, waiting) = reloaded
        .deferred_saves
        .next("immutable-account")
        .await
        .unwrap();
    assert_eq!(waiting.spotify_account_id, "immutable-account");
    assert_eq!(
        reloaded
            .snapshot()
            .await
            .unwrap()
            .spotify_account_id
            .as_deref(),
        Some("immutable-account")
    );
    assert_eq!(
        reloaded.sync_snapshot().await.spotify_account_id.as_deref(),
        Some("immutable-account")
    );
    assert_eq!(
        reloaded
            .export_mappings()
            .await
            .spotify_account_id
            .as_deref(),
        Some("immutable-account")
    );
}

#[tokio::test]
async fn account_id_migration_recovers_all_new_after_each_file_boundary() {
    for blocked_store in ["session", "sync", "mappings"] {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path());
        service
            .save(LastFmImportSessionV2::new(
                "lastfm-user".into(),
                "legacy-profile".into(),
                500,
            ))
            .await
            .unwrap();
        service
            .mutate_sync(|state| {
                state.spotify_account_id = Some("legacy-profile".into());
                Ok(())
            })
            .await
            .unwrap();
        service
            .save_mappings_for(
                "lastfm-user",
                Some("legacy-profile"),
                LastFmMappings::default(),
            )
            .await
            .unwrap();
        let hook = crate::store::SaveHook::new(true);
        match blocked_store {
            "session" => service.store.arm_save(Arc::clone(&hook)),
            "sync" => service.incremental_store.arm_save(Arc::clone(&hook)),
            "mappings" => service.mappings_store.arm_save(Arc::clone(&hook)),
            _ => unreachable!(),
        }
        let migration = {
            let service = Arc::clone(&service);
            tokio::spawn(async move {
                service
                    .migrate_spotify_account_id("legacy-profile", "immutable-account")
                    .await
            })
        };
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
        hook.wait_until_reached();
        hook.release();
        assert!(migration.await.unwrap().is_err());

        assert_eq!(
            service
                .snapshot()
                .await
                .unwrap()
                .spotify_account_id
                .as_deref(),
            Some("legacy-profile")
        );
        let reloaded = Service::new(dir.path());
        assert_eq!(
            reloaded
                .snapshot()
                .await
                .unwrap()
                .spotify_account_id
                .as_deref(),
            Some("immutable-account")
        );
        assert_eq!(
            reloaded.sync_snapshot().await.spotify_account_id.as_deref(),
            Some("immutable-account")
        );
        assert_eq!(
            reloaded
                .export_mappings()
                .await
                .spotify_account_id
                .as_deref(),
            Some("immutable-account")
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn aborted_account_id_migration_finishes_all_memory_publication() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .save(LastFmImportSessionV2::new(
            "lastfm-user".into(),
            "legacy-profile".into(),
            500,
        ))
        .await
        .unwrap();
    service
        .mutate_sync(|state| {
            state.spotify_account_id = Some("legacy-profile".into());
            Ok(())
        })
        .await
        .unwrap();
    service
        .save_mappings_for(
            "lastfm-user",
            Some("legacy-profile"),
            LastFmMappings::default(),
        )
        .await
        .unwrap();
    let hook = crate::store::SaveHook::new(false);
    service.mappings_store.arm_save(Arc::clone(&hook));
    let migration = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .migrate_spotify_account_id("legacy-profile", "immutable-account")
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    migration.abort();
    hook.release();
    assert!(migration.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(30), async {
        while service
            .export_mappings()
            .await
            .spotify_account_id
            .as_deref()
            != Some("immutable-account")
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        service
            .snapshot()
            .await
            .unwrap()
            .spotify_account_id
            .as_deref(),
        Some("immutable-account")
    );
    assert_eq!(
        service.sync_snapshot().await.spotify_account_id.as_deref(),
        Some("immutable-account")
    );
}

#[tokio::test]
async fn all_pages_are_present_before_aggregation_and_review() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .start_or_resume("lastfm-user", 500, None)
        .await
        .unwrap();
    service.set_metadata(2, 2).await.unwrap();
    service
        .checkpoint_page(
            2,
            parsed_page(2, 2, vec![scrobble("Artist", "Album", "New", 20)]),
        )
        .await
        .unwrap();
    let partial = service.snapshot().await.unwrap();
    assert_eq!(partial.phase, ImportPhase::Downloading);
    assert!(partial.rows.is_empty());
    service
        .checkpoint_page(
            1,
            parsed_page(1, 2, vec![scrobble("Artist", "Album", "Old", 10)]),
        )
        .await
        .unwrap();
    let complete = service.snapshot().await.unwrap();
    assert_eq!(complete.phase, ImportPhase::Aggregating);
    assert_eq!(complete.downloaded_pages, 2);
    assert!(complete.rows.is_empty());
    service.aggregate_cached(None).await.unwrap();
    let review = service.snapshot().await.unwrap();
    let mut reopened = cluster_store::ClusterStore::default();
    assert!(!reopened
        .for_session(
            &ImportSessionStore::new(dir.path()),
            cluster_store::Scope::new(&review)
        )
        .is_empty());
    assert_eq!(review.phase, ImportPhase::Review);
    assert_eq!(
        review
            .rows
            .iter()
            .map(|row| row.track.as_str())
            .collect::<Vec<_>>(),
        ["Old", "New"]
    );
}

#[tokio::test]
async fn empty_aggregate_enters_done() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .start_or_resume("lastfm-user", 500, None)
        .await
        .unwrap();
    service.set_metadata(1, 0).await.unwrap();
    service
        .checkpoint_page(1, parsed_page(1, 1, Vec::new()))
        .await
        .unwrap();

    service.aggregate_cached(None).await.unwrap();

    let session = service.snapshot().await.unwrap();
    assert_eq!(session.phase, ImportPhase::Done);
    assert!(session.rows.is_empty());
    assert_eq!(session.remaining(), 0);
}

#[tokio::test]
async fn checkpoint_discards_rows_at_or_after_history_cutoff() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .start_or_resume("lastfm-user", 500, None)
        .await
        .unwrap();
    service.set_metadata(1, 3).await.unwrap();
    service
        .checkpoint_page(
            1,
            parsed_page(
                1,
                1,
                vec![
                    scrobble("Artist", "Album", "Before", 499),
                    scrobble("Artist", "Album", "At cutoff", 500),
                    scrobble("Artist", "Album", "After", 501),
                ],
            ),
        )
        .await
        .unwrap();

    let session = service.snapshot().await.unwrap();
    assert_eq!(session.included_scrobbles, 1);
    assert_eq!(session.phase, ImportPhase::Aggregating);
    service.aggregate_cached(None).await.unwrap();
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.rows.len(), 1);
    assert_eq!(session.rows[0].track, "Before");
}

#[test]
fn cache_identity_uses_exact_username_and_rejects_metadata_mismatch() {
    assert_ne!(
        snapshot_cache_id("user.name", 42),
        snapshot_cache_id("username", 42)
    );

    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user.name".into(), "spotify".into(), 42);
    session.total_pages = Some(1);
    session.next_page = 1;
    store
        .write_page(
            &session,
            &parsed_page(1, 1, vec![scrobble("Artist", "Album", "Track", 2)]),
        )
        .unwrap();

    let mut mismatch = session.clone();
    mismatch.lastfm_username = "user-name".into();
    mismatch.cache_id = session.cache_id.clone();
    assert!(store.validate_cache(&mismatch).is_err());
    fs::write(store.path(), serde_json::to_vec(&mismatch).unwrap()).unwrap();
    let repaired = store.load().unwrap().unwrap();
    assert_eq!(repaired.cache_id, snapshot_cache_id("user-name", 42));
    assert_eq!(repaired.downloaded_pages, 0);
}

#[test]
fn visible_batch_matching_is_lazy_and_accept_all_is_the_bulk_plan() {
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist A", "Album A", "One", 1),
            scrobble("Artist B", "Album B", "Two", 2),
            scrobble("Artist C", "Album C", "Three", 3),
        ],
    );
    let first_id = session.rows[0].stable_id.clone();
    let first_key = "Artist A\u{1f}Album A".to_owned();
    session.page_options.insert(
        first_key,
        PageOptions {
            selected_track_ids: BTreeSet::from([first_id.clone()]),
            ..PageOptions::default()
        },
    );

    assert_eq!(
        batch_match_plan(&session, Some((1, "Artist A", "Album A"))),
        vec![(1, "Artist A".into(), "Album A".into())]
    );
    session.matches.insert(
        first_id.clone(),
        MatchResult {
            source_id: first_id,
            search_term: "track".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:first".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::new(),
        },
    );
    assert!(batch_match_plan(&session, Some((1, "Artist A", "Album A"))).is_empty());
    assert_eq!(
        batch_match_plan(&session, None),
        vec![
            (2, "Artist B".into(), "Album B".into()),
            (3, "Artist C".into(), "Album C".into()),
        ]
    );
}

#[test]
fn review_batches_keep_large_single_groups_together() {
    let rows = (0..205)
        .map(|index| SourceRow {
            stable_id: format!("source-{index}"),
            artist: "Artist".into(),
            album: String::new(),
            track: format!("Track {index}"),
            variants: Vec::new(),
            play_count: 1,
            earliest: index as u64,
            latest: index as u64,
        })
        .collect::<Vec<_>>();
    let batches = build_review_batches(&rows);

    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].page, 1);
    assert_eq!(batches[0].source_ids.len(), 205);
    assert_eq!(batches[0].source_ids[0], "source-0");
    assert_eq!(batches[0].source_ids[204], "source-204");
}

#[tokio::test]
async fn large_batch_default_options_include_every_mapped_row_and_commit_once() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &(0..205)
            .map(|index| scrobble("Artist", "Album", &format!("Track {index}"), index + 1))
            .collect::<Vec<_>>(),
    );
    for row in &session.rows {
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: row.track.clone(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:matched".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            },
        );
    }
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let page = service.page(1, "Artist", "Album").await.unwrap();
    let source_ids = page
        .rows
        .iter()
        .map(|item| item.source.stable_id.clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(source_ids.len(), 205);
    assert_eq!(page.options.selected_track_ids, source_ids);
    let selected_ids = page
        .options
        .selected_track_ids
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    service
        .commit_rows(
            "user",
            "spotify",
            1,
            &selected_ids,
            "Artist",
            "Album",
            page.options,
        )
        .await
        .unwrap();

    assert_eq!(service.snapshot().await.unwrap().phase, ImportPhase::Done);
}

#[tokio::test]
async fn queue_pages_are_bounded_and_validate_cursor_and_limit() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist A", "Album A", "Track A", 1),
            scrobble("Artist B", "Album B", "Track B", 2),
            scrobble("Artist C", "Album C", "Track C", 3),
        ],
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let first = service.queue_page(0, 2).await.unwrap();
    assert_eq!(first.total, 3);
    assert_eq!(first.items.len(), 2);
    assert_eq!(
        first
            .items
            .iter()
            .map(|item| item.source_count)
            .collect::<Vec<_>>(),
        [1, 1]
    );
    assert_eq!(first.next_cursor, Some(2));
    let second = service
        .queue_page(first.next_cursor.unwrap(), 2)
        .await
        .unwrap();
    assert_eq!(
        second
            .items
            .iter()
            .map(|item| item.source_count)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(second.next_cursor, None);
    assert!(service.queue_page(0, 0).await.is_err());
    assert!(service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT + 1)
        .await
        .is_err());
    assert!(service.queue_page(first.total + 1, 1).await.is_err());
}

#[tokio::test]
async fn selected_release_batches_combine_into_one_persisted_collection_batch() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("AlesTI", "Alpha", "One", 1),
            scrobble("AlesTI", "Beta", "Two", 2),
            scrobble("AlesTI", "Gamma", "Three", 3),
        ],
    );
    session.batches = build_review_batches(&session.rows);
    session.batches[2].collection_shaped = Some(true);
    session.batches[2].representative_artist = Some("AlesTI".into());
    session.batches[2].representative_album = Some(String::new());
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let (batch_id, artist, album) = service
        .combine_batches("user", "spotify", &[1, 2])
        .await
        .unwrap();
    let queue = service.queue_page(0, 10).await.unwrap();
    let combined = queue
        .items
        .iter()
        .find(|item| item.page == batch_id)
        .unwrap();
    assert_eq!(queue.total, 2);
    assert_eq!(artist, "AlesTI");
    assert_eq!(album, "");
    assert!(combined.custom_batch);
    assert!(combined.collection_shaped);
    assert_eq!(combined.album_label_count, 2);
    assert_eq!(combined.source_count, 2);
    let page = service.page(batch_id, &artist, &album).await.unwrap();
    assert!(page.custom_batch);
    assert!(page.collection.is_some());
    let snapshot = service.snapshot().await.unwrap();
    let custom = snapshot
        .batches
        .iter()
        .find(|batch| batch.page == batch_id)
        .unwrap();
    assert!(custom.custom);
    assert_eq!(batch_scope_source_ids(&snapshot, custom), custom.source_ids);
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    assert!(service
        .snapshot()
        .await
        .unwrap()
        .batches
        .iter()
        .any(|batch| batch.page == batch_id && batch.custom));
}

#[tokio::test]
async fn large_release_batches_can_combine_and_accept_bulk_actions() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    let scrobbles = (0..202)
        .map(|index| {
            let album = if index < 101 { "Alpha" } else { "Beta" };
            scrobble("Artist", album, &format!("Track {index}"), index as u64)
        })
        .collect::<Vec<_>>();
    aggregate_scrobbles(&mut session.rows, &scrobbles);
    session.batches = build_review_batches(&session.rows);
    assert_eq!(session.batches.len(), 2);
    assert_eq!(session.batches[0].source_ids.len(), 101);
    assert_eq!(session.batches[1].source_ids.len(), 101);
    let batch_ids = session
        .batches
        .iter()
        .map(|batch| batch.page)
        .collect::<Vec<_>>();
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let (batch_id, artist, album) = service
        .combine_batches("user", "spotify", &batch_ids)
        .await
        .unwrap();
    assert_eq!(
        service
            .page(batch_id, &artist, &album)
            .await
            .unwrap()
            .rows
            .len(),
        202
    );
    assert_eq!(
        service.page(batch_id, &artist, &album).await.unwrap().name,
        "Custom batch"
    );
}

#[tokio::test]
async fn different_artist_batches_combine_as_various_artists() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("James Horner", "Titanic", "Hymn to the Sea", 1),
            scrobble(
                "James Horner & Titanic Orchestra",
                "Titanic: Original Motion Picture Soundtrack",
                "My Heart Will Go On",
                2,
            ),
        ],
    );
    session.batches = session
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| ImportBatch {
            page: index as u32 + 1,
            source_ids: vec![row.stable_id.clone()],
            custom: false,
            presentation_name: None,
            collection_shaped: Some(false),
            representative_artist: Some(row.artist.clone()),
            representative_album: Some(row.album.clone()),
            album_labels: vec![row.album.clone()],
        })
        .collect();
    let batch_ids = session
        .batches
        .iter()
        .map(|batch| batch.page)
        .collect::<Vec<_>>();
    assert_eq!(batch_ids.len(), 2);
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let (batch_id, artist, album) = service
        .combine_batches("user", "spotify", &batch_ids)
        .await
        .unwrap();
    assert_eq!(artist, "Various Artists");
    assert_eq!(album, "");
    let page = service.page(batch_id, &artist, &album).await.unwrap();
    assert_eq!(page.rows.len(), 2);
    assert!(page.custom_batch);
    for action in [ReviewAction::IgnoreAlbum, ReviewAction::IgnoreArtist] {
        assert!(service
            .review_action("user", "spotify", batch_id, action, &artist, &album)
            .await
            .is_err());
    }
}

#[tokio::test]
async fn queue_separates_imported_plays_from_remaining_work() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Album", "Imported", 1),
            scrobble("Artist", "Album", "Remaining", 2),
        ],
    );
    session.rows.iter_mut().for_each(|row| {
        row.play_count = if row.track == "Imported" { 3_890 } else { 92 };
    });
    let imported_id = session
        .rows
        .iter()
        .find(|row| row.track == "Imported")
        .unwrap()
        .stable_id
        .clone();
    session.decisions.insert(
        imported_id,
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let item = &service.queue_page(0, 1).await.unwrap().items[0];
    assert_eq!(item.play_count, 3_982);
    assert_eq!(item.imported_play_count, 3_890);
    assert_eq!(item.remaining_play_count, 92);
}

#[tokio::test]
async fn large_queue_follows_every_cursor_in_order_without_materializing_prior_slices() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let count = 23_132_u32;
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    session.phase = ImportPhase::Review;
    session.rows = (0..count)
        .map(|index| SourceRow {
            stable_id: format!("source-{index}"),
            artist: format!("Artist {index}"),
            album: format!("Album {index}"),
            track: format!("Track {index}"),
            variants: Vec::new(),
            play_count: 1,
            earliest: index as u64,
            latest: index as u64,
        })
        .collect();
    session.batches = (0..count)
        .map(|index| ImportBatch {
            page: index + 1,
            source_ids: vec![format!("source-{index}")],
            custom: false,
            presentation_name: None,
            collection_shaped: None,
            representative_artist: None,
            representative_album: None,
            album_labels: Vec::new(),
        })
        .collect();
    service.install_session_for_test(session).await;

    let mut cursor = 0;
    let mut seen_pages = Vec::with_capacity(count as usize);
    loop {
        let page = service.queue_page(cursor, 1000).await.unwrap();
        assert_eq!(page.total, count as usize);
        assert!(page.items.len() <= 1000);
        seen_pages.extend(page.items.iter().map(|item| item.page));
        match page.next_cursor {
            Some(next_cursor) => {
                assert_eq!(next_cursor, cursor + page.items.len());
                cursor = next_cursor;
            }
            None => break,
        }
    }

    assert_eq!(seen_pages.len(), count as usize);
    assert_eq!(seen_pages, (1..=count).collect::<Vec<_>>());
}

#[test]
fn archived_collection_retains_choice_without_inflating_bulk_preview() {
    let row = collection_test_row("One");
    let rows = std::slice::from_ref(&row);
    let mut session = collection_session(rows);
    let page = session.batches[0].page;
    let album = collection_album_for_rows("spotify:album:one", rows, &[0]);
    let uri = album.matching.uri.clone();
    session.collection_album_matches.insert(
        page,
        CollectionAlbumMatchState {
            selected_album_uris: vec![uri.clone()],
            cached_candidates: vec![album],
            full_album_choices: BTreeMap::from([(uri.clone(), true)]),
            ..CollectionAlbumMatchState::default()
        },
    );
    session.archived_source_ids.insert(row.stable_id);
    assert_eq!(collection_full_albums(&session, page).len(), 1);
    let (albums, tracks) = accept_all_entity_uris(&session);
    assert!(albums.is_empty() && tracks.is_empty());
}

#[test]
fn accept_all_entity_counts_are_unique_across_batches() {
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist A", "Album A", "One", 1),
            scrobble("Artist B", "Album B", "Two", 2),
        ],
    );
    for row in &session.rows {
        session.page_options.insert(
            format!("{}\u{1f}{}", row.artist, row.album),
            PageOptions {
                whole_album: true,
                selected_track_ids: BTreeSet::from([row.stable_id.clone()]),
                ..PageOptions::default()
            },
        );
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: "album".into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:album:shared".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([(
                    row.stable_id.clone(),
                    "spotify:track:shared".into(),
                )]),
            },
        );
    }
    let (albums, tracks) = accept_all_entity_uris(&session);
    assert_eq!(albums, BTreeSet::from(["spotify:album:shared".into()]));
    assert!(tracks.is_empty());

    for options in session.page_options.values_mut() {
        options.whole_album = false;
    }
    for row in &session.rows {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches =
            BTreeMap::from([(row.stable_id.clone(), "spotify:track:shared".into())]);
    }
    let (albums, tracks) = accept_all_entity_uris(&session);
    assert!(albums.is_empty());
    assert_eq!(tracks, BTreeSet::from(["spotify:track:shared".into()]));
}

#[tokio::test]
async fn lazy_coordinator_shares_duplicate_opens_and_keeps_batch_scope() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist A", "Album A", "One", 1),
            scrobble("Artist B", "Album B", "Two", 2),
        ],
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    seed_lastfm_files(dir.path(), &[]);
    let lastfm = crate::lastfm::connection::Service::new_for_test(dir.path(), true, false);
    let gate = test_spotify_membership(dir.path());
    gate.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_service = Arc::clone(&service);
    let first_lastfm = Arc::clone(&lastfm);
    let first_gate = Arc::clone(&gate);
    let first_searches = Arc::clone(&searches);
    let first = async move {
        lazy_match_page_with_search(
            first_service.as_ref(),
            first_lastfm.as_ref(),
            first_gate.as_ref(),
            &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
            &|| Ok(true),
            &ReviewBatchKey {
                batch_id: 1,
                artist: "Artist A".into(),
                album: "Album A".into(),
            },
            move |rows| {
                let results = rows
                    .into_iter()
                    .map(|row| MatchResult {
                        source_id: row.stable_id.clone(),
                        search_term: row.track.clone(),
                        confidence: Some(Confidence::Exact),
                        selected_uri: Some("spotify:track:shared".into()),
                        candidates: Default::default(),
                        track_matches: BTreeMap::from([(
                            row.stable_id,
                            "spotify:track:shared".into(),
                        )]),
                    })
                    .collect();
                let searches = Arc::clone(&first_searches);
                async move {
                    searches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(results)
                }
            },
        )
        .await
    };
    let second_service = Arc::clone(&service);
    let second_lastfm = Arc::clone(&lastfm);
    let second_gate = Arc::clone(&gate);
    let second_searches = Arc::clone(&searches);
    let second = async move {
        lazy_match_page_with_search(
            second_service.as_ref(),
            second_lastfm.as_ref(),
            second_gate.as_ref(),
            &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
            &|| Ok(true),
            &ReviewBatchKey {
                batch_id: 1,
                artist: "Artist A".into(),
                album: "Album A".into(),
            },
            move |rows| {
                let results = rows
                    .into_iter()
                    .map(|row| MatchResult {
                        source_id: row.stable_id.clone(),
                        search_term: row.track.clone(),
                        confidence: Some(Confidence::Exact),
                        selected_uri: Some("spotify:track:shared".into()),
                        candidates: Default::default(),
                        track_matches: BTreeMap::from([(
                            row.stable_id,
                            "spotify:track:shared".into(),
                        )]),
                    })
                    .collect();
                let searches = Arc::clone(&second_searches);
                async move {
                    searches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::task::yield_now().await;
                    Ok(results)
                }
            },
        )
        .await
    };
    let (first, second) = tokio::join!(first, second);
    assert!(first.unwrap().is_some());
    assert!(second.unwrap().is_some());
    assert_eq!(searches.load(std::sync::atomic::Ordering::SeqCst), 1);

    let session = service.snapshot().await.unwrap();
    assert_eq!(session.spotify_account_id.as_deref(), Some("spotify"));
    assert_eq!(session.matches.len(), 1);
    assert!(!session.matches.contains_key(&session.rows[1].stable_id));

    let cached_searches = Arc::clone(&searches);
    let cached = lazy_match_page_with_search(
        &service,
        lastfm.as_ref(),
        gate.as_ref(),
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
        &|| Ok(true),
        &ReviewBatchKey {
            batch_id: 1,
            artist: "Artist A".into(),
            album: "Album A".into(),
        },
        move |_| async move {
            cached_searches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Vec::new())
        },
    )
    .await
    .unwrap();
    assert!(cached.is_some());
    assert_eq!(searches.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn collection_page_open_does_not_refetch_legacy_album_search_rows() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "", "Cached", 1),
            scrobble("Artist", "", "Legacy", 2),
        ],
    );
    session.phase = ImportPhase::Review;
    for row in &session.rows {
        let search_term = if row.track == "Legacy" {
            album_search_term(&row.artist, "Singles")
        } else {
            track_search_term(&row.artist, &row.track)
        };
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term,
                confidence: None,
                selected_uri: None,
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            },
        );
    }
    service.save(session).await.unwrap();

    seed_lastfm_files(dir.path(), &[]);
    let lastfm = crate::lastfm::connection::Service::new_for_test(dir.path(), true, false);
    let gate = test_spotify_membership(dir.path());
    gate.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let searched = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let search_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let first_searched = Arc::clone(&searched);
    let first_search_calls = Arc::clone(&search_calls);
    let first = lazy_match_page_with_search(
        &service,
        lastfm.as_ref(),
        gate.as_ref(),
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
        &|| Ok(true),
        &ReviewBatchKey {
            batch_id: 1,
            artist: "Artist".into(),
            album: String::new(),
        },
        move |rows| {
            first_search_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            first_searched
                .lock()
                .unwrap()
                .extend(rows.iter().map(|row| row.track.clone()));
            async move {
                Ok(rows
                    .into_iter()
                    .map(|row| MatchResult {
                        source_id: row.stable_id.clone(),
                        search_term: track_search_term(&row.artist, &row.track),
                        confidence: None,
                        selected_uri: None,
                        candidates: Default::default(),
                        track_matches: BTreeMap::new(),
                    })
                    .collect())
            }
        },
    )
    .await
    .unwrap();
    assert!(first.is_some());
    assert_eq!(search_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(searched.lock().unwrap().is_empty());

    let second_searched = Arc::clone(&searched);
    let second_search_calls = Arc::clone(&search_calls);
    let second = lazy_match_page_with_search(
        &service,
        lastfm.as_ref(),
        gate.as_ref(),
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
        &|| Ok(true),
        &ReviewBatchKey {
            batch_id: 1,
            artist: "Artist".into(),
            album: String::new(),
        },
        move |rows| {
            second_search_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            second_searched
                .lock()
                .unwrap()
                .extend(rows.iter().map(|row| row.track.clone()));
            async move { Ok(Vec::new()) }
        },
    )
    .await
    .unwrap();
    assert!(second.is_some());
    assert_eq!(search_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(searched.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cached_collection_page_reranks_with_unknown_spotify_membership() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    let mut rows = Vec::new();
    aggregate_scrobbles(
        &mut rows,
        &[
            scrobble("Artist", "", "One", 1),
            scrobble("Artist", "", "Two", 2),
            scrobble("Artist", "Closer", "One", 3),
            scrobble("Artist", "Closer", "Two", 4),
        ],
    );
    let mut session = collection_session(&rows);
    let batch = review_batches(&session).remove(0);
    let mut smaller = collection_album(
        "spotify:album:smaller",
        "Artist",
        &[("One", "spotify:track:one"), ("Two", "spotify:track:two")],
    );
    smaller.matching.name = "Closer".into();
    let mut larger = collection_album(
        "spotify:album:larger",
        "Artist",
        &[
            ("One", "spotify:track:large-one"),
            ("Two", "spotify:track:large-two"),
            ("Bonus", "spotify:track:bonus"),
        ],
    );
    larger.matching.name = "Closer".into();
    session.collection_album_matches.insert(
        batch.page,
        CollectionAlbumMatchState {
            cached_candidates: vec![larger, smaller],
            ..CollectionAlbumMatchState::default()
        },
    );
    service.save(session).await.unwrap();

    lazy_match_page(
        service.as_ref(),
        lastfm.as_ref(),
        &state.spotify_membership,
        &state.library,
        &state.cooldown_store,
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("provider should not be needed".into()),
        &|| Ok(false),
        ReviewBatchKey {
            batch_id: batch.page,
            artist: "Artist".into(),
            album: "Closer".into(),
        },
        DetailIntent::Open,
    )
    .await
    .unwrap();

    assert_eq!(
        service.snapshot().await.unwrap().collection_album_matches[&batch.page].selected_album_uris,
        vec!["spotify:album:smaller"]
    );
}

#[tokio::test]
async fn accept_all_skips_collection_batches_without_automatic_searches() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let rows = [collection_test_row("One"), collection_test_row("Two")];
    service.save(collection_session(&rows)).await.unwrap();
    let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let summary = prepare_accept_all_batches(&service, {
        let searches = Arc::clone(&searches);
        move |_, _, _| {
            searches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async { Ok(()) }
        }
    })
    .await
    .unwrap();

    assert_eq!(searches.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(summary.album_entities, 0);
    assert_eq!(summary.track_entities, 0);
}

#[tokio::test]
async fn lazy_coordinator_suspends_before_persisting_after_account_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[scrobble("Artist", "Album", "Track", 1)],
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    seed_lastfm_files(dir.path(), &[]);
    let lastfm = crate::lastfm::connection::Service::new_for_test(dir.path(), true, false);
    let gate = test_spotify_membership(dir.path());
    gate.set_for_test(SpotifyLibraryState {
        account_id: "spotify-a".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let searches = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let error = lazy_match_page_with_search(
        &service,
        lastfm.as_ref(),
        gate.as_ref(),
        &|| Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
        &|| Ok(true),
        &ReviewBatchKey {
            batch_id: 1,
            artist: "Artist".into(),
            album: "Album".into(),
        },
        {
            let searches = Arc::clone(&searches);
            let gate = Arc::clone(&gate);
            move |rows| {
                searches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                gate.set_for_test(SpotifyLibraryState {
                    account_id: "spotify-b".into(),
                    complete: true,
                    ..SpotifyLibraryState::default()
                });
                async move {
                    Ok(rows
                        .into_iter()
                        .map(|row| MatchResult {
                            source_id: row.stable_id,
                            search_term: row.track,
                            confidence: Some(Confidence::Exact),
                            selected_uri: Some("spotify:track:target".into()),
                            candidates: Default::default(),
                            track_matches: BTreeMap::new(),
                        })
                        .collect())
                }
            }
        },
    )
    .await
    .unwrap_err();

    assert!(error.message.contains("changed while matching"));
    assert_eq!(searches.load(std::sync::atomic::Ordering::SeqCst), 1);
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.phase, ImportPhase::Suspended);
    assert!(session.matches.is_empty());
    assert!(session.spotify_account_id.is_none());
}

#[tokio::test]
async fn accept_all_preparation_is_sequential_and_dedupes_entities() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist A", "Album A", "One", 1),
            scrobble("Artist B", "Album B", "Two", 2),
            scrobble("Artist C", "Album C", "Three", 3),
        ],
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();
    let order = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let summary = prepare_accept_all_batches(&service, {
        let service = Arc::clone(&service);
        let order = Arc::clone(&order);
        move |batch_id, artist, album| {
            let service = Arc::clone(&service);
            let order = Arc::clone(&order);
            async move {
                order.lock().await.push((artist.clone(), album.clone()));
                let session = service.snapshot().await.unwrap();
                let results = session
                    .rows
                    .iter()
                    .filter(|row| row.artist == artist && row.album == album)
                    .map(|row| MatchResult {
                        source_id: row.stable_id.clone(),
                        search_term: row.track.clone(),
                        confidence: Some(Confidence::Exact),
                        selected_uri: Some("spotify:track:shared".into()),
                        candidates: Default::default(),
                        track_matches: BTreeMap::from([(
                            row.stable_id.clone(),
                            "spotify:track:shared".into(),
                        )]),
                    })
                    .collect();
                service
                    .set_matches("user", "spotify", batch_id, results, None)
                    .await
            }
        }
    })
    .await
    .unwrap();

    assert_eq!(summary.album_entities, 0);
    assert_eq!(summary.track_entities, 1);
    assert_eq!(
        *order.lock().await,
        vec![
            ("Artist A".into(), "Album A".into()),
            ("Artist B".into(), "Album B".into()),
            ("Artist C".into(), "Album C".into()),
        ]
    );
}

#[tokio::test]
async fn collection_batches_do_not_search_spotify_automatically() {
    let client = retune_spotify::client::fake_client([], "");
    let rows = vec![SourceRow {
        stable_id: "artist\u{1f}\u{1f}one".into(),
        artist: "Various Artists".into(),
        album: String::new(),
        track: "One".into(),
        variants: Vec::new(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    }];
    let matches = match_batch(&client, "Artist", "", true, &rows)
        .await
        .unwrap();
    let session = collection_session(&rows);
    assert!(collection_album_seed_rows(&session, 1, "Various Artists", "").is_none());
    assert!(matches.is_empty());
    assert!(client.transport().requests().is_empty());
}

#[tokio::test]
async fn named_collection_batches_seed_once_from_the_representative_release() {
    let mut rows = Vec::new();
    aggregate_scrobbles(
        &mut rows,
        &[
            scrobble("John Barry", "Out of Africa", "Main Title", 1),
            scrobble("John Barry", "Out of Africa", "Main Title", 2),
            scrobble("John Barry", "Out of Africa", "Safari", 3),
            scrobble("John Barry", "Out of Africa", "Safari", 4),
            scrobble(
                "John Barry",
                "Out of Africa (Soundtrack from the Motion Picture)",
                "Main Title",
                5,
            ),
            scrobble(
                "John Barry",
                "Out of Africa (Soundtrack from the Motion Picture)",
                "Safari",
                6,
            ),
        ],
    );
    let mut session = collection_session(&rows);
    let batch = review_batches(&session).remove(0);
    let projection = batch_projection(&batch, &batch_rows(&batch, &source_row_map(&session)));
    assert!(projection.collection_shaped);
    assert_eq!(projection.representative_album, "Out of Africa");

    let seed_rows = collection_album_seed_rows(
        &session,
        batch.page,
        &projection.representative_artist,
        &projection.representative_album,
    )
    .unwrap();
    assert_eq!(seed_rows.len(), 2);

    let client = fake_client(
        [
            album_search_response(vec![album_summary_json(
                "outofafrica",
                "Out of Africa",
                "John Barry",
                2,
            )]),
            album_response(
                "outofafrica",
                "Out of Africa",
                "John Barry",
                &["Main Title", "Safari"],
            ),
        ],
        "",
    );
    let (candidates, selected_uri) = automatic_collection_album_seed(
        &client,
        &projection.representative_artist,
        &projection.representative_album,
        &seed_rows,
    )
    .await
    .unwrap();
    assert_eq!(selected_uri.as_deref(), Some("spotify:album:outofafrica"));
    assert_eq!(candidates.len(), 1);
    assert_eq!(client.transport().requests().len(), 2);
    assert!(client.transport().requests()[0].url.contains("type=album"));
    assert!(client
        .transport()
        .requests()
        .iter()
        .all(|request| !request.url.contains("type=track")));

    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    session.collection_album_matches.clear();
    let target =
        CollectionTarget::capture(&session, batch.page, &projection.representative_artist).unwrap();
    service.save(session).await.unwrap();
    service
        .seed_collection_albums(
            "user",
            "spotify",
            target,
            candidates,
            None,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();

    let seeded = service.snapshot().await.unwrap();
    assert_eq!(
        seeded.collection_album_matches[&batch.page].selected_album_uris,
        vec!["spotify:album:outofafrica"]
    );
    assert!(seeded.rows.iter().all(|row| {
        seeded
            .matches
            .get(&row.stable_id)
            .and_then(|result| matched_track_uri(result, &row.stable_id))
            .is_some()
    }));
    assert!(collection_album_seed_rows(
        &seeded,
        batch.page,
        &projection.representative_artist,
        &projection.representative_album,
    )
    .is_none());
    service
        .remove_collection_album(
            "user",
            "spotify",
            batch.page,
            &projection.representative_artist,
            "spotify:album:outofafrica",
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    service
        .rerank_collection_batch(
            batch.page,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    let removed = service.snapshot().await.unwrap();
    assert!(removed.collection_album_matches[&batch.page]
        .selected_album_uris
        .is_empty());
    assert!(removed.collection_album_matches[&batch.page].automatic_selection_disabled);
}

#[tokio::test]
async fn track_picker_preserves_spotify_order_and_duration_through_cache_and_rerank() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let row = collection_row("Cascada", "Miracle");
    service
        .save(collection_session(std::slice::from_ref(&row)))
        .await
        .unwrap();
    let tracks = [
        ("z", "Miracle - Original Mix", 368000),
        ("y", "Miracle", 218000),
        ("a", "Miracle", 219000),
    ];
    let client = Arc::new(fake_client(
        [retune_spotify::client::Response::json(
            200,
            serde_json::json!({
                "tracks": { "items": tracks.iter().map(|(id, name, duration)| serde_json::json!({
                    "id": id, "uri": format!("spotify:track:{id}"), "name": name, "duration_ms": duration,
                    "artists": [{"id": "cascada", "name": "Cascada"}],
                    "album": {"id": "album", "uri": "spotify:album:album", "name": "Album"}
                })).collect::<Vec<_>>(), "next": null, "total": 3 }
            }),
        )],
        "",
    ));
    for expected_source in [
        retune_spotify::client::SearchSource::Network,
        retune_spotify::client::SearchSource::Cache,
    ] {
        let (page, source) = change_import_track_with_source(
            &service,
            &lastfm,
            &state.spotify_membership,
            &state.library,
            &|| Ok(Arc::clone(&client)),
            &|| Ok(true),
            1,
            &row.stable_id,
            "cascada miracle",
        )
        .await
        .unwrap();
        assert_eq!(source, expected_source);
        let page = page.unwrap();
        let candidates = &page.rows[0].match_result.as_ref().unwrap().candidates;
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.uri.as_str())
                .collect::<Vec<_>>(),
            vec!["spotify:track:z", "spotify:track:y", "spotify:track:a"]
        );
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| candidate.track_durations[0])
                .collect::<Vec<_>>(),
            vec![368, 218, 219]
        );
        assert_eq!(candidates[0].relation, Some(AlbumRelation::SameSongs));
        assert_eq!(candidates[1].relation, Some(AlbumRelation::BestMatch));
        service
            .rerank_collection_batch(
                1,
                &CollectionMembership::default(),
                &LastFmMappings::default(),
            )
            .await
            .unwrap();
        let refreshed = service.page(1, "Cascada", "").await.unwrap();
        assert_eq!(
            &refreshed.rows[0].match_result.as_ref().unwrap().candidates,
            candidates
        );
    }
    assert_eq!(client.transport().requests().len(), 1);
    assert_eq!(
        Service::new(directory.path()).snapshot().await,
        service.snapshot().await
    );
    let mut legacy = serde_json::to_value(
        &service.snapshot().await.unwrap().matches[&row.stable_id].candidates[0],
    )
    .unwrap();
    legacy.as_object_mut().unwrap().remove("trackDurations");
    assert!(serde_json::from_value::<AlbumCandidate>(legacy)
        .unwrap()
        .track_durations
        .is_empty());
}

#[tokio::test]
async fn collection_album_search_and_preview_use_bounded_requests_and_cached_edits_are_local() {
    let client = retune_spotify::client::fake_client(
        [
            retune_spotify::client::Response::json(
                200,
                serde_json::json!({
                    "albums": {
                        "items": [{
                            "id": "album",
                            "uri": "spotify:album:album",
                            "name": "Album",
                            "artists": [{"id": "artist", "name": "Artist"}],
                            "album_type": "album",
                            "release_date": "2024",
                            "total_tracks": 1,
                            "tracks": {"items": [], "next": null, "total": 1}
                        }],
                        "next": null,
                        "total": 1
                    }
                }),
            ),
            retune_spotify::client::Response::json(
                200,
                serde_json::json!({
                    "id": "album",
                    "uri": "spotify:album:album",
                    "name": "Album",
                    "artists": [{"id": "artist", "name": "Artist"}],
                    "release_date": "2024",
                    "total_tracks": 1,
                    "tracks": {
                        "items": [{
                            "uri": "spotify:track:one",
                            "name": "One",
                            "artists": [{"id": "artist", "name": "Artist"}],
                            "track_number": 1,
                            "duration_ms": 180000
                        }],
                        "next": null,
                        "total": 1
                    }
                }),
            ),
        ],
        "",
    );
    let summaries = crate::spotify_provider::search_albums(&client, "Artist Album")
        .await
        .unwrap();
    assert_eq!(summaries.items.len(), 1);
    assert!(client.transport().requests()[0].url.contains("type=album"));
    let album = client.album("album").await.unwrap();
    let candidate = collection_album_candidate(&album, &CollectionMembership::default());
    assert_eq!(candidate.matching.track_uris, vec!["spotify:track:one"]);
    assert_eq!(
        serde_json::to_value(&candidate).unwrap()["trackDurations"],
        serde_json::json!([180])
    );
    assert_eq!(
        album_track_candidate(&candidate.matching, "spotify:track:one", false)
            .unwrap()
            .track_durations,
        vec![180]
    );

    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .save(collection_session(&[collection_test_row("One")]))
        .await
        .unwrap();
    service
        .cache_collection_album("user", "spotify", 1, "Artist", candidate.clone())
        .await
        .unwrap();
    let cached_revisit = service.page(1, "Artist", "").await.unwrap();
    assert_eq!(cached_revisit.collection.unwrap().cached_albums.len(), 1);
    service
        .add_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            &candidate.matching.uri,
            None,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    assert!(service
        .remove_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            "spotify:album:missing",
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .is_err());
    assert_eq!(
        service.snapshot().await.unwrap().collection_album_matches[&1].selected_album_uris,
        vec![candidate.matching.uri.clone()]
    );
    service
        .remove_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            &candidate.matching.uri,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    assert_eq!(client.transport().requests().len(), 2);
    assert!(client
        .transport()
        .requests()
        .iter()
        .all(|request| request.method == retune_spotify::client::Method::Get));
    assert!(service
        .add_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            "spotify:album:uncached",
            None,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .is_err());
    assert!(
        service.snapshot().await.unwrap().collection_album_matches[&1]
            .selected_album_uris
            .is_empty()
    );
}

#[tokio::test]
async fn direct_collection_add_fetches_once_then_cached_add_is_local() {
    let client = retune_spotify::client::fake_client(
        [retune_spotify::client::Response::json(
            200,
            serde_json::json!({
                "id": "album",
                "uri": "spotify:album:album",
                "name": "Album",
                "artists": [{"id": "artist", "name": "Artist"}],
                "release_date": "2024",
                "total_tracks": 1,
                "tracks": {
                    "items": [{
                        "uri": "spotify:track:one",
                        "name": "One",
                        "artists": [{"id": "artist", "name": "Artist"}],
                        "track_number": 1,
                        "duration_ms": 180000
                    }],
                    "next": null,
                    "total": 1
                }
            }),
        )],
        "",
    );
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .save(collection_session(&[collection_test_row("One")]))
        .await
        .unwrap();

    let album = fetch_complete_collection_album(&client, "spotify:album:album")
        .await
        .unwrap();
    let candidate = collection_album_candidate(&album, &CollectionMembership::default());
    service
        .add_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            "spotify:album:album",
            Some(candidate),
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    assert_eq!(client.transport().requests().len(), 1);
    assert!(client
        .transport()
        .requests()
        .iter()
        .all(|request| request.method == retune_spotify::client::Method::Get));
    let snapshot = service.snapshot().await.unwrap();
    assert_eq!(
        snapshot.collection_album_matches[&1].selected_album_uris,
        vec![String::from("spotify:album:album")]
    );
    assert_eq!(
        snapshot
            .matches
            .values()
            .next()
            .unwrap()
            .track_matches
            .values()
            .next(),
        Some(&String::from("spotify:track:one"))
    );

    service
        .remove_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            "spotify:album:album",
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    service
        .add_collection_album(
            "user",
            "spotify",
            1,
            "Artist",
            "spotify:album:album",
            None,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    assert_eq!(client.transport().requests().len(), 1);

    let incomplete_client = retune_spotify::client::fake_client(
        [retune_spotify::client::Response::json(
            200,
            serde_json::json!({
                "id": "album",
                "uri": "spotify:album:album",
                "name": "Album",
                "total_tracks": 2,
                "tracks": {"items": [{"uri": "spotify:track:one", "name": "One"}], "next": null, "total": 2}
            }),
        )],
        "",
    );
    assert!(
        fetch_complete_collection_album(&incomplete_client, "spotify:album:album")
            .await
            .is_err()
    );
    assert_eq!(incomplete_client.transport().requests().len(), 1);
    assert!(incomplete_client
        .transport()
        .requests()
        .iter()
        .all(|request| request.method == retune_spotify::client::Method::Get));
    let failed_dir = tempfile::tempdir().unwrap();
    let failed_service = Service::new(failed_dir.path());
    failed_service
        .save(collection_session(&[collection_test_row("One")]))
        .await
        .unwrap();

    let failing_client = retune_spotify::client::fake_client(
        [retune_spotify::client::Response::json(
            404,
            serde_json::json!({}),
        )],
        "",
    );
    assert!(
        fetch_complete_collection_album(&failing_client, "spotify:album:failed")
            .await
            .is_err()
    );
    assert!(failing_client
        .transport()
        .requests()
        .iter()
        .all(|request| request.method == retune_spotify::client::Method::Get));
    let failed_session = failed_service.snapshot().await.unwrap();
    assert!(failed_session
        .collection_album_matches
        .get(&1)
        .map(|state| state.selected_album_uris.is_empty())
        .unwrap_or(true));
}

#[tokio::test]
async fn literal_singles_release_batch_keeps_album_matching() {
    let client = retune_spotify::client::fake_client(
        [
            retune_spotify::client::Response::json(
                200,
                serde_json::json!({
                    "albums": {
                        "items": [{
                            "id": "album",
                            "uri": "spotify:album:album",
                            "name": "Singles",
                            "artists": [{"id": "artist", "name": "Artist"}],
                            "album_type": "album",
                            "release_date": "2024",
                            "total_tracks": 1,
                            "tracks": {"items": [], "next": null, "total": 1}
                        }],
                        "next": null,
                        "total": 1
                    }
                }),
            ),
            retune_spotify::client::Response::json(
                200,
                serde_json::json!({
                    "id": "album",
                    "uri": "spotify:album:album",
                    "name": "Singles",
                    "artists": [],
                    "release_date": "2024",
                    "total_tracks": 1,
                    "tracks": {
                        "items": [{
                            "uri": "spotify:track:one",
                            "name": "One",
                            "artists": []
                        }],
                        "next": null,
                        "total": 1
                    }
                }),
            ),
        ],
        "",
    );
    let rows = vec![SourceRow {
        stable_id: source_id("Artist", "Singles", "One"),
        artist: "Artist".into(),
        album: "Singles".into(),
        track: "One".into(),
        variants: Vec::new(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    }];
    let matches = match_batch(&client, "Artist", "Singles", false, &rows)
        .await
        .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(
        matches[0].search_term,
        album_search_term("Artist", "Singles")
    );
    assert_eq!(matches[0].candidates.len(), 1);
    assert_eq!(matches[0].candidates[0].uri, "spotify:album:album");
    assert_eq!(
        matches[0].candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );
    let requests = client.transport().requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[0].url.contains("type=album"));
    assert!(requests[1].url.contains("/albums/album"));
    assert!(requests
        .iter()
        .all(|request| !request.url.contains("type=track")));
}

#[tokio::test]
async fn unsupported_album_summaries_do_not_hydrate_tracks() {
    let client = fake_client(
        [album_search_response(vec![album_summary_json(
            "unsupported",
            "Unrelated Release",
            "Artist",
            3,
        )])],
        "",
    );
    let source_tracks = vec!["One".to_owned(), "Two".to_owned()];

    let candidates = album_candidates(
        &client,
        "album search",
        Some("Wanted Release"),
        Some("Artist"),
        &source_tracks,
    )
    .await
    .unwrap();

    assert!(candidates.is_empty());
    let requests = client.transport().requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.contains("type=album"));
    assert!(!requests[0].url.contains("/albums/"));
}

#[tokio::test]
async fn smaller_release_is_hydrated_and_selected_when_source_rows_collapse() {
    let eleven_tracks = [
        "Briefly",
        "I Do",
        "Juarez",
        "Rolling",
        "A Lifetime",
        "Recognize",
        "Get You In",
        "Sincerely, Me",
        "Extra Ordinary",
        "King of New Orleans",
        "Closer",
    ];
    let mut thirteen_tracks = eleven_tracks.to_vec();
    thirteen_tracks.extend(["Bonus One", "Bonus Two"]);
    let source_tracks = eleven_tracks
        .into_iter()
        .chain([
            "Briefly - Closer",
            "I Do - Closer",
            "Juarez - Closer",
            "Rolling - Closer",
            "A Lifetime - Closer",
        ])
        .collect::<Vec<_>>();
    let rows = source_tracks
        .iter()
        .enumerate()
        .map(|(index, track)| SourceRow {
            stable_id: format!("closer-{index}"),
            artist: "Better Than Ezra".into(),
            album: "Closer".into(),
            track: (*track).into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        })
        .collect::<Vec<_>>();
    let client = fake_client(
        [
            album_search_response(vec![
                album_summary_json("thirteen", "Closer", "Better Than Ezra", 13),
                album_summary_json("eleven", "Closer", "Better Than Ezra", 11),
            ]),
            album_response("thirteen", "Closer", "Better Than Ezra", &thirteen_tracks),
            album_response("eleven", "Closer", "Better Than Ezra", &eleven_tracks),
        ],
        "",
    );

    let matches = match_batch(&client, "Better Than Ezra", "Closer", false, &rows)
        .await
        .unwrap();

    assert!(matches
        .iter()
        .all(|result| result.selected_uri.as_deref() == Some("spotify:album:eleven")));
    assert_eq!(client.transport().requests().len(), 3);
}

#[tokio::test]
async fn album_summary_gate_uses_strongest_tier_and_hydrates_only_three_in_order() {
    let summaries = vec![
        album_summary_json("wrongartist", "Target", "Other Artist", 3),
        album_summary_json("compatibleexact", "Target", "Artist", 3),
        album_summary_json("compatiblelarger", "Target", "Artist", 4),
        album_summary_json("compatiblelargest", "Target", "Artist", 5),
        album_summary_json("contained", "Target Deluxe", "Artist", 3),
    ];
    let source_tracks = vec!["One".to_owned(), "Two".to_owned(), "Three".to_owned()];
    let client = fake_client(
        [
            album_search_response(summaries),
            album_response(
                "compatibleexact",
                "Target",
                "Artist",
                &["One", "Two", "Three"],
            ),
            album_response(
                "wrongartist",
                "Target",
                "Other Artist",
                &["One", "Two", "Three"],
            ),
            album_response(
                "compatiblelarger",
                "Target",
                "Artist",
                &["One", "Two", "Three"],
            ),
        ],
        "",
    );

    let candidates = album_candidates(
        &client,
        "album search",
        Some("Target"),
        Some("Artist"),
        &source_tracks,
    )
    .await
    .unwrap();

    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.uri.as_str())
            .collect::<Vec<_>>(),
        vec![
            "spotify:album:compatibleexact",
            "spotify:album:wrongartist",
            "spotify:album:compatiblelarger",
        ]
    );
    assert_eq!(client.transport().requests().len(), 4);
    assert!(client
        .transport()
        .requests()
        .iter()
        .skip(1)
        .all(|request| request.url.contains("/albums/")));
}

#[tokio::test]
async fn christmas_album_alias_is_supported_by_summary_title_evidence() {
    let source_tracks = vec!["Song One".to_owned(), "Song Two".to_owned()];
    let client = fake_client(
        [
            album_search_response(vec![album_summary_json(
                "sounds",
                "Sounds of Christmas",
                "Johnny Mathis",
                12,
            )]),
            album_response(
                "sounds",
                "Sounds of Christmas",
                "Johnny Mathis",
                &["Song One", "Song Two"],
            ),
        ],
        "",
    );

    let candidates = album_candidates(
        &client,
        "album search",
        Some("For Christmas"),
        Some("Johnny Mathis"),
        &source_tracks,
    )
    .await
    .unwrap();

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].name, "Sounds of Christmas");
    assert_eq!(client.transport().requests().len(), 2);
}

#[tokio::test]
async fn explicit_album_search_hydrates_an_unsupported_named_summary() {
    let client = fake_client(
        [
            album_search_response(vec![album_summary_json(
                "alternate",
                "Alternate Release",
                "Artist",
                1,
            )]),
            album_response("alternate", "Alternate Release", "Artist", &["One"]),
        ],
        "",
    );

    let candidates = album_candidates(
        &client,
        "alternate release",
        None,
        None,
        &["One".to_owned()],
    )
    .await
    .unwrap();

    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].uri, "spotify:album:alternate");
    assert_eq!(client.transport().requests().len(), 2);
}

#[test]
fn collection_match_set_maps_unique_union_and_deduplicates_track_uris() {
    let rows = vec![collection_test_row("One"), collection_test_row("Two")];
    let mut session = collection_session(&rows);
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[
            ("One", "spotify:track:one"),
            ("Shared", "spotify:track:shared"),
        ],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[
            ("Shared", "spotify:track:shared"),
            ("Two", "spotify:track:two"),
        ],
    );
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![first.clone(), second.clone()],
            selected_album_uris: vec![first.matching.uri.clone(), second.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    session.batches[0].representative_album = Some("Grouped Release".into());
    let selected = collection_selected_albums(&session, 1);
    let candidates = collection_track_candidates(&selected, &CollectionMembership::default());
    assert_eq!(candidates.len(), 3);

    for row in &rows {
        let result = ratify_collection_result_with_selected_albums(
            row,
            collection_match(row),
            &selected,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        );
        let expected = match row.track.as_str() {
            "One" => "spotify:track:one",
            "Two" => "spotify:track:two",
            _ => unreachable!(),
        };
        assert_eq!(result.confidence, Some(Confidence::Exact));
        assert_eq!(
            result.track_matches.get(&row.stable_id).map(String::as_str),
            Some(expected)
        );
    }

    session.matches.remove(&rows[0].stable_id);
    let identity =
        select_match_in_session(&mut session, 1, &rows[0].stable_id, "spotify:track:shared")
            .unwrap();
    assert_eq!(identity, ("Artist".into(), "Grouped Release".into()));
    let result = &session.matches[&rows[0].stable_id];
    assert_eq!(result.search_term, "track:\"One\" artist:\"Artist\"");
    assert_eq!(
        result
            .track_matches
            .get(&rows[0].stable_id)
            .map(String::as_str),
        Some("spotify:track:shared")
    );
    assert!(result
        .candidates
        .iter()
        .any(|candidate| candidate.uri == "spotify:track:shared"));
    assert!(select_match_in_session(
        &mut session,
        1,
        &rows[0].stable_id,
        "spotify:track:not-selected",
    )
    .is_err());
}

#[test]
fn picker_rejects_a_later_selection_from_another_batch() {
    let rows = [collection_test_row("One"), collection_test_row("Two")];
    let mut session = collection_session(&rows);
    let mut second = session.batches[0].clone();
    second.page = 2;
    second.source_ids = session.batches[0].source_ids.split_off(1);
    session.batches.push(second);
    let uri = "spotify:track:one";
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .candidates_mut()
        .push(collection_candidate(uri, "One", "Artist", false));
    let picks = rows
        .each_ref()
        .map(|row| (row.stable_id.clone(), uri.to_owned()));
    assert_eq!(
        select_matches_in_session(session, 1, &picks)
            .err()
            .unwrap()
            .reason,
        MessageCode::ImportReviewChanged
    );
}

#[test]
fn manual_track_candidate_can_map_multiple_rows_in_one_batch() {
    let rows = vec![
        collection_test_row("One"),
        collection_test_row("One (alternate)"),
    ];
    let mut session = collection_session(&rows);
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .candidates = vec![AlbumCandidate {
        uri: "spotify:track:one".into(),
        name: "One".into(),
        artist: "Artist".into(),
        track_uris: vec!["spotify:track:one".into()],
        track_names: vec!["One".into()],
        track_artists: vec!["Artist".into()],
        track_albums: vec!["Release".into()],
        ..AlbumCandidate::default()
    }]
    .into();

    select_match_in_session(&mut session, 1, &rows[1].stable_id, "spotify:track:one").unwrap();

    assert_eq!(
        session.matches[&rows[1].stable_id].track_matches[&rows[1].stable_id],
        "spotify:track:one"
    );
}

#[tokio::test]
async fn chosen_track_shares_exact_variants_and_keeps_near_matches_as_local_suggestions() {
    let rows = [
        "Perfection – Shogun Remix",
        "Perfection (Shogun Remix)",
        "Perfection",
    ]
    .into_iter()
    .enumerate()
    .map(|(index, title)| SourceRow {
        stable_id: format!("source-{index}"),
        play_count: if index == 0 {
            5
        } else if index == 1 {
            107
        } else {
            1
        },
        ..collection_test_row(title)
    })
    .collect::<Vec<_>>();
    let target = "spotify:track:shogun";
    let mut session = collection_session(&rows);
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .candidates = vec![collection_candidate(
        target,
        &rows[0].track,
        "Artist",
        false,
    )]
    .into();
    session.matches.remove(&rows[1].stable_id);
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service.save(session).await.unwrap();
    service
        .select_match("user", "spotify", 1, &rows[0].stable_id, target)
        .await
        .unwrap();
    service.wait_for_queued_writes().await;
    let selected = service.snapshot().await.unwrap();
    let automatic = &selected.matches[&rows[1].stable_id];
    assert_eq!(automatic.track_matches[&rows[1].stable_id], target);
    assert_eq!(automatic.confidence, Some(Confidence::Exact));
    assert_eq!(automatic.selected_uri, None);
    assert!(selected.matches[&rows[2].stable_id].candidates.is_empty());
    assert!(selected.matches[&rows[2].stable_id]
        .track_matches
        .is_empty());
    assert_eq!(
        Service::new(directory.path()).snapshot().await,
        Some(selected)
    );

    service
        .rerank_collection_batch(
            1,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    let page = service.page(1, "Artist", "").await.unwrap();
    assert_eq!(page.fuzzy_groups[target].len(), 2);
    assert_eq!(page.resolved_counts[target], 112);
    let near = page
        .rows
        .iter()
        .find(|item| item.source.stable_id == rows[2].stable_id)
        .unwrap()
        .match_result
        .as_ref()
        .unwrap();
    assert!(near.track_matches.is_empty());
    assert_eq!(near.candidates[0].uri, target);
    assert_eq!(near.candidates[0].relation, Some(AlbumRelation::SameSongs));
    // Projection-only suggestions stay out of automatic matching on future reranks.
    assert!(
        service.snapshot().await.unwrap().matches[&rows[2].stable_id]
            .candidates
            .is_empty()
    );
    service
        .select_match("user", "spotify", 1, &rows[2].stable_id, target)
        .await
        .unwrap();
    assert_eq!(
        service.snapshot().await.unwrap().matches[&rows[2].stable_id]
            .selected_uri
            .as_deref(),
        Some(target)
    );
}

#[test]
fn cached_release_track_choice_is_shared_without_changing_the_selected_album() {
    let (mut session, mut rows, album) = selected_release_session();
    rows[1].track = "ONE".into();
    session.rows = rows.clone();
    for result in session.matches.values_mut() {
        result.track_matches.clear();
    }
    let (session, _) = select_matches_in_session(
        session,
        1,
        &[(rows[0].stable_id.clone(), "spotify:track:one".into())],
    )
    .unwrap();
    for row in &rows[..2] {
        let result = &session.matches[&row.stable_id];
        assert_eq!(result.selected_uri.as_deref(), Some(album.as_str()));
        assert_eq!(result.track_matches[&row.stable_id], "spotify:track:one");
        assert!(result
            .candidates
            .iter()
            .any(|candidate| candidate.uri == "spotify:track:one"));
    }
}

#[test]
fn shared_track_choices_preserve_ties_existing_mappings_ignored_decisions_and_batch_scope() {
    let rows = (0..8)
        .map(|index| SourceRow {
            stable_id: format!("source-{index}"),
            ..collection_test_row("Song")
        })
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    let mut other_batch = session.batches[0].clone();
    other_batch.page = 2;
    other_batch.source_ids = vec![rows[7].stable_id.clone()];
    session.batches[0].source_ids = rows[..7].iter().map(|row| row.stable_id.clone()).collect();
    session.batches.push(other_batch);
    for (index, uri) in [
        (0, "spotify:track:first"),
        (1, "spotify:track:second"),
        (3, "spotify:track:manual"),
    ] {
        session
            .matches
            .get_mut(&rows[index].stable_id)
            .unwrap()
            .candidates = vec![collection_candidate(uri, "Song", "Artist", false)].into();
    }
    session
        .matches
        .get_mut(&rows[2].stable_id)
        .unwrap()
        .candidates = vec![collection_candidate(
        "spotify:track:first",
        "Song",
        "Artist",
        false,
    )]
    .into();
    select_match_in_session(&mut session, 1, &rows[3].stable_id, "spotify:track:manual").unwrap();
    session
        .matches
        .get_mut(&rows[4].stable_id)
        .unwrap()
        .track_matches
        .insert(rows[4].stable_id.clone(), "spotify:track:accepted".into());
    session.decisions.insert(
        rows[4].stable_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.decisions.insert(
        rows[5].stable_id.clone(),
        RowDecision {
            status: RowStatus::IgnoredAlbum,
        },
    );
    session.rows[6].artist = "Other Artist".into();
    let protected = rows[3..]
        .iter()
        .map(|row| session.matches[&row.stable_id].clone())
        .collect::<Vec<_>>();
    let (session, _) = select_matches_in_session(
        session,
        1,
        &[
            (rows[0].stable_id.clone(), "spotify:track:first".into()),
            (rows[1].stable_id.clone(), "spotify:track:second".into()),
        ],
    )
    .unwrap();
    assert!(session.matches[&rows[2].stable_id].track_matches.is_empty());
    assert_eq!(session.matches[&rows[2].stable_id].candidates.len(), 3);
    assert!(session.matches[&rows[2].stable_id]
        .candidates
        .iter()
        .all(|candidate| candidate.relation == Some(AlbumRelation::BestMatch)));
    assert_eq!(
        rows[3..]
            .iter()
            .map(|row| session.matches[&row.stable_id].clone())
            .collect::<Vec<_>>(),
        protected
    );
}

#[test]
fn collection_match_set_keeps_distinct_editions_ambiguous() {
    let row = collection_test_row("One");
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[("One", "spotify:track:one-a")],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[("One", "spotify:track:one-b")],
    );
    let result = ratify_collection_result_with_selected_albums(
        &row,
        collection_match(&row),
        &[&first, &second],
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(result.confidence, None);
    assert!(result.track_matches.is_empty());
    assert_eq!(
        result
            .candidates
            .iter()
            .map(|candidate| candidate.uri.as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["spotify:track:one-a", "spotify:track:one-b"])
    );
}

#[test]
fn collection_match_set_maps_unique_near_titles_and_keeps_ties_ambiguous() {
    for (source, target) in [
        ("Away In A Manger", "Away In The Manger"),
        ("Auld Lang Syne", "Auld Lange Syne"),
    ] {
        let row = collection_test_row(source);
        let album = collection_album(
            "spotify:album:selected",
            "Artist",
            &[(target, "spotify:track:target")],
        );
        let result = ratify_collection_result_with_selected_albums(
            &row,
            collection_match(&row),
            &[&album],
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        );
        assert_eq!(
            result.track_matches.get(&row.stable_id).map(String::as_str),
            Some("spotify:track:target")
        );
    }

    let row = collection_test_row("Away In A Manger");
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[("Away In The Manger", "spotify:track:first")],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[("Away In Your Manger", "spotify:track:second")],
    );
    let result = ratify_collection_result_with_selected_albums(
        &row,
        collection_match(&row),
        &[&first, &second],
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(result.confidence, None);
    assert!(result.track_matches.is_empty());
}

#[test]
fn collection_match_precedence_preserves_accepted_and_manual_choices() {
    let row = collection_test_row("One");
    let album = collection_album(
        "spotify:album:selected",
        "Artist",
        &[("One", "spotify:track:album")],
    );
    let accepted_uri = "spotify:track:accepted";
    let accepted = LastFmMappings {
        track_mappings: BTreeMap::from([(source_id("Artist", "", "One"), accepted_uri.into())]),
        ..LastFmMappings::default()
    };
    let accepted_result = ratify_collection_result_with_selected_albums(
        &row,
        collection_match(&row),
        &[&album],
        &CollectionMembership::default(),
        &accepted,
    );
    assert_eq!(
        accepted_result.track_matches.get(&row.stable_id),
        Some(&accepted_uri.to_owned())
    );

    let manual_uri = "spotify:track:manual";
    let mut manual = collection_match(&row);
    manual.selected_uri = Some(manual_uri.into());
    manual.candidates_mut().push(AlbumCandidate {
        uri: manual_uri.into(),
        name: row.track.clone(),
        artist: row.artist.clone(),
        track_uris: vec![manual_uri.into()],
        track_names: vec![row.track.clone()],
        track_artists: vec![row.artist.clone()],
        track_albums: vec![String::new()],
        ..AlbumCandidate::default()
    });
    let manual_result = ratify_collection_result_with_selected_albums(
        &row,
        manual,
        &[&album],
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(manual_result.selected_uri.as_deref(), Some(manual_uri));
    assert!(manual_result.track_matches.is_empty());
}

#[test]
fn collection_match_set_recomputes_automatic_rows_on_add_and_remove() {
    let row = collection_test_row("One");
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[("One", "spotify:track:first")],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[("One", "spotify:track:second")],
    );
    let mut session = collection_session(std::slice::from_ref(&row));
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![first.clone(), second.clone()],
            selected_album_uris: vec![first.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    let membership = CollectionMembership::default();
    let mappings = LastFmMappings::default();
    session.matches.remove(&row.stable_id);
    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    assert_eq!(
        session.matches[&row.stable_id]
            .track_matches
            .get(&row.stable_id)
            .map(String::as_str),
        Some("spotify:track:first")
    );

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .push(second.matching.uri.clone());
    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    assert!(session.matches[&row.stable_id].track_matches.is_empty());

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .retain(|uri| uri == &second.matching.uri);
    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    assert_eq!(
        session.matches[&row.stable_id]
            .track_matches
            .get(&row.stable_id)
            .map(String::as_str),
        Some("spotify:track:second")
    );
}

#[test]
fn previewing_unselected_album_preserves_baseline_automatic_match() {
    let row = collection_test_row("One");
    let shared_uri = "spotify:track:shared";
    let preview = collection_album("spotify:album:preview", "Artist", &[("One", shared_uri)]);
    let mut baseline = collection_match(&row);
    baseline.candidates_mut().push(AlbumCandidate {
        uri: shared_uri.into(),
        name: "One".into(),
        artist: "Artist".into(),
        track_uris: vec![shared_uri.into()],
        track_names: vec!["One".into()],
        track_artists: vec!["Artist".into()],
        track_albums: vec!["Baseline search result".into()],
        ..AlbumCandidate::default()
    });
    let membership = CollectionMembership::default();
    let mappings = LastFmMappings::default();
    let mut session = collection_session(std::slice::from_ref(&row));
    session.matches.insert(
        row.stable_id.clone(),
        ratify_collection_result(&row, baseline, &membership, &mappings),
    );
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![preview],
            selected_album_uris: Vec::new(),
            ..CollectionAlbumMatchState::default()
        },
    );

    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    let result = &session.matches[&row.stable_id];
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some(shared_uri)
    );
    assert_eq!(
        result.candidates[0].track_albums,
        vec!["Baseline search result".to_owned()]
    );
    assert!(session.collection_album_matches[&1]
        .injected_candidate_uris
        .is_empty());
}

#[test]
fn selected_album_overlap_with_baseline_candidate_preserves_fallback_after_removal() {
    let row = collection_test_row("One");
    let shared_uri = "spotify:track:shared";
    let selected = collection_album("spotify:album:selected", "Artist", &[("One", shared_uri)]);
    let mut baseline = collection_match(&row);
    baseline.candidates_mut().push(AlbumCandidate {
        uri: shared_uri.into(),
        name: "One".into(),
        artist: "Artist".into(),
        in_library: true,
        track_uris: vec![shared_uri.into()],
        track_names: vec!["One".into()],
        track_artists: vec!["Artist".into()],
        track_albums: vec!["Library fallback".into()],
        ..AlbumCandidate::default()
    });
    let membership = CollectionMembership {
        track_uris: BTreeSet::from([shared_uri.to_owned()]),
        ..CollectionMembership::default()
    };
    let mappings = LastFmMappings::default();
    let mut session = collection_session(std::slice::from_ref(&row));
    session.matches.insert(
        row.stable_id.clone(),
        ratify_collection_result(&row, baseline, &membership, &mappings),
    );
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![selected.clone()],
            selected_album_uris: vec![selected.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );

    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    assert_eq!(
        session.matches[&row.stable_id]
            .track_matches
            .get(&row.stable_id)
            .map(String::as_str),
        Some(shared_uri)
    );
    assert_eq!(
        session.matches[&row.stable_id].candidates[0].track_albums,
        vec!["Library fallback".to_owned()]
    );
    assert!(session.collection_album_matches[&1]
        .injected_candidate_uris
        .is_empty());

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .clear();
    rerank_collection_session(&mut session, 1, &membership, &mappings).unwrap();
    assert_eq!(
        session.matches[&row.stable_id]
            .track_matches
            .get(&row.stable_id)
            .map(String::as_str),
        Some(shared_uri)
    );
    assert_eq!(
        session.matches[&row.stable_id].candidates[0].track_albums,
        vec!["Library fallback".to_owned()]
    );
}

#[tokio::test]
async fn removing_all_collection_albums_drops_old_automatic_matches_but_keeps_durable_choices() {
    let rows = vec![
        collection_test_row("One"),
        collection_test_row("Manual"),
        collection_test_row("Accepted"),
    ];
    let album = collection_album(
        "spotify:album:first",
        "Artist",
        &[("One", "spotify:track:album-one")],
    );
    let manual_uri = "spotify:track:manual";
    let accepted_uri = "spotify:track:accepted";
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![album.clone()],
            selected_album_uris: vec![album.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    let manual = session.matches.get_mut(&rows[1].stable_id).unwrap();
    manual.selected_uri = Some(manual_uri.into());
    manual.candidates_mut().push(AlbumCandidate {
        uri: manual_uri.into(),
        name: "Manual".into(),
        artist: "Artist".into(),
        track_uris: vec![manual_uri.into()],
        track_names: vec!["Manual".into()],
        track_artists: vec!["Artist".into()],
        track_albums: vec![String::new()],
        ..AlbumCandidate::default()
    });
    let mappings = LastFmMappings {
        track_mappings: BTreeMap::from([(
            source_id("Artist", "", "Accepted"),
            accepted_uri.into(),
        )]),
        ..LastFmMappings::default()
    };
    rerank_collection_session(&mut session, 1, &CollectionMembership::default(), &mappings)
        .unwrap();
    assert_eq!(
        session.matches[&rows[0].stable_id]
            .track_matches
            .get(&rows[0].stable_id)
            .map(String::as_str),
        Some("spotify:track:album-one")
    );
    assert_eq!(
        session.collection_album_matches[&1].injected_candidate_uris[&rows[0].stable_id],
        BTreeSet::from(["spotify:track:album-one".to_owned()])
    );

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .clear();
    rerank_collection_session(&mut session, 1, &CollectionMembership::default(), &mappings)
        .unwrap();
    assert!(!session.matches[&rows[0].stable_id]
        .track_matches
        .contains_key(&rows[0].stable_id));
    assert!(!session.matches[&rows[0].stable_id]
        .candidates
        .iter()
        .any(|candidate| candidate.uri == "spotify:track:album-one"));
    assert!(session.collection_album_matches[&1]
        .injected_candidate_uris
        .is_empty());
    assert_eq!(
        session.matches[&rows[1].stable_id].selected_uri.as_deref(),
        Some(manual_uri)
    );
    assert_eq!(
        session.matches[&rows[2].stable_id]
            .track_matches
            .get(&rows[2].stable_id)
            .map(String::as_str),
        Some(accepted_uri)
    );
}

#[tokio::test]
async fn collection_album_cache_validates_source_artist_not_spotify_album_artist() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service
        .save(collection_session(&[collection_test_row("One")]))
        .await
        .unwrap();
    let candidate = collection_album(
        "spotify:album:various",
        "Various Artists",
        &[("One", "spotify:track:one")],
    );
    service
        .cache_collection_album("user", "spotify", 1, "Other Artist", candidate.clone())
        .await
        .unwrap_err();
    service
        .cache_collection_album("user", "spotify", 1, "Artist", candidate.clone())
        .await
        .unwrap();
    assert_eq!(
        service.snapshot().await.unwrap().collection_album_matches[&1].cached_candidates,
        vec![candidate.clone()]
    );
    let stale = collection_album(
        "spotify:album:stale",
        "Various Artists",
        &[("One", "spotify:track:stale")],
    );
    assert!(service
        .cache_collection_album("user", "spotify", 1, "Other Artist", stale)
        .await
        .is_err());
    assert_eq!(
        service.snapshot().await.unwrap().collection_album_matches[&1].cached_candidates,
        vec![candidate]
    );
}

#[test]
fn selected_album_exact_title_outweighs_track_artist_credit() {
    let row = collection_test_row("One");
    let wrong_artist = collection_album(
        "spotify:album:other",
        "Other Artist",
        &[("One", "spotify:track:other")],
    );
    let result = ratify_collection_result_with_selected_albums(
        &row,
        collection_match(&row),
        &[&wrong_artist],
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(result.confidence, Some(Confidence::Exact));
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:other")
    );
    assert_eq!(
        result.candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );

    let mut manually_selected = collection_match(&row);
    manually_selected.selected_uri = Some("spotify:track:other".into());
    manually_selected.confidence = Some(Confidence::Low);
    manually_selected.track_matches =
        BTreeMap::from([(row.stable_id.clone(), "spotify:track:other".into())]);
    manually_selected.candidates =
        collection_track_candidates(&[&wrong_artist], &CollectionMembership::default()).into();
    let result = ratify_collection_result_with_selected_albums(
        &row,
        manually_selected,
        &[&wrong_artist],
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(result.selected_uri.as_deref(), Some("spotify:track:other"));
    assert_eq!(result.confidence, Some(Confidence::Exact));
    assert_eq!(
        result.candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );

    let mut ordinary_search = collection_match(&row);
    ordinary_search.candidates =
        collection_track_candidates(&[&wrong_artist], &CollectionMembership::default()).into();
    let result = ratify_collection_result(
        &row,
        ordinary_search,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(result.confidence, Some(Confidence::Exact));
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:other")
    );
    assert_eq!(
        result.candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );
}

#[tokio::test]
async fn selecting_match_persists_and_projects_remaining_work_first() {
    let rows = vec![
        collection_test_row("Already"),
        collection_test_row("Needs"),
        collection_test_row("Later"),
    ];
    let mut session = collection_session(&rows);
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .track_matches =
        BTreeMap::from([(rows[0].stable_id.clone(), "spotify:track:already".into())]);
    session
        .matches
        .get_mut(&rows[1].stable_id)
        .unwrap()
        .candidates = vec![exact_collection_track(&rows[1], "spotify:track:needs")].into();
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service.save(session).await.unwrap();

    let before = service.page(1, "Artist", "").await.unwrap();
    assert_eq!(
        before
            .rows
            .iter()
            .map(|item| item.source.track.as_str())
            .collect::<Vec<_>>(),
        vec!["Needs", "Later", "Already"]
    );

    service
        .select_match(
            "user",
            "spotify",
            1,
            &rows[1].stable_id,
            "spotify:track:needs",
        )
        .await
        .unwrap();
    let after = service.page(1, "Artist", "").await.unwrap();
    assert_eq!(
        after
            .rows
            .iter()
            .map(|item| item.source.track.as_str())
            .collect::<Vec<_>>(),
        vec!["Later", "Already", "Needs"]
    );
    assert_eq!(
        after.rows[2]
            .match_result
            .as_ref()
            .and_then(|result| result.track_matches.get(&rows[1].stable_id))
            .map(String::as_str),
        Some("spotify:track:needs")
    );
    assert_eq!(
        service.snapshot().await.unwrap().matches[&rows[1].stable_id]
            .track_matches
            .get(&rows[1].stable_id)
            .map(String::as_str),
        Some("spotify:track:needs")
    );
}

#[tokio::test]
async fn selecting_suggested_matches_is_atomic_and_projects_the_updated_page() {
    let rows = vec![collection_test_row("One"), collection_test_row("Two")];
    let mut session = collection_session(&rows);
    for (row, uri) in rows.iter().zip(["spotify:track:one", "spotify:track:two"]) {
        session.matches.get_mut(&row.stable_id).unwrap().candidates =
            vec![exact_collection_track(row, uri)].into();
    }
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service.save(session).await.unwrap();

    assert!(service
        .select_matches(
            "user",
            "spotify",
            1,
            &[
                (rows[0].stable_id.clone(), "spotify:track:one".into()),
                (rows[1].stable_id.clone(), "spotify:track:missing".into()),
            ],
        )
        .await
        .is_err());
    assert!(
        service.snapshot().await.unwrap().matches[&rows[0].stable_id]
            .track_matches
            .is_empty()
    );

    service
        .select_matches(
            "user",
            "spotify",
            1,
            &[
                (rows[0].stable_id.clone(), "spotify:track:one".into()),
                (rows[1].stable_id.clone(), "spotify:track:two".into()),
            ],
        )
        .await
        .unwrap();
    let page = service.page(1, "Artist", "").await.unwrap();
    assert!(page.rows.iter().all(|item| {
        item.match_result
            .as_ref()
            .and_then(|result| result.track_matches.get(&item.source.stable_id))
            .is_some()
    }));
}

#[test]
fn legacy_v2_session_defaults_collection_match_state() {
    let session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
    let mut value = serde_json::to_value(session).unwrap();
    value
        .as_object_mut()
        .unwrap()
        .remove("collectionAlbumMatches");
    let restored: LastFmImportSessionV2 = serde_json::from_value(value).unwrap();
    assert!(restored.collection_album_matches.is_empty());
}

#[test]
fn legacy_v2_session_defaults_collection_match_metadata() {
    let row = collection_test_row("One");
    let mut session = collection_session(std::slice::from_ref(&row));
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: Vec::new(),
            selected_album_uris: Vec::new(),
            automatic_selection_disabled: false,
            full_album_choices: BTreeMap::new(),
            injected_candidate_uris: BTreeMap::from([(
                row.stable_id.clone(),
                BTreeSet::from(["spotify:track:injected".to_owned()]),
            )]),
        },
    );
    let mut value = serde_json::to_value(session).unwrap();
    let state = value["collectionAlbumMatches"]["1"]
        .as_object_mut()
        .unwrap();
    state.remove("automaticSelectionDisabled");
    state.remove("fullAlbumChoices");
    state.remove("injectedCandidateUris");
    let restored: LastFmImportSessionV2 = serde_json::from_value(value).unwrap();
    assert!(!restored.collection_album_matches[&1].automatic_selection_disabled);
    assert!(restored.collection_album_matches[&1]
        .full_album_choices
        .is_empty());
    assert!(restored.collection_album_matches[&1]
        .injected_candidate_uris
        .is_empty());
}

#[test]
fn collection_apply_plan_requires_one_selected_cached_album_and_uses_its_membership() {
    let rows = vec![collection_test_row("One"), collection_test_row("Two")];
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[
            ("One", "spotify:track:first-one"),
            ("Two", "spotify:track:first-two"),
        ],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[
            ("One", "spotify:track:second-one"),
            ("Two", "spotify:track:second-two"),
        ],
    );
    let mut session = collection_session(&rows);
    for (row, uri) in rows
        .iter()
        .zip(["spotify:track:first-one", "spotify:track:first-two"])
    {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches = BTreeMap::from([(row.stable_id.clone(), uri.into())]);
    }
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![first.clone(), second],
            selected_album_uris: vec![first.matching.uri.clone(), "spotify:album:second".into()],
            ..CollectionAlbumMatchState::default()
        },
    );
    let selected_ids = rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    let options = PageOptions {
        whole_album: true,
        ..PageOptions::default()
    };
    let error = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected_ids,
        false,
        options.clone(),
    )
    .unwrap_err();
    assert!(error.message.contains("one coherent Spotify album"));

    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris = vec!["spotify:album:first".into()];
    let plan = build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected_ids,
        false,
        options,
    )
    .unwrap();
    assert_eq!(
        plan.membership,
        ApplyMembership::Album {
            uri: "spotify:album:first".into(),
            name: first.matching.name.clone(),
            artist: "Artist".into(),
        }
    );
    assert_eq!(
        plan.metadata_uris.into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "spotify:track:first-one".to_owned(),
            "spotify:track:first-two".to_owned(),
        ])
    );
    assert!(plan
        .mappings
        .iter()
        .all(|mapping| mapping.album_uri.as_deref() == Some("spotify:album:first")));
}

#[test]
fn collection_whole_album_guard_requires_one_complete_coherent_album() {
    let rows = vec![collection_test_row("One"), collection_test_row("Two")];
    let album = collection_album(
        "spotify:album:complete",
        "Artist",
        &[("One", "spotify:track:one"), ("Two", "spotify:track:two")],
    );
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![album.clone()],
            selected_album_uris: vec![album.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    for row in &rows {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches = BTreeMap::from([(
            row.stable_id.clone(),
            format!("spotify:track:{}", row.track.to_lowercase()),
        )]);
    }
    let refs = rows.iter().collect::<Vec<_>>();
    assert!(exact_album_match_for_rows(&session, 1, &refs));

    session
        .matches
        .get_mut(&rows[1].stable_id)
        .unwrap()
        .track_matches
        .clear();
    assert!(!exact_album_match_for_rows(&session, 1, &refs));

    session
        .matches
        .get_mut(&rows[1].stable_id)
        .unwrap()
        .track_matches
        .insert(rows[1].stable_id.clone(), "spotify:track:two".into());
    session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris
        .push("spotify:album:missing".into());
    assert!(!exact_album_match_for_rows(&session, 1, &refs));
}

#[test]
fn collection_projection_does_not_enable_whole_album_for_outside_durable_match() {
    let rows = vec![collection_test_row("One"), collection_test_row("Two")];
    let album = collection_album(
        "spotify:album:one",
        "Artist",
        &[("One", "spotify:track:one")],
    );
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![album.clone()],
            selected_album_uris: vec![album.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .track_matches = BTreeMap::from([(rows[0].stable_id.clone(), "spotify:track:one".into())]);
    session
        .matches
        .get_mut(&rows[1].stable_id)
        .unwrap()
        .track_matches =
        BTreeMap::from([(rows[1].stable_id.clone(), "spotify:track:outside".into())]);
    let refs = rows.iter().collect::<Vec<_>>();
    let view = collection_match_view(&session, 1, &refs);
    assert_eq!(view.coverage.matched, 2);
    assert_eq!(view.coverage.ambiguous, 0);
    assert_eq!(view.coverage.unresolved, 0);
    assert!(!view.whole_album_ready);
}

#[test]
fn collection_projection_reports_per_track_match_status_and_selected_coverage() {
    let rows = vec![collection_test_row("One"), collection_test_row("Missing")];
    let first = collection_album(
        "spotify:album:first",
        "Artist",
        &[
            ("One", "spotify:track:one-a"),
            ("Missing", "spotify:track:missing"),
            ("Unused", "spotify:track:unused"),
        ],
    );
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[("One", "spotify:track:one-b")],
    );
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![first.clone(), second],
            selected_album_uris: vec![first.matching.uri.clone(), "spotify:album:second".into()],
            ..CollectionAlbumMatchState::default()
        },
    );
    let refs = rows.iter().collect::<Vec<_>>();
    let view = collection_match_view(&session, 1, &refs);
    let preview = view
        .coverage
        .previews
        .iter()
        .find(|preview| preview.uri == first.matching.uri)
        .unwrap();
    assert!(preview.selected);
    assert_eq!(preview.matched, 1);
    assert_eq!(preview.unique_coverage, 1);
    assert_eq!(
        preview
            .track_statuses
            .iter()
            .map(|track| (&track.uri, &track.status))
            .collect::<Vec<_>>(),
        vec![
            (
                &"spotify:track:one-a".to_owned(),
                &CollectionTrackMatchStatus::Ambiguous
            ),
            (
                &"spotify:track:missing".to_owned(),
                &CollectionTrackMatchStatus::Matched
            ),
            (
                &"spotify:track:unused".to_owned(),
                &CollectionTrackMatchStatus::Unmatched
            ),
        ]
    );
}

#[test]
fn collection_track_statuses_preserve_resolution_precedence_and_fallback_titles() {
    let rows = ["Resolved", "Ambiguous", "Unique", "Fallback"]
        .into_iter()
        .map(collection_test_row)
        .collect::<Vec<_>>();
    let mut first = collection_album(
        "spotify:album:first",
        "Artist",
        &[
            ("Resolved", "spotify:track:resolved-a"),
            ("Ambiguous", "spotify:track:ambiguous-a"),
            ("Unique", "spotify:track:unique"),
            ("Fallback", "spotify:track:fallback"),
        ],
    );
    first.matching.name = "Fallback".into();
    first.matching.track_names.truncate(3);
    let second = collection_album(
        "spotify:album:second",
        "Artist",
        &[
            ("Resolved", "spotify:track:resolved-b"),
            ("Ambiguous", "spotify:track:ambiguous-b"),
        ],
    );
    let mut session = collection_session(&rows);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![first.clone(), second.clone()],
            selected_album_uris: vec![first.matching.uri.clone(), second.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .track_matches =
        BTreeMap::from([(rows[0].stable_id.clone(), "spotify:track:resolved-a".into())]);

    let row_refs = rows.iter().collect::<Vec<_>>();
    let view = collection_match_view(&session, 1, &row_refs);
    let preview = view
        .coverage
        .previews
        .iter()
        .find(|preview| preview.uri == first.matching.uri)
        .unwrap();
    assert_eq!(
        preview
            .track_statuses
            .iter()
            .map(|track| (track.uri.as_str(), track.status.clone()))
            .collect::<Vec<_>>(),
        vec![
            (
                "spotify:track:resolved-a",
                CollectionTrackMatchStatus::Matched
            ),
            (
                "spotify:track:ambiguous-a",
                CollectionTrackMatchStatus::Ambiguous,
            ),
            ("spotify:track:unique", CollectionTrackMatchStatus::Matched),
            (
                "spotify:track:fallback",
                CollectionTrackMatchStatus::Matched
            ),
        ]
    );
}

#[test]
fn collection_projection_coverage_cases_are_authoritative() {
    struct Expected {
        aggregate: (usize, usize, usize),
        selected: Option<(&'static str, usize, usize)>,
        preview: (&'static str, usize, usize, i32, i32),
    }

    let aggregate_rows = vec![
        collection_test_row("One"),
        collection_test_row("Two"),
        collection_test_row("Missing"),
        collection_test_row("Excluded"),
    ];
    let aggregate_album = collection_album(
        "spotify:album:aggregate",
        "Artist",
        &[
            ("One", "spotify:track:one"),
            ("Two", "spotify:track:two-a"),
            ("Two", "spotify:track:two-b"),
            ("Unused", "spotify:track:unused"),
        ],
    );
    let mut aggregate_session = collection_session(&aggregate_rows);
    aggregate_session.decisions.insert(
        aggregate_rows[3].stable_id.clone(),
        RowDecision {
            status: RowStatus::IgnoredAlbum,
        },
    );
    aggregate_session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![aggregate_album.clone()],
            selected_album_uris: vec![aggregate_album.matching.uri.clone()],
            ..CollectionAlbumMatchState::default()
        },
    );

    let resolving_rows = vec![collection_test_row("One")];
    let resolving_album = collection_album(
        "spotify:album:resolving",
        "Artist",
        &[("One", "spotify:track:resolving")],
    );
    let mut resolving_session = collection_session(&resolving_rows);
    resolving_session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![resolving_album.clone()],
            selected_album_uris: Vec::new(),
            ..CollectionAlbumMatchState::default()
        },
    );

    let ambiguous_rows = vec![collection_test_row("One")];
    let ambiguous_album = collection_album(
        "spotify:album:ambiguous",
        "Artist",
        &[
            ("One", "spotify:track:ambiguous-a"),
            ("One", "spotify:track:ambiguous-b"),
        ],
    );
    let mut ambiguous_session = collection_session(&ambiguous_rows);
    ambiguous_session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![ambiguous_album.clone()],
            selected_album_uris: Vec::new(),
            ..CollectionAlbumMatchState::default()
        },
    );

    let cases = vec![
        (
            "aggregate and ignored rows",
            aggregate_session,
            aggregate_rows,
            Expected {
                aggregate: (1, 1, 1),
                selected: Some(("spotify:album:aggregate", 1, 1)),
                preview: ("spotify:album:aggregate", 1, 1, 0, 0),
            },
        ),
        (
            "unselected preview resolves a row",
            resolving_session,
            resolving_rows,
            Expected {
                aggregate: (0, 0, 1),
                selected: None,
                preview: ("spotify:album:resolving", 1, 1, 1, 0),
            },
        ),
        (
            "unselected preview creates ambiguity",
            ambiguous_session,
            ambiguous_rows,
            Expected {
                aggregate: (0, 0, 1),
                selected: None,
                preview: ("spotify:album:ambiguous", 0, 0, 0, 1),
            },
        ),
    ];

    for (name, session, rows, expected) in cases {
        let refs = rows.iter().collect::<Vec<_>>();
        let view = collection_match_view(&session, 1, &refs);
        assert_eq!(
            (
                view.coverage.matched,
                view.coverage.ambiguous,
                view.coverage.unresolved,
            ),
            expected.aggregate,
            "aggregate coverage for {name}"
        );
        match expected.selected {
            Some((uri, matched, unique)) => {
                let selected = view
                    .coverage
                    .selected_albums
                    .iter()
                    .find(|album| album.uri == uri)
                    .unwrap();
                assert_eq!(
                    (selected.matched, selected.unique_coverage),
                    (matched, unique),
                    "selected coverage for {name}"
                );
            }
            None => assert!(
                view.coverage.selected_albums.is_empty(),
                "selected coverage for {name}"
            ),
        }
        let preview = view
            .coverage
            .previews
            .iter()
            .find(|preview| preview.uri == expected.preview.0)
            .unwrap();
        assert_eq!(
            (
                preview.matched,
                preview.unique_coverage,
                preview.marginal_matches,
                preview.ambiguity_changes,
            ),
            (
                expected.preview.1,
                expected.preview.2,
                expected.preview.3,
                expected.preview.4,
            ),
            "preview coverage for {name}"
        );
    }
}

#[test]
fn collection_preview_marginal_matches_preserve_existing_fallback() {
    let rows = (0..100)
        .map(|index| collection_test_row(&format!("Sarah {index}")))
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    for row in &rows[..61] {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches
            .insert(
                row.stable_id.clone(),
                format!("spotify:track:baseline-{}", row.track),
            );
    }
    for row in &rows[61..70] {
        let result = session.matches.get_mut(&row.stable_id).unwrap();
        result.candidates = vec![
            exact_collection_track(row, &format!("spotify:track:search-a-{}", row.track)),
            exact_collection_track(row, &format!("spotify:track:search-b-{}", row.track)),
        ]
        .into();
    }
    let candidate = collection_album_for_rows("spotify:album:eden", &rows, &[61, 62, 63]);
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![candidate],
            selected_album_uris: Vec::new(),
            ..CollectionAlbumMatchState::default()
        },
    );

    let refs = rows.iter().collect::<Vec<_>>();
    let view = collection_match_view(&session, 1, &refs);
    assert_eq!(
        (
            view.coverage.matched,
            view.coverage.ambiguous,
            view.coverage.unresolved,
        ),
        (61, 9, 30)
    );
    let preview = &view.coverage.previews[0];
    assert_eq!(
        (preview.marginal_matches, preview.ambiguity_changes),
        (3, -3)
    );
}

#[test]
fn collection_preview_marginal_matches_count_ambiguity_conversion() {
    let rows = (0..50)
        .map(|index| collection_test_row(&format!("Celtic {index}")))
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    for row in &rows[..3] {
        session
            .matches
            .get_mut(&row.stable_id)
            .unwrap()
            .track_matches
            .insert(
                row.stable_id.clone(),
                format!("spotify:track:baseline-{}", row.track),
            );
    }
    for row in &rows[3..32] {
        let result = session.matches.get_mut(&row.stable_id).unwrap();
        result.candidates = vec![
            exact_collection_track(row, &format!("spotify:track:search-a-{}", row.track)),
            exact_collection_track(row, &format!("spotify:track:search-b-{}", row.track)),
        ]
        .into();
    }
    let mut candidate =
        collection_album_for_rows("spotify:album:celtic", &rows, &(3..16).collect::<Vec<_>>());
    for index in 0..5 {
        candidate
            .matching
            .track_uris
            .push(format!("spotify:track:celtic-unused-{index}"));
        candidate
            .matching
            .track_names
            .push(format!("Unused {index}"));
        candidate.matching.track_artists.push("Artist".into());
        candidate
            .matching
            .track_albums
            .push(candidate.matching.name.clone());
    }
    candidate.total_tracks = candidate.matching.track_uris.len() as u32;
    candidate.track_numbers = (1..=candidate.total_tracks).map(Some).collect();
    candidate.matching.track_durations = vec![180; candidate.total_tracks as usize];
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            cached_candidates: vec![candidate],
            selected_album_uris: Vec::new(),
            ..CollectionAlbumMatchState::default()
        },
    );

    let refs = rows.iter().collect::<Vec<_>>();
    let view = collection_match_view(&session, 1, &refs);
    assert_eq!(
        (
            view.coverage.matched,
            view.coverage.ambiguous,
            view.coverage.unresolved,
        ),
        (3, 29, 18)
    );
    let preview = &view.coverage.previews[0];
    assert_eq!(
        (preview.marginal_matches, preview.ambiguity_changes),
        (13, -13)
    );
}

#[test]
fn aggregation_keeps_compact_raw_variants_and_timestamps() {
    let mut rows = Vec::new();
    aggregate_scrobbles(
        &mut rows,
        &[
            scrobble("Beyoncé", "Lemonade", "Sorry", 300),
            scrobble("Beyoncé", "Lemonade", "Sorry!", 100),
            scrobble("Beyoncé", "Lemonade", "Sorry", 200),
        ],
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].play_count, 3);
    assert_eq!((rows[0].earliest, rows[0].latest), (100, 300));
    assert_eq!(rows[0].variants.len(), 2);
    assert_eq!(resolved_play_count(&[&rows[0]], CountMode::Sum), 3);
    assert_eq!(resolved_play_count(&[&rows[0]], CountMode::Overwrite), 2);
    assert_eq!(resolved_play_count(&[&rows[0]], CountMode::Zero), 0);
}

#[test]
fn setup_state_view_reports_review_only_remaining() {
    let setup = state_view(None);
    assert_eq!(setup.phase, None);
    assert_eq!(setup.username, None);
    assert_eq!(setup.spotify_account_id, None);
    assert_eq!(setup.remaining, 0);

    let mut session = LastFmImportSessionV2::new("rianjs".into(), "spotify-user".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[scrobble("Artist", "Album", "Track", 10)],
    );
    assert_eq!(state_view(Some(&session)).remaining, 0);
    session.phase = ImportPhase::Review;
    assert_eq!(state_view(Some(&session)).remaining, 1);
    session.decisions.insert(
        session.rows[0].stable_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    assert_eq!(state_view(Some(&session)).matched_scrobbles, 1);
    session.phase = ImportPhase::Suspended;
    assert_eq!(state_view(Some(&session)).matched_scrobbles, 1);
}

#[test]
fn fuzzy_arithmetic_combines_rows_mapped_to_one_target() {
    let mut rows = Vec::new();
    aggregate_scrobbles(
        &mut rows,
        &[
            scrobble("Artist", "Album", "Song", 10),
            scrobble("Artist", "Album", "Song", 11),
            scrobble("Artist", "Album", "Song (Live)", 12),
        ],
    );
    assert_eq!(rows.len(), 2);
    let refs = rows.iter().collect::<Vec<_>>();
    assert_eq!(resolved_play_count(&refs, CountMode::Sum), 3);
    assert_eq!(resolved_play_count(&refs, CountMode::Overwrite), 2);
    assert_eq!(resolved_timestamps(&refs), Some((10, 12)));
}

#[tokio::test]
async fn page_fuzzy_groups_stay_inside_the_requested_batch() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Done", "Track", 1),
            scrobble("Artist", "Selected", "Track", 2),
            scrobble("Artist", "Skipped", "Track", 3),
            scrobble("Artist", "Ignored", "Track", 4),
            scrobble("Artist", "Excluded", "Track", 5),
            scrobble("Artist", "Unchecked", "Track", 6),
        ],
    );
    let ids = session
        .rows
        .iter()
        .map(|row| (row.album.clone(), row.stable_id.clone()))
        .collect::<BTreeMap<_, _>>();
    let target = "spotify:track:target".to_owned();
    for row in &session.rows {
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: row.track.clone(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(target.clone()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([(row.stable_id.clone(), target.clone())]),
            },
        );
    }
    session.decisions.insert(
        ids["Done"].clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.decisions.insert(
        ids["Skipped"].clone(),
        RowDecision {
            status: RowStatus::Skipped,
        },
    );
    session.decisions.insert(
        ids["Ignored"].clone(),
        RowDecision {
            status: RowStatus::IgnoredAlbum,
        },
    );
    session.decisions.insert(
        ids["Excluded"].clone(),
        RowDecision {
            status: RowStatus::IgnoredAlbum,
        },
    );
    for (album, selected) in [
        ("Selected", true),
        ("Skipped", true),
        ("Ignored", true),
        ("Excluded", true),
        ("Unchecked", false),
    ] {
        session.page_options.insert(
            format!("Artist\u{1f}{album}"),
            PageOptions {
                selected_track_ids: if selected {
                    BTreeSet::from([ids[album].clone()])
                } else {
                    BTreeSet::new()
                },
                ..PageOptions::default()
            },
        );
    }
    service.save(session).await.unwrap();

    let session = service.snapshot().await.unwrap();
    let selected_page = review_batches(&session)
        .into_iter()
        .find(|batch| {
            batch_rows(batch, &source_row_map(&session))
                .iter()
                .any(|row| row.album == "Selected")
        })
        .unwrap()
        .page;
    let page = service
        .page(selected_page, "Artist", "Selected")
        .await
        .unwrap();
    assert_eq!(
        page.rows
            .iter()
            .map(|item| item.source.album.as_str())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from(["Selected"])
    );
    assert!(!page.fuzzy_groups.contains_key(&target));
    assert!(!page.locked_count_modes.contains(&target));
}

#[tokio::test]
async fn page_projects_count_modes_to_visible_fuzzy_targets() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Hidden", "Track", 1),
            scrobble("Artist", "Visible", "Track", 2),
            scrobble("Artist", "Visible", "Track (Live)", 3),
        ],
    );
    let visible_ids = session
        .rows
        .iter()
        .filter(|row| row.album == "Visible")
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    let hidden_id = session
        .rows
        .iter()
        .find(|row| row.album == "Hidden")
        .unwrap()
        .stable_id
        .clone();
    let visible_target = "spotify:track:visible".to_owned();
    for (source_id, target) in visible_ids
        .iter()
        .map(|id| (id, &visible_target))
        .chain(std::iter::once((&hidden_id, &visible_target)))
    {
        session.matches.insert(
            source_id.clone(),
            MatchResult {
                source_id: source_id.clone(),
                search_term: String::new(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(target.clone()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([(source_id.clone(), target.clone())]),
            },
        );
    }
    session.decisions.insert(
        visible_ids[0].clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.decisions.insert(
        hidden_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session
        .count_modes
        .insert(visible_target.clone(), CountMode::Overwrite);
    session.page_options.insert(
        "Artist\u{1f}Visible".into(),
        PageOptions {
            selected_track_ids: visible_ids.iter().cloned().collect(),
            ..PageOptions::default()
        },
    );
    session.page_options.insert(
        "Artist\u{1f}Hidden".into(),
        PageOptions {
            selected_track_ids: BTreeSet::from([hidden_id]),
            ..PageOptions::default()
        },
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    let session = service.snapshot().await.unwrap();
    let visible_page = review_batches(&session)
        .into_iter()
        .find(|batch| {
            batch_rows(batch, &source_row_map(&session))
                .iter()
                .any(|row| row.album == "Visible")
        })
        .unwrap();
    for (mode, expected) in [
        (CountMode::Sum, 3),
        (CountMode::Overwrite, 1),
        (CountMode::Zero, 0),
    ] {
        let mut configured = session.clone();
        configured.count_modes.insert(visible_target.clone(), mode);
        service.save(configured).await.unwrap();
        let saved = service.snapshot().await.unwrap();
        let page = service
            .page(visible_page.page, "Artist", "Visible")
            .await
            .unwrap();
        assert_eq!(
            page.fuzzy_groups.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([visible_target.clone()])
        );
        assert_eq!(
            page.fuzzy_groups[&visible_target]
                .iter()
                .cloned()
                .collect::<BTreeSet<_>>(),
            visible_ids.iter().cloned().collect::<BTreeSet<_>>()
        );
        assert_eq!(page.resolved_counts.get(&visible_target), Some(&expected));
        assert_eq!(
            page.count_modes,
            BTreeMap::from([(visible_target.clone(), mode)])
        );
        assert_eq!(
            page.locked_count_modes,
            BTreeSet::from([visible_target.clone()])
        );

        let options = saved.options_for_batch(visible_page.page, "Artist", "Visible");
        let plan = build_apply_plan(
            &saved,
            "spotify",
            visible_page.page,
            "Artist",
            "Visible",
            &visible_ids,
            false,
            options,
        )
        .unwrap();
        assert_eq!(
            plan.updates
                .iter()
                .find(|update| update.uri == visible_target)
                .and_then(|update| update.play_count),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn count_mode_change_is_rejected_after_target_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[scrobble("Artist", "Album", "Track", 1)],
    );
    let source_id = session.rows[0].stable_id.clone();
    let target = "spotify:track:target";
    session.matches.insert(
        source_id.clone(),
        MatchResult {
            source_id: source_id.clone(),
            search_term: "Track".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some(target.into()),
            candidates: Default::default(),
            track_matches: BTreeMap::from([(source_id.clone(), target.into())]),
        },
    );
    session.decisions.insert(
        source_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session
        .count_modes
        .insert(target.into(), CountMode::Overwrite);
    session.page_options.insert(
        "accepted".into(),
        PageOptions {
            selected_track_ids: BTreeSet::from([source_id]),
            ..PageOptions::default()
        },
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    assert!(service
        .set_count_mode("user", "spotify", target, CountMode::Overwrite)
        .await
        .is_ok());
    assert!(service
        .set_count_mode("user", "spotify", target, CountMode::Zero)
        .await
        .is_err());
    assert_eq!(
        service.snapshot().await.unwrap().count_modes.get(target),
        Some(&CountMode::Overwrite)
    );
}

#[tokio::test]
async fn count_mode_change_updates_every_unlocked_target_and_survives_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.count_modes = BTreeMap::from([
        ("spotify:track:first".into(), CountMode::Overwrite),
        ("spotify:track:second".into(), CountMode::Sum),
    ]);
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    service
        .set_count_mode("user", "spotify", "spotify:track:first", CountMode::Zero)
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.default_count_mode, CountMode::Zero);
    assert!(session.count_modes.is_empty());

    service
        .save_mappings_for(
            "user",
            Some("spotify"),
            LastFmMappings {
                default_count_mode: CountMode::Zero,
                ..LastFmMappings::default()
            },
        )
        .await
        .unwrap();
    drop(service);
    assert_eq!(
        Service::new(dir.path())
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .default_count_mode,
        CountMode::Zero
    );
}

#[tokio::test]
async fn interrupted_count_mode_transaction_rolls_forward_both_files_on_reload() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();
    service
        .save_mappings_for("user", Some("spotify"), LastFmMappings::default())
        .await
        .unwrap();
    let hook = crate::store::SaveHook::new(true);
    service.mappings_store.arm_save(Arc::clone(&hook));
    let transaction = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_count_mode("user", "spotify", "spotify:track:target", CountMode::Zero)
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    hook.release();
    assert!(transaction.await.unwrap().is_err());
    assert_eq!(
        service.snapshot().await.unwrap().default_count_mode,
        CountMode::Sum
    );
    assert_eq!(
        service.export_mappings().await.mappings.default_count_mode,
        CountMode::Sum
    );

    let reloaded = Service::new(dir.path());
    assert_eq!(
        reloaded.snapshot().await.unwrap().default_count_mode,
        CountMode::Zero
    );
    assert_eq!(
        reloaded
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .default_count_mode,
        CountMode::Zero
    );
}

#[tokio::test(flavor = "current_thread")]
async fn failed_review_save_latches_until_restart_and_recovery_cancellation_is_safe() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.phase = ImportPhase::Review;
    session.search_terms = false;
    service.save(session).await.unwrap();
    service
        .save_mappings_for("user", Some("spotify"), LastFmMappings::default())
        .await
        .unwrap();
    let failed_save = crate::store::SaveHook::new(true);
    service.mappings_store.arm_save(Arc::clone(&failed_save));
    let transaction = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_count_mode("user", "spotify", "spotify:track:target", CountMode::Zero)
                .await
        })
    };
    while !failed_save.is_reached() {
        tokio::task::yield_now().await;
    }
    failed_save.wait_until_reached();
    failed_save.release();
    assert!(transaction.await.unwrap().is_err());

    let blocked = service
        .set_search_terms("user", "spotify", true)
        .await
        .unwrap_err();
    assert!(blocked.message.contains("recovery"));

    let reloaded = Service::new(dir.path());
    assert_eq!(
        reloaded.snapshot().await.unwrap().default_count_mode,
        CountMode::Zero
    );
    assert_eq!(
        reloaded
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .default_count_mode,
        CountMode::Zero
    );

    let mut pending_session = reloaded.snapshot().await.unwrap();
    pending_session.default_count_mode = CountMode::Overwrite;
    let mut pending_mappings = reloaded.export_mappings().await;
    pending_mappings.mappings.default_count_mode = CountMode::Overwrite;
    reloaded
        .review_transaction_store
        .save(&super::store::ReviewTransaction::new(
            Some(pending_session),
            pending_mappings,
        ))
        .unwrap();
    let recovery_hook = crate::store::SaveHook::new(false);
    reloaded
        .review_transaction_store
        .arm_recovery(Arc::clone(&recovery_hook));
    let cancelled = {
        let reloaded = Arc::clone(&reloaded);
        tokio::spawn(async move { reloaded.set_search_terms("user", "spotify", true).await })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !recovery_hook.is_reached() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("recovery should reach its test hook");
    recovery_hook.wait_until_reached();
    cancelled.abort();
    recovery_hook.release();
    assert!(cancelled.await.unwrap_err().is_cancelled());

    reloaded
        .set_search_terms("user", "spotify", true)
        .await
        .unwrap();
    assert_eq!(
        reloaded.snapshot().await.unwrap().default_count_mode,
        CountMode::Overwrite
    );
    assert_eq!(
        reloaded.export_mappings().await.mappings.default_count_mode,
        CountMode::Overwrite
    );
    let persisted = Service::new(dir.path());
    let session = persisted.snapshot().await.unwrap();
    assert!(session.search_terms);
    assert_eq!(session.default_count_mode, CountMode::Overwrite);
}

#[tokio::test(flavor = "current_thread")]
async fn delayed_count_mode_transaction_preserves_a_second_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();
    service
        .save_mappings_for("user", Some("spotify"), LastFmMappings::default())
        .await
        .unwrap();
    let hook = crate::store::SaveHook::new(false);
    service.mappings_store.arm_save(Arc::clone(&hook));
    let first = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_count_mode("user", "spotify", "spotify:track:first", CountMode::Zero)
                .await
        })
    };
    while !hook.is_reached() {
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    let second = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_count_mode(
                    "user",
                    "spotify",
                    "spotify:track:second",
                    CountMode::Overwrite,
                )
                .await
        })
    };
    tokio::task::yield_now().await;
    assert!(!second.is_finished());

    hook.release();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    let reloaded = Service::new(dir.path());
    assert_eq!(
        reloaded.snapshot().await.unwrap().default_count_mode,
        CountMode::Overwrite
    );
    assert_eq!(
        reloaded
            .mappings_for("user", Some("spotify"))
            .await
            .unwrap()
            .default_count_mode,
        CountMode::Overwrite
    );
}

#[tokio::test]
async fn first_spotify_match_restores_the_reusable_count_mode() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 10, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[scrobble("Artist", "Album", "Track", 1)],
    );
    session.batches = build_review_batches(&session.rows);
    session.phase = ImportPhase::Review;
    let source_id = session.rows[0].stable_id.clone();
    service.save(session).await.unwrap();

    service
        .set_matches(
            "user",
            "spotify",
            1,
            vec![MatchResult {
                source_id: source_id.clone(),
                search_term: String::new(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:target".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([(source_id, "spotify:track:target".into())]),
            }],
            Some(CountMode::Overwrite),
        )
        .await
        .unwrap();
    assert_eq!(
        service.snapshot().await.unwrap().default_count_mode,
        CountMode::Overwrite
    );
}

#[test]
fn selected_count_mode_is_session_scoped_across_pages_and_persisted() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "First", "Song", 10),
            scrobble("Artist", "First", "Song", 11),
            scrobble("Artist", "Second", "Song!", 12),
            scrobble("Artist", "Second", "Song!", 13),
        ],
    );
    let first = session.rows[0].stable_id.clone();
    let second = session.rows[1].stable_id.clone();
    for id in [&first, &second] {
        session.matches.insert(
            (*id).clone(),
            MatchResult {
                source_id: (*id).clone(),
                search_term: String::new(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:target".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([((*id).clone(), "spotify:track:target".into())]),
            },
        );
    }
    let target = "spotify:track:target";
    session.decisions.insert(
        first.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.batches = build_review_batches(&session.rows);
    let first_batch = session
        .batches
        .iter()
        .find(|batch| batch.source_ids.contains(&first))
        .unwrap()
        .page;
    session.page_options.insert(
        batch_options_key(first_batch),
        PageOptions {
            selected_track_ids: BTreeSet::from([first.clone()]),
            ..PageOptions::default()
        },
    );
    let current = vec![&session.rows[1]];
    session.count_modes.insert(target.into(), CountMode::Sum);
    assert_eq!(historical_count_for_target(&session, target, &current), 4);
    session
        .count_modes
        .insert(target.into(), CountMode::Overwrite);
    assert_eq!(historical_count_for_target(&session, target, &current), 2);
    session.count_modes.insert(target.into(), CountMode::Zero);
    assert_eq!(historical_count_for_target(&session, target, &current), 0);

    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    store.save(&session).unwrap();
    assert_eq!(
        store.load().unwrap().unwrap().count_modes[target],
        CountMode::Zero
    );
}

#[test]
fn historical_target_counts_preserve_release_fallback_and_collection_boundaries() {
    let (mut session, rows, _) = selected_release_session();
    let previous = rows[1].stable_id.clone();
    session
        .matches
        .get_mut(&previous)
        .unwrap()
        .track_matches
        .clear();
    session.decisions.insert(
        previous.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session
        .page_options
        .get_mut(&batch_options_key(1))
        .unwrap()
        .selected_track_ids
        .insert(previous);
    let targets = BTreeMap::from([
        ("spotify:track:manual".to_owned(), vec![&rows[0]]),
        ("spotify:track:two".to_owned(), Vec::new()),
    ]);
    let expected = BTreeMap::from([
        ("spotify:track:manual".to_owned(), 1),
        ("spotify:track:two".to_owned(), 1),
    ]);
    assert_eq!(historical_counts_for_targets(&session, &targets), expected);
    // A stale legacy selection cannot override the owning batch's opt-out.
    let legacy = format!("{}\u{1f}{}", rows[1].artist, rows[1].album);
    let saved = session.page_options[&batch_options_key(1)].clone();
    session.page_options.insert(legacy.clone(), saved.clone());
    session
        .page_options
        .get_mut(&batch_options_key(1))
        .unwrap()
        .include_historical_play_counts = false;
    assert_eq!(
        historical_counts_for_targets(&session, &targets)["spotify:track:two"],
        0
    );
    session.page_options.remove(&batch_options_key(1));
    assert_eq!(historical_counts_for_targets(&session, &targets), expected);
    session.page_options.remove(&legacy);
    session.page_options.insert(batch_options_key(1), saved);
    // Legacy batches derive their shape from source rows.
    session.batches[0].collection_shaped = None;
    assert_eq!(historical_counts_for_targets(&session, &targets), expected);
    // Explicit conversion overrides the original release shape: collection
    // history must not manufacture a track mapping from an album candidate.
    session
        .collection_album_matches
        .insert(1, CollectionAlbumMatchState::default());
    assert_eq!(
        historical_counts_for_targets(&session, &targets),
        BTreeMap::from([
            ("spotify:track:manual".to_owned(), 1),
            ("spotify:track:two".to_owned(), 0),
        ])
    );
}

#[test]
fn spotify_share_links_and_selected_album_tracks_remain_reviewable() {
    for value in [
        "spotify:album:Album123",
        "spotify://album/Album123",
        "https://open.spotify.com/album/Album123?si=share",
        "https://open.spotify.com/intl-de/album/Album123#details",
    ] {
        assert_eq!(
            spotify_share_uri(value, "album").unwrap().as_deref(),
            Some("spotify:album:Album123")
        );
    }
    assert_eq!(
        spotify_share_uri("spotify:track:Track123", "track")
            .unwrap()
            .as_deref(),
        Some("spotify:track:Track123")
    );
    assert_eq!(
        spotify_share_uri("Sibelius symphonies", "album").unwrap(),
        None
    );
    assert!(spotify_share_uri("spotify:track:Track123", "album").is_err());
    assert!(spotify_share_uri("https://open.spotify.com/album/not-valid!", "album").is_err());

    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[scrobble("Jean Sibelius", "Symphonies", "Movement I", 1)],
    );
    session.phase = ImportPhase::Review;
    session.batches = build_review_batches(&session.rows);
    let row = session.rows[0].clone();
    session.matches.insert(
        row.stable_id.clone(),
        MatchResult {
            source_id: row.stable_id.clone(),
            search_term: "https://open.spotify.com/album/Album123?si=share".into(),
            confidence: None,
            selected_uri: None,
            candidates: vec![AlbumCandidate {
                uri: "spotify:album:Album123".into(),
                name: "Exact recording".into(),
                artist: "Orchestra".into(),
                in_library: false,
                track_uris: vec!["spotify:track:Different".into()],
                track_names: vec!["Different movement".into()],
                track_artists: vec!["Orchestra".into()],
                track_albums: vec!["Exact recording".into()],
                track_durations: Vec::new(),
                relation: None,
            }]
            .into(),
            track_matches: BTreeMap::new(),
        },
    );

    select_match_in_session(&mut session, 1, &row.stable_id, "spotify:album:Album123").unwrap();
    let result = &session.matches[&row.stable_id];
    assert_eq!(
        result.selected_uri.as_deref(),
        Some("spotify:album:Album123")
    );
    assert!(result.track_matches.is_empty());

    select_match_in_session(&mut session, 1, &row.stable_id, "spotify:track:Different").unwrap();
    let result = &session.matches[&row.stable_id];
    assert_eq!(
        result.selected_uri.as_deref(),
        Some("spotify:album:Album123")
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:Different")
    );
}

#[test]
fn album_title_coverage_selects_freedom_and_tron_style_matches() {
    let candidate = |uri: &str, name: &str, artist: &str, names: Vec<String>| AlbumCandidate {
        uri: uri.into(),
        name: name.into(),
        artist: artist.into(),
        in_library: false,
        track_uris: (0..names.len())
            .map(|index| format!("spotify:track:{uri}:{index}"))
            .collect(),
        track_names: names,
        track_artists: Vec::new(),
        track_albums: Vec::new(),
        track_durations: Vec::new(),
        relation: None,
    };

    let freedom = vec!["Offering".to_owned(), "Call".to_owned()];
    let mut freedom_candidates = vec![candidate(
        "freedom",
        "Freedom",
        "Michael W. Smith",
        vec!["The Offering".into(), "The Call".into()],
    )];
    classify_album_candidates_by_name(&freedom, &mut freedom_candidates);
    assert_eq!(
        freedom_candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );
    assert_eq!(
        automatic_album_candidate("Freedom", &freedom, &freedom_candidates)
            .map(|candidate| candidate.uri.as_str()),
        Some("freedom")
    );

    let babel = (1..=15)
        .map(|index| format!("Babel Track {index}"))
        .collect::<Vec<_>>();
    let mut babel_candidates = vec![
        candidate("standard", "Babel", "Mumford & Sons", babel[..12].to_vec()),
        candidate(
            "deluxe",
            "Babel (Deluxe Version)",
            "Mumford & Sons",
            babel.clone(),
        ),
    ];
    classify_album_candidates_by_name(&babel, &mut babel_candidates);
    assert_eq!(
        automatic_album_candidate("Babel (Deluxe Edition)", &babel, &babel_candidates)
            .map(|candidate| candidate.uri.as_str()),
        Some("deluxe")
    );
    babel_candidates.push(candidate(
        "other-deluxe",
        "Babel (Deluxe Edition)",
        "Mumford & Sons",
        babel.clone(),
    ));
    classify_album_candidates_by_name(&babel, &mut babel_candidates);
    assert_eq!(
        automatic_album_candidate("Babel (Deluxe Edition)", &babel, &babel_candidates),
        None
    );
    assert_eq!(
        album_track_match_index(
            "TRON Legacy (End Titles)",
            &[
                "Overture - From TRON Legacy Score".into(),
                "TRON Legacy (End Titles) - From TRON Legacy Score".into(),
            ],
        ),
        Some(1)
    );

    let mut tron = (1..=22)
        .map(|index| format!("Track {index}"))
        .collect::<Vec<_>>();
    tron.extend([
        "Track 1 - From TRON Legacy Score".into(),
        "Track 2 - From TRON Legacy Score".into(),
        "Sea of Simulation".into(),
    ]);
    let tron_album = (1..=22)
        .map(|index| format!("Track {index} - From TRON Legacy Score"))
        .collect::<Vec<_>>();
    let mut complete = tron_album.clone();
    complete.extend((1..=9).map(|index| format!("Bonus {index}")));
    let mut tron_candidates = vec![
        candidate("tron", "TRON: Legacy", "Daft Punk", tron_album),
        candidate(
            "complete",
            "TRON: Legacy - The Complete Edition",
            "Daft Punk",
            complete,
        ),
    ];
    classify_album_candidates_by_name(&tron, &mut tron_candidates);
    assert_eq!(
        automatic_album_candidate("TRON: Legacy", &tron, &tron_candidates)
            .map(|candidate| candidate.uri.as_str()),
        Some("tron")
    );

    let narnia = (1..=13)
        .map(|index| format!("Narnia Track {index}"))
        .collect::<Vec<_>>();
    let mut narnia_album = narnia.clone();
    narnia_album.extend((1..=4).map(|index| format!("Extra Track {index}")));
    let mut narnia_candidates = vec![candidate(
        "narnia",
        "The Chronicles of Narnia: The Lion, the Witch and the Wardrobe (Original Score)",
        "Harry Gregson-Williams",
        narnia_album,
    )];
    classify_album_candidates_by_name(&narnia, &mut narnia_candidates);
    assert_eq!(narnia_candidates[0].relation, Some(AlbumRelation::Superset));
    assert_eq!(
        automatic_album_candidate(
            "The Chronicles of Narnia: The Lion, the Witch and the Wardrobe",
            &narnia,
            &narnia_candidates,
        )
        .map(|candidate| candidate.uri.as_str()),
        Some("narnia")
    );
}

#[test]
fn album_title_and_track_coverage_outweigh_compilation_artist_credit() {
    let source = vec![
        "Dear Clarice (featuring Sir Anthony Hopkins)".into(),
        "Gourmet Vaise Tartare".into(),
        "Avarice".into(),
        "For a Small Stipend".into(),
        "Firenze Di Notte".into(),
        "To Every Captive Soul".into(),
        "Vide Cor Meum".into(),
        "Let My Home Be My Gallows (featuring Sir Anthony Hopkins)".into(),
        "The Burning Heart (featuring Sir Anthony Hopkins)".into(),
        "Aria da Capo (From Goldberg Variations, BWV 988)".into(),
        "The Capponi Library".into(),
        "Virtue".into(),
        "Dear Clarice (feat. Sir Anthony Hopkins)".into(),
        "Let My Home Be My Gallows (feat. Sir Anthony Hopkins)".into(),
        "The Burning Heart (feat. Sir Anthony Hopkins)".into(),
        "Aria da Capo (From the Goldberg Variations, BWV 988)".into(),
    ];
    let tracks = vec![
        "Dear Clarice".into(),
        "Goldberg Variations Bwv 988: Aria - Da Capo".into(),
        "The Capponi Library".into(),
        "Gourmet Valse Tartare".into(),
        "Avarice".into(),
        "For A Small Stipend".into(),
        "Firenze Di Notte".into(),
        "Virtue".into(),
        "Let My Home Be My Gallows".into(),
        "The Burning Heart".into(),
        "To Every Captive Soul".into(),
        "Vide Cor Meum".into(),
    ];
    let mut candidates = vec![AlbumCandidate {
        uri: "hannibal".into(),
        name: "Hannibal - Original Motion Picture Soundtrack".into(),
        artist: "Various Artists".into(),
        in_library: false,
        track_uris: (0..tracks.len())
            .map(|index| format!("spotify:track:hannibal:{index}"))
            .collect(),
        track_names: tracks,
        track_artists: Vec::new(),
        track_albums: Vec::new(),
        track_durations: Vec::new(),
        relation: None,
    }];

    classify_album_candidates_by_name(&source, &mut candidates);

    assert_eq!(
        automatic_album_candidate("Hannibal", &source, &candidates)
            .map(|candidate| candidate.uri.as_str()),
        Some("hannibal")
    );
    assert_eq!(
        automatic_album_candidate("Unrelated Album", &source, &candidates),
        None
    );
}

fn unselected_cached_release() -> LastFmImportSessionV2 {
    let rows = ["Offering", "Call"]
        .into_iter()
        .map(|track| SourceRow {
            stable_id: source_id("Michael W. Smith", "Freedom", track),
            artist: "Michael W. Smith".into(),
            album: "Freedom".into(),
            track: track.into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        })
        .collect::<Vec<_>>();
    let candidate = AlbumCandidate {
        uri: "spotify:album:freedom".into(),
        name: "Freedom".into(),
        artist: "Michael W. Smith".into(),
        in_library: false,
        track_uris: vec!["spotify:track:offering".into(), "spotify:track:call".into()],
        track_names: vec!["The Offering".into(), "The Call".into()],
        track_artists: Vec::new(),
        track_albums: Vec::new(),
        track_durations: Vec::new(),
        relation: Some(AlbumRelation::SameSongs),
    };
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    session.rows = rows.clone();
    session.batches = build_review_batches(&session.rows);
    session.phase = ImportPhase::Review;
    for row in &rows {
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: album_search_term(&row.artist, &row.album),
                confidence: None,
                selected_uri: None,
                candidates: vec![candidate.clone()].into(),
                track_matches: BTreeMap::new(),
            },
        );
    }

    session
}

#[tokio::test]
async fn structural_backlog_checkpoints_cached_selections_before_extending_an_album() {
    let dir = tempfile::tempdir().unwrap();
    let mut initial = unselected_cached_release();
    for i in 0..200 {
        initial
            .count_modes
            .insert(format!("spotify:track:{i}"), CountMode::Sum);
    }
    let store = ImportSessionStore::new(dir.path());
    store.save(&initial).unwrap();
    let service = Service::new_unhydrated_with_restore_state(
        dir.path(),
        Arc::new(crate::restore_latch::RestoreMutationState::default()),
    );
    service.set_importer_window_open(true);
    service.hydrate().await.unwrap();
    let selected = service.snapshot().await.unwrap().matches;
    assert!(selected
        .values()
        .all(|m| m.selected_uri.is_some() && !m.track_matches.is_empty()));
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.backlog = vec![event("Michael W. Smith", "Freedom", "Unmatched", 20)];
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    let next = service.snapshot().await.unwrap();
    assert_eq!(next.batches[0].source_ids.len(), 3);
    assert_eq!(next.matches, selected);
    assert_eq!(store.load().unwrap().unwrap(), next);
    assert_eq!(Service::new(dir.path()).snapshot().await.unwrap(), next);
}

#[test]
fn cached_supported_album_is_selected_without_another_spotify_search() {
    let mut session = unselected_cached_release();
    let rows = session.rows.clone();
    assert!(refresh_cached_album_matches(&mut session));
    assert!(!refresh_cached_album_matches(&mut session));
    for row in &rows {
        let result = &session.matches[&row.stable_id];
        assert_eq!(
            result.selected_uri.as_deref(),
            Some("spotify:album:freedom")
        );
        assert!(result.track_matches.contains_key(&row.stable_id));
    }
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .track_matches
        .remove(&rows[0].stable_id);
    assert!(refresh_cached_album_matches(&mut session));
    assert!(session.matches[&rows[0].stable_id]
        .track_matches
        .contains_key(&rows[0].stable_id));
}

#[test]
fn legacy_album_candidate_json_defaults_to_not_in_library() {
    let candidate: AlbumCandidate = serde_json::from_value(serde_json::json!({
        "uri": "spotify:track:legacy",
        "name": "Legacy",
        "artist": "Artist",
        "trackUris": ["spotify:track:legacy"],
        "relation": "best-match"
    }))
    .unwrap();
    assert!(!candidate.in_library);
}

fn collection_row(artist: &str, track: &str) -> SourceRow {
    SourceRow {
        stable_id: source_id(artist, "", track),
        artist: artist.into(),
        album: String::new(),
        track: track.into(),
        variants: Vec::new(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    }
}

fn collection_candidate(uri: &str, name: &str, artist: &str, in_library: bool) -> AlbumCandidate {
    AlbumCandidate {
        uri: uri.into(),
        name: name.into(),
        artist: artist.into(),
        in_library,
        track_uris: vec![uri.into()],
        track_names: vec![name.into()],
        track_artists: vec![artist.into()],
        track_albums: vec!["Release".into()],
        track_durations: Vec::new(),
        relation: None,
    }
}

fn collection_result(row: &SourceRow, candidates: Vec<AlbumCandidate>) -> MatchResult {
    MatchResult {
        source_id: row.stable_id.clone(),
        search_term: track_search_term(&row.artist, &row.track),
        confidence: None,
        selected_uri: None,
        candidates: candidates.into(),
        track_matches: BTreeMap::new(),
    }
}

#[test]
fn collection_ratification_uses_local_titles_then_membership_and_artist_ranking() {
    let row = collection_row("Artist", "Song");
    let owned = collection_candidate("spotify:track:owned", "Song", "Artist", true);
    let unowned = collection_candidate("spotify:track:unowned", "Song", "Artist", false);
    let result = ratify_collection_result(
        &row,
        collection_result(&row, vec![unowned, owned]),
        &CollectionMembership {
            track_uris: BTreeSet::from(["spotify:track:owned".into()]),
            ..CollectionMembership::default()
        },
        &LastFmMappings::default(),
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id),
        Some(&String::from("spotify:track:owned"))
    );

    let result = ratify_collection_result(
        &row,
        collection_result(
            &row,
            vec![collection_candidate(
                "spotify:track:only",
                "Song",
                "Artist",
                false,
            )],
        ),
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id),
        Some(&String::from("spotify:track:only"))
    );

    let result = ratify_collection_result(
        &row,
        collection_result(
            &row,
            vec![
                collection_candidate("spotify:track:owned", "Song", "Artist", true),
                collection_candidate("spotify:track:other", "Song", "Artist", true),
            ],
        ),
        &CollectionMembership {
            track_uris: BTreeSet::from([
                "spotify:track:owned".into(),
                "spotify:track:other".into(),
            ]),
            ..CollectionMembership::default()
        },
        &LastFmMappings::default(),
    );
    assert!(result.track_matches.is_empty());

    let result = ratify_collection_result(
        &row,
        collection_result(
            &row,
            vec![collection_candidate(
                "spotify:track:wrong",
                "Song",
                "Wrong Artist",
                true,
            )],
        ),
        &CollectionMembership {
            track_uris: BTreeSet::from(["spotify:track:wrong".into()]),
            ..CollectionMembership::default()
        },
        &LastFmMappings::default(),
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:wrong")
    );
    assert_eq!(
        result.candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );

    let result = ratify_collection_result(
        &row,
        collection_result(
            &row,
            vec![collection_candidate(
                "spotify:track:near",
                "Song (Live)",
                "Artist",
                true,
            )],
        ),
        &CollectionMembership {
            track_uris: BTreeSet::from(["spotify:track:near".into()]),
            ..CollectionMembership::default()
        },
        &LastFmMappings::default(),
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:near")
    );
    assert_eq!(result.confidence, Some(Confidence::Likely));
    assert!(result.candidates[0].in_library);
    assert_eq!(
        result.candidates[0].relation,
        Some(AlbumRelation::SameSongs)
    );
}

#[test]
fn collection_candidate_relations_require_complete_title_words() {
    assert_eq!(
        track_search_term(
            "Celtic Woman",
            "Last Rose of Summer (intro)/Walking in the Air"
        ),
        "track:\"Last Rose of Summer Walking in the Air\" artist:\"Celtic Woman\""
    );
    for (source_title, candidate_title, candidate_artist, relation) in [
        ("Song", "Song", "Artist", Some(AlbumRelation::BestMatch)),
        (
            "Dulaman",
            "Dúlaman",
            "Artist",
            Some(AlbumRelation::BestMatch),
        ),
        (
            "Song",
            "Song (Live)",
            "Artist",
            Some(AlbumRelation::SameSongs),
        ),
        (
            "Last Rose of Summer (intro)/Walking in the Air",
            "Last Rose of Summer/Walking in the Air – Medley",
            "Artist",
            Some(AlbumRelation::SameSongs),
        ),
        (
            "Siúil A Rún (Walk My Love)",
            "Siulil A Run",
            "Artist",
            Some(AlbumRelation::SameSongs),
        ),
        ("Sailing A Run", "Siulil A Run", "Artist", None),
        (
            "Song of Love",
            "Love Song",
            "Artist",
            Some(AlbumRelation::SameSongs),
        ),
        (
            "El Cid: Fanfare And Entry of The Nobles",
            "Fanfare & Entry Of The Nobles (From \"El Cid\")",
            "Cincinnati Pops Orchestra",
            Some(AlbumRelation::SameSongs),
        ),
        ("La Luna", "Anytime, Anywhere", "Artist", None),
        (
            "Song",
            "Song (Live)",
            "Other Artist",
            Some(AlbumRelation::SameSongs),
        ),
    ] {
        let row = collection_row("Artist", source_title);
        let mut candidates = vec![collection_candidate(
            "spotify:track:candidate",
            candidate_title,
            candidate_artist,
            true,
        )];
        rank_collection_candidates(
            &row,
            &mut candidates,
            &CollectionMembership {
                track_uris: BTreeSet::from(["spotify:track:candidate".into()]),
                ..CollectionMembership::default()
            },
        );
        assert_eq!(candidates[0].relation, relation);
    }
}

#[test]
fn collection_candidate_relations_accept_source_variant_titles() {
    let mut row = collection_row("Artist", "La Luna");
    row.variants.push(SourceVariant {
        artist: "Artist".into(),
        album: String::new(),
        track: "Song".into(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    });
    let mut candidates = vec![collection_candidate(
        "spotify:track:variant",
        "Song (Live)",
        "Artist",
        true,
    )];
    rank_collection_candidates(
        &row,
        &mut candidates,
        &CollectionMembership {
            track_uris: BTreeSet::from(["spotify:track:variant".into()]),
            ..CollectionMembership::default()
        },
    );
    assert_eq!(candidates[0].relation, Some(AlbumRelation::SameSongs));
}

#[test]
fn collection_candidates_preserve_provider_order_while_labeling_matches() {
    let row = collection_row("Artist", "Last Rose of Summer Walking in the Air");
    let mut candidates = vec![
        collection_candidate("spotify:track:short", "Walking in the Air", "Artist", false),
        collection_candidate(
            "spotify:track:full",
            "Last Rose of Summer Walking in the Air Medley",
            "Artist",
            false,
        ),
    ];
    rank_collection_candidates(&row, &mut candidates, &CollectionMembership::default());
    assert_eq!(
        candidates
            .iter()
            .map(|candidate| candidate.uri.as_str())
            .collect::<Vec<_>>(),
        vec!["spotify:track:short", "spotify:track:full"]
    );
    assert!(candidates
        .iter()
        .all(|candidate| candidate.relation == Some(AlbumRelation::SameSongs)));
    let full = candidates.pop().unwrap();
    let mut crowded = (0..10)
        .map(|index| {
            collection_candidate(
                &format!("spotify:track:{index}"),
                "Unrelated",
                "Artist",
                false,
            )
        })
        .collect::<Vec<_>>();
    crowded.push(full);
    rank_collection_candidates(&row, &mut crowded, &CollectionMembership::default());
    assert_eq!(crowded.len(), 10);
    assert_eq!(crowded.last().unwrap().uri, "spotify:track:full");
}

#[test]
fn collection_ratification_reuses_variants_mappings_and_manual_choices() {
    let mut row = collection_row("Artist", "Song");
    row.variants.push(SourceVariant {
        artist: "The Artist".into(),
        album: String::new(),
        track: "Song!".into(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    });
    let variant_candidate =
        collection_candidate("spotify:track:variant", "Song!", "The Artist", false);
    let mut mappings = LastFmMappings::default();
    mappings.track_mappings.insert(
        source_id(&row.artist, &row.album, &row.track),
        "spotify:track:mapped".into(),
    );
    let result = ratify_collection_result(
        &row,
        collection_result(&row, vec![variant_candidate]),
        &CollectionMembership::default(),
        &mappings,
    );
    assert_eq!(
        result.track_matches.get(&row.stable_id).map(String::as_str),
        Some("spotify:track:mapped")
    );
    assert!(result
        .candidates
        .iter()
        .any(|candidate| candidate.uri == "spotify:track:mapped"));

    let mut manual = collection_result(
        &row,
        vec![collection_candidate(
            "spotify:track:manual",
            "Different Song",
            "Wrong Artist",
            false,
        )],
    );
    manual.selected_uri = Some("spotify:track:manual".into());
    manual
        .track_matches
        .insert(row.stable_id.clone(), "spotify:track:manual".into());
    let manual = ratify_collection_result(
        &row,
        manual,
        &CollectionMembership::default(),
        &LastFmMappings::default(),
    );
    assert_eq!(manual.selected_uri.as_deref(), Some("spotify:track:manual"));
    assert_eq!(manual.track_matches[&row.stable_id], "spotify:track:manual");
}

#[tokio::test]
async fn cached_collection_rerank_only_trusts_complete_spotify_membership() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(&mut session.rows, &[scrobble("Artist", "", "Song", 1)]);
    session.phase = ImportPhase::Review;
    session.batches = build_review_batches(&session.rows);
    let row = session.rows[0].clone();
    let uri = "spotify:track:saved";
    session.matches.insert(
        row.stable_id.clone(),
        collection_result(
            &row,
            vec![collection_candidate(uri, "Song", "Artist", false)],
        ),
    );
    service.save(session).await.unwrap();

    let lastfm = crate::lastfm::connection::Service::new_for_test(dir.path(), true, false);
    let state = test_host(
        dir.path(),
        Library::new(),
        SpotifyLibraryState {
            account_id: "spotify".into(),
            complete: false,
            saved_tracks: BTreeMap::from([(uri.into(), None)]),
            saved_albums: BTreeMap::from([(
                "spotify:album:saved".into(),
                crate::store::SavedAlbumRecord {
                    uri: "spotify:album:saved".into(),
                    name: "Saved".into(),
                    artists: vec!["Artist".into()],
                    release_date: None,
                    album_type: Some("album".into()),
                    added_at: None,
                    track_uris: vec!["spotify:track:on-album".into()],
                }
                .into(),
            )]),
        },
        lastfm,
        Arc::clone(&service),
    );
    let incomplete = collection_membership_from(&state.library, &state.spotify_membership);
    assert!(!incomplete.contains(uri));
    assert!(!incomplete.contains_album("spotify:album:saved"));
    service
        .rerank_collection_batch(1, &incomplete, &LastFmMappings::default())
        .await
        .unwrap();
    assert!(!service.snapshot().await.unwrap().matches[&row.stable_id].candidates[0].in_library);

    let mut exact = state.spotify_membership.snapshot();
    exact.complete = true;
    state.spotify_membership.set_for_test(exact);
    let complete = collection_membership_from(&state.library, &state.spotify_membership);
    assert!(complete.contains(uri));
    assert!(complete.contains_album("spotify:album:saved"));
    service
        .rerank_collection_batch(1, &complete, &LastFmMappings::default())
        .await
        .unwrap();
    assert!(service.snapshot().await.unwrap().matches[&row.stable_id].candidates[0].in_library);
}

#[test]
fn collection_cache_requires_track_search_terms_and_literal_singles_is_release_shaped() {
    assert_eq!(
        collection_album_search_term("  sarah brightman eden  "),
        "sarah brightman eden"
    );
    for (query, expected) in [
        (album_search_term("Artist", "Singles"), true),
        (track_search_term("Artist", "Song"), false),
        ("track:\"album:Song\" artist:\"Artist\"".into(), false),
        ("custom album:\"Song\" artist:\"Artist\"".into(), false),
    ] {
        assert_eq!(is_album_search_term(&query), expected, "{query}");
    }
    let collection = collection_row("Artist", "Song");
    let legacy = MatchResult {
        source_id: collection.stable_id.clone(),
        search_term: "album:\"Singles\" artist:\"Artist\"".into(),
        confidence: None,
        selected_uri: None,
        candidates: Default::default(),
        track_matches: BTreeMap::new(),
    };
    assert!(row_needs_match(&collection, Some(&legacy)));
    let mut release = collection.clone();
    release.album = "Singles".into();
    assert!(!row_needs_match(&release, Some(&legacy)));
}

#[test]
fn fuzzy_strategy_remains_independent_per_target() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Album", "One", 1),
            scrobble("artist", "album", "one", 2),
            scrobble("Artist", "Album", "Two", 3),
        ],
    );
    let first = session.rows[0].stable_id.clone();
    let second = session.rows[1].stable_id.clone();
    session.matches.insert(
        first.clone(),
        MatchResult {
            source_id: first.clone(),
            search_term: String::new(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:one".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::from([(first.clone(), "spotify:track:one".into())]),
        },
    );
    session.matches.insert(
        second.clone(),
        MatchResult {
            source_id: second.clone(),
            search_term: String::new(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:two".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::from([(second.clone(), "spotify:track:two".into())]),
        },
    );
    session
        .count_modes
        .insert("spotify:track:one".into(), CountMode::Sum);
    session
        .count_modes
        .insert("spotify:track:two".into(), CountMode::Zero);
    assert_eq!(
        historical_count_for_target(&session, "spotify:track:one", &[&session.rows[0]]),
        2
    );
    assert_eq!(
        historical_count_for_target(&session, "spotify:track:two", &[&session.rows[1]]),
        0
    );
}

#[test]
fn history_is_max_count_and_max_latest_with_earliest_added_at() {
    let mut library = Library::new();
    let id = library.add(retune_core::model::NewTrack {
        uri: "spotify:track:song".into(),
        source: SourceId::Music,
        art: "Artist".into(),
        alb: "Album".into(),
        name: "Song".into(),
        duration: Duration::from_secs(1),
        added_at: Some(50),
        ..retune_core::model::NewTrack::default()
    });
    library.merge_history_absolute("spotify:track:song", Some(8), None, Some(90));
    apply_history_updates(
        &mut library,
        &[HistoryUpdate {
            uri: "spotify:track:song".into(),
            play_count: Some(4),
            earliest: Some(10),
            latest: Some(100),
        }],
    );
    let track = library.get(id).unwrap();
    assert_eq!(
        (track.play_count, track.last_played_at, track.added_at),
        (8, Some(100), Some(10))
    );
    apply_history_updates(
        &mut library,
        &[HistoryUpdate {
            uri: "spotify:track:song".into(),
            play_count: Some(0),
            earliest: None,
            latest: None,
        }],
    );
    assert_eq!(library.get(id).unwrap().play_count, 8);
}

#[test]
fn history_reapply_populates_a_track_materialized_by_content_import() {
    let mut library = Library::new();
    let updates = [HistoryUpdate {
        uri: "spotify:track:new".into(),
        play_count: Some(42),
        earliest: Some(10),
        latest: Some(100),
    }];
    apply_history_updates(&mut library, &updates);
    let id = library.add(retune_core::model::NewTrack {
        uri: "spotify:track:new".into(),
        ..Default::default()
    });
    apply_history_updates(&mut library, &updates);
    apply_history_updates(&mut library, &updates);
    let track = library.get(id).unwrap();
    assert_eq!(
        (track.play_count, track.last_played_at, track.added_at),
        (42, Some(100), Some(10))
    );
}

#[test]
fn content_and_history_intents_are_independent_but_not_both_empty() {
    let defaults = ImportDefaults::default();
    assert_eq!(
        (
            defaults.import_content,
            defaults.include_historical_play_counts,
            defaults.whole_album
        ),
        (true, true, false)
    );
    assert!(PageOptions {
        import_content: true,
        include_historical_play_counts: false,
        ..PageOptions::default()
    }
    .validate()
    .is_ok());
    assert!(PageOptions {
        import_content: false,
        include_historical_play_counts: true,
        ..PageOptions::default()
    }
    .validate()
    .is_ok());
    assert!(PageOptions {
        import_content: false,
        include_historical_play_counts: false,
        ..PageOptions::default()
    }
    .validate()
    .is_err());
    for rating in [0, 6] {
        assert!(PageOptions {
            rating: Some(rating),
            ..PageOptions::default()
        }
        .validate()
        .is_err());
    }
    assert!(PageOptions {
        import_content: false,
        include_historical_play_counts: true,
        whole_album: true,
        ..PageOptions::default()
    }
    .validate()
    .is_err());
}

#[tokio::test]
async fn accepting_mapped_rows_keeps_the_unmapped_tail_for_later() {
    for (archive_batch, archive_remainder) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path());
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
        session.rows = vec![
            SourceRow {
                stable_id: "matched".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Matched".into(),
                variants: Vec::new(),
                play_count: 900,
                earliest: 1,
                latest: 1,
            },
            SourceRow {
                stable_id: "unmatched".into(),
                artist: "Artist".into(),
                album: "Album".into(),
                track: "Unmatched".into(),
                variants: Vec::new(),
                play_count: 1,
                earliest: 1,
                latest: 1,
            },
        ];
        session.batches = build_review_batches(&session.rows);
        session.phase = ImportPhase::Review;
        session.matches.insert(
            "matched".into(),
            MatchResult {
                source_id: "matched".into(),
                search_term: "Matched".into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:matched".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([("matched".into(), "spotify:track:matched".into())]),
            },
        );
        session.page_options.insert(
            batch_options_key(1),
            PageOptions {
                import_content: false,
                selected_track_ids: BTreeSet::from(["unmatched".into()]),
                ..PageOptions::default()
            },
        );
        service.save(session).await.unwrap();
        let session = service.snapshot().await.unwrap();
        let options = service.page(1, "Artist", "Album").await.unwrap().options;
        assert_eq!(
            options.selected_track_ids,
            BTreeSet::from(["matched".into()])
        );
        let mut plan = build_apply_plan(
            &session,
            "spotify",
            1,
            "Artist",
            "Album",
            &["matched".into()],
            archive_batch,
            options.clone(),
        )
        .unwrap();
        plan.archive_remainder = archive_remainder;
        assert_eq!(plan.committed_ids, vec!["matched"]);
        assert_eq!(plan.updates.len(), 1);
        assert_eq!(plan.updates[0].play_count, Some(900));
        assert_eq!(plan.mappings.len(), 1);
        commit_apply_plan(&service, &plan).await.unwrap();
        let session = service.snapshot().await.unwrap();
        assert_eq!(session.remaining(), usize::from(!archive_remainder));
        assert_eq!(
            default_decision(&session, "matched").status,
            RowStatus::Done
        );
        assert_eq!(
            default_decision(&session, "unmatched").status,
            if archive_batch {
                RowStatus::Skipped
            } else {
                RowStatus::Pending
            }
        );
        assert_eq!(
            session.page_options[&batch_options_key(1)].selected_track_ids,
            options.selected_track_ids
        );
        if archive_remainder {
            assert_eq!(
                session.archived_source_ids,
                BTreeSet::from(["matched".into(), "unmatched".into()])
            );
            continue;
        }
        // Mapping the leftover later must preserve the first accepted count contribution.
        let mut session = session;
        let mut tail_match = session.matches["matched"].clone();
        tail_match.source_id = "unmatched".into();
        tail_match.track_matches =
            BTreeMap::from([("unmatched".into(), "spotify:track:matched".into())]);
        session.matches.insert("unmatched".into(), tail_match);
        service.save(session).await.unwrap();
        let session = service.snapshot().await.unwrap();
        let options = service.page(1, "Artist", "Album").await.unwrap().options;
        assert_eq!(
            options.selected_track_ids,
            BTreeSet::from(["matched".into(), "unmatched".into()])
        );
        let next = build_apply_plan(
            &session,
            "spotify",
            1,
            "Artist",
            "Album",
            &["unmatched".into()],
            false,
            options,
        )
        .unwrap();
        assert_eq!(next.committed_ids, vec!["unmatched"]);
        assert_eq!(next.updates[0].play_count, Some(901));
    }
}

#[tokio::test]
async fn accept_all_plan_marks_unselected_source_rows_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.rows = vec![
        SourceRow {
            stable_id: "matched".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Matched".into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        },
        SourceRow {
            stable_id: "unmatched".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Unmatched".into(),
            variants: Vec::new(),
            play_count: 1,
            earliest: 1,
            latest: 1,
        },
    ];
    session.batches = build_review_batches(&session.rows);
    session.phase = ImportPhase::Review;
    session.page_options.insert(
        batch_options_key(1),
        PageOptions {
            import_content: false,
            selected_track_ids: BTreeSet::from(["matched".into()]),
            ..PageOptions::default()
        },
    );
    session.matches.insert(
        "matched".into(),
        MatchResult {
            source_id: "matched".into(),
            search_term: "Matched".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:matched".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::from([("matched".into(), "spotify:track:matched".into())]),
        },
    );
    service.save(session.clone()).await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(AcceptAllCursor {
                session_id: session.cache_id.clone(),
                lastfm_username: "user".into(),
                spotify_account_id: "spotify".into(),
                next_batch_index: 0,
            });
            Ok(())
        })
        .await
        .unwrap();
    assert!(enqueue_next_accept_all_job(&service).await.unwrap());
    let job = service.next_apply_job().await.unwrap();
    assert_eq!(job.plan.committed_ids, vec!["matched"]);
    service.claim_apply_job(&job.id).await.unwrap().unwrap();
    commit_apply_plan(&service, &job.plan).await.unwrap();
    service.remove_apply_job(&job.id).await.unwrap();
    let session = service.snapshot().await.unwrap();
    assert_eq!(
        default_decision(&session, "matched").status,
        RowStatus::Done
    );
    assert_eq!(
        default_decision(&session, "unmatched").status,
        RowStatus::Skipped
    );
}

#[test]
fn content_only_history_update_preserves_counts_and_last_played() {
    let mut library = Library::new();
    let id = library.add(retune_core::model::NewTrack {
        uri: "spotify:track:content".into(),
        added_at: Some(50),
        ..Default::default()
    });
    library.merge_history_absolute("spotify:track:content", Some(8), None, Some(90));
    apply_history_updates(
        &mut library,
        &[HistoryUpdate {
            uri: "spotify:track:content".into(),
            play_count: None,
            earliest: Some(10),
            latest: None,
        }],
    );
    let track = library.get(id).unwrap();
    assert_eq!(
        (track.play_count, track.last_played_at, track.added_at),
        (8, Some(90), Some(10))
    );
}

#[tokio::test]
async fn fake_spotify_transport_keeps_album_and_track_import_memberships_exact() {
    let album = membership_uris_for_import(
        true,
        true,
        Some("spotify:album:album"),
        &["spotify:track:ignored".into()],
    )
    .unwrap();
    let tracks = membership_uris_for_import(
        true,
        false,
        None,
        &[
            "spotify:track:one".into(),
            "spotify:track:two".into(),
            "spotify:track:one".into(),
        ],
    )
    .unwrap();
    let client = retune_spotify::client::fake_client(
        [
            retune_spotify::client::Response::json(204, Value::Null),
            retune_spotify::client::Response::json(204, Value::Null),
        ],
        "user-library-modify",
    );
    client.save_to_library(&album).await.unwrap();
    client.save_to_library(&tracks).await.unwrap();
    let requests = client.transport().requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        url::Url::parse(&requests[0].url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "uris")
            .unwrap()
            .1,
        "spotify:album:album"
    );
    assert_eq!(
        url::Url::parse(&requests[1].url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "uris")
            .unwrap()
            .1,
        "spotify:track:one,spotify:track:two"
    );

    let mut album_membership = SpotifyLibraryState {
        account_id: "spotify-user".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    };
    album_membership.add_saved_album(SavedAlbumRecord {
        uri: "spotify:album:album".into(),
        name: "Album".into(),
        artists: vec!["Artist".into()],
        release_date: None,
        album_type: None,
        added_at: Some(100),
        track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
    });
    assert!(album_membership.saved_tracks.is_empty());
    assert_eq!(album_membership.saved_albums.len(), 1);

    let mut track_membership = SpotifyLibraryState {
        account_id: "spotify-user".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    };
    for uri in ["spotify:track:one", "spotify:track:two"] {
        track_membership.add_saved_track(uri.into(), Some(100));
    }
    assert!(track_membership.saved_albums.is_empty());
    assert_eq!(track_membership.saved_tracks.len(), 2);
}

#[test]
fn batch_ignores_defer_backlog_sweeps() {
    assert!(!ReviewAction::IgnoreAlbum.sweeps_backlog());
    assert!(ReviewAction::IgnoreArtist.sweeps_backlog());
    assert!(ReviewAction::Restore.sweeps_backlog());
}

#[tokio::test]
async fn shared_review_controller_rejects_bad_views_then_archives_and_advances_offline() {
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, _) = test_app_state(dir.path(), Library::new(), &[]);
    let mut session = apply_test_session_with_two_batches();
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    service.save(session).await.unwrap();
    let mut services = crate::api::Services::for_test(
        dir.path(),
        Library::new(),
        SpotifyLibraryState {
            account_id: "spotify-user".into(),
            complete: true,
            ..Default::default()
        },
        lastfm,
        Arc::clone(&service),
    );
    services
        .token_store
        .save(&Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: u64::MAX,
            scopes: "user-library-modify".into(),
            playback_credentials: None,
        })
        .unwrap();
    use crate::api::AppEvent;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    services.set_test_events(Arc::new(move |event| {
        let _ = tx.send(event);
        Ok(())
    }));
    let services = Arc::new(services);
    let current =
        serde_json::json!({"kind":"current", "sort":"plays", "query":"Artist", "archived":false});
    let request = crate::api::Request::read(
        "searchImportBatches",
        serde_json::json!({"request":current}),
    )
    .unwrap();
    let brief = services.request(request, &|_| {}).await.unwrap();
    assert_eq!(brief["items"].as_array().unwrap().len(), 1);
    assert!(brief.get("index").is_none());
    assert_eq!(brief["cursor"]["next"], 2);
    let original = services
        .import_queue_window(projection_open())
        .await
        .unwrap()
        .unwrap();
    let key = || ReviewBatchKey {
        batch_id: 1,
        artist: "Artist".into(),
        album: "Album".into(),
    };
    let commit = |query: &str| {
        services.commit_import_review(
            key(),
            ReviewAction::ArchiveBatch,
            resume_review(original.revision, query),
        )
    };
    assert!(commit(&"x".repeat(1025)).await.is_err());
    assert_eq!(services.import_state().await.unwrap().remaining, 2);
    let result = services
        .commit_import_review(
            key(),
            ReviewAction::ArchiveBatch,
            serde_json::from_value(current).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        matches!(rx.try_recv().unwrap(), AppEvent::ImportReviewCommitted { revision } if revision == result.revision)
    );
    let window = result.queue.unwrap();
    assert!(window.index.is_none());
    assert_eq!(window.items.len(), 1);
    assert_eq!(result.state.remaining, 1);
    assert_eq!(window.cursor.unwrap().selected, Some(2));
    assert!(window.revision > original.revision);
    assert_eq!(services.import_state().await.unwrap().remaining, 1);
    // Block the sweep after the save. Losing this editor must not prevent
    // a second editor from observing the subsequent reconciliation.
    let gate = service.reconciliation_lock.lock().await;
    let pending = services.commit_import_review(
        ReviewBatchKey {
            batch_id: 2,
            ..key()
        },
        ReviewAction::IgnoreArtist,
        resume_review(window.revision, ""),
    );
    tokio::select! {
        result = pending => panic!("sweep completed while gated: {:?}", result.err()),
        event = rx.recv() => assert!(matches!(event, Some(AppEvent::ImportReviewCommitted { revision }) if revision > result.revision)),
        _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("missing commit notification"),
    }
    drop(gate);
    let changed = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap();
    assert!(matches!(changed, Some(AppEvent::ImportChanged)));
}

#[tokio::test]
async fn fully_ignored_review_action_reaches_done_and_has_queue_status() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    service
        .checkpoint_page(
            1,
            ParsedRecentTracksPage {
                page: 1,
                total_pages: Some(1),
                tracks: vec![
                    scrobble("A", "Album", "One", 1),
                    scrobble("A", "Album", "Two", 2),
                ],
                ..ParsedRecentTracksPage::default()
            },
        )
        .await
        .unwrap();
    service.aggregate_cached(None).await.unwrap();
    let mut session = service.snapshot().await.unwrap();
    session.phase = ImportPhase::Review;
    service.save(session.clone()).await.unwrap();
    service
        .review_action(
            "lastfm-user",
            "spotify-user",
            1,
            ReviewAction::IgnoreAlbum,
            "A",
            "Album",
        )
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    let refs = session.rows.iter().collect::<Vec<_>>();
    assert_eq!(session.phase, ImportPhase::Done);
    assert_eq!(
        queue_status(&session, &refs),
        Some(QueueStatus::IgnoredAlbum)
    );
    assert_eq!(session.remaining(), 0);
}

#[tokio::test]
async fn album_review_actions_cover_an_unbounded_release_batch() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1000);
    aggregate_scrobbles(
        &mut session.rows,
        &(0..205)
            .map(|index| scrobble("Artist", "Album", &format!("Track {index}"), index + 1))
            .collect::<Vec<_>>(),
    );
    session.phase = ImportPhase::Review;
    service.save(session.clone()).await.unwrap();

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::IgnoreAlbum,
            "Artist",
            "Album",
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert_eq!(queue.len(), 1);
    assert!(queue
        .iter()
        .all(|item| item.status == Some(QueueStatus::IgnoredAlbum) && !item.remaining));

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::Restore,
            "Artist",
            "Album",
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert!(queue
        .iter()
        .all(|item| item.status.is_none() && item.remaining));

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::SkipAlbum,
            "Artist",
            "Album",
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert!(queue
        .iter()
        .all(|item| item.status == Some(QueueStatus::Skipped) && item.remaining));
}

#[tokio::test]
async fn album_review_actions_cover_every_identity_in_a_cluster() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100);
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Release", "One", 1),
            scrobble("Artist", "Release: Best", "Two", 2),
        ],
    );
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::IgnoreAlbum,
            "Artist",
            "Release: Best",
        )
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    assert!(session.rows.iter().all(|row| {
        default_decision(&session, &row.stable_id).status == RowStatus::IgnoredAlbum
    }));
    let mappings = service.mappings_for("user", Some("spotify")).await.unwrap();
    assert_eq!(
        mappings.ignored_albums,
        BTreeSet::from([
            source_album_key("Artist", "Release"),
            source_album_key("Artist", "Release: Best"),
        ])
    );

    service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::Restore,
            "Artist",
            "Release: Best",
        )
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    assert!(session
        .rows
        .iter()
        .all(|row| { default_decision(&session, &row.stable_id).status == RowStatus::Pending }));
    assert!(service
        .mappings_for("user", Some("spotify"))
        .await
        .unwrap()
        .ignored_albums
        .is_empty());
}

#[tokio::test]
async fn owned_review_mutations_reject_mismatch_and_suspension() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 10);
    session.phase = ImportPhase::Review;
    service.save(session).await.unwrap();

    assert!(service
        .set_search_terms("other", "spotify", false)
        .await
        .is_err());
    let mut session = service.snapshot().await.unwrap();
    session.phase = ImportPhase::Suspended;
    service.save(session).await.unwrap();

    assert!(service
        .review_action(
            "user",
            "spotify",
            1,
            ReviewAction::IgnoreAlbum,
            "Artist",
            "Album"
        )
        .await
        .is_err());
    assert!(service
        .update_options(
            "user",
            "spotify",
            1,
            "Artist",
            "Album",
            PageOptions::default(),
        )
        .await
        .is_err());
    assert!(service
        .set_count_mode("user", "spotify", "spotify:track:target", CountMode::Zero)
        .await
        .is_err());
    assert!(service
        .set_search_terms("user", "spotify", false)
        .await
        .is_err());
    assert!(service
        .set_match(
            "user",
            "spotify",
            1,
            MatchResult {
                source_id: "id".into(),
                search_term: "track".into(),
                confidence: None,
                selected_uri: None,
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            },
        )
        .await
        .is_err());
    assert!(service
        .select_match("user", "spotify", 1, "id", "spotify:track:target")
        .await
        .is_err());

    let session = service.snapshot().await.unwrap();
    assert_eq!(session.phase, ImportPhase::Suspended);
    assert!(session.page_options.is_empty());
    assert!(session.matches.is_empty());
    assert!(session.search_terms);
}

#[test]
fn bad_options_are_reset_and_an_unreadable_import_is_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    store.save(&session).unwrap();
    assert_eq!(store.load().unwrap(), Some(session.clone()));
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(dir.path().join("lastfm-import.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    let mut invalid_options = session.clone();
    invalid_options.page_options.insert(
        "Artist\u{1f}Album".into(),
        PageOptions {
            rating: Some(6),
            ..PageOptions::default()
        },
    );
    store.save(&invalid_options).unwrap();
    assert_eq!(store.load().unwrap(), Some(session.clone()));

    let mut invalid = session.clone();
    invalid.defaults = ImportDefaults {
        import_content: false,
        include_historical_play_counts: false,
        whole_album: false,
    };
    store.save(&invalid).unwrap();
    assert_eq!(store.load().unwrap(), Some(session.clone()));

    fs::write(dir.path().join("lastfm-import.json"), br"not json").unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("quarantine")
    }));

    let mut unknown = LastFmImportSessionV2::new("user".into(), "spotify".into(), 42);
    unknown.version = 99;
    store.save(&unknown).unwrap();
    assert_eq!(store.load().unwrap(), None);
    assert!(fs::read_dir(dir.path()).unwrap().count() >= 2);
}

#[tokio::test]
async fn page_checkpoint_resume_is_idempotent_and_account_mismatch_suspends() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    service.set_metadata(2, 2).await.unwrap();
    let parsed = parsed_page(2, 2, vec![scrobble("Artist", "Album", "Track", 10)]);
    service.checkpoint_page(2, parsed.clone()).await.unwrap();
    service.checkpoint_page(2, parsed).await.unwrap();
    service
        .checkpoint_page(1, parsed_page(1, 2, Vec::new()))
        .await
        .unwrap();
    service.aggregate_cached(None).await.unwrap();
    let resumed = Service::new(dir.path());
    let session = resumed.snapshot().await.unwrap();
    assert_eq!(session.next_page, 0);
    assert_eq!(session.rows.len(), 1);
    assert_eq!(session.included_scrobbles, 1);

    let mismatch = resumed.start_or_resume("other-user", 600, None).await;
    assert!(mismatch.is_err());
    assert_eq!(
        resumed.snapshot().await.unwrap().phase,
        ImportPhase::Suspended
    );
    let resumed_for_owner = resumed
        .start_or_resume("lastfm-user", 600, None)
        .await
        .unwrap();
    assert_eq!(resumed_for_owner.phase, Some(ImportPhase::Review));
}

#[tokio::test]
async fn search_terms_preference_round_trips_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    let mut review_session = service.snapshot().await.unwrap();
    review_session.phase = ImportPhase::Review;
    service.save(review_session).await.unwrap();
    service
        .set_search_terms("lastfm-user", "spotify-user", false)
        .await
        .unwrap();
    assert!(!service.state().await.search_terms);
    let resumed = Service::new(dir.path());
    assert!(!resumed.state().await.search_terms);
}

#[tokio::test]
async fn overlapping_mutations_preserve_memory_and_disk_changes() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    let mut review_session = service.snapshot().await.unwrap();
    review_session.phase = ImportPhase::Review;
    service.save(review_session).await.unwrap();
    let (search_terms, count_mode) = tokio::join!(
        service.set_search_terms("lastfm-user", "spotify-user", false),
        service.set_count_mode(
            "lastfm-user",
            "spotify-user",
            "spotify:track:target",
            CountMode::Overwrite
        ),
    );
    search_terms.unwrap();
    count_mode.unwrap();
    let current = service.snapshot().await.unwrap();
    assert!(!current.search_terms);
    assert_eq!(current.default_count_mode, CountMode::Overwrite);
    assert!(current.count_modes.is_empty());
    let resumed = Service::new(dir.path());
    let persisted = resumed.snapshot().await.unwrap();
    assert!(!persisted.search_terms);
    assert_eq!(persisted.default_count_mode, CountMode::Overwrite);
    assert!(persisted.count_modes.is_empty());
}

#[tokio::test]
async fn failed_blocking_persistence_does_not_commit_live_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    let mut review_session = service.snapshot().await.unwrap();
    review_session.phase = ImportPhase::Review;
    service.save(review_session).await.unwrap();
    let hook = crate::store::SaveHook::new(true);
    service.store.arm_save(Arc::clone(&hook));
    let mutation = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_search_terms("lastfm-user", "spotify-user", false)
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        while !hook.is_reached() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("blocking save should reach its failure hook");
    hook.wait_until_reached();
    hook.release();

    let error = mutation.await.unwrap().unwrap_err();
    assert!(error.message.contains("injected save failure"));
    assert!(service.snapshot().await.unwrap().search_terms);
    assert!(
        ImportSessionStore::new(dir.path())
            .load()
            .unwrap()
            .unwrap()
            .search_terms
    );
}

#[tokio::test]
async fn matching_cannot_write_through_suspension() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    service
        .checkpoint_page(
            1,
            ParsedRecentTracksPage {
                page: 1,
                total_pages: Some(1),
                tracks: vec![scrobble("Artist", "Album", "Track", 10)],
                ..ParsedRecentTracksPage::default()
            },
        )
        .await
        .unwrap();
    service.suspend_for_account_mismatch().await.unwrap();
    let result = service
        .set_matches(
            "lastfm-user",
            "spotify-user",
            1,
            vec![MatchResult {
                source_id: "artist\u{1f}album\u{1f}track".into(),
                search_term: "track search".into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:target".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::new(),
            }],
            None,
        )
        .await;
    assert!(result.is_err());
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.phase, ImportPhase::Suspended);
    assert!(session.matches.is_empty());
}

#[tokio::test]
async fn suspended_reads_are_redacted_and_empty() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "prior-user", "prior-spotify", 500).await;
    service
        .checkpoint_page(
            1,
            ParsedRecentTracksPage {
                page: 1,
                total_pages: Some(1),
                tracks: vec![scrobble("Prior Artist", "Prior Album", "Track", 10)],
                ..ParsedRecentTracksPage::default()
            },
        )
        .await
        .unwrap();
    service.suspend_for_account_mismatch().await.unwrap();
    let state = service.state().await;
    assert_eq!(state.phase, Some(ImportPhase::Suspended));
    assert_eq!(state.username, None);
    assert_eq!(state.spotify_account_id, None);
    assert_eq!(state.remaining, 0);
    assert!(service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items
        .is_empty());
    assert!(service
        .page(1, "Prior Artist", "Prior Album")
        .await
        .is_none());
}

#[tokio::test]
async fn mismatched_pages_do_not_advance_and_page_batches_are_compact() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    service.set_metadata(2, 1).await.unwrap();
    let mismatched = parsed_page(2, 2, vec![scrobble("Artist", "Album", "Track", 10)]);
    assert!(service
        .checkpoint_page(1, mismatched.clone())
        .await
        .is_err());
    assert_eq!(service.snapshot().await.unwrap().next_page, 2);
    service.checkpoint_page(2, mismatched).await.unwrap();
    let duplicate_page = parsed_page(
        1,
        2,
        vec![
            scrobble("Artist", "Album", "Track", 10),
            scrobble("artist", "album", "track", 20),
        ],
    );
    service.checkpoint_page(1, duplicate_page).await.unwrap();
    service.aggregate_cached(None).await.unwrap();
    let session = service.snapshot().await.unwrap();
    assert_eq!(session.batches[0].source_ids.len(), 1);
    assert_eq!(session.next_page, 0);
}

#[tokio::test]
async fn queue_reports_exact_entity_counts_for_current_page_choices() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    let parsed = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        total: Some(2),
        tracks: vec![
            scrobble("Artist", "Album", "One", 10),
            scrobble("Artist", "Album", "Two", 20),
        ],
        ..ParsedRecentTracksPage::default()
    };
    service.checkpoint_page(1, parsed).await.unwrap();
    service.aggregate_cached(None).await.unwrap();
    let mut review_session = service.snapshot().await.unwrap();
    review_session.phase = ImportPhase::Review;
    service.save(review_session).await.unwrap();
    let rows = service.snapshot().await.unwrap().rows;
    for row in &rows {
        let uri = format!("spotify:track:{}", row.track.to_lowercase());
        let mut track_matches = BTreeMap::new();
        track_matches.insert(row.stable_id.clone(), uri.clone());
        service
            .set_match(
                "lastfm-user",
                "spotify-user",
                1,
                MatchResult {
                    source_id: row.stable_id.clone(),
                    search_term: "album search".into(),
                    confidence: Some(Confidence::Exact),
                    selected_uri: Some("spotify:album:album".into()),
                    candidates: vec![AlbumCandidate {
                        uri: "spotify:album:album".into(),
                        name: "Album".into(),
                        artist: "Artist".into(),
                        in_library: false,
                        track_uris: vec![uri],
                        track_names: vec![row.track.clone()],
                        track_artists: vec!["Artist".into()],
                        track_albums: vec!["Album".into()],
                        track_durations: Vec::new(),
                        relation: Some(AlbumRelation::BestMatch),
                    }]
                    .into(),
                    track_matches,
                },
            )
            .await
            .unwrap();
    }
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert_eq!((queue[0].album_entities, queue[0].track_entities), (0, 2));

    service
        .update_options(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            PageOptions {
                whole_album: true,
                selected_track_ids: rows.iter().map(|row| row.stable_id.clone()).collect(),
                ..PageOptions::default()
            },
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert_eq!((queue[0].album_entities, queue[0].track_entities), (1, 0));

    let selected_track_ids = rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<BTreeSet<_>>();
    service
        .update_options(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            PageOptions {
                whole_album: false,
                selected_track_ids,
                ..PageOptions::default()
            },
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert_eq!((queue[0].album_entities, queue[0].track_entities), (0, 2));

    service
        .update_options(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            PageOptions {
                import_content: false,
                include_historical_play_counts: true,
                ..PageOptions::default()
            },
        )
        .await
        .unwrap();
    let queue = service
        .queue_page(0, LASTFM_QUEUE_PAGE_LIMIT)
        .await
        .unwrap()
        .items;
    assert_eq!((queue[0].album_entities, queue[0].track_entities), (0, 0));
}

#[test]
fn exact_album_match_defaults_to_whole_album_until_user_overrides_it() {
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "Album", "One", 1),
            scrobble("Artist", "Album", "Two", 2),
        ],
    );
    session.phase = ImportPhase::Review;
    session.batches = vec![ImportBatch {
        page: 1,
        source_ids: session
            .rows
            .iter()
            .map(|row| row.stable_id.clone())
            .collect(),
        custom: false,
        presentation_name: None,
        collection_shaped: None,
        representative_artist: None,
        representative_album: None,
        album_labels: Vec::new(),
    }];
    let candidate = AlbumCandidate {
        uri: "spotify:album:album".into(),
        name: "Album".into(),
        artist: "Artist".into(),
        in_library: false,
        track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
        track_names: vec!["One".into(), "Two".into()],
        track_artists: vec!["Artist".into(), "Artist".into()],
        track_albums: vec!["Album".into(), "Album".into()],
        track_durations: Vec::new(),
        relation: Some(AlbumRelation::BestMatch),
    };
    for (row, target) in session
        .rows
        .clone()
        .into_iter()
        .zip(["spotify:track:one", "spotify:track:two"])
    {
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: "album".into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(candidate.uri.clone()),
                candidates: vec![candidate.clone()].into(),
                track_matches: BTreeMap::from([(row.stable_id, target.into())]),
            },
        );
    }

    let options = session.options_for_batch(1, "Artist", "Album");
    assert!(options.whole_album);
    let plan = build_apply_plan(
        &session,
        "spotify-user",
        1,
        "Artist",
        "Album",
        &options
            .selected_track_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>(),
        true,
        options.clone(),
    )
    .unwrap();
    assert!(matches!(
        plan.membership,
        ApplyMembership::Album { ref uri, .. } if uri == "spotify:album:album"
    ));
    assert!(matches!(
        plan.metadata_uris.as_slice(),
        [first, second] if first == "spotify:track:one" && second == "spotify:track:two"
    ));

    session.page_options.insert(
        batch_options_key(1),
        PageOptions {
            whole_album: false,
            selected_track_ids: options.selected_track_ids,
            ..PageOptions::default()
        },
    );
    assert!(!session.options_for_batch(1, "Artist", "Album").whole_album);

    session
        .page_options
        .get_mut(&batch_options_key(1))
        .unwrap()
        .whole_album = true;
    for selected in [Some("spotify:track:one"), None] {
        for result in session.matches.values_mut() {
            result.selected_uri = selected.map(str::to_owned);
        }
        assert!(!session.options_for_batch(1, "Artist", "Album").whole_album);
        let page = page_view(
            Some(&session),
            &LastFmSyncState::default(),
            1,
            "Artist",
            "Album",
        )
        .unwrap();
        assert!(!page.options.whole_album);
    }
}

#[tokio::test]
async fn collection_whole_album_guard_covers_persist_and_apply_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session =
        LastFmImportSessionV2::new_with_defaults("user".into(), 100, ImportDefaults::default());
    aggregate_scrobbles(
        &mut session.rows,
        &[
            scrobble("Artist", "", "One", 1),
            scrobble("Artist", "", "Two", 2),
        ],
    );
    session.phase = ImportPhase::Review;
    session.spotify_account_id = Some("spotify".into());
    session.batches = build_review_batches(&session.rows);
    let selected_ids = session
        .rows
        .iter()
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    for (row, target) in session
        .rows
        .clone()
        .into_iter()
        .zip(["spotify:track:one", "spotify:track:two"])
    {
        session.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: track_search_term("Artist", &row.track),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(target.into()),
                candidates: vec![AlbumCandidate {
                    uri: target.into(),
                    name: row.track.clone(),
                    artist: "Artist".into(),
                    track_uris: vec![target.into()],
                    track_names: vec![row.track.clone()],
                    track_artists: vec!["Artist".into()],
                    track_albums: vec![String::new()],
                    track_durations: Vec::new(),
                    relation: Some(AlbumRelation::BestMatch),
                    ..AlbumCandidate::default()
                }]
                .into(),
                track_matches: BTreeMap::from([(row.stable_id, target.into())]),
            },
        );
    }
    service.save(session.clone()).await.unwrap();
    let whole_album = PageOptions {
        whole_album: true,
        selected_track_ids: selected_ids.iter().cloned().collect(),
        ..PageOptions::default()
    };
    assert!(service
        .update_options("user", "spotify", 1, "Artist", "", whole_album.clone(),)
        .await
        .is_err());
    assert!(!service
        .snapshot()
        .await
        .unwrap()
        .page_options
        .contains_key(&batch_options_key(1)));
    assert!(build_apply_plan(
        &session,
        "spotify",
        1,
        "Artist",
        "",
        &selected_ids,
        false,
        whole_album.clone(),
    )
    .is_err());

    let mut coherent = service.snapshot().await.unwrap();
    let album_uri = "spotify:album:album";
    for (row, target) in coherent
        .rows
        .clone()
        .into_iter()
        .zip(["spotify:track:one", "spotify:track:two"])
    {
        coherent.matches.insert(
            row.stable_id.clone(),
            MatchResult {
                source_id: row.stable_id.clone(),
                search_term: album_search_term("Artist", "Singles"),
                confidence: Some(Confidence::Exact),
                selected_uri: Some(album_uri.into()),
                candidates: vec![AlbumCandidate {
                    uri: album_uri.into(),
                    name: "Singles".into(),
                    artist: "Artist".into(),
                    track_uris: vec!["spotify:track:one".into(), "spotify:track:two".into()],
                    track_names: vec!["One".into(), "Two".into()],
                    track_artists: vec!["Artist".into(), "Artist".into()],
                    track_albums: vec!["Singles".into(), "Singles".into()],
                    track_durations: Vec::new(),
                    relation: Some(AlbumRelation::BestMatch),
                    ..AlbumCandidate::default()
                }]
                .into(),
                track_matches: BTreeMap::from([(row.stable_id, target.into())]),
            },
        );
    }
    service.save(coherent).await.unwrap();
    service
        .update_options("user", "spotify", 1, "Artist", "", whole_album.clone())
        .await
        .unwrap();
    let persisted = service.snapshot().await.unwrap();
    assert!(persisted.page_options[&batch_options_key(1)].whole_album);
    let plan = build_apply_plan(
        &persisted,
        "spotify",
        1,
        "Artist",
        "",
        &selected_ids,
        false,
        whole_album,
    )
    .unwrap();
    assert!(matches!(
        plan.membership,
        ApplyMembership::Album { ref uri, .. } if uri == album_uri
    ));
}

#[tokio::test]
async fn selecting_an_album_candidate_remaps_every_related_source_track() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    start_bound(&service, "lastfm-user", "spotify-user", 500).await;
    let parsed = ParsedRecentTracksPage {
        page: 1,
        total_pages: Some(1),
        tracks: vec![
            scrobble("Artist", "Album", "One", 10),
            scrobble("Artist", "Album", "Two", 20),
        ],
        ..ParsedRecentTracksPage::default()
    };
    service.checkpoint_page(1, parsed).await.unwrap();
    service.aggregate_cached(None).await.unwrap();
    let mut review_session = service.snapshot().await.unwrap();
    review_session.phase = ImportPhase::Review;
    service.save(review_session).await.unwrap();
    let rows = service.snapshot().await.unwrap().rows;
    for row in &rows {
        let old_track = format!("spotify:track:old-{}", row.track.to_lowercase());
        let new_track = format!("spotify:track:new-{}", row.track.to_lowercase());
        let mut track_matches = BTreeMap::new();
        track_matches.insert(row.stable_id.clone(), old_track.clone());
        let mut candidates = vec![
            AlbumCandidate {
                uri: "spotify:album:old".into(),
                name: "Old release".into(),
                artist: "Artist".into(),
                in_library: false,
                track_uris: vec![old_track],
                track_names: vec![row.track.clone()],
                track_artists: vec!["Artist".into()],
                track_albums: vec!["Old release".into()],
                track_durations: Vec::new(),
                relation: Some(AlbumRelation::BestMatch),
            },
            AlbumCandidate {
                uri: "spotify:album:new".into(),
                name: "Alternate release".into(),
                artist: "Artist".into(),
                in_library: false,
                track_uris: vec![new_track.clone()],
                track_names: vec![row.track.clone()],
                track_artists: vec!["Artist".into()],
                track_albums: vec!["Alternate release".into()],
                track_durations: Vec::new(),
                relation: Some(AlbumRelation::BestMatch),
            },
        ];
        if row.stable_id == rows[0].stable_id {
            candidates.push(AlbumCandidate {
                uri: "spotify:track:rematched".into(),
                name: row.track.clone(),
                artist: "Artist".into(),
                in_library: false,
                track_uris: vec!["spotify:track:rematched".into()],
                track_names: vec![row.track.clone()],
                track_artists: vec!["Artist".into()],
                track_albums: vec!["The Classics".into()],
                track_durations: Vec::new(),
                relation: None,
            });
        }
        service
            .set_match(
                "lastfm-user",
                "spotify-user",
                1,
                MatchResult {
                    source_id: row.stable_id.clone(),
                    search_term: "album search".into(),
                    confidence: Some(Confidence::Exact),
                    selected_uri: Some("spotify:album:old".into()),
                    candidates: candidates.into(),
                    track_matches,
                },
            )
            .await
            .unwrap();
    }

    service
        .select_match(
            "lastfm-user",
            "spotify-user",
            1,
            &rows[0].stable_id,
            "spotify:album:new",
        )
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    for row in rows {
        let result = session.matches.get(&row.stable_id).unwrap();
        assert_eq!(result.selected_uri.as_deref(), Some("spotify:album:new"));
        assert_eq!(
            result.track_matches.get(&row.stable_id),
            Some(&format!("spotify:track:new-{}", row.track.to_lowercase()))
        );
    }

    let rows = service.snapshot().await.unwrap().rows;
    let first_id = rows[0].stable_id.clone();
    let second_id = rows[1].stable_id.clone();
    service
        .select_match(
            "lastfm-user",
            "spotify-user",
            1,
            &first_id,
            "spotify:track:rematched",
        )
        .await
        .unwrap();
    let session = service.snapshot().await.unwrap();
    let first = session.matches.get(&first_id).unwrap();
    assert_eq!(first.selected_uri.as_deref(), Some("spotify:album:new"));
    assert_eq!(first.confidence, Some(Confidence::Exact));
    assert_eq!(first.track_matches.len(), 2);
    assert_eq!(
        first.track_matches.get(&first_id).map(String::as_str),
        Some("spotify:track:rematched")
    );
    assert_eq!(
        first.track_matches.get(&second_id).map(String::as_str),
        Some("spotify:track:new-two")
    );
    assert_eq!(
        first
            .candidates
            .iter()
            .find(|candidate| candidate.uri == "spotify:album:new")
            .map(|candidate| candidate.name.as_str()),
        Some("Alternate release")
    );
    let sibling = session.matches.get(&second_id).unwrap();
    assert_eq!(sibling.selected_uri.as_deref(), Some("spotify:album:new"));
    assert_eq!(sibling.confidence, Some(Confidence::Exact));
    assert_eq!(
        sibling.track_matches.get(&second_id).map(String::as_str),
        Some("spotify:track:new-two")
    );
}

#[test]
fn picker_candidate_refresh_preserves_selection_until_explicit_choice() {
    let old_track = "spotify:track:old".to_owned();
    let old_album = AlbumCandidate {
        uri: "spotify:album:old".into(),
        name: "Old release".into(),
        artist: "Artist".into(),
        in_library: false,
        track_uris: vec![old_track.clone()],
        track_names: vec!["One".into()],
        track_artists: vec!["Artist".into()],
        track_albums: vec!["Old release".into()],
        track_durations: Vec::new(),
        relation: Some(AlbumRelation::BestMatch),
    };
    let previous = MatchResult {
        source_id: "id".into(),
        search_term: "album search".into(),
        confidence: Some(Confidence::Exact),
        selected_uri: Some(old_album.uri.clone()),
        candidates: vec![old_album].into(),
        track_matches: BTreeMap::from([(String::from("id"), old_track.clone())]),
    };
    let refreshed = match_result_for(
        "id".into(),
        "track search".into(),
        vec![AlbumCandidate {
            uri: "spotify:track:new".into(),
            name: "New result".into(),
            artist: "Artist".into(),
            in_library: false,
            track_uris: vec!["spotify:track:new".into()],
            track_names: vec!["One".into()],
            track_artists: vec!["Artist".into()],
            track_albums: vec!["Release".into()],
            track_durations: Vec::new(),
            relation: Some(AlbumRelation::BestMatch),
        }],
        "One",
        None,
    );
    let preserved = preserve_match_selection(refreshed, Some(&previous), "id", "One");

    assert_eq!(preserved.selected_uri, previous.selected_uri);
    assert_eq!(preserved.track_matches, previous.track_matches);
    assert!(preserved
        .candidates
        .iter()
        .any(|candidate| candidate.uri == "spotify:album:old"));
    assert!(preserved
        .candidates
        .iter()
        .any(|candidate| candidate.uri == "spotify:track:new"));

    let stale = MatchResult {
        selected_uri: Some("spotify:track:same".into()),
        candidates: vec![AlbumCandidate {
            uri: "spotify:track:same".into(),
            relation: None,
            ..collection_candidate("spotify:track:same", "Song", "Artist", false)
        }]
        .into(),
        track_matches: BTreeMap::from([("id".into(), "spotify:track:same".into())]),
        ..previous.clone()
    };
    let refreshed = match_result_for(
        "id".into(),
        "track search".into(),
        vec![AlbumCandidate {
            uri: "spotify:track:same".into(),
            relation: Some(AlbumRelation::BestMatch),
            ..collection_candidate("spotify:track:same", "Song", "Artist", false)
        }],
        "Song",
        None,
    );
    let preserved = preserve_match_selection(refreshed, Some(&stale), "id", "Song");
    assert_eq!(
        preserved.candidates[0].relation,
        Some(AlbumRelation::BestMatch)
    );

    let unselected = MatchResult {
        selected_uri: None,
        confidence: None,
        track_matches: BTreeMap::new(),
        ..previous
    };
    let automatically_selected = match_result_for(
        "id".into(),
        "album search".into(),
        vec![AlbumCandidate {
            uri: "spotify:album:new".into(),
            name: "New release".into(),
            artist: "Various Artists".into(),
            in_library: false,
            track_uris: vec!["spotify:track:new".into()],
            track_names: vec!["One".into()],
            track_artists: vec!["Artist".into()],
            track_albums: vec!["New release".into()],
            track_durations: Vec::new(),
            relation: Some(AlbumRelation::BestMatch),
        }],
        "One",
        Some("spotify:album:new"),
    );
    let refreshed =
        preserve_match_selection(automatically_selected, Some(&unselected), "id", "One");
    assert_eq!(refreshed.selected_uri.as_deref(), Some("spotify:album:new"));
}

fn apply_test_plan_for(
    session: &LastFmImportSessionV2,
    batch_id: u32,
    source_id: &str,
    track_uri: &str,
) -> ApplyPlan {
    ApplyPlan {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: "spotify-user".into(),
        batch_id,
        artist: "Artist".into(),
        album: "Album".into(),
        batch_source_ids: Vec::new(),
        committed_ids: vec![source_id.into()],
        archive_batch: false,
        archive_remainder: false,
        options: PageOptions::default(),
        membership: ApplyMembership::None,
        updates: vec![HistoryUpdate {
            uri: track_uri.into(),
            play_count: Some(3),
            earliest: Some(10),
            latest: Some(20),
        }],
        metadata_uris: Vec::new(),
        mappings: Vec::new(),
    }
}

fn apply_test_plan(session: &LastFmImportSessionV2) -> ApplyPlan {
    apply_test_plan_for(session, 1, "source", "spotify:track:one")
}

#[test]
fn apply_failure_policy_is_independent_of_display_text() {
    let localized: ApplyFailure = crate::spotify_membership::SpotifyActionFailure {
        message: MessageCode::SpotifyLimited {
            quota_exhausted: false,
            resume_at: Some(7_261),
        }
        .saying("Spotify is taking a short break."),
        endpoint_family: Some("/me/tracks".into()),
        source: None,
    }
    .into();
    assert_eq!(localized.code, ApplyFailureCode::SpotifyRateLimited);
    assert!(localized.is_spotify_limit());
    assert_eq!(localized.endpoint_family.as_deref(), Some("/me/tracks"));
    assert_eq!(localized.retry_at, Some(7_261));
    assert!(!localized.ambiguous_outcome);

    let misleading: ApplyFailure = crate::spotify_membership::SpotifyActionFailure {
        message: "Spotify rate limited /me/library; this is display copy only".into(),
        endpoint_family: None,
        source: None,
    }
    .into();
    assert_eq!(misleading.code, ApplyFailureCode::ApplyFailed);
    assert_eq!(misleading.retry_at, None);

    let ambiguous: ApplyFailure = crate::spotify_membership::SpotifyActionFailure {
        message: MessageCode::SpotifyChangeUncertain.saying("Outcome is uncertain."),
        endpoint_family: Some("/me/library".into()),
        source: None,
    }
    .into();
    assert_eq!(ambiguous.endpoint_family.as_deref(), Some("/me/library"));
    assert!(ambiguous.ambiguous_outcome);
}

fn apply_test_session() -> LastFmImportSessionV2 {
    let mut session = LastFmImportSessionV2::new("lastfm-user".into(), "spotify-user".into(), 100);
    session.phase = ImportPhase::Review;
    session.rows = vec![SourceRow {
        stable_id: "source".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Song".into(),
        variants: vec![SourceVariant {
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Song".into(),
            play_count: 3,
            earliest: 10,
            latest: 20,
        }],
        play_count: 3,
        earliest: 10,
        latest: 20,
    }];
    session.batches = vec![ImportBatch {
        page: 1,
        source_ids: vec!["source".into()],
        custom: false,
        presentation_name: None,
        collection_shaped: None,
        representative_artist: None,
        representative_album: None,
        album_labels: Vec::new(),
    }];
    session
}

fn apply_test_session_with_two_batches() -> LastFmImportSessionV2 {
    let mut session = apply_test_session();
    session.rows.push(SourceRow {
        stable_id: "source-two".into(),
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Song two".into(),
        variants: vec![SourceVariant {
            artist: "Artist".into(),
            album: "Album".into(),
            track: "Song two".into(),
            play_count: 2,
            earliest: 11,
            latest: 21,
        }],
        play_count: 2,
        earliest: 11,
        latest: 21,
    });
    session.batches.push(ImportBatch {
        page: 2,
        source_ids: vec!["source-two".into()],
        custom: false,
        presentation_name: None,
        collection_shaped: None,
        representative_artist: None,
        representative_album: None,
        album_labels: Vec::new(),
    });
    session
}

#[tokio::test]
async fn enqueue_persists_frozen_apply_job_before_returning() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);

    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();

    let persisted = IncrementalStore::new(directory.path()).load().unwrap();
    assert_eq!(persisted.apply_queue.len(), 1);
    assert_eq!(persisted.apply_queue[0].plan, plan);
    assert_eq!(persisted.apply_queue[0].status, ApplyJobStatus::Queued);
}

#[tokio::test]
async fn enqueue_does_not_recover_or_mutate_an_incremental_journal() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.journal = Some(LastFmApplicationJournal {
                library: crate::lastfm::LibraryTransition::Full {
                    before_library: Library::new(),
                    after_library: Library::new(),
                },
                checkpoint_before: None,
                checkpoint_after: None,
                backlog_before: Vec::new(),
                backlog_after: Vec::new(),
                consumed_receipts: Vec::new(),
            });
            Ok(())
        })
        .await
        .unwrap();
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    assert!(service.sync_snapshot().await.journal.is_some());
}

#[tokio::test]
async fn queued_batches_are_hidden_but_failed_batches_reappear_with_choices() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();

    assert_eq!(service.queue_page(0, 10).await.unwrap().total, 0);
    let key = ReviewBatchKey {
        batch_id: 1,
        artist: "Artist".into(),
        album: "Album".into(),
    };
    assert!(service.prepare_detail_search(&key).await.unwrap().is_none());
    service
        .fail_apply_job_with(
            &format!("{}:1", session.cache_id),
            ApplyFailure {
                code: ApplyFailureCode::SpotifyRateLimited,
                message: Box::new("try again".into()),
                endpoint_family: Some("/me/library".into()),
                retry_at: Some(7_261),
                ambiguous_outcome: false,
            },
        )
        .await
        .unwrap();
    let queue = service.queue_page(0, 10).await.unwrap();
    assert_eq!(queue.total, 1);
    assert_eq!(queue.items[0].status, Some(QueueStatus::Failed));
    assert_eq!(queue.items[0].problem, Some("try again".into()));
    assert!(matches!(
        service.prepare_detail_search(&key).await.unwrap(),
        Some((DetailSearch::Cached, _))
    ));
    assert_eq!(queue.items[0].retry_at, Some(7_261));
    assert_eq!(
        service
            .snapshot()
            .await
            .unwrap()
            .decisions
            .get("source")
            .cloned()
            .unwrap_or_default(),
        RowDecision::default()
    );
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(AcceptAllCursor {
                session_id: session.cache_id.clone(),
                lastfm_username: session.lastfm_username.clone(),
                spotify_account_id: "spotify-user".into(),
                next_batch_index: 1,
            });
            Ok(())
        })
        .await
        .unwrap();
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let sync = service.sync_snapshot().await;
    let retried = sync.apply_queue.first().unwrap();
    assert_eq!(retried.status, ApplyJobStatus::Queued);
    assert_eq!(retried.error, None);
    assert_eq!(retried.error_code, None);
    assert_eq!(retried.retry_at, None);
    let claimed = service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.error, None);
    assert_eq!(claimed.error_code, None);
    assert_eq!(claimed.retry_at, None);
}

#[tokio::test]
async fn queued_committed_rows_leave_remaining_until_they_are_failed_or_removed() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);
    service.enqueue_apply_plan(plan, None).await.unwrap();

    assert_eq!(service.state().await.remaining, 0);
    service
        .fail_apply_job(&format!("{}:1", session.cache_id), "retry".into())
        .await
        .unwrap();
    assert_eq!(service.state().await.remaining, 1);
}

#[tokio::test]
async fn apply_failures_preserve_an_unrelated_incremental_problem() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.sync_problem = Some("incremental download is paused".into());
            Ok(())
        })
        .await
        .unwrap();
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    service
        .fail_apply_job(&format!("{}:1", session.cache_id), "apply failed".into())
        .await
        .unwrap();
    assert_eq!(
        service
            .sync_snapshot()
            .await
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("incremental download is paused")
    );
    service
        .remove_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap();
    assert_eq!(
        service
            .sync_snapshot()
            .await
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("incremental download is paused")
    );
}

#[tokio::test]
async fn accept_all_cursor_checkpoints_survive_restart() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let cursor = AcceptAllCursor {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: "spotify-user".into(),
        next_batch_index: 4,
    };
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(cursor.clone());
            Ok(())
        })
        .await
        .unwrap();

    let resumed = Service::new(directory.path());
    assert_eq!(resumed.sync_snapshot().await.accept_all, Some(cursor));
    assert!(resumed.state().await.applying_all);
    assert!(ensure_review_mutable(&resumed).await.is_err());
}

#[tokio::test]
async fn failed_bulk_apply_is_visible_and_retry_restores_its_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let cursor = AcceptAllCursor {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: "spotify-user".into(),
        next_batch_index: 3,
    };
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(cursor);
            Ok(())
        })
        .await
        .unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), Some(2))
        .await
        .unwrap();
    service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    service
        .fail_apply_job(&format!("{}:1", session.cache_id), "retry".into())
        .await
        .unwrap();
    assert!(!apply_work_pending(&service).await);
    assert!(!service.state().await.applying_all);
    assert!(service.sync_snapshot().await.accept_all.is_none());

    let restarted = Service::new(directory.path());
    let failed_queue = restarted.queue_page(0, 10).await.unwrap();
    assert_eq!(failed_queue.items[0].status, Some(QueueStatus::Failed));
    restarted
        .retry_failed_apply(
            &session.cache_id,
            1,
            &session.lastfm_username,
            "spotify-user",
        )
        .await
        .unwrap();
    assert!(restarted.state().await.applying_all);
    let retried = restarted.next_apply_job().await.unwrap();
    assert_eq!(retried.bulk_index, Some(2));
    restarted.remove_apply_job(&retried.id).await.unwrap();
    assert_eq!(
        restarted
            .sync_snapshot()
            .await
            .accept_all
            .unwrap()
            .next_batch_index,
        3
    );
}

#[tokio::test]
async fn a_failed_apply_lets_others_run_and_retries_after_them() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    let first = apply_test_plan_for(&session, 1, "source", "spotify:track:one");
    let second = apply_test_plan_for(&session, 2, "source-two", "spotify:track:two");
    service
        .enqueue_apply_plan(first.clone(), None)
        .await
        .unwrap();
    service.enqueue_apply_plan(second, None).await.unwrap();
    service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap();
    service
        .fail_apply_job(&format!("{}:1", session.cache_id), "retry".into())
        .await
        .unwrap();
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 2);
    assert!(service
        .enqueue_apply_plan(
            apply_test_plan_for(&session, 3, "source-two", "spotify:track:two"),
            None,
        )
        .await
        .is_err());
    let mut changed = first.clone();
    changed.artist = "Changed".into();
    assert!(service.enqueue_apply_plan(changed, None).await.is_err());
    service
        .retry_failed_apply(
            &session.cache_id,
            1,
            &session.lastfm_username,
            "spotify-user",
        )
        .await
        .unwrap();
    let queue = service.sync_snapshot().await.apply_queue;
    assert_eq!(queue.len(), 2);
    assert_eq!(queue[0].plan.batch_id, 2);
    assert_eq!(queue[1].plan, first);
    assert_eq!(queue[1].status, ApplyJobStatus::Queued);
}

#[tokio::test]
async fn a_blocked_worker_does_not_block_enqueue_or_next_batch_projection() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    let first = apply_test_plan_for(&session, 1, "source", "spotify:track:one");
    let second = apply_test_plan_for(&session, 2, "source-two", "spotify:track:two");
    service.enqueue_apply_plan(first, None).await.unwrap();
    let first_job_id = format!("{}:1", session.cache_id);

    let (claimed_sender, claimed_receiver) = tokio::sync::oneshot::channel();
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let worker_barrier = Arc::clone(&barrier);
    let worker_service = Arc::clone(&service);
    let worker = tokio::spawn(async move {
        let claimed = worker_service
            .claim_apply_job(&first_job_id)
            .await
            .unwrap()
            .is_some();
        claimed_sender.send(claimed).unwrap();
        worker_barrier.wait().await;
    });
    assert!(claimed_receiver.await.unwrap());

    let next_batch = service.queue_page(0, 10).await.unwrap();
    assert_eq!(next_batch.total, 1);
    assert_eq!(next_batch.items[0].page, 2);
    service.enqueue_apply_plan(second, None).await.unwrap();
    assert_eq!(service.sync_snapshot().await.apply_queue.len(), 2);

    barrier.wait().await;
    worker.await.unwrap();
}

#[tokio::test]
async fn apply_effect_executor_runs_serial_stages_and_removes_after_decision() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    let job = service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_by_effect = Arc::clone(&seen);
    let service_by_effect = Arc::clone(&service);
    execute_apply_job(&service, &job, move |stage, _plan| {
        let seen = Arc::clone(&seen_by_effect);
        let service = Arc::clone(&service_by_effect);
        Box::pin(async move {
            seen.lock().await.push(stage);
            if stage == ApplyJobStage::Decision {
                assert_eq!(service.sync_snapshot().await.apply_queue.len(), 1);
            }
            Ok(())
        })
    })
    .await
    .unwrap();
    assert_eq!(
        *seen.lock().await,
        vec![
            ApplyJobStage::Upstream,
            ApplyJobStage::Local,
            ApplyJobStage::Mappings,
            ApplyJobStage::Decision,
        ]
    );
    assert!(service.sync_snapshot().await.apply_queue.is_empty());
}

#[tokio::test]
async fn blocked_apply_effect_does_not_block_a_second_enqueue_or_projection() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    service
        .enqueue_apply_plan(
            apply_test_plan_for(&session, 1, "source", "spotify:track:one"),
            None,
        )
        .await
        .unwrap();
    let first = service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let started = Arc::new(Mutex::new(Some(started_tx)));
    let release = Arc::new(Mutex::new(Some(release_rx)));
    let effect = tokio::spawn({
        let service = Arc::clone(&service);
        let started = Arc::clone(&started);
        let release = Arc::clone(&release);
        async move {
            execute_apply_job(&service, &first, move |stage, _plan| {
                let started = Arc::clone(&started);
                let release = Arc::clone(&release);
                Box::pin(async move {
                    if stage == ApplyJobStage::Upstream {
                        if let Some(sender) = started.lock().await.take() {
                            sender.send(()).unwrap();
                        }
                        let receiver = release.lock().await.take();
                        if let Some(receiver) = receiver {
                            receiver.await.unwrap();
                        }
                    }
                    Ok(())
                })
            })
            .await
        }
    });
    started_rx.await.unwrap();
    let second = apply_test_plan_for(&session, 2, "source-two", "spotify:track:two");
    service.enqueue_apply_plan(second, None).await.unwrap();
    assert_eq!(service.state().await.remaining, 0);
    assert_eq!(service.sync_snapshot().await.apply_queue.len(), 2);
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 1);
    release_tx.send(()).unwrap();
    effect.await.unwrap().unwrap();
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 2);
}

#[tokio::test]
async fn apply_worker_rechecks_after_release_when_enqueue_races_empty_observation() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let run = service.claim_apply_runner().unwrap();
    let (observed_tx, observed_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let worker_service = Arc::clone(&service);
    let worker = tokio::spawn(async move {
        let run = run;
        assert!(!apply_work_pending(&worker_service).await);
        observed_tx.send(()).unwrap();
        release_rx.await.unwrap();
        drop(run);
        assert!(apply_work_pending(&worker_service).await);
        assert!(worker_service.claim_apply_runner().is_some());
    });
    observed_rx.await.unwrap();
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    release_tx.send(()).unwrap();
    worker.await.unwrap();
}

#[tokio::test]
async fn cancelled_and_panicked_runner_guards_release_their_claims() {
    for panic in [false, true] {
        let running = Arc::new(AtomicBool::new(false));
        let task_running = Arc::clone(&running);
        let started = Arc::new(tokio::sync::Notify::new());
        let task_started = Arc::clone(&started);
        let task = tokio::spawn(async move {
            let _run = RunnerGuard::claim(&task_running, &std::sync::Weak::new()).unwrap();
            task_started.notify_one();
            if panic {
                panic!("runner panic");
            }
            std::future::pending::<()>().await;
        });
        started.notified().await;
        if panic {
            assert!(task.await.unwrap_err().is_panic());
        } else {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        assert!(RunnerGuard::claim(&running, &std::sync::Weak::new()).is_some());
    }
}

#[tokio::test]
async fn each_failed_apply_stage_retries_from_its_persisted_checkpoint() {
    for failed_stage in [
        ApplyJobStage::Upstream,
        ApplyJobStage::Local,
        ApplyJobStage::Mappings,
        ApplyJobStage::Decision,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new(directory.path());
        let session = apply_test_session();
        service.save(session.clone()).await.unwrap();
        let plan = apply_test_plan(&session);
        service
            .enqueue_apply_plan(plan.clone(), None)
            .await
            .unwrap();
        let job = service
            .claim_apply_job(&format!("{}:1", session.cache_id))
            .await
            .unwrap()
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_by_effect = Arc::clone(&seen);
        let failure = failed_stage;
        let result = execute_apply_job(&service, &job, move |stage, _plan| {
            let seen = Arc::clone(&seen_by_effect);
            Box::pin(async move {
                seen.lock().await.push(stage);
                if stage == failure {
                    Err(ApplyFailure::apply_failed(format!("failed at {stage:?}")))
                } else {
                    Ok(())
                }
            })
        })
        .await;
        assert!(result.is_err());
        service
            .fail_apply_job(&job.id, result.unwrap_err().message.message)
            .await
            .unwrap();
        service.enqueue_apply_plan(plan, None).await.unwrap();
        let retried = service.claim_apply_job(&job.id).await.unwrap().unwrap();
        assert_eq!(retried.stage, failed_stage);
        let resumed = Arc::new(Mutex::new(Vec::new()));
        let resumed_by_effect = Arc::clone(&resumed);
        execute_apply_job(&service, &retried, move |stage, _plan| {
            let resumed = Arc::clone(&resumed_by_effect);
            Box::pin(async move {
                resumed.lock().await.push(stage);
                Ok(())
            })
        })
        .await
        .unwrap();
        assert_eq!(
            *resumed.lock().await,
            [
                ApplyJobStage::Upstream,
                ApplyJobStage::Local,
                ApplyJobStage::Mappings,
                ApplyJobStage::Decision,
            ][failed_stage as usize..]
                .to_vec()
        );
    }
}

#[tokio::test]
async fn restarting_a_running_job_resumes_before_a_queued_job() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    service
        .enqueue_apply_plan(
            apply_test_plan_for(&session, 1, "source", "spotify:track:one"),
            None,
        )
        .await
        .unwrap();
    service
        .enqueue_apply_plan(
            apply_test_plan_for(&session, 2, "source-two", "spotify:track:two"),
            None,
        )
        .await
        .unwrap();
    let first_id = format!("{}:1", session.cache_id);
    service.claim_apply_job(&first_id).await.unwrap().unwrap();
    service
        .mark_apply_stage(&first_id, ApplyJobStage::Mappings)
        .await
        .unwrap();
    let restarted = Service::new(directory.path());
    let first = restarted.next_apply_job().await.unwrap();
    assert_eq!(first.status, ApplyJobStatus::Running);
    assert_eq!(first.stage, ApplyJobStage::Mappings);
    execute_apply_job(&restarted, &first, |_stage, _plan| {
        Box::pin(async { Ok(()) })
    })
    .await
    .unwrap();
    let second = restarted.next_apply_job().await.unwrap();
    assert_eq!(second.plan.batch_id, 2);
}

#[tokio::test]
async fn production_upstream_effect_saves_one_album_and_checkpoint_replay_skips_it() {
    let directory = tempfile::tempdir().unwrap();
    let (_, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    let mut session = apply_test_session();
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    service.save(session.clone()).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify-user".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    state
        .token_store
        .save(&Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: u64::MAX,
            scopes: "user-library-modify".into(),
            playback_credentials: None,
        })
        .unwrap();
    let client = fake_client(
        [
            Response::json(
                200,
                serde_json::json!({
                    "id": "one", "uri": "spotify:album:one", "name": "Album",
                    "artists": [], "images": [],
                    "tracks": {"items": [{
                        "uri": "spotify:track:one", "name": "One", "duration_ms": 1000,
                        "artists": [], "album": null
                    }], "next": null, "total": 1}
                }),
            ),
            Response::json(204, Value::Null),
        ],
        "user-library-modify",
    );
    let mut plan = apply_test_plan(&session);
    plan.membership = ApplyMembership::Album {
        uri: "spotify:album:one".into(),
        name: "Album".into(),
        artist: "Artist".into(),
    };
    plan.options.whole_album = true;
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let job = service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    {
        let mut membership = state.spotify_membership.lock().await;
        let library_owner = state.library.owner();
        run_apply_upstream_effect(
            &service,
            &mut membership,
            &library_owner,
            &state.cooldown_store,
            &client,
            &job.plan,
            crate::unix_now(),
        )
        .await
        .unwrap();
    }
    let requests = client.transport().requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.url.contains("/me/library"))
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.url.contains("/me/tracks"))
            .count(),
        0
    );
    let library_request = requests
        .iter()
        .find(|request| request.url.contains("/me/library"))
        .unwrap();
    assert_eq!(
        url::Url::parse(&library_request.url)
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == "uris")
            .unwrap()
            .1,
        "spotify:album:one"
    );
    service
        .mark_apply_stage(&job.id, ApplyJobStage::Local)
        .await
        .unwrap();
    let restarted = Service::new(directory.path());
    let resumed = restarted.next_apply_job().await.unwrap();
    assert_eq!(resumed.stage, ApplyJobStage::Local);
    execute_apply_job(&restarted, &resumed, |_stage, _plan| {
        Box::pin(async { Ok(()) })
    })
    .await
    .unwrap();
    assert_eq!(client.transport().requests().len(), 2);
}

#[tokio::test]
async fn production_upstream_effect_reuses_collection_cache_without_track_reads() {
    let directory = tempfile::tempdir().unwrap();
    let (_, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    let row = collection_test_row("One");
    let mut session = collection_session(std::slice::from_ref(&row));
    let mut album = collection_album(
        "spotify:album:album",
        "Artist",
        &[("One", "spotify:track:one")],
    );
    album.matching.name = "Album".into();
    album.matching.track_albums = vec!["Album".into()];
    album.release_date = Some("1994".into());
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            selected_album_uris: vec![album.matching.uri.clone()],
            cached_candidates: vec![album],
            ..CollectionAlbumMatchState::default()
        },
    );
    service.save(session.clone()).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    state
        .token_store
        .save(&Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: u64::MAX,
            scopes: "user-library-modify".into(),
            playback_credentials: None,
        })
        .unwrap();
    let client = fake_client([Response::json(200, Value::Null)], "user-library-modify");
    let mut plan = apply_test_plan_for(&session, 1, &row.stable_id, "spotify:track:one");
    plan.lastfm_username = "user".into();
    plan.spotify_account_id = "spotify".into();
    plan.album.clear();
    plan.membership = ApplyMembership::Tracks(vec!["spotify:track:one".into()]);
    plan.metadata_uris = vec!["spotify:track:one".into()];

    {
        let mut membership = state.spotify_membership.lock().await;
        let library_owner = state.library.owner();
        run_apply_upstream_effect(
            &service,
            &mut membership,
            &library_owner,
            &state.cooldown_store,
            &client,
            &plan,
            crate::unix_now(),
        )
        .await
        .unwrap();
    }

    let requests = client.transport().requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].url.contains("/me/library"));
    assert!(!requests[0].url.contains("/tracks/"));
    let library = state.library.lock().unwrap();
    let track = library.tracks().first().unwrap();
    assert_eq!(track.uri, "spotify:track:one");
    assert_eq!(track.name, "One");
    assert_eq!(track.art, "Artist");
    assert_eq!(track.alb, "Album");
    assert_eq!(track.duration, Duration::from_secs(180));
    assert_eq!(track.release_date.as_deref(), Some("1994"));
}

/// Runs a whole-album batch while Spotify limits library saves.
async fn apply_during_spotify_limit(
    directory: &std::path::Path,
    library: Library,
    candidates: Vec<AlbumCandidate>,
) -> (
    Arc<Service>,
    TestHost,
    Result<(), ApplyFailure>,
    ReviewApplyJob,
) {
    let (_, service, state) = test_app_state(directory, library, &[]);
    let mut session = apply_test_session();
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    session.matches.insert(
        "source".into(),
        MatchResult {
            source_id: "source".into(),
            search_term: String::new(),
            confidence: None,
            selected_uri: Some("spotify:album:one".into()),
            candidates: Arc::new(candidates),
            track_matches: BTreeMap::new(),
        },
    );
    service.save(session.clone()).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify-user".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let now = crate::unix_now();
    state
        .cooldown_store
        .record_cooldown("/me", crate::store::CooldownKind::Quota, now + 3_600, now)
        .unwrap();
    let mut plan = apply_test_plan(&session);
    plan.membership = ApplyMembership::Album {
        uri: "spotify:album:one".into(),
        name: "Album".into(),
        artist: "Artist".into(),
    };
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let job = service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();
    let result = {
        let use_cases = application::UseCases::new(
            application::Owners {
                service: &state.lastfm_import,
                lastfm: &state.lastfm,
                membership: &state.spotify_membership,
                library: &state.library,
                settings: &state.settings,
                cooldown_store: &state.cooldown_store,
            },
            || Err("a limited apply must not contact Spotify".into()),
            || Ok(true),
        );
        execute_apply_job(&service, &job, |stage, plan| {
            use_cases.run_apply_effect(stage, plan, || Ok(()))
        })
        .await
    };
    (service, state, result, job)
}

#[tokio::test]
async fn spotify_limit_postpones_the_save_but_not_the_play_counts() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    library.add(retune_core::model::NewTrack {
        uri: "spotify:track:one".into(),
        ..Default::default()
    });
    let (service, state, result, _) =
        apply_during_spotify_limit(directory.path(), library, Vec::new()).await;
    result.unwrap();
    assert_eq!(state.library.lock().unwrap().tracks()[0].play_count, 3);
    let sync = service.sync_snapshot().await;
    assert!(sync.apply_queue.is_empty());
    assert_eq!(service.state().await.pending_spotify_saves, 1);
    assert_eq!(
        Service::new(directory.path())
            .state()
            .await
            .pending_spotify_saves,
        1
    );

    let client = Arc::new(fake_client(
        [
            Response::json(
                200,
                serde_json::json!({
                    "id": "one", "uri": "spotify:album:one", "name": "Album",
                    "artists": [], "images": [],
                    "tracks": {"items": [], "next": null, "total": 0}
                }),
            ),
            Response::json(204, Value::Null),
        ],
        "user-library-modify",
    ));
    let host = apply::WaitingSaves {
        service: &service,
        membership: &state.spotify_membership,
        library: &state.library,
        cooldown_store: &state.cooldown_store,
        provider: || Ok(client.clone()),
    };
    let send = || crate::lastfm::deferred::send_waiting(&host, &service.deferred_saves);
    assert_eq!(send().await, Ok(0));
    assert!(client.transport().requests().is_empty());
    state.cooldown_store.clear_quota(crate::unix_now()).unwrap();
    assert_eq!(send().await, Ok(1));
    assert!(client.transport().requests()[1].url.contains("/me/library"));
    assert_eq!(service.state().await.pending_spotify_saves, 0);
    assert_eq!(state.library.lock().unwrap().tracks()[0].play_count, 3);
}

#[tokio::test]
async fn spotify_limit_uses_saved_match_details_for_new_tracks() {
    let directory = tempfile::tempdir().unwrap();
    let candidate = AlbumCandidate {
        uri: "spotify:album:one".into(),
        name: "Album".into(),
        artist: "Artist".into(),
        track_uris: vec!["spotify:track:one".into()],
        track_names: vec!["Song".into()],
        ..Default::default()
    };
    let (_, state, result, _) =
        apply_during_spotify_limit(directory.path(), Library::new(), vec![candidate]).await;
    result.unwrap();
    let library = state.library.lock().unwrap();
    let track = &library.tracks()[0];
    assert_eq!((track.name.as_str(), track.play_count), ("Song", 3));
}

#[tokio::test]
async fn spotify_limit_still_holds_a_batch_with_an_unknown_track() {
    let directory = tempfile::tempdir().unwrap();
    let (service, _, result, job) =
        apply_during_spotify_limit(directory.path(), Library::new(), Vec::new()).await;
    assert!(result.unwrap_err().is_spotify_limit());
    let sync = service.sync_snapshot().await;
    assert_eq!(sync.apply_queue[0].id, job.id);
    assert_eq!(sync.apply_queue[0].stage, ApplyJobStage::Upstream);
    assert_eq!(service.state().await.pending_spotify_saves, 0);
}

#[tokio::test]
async fn application_seam_rejects_account_mismatch_before_provider_resolution() {
    let directory = tempfile::tempdir().unwrap();
    let (_, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    let mut session = apply_test_session();
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    service.save(session.clone()).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "different-account".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    state
        .token_store
        .save(&Tokens {
            access: "access".into(),
            refresh: "refresh".into(),
            expires_at: u64::MAX,
            scopes: "user-library-modify".into(),
            playback_credentials: None,
        })
        .unwrap();
    let provider_calls = std::sync::atomic::AtomicUsize::new(0);
    let mut plan = apply_test_plan(&session);
    plan.membership = ApplyMembership::Album {
        uri: "spotify:album:one".into(),
        name: "Album".into(),
        artist: "Artist".into(),
    };
    let result = {
        let membership = state.spotify_membership.lock().await;
        application::UseCases::new(
            application::Owners {
                service: &state.lastfm_import,
                lastfm: &state.lastfm,
                membership: &state.spotify_membership,
                library: &state.library,
                settings: &state.settings,
                cooldown_store: &state.cooldown_store,
            },
            || {
                provider_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Err("provider should not be resolved".into())
            },
            || Ok(true),
        )
        .validate_apply_account(
            &membership,
            &plan,
            false,
            "The connected account changed while applying this review batch.",
        )
        .await
    };
    assert!(result.is_err());
    assert_eq!(provider_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn prepared_import_reads_use_cached_state_without_provider_calls_or_writes() {
    let directory = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    let track_id = library.add(retune_core::model::NewTrack {
        uri: "spotify:track:one-0".into(),
        cat: "Christmas".into(),
        art: "Artist".into(),
        alb: "one".into(),
        ..Default::default()
    });
    library
        .set_track_rating(track_id, retune_core::Rating::new(4))
        .unwrap();
    library.merge_history_absolute("spotify:track:one-0", Some(42), None, None);
    let (_, service, state) = test_app_state(directory.path(), library, &[]);
    let row = collection_test_row("One");
    let mut session = collection_session(std::slice::from_ref(&row));
    let batch_id = session.batches[0].page;
    let album = collection_album_for_rows("spotify:album:one", std::slice::from_ref(&row), &[0]);
    session.collection_album_matches.insert(
        batch_id,
        CollectionAlbumMatchState {
            selected_album_uris: vec![album.matching.uri.clone()],
            cached_candidates: vec![album],
            ..CollectionAlbumMatchState::default()
        },
    );
    session.matches.insert(
        row.stable_id.clone(),
        MatchResult {
            source_id: row.stable_id.clone(),
            search_term: String::new(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:one-0".into()),
            candidates: vec![exact_collection_track(&row, "spotify:track:one-0")].into(),
            track_matches: BTreeMap::from([(row.stable_id.clone(), "spotify:track:one-0".into())]),
        },
    );
    service.save(session).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let cooldown_path = directory.path().join("cooldowns.json");
    let expired_cooldown = br#"{"/albums":{"kind":"transient","deadline":1}}"#;
    fs::write(&cooldown_path, expired_cooldown).unwrap();
    let session_path = directory.path().join("lastfm-import.json");
    fs::remove_file(&session_path).unwrap();
    let provider_calls = std::sync::atomic::AtomicUsize::new(0);
    let use_cases = application::UseCases::new(
        application::Owners {
            service: &state.lastfm_import,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || {
            provider_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err::<Arc<crate::spotify_session::Provider>, _>(
                "provider should not be resolved".into(),
            )
        },
        || Ok(true),
    );

    let state_view = use_cases.state(2).await.unwrap();
    assert_eq!(state_view.spotify_limit, None);
    assert_eq!(
        use_cases
            .queue(0, LASTFM_QUEUE_PAGE_LIMIT)
            .await
            .unwrap()
            .total,
        1
    );
    let (page, changed, network_search) = use_cases
        .page(ReviewBatchKey {
            batch_id,
            artist: "Artist".into(),
            album: String::new(),
        })
        .await
        .unwrap();
    let page = page.unwrap();
    assert_eq!(page.suggested_genre.as_deref(), Some("Christmas"));
    assert_eq!(
        page.library_matches["spotify:track:one-0"].play_count,
        Some(42)
    );
    assert_eq!(page.library_matches["spotify:track:one-0"].rating, Some(4));
    assert!(page.library_matches["spotify:track:one-0"].in_library);
    assert!(!page.library_matches["spotify:album:one"].in_library);
    assert!(!changed);
    assert!(!network_search);
    assert_eq!(provider_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert!(!session_path.exists());
    assert_eq!(fs::read(cooldown_path).unwrap(), expired_cooldown);
}

#[tokio::test]
async fn later_queued_plan_uses_prior_queued_history_for_sum_and_highest_modes() {
    for (mode, expected) in [(CountMode::Sum, 5), (CountMode::Overwrite, 3)] {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new(directory.path());
        let mut session = apply_test_session_with_two_batches();
        session.default_count_mode = mode;
        for (id, track) in [("source", "Song"), ("source-two", "Song two")] {
            session.matches.insert(
                id.into(),
                MatchResult {
                    source_id: id.into(),
                    search_term: track.into(),
                    confidence: Some(Confidence::Exact),
                    selected_uri: Some("spotify:track:shared".into()),
                    candidates: Default::default(),
                    track_matches: BTreeMap::from([(id.into(), "spotify:track:shared".into())]),
                },
            );
        }
        service.save(session.clone()).await.unwrap();
        let first_options = PageOptions {
            selected_track_ids: BTreeSet::from(["source".into()]),
            ..PageOptions::default()
        };
        let first = build_apply_plan(
            &session,
            "spotify-user",
            1,
            "Artist",
            "Album",
            &["source".into()],
            false,
            first_options,
        )
        .unwrap();
        service.enqueue_apply_plan(first, None).await.unwrap();
        let (_, sync) = service.snapshot_with_sync().await;
        let effective = effective_apply_session(&session, &sync.apply_queue);
        let second_options = PageOptions {
            selected_track_ids: BTreeSet::from(["source-two".into()]),
            ..PageOptions::default()
        };
        let second = build_apply_plan(
            &effective,
            "spotify-user",
            2,
            "Artist",
            "Album",
            &["source-two".into()],
            false,
            second_options.clone(),
        )
        .unwrap();
        let PreparedApply::Enqueue(projected) = prepare_apply(
            &session,
            &sync.apply_queue,
            2,
            ("Artist", "Album"),
            &["source-two".into()],
            false,
            false,
            second_options,
        )
        .unwrap() else {
            panic!("expected new plan")
        };
        assert_eq!(projected, second);
        assert_eq!(second.updates[0].play_count, Some(expected));
    }
}

/// Two batches share a track: 3 plays in the first, 2 in the second.
async fn shared_track_service(
    directory: &std::path::Path,
) -> (Arc<Service>, LastFmImportSessionV2) {
    let service = Service::new(directory);
    let mut session = apply_test_session_with_two_batches();
    for (id, track) in [("source", "Song"), ("source-two", "Song two")] {
        session.matches.insert(
            id.into(),
            MatchResult {
                source_id: id.into(),
                search_term: track.into(),
                confidence: Some(Confidence::Exact),
                selected_uri: Some("spotify:track:shared".into()),
                candidates: Default::default(),
                track_matches: BTreeMap::from([(id.into(), "spotify:track:shared".into())]),
            },
        );
    }
    service.save(session.clone()).await.unwrap();
    (service, session)
}

async fn accept_shared(
    service: &Service,
    session: &LastFmImportSessionV2,
    page: u32,
    id: &str,
) -> ApplyPlan {
    let (_, sync) = service.snapshot_with_sync().await;
    let PreparedApply::Enqueue(plan) = prepare_apply(
        session,
        &sync.apply_queue,
        page,
        ("Artist", "Album"),
        &[id.into()],
        false,
        false,
        PageOptions {
            selected_track_ids: BTreeSet::from([id.into()]),
            ..PageOptions::default()
        },
    )
    .unwrap() else {
        panic!("expected new plan")
    };
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    plan
}

#[tokio::test]
async fn retry_after_a_later_batch_keeps_both_batches_plays() {
    use ApplyJobStage::*;
    for (failed_at, second_count, retried_count) in
        [(Upstream, 2, 5), (Local, 2, 5), (Mappings, 5, 3)]
    {
        let directory = tempfile::tempdir().unwrap();
        let (service, session) = shared_track_service(directory.path()).await;
        let first_id = format!("{}:1", session.cache_id);
        let first = accept_shared(&service, &session, 1, "source").await;
        assert_eq!(first.updates[0].play_count, Some(3));
        service.claim_apply_job(&first_id).await.unwrap().unwrap();
        service
            .mark_apply_stage(&first_id, failed_at)
            .await
            .unwrap();
        service
            .fail_apply_job(&first_id, "offline".into())
            .await
            .unwrap();

        // The second batch is accepted and runs while the first stays failed.
        let second = accept_shared(&service, &session, 2, "source-two").await;
        assert_eq!(second.updates[0].play_count, Some(second_count));
        assert_eq!(service.next_apply_job().await.unwrap().plan, second);

        service
            .retry_failed_apply(
                &session.cache_id,
                1,
                &session.lastfm_username,
                "spotify-user",
            )
            .await
            .unwrap();
        let queue = service.sync_snapshot().await.apply_queue;
        assert_eq!(queue[0].plan, second);
        assert_eq!(queue[1].stage, failed_at);
        // Past the local stage the count is already written and is not reused.
        assert_eq!(queue[1].plan.updates[0].play_count, Some(retried_count));
    }
}

#[tokio::test]
async fn failed_batches_retry_themselves_when_due() {
    let directory = tempfile::tempdir().unwrap();
    let (service, session) = shared_track_service(directory.path()).await;
    let id = |page| format!("{}:{page}", session.cache_id);
    accept_shared(&service, &session, 1, "source").await;
    service
        .fail_apply_job_with(
            &id(1),
            ApplyFailure {
                code: ApplyFailureCode::SpotifyQuotaExhausted,
                retry_at: Some(100),
                ..ApplyFailure::apply_failed("limited")
            },
        )
        .await
        .unwrap();
    assert_eq!(service.resume_failed_applies(99).await.unwrap(), 0);
    assert!(service.next_apply_job().await.is_none());
    assert_eq!(service.resume_failed_applies(100).await.unwrap(), 1);
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 1);
    assert_eq!(service.resume_failed_applies(100).await.unwrap(), 0);
    service.remove_apply_job(&id(1)).await.unwrap();

    // Other failures have no deadline, so each attempt waits longer.
    accept_shared(&service, &session, 2, "source-two").await;
    for minutes in [5, 10, 20, 40, 60, 60] {
        service.claim_apply_job(&id(2)).await.unwrap().unwrap();
        let before = crate::unix_now();
        service
            .fail_apply_job(&id(2), "offline".into())
            .await
            .unwrap();
        let retry_at = service.sync_snapshot().await.apply_queue[0]
            .retry_at
            .unwrap();
        assert!((before + minutes * 60..=crate::unix_now() + minutes * 60).contains(&retry_at));
        assert_eq!(
            service.resume_failed_applies(retry_at - 1).await.unwrap(),
            0
        );
        assert_eq!(service.resume_failed_applies(retry_at).await.unwrap(), 1);
        assert!(service.next_apply_job().await.unwrap().automatic);
    }
    service
        .fail_apply_job(&id(2), "offline".into())
        .await
        .unwrap();
    service
        .retry_failed_apply(
            &session.cache_id,
            2,
            &session.lastfm_username,
            "spotify-user",
        )
        .await
        .unwrap();
    assert!(!service.next_apply_job().await.unwrap().automatic);
}

#[tokio::test]
async fn accept_all_skips_a_failed_batch() {
    let directory = tempfile::tempdir().unwrap();
    let (service, session) = shared_track_service(directory.path()).await;
    let failed = accept_shared(&service, &session, 1, "source").await;
    service
        .fail_apply_job(&format!("{}:1", session.cache_id), "offline".into())
        .await
        .unwrap();
    service
        .mutate_sync(|state| {
            state.accept_all = Some(AcceptAllCursor {
                session_id: session.cache_id.clone(),
                lastfm_username: session.lastfm_username.clone(),
                spotify_account_id: "spotify-user".into(),
                next_batch_index: 0,
            });
            Ok(())
        })
        .await
        .unwrap();
    assert!(enqueue_next_accept_all_job(&service).await.unwrap());
    let queued = service.next_apply_job().await.unwrap();
    assert_eq!(queued.plan.batch_id, 2);
    service.remove_apply_job(&queued.id).await.unwrap();
    assert!(!enqueue_next_accept_all_job(&service).await.unwrap());
    let state = service.sync_snapshot().await;
    assert!(state.accept_all.is_none());
    assert_eq!(state.apply_queue.len(), 1);
    assert_eq!(state.apply_queue[0].plan, failed);
}

#[tokio::test]
async fn apply_jobs_are_claimed_and_drained_in_persisted_queue_order() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    let first = apply_test_plan_for(&session, 1, "source", "spotify:track:one");
    let second = apply_test_plan_for(&session, 2, "source-two", "spotify:track:two");
    service.enqueue_apply_plan(first, None).await.unwrap();
    service.enqueue_apply_plan(second, None).await.unwrap();

    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 1);
    let work = service.apply_work().await.unwrap();
    assert!(!work.bulk);
    assert_eq!(work.job_id, Some(format!("{}:1", session.cache_id)));
    let claimed = service
        .claim_apply_job(work.job_id.as_deref().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.status, ApplyJobStatus::Running);
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 1);

    service
        .remove_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap();
    assert_eq!(service.next_apply_job().await.unwrap().plan.batch_id, 2);
}

#[tokio::test]
async fn a_running_job_is_restartable_and_failure_at_each_stage_is_retryable() {
    for stage in [
        ApplyJobStage::Upstream,
        ApplyJobStage::Local,
        ApplyJobStage::Mappings,
        ApplyJobStage::Decision,
    ] {
        let directory = tempfile::tempdir().unwrap();
        let service = Service::new(directory.path());
        let session = apply_test_session();
        service.save(session.clone()).await.unwrap();
        let plan = apply_test_plan(&session);
        service
            .enqueue_apply_plan(plan.clone(), None)
            .await
            .unwrap();
        service
            .claim_apply_job(&format!("{}:1", session.cache_id))
            .await
            .unwrap()
            .unwrap();
        service
            .mark_apply_stage(&format!("{}:1", session.cache_id), stage)
            .await
            .unwrap();

        let resumed = Service::new(directory.path());
        let running = resumed.next_apply_job().await.unwrap();
        assert_eq!(running.status, ApplyJobStatus::Running);
        assert_eq!(running.stage, stage);
        let frozen_plan = running.plan.clone();

        resumed
            .fail_apply_job(&running.id, format!("failed at {stage:?}"))
            .await
            .unwrap();
        let queue = resumed.queue_page(0, 10).await.unwrap();
        assert_eq!(queue.items[0].status, Some(QueueStatus::Failed));
        assert_eq!(
            queue.items[0].problem,
            Some(format!("failed at {stage:?}").into())
        );

        resumed.enqueue_apply_plan(plan, None).await.unwrap();
        let retried = resumed
            .sync_snapshot()
            .await
            .apply_queue
            .into_iter()
            .find(|job| job.plan.batch_id == 1)
            .unwrap();
        assert_eq!(retried.status, ApplyJobStatus::Queued);
        assert_eq!(retried.stage, stage);
        assert_eq!(retried.plan, frozen_plan);
    }
}

#[tokio::test]
async fn decision_commit_keeps_the_job_until_the_final_removal() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    service
        .claim_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap()
        .unwrap();

    commit_apply_plan(&service, &plan).await.unwrap();
    assert_eq!(
        default_decision(&service.snapshot().await.unwrap(), "source").status,
        RowStatus::Done
    );
    assert_eq!(service.sync_snapshot().await.apply_queue.len(), 1);

    service
        .remove_apply_job(&format!("{}:1", session.cache_id))
        .await
        .unwrap();
    assert!(service.sync_snapshot().await.apply_queue.is_empty());
}

#[tokio::test]
async fn a_failed_decision_retry_reuses_the_frozen_plan_after_session_commit() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    let job_id = format!("{}:1", session.cache_id);
    service.claim_apply_job(&job_id).await.unwrap().unwrap();
    commit_apply_plan(&service, &plan).await.unwrap();
    service
        .fail_apply_job(&job_id, "remove failed".into())
        .await
        .unwrap();
    let failed = service
        .sync_snapshot()
        .await
        .apply_queue
        .into_iter()
        .find(|job| job.id == job_id)
        .unwrap();
    assert!(retry_plan_matches_request(
        &failed.plan,
        "spotify-user",
        1,
        "Artist",
        "Album",
        &["source".into()],
        false,
        false,
        &PageOptions::default(),
    ));
    service
        .enqueue_apply_plan(failed.plan.clone(), None)
        .await
        .unwrap();
    let retried = service.next_apply_job().await.unwrap();
    assert_eq!(retried.stage, failed.stage);
    let retried = service.claim_apply_job(&retried.id).await.unwrap().unwrap();
    execute_apply_job(&service, &retried, |_stage, _plan| {
        Box::pin(async { Ok(()) })
    })
    .await
    .unwrap();
    assert!(service.sync_snapshot().await.apply_queue.is_empty());
}

#[test]
fn legacy_sync_state_without_apply_fields_loads_an_empty_queue() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("lastfm-sync.json");
    let state = LastFmSyncState {
        version: LASTFM_SYNC_VERSION,
        ..LastFmSyncState::default()
    };
    let mut value = serde_json::to_value(state).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("applyQueue");
    object.remove("acceptAll");
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();

    let loaded = IncrementalStore::new(directory.path()).load().unwrap();
    assert!(loaded.apply_queue.is_empty());
    assert!(loaded.accept_all.is_none());
}

#[tokio::test]
async fn legacy_failed_job_without_known_code_restarts_as_apply_failed() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    let job_id = format!("{}:1", session.cache_id);
    service.claim_apply_job(&job_id).await.unwrap().unwrap();
    service
        .mark_apply_stage(&job_id, ApplyJobStage::Mappings)
        .await
        .unwrap();
    let limited = MessageCode::SpotifyLimited {
        quota_exhausted: true,
        resume_at: Some(9_999),
    };
    service
        .fail_apply_job_with(
            &job_id,
            ApplyFailure {
                code: ApplyFailureCode::SpotifyQuotaExhausted,
                message: Box::new(limited.saying("legacy display message")),
                endpoint_family: Some("/me/library".into()),
                retry_at: Some(9_999),
                ambiguous_outcome: false,
            },
        )
        .await
        .unwrap();

    let path = directory.path().join("lastfm-sync.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let job = value["applyQueue"][0].as_object_mut().unwrap();
    for field in ["errorCode", "errorReason"] {
        assert!(job.remove(field).is_some(), "{field}");
    }
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

    let restarted = Service::new(directory.path());
    let persisted = restarted.sync_snapshot().await.apply_queue.remove(0);
    assert_eq!(persisted.plan, plan);
    assert_eq!(persisted.stage, ApplyJobStage::Mappings);
    assert_eq!(persisted.attempt, 1);
    assert_eq!(
        persisted
            .error
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("legacy display message")
    );
    assert_eq!(persisted.error_code, None);
    assert_eq!(persisted.retry_at, Some(9_999));
    let projected = restarted.queue_page(0, 10).await.unwrap().items.remove(0);
    assert_eq!(projected.problem, Some("legacy display message".into()));
    assert_eq!(projected.retry_at, Some(9_999));

    value["applyQueue"][0]["errorCode"] = Value::String("future-code".into());
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let future = Service::new(directory.path());
    let projected = future.queue_page(0, 10).await.unwrap().items.remove(0);
    assert_eq!(projected.problem, Some("legacy display message".into()));
    assert_eq!(projected.retry_at, Some(9_999));
}

#[tokio::test]
async fn incremental_sync_recovers_missing_identity_without_full_library_sync() {
    let directory = tempfile::tempdir().unwrap();
    let (_, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    let client = Arc::new(fake_client(
        [Response::json(
            200,
            serde_json::json!({
                "id": "display-id", "account_id": "spotify"
            }),
        )],
        "",
    ));
    super::incremental::recover_sync_identity(&state.spotify_membership, || {
        Ok(Arc::clone(&client))
    })
    .await
    .unwrap();
    assert_eq!(
        cached_spotify_account(&state.spotify_membership).as_deref(),
        Some("spotify")
    );
    assert!(!state.spotify_membership.snapshot().complete);
    super::incremental::recover_sync_identity(&state.spotify_membership, || {
        Ok(Arc::clone(&client))
    })
    .await
    .unwrap();
    assert_eq!(client.transport().requests().len(), 1);
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.synced_through = Some(u64::MAX);
            sync.sync_problem = Some("previous failure".into());
            Ok(())
        })
        .await
        .unwrap();
    let use_cases = application::UseCases::new(
        application::Owners {
            service: &service,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || Err("provider should not be needed".into()),
        || Ok(true),
    );
    let view = use_cases.sync(|| {}, || {}).await.unwrap();
    assert!(!view.syncing);
    assert!(view.sync_problem.is_none());
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "different".into(),
        ..SpotifyLibraryState::default()
    });
    assert!(use_cases
        .sync(|| {}, || {})
        .await
        .unwrap_err()
        .message
        .contains("different Spotify account"));
    assert!(!service.state().await.syncing);
    assert_eq!(service.sync_snapshot().await.synced_through, Some(u64::MAX));
}

#[tokio::test]
async fn incremental_progress_projects_checkpoint_counts_separately_from_history() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.synced_through = Some(10);
            sync.active = Some(IncrementalRange {
                from: 10,
                to: 20,
                query_from: 9,
                query_to: 21,
                cache_id: incremental_cache_id("user", 10, 20),
                next_page: 5,
                downloaded_pages: 3,
                total_pages: Some(8),
                ..IncrementalRange::default()
            });
            Ok(())
        })
        .await
        .unwrap();
    let view = service.state().await;
    assert_eq!(view.downloaded_pages, 0);
    assert_eq!(
        view.sync_progress.unwrap(),
        crate::lastfm::status::SyncProgress {
            downloaded_pages: 3,
            total_pages: Some(8)
        }
    );
}

#[tokio::test]
async fn sync_preflight_failure_cannot_overwrite_another_runner() {
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    lastfm.disconnect().await.unwrap();
    let use_cases = application::UseCases::new(
        application::Owners {
            service: &service,
            lastfm: &lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || Err("provider should not be needed".into()),
        || Ok(true),
    );
    let active = service.claim_sync_runner().unwrap();
    set_sync_problem(&service, Some("active retry status".into()))
        .await
        .unwrap();
    let view = use_cases
        .sync(
            || panic!("must not start work"),
            || panic!("must not publish a change"),
        )
        .await
        .unwrap();
    assert!(view.syncing);
    assert_eq!(
        view.sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("active retry status")
    );
    drop(active);
    let mut changes = 0;
    let error = use_cases
        .sync(|| panic!("preflight must fail first"), || changes += 1)
        .await
        .unwrap_err();
    let status = service.sync_status().await;
    assert!(!status.syncing);
    assert_eq!(
        status
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some(error.message.as_str())
    );
    assert_eq!(changes, 2);
    assert!(service.claim_sync_runner().is_some());
}

#[tokio::test]
async fn displaced_decision_cannot_archive_a_reused_page_even_with_identical_labels() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    plan.archive_batch = true;
    plan.batch_source_ids = session.batches[0].source_ids.clone();
    session.batches[0].page = 2;
    session.batches[1].page = 1;
    service.save(session).await.unwrap();
    super::apply::commit_apply_plan(&service, &plan)
        .await
        .unwrap();
    let result = service.snapshot().await.unwrap();
    assert_eq!(result.decisions["source"].status, RowStatus::Done);
    assert!(!result.decisions.contains_key("source-two"));
    assert!(result.page_options.contains_key(&batch_options_key(2)));
    assert!(!result.page_options.contains_key(&batch_options_key(1)));
}

#[tokio::test]
async fn only_displaced_complete_decisions_are_retired_on_reload() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let mut session = apply_test_session();
    let mut plan = apply_test_plan(&session);
    plan.archive_batch = true;
    session.batches[0].page = 3;
    service.save(session.clone()).await.unwrap();
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let mut sync = service.sync_snapshot().await;
    sync.apply_queue[0].status = ApplyJobStatus::Failed;
    sync.apply_queue[0].stage = ApplyJobStage::Decision;
    assert!(!super::store::retire_displaced_decisions(
        &session, &mut sync
    ));
    session.decisions.insert(
        "source".into(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    for case in 0..3 {
        let mut unsafe_sync = sync.clone();
        match case {
            0 => unsafe_sync.apply_queue[0].stage = ApplyJobStage::Mappings,
            1 => unsafe_sync.apply_queue[0].plan.spotify_account_id = "other".into(),
            _ => unsafe_sync.apply_queue[0].bulk_index = Some(2),
        }
        assert!(!super::store::retire_displaced_decisions(
            &session,
            &mut unsafe_sync
        ));
    }
    service.store.save(&session).unwrap();
    service.incremental_store.save(&sync).unwrap();
    let reloaded = Service::new_unhydrated_with_restore_state(directory.path(), Default::default());
    reloaded.hydrate().await.unwrap();
    assert!(reloaded.sync_snapshot().await.apply_queue.is_empty());
    assert!(service
        .incremental_store
        .load()
        .unwrap()
        .apply_queue
        .is_empty());
}

#[tokio::test]
async fn mappings_only_replay_preserves_the_live_import_session() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    let mut mappings = service.export_mappings().await;
    mappings.mappings.default_count_mode = CountMode::Zero;
    service
        .review_transaction_store
        .save(&ReviewTransaction::new(None, mappings.clone()))
        .unwrap();
    drop(service.begin_mappings_restore().await.unwrap());
    assert_eq!(service.snapshot().await.unwrap(), session);
    assert_eq!(service.export_mappings().await, mappings);
}

#[test]
#[ignore = "release benchmark with copied session JSON"]
fn audit_review_queue() {
    let session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let sync = LastFmSyncState::default();
    let batch = &session.batches[session.batches.len() / 2];
    let projection = batch_projection_for_session(&session, batch.page).unwrap();
    let mut hints = QueueRowHints::default();
    for op in ["cold_page", "page", "identity", "cold_all", "all"] {
        let mut times = Vec::new();
        let mut digest = 0;
        for _ in 0..11 {
            if op.starts_with("cold_") {
                hints = QueueRowHints::default();
            }
            let start = std::time::Instant::now();
            if op == "identity" {
                std::hint::black_box(
                    requested_batch(
                        &session,
                        batch.page,
                        &projection.representative_artist,
                        &projection.representative_album,
                    )
                    .unwrap(),
                );
                times.push(start.elapsed());
            } else {
                let mut pages = Vec::new();
                let mut cursor = 0;
                loop {
                    let page = hints
                        .page(Some(&session), &sync.apply_queue, cursor, 1000)
                        .unwrap();
                    let next = page.next_cursor;
                    pages.push(page);
                    if op.ends_with("page") || next.is_none() {
                        break;
                    }
                    cursor = next.unwrap();
                }
                times.push(start.elapsed());
                use std::hash::{Hash, Hasher};
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                serde_json::to_vec(&pages).unwrap().hash(&mut hash);
                digest = hash.finish();
            }
        }
        times.sort();
        eprintln!("QUEUE_{op} {:?} digest={digest}", times[5]);
    }
}

#[test]
fn stale_retry_cannot_recreate_a_finished_job() {
    let session = apply_test_session();
    let plan = apply_test_plan(&session);
    let mut queue = Vec::new();
    let mut cursor = None;
    let mut jobs = ReviewJobs {
        apply_queue: &mut queue,
        accept_all: &mut cursor,
    };
    jobs.enqueue(plan.clone(), None).unwrap();
    let id = jobs.apply_queue[0].id.clone();
    jobs.claim(&id).unwrap();
    jobs.checkpoint(&id, ApplyJobStage::Decision).unwrap();
    jobs.fail(&id, "retry".into(), ApplyFailureCode::ApplyFailed, None, 0);
    let retry = crate::lastfm::review::retry_plan(
        &session,
        jobs.apply_queue,
        &session.cache_id,
        1,
        &session.lastfm_username,
        "spotify-user",
    )
    .unwrap();
    jobs.resume_failed(&retry).unwrap();
    assert_eq!(jobs.claim(&id).unwrap().stage, ApplyJobStage::Decision);
    jobs.remove(&id).unwrap();
    assert!(jobs.resume_failed(&retry).is_err());
    assert!(jobs.apply_queue.is_empty());
}

#[tokio::test]
async fn queue_failure_and_retry_follow_the_rows_when_identical_batches_swap_pages() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    plan.batch_source_ids = session.batches[0].source_ids.clone();
    session.batches[0].page = 2;
    session.batches[1].page = 1;
    service.save(session.clone()).await.unwrap();
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    let visible = service.queue_page(0, 10).await.unwrap();
    assert_eq!(visible.total, 1);
    assert_eq!(visible.items[0].page, 1);
    let id = format!("{}:1", session.cache_id);
    service.claim_apply_job(&id).await.unwrap();
    service
        .mark_apply_stage(&id, ApplyJobStage::Decision)
        .await
        .unwrap();
    service.fail_apply_job(&id, "retry".into()).await.unwrap();
    let queue = service.queue_page(0, 10).await.unwrap();
    let failures = queue
        .items
        .iter()
        .filter(|item| item.status == Some(QueueStatus::Failed))
        .map(|item| item.page)
        .collect::<Vec<_>>();
    assert_eq!(failures, vec![2]);
    assert!(service
        .retry_failed_apply(
            &session.cache_id,
            1,
            &session.lastfm_username,
            "spotify-user"
        )
        .await
        .is_err());
    service
        .retry_failed_apply(
            &session.cache_id,
            2,
            &session.lastfm_username,
            "spotify-user",
        )
        .await
        .unwrap();
    let retried = service.next_apply_job().await.unwrap();
    assert_eq!(retried.stage, ApplyJobStage::Decision);
    assert_eq!(retried.plan, plan);
    assert_eq!(service.apply_event_page(&retried.plan).await, 2);
    let mut other = apply_test_plan_for(&session, 1, "source-two", "spotify:track:two");
    other.batch_source_ids = vec!["source-two".into()];
    service
        .enqueue_apply_plan(other.clone(), None)
        .await
        .unwrap();
    assert!(service
        .enqueue_apply_plan(other.clone(), None)
        .await
        .is_err());
    let sync = service.sync_snapshot().await;
    assert_eq!(sync.apply_queue.len(), 2);
    assert_eq!(sync.apply_queue[0], retried);
    let second = &sync.apply_queue[1];
    assert_ne!(second.id, retried.id);
    assert_eq!(second.plan, other);
    assert_eq!(second.stage, ApplyJobStage::Upstream);
    service.remove_apply_job(&retried.id).await.unwrap();
    assert_eq!(service.next_apply_job().await.as_ref(), Some(second));
}

#[test]
fn legacy_batch_effects_cannot_expand_to_new_members_on_the_same_page() {
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    session.batches.pop();
    session.batches[0].source_ids.push("source-two".into());
    assert!(decision_batch(&session, &plan).is_some());
    for (archive, remainder) in [(true, false), (false, true), (true, true)] {
        plan.archive_batch = archive;
        plan.archive_remainder = remainder;
        assert!(finish_decision(Some(session.clone()), &plan).is_err());
    }
    plan.batch_source_ids = session.batches[0].source_ids.clone();
    assert!(finish_decision(Some(session), &plan).is_ok());
}

#[test]
fn split_jobs_protect_each_member_and_release_the_recycled_page() {
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    plan.batch_source_ids = vec!["source".into(), "source-two".into()];
    session.batches[0].page = 3;
    let mut other = session.batches[0].clone();
    other.page = 1;
    other.source_ids = vec!["replacement".into()];
    session.batches.push(other);
    let mut jobs = Vec::new();
    ReviewJobs {
        apply_queue: &mut jobs,
        accept_all: &mut None,
    }
    .enqueue(plan, None)
    .unwrap();
    for status in [
        ApplyJobStatus::Queued,
        ApplyJobStatus::Running,
        ApplyJobStatus::Failed,
    ] {
        jobs[0].status = status;
        assert!(check_unfrozen_batches(&session, &jobs, &[1]).is_ok());
        for page in [2, 3] {
            assert!(check_unfrozen_batches(&session, &jobs, &[page]).is_err());
        }
    }
}

#[tokio::test]
async fn combine_waits_for_an_inflight_accept_and_rechecks_the_published_job() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    let transition = service.begin_review_transition().await.unwrap();
    let pages = [1, 2];
    let combine = service.combine_batches(&session.lastfm_username, "spotify-user", &pages);
    tokio::pin!(combine);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut combine)
            .await
            .is_err()
    );
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    drop(transition);
    assert!(combine
        .await
        .unwrap_err()
        .message
        .contains("pending or failed"));
    assert_eq!(service.snapshot().await.unwrap().batches, session.batches);
}

#[tokio::test]
async fn partial_legacy_archive_restarts_at_decision_and_leaves_remaining_rows_alone() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = apply_test_session_with_two_batches();
    session.batches.pop();
    session.batches[0].source_ids.push("source-two".into());
    let mut plan = apply_test_plan(&session);
    plan.archive_batch = true;
    plan.archive_remainder = true;
    service.save(session.clone()).await.unwrap();
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let id = format!("{}:1", session.cache_id);
    service.claim_apply_job(&id).await.unwrap();
    service
        .mark_apply_stage(&id, ApplyJobStage::Decision)
        .await
        .unwrap();
    service
        .fail_apply_job(&id, "old decision".into())
        .await
        .unwrap();
    drop(service);

    let service = Service::new(dir.path());
    let page = service.queue_page(0, 10).await.unwrap();
    assert_eq!(page.items[0].status, Some(QueueStatus::Failed));
    assert_eq!(
        page.items[0].problem,
        Some(MessageCode::ImportBatchUnverified.into())
    );
    service
        .retry_failed_apply(
            &session.cache_id,
            1,
            &session.lastfm_username,
            "spotify-user",
        )
        .await
        .unwrap();
    let job = service.claim_apply_job(&id).await.unwrap().unwrap();
    assert_eq!(job.stage, ApplyJobStage::Decision);
    assert!(!job.plan.archive_batch && !job.plan.archive_remainder);
    commit_apply_plan(&service, &job.plan).await.unwrap();
    service.remove_apply_job(&id).await.unwrap();
    let result = service.snapshot().await.unwrap();
    assert_eq!(result.decisions["source"].status, RowStatus::Done);
    assert!(is_actionable(&result, "source-two"));
    assert!(result.archived_source_ids.is_empty());
}

#[test]
fn queue_search_includes_pending_source_variants_and_drops_completed_tracks() {
    let mut session = unselected_cached_release();
    session.rows[0].track = "Björk (Live)".into();
    session.rows[0].variants.push(SourceVariant {
        artist: "Alternate Artist".into(),
        album: "Another Release".into(),
        track: "Spélling!".into(),
        play_count: 1,
        earliest: 1,
        latest: 1,
    });
    let search = |s: &LastFmImportSessionV2| {
        queue_page_view(Some(s), &[], 0, 1000).unwrap().items[0]
            .source_search
            .clone()
    };
    let text = search(&session);
    for key in [
        "bjorklive",
        "alternateartist",
        "anotherrelease",
        "spelling",
        "call",
    ] {
        assert!(text.split_whitespace().any(|field| field == key));
    }
    session.decisions.insert(
        session.rows[0].stable_id.clone(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    let text = search(&session);
    assert!(text.contains("call"));
    assert!(!text.contains("bjorklive") && !text.contains("spelling"));
}

#[test]
fn queue_hints_check_live_membership_and_decisions_before_each_read() {
    let mut session = apply_test_session_with_two_batches();
    let mut hints = QueueRowHints::default();
    let mut compare = |session: &LastFmImportSessionV2| {
        let current = queue_page_view(Some(session), &[], 0, 10).unwrap();
        assert_eq!(hints.page(Some(session), &[], 0, 10).unwrap(), current);
        current
    };
    let initial = compare(&session);
    session.rows.swap(0, 1);
    assert_eq!(compare(&session), initial);
    session.batches.swap(0, 1);
    assert_eq!(compare(&session).items[0], initial.items[1]);
    session.rows[0].play_count = 999;
    assert_eq!(compare(&session).items[0].play_count, 999);
    session.batches[0].source_ids.push("missing".into());
    compare(&session);
    session.rows.clear();
    assert!(compare(&session).items.is_empty());
}

#[test]
fn queue_hints_extend_across_pages_and_follow_changed_visibility() {
    let session = apply_test_session_with_two_batches();
    let mut hints = QueueRowHints::default();
    let first = hints.page(Some(&session), &[], 0, 1).unwrap();
    assert_eq!(first.next_cursor, Some(1));
    let second = hints.page(Some(&session), &[], 1, 1).unwrap();
    assert_eq!(second.items[0].page, 2);
    let mut jobs = Vec::new();
    ReviewJobs {
        apply_queue: &mut jobs,
        accept_all: &mut None,
    }
    .enqueue(apply_test_plan(&session), None)
    .unwrap();
    let visible = hints.page(Some(&session), &jobs, 0, 1).unwrap();
    assert_eq!(visible.items, second.items);
    assert_eq!(visible.total, 1);
    assert_eq!(hints.page(Some(&session), &[], 0, 1).unwrap(), first);
}

#[tokio::test]
#[ignore = "release benchmark with copied session JSON"]
async fn audit_accept_all_completed_tail() {
    let mut session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let tail = 20;
    let first = session.batches.len().checked_sub(tail).unwrap();
    for batch in &session.batches[first..] {
        for id in &batch.source_ids {
            session.decisions.insert(
                id.clone(),
                RowDecision {
                    status: RowStatus::Done,
                },
            );
        }
    }
    let cursor = AcceptAllCursor {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: session.spotify_account_id.clone().unwrap(),
        next_batch_index: first,
    };
    for _ in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path());
        service.install_session_for_test(session.clone()).await;
        service
            .mutate_sync(|state| {
                state.accept_all = Some(cursor.clone());
                Ok(())
            })
            .await
            .unwrap();
        let start = std::time::Instant::now();
        assert!(!enqueue_next_accept_all_job(&service).await.unwrap());
        let elapsed = start.elapsed();
        let state = service.incremental_store.load().unwrap();
        assert!(state.accept_all.is_none() && state.apply_queue.is_empty());
        eprintln!("BULK_TAIL {tail} {elapsed:?}");
    }
}

#[tokio::test]
async fn accept_all_skips_completed_work_and_freezes_the_actual_target_index() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    let mut session = apply_test_session_with_two_batches();
    session.decisions.insert(
        "source".into(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    session.matches.insert(
        "source-two".into(),
        MatchResult {
            source_id: "source-two".into(),
            search_term: "Song two".into(),
            confidence: Some(Confidence::Exact),
            selected_uri: Some("spotify:track:two".into()),
            candidates: Default::default(),
            track_matches: BTreeMap::from([("source-two".into(), "spotify:track:two".into())]),
        },
    );
    let cursor = AcceptAllCursor {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: "spotify-user".into(),
        next_batch_index: 0,
    };
    let target = next_bulk_target(&session, &[], &cursor).unwrap().unwrap();
    assert_eq!(target.index, 1);
    let mut changed = session.clone();
    changed.batches.swap(0, 1);
    assert!(plan_bulk_target(&changed, &[], &cursor, &target).is_err());
    session.archived_source_ids.insert("source-two".into());
    assert!(next_bulk_target(&session, &[], &cursor).unwrap().is_none());
    session.archived_source_ids.clear();
    service.save(session).await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(cursor);
            Ok(())
        })
        .await
        .unwrap();
    assert!(enqueue_next_accept_all_job(&service).await.unwrap());
    let persisted = service.incremental_store.load().unwrap();
    assert_eq!(persisted.accept_all.unwrap().next_batch_index, 2);
    assert_eq!(persisted.apply_queue.len(), 1);
    assert_eq!(persisted.apply_queue[0].bulk_index, Some(1));
    assert_eq!(
        persisted.apply_queue[0].plan.committed_ids,
        vec!["source-two"]
    );
}

#[tokio::test]
#[ignore = "release benchmark with copied session JSON and offline matching"]
async fn audit_accept_all_preview() {
    use std::hash::{Hash, Hasher};
    let session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.install_session_for_test(session).await;
    for _ in 0..3 {
        let mut requests = Vec::new();
        let start = std::time::Instant::now();
        let summary = prepare_accept_all_batches(&service, |page, artist, album| {
            requests.push((page, artist, album));
            std::future::ready(Ok(()))
        })
        .await
        .unwrap();
        let elapsed = start.elapsed();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        requests.hash(&mut hash);
        eprintln!(
            "BULK_VIEW {elapsed:?} requests={} hash={} albums={} tracks={}",
            requests.len(),
            hash.finish(),
            summary.album_entities,
            summary.track_entities
        );
    }
}

#[tokio::test]
#[ignore = "requires RETUNE_APPLY_FIXTURE"]
async fn audit_cluster_restart() {
    let mut session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service.set_importer_window_open(true);
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    session.spotify_account_id = Some("spotify".into());
    session.phase = ImportPhase::Review;
    service.install_session_for_test(session).await;
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.backlog = (0..800)
                .map(|i| event("Artist", "Album", &format!("Song {}", i % 400), i + 1))
                .collect();
            Ok(())
        })
        .await
        .unwrap();
    let start = std::time::Instant::now();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    eprintln!("RESTART seed {:?}", start.elapsed());
    eprintln!(
        "RESTART bytes {}",
        fs::metadata(directory.path().join("lastfm-import-clusters.cache"))
            .unwrap()
            .len()
    );
    drop(service);
    for i in 0..3 {
        let service = Service::new_unhydrated_with_restore_state(
            directory.path(),
            Arc::new(crate::restore_latch::RestoreMutationState::default()),
        );
        service.set_importer_window_open(true);
        let start = std::time::Instant::now();
        service.hydrate().await.unwrap();
        let hydration = start.elapsed();
        let mut reference = service.snapshot().await.unwrap();
        for j in 0..2 {
            service
                .mutate_sync(|sync| {
                    sync.backlog.push(event(
                        "Artist",
                        "Album",
                        &format!("Added {i}-{j}"),
                        900 + i * 2 + j,
                    ));
                    Ok(())
                })
                .await
                .unwrap();
            let start = std::time::Instant::now();
            service
                .sync_backlog_into_review("user", Some("spotify"))
                .await
                .unwrap();
            eprintln!(
                "RESTART {i} {j} hydrate={hydration:?} update={:?} layout={}",
                start.elapsed(),
                directory.path().join("lastfm-import-layout.json").is_file()
            );
        }
        crate::lastfm::reconciliation::ReviewBacklog::aggregate(
            &service.sync_snapshot().await.backlog,
        )
        .replace(&mut reference);
        assert!(
            reference == service.snapshot().await.unwrap(),
            "session differs from full rebuild"
        );
    }
}

#[tokio::test]
#[ignore = "requires RETUNE_APPLY_FIXTURE"]
async fn audit_unchanged_backlog() {
    let mut session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    service.set_importer_window_open(true);
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    session.spotify_account_id = Some("spotify".into());
    session.phase = ImportPhase::Review;
    service.install_session_for_test(session).await;
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.backlog = (0..800)
                .map(|i| event("Artist", "Album", &format!("Song {}", i % 400), i + 1))
                .collect();
            Ok(())
        })
        .await
        .unwrap();
    let start = std::time::Instant::now();
    let mut ticks = 0usize;
    let mut longest = std::time::Duration::ZERO;
    let mut previous = start;
    let rebuild = service.sync_backlog_into_review("user", Some("spotify"));
    tokio::pin!(rebuild);
    loop {
        tokio::select! {
            result = &mut rebuild => { result.unwrap(); break; }
            _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {
                ticks += 1;
                longest = longest.max(previous.elapsed());
                previous = std::time::Instant::now();
            }
        }
    }
    eprintln!(
        "BACKLOG changed {:?} ticks={ticks} longest={:?}",
        start.elapsed(),
        longest.max(previous.elapsed())
    );
    let snapshot_path = directory.path().join("lastfm-import.json");
    eprintln!(
        "BACKLOG session_bytes={}",
        fs::metadata(&snapshot_path).unwrap().len()
    );
    for i in 0..8 {
        let track = if i < 7 { "Song 0" } else { "New title" };
        let commit = std::time::Instant::now();
        service
            .mutate_sync(|sync| {
                sync.backlog.push(event("Artist", "Album", track, 801 + i));
                Ok(())
            })
            .await
            .unwrap();
        let start = std::time::Instant::now();
        service
            .sync_backlog_into_review("user", Some("spotify"))
            .await
            .unwrap();
        eprintln!(
            "BACKLOG {track} review={:?} total={:?}",
            start.elapsed(),
            commit.elapsed()
        );
    }
    let layout = directory.path().join("lastfm-import-layout.json");
    eprintln!(
        "BACKLOG layout_bytes={}",
        fs::metadata(layout).map(|m| m.len()).unwrap_or_default()
    );
    let expected = service.snapshot().await.unwrap();
    let reopened = ImportSessionStore::new(directory.path())
        .load()
        .unwrap()
        .unwrap();
    assert!(
        reopened == expected,
        "structural update differed after reopening"
    );
    drop((expected, reopened));
    service.close_importer_window_and_park().await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.backlog.push(event("Artist", "Album", "Song 0", 900));
            Ok(())
        })
        .await
        .unwrap();
    let parked = std::time::Instant::now();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    eprintln!("BACKLOG parked {:?}", parked.elapsed());
    service.set_importer_window_open(true);
    assert_eq!(
        service
            .read_review(|session| session
                .rows
                .iter()
                .find(|row| row.artist == "Artist"
                    && row.track == "Song 0"
                    && session.incremental_source_keys.contains_key(&row.stable_id))
                .unwrap()
                .play_count)
            .await
            .unwrap()
            .0,
        10
    );
    for _ in 0..5 {
        let start = std::time::Instant::now();
        service
            .sync_backlog_into_review("user", Some("spotify"))
            .await
            .unwrap();
        eprintln!("BACKLOG {:?}", start.elapsed());
        assert_eq!(
            service
                .read_review(|s| s.incremental_source_keys.len())
                .await
                .unwrap()
                .0,
            401
        );
    }
}

#[tokio::test]
#[ignore = "release benchmark with copied session JSON and offline provider"]
async fn audit_cached_review_detail() {
    let mut session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(directory.path(), Library::new(), &[]);
    session.lastfm_username = lastfm_username(&lastfm).await.unwrap();
    session.spotify_account_id = Some("spotify".into());
    let item = queue_page_view(Some(&session), &[], 0, 1000)
        .unwrap()
        .items
        .into_iter()
        .find(|item| {
            !item.collection_shaped
                && item.remaining
                && item.track_entities + item.album_entities > 0
                && batch_match_plan(&session, Some((item.page, &item.artist, &item.album)))
                    .is_empty()
        })
        .unwrap();
    service.install_session_for_test(session).await;
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..SpotifyLibraryState::default()
    });
    let provider_calls = std::sync::atomic::AtomicUsize::new(0);
    let use_cases = application::UseCases::new(
        application::Owners {
            service: &state.lastfm_import,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || {
            provider_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err::<Arc<crate::spotify_session::Provider>, _>(
                "provider should not be resolved".into(),
            )
        },
        || Ok(true),
    );

    for _ in 0..7 {
        let start = std::time::Instant::now();
        let (page, changed, network) = use_cases
            .page(ReviewBatchKey {
                batch_id: item.page,
                artist: item.artist.clone(),
                album: item.album.clone(),
            })
            .await
            .unwrap();
        let elapsed = start.elapsed();
        let page = page.unwrap();
        assert!(!changed && !network);
        assert_eq!(page.batch_id, item.page);
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_vec(&page).unwrap().hash(&mut hasher);
        eprintln!(
            "DETAIL {elapsed:?} hash={} sources={} groups={}",
            hasher.finish(),
            page.rows.len(),
            page.fuzzy_groups.len()
        );
    }
    assert_eq!(provider_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn cached_rerank_rejects_a_replacement_session_reusing_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = collection_session(&[collection_test_row("Song")]);
    let owner = detail_work(&session, &[], 1, "Artist", "")
        .unwrap()
        .collection_owner
        .unwrap();
    assert!(owner.is_current(&session));
    session.cache_id.push_str("-replacement");
    service.install_session_for_test(session.clone()).await;
    assert!(service
        .rerank_cached_detail(
            &owner,
            &CollectionMembership::default(),
            &LastFmMappings::default()
        )
        .await
        .is_err());
    assert_eq!(service.snapshot().await.unwrap(), session);
}

#[tokio::test]
async fn one_page_sync_applies_three_mapped_plays_without_disturbing_unrelated_review() {
    exercise_mapped_window(None).await;
}

#[tokio::test]
async fn mapped_window_recovers_on_either_side_of_a_history_append() {
    use crate::durable_file::FailureStage;
    for stage in [FailureStage::Write, FailureStage::Sync] {
        exercise_mapped_window(Some(stage)).await;
    }
}

async fn exercise_mapped_window(failure: Option<crate::durable_file::FailureStage>) {
    use crate::store::{FsOverlayStore, OverlayStore};
    let directory = tempfile::tempdir().unwrap();
    let (_, executor, service, state) =
        test_app_state_with_lastfm_executor(directory.path(), library_with_count(100));
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        ..SpotifyLibraryState::default()
    });
    service
        .save_mappings_for(
            "user",
            Some("spotify"),
            LastFmMappings {
                track_mappings: BTreeMap::from([(
                    source_id("Artist", "Album", "Song"),
                    "spotify:track:one".into(),
                )]),
                ..LastFmMappings::default()
            },
        )
        .await
        .unwrap();
    let from = crate::unix_now() - 3600;
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.synced_through = Some(from);
            sync.backlog = vec![event("Different", "Release", "Unresolved", from - 10)];
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    let before = service.snapshot().await.unwrap();
    let entries = [900u64, 600, 300].map(|offset| {
        serde_json::json!({
            "artist":{"#text":"Artist"}, "album":{"#text":"Album"}, "name":"Song",
            "date":{"uts":(from+offset).to_string()}
        })
    });
    executor.queue_json(recent_tracks_response(1, 1, serde_json::json!(entries)));
    let store = FsOverlayStore::new(directory.path());
    let pinned = state.library.browse_snapshot(None);
    store.save(pinned.library()).unwrap();
    if let Some(stage) = failure {
        crate::durable_file::fail_next_atomic_write(
            &directory.path().join("library-state-0.json"),
            stage,
        );
    }
    let result = run_incremental_sync(
        &state.library,
        &state.spotify_membership,
        &state.lastfm,
        &service,
        "user",
    )
    .await;
    if failure.is_some() {
        result.unwrap_err();
        let saved = service.incremental_store.load().unwrap();
        assert!(matches!(
            saved.journal.unwrap().library,
            crate::lastfm::LibraryTransition::Incremental { .. }
        ));
        assert_eq!(store.load().unwrap().unwrap(), state.library.snapshot());
        if failure == Some(crate::durable_file::FailureStage::Sync) {
            crate::durable_file::fail_next_atomic_write(
                &directory.path().join("library.json"),
                crate::durable_file::FailureStage::Rename,
            );
            assert!(recover_pending_incremental_journal(
                &state.library,
                &state.lastfm,
                &state.spotify_membership,
                &service
            )
            .await
            .is_err());
            assert!(service.incremental_store.load().unwrap().journal.is_some());
        }
        for _ in 0..2 {
            recover_pending_incremental_journal(
                &state.library,
                &state.lastfm,
                &state.spotify_membership,
                &service,
            )
            .await
            .unwrap();
        }
        assert!(service.incremental_store.load().unwrap().journal.is_none());
    } else {
        result.unwrap();
        let current = state.library.browse_snapshot(Some(pinned.stats));
        assert_eq!(current.metadata, pinned.metadata);
        assert_eq!(
            current.changed,
            Some(vec![crate::library::RowChange::Plays([0].into())])
        );
    }
    assert_eq!(pinned.library().tracks()[0].play_count, 100);
    assert_eq!(store.load().unwrap().unwrap(), state.library.snapshot());
    assert_eq!(executor.requests().len(), 1);
    let snapshot = state.library.read_snapshot();
    assert_eq!(snapshot.tracks()[0].play_count, 103);
    assert_eq!(snapshot.tracks()[0].last_played_at, Some(from + 900));
    assert_eq!(service.snapshot().await.unwrap(), before);
    assert_eq!(
        service.sync_snapshot().await.backlog,
        vec![event("Different", "Release", "Unresolved", from - 10)]
    );
}

#[test]
#[ignore = "requires RETUNE_APPLY_FIXTURE"]
fn audit_cluster_import() {
    use std::time::Instant;
    let session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let start = Instant::now();
    let expected = build_review_batches(&session.rows);
    let plain = start.elapsed();
    let mut graph = crate::lastfm::review::ReviewClusterCache::default();
    let start = Instant::now();
    let actual = graph.build_batches(&session.rows);
    let capture = start.elapsed();
    assert_eq!(actual, expected);
    let mut cache = cluster_store::ClusterStore::seeded(cluster_store::Scope::new(&session), graph);
    let start = Instant::now();
    cache.save(&store);
    let write = start.elapsed();
    drop(cache);
    let mut reopened = cluster_store::ClusterStore::default();
    let start = Instant::now();
    let replay = reopened
        .for_session(&store, cluster_store::Scope::new(&session))
        .build_batches(&session.rows);
    let restore = start.elapsed();
    assert_eq!(replay, expected);
    eprintln!("IMPORT plain={plain:?} capture={capture:?} write={write:?} restore={restore:?}");
}

#[test]
#[ignore = "requires RETUNE_APPLY_FIXTURE"]
fn audit_review_hydration() {
    use std::time::Instant;
    let path = std::path::PathBuf::from(std::env::var("RETUNE_APPLY_FIXTURE").unwrap());
    for _ in 0..5 {
        let start = Instant::now();
        let bytes = crate::durable_file::read_limited(&path, 256 * 1024 * 1024).unwrap();
        let read = start.elapsed();
        let mut session = checkpoint::decode(&bytes).unwrap();
        let decode = start.elapsed() - read;
        let changed = refresh_cached_album_matches(&mut session);
        let refresh = start.elapsed() - read - decode;
        eprintln!(
            "HYDRATE rows={} read={read:?} decode={decode:?} refresh={refresh:?} changed={changed}",
            session.rows.len()
        );
    }
}

#[tokio::test]
#[ignore = "requires RETUNE_APPLY_FIXTURE"]
async fn audit_lazy_review() {
    use std::time::Instant;
    let mut session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let mut hints = QueueRowHints::default();
    for _ in 0..3 {
        let start = Instant::now();
        let mut items = vec![];
        loop {
            let page = hints.page(Some(&session), &[], items.len(), 1000).unwrap();
            items.extend(page.items);
            if page.next_cursor.is_none() {
                break;
            }
        }
        let encoded = serde_json::to_vec(&items).unwrap();
        eprintln!(
            "LAZY queue={} bytes={} time={:?}",
            items.len(),
            encoded.len(),
            start.elapsed()
        );
    }
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    session.lastfm_username = "user".into();
    session.spotify_account_id = Some("spotify".into());
    session.cache_id = snapshot_cache_id("user", session.history_to);
    session.phase = ImportPhase::Review;
    service.install_session_for_test(session).await;
    service
        .mutate_sync(|sync| {
            sync.lastfm_username = Some("user".into());
            sync.spotify_account_id = Some("spotify".into());
            sync.backlog = (0..800)
                .map(|i| event("Artist", "Album", &format!("Song {}", i % 400), i + 1))
                .collect();
            Ok(())
        })
        .await
        .unwrap();
    service
        .sync_backlog_into_review("user", Some("spotify"))
        .await
        .unwrap();
    let expected = service.state().await;
    service.close_importer_window_and_park().await.unwrap();
    drop(service);
    for _ in 0..5 {
        let service = Service::new_unhydrated_with_restore_state(
            dir.path(),
            Arc::new(crate::restore_latch::RestoreMutationState::default()),
        );
        let start = Instant::now();
        service.hydrate().await.unwrap();
        let hydrate = start.elapsed();
        service.park_if_closed().await.unwrap();
        let parked = start.elapsed();
        assert!(expected == service.state().await);
        service.set_importer_window_open(true);
        let open = Instant::now();
        service.read_review(|s| s.rows.len()).await.unwrap();
        let first = open.elapsed();
        assert!(expected == service.state().await);
        eprintln!("LAZY hydrate={hydrate:?} parked={parked:?} first={first:?}");
    }
}

#[test]
fn queue_windows_preserve_order_search_and_isolate_snapshots() {
    let mut session = unselected_cached_release();
    let template = queue_page_view(Some(&session), &[], 0, 1)
        .unwrap()
        .items
        .remove(0);
    let mut views = ReviewSession::default();
    let make = || {
        (1..=120)
            .map(|page| {
                let mut item = template.clone();
                item.page = page;
                item.remaining_play_count = page.into();
                item.artist = format!("Artist {page:03}");
                item.name = format!("Björk {page}");
                item.source_search = "ος".replace('ς', "σ");
                item.latest = (121 - page).into();
                item.source_count = if page == 5 { 20 } else { 1 };
                item
            })
            .collect::<Vec<_>>()
    };
    let open = views.open(&session, make(), QueueSort::Plays, "", false, Some(1));
    let revision = open.revision;
    assert_eq!(open.index.unwrap()[0].0, 120);
    assert_eq!(open.items.len(), 65);
    assert!(open
        .items
        .iter()
        .all(|row| row.source_search.capacity() == 0));
    let rows = || QueueRequest::Rows {
        revision,
        pages: vec![2, 1],
    };
    assert_eq!(views.read(&session, rows()).unwrap().items[0].page, 2);
    assert_eq!(
        views
            .read(
                &session,
                QueueRequest::Filter {
                    selected: None,
                    sort: QueueSort::Plays,
                    archived: false,
                    revision,
                    query: "ΟΣ bjork119".into(),
                    states: None,
                }
            )
            .unwrap()
            .matches
            .unwrap(),
        vec![119]
    );
    assert_eq!(
        views
            .read(
                &session,
                QueueRequest::Sort {
                    revision,
                    sort: QueueSort::Batch
                }
            )
            .unwrap()
            .order
            .unwrap()[0],
        5
    );
    session.spotify_account_id = Some("another".into());
    assert!(views.read(&session, rows()).is_err());
    for (sort, first) in [
        (QueueSort::Artist, 1),
        (QueueSort::LastPlayed, 1),
        (QueueSort::Batch, 5),
    ] {
        assert_eq!(
            views
                .open(&session, make(), sort, "", false, None)
                .index
                .unwrap()[0]
                .0,
            first
        );
    }
    assert!(views.read(&session, rows()).is_err());

    // An accepted batch that still has to be saved leads every order.
    for sort in [
        QueueSort::Plays,
        QueueSort::Artist,
        QueueSort::Batch,
        QueueSort::LastPlayed,
    ] {
        let mut items = make();
        items[59].status = Some(QueueStatus::Failed);
        let index = views
            .open(&session, items, sort, "", false, None)
            .index
            .unwrap();
        assert_eq!(index[0].0, 60);
    }
}

#[test]
fn a_search_finds_batches_by_the_words_shown_for_their_states() {
    let session = unselected_cached_release();
    let page = queue_page_view(Some(&session), &[], 0, 1).unwrap();
    let template = &page.items[0];
    let row = |page, status, archived| super::model::ImportQueueItem {
        page,
        status,
        archived,
        source_search: "falkenau".into(),
        ..template.clone()
    };
    let items = vec![
        row(1, None, false),
        row(2, Some(QueueStatus::Skipped), false),
        row(3, Some(QueueStatus::IgnoredAlbum), true),
        row(4, Some(QueueStatus::Done), true),
    ];
    let mut view = ReviewSession::default();
    let opened = view.open(&session, items, QueueSort::Plays, "", false, None);
    let mut find = |query: &str, states: Value| {
        let request = serde_json::json!({
            "kind": "filter", "revision": opened.revision, "query": query,
            "states": states, "sort": "plays", "archived": false,
        });
        let request = serde_json::from_value(request).unwrap();
        view.read(&session, request).unwrap().matches.unwrap()
    };
    let german = serde_json::json!({
        "done": "Fertig", "skipped": "Übersprungen", "failed": "Fehlgeschlagen",
        "ignored-album": "Album ignoriert", "ignored-artist": "Künstler ignoriert",
        "archived": "Archiviert",
    });
    for (query, pages) in [
        ("falkenau übersp", vec![2]),
        ("ALBUM IGNORIERT", vec![3]),
        ("archiv", vec![3, 4]),
        ("archiv fertig", vec![4]),
        ("skipped", vec![]),
    ] {
        assert_eq!(find(query, german.clone()), pages, "{query}");
    }
    for (query, pages) in [
        ("skip", vec![2]),
        ("ignored-album", vec![3]),
        ("archived", vec![]),
    ] {
        assert_eq!(find(query, Value::Null), pages, "{query}");
    }
}

#[test]
#[ignore = "local Last.fm queue fixture, timings only"]
fn audit_queue_views() {
    use std::time::Instant;
    let s: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let mut hints = QueueRowHints::default();
    let mut views = ReviewSession::default();
    for _ in 0..10 {
        let start = Instant::now();
        let mut cursor = 0;
        let mut bytes = 0;
        loop {
            let page = hints.page(Some(&s), &[], cursor, 1000).unwrap();
            bytes += serde_json::to_vec(&page).unwrap().len();
            if let Some(next) = page.next_cursor {
                cursor = next;
            } else {
                break;
            }
        }
        let old = start.elapsed();
        let start = Instant::now();
        let items = hints.all(&s, &[]).unwrap().items;
        let projected = start.elapsed();
        let window = views.open(&s, items, QueueSort::Plays, "", false, None);
        let size = serde_json::to_vec(&window).unwrap().len();
        let new = start.elapsed();
        let start = Instant::now();
        let revision = window.revision;
        let filtered = views
            .read(
                &s,
                QueueRequest::Filter {
                    selected: None,
                    sort: QueueSort::Plays,
                    archived: false,
                    revision,
                    query: "night".into(),
                    states: None,
                },
            )
            .unwrap();
        let len = serde_json::to_vec(&filtered).unwrap().len();
        let filter = start.elapsed();
        let ids = filtered.matches.unwrap();
        let start = Instant::now();
        let rows = views
            .read(
                &s,
                QueueRequest::Rows {
                    revision,
                    pages: ids.iter().copied().take(64).collect(),
                },
            )
            .unwrap();
        let rowbytes = serde_json::to_vec(&rows).unwrap().len();
        let rows_elapsed = start.elapsed();
        let mut sort = || {
            let start = Instant::now();
            let order = views
                .read(
                    &s,
                    QueueRequest::Sort {
                        revision,
                        sort: QueueSort::Artist,
                    },
                )
                .unwrap();
            std::hint::black_box(serde_json::to_vec(&order).unwrap());
            start.elapsed()
        };
        let first = sort();
        let cached = sort();
        eprintln!("LAZY first={first:?} cached={cached:?} old={old:?} bytes={bytes} project={projected:?} new={new:?} size={size} filter={filter:?} count={} len={len} rows={:?} rowbytes={rowbytes}",ids.len(),rows_elapsed);
    }
}

#[tokio::test]
async fn queue_view_publication_expires_previous_windows() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    service
        .install_session_for_test(unselected_cached_release())
        .await;
    let open = || QueueRequest::Open {
        base: None,
        sort: QueueSort::Plays,
        query: String::new(),
        states: None,
        archived: false,
        selected: None,
    };
    let first = service.queue_view(open(), None).await.unwrap().unwrap();
    let second = service.queue_view(open(), None).await.unwrap().unwrap();
    assert!(second.revision > first.revision);
    let request = |revision| QueueRequest::Rows {
        revision,
        pages: vec![first.items[0].page],
    };
    assert!(service
        .queue_view(request(first.revision), None)
        .await
        .is_err());
    assert_eq!(
        service
            .queue_view(request(second.revision), None)
            .await
            .unwrap()
            .unwrap()
            .items[0]
            .page,
        first.items[0].page
    );
}

fn projection_open() -> QueueRequest {
    QueueRequest::Open {
        base: None,
        sort: QueueSort::Plays,
        query: String::new(),
        states: None,
        archived: false,
        selected: None,
    }
}

#[test]
fn current_payload_has_one_label_and_no_navigation_index() {
    let mut session = apply_test_session();
    let template = session.rows.pop().unwrap();
    let batch = session.batches.pop().unwrap();
    for page in 1..=4000 {
        let mut row = template.clone();
        row.artist = format!("Artist {page:05}");
        row.variants[0].artist = row.artist.clone();
        row.stable_id = source_id(&row.artist, &row.album, &row.track);
        let mut b = batch.clone();
        b.source_ids = vec![row.stable_id.clone()];
        b.page = page;
        session.rows.push(row);
        session.batches.push(b);
    }
    let read = |request| {
        ReviewSession::default()
            .refresh(
                &session,
                &mut QueueRowHints::default(),
                &[],
                &mut QueueChanges::default(),
                None,
                request,
            )
            .unwrap()
    };
    let full = read(projection_open());
    let single = read(QueueRequest::Current {
        sort: QueueSort::Plays,
        query: String::new(),
        states: None,
        archived: false,
        selected: None,
    });
    assert_eq!(full.index.as_ref().unwrap().len(), 4000);
    assert_eq!(full.items.len(), 64);
    assert!(single.index.is_none());
    assert_eq!(single.cursor, full.cursor);
    assert_eq!(single.items, full.items[..1]);
    let bytes = |response: &QueueWindow| serde_json::to_vec(response).unwrap().len();
    eprintln!("queue JSON bytes: {} -> {}", bytes(&full), bytes(&single));
    assert!(bytes(&single) < bytes(&full) / 50);
}

#[test]
fn current_projection_matches_navigation_without_invalidating_the_sidebar() {
    let mut session = apply_test_session_with_two_batches();
    let mut views = ReviewSession::default();
    let mut hints = QueueRowHints::default();
    let mut changes = QueueChanges::default();
    let full = views
        .refresh(
            &session,
            &mut hints,
            &[],
            &mut changes,
            None,
            projection_open(),
        )
        .unwrap();
    let current = |selected, query: &str, archived| QueueRequest::Current {
        sort: QueueSort::Plays,
        query: query.into(),
        states: None,
        archived,
        selected,
    };
    let mut read = |session: &LastFmImportSessionV2, changes: &mut QueueChanges, request| {
        views
            .refresh(session, &mut hints, &[], changes, None, request)
            .unwrap()
    };
    let first = read(&session, &mut changes, current(None, "", false));
    assert_eq!(first.revision, full.revision);
    assert_eq!(first.cursor, full.cursor);
    assert_eq!(first.items.len(), 1);
    assert!(first.index.is_none() && first.patch.is_none() && first.matches.is_none());
    let next = first.cursor.unwrap().next.unwrap();
    let second = read(&session, &mut changes, current(Some(next), "", false));
    assert_eq!(second.items[0].page, next);
    assert_eq!(second.revision, first.revision);
    assert!(
        read(&session, &mut changes, current(None, "not-present", false))
            .items
            .is_empty()
    );
    session
        .archived_source_ids
        .insert(session.rows[1].stable_id.clone());
    changes.changed(2);
    let archived = read(&session, &mut changes, current(None, "", true));
    assert_eq!(archived.items[0].page, 2);
    assert!(archived.revision > first.revision);
}

#[test]
fn refreshed_projection_is_equivalent_to_rebuilding_after_edits() {
    let mut session = apply_test_session_with_two_batches();
    let mut views = ReviewSession::default();
    let mut changes = QueueChanges::default();
    let mut hints = QueueRowHints::default();
    for step in 0..5 {
        match step {
            1 => {
                session.batches[1].presentation_name = Some("new".into());
                changes.changed(2);
            }
            2 => {
                session.rows[1].play_count += 12;
                session.rows[0].latest += 500;
                session.rows[1].artist = "A".into();
                session.rows[0].track = "replacement".into();
                changes.changed(1);
                changes.changed(2);
            }
            3 => {
                session
                    .archived_source_ids
                    .insert(session.rows[1].stable_id.clone());
                changes.changed(2);
            }
            4 => {
                session.batches.swap(0, 1);
                changes = QueueChanges::default();
            }
            _ => {}
        }
        let mut actual = views
            .refresh(
                &session,
                &mut hints,
                &[],
                &mut changes,
                None,
                projection_open(),
            )
            .unwrap();
        let mut rebuilt = ReviewSession::default();
        let expected = rebuilt.open(
            &session,
            QueueRowHints::default().all(&session, &[]).unwrap().items,
            QueueSort::Plays,
            "",
            false,
            None,
        );
        for sort in [
            QueueSort::Artist,
            QueueSort::Batch,
            QueueSort::LastPlayed,
            QueueSort::Plays,
        ] {
            let ordered = |view: &mut ReviewSession, revision| {
                view.read(&session, QueueRequest::Sort { sort, revision })
                    .unwrap()
                    .order
                    .unwrap()
            };
            assert_eq!(
                ordered(&mut views, actual.revision),
                ordered(&mut rebuilt, expected.revision)
            );
        }
        actual.revision = expected.revision;
        assert_eq!(
            serde_json::to_value(actual).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
    }
}

#[test]
#[ignore = "local Last.fm queue fixture, timings only"]
fn audit_incremental_projection() {
    use std::time::Instant;
    let mut s: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let mut hints = QueueRowHints::default();
    let mut changes = QueueChanges::default();
    let mut full = ReviewSession::default();
    let mut incremental = ReviewSession::default();
    let i = s
        .rows
        .iter()
        .position(|row| is_actionable(&s, &row.stable_id))
        .unwrap();
    let b = s
        .batches
        .iter()
        .position(|batch| batch.source_ids.contains(&s.rows[i].stable_id))
        .unwrap();
    let page = s.batches[b].page;
    for n in 0..10 {
        for action in ["idle", "rename", "play", "archive"] {
            match action {
                "rename" => s.batches[b].presentation_name = Some(format!("title {n}")),
                "play" => {
                    s.rows[i].play_count += 1;
                    s.rows[i].latest += 1;
                }
                "archive" if !s.archived_source_ids.remove(&s.rows[i].stable_id) => {
                    s.archived_source_ids.insert(s.rows[i].stable_id.clone());
                }
                _ => {}
            }
            if action != "idle" {
                changes.changed(page);
            }
            let start = Instant::now();
            let rows = hints.all(&s, &[]).unwrap().items;
            let projected = start.elapsed();
            let before = full.open(&s, rows, QueueSort::Plays, "", false, None);
            let bytes = serde_json::to_vec(&before).unwrap();
            let old = start.elapsed();
            let start = Instant::now();
            let after = incremental
                .refresh(&s, &mut hints, &[], &mut changes, None, projection_open())
                .unwrap();
            let window = start.elapsed();
            let new_bytes = serde_json::to_vec(&after).unwrap();
            let new = start.elapsed();
            assert!(bytes == new_bytes);
            eprintln!(
                "PROJECTION {action} rows={} projection={} before={} window={} after={}",
                s.batches.len(),
                projected.as_nanos(),
                old.as_nanos(),
                window.as_nanos(),
                new.as_nanos()
            );
        }
    }
}

#[tokio::test]
async fn queue_projection_follows_published_edits_and_live_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    let session = apply_test_session_with_two_batches();
    service.save(session.clone()).await.unwrap();
    let open = || service.queue_view(projection_open(), None);
    assert_eq!(service.state().await.remaining, 2);
    assert_eq!(open().await.unwrap().unwrap().items.len(), 2);
    service
        .rename_batch(
            "lastfm-user",
            "spotify-user",
            2,
            "Artist",
            "Album",
            "Custom title",
        )
        .await
        .unwrap();
    service
        .review_action(
            "lastfm-user",
            "spotify-user",
            1,
            ReviewAction::ArchiveBatch,
            "Artist",
            "Album",
        )
        .await
        .unwrap();
    assert_eq!(service.state().await.remaining, 1);
    let window = open().await.unwrap().unwrap();
    assert_eq!(window.items.len(), 1);
    assert_eq!(window.items[0].name, "Custom title");
    service
        .review_action(
            "lastfm-user",
            "spotify-user",
            1,
            ReviewAction::UnarchiveBatch,
            "Artist",
            "Album",
        )
        .await
        .unwrap();
    let plan = apply_test_plan(&session);
    service
        .enqueue_apply_plan(plan.clone(), None)
        .await
        .unwrap();
    assert_eq!(service.state().await.remaining, 1);
    let hidden = service
        .queue_view(resume_review(window.revision, ""), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hidden.patch.unwrap().removed, vec![1]);
    assert!(service
        .queue_view(
            QueueRequest::Rows {
                revision: hidden.revision,
                pages: vec![1]
            },
            None
        )
        .await
        .is_err());
    service
        .fail_apply_job_with(
            &format!("{}:1", session.cache_id),
            ApplyFailure {
                code: ApplyFailureCode::ApplyFailed,
                message: Box::new("retry".into()),
                endpoint_family: None,
                retry_at: None,
                ambiguous_outcome: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(service.state().await.remaining, 2);
    let failed = open().await.unwrap().unwrap();
    assert_eq!(
        failed
            .items
            .iter()
            .find(|item| item.page == 1)
            .unwrap()
            .status,
        Some(QueueStatus::Failed)
    );
    service
        .mutate_sync(|sync| {
            sync.apply_queue.clear();
            Ok(())
        })
        .await
        .unwrap();
    assert!(open()
        .await
        .unwrap()
        .unwrap()
        .items
        .iter()
        .all(|item| item.status.is_none()));
    super::apply::commit_apply_plan(&service, &plan)
        .await
        .unwrap();
    assert_eq!(service.state().await.matched_scrobbles, 3);
    let complete = open().await.unwrap().unwrap();
    assert_eq!(complete.items.len(), 1);
    assert_eq!(complete.items[0].page, 2);
}

#[test]
#[ignore = "local Last.fm review progress timing, no data output"]
fn audit_incremental_projection_progress() {
    use std::time::Instant;
    let session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let mut changes = QueueChanges::default();
    let pending = PendingApplies::default();
    for _ in 0..10 {
        let start = Instant::now();
        let matched = session
            .rows
            .iter()
            .filter(|row| default_decision(&session, &row.stable_id).status == RowStatus::Done)
            .map(|row| row.play_count)
            .sum::<u64>();
        std::hint::black_box(session.remaining());
        let remaining = session
            .rows
            .iter()
            .filter(|row| is_actionable(&session, &row.stable_id))
            .count();
        let old = start.elapsed();
        changes.changed(1);
        let start = Instant::now();
        let first = changes.progress(&session, &pending);
        let cold = start.elapsed();
        let start = Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(changes.progress(&session, &pending));
        }
        let warm = start.elapsed();
        assert_eq!(
            first,
            ReviewProgress {
                matched_scrobbles: matched,
                remaining
            }
        );
        eprintln!(
            "PROJECTION progress before={} cold={} warm1000={}",
            old.as_nanos(),
            cold.as_nanos(),
            warm.as_nanos()
        );
    }
}

#[tokio::test]
#[ignore = "local Last.fm service refresh timing"]
async fn audit_incremental_projection_service() {
    let session: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    service.install_session_for_test(session).await;
    for _ in 0..10 {
        let start = std::time::Instant::now();
        let (state, window) =
            tokio::join!(service.state(), service.queue_view(projection_open(), None));
        let bytes = serde_json::to_vec(&(state, window.unwrap().unwrap())).unwrap();
        eprintln!(
            "PROJECTION service bytes={} elapsed={}",
            bytes.len(),
            start.elapsed().as_nanos()
        );
    }
}

fn resume_review(base: u64, query: &str) -> QueueRequest {
    QueueRequest::Open {
        base: Some(base),
        sort: QueueSort::Plays,
        query: query.into(),
        states: None,
        archived: false,
        selected: None,
    }
}

#[test]
fn review_patch_final_ranks_and_snapshot_cutoff() {
    for count in [2, 64, 65] {
        let mut s = apply_test_session_with_two_batches();
        for page in 3..=68 {
            let mut source = s.rows[1].clone();
            source.stable_id = format!("id-{page}");
            source.play_count = page.into();
            let mut batch = s.batches[1].clone();
            batch.page = page;
            batch.source_ids = vec![source.stable_id.clone()];
            s.rows.push(source);
            s.batches.push(batch);
        }
        let mut hints = QueueRowHints::default();
        let mut changes = QueueChanges::default();
        let mut view = ReviewSession::default();
        let first = view
            .refresh(&s, &mut hints, &[], &mut changes, None, projection_open())
            .unwrap();
        let mut index = first.index.unwrap();
        for i in 0..count {
            s.rows[i].play_count = 200 - i as u64;
            changes.changed(s.batches[i].page);
        }
        let changed = view
            .refresh(
                &s,
                &mut hints,
                &[],
                &mut changes,
                None,
                resume_review(first.revision, ""),
            )
            .unwrap();
        let expected = ReviewSession::default()
            .refresh(
                &s,
                &mut QueueRowHints::default(),
                &[],
                &mut QueueChanges::default(),
                None,
                projection_open(),
            )
            .unwrap();
        if count > 64 {
            assert!(changed.patch.is_none());
            assert_eq!(changed.index, expected.index);
            continue;
        }
        assert!(changed.index.is_none());
        let patch = changed.patch.unwrap();
        assert_eq!(patch.entries.len(), count);
        index.retain(|row| !patch.entries.iter().any(|(_, entry, _)| entry.0 == row.0));
        for (rank, entry, _) in patch.entries {
            index.insert(rank, entry);
        }
        assert_eq!(Some(index), expected.index);
    }
}

#[test]
fn review_patches_track_filter_membership_and_stale_clients() {
    let mut s = apply_test_session_with_two_batches();
    let mut hints = QueueRowHints::default();
    let mut changes = QueueChanges::default();
    let mut view = ReviewSession::default();
    let open = |view: &mut ReviewSession,
                s: &LastFmImportSessionV2,
                hints: &mut QueueRowHints,
                changes: &mut QueueChanges,
                revision| {
        view.refresh(
            s,
            hints,
            &[],
            changes,
            None,
            resume_review(revision, "custom"),
        )
        .unwrap()
    };
    let first = open(&mut view, &s, &mut hints, &mut changes, 0);
    assert!(first.index.is_some());
    let idle = open(&mut view, &s, &mut hints, &mut changes, first.revision);
    assert_eq!(idle.revision, first.revision);
    assert!(idle.index.is_none() && idle.patch.unwrap().entries.is_empty());
    s.batches[1].presentation_name = Some("Custom".into());
    s.rows[1].play_count = 9;
    changes.changed(2);
    let changed = open(&mut view, &s, &mut hints, &mut changes, first.revision);
    let patch = changed.patch.unwrap();
    assert_eq!(patch.base, first.revision);
    let (rank, item, matched) = &patch.entries[0];
    assert_eq!((*rank, item.0, *matched), (0, 2, true));
    let missed = open(&mut view, &s, &mut hints, &mut changes, first.revision);
    assert!(missed.index.is_some() && missed.patch.is_none());
    let reset = open(
        &mut view,
        &s,
        &mut hints,
        &mut QueueChanges::default(),
        missed.revision,
    );
    assert!(reset.index.is_some());
}

#[test]
#[ignore = "private queue fixture, aggregate timing only"]
fn audit_review_session() {
    use std::time::Instant;
    let mut s: LastFmImportSessionV2 =
        serde_json::from_slice(&fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap())
            .unwrap();
    let mut hints = QueueRowHints::default();
    let mut changes = QueueChanges::default();
    let mut patches = QueueChanges::default();
    let mut full = ReviewSession::default();
    let mut delta = ReviewSession::default();
    let mut revision = 0;
    let mut index = vec![];
    let i = s
        .rows
        .iter()
        .position(|row| is_actionable(&s, &row.stable_id))
        .unwrap();
    let b = s
        .batches
        .iter()
        .position(|batch| batch.source_ids.contains(&s.rows[i].stable_id))
        .unwrap();
    let page = s.batches[b].page;
    for n in 0..10 {
        for action in ["idle", "rename", "play", "archive"] {
            match action {
                "rename" => s.batches[b].presentation_name = Some(format!("title {n}")),
                "play" => {
                    s.rows[i].play_count += 1;
                    s.rows[i].latest += 1;
                }
                "archive" if !s.archived_source_ids.remove(&s.rows[i].stable_id) => {
                    s.archived_source_ids.insert(s.rows[i].stable_id.clone());
                }
                _ => {}
            }
            if action != "idle" {
                changes.changed(page);
                patches.changed(page);
            }
            let start = Instant::now();
            let before = full
                .refresh(&s, &mut hints, &[], &mut changes, None, projection_open())
                .unwrap();
            let bytes = serde_json::to_vec(&before).unwrap();
            let old = start.elapsed();
            let start = Instant::now();
            let after = delta
                .refresh(
                    &s,
                    &mut hints,
                    &[],
                    &mut patches,
                    None,
                    resume_review(revision, ""),
                )
                .unwrap();
            let new_bytes = serde_json::to_vec(&after).unwrap();
            let new = start.elapsed();
            revision = after.revision;
            if let Some(patch) = after.patch {
                index.retain(|row: &QueueEntry| {
                    !patch.removed.contains(&row.0)
                        && !patch.entries.iter().any(|(_, entry, _)| entry.0 == row.0)
                });
                for (rank, item, _) in patch.entries {
                    index.insert(rank, item);
                }
            } else {
                index = after.index.unwrap();
            }
            assert!(before.index.unwrap() == index);
            eprintln!(
                "SESSION {action} old={} new={} bytes={} delta={}",
                old.as_nanos(),
                new.as_nanos(),
                bytes.len(),
                new_bytes.len()
            );
        }
    }
}

#[test]
fn review_cursor_anchors_filtered_selection_and_wraps_only_active_batches() {
    let session = apply_test_session_with_two_batches();
    let mut view = ReviewSession::default();
    let mut rows = QueueRowHints::default().all(&session, &[]).unwrap().items;
    rows[1].name = "FilterThis".into();
    let opened = view.open(&session, rows.clone(), QueueSort::Plays, "", false, None);
    assert_eq!(
        opened.cursor.unwrap(),
        ReviewCursor {
            selected: Some(1),
            next: Some(2),
            previous: Some(2)
        }
    );
    let focus = |revision, selected, query: &str| QueueRequest::Focus {
        revision,
        selected,
        query: query.into(),
        states: None,
        archived: false,
        sort: QueueSort::Plays,
    };
    let filtered = view
        .read(&session, focus(opened.revision, 1, "filterthis"))
        .unwrap();
    assert_eq!(
        filtered.cursor.unwrap(),
        ReviewCursor {
            selected: Some(2),
            next: Some(2),
            previous: Some(2)
        }
    );
    for query in ["filterthis", "absent", ""] {
        let request = QueueRequest::Filter {
            revision: opened.revision,
            selected: Some(1),
            sort: QueueSort::Plays,
            archived: false,
            query: query.into(),
            states: None,
        };
        let search = view.read(&session, request).unwrap();
        assert_eq!(
            search.cursor,
            view.read(&session, focus(opened.revision, 1, query))
                .unwrap()
                .cursor
        );
    }
    let target = |query: &str| ReviewView {
        revision: opened.revision,
        sort: QueueSort::Plays,
        query: query.into(),
        states: None,
    };
    view.read(&session, focus(opened.revision, 2, "filterthis"))
        .unwrap();
    let hint = |view: &ReviewSession, query: &str| {
        view.advance_hint(&session, 2, "Artist", "Album", target(query))
    };
    assert!(hint(&view, "filterthis").unwrap().next.is_none());
    let second = view.read(&session, focus(opened.revision, 2, "")).unwrap();
    assert_eq!(hint(&view, "").unwrap().next.unwrap().page, 1);
    assert_eq!(second.cursor.unwrap().next, Some(1));
    for row in &mut rows {
        row.archived = true;
        row.remaining = false;
    }
    let archive = view.open(&session, rows, QueueSort::Plays, "", true, Some(2));
    assert_eq!(
        archive.cursor.unwrap(),
        ReviewCursor {
            selected: Some(2),
            previous: Some(1),
            next: None
        }
    );
    assert!(view.read(&session, focus(opened.revision, 2, "")).is_err());
}

#[test]
fn draft_classifies_visible_mappings_and_retained_history_in_page_order() {
    let source = collection_row("Artist", "Song");
    let uri = "spotify:track:one";
    let mut result = collection_result(
        &source,
        vec![collection_candidate(uri, "Song", "Artist", false)],
    );
    result.selected_uri = Some("spotify:album:release".into());
    result
        .track_matches
        .insert(source.stable_id.clone(), uri.into());
    let mapped = ImportPageItem {
        source,
        decision: RowDecision::default(),
        confidence: None,
        suggestion: None,
        ambiguous_choices: vec![],
        match_result: Some(result),
    };
    let mut missing = mapped.clone();
    missing.source.stable_id = "missing".into();
    missing.decision.status = RowStatus::Skipped;
    let mut done = missing.clone();
    done.source.stable_id = "done".into();
    done.decision.status = RowStatus::Done;
    let mut options = PageOptions::default();
    options.selected_track_ids.insert("done".into());
    let mut rows = [missing, mapped, done];
    let draft = ReviewDraft::project(&rows, false);
    assert_eq!(draft.mapped, [1]);
    assert_eq!(draft.missing, [0]);
    assert_eq!(draft.album_row, Some(0));
    assert_eq!(draft.toggle, Some(ReviewAction::SkipAlbum));
    let mut session = apply_test_session();
    session.batches[0].source_ids = rows
        .iter()
        .map(|row| row.source.stable_id.clone())
        .collect();
    session.rows = rows.iter().map(|row| row.source.clone()).collect();
    for row in &rows {
        session
            .decisions
            .insert(row.source.stable_id.clone(), row.decision.clone());
        session.matches.insert(
            row.source.stable_id.clone(),
            row.match_result.clone().unwrap(),
        );
    }
    session
        .page_options
        .insert(batch_options_key(1), options.clone());
    let controls = ReviewControls::project(&session, &session.batches[0], &options, &draft);
    let mapped_id = rows[1].source.stable_id.clone();
    let resolve = |session: &LastFmImportSessionV2, selected: Option<&[String]>| {
        controls
            .clone()
            .options(session, 1, "Artist", "Album", selected)
    };
    let expected = BTreeSet::from(["done".to_owned(), mapped_id.clone()]);
    assert!(resolve(&session, Some(&[mapped_id.clone(), mapped_id.clone()])).is_err());
    let mut other = session.clone();
    other.cache_id.push('x');
    assert!(resolve(&other, None).is_err());
    let view = serde_json::to_value(&controls).unwrap();
    assert!(view.get("selectedTrackIds").is_none());
    assert_eq!(view["scope"].as_str().unwrap().len(), 16);
    assert_eq!(
        resolve(&session, None).unwrap().selected_track_ids,
        expected
    );
    assert_eq!(
        resolve(&session, Some(&[mapped_id]))
            .unwrap()
            .selected_track_ids,
        expected
    );
    assert_eq!(
        resolve(&session, Some(&[])).unwrap().selected_track_ids,
        options.selected_track_ids
    );
    for invalid in ["missing", "done", "other"] {
        assert!(resolve(&session, Some(&[invalid.into()])).is_err());
    }
    session.batches[0].presentation_name = Some("Renamed".into());
    assert!(resolve(&session, None).is_ok());
    session.batches[0].source_ids.pop();
    assert!(resolve(&session, None).is_err());
    rows[1].decision.status = RowStatus::Skipped;
    assert_eq!(
        ReviewDraft::project(&rows, false).toggle,
        Some(ReviewAction::Restore)
    );
    let archived = ReviewDraft::project(&rows, true);
    assert!(archived.mapped.is_empty() && archived.missing.is_empty() && archived.toggle.is_none());
}

#[test]
fn refreshed_draft_is_private_scoped_and_preserves_explicit_empty_picks() {
    let session = apply_test_session();
    let load = || {
        QueueRowHints::default()
            .detail_page(&session, &[], 1, "Artist", "Album")
            .unwrap()
    };
    let mut page = load();
    let saved = page.controls.clone();
    let mut controls = saved.clone();
    controls.rating = Some(4);
    controls.genre = "Holiday".into();
    controls.whole_album = true;
    let edits = |selected_ids| ReviewEdits {
        controls: controls.clone(),
        genre_edited: true,
        selected_ids,
    };
    page.draft.album_row = None;
    page.resume_edits(edits(Some(vec![
        "gone".into(),
        "source".into(),
        "source".into(),
    ])));
    assert_eq!(page.draft.selected, Some(vec![0]));
    assert!(!page.controls.whole_album);
    assert_eq!(page.controls.genre, "Holiday");
    assert_eq!(page.controls.rating, Some(4));
    assert_eq!(load().controls, saved);
    page.draft.mapped = vec![0];
    assert_eq!(page.review_selection().collect::<Vec<_>>(), ["source"]);
    page.resume_edits(edits(Some(vec![])));
    assert_eq!(page.review_selection().count(), 0);
    let mut foreign = edits(None);
    foreign.controls.scope.push('x');
    foreign.controls.genre = "Wrong".into();
    page.resume_edits(foreign);
    assert_eq!(page.controls.genre, "Holiday");
    assert_eq!(page.draft.selected, Some(vec![]));
    page.controls.genre = "Suggested".into();
    page.resume_edits(ReviewEdits {
        genre_edited: false,
        ..edits(None)
    });
    assert_eq!(page.controls.genre, "Suggested");
    assert_eq!(page.review_selection().count(), 1);
}

#[test]
fn review_step_follows_frozen_work_and_excludes_completed_history() {
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    session.batches.truncate(1);
    session.batches[0].source_ids.push("source-two".into());
    assert_eq!(
        PreparedApply::Enqueue(plan.clone()).next_step(&session),
        ReviewStep::Stay
    );
    plan.batch_source_ids = session.batches[0].source_ids.clone();
    plan.archive_batch = true;
    assert_eq!(
        PreparedApply::Enqueue(plan.clone()).next_step(&session),
        ReviewStep::Stay
    );
    plan.archive_remainder = true;
    assert_eq!(
        PreparedApply::Enqueue(plan.clone()).next_step(&session),
        ReviewStep::ArchiveRemainder
    );
    session.decisions.insert(
        "source-two".into(),
        RowDecision {
            status: RowStatus::Done,
        },
    );
    assert_eq!(
        PreparedApply::Enqueue(plan).next_step(&session),
        ReviewStep::Advance
    );
}

#[test]
fn scoped_detail_matches_full_lookup_and_checks_identity() {
    let mut session = apply_test_session_with_two_batches();
    let mut duplicate = session.rows[0].clone();
    duplicate.play_count += 10;
    session.rows.push(duplicate);
    let mut batch = session.batches[0].clone();
    for ids in [vec!["source"], vec!["source-two", "source"]] {
        batch.source_ids = ids.into_iter().map(str::to_owned).collect();
        let (rows, _) = detail_rows(&session, &batch, "Artist", "Album").unwrap();
        assert_eq!(rows, batch_rows(&batch, &source_row_map(&session)));
        assert!(detail_rows(&session, &batch, "Other", "Album").is_none());
        assert!(detail_rows(&session, &batch, "Artist", "Other").is_none());
        batch.source_ids[0] = "missing".into();
        assert!(detail_rows(&session, &batch, "Artist", "Album").is_none());
    }
}

#[test]
fn draft_edit_checks_owner_and_batch_before_binding_or_mutation() {
    let mut session = apply_test_session();
    session.spotify_account_id = None;
    let mut session = Arc::new(session);
    let original = session.clone();
    let edit = || DraftEdit::Options(PageOptions::default());
    assert!(edit()
        .publish(&mut session, "other", "account", 1, "Artist", "Album")
        .is_err());
    assert!(edit()
        .publish(&mut session, "lastfm-user", "account", 1, "Other", "Album")
        .is_err());
    assert!(DraftEdit::Rename(" ")
        .publish(&mut session, "lastfm-user", "account", 1, "Artist", "Album")
        .is_err());
    assert_eq!(session, original);
    assert!(edit()
        .publish(&mut session, "lastfm-user", "account", 1, "Artist", "Album")
        .unwrap());
    assert_eq!(session.spotify_account_id.as_deref(), Some("account"));
    assert!(!edit()
        .publish(&mut session, "lastfm-user", "account", 1, "Artist", "Album")
        .unwrap());
    let saved = session.clone();
    assert!(edit()
        .publish(&mut session, "lastfm-user", "other", 1, "Artist", "Album")
        .is_err());
    assert_eq!(session, saved);
}

#[tokio::test]
async fn queued_draft_preserves_concurrent_reader_and_survives_reload() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    service.install_session_for_test(apply_test_session()).await;
    let before = service.snapshot_for_work().await.unwrap().unwrap();
    let other = service.snapshot_for_work().await.unwrap().unwrap();
    assert!(Arc::ptr_eq(&before.session, &other.session));
    let options = PageOptions {
        rating: Some(3),
        ..PageOptions::default()
    };
    service
        .update_options_queued(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            ReviewControls::project(
                &before,
                &before.batches[0],
                &options,
                &ReviewDraft::default(),
            ),
        )
        .await
        .unwrap();
    assert!(before.page_options.is_empty());
    let after = service.snapshot_for_work().await.unwrap().unwrap();
    assert_eq!(
        after.page_options.get(&batch_options_key(1)),
        Some(&options)
    );
    service.wait_for_queued_writes().await;
    for artist in ["Other", "Artist"] {
        let result = service
            .update_options_queued(
                "lastfm-user",
                "spotify-user",
                1,
                artist,
                "Album",
                ReviewControls::project(
                    &before,
                    &before.batches[0],
                    &options,
                    &ReviewDraft::default(),
                ),
            )
            .await;
        assert_eq!(result.is_ok(), artist == "Artist");
        let current = service.snapshot_for_work().await.unwrap().unwrap();
        assert!(Arc::ptr_eq(&after.session, &current.session));
    }
    assert_eq!(
        service.store.load().unwrap().as_ref(),
        Some(after.session.as_ref())
    );
}

#[tokio::test]
async fn draft_overlay_accumulates_edits_and_expires_on_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    let mut expected = apply_test_session();
    expected.batches[0].collection_shaped = Some(false);
    expected
        .page_options
        .insert("legacy".into(), PageOptions::default());
    service.save(expected.clone()).await.unwrap();
    let original = expected.clone();
    let base = fs::read(service.store.path()).unwrap();
    let path = service.store.layout_path();
    let options = PageOptions {
        rating: Some(4),
        ..Default::default()
    };
    service
        .update_options_queued(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            ReviewControls::project(
                &expected,
                &expected.batches[0],
                &options,
                &ReviewDraft::default(),
            ),
        )
        .await
        .unwrap();
    service.wait_for_queued_writes().await;
    let restart = Service::new(dir.path());
    restart.set_importer_window_open(true);
    restart
        .rename_batch(
            "lastfm-user",
            "spotify-user",
            1,
            "Artist",
            "Album",
            "Edited",
        )
        .await
        .unwrap();
    restart.wait_for_queued_writes().await;
    assert_eq!(base, fs::read(service.store.path()).unwrap());
    let load = || ImportSessionStore::new(dir.path()).load();
    expected.page_options.insert(batch_options_key(1), options);
    expected.batches[0].presentation_name = Some("Edited".into());
    assert_eq!(load().unwrap().unwrap(), expected);
    let stale = fs::read(&path).unwrap();
    for bad in [
        "options",
        "names",
        "missing",
        "invalid name",
        "batch:999",
        "batch:01",
        "old key",
    ] {
        let mut record: serde_json::Value = serde_json::from_slice(&stale).unwrap();
        match bad {
            "options" => record["drafts"]["options"]["batch:1"]["rating"] = serde_json::json!(9),
            "invalid name" => record["drafts"]["names"]["1"] = serde_json::json!("Bad\nName"),
            "batch:999" | "batch:01" | "old key" => {
                record["drafts"]["options"][bad] = record["drafts"]["options"]["batch:1"].clone()
            }
            "names" => record["drafts"]["names"]["999"] = serde_json::json!("Unknown"),
            _ => record["drafts"] = serde_json::Value::Null,
        }
        let written = serde_json::to_vec(&record).unwrap();
        fs::write(&path, &written).unwrap();
        // The import loads without the bad edits, which are kept in a copy.
        let mut problems = Vec::new();
        let loaded = ImportSessionStore::new(dir.path())
            .load_reporting(&mut problems)
            .unwrap()
            .unwrap();
        assert_eq!(loaded, original, "{bad}");
        assert_eq!(problems.len(), 1, "{bad}");
        assert!(!path.exists());
        assert!(
            fs::read_dir(dir.path()).unwrap().any(|file| {
                let file = file.unwrap();
                file.file_name()
                    .to_string_lossy()
                    .starts_with("lastfm-import-layout.json.before-repair-")
                    && fs::read(file.path()).unwrap() == written
            }),
            "{bad}"
        );
    }
    fs::write(&path, &stale).unwrap();
    expected.page_options.clear();
    restart.save(expected.clone()).await.unwrap();
    assert!(!path.exists());
    fs::write(&path, stale).unwrap();
    assert_eq!(load().unwrap().unwrap(), expected);
}

#[test]
fn changing_review_overlay_kind_requires_compaction_in_both_directions() {
    use crate::lastfm::reconciliation::ReviewBacklog;
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut review = apply_test_session();
    for i in 0..200 {
        review
            .count_modes
            .insert(format!("spotify:track:{i}"), CountMode::Sum);
    }
    store.save(&review).unwrap();
    let layout = ReviewBacklog::aggregate(&[event("Other", "Release", "New", 10)])
        .plan(&review)
        .build(None);
    assert!(store.save_layout(&layout).unwrap());
    let mut current = store.load().unwrap().unwrap();
    assert_eq!(current.rows.len(), 2);
    current.batches[0].presentation_name = Some("One".into());
    store.save_drafts_or_checkpoint(&current).unwrap();
    assert!(!store.layout_path().exists());
    assert_eq!(store.load().unwrap().unwrap(), current);
    current.batches[0].presentation_name = Some("Two".into());
    store.save_drafts_or_checkpoint(&current).unwrap();
    assert!(store.layout_path().exists());
    assert_eq!(store.load().unwrap().unwrap(), current);
    assert!(!store.save_layout(&layout).unwrap());
    assert_eq!(store.load().unwrap().unwrap(), current);
}

#[test]
#[ignore = "release audit of picker selection without transport or disk IO"]
fn audit_picker_selection() {
    use std::time::Instant;
    let rows = (0..64)
        .map(|i| collection_test_row(&format!("Title {i}")))
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    assert_eq!(session.batches.len(), 1);
    let target = "spotify:track:choice";
    session
        .matches
        .get_mut(&rows[0].stable_id)
        .unwrap()
        .candidates_mut()
        .push(collection_candidate(target, "Choice", "Artist", false));
    let template = session.batches[0].clone();
    for page in 2..=5000 {
        let row = collection_test_row(&format!("Other {page}"));
        let mut batch = template.clone();
        batch.page = page;
        batch.source_ids = vec![row.stable_id.clone()];
        session.rows.push(row);
        session.batches.push(batch);
    }
    for count in [1, 64] {
        let picks = rows
            .iter()
            .take(count)
            .map(|row| (row.stable_id.clone(), target.to_owned()))
            .collect::<Vec<_>>();
        let mut times = vec![];
        for i in 0..6 {
            let copy = session.clone();
            let start = Instant::now();
            let (next, _) = select_matches_in_session(copy, 1, &picks).unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            for (id, uri) in &picks {
                assert_eq!(matched_track_uri(&next.matches[id], id).as_ref(), Some(uri));
            }
            if i > 0 {
                times.push(elapsed);
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "PICKER_SELECTION batches=5000 count={count} median_ms={:.4} min={:.4} max={:.4}",
            times[2], times[0], times[4]
        );
    }
}

fn hint_item(i: usize) -> ImportPageItem {
    let source = collection_test_row(&i.to_string());
    let mut candidate = collection_candidate(
        &format!("spotify:track:{}", i % 100),
        "Song",
        "Artist",
        false,
    );
    candidate.relation = Some(AlbumRelation::SameSongs);
    ImportPageItem {
        match_result: Some(collection_result(&source, vec![candidate])),
        source,
        decision: RowDecision::default(),
        confidence: None,
        suggestion: None,
        ambiguous_choices: vec![],
    }
}

fn hint_collection() -> crate::lastfm::review::model::CollectionMatchView {
    use crate::lastfm::review::model::{CollectionCoverage, CollectionMatchView};
    let cached_albums = (0..4)
        .map(|a| {
            let mut album = collection_album(&format!("spotify:album:{a}"), "Artist", &[]);
            album.matching.track_uris = (0..25)
                .map(|i| format!("spotify:track:{}", a * 25 + i))
                .collect();
            album
        })
        .collect::<Vec<_>>();
    CollectionMatchView {
        selected_album_uris: cached_albums
            .iter()
            .map(|a| a.matching.uri.clone())
            .collect(),
        cached_albums,
        full_album_uris: Default::default(),
        whole_album_ready: false,
        coverage: CollectionCoverage {
            matched: 0,
            ambiguous: 0,
            unresolved: 0,
            selected_albums: vec![],
            previews: vec![],
        },
    }
}

#[test]
fn picker_hints_require_one_supported_artist_and_no_exact_track() {
    use crate::lastfm::review::project_picker_hints;
    let mut items = [hint_item(0), hint_item(1)];
    project_picker_hints(&mut items, None);
    assert_eq!(items[0].suggestion, None);
    items[1].match_result.as_mut().unwrap().selected_uri = Some("spotify:track:0".into());
    project_picker_hints(&mut items, None);
    assert_eq!(items[0].suggestion, Some(0));
    let mut candidate = items[0].match_result.as_ref().unwrap().candidates[0].clone();
    candidate.in_library = true;
    for (artist, relation, id, want) in [
        ("A.rt-ist", Some(AlbumRelation::SameSongs), 0, Some(1)),
        ("Ártist", Some(AlbumRelation::SameSongs), 0, None),
        ("Artist", None, 0, None),
        ("Artist", Some(AlbumRelation::BestMatch), 1, None),
        ("Artist", Some(AlbumRelation::SameSongs), 1, None),
    ] {
        let mut row = hint_item(0);
        let candidates = row.match_result.as_mut().unwrap().candidates_mut();
        candidates[0].in_library = true;
        candidates[0].artist = artist.into();
        candidates[0].relation = relation;
        candidate.artist = artist.into();
        candidate.relation = if id == 1 {
            Some(AlbumRelation::SameSongs)
        } else {
            relation
        };
        candidate.uri = format!("spotify:track:{id}");
        candidates.push(candidate.clone());
        project_picker_hints(std::slice::from_mut(&mut row), None);
        assert_eq!(row.suggestion, want);
    }
}

#[test]
fn picker_hints_rank_distinct_coverage_and_leave_ties_unrecommended() {
    use crate::lastfm::review::{model::CollectionAlbumCoverage, project_picker_hints};
    let mut view = hint_collection();
    let mut items = [hint_item(25)];
    let mut other = hint_item(0)
        .match_result
        .unwrap()
        .candidates_mut()
        .remove(0);
    let result = items[0].match_result.as_mut().unwrap();
    result.candidates_mut().push(other.clone());
    result.candidates_mut().push(other.clone());
    project_picker_hints(&mut items, Some(&view));
    assert_eq!(items[0].ambiguous_choices.len(), 2);
    assert_eq!(items[0].ambiguous_choices[0].album, 0);
    assert!(items[0].ambiguous_choices.iter().all(|c| !c.recommended));
    other.relation = Some(AlbumRelation::BestMatch);
    items[0].match_result.as_mut().unwrap().candidates_mut()[1] = other;
    view.coverage.selected_albums.push(CollectionAlbumCoverage {
        uri: view.selected_album_uris[1].clone(),
        matched: 14,
        unique_coverage: 9,
    });
    project_picker_hints(&mut items, Some(&view));
    let best = &items[0].ambiguous_choices[0];
    assert_eq!(
        (
            best.album,
            best.track,
            best.projected_matches,
            best.recommended
        ),
        (1, 0, 15, true)
    );
    view.selected_album_uris.truncate(1);
    project_picker_hints(&mut items, Some(&view));
    assert!(items[0].ambiguous_choices.is_empty());
    view.selected_album_uris.push("spotify:album:1".into());
    items[0]
        .match_result
        .as_mut()
        .unwrap()
        .track_matches
        .insert(items[0].source.stable_id.clone(), "spotify:track:0".into());
    project_picker_hints(&mut items, Some(&view));
    assert!(items[0].ambiguous_choices.is_empty());
}

#[test]
#[ignore = "release picker projection timing"]
fn audit_picker_hints() {
    let mut items = (0..1000).map(hint_item).collect::<Vec<_>>();
    let view = hint_collection();
    let before = serde_json::to_vec(&items).unwrap().len();
    let mut times = Vec::new();
    for i in 0..11 {
        let start = std::time::Instant::now();
        crate::lastfm::review::project_picker_hints(&mut items, Some(&view));
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        if i > 0 {
            times.push(elapsed);
        }
        assert!(items
            .iter()
            .all(|item| item.suggestion == Some(0) && item.ambiguous_choices.is_empty()));
    }
    times.sort_by(f64::total_cmp);
    println!(
        "PICKER_HINTS median_ms={} row_bytes={before} after={}",
        (times[4] + times[5]) / 2.,
        serde_json::to_vec(&items).unwrap().len()
    );
}

#[test]
fn picker_search_preserves_selections_and_checks_kind_and_scope() {
    let (session, rows, uri) = selected_release_session();
    let id = &rows[0].stable_id;
    let batch = session.batches[0].page;
    let album = AlbumPickerSearch::new(&session, batch, id, "  ").unwrap();
    assert_eq!(album.term(), album_search_term("Artist", "Release"));
    assert_eq!(album.related_titles(), ["One", "Two", "Three"]);
    let matches = album.finish(vec![]);
    assert_eq!(matches.len(), 3);
    assert!(matches
        .iter()
        .all(|m| m.selected_uri.as_ref() == Some(&uri)));
    let track = TrackPickerSearch::new(&session, batch, id, "  query  ").unwrap();
    assert_eq!(track.term(), "query");
    assert_eq!(track.direct_uri(), None);
    assert_eq!(
        track
            .finish(vec![], &CollectionMembership::default())
            .0
            .selected_uri,
        Some(uri)
    );
    let link = "https://open.spotify.com/track/0123456789012345678901";
    assert_eq!(
        TrackPickerSearch::new(&session, batch, id, link)
            .unwrap()
            .direct_uri(),
        Some("spotify:track:0123456789012345678901")
    );
    assert!(AlbumPickerSearch::new(&session, batch, id, link).is_err());
    assert!(TrackPickerSearch::new(&session, batch + 1, id, "").is_err());
}

#[test]
#[ignore = "release picker plan timing"]
fn audit_picker_search_setup() {
    let (mut session, rows, _) = selected_release_session();
    let id = &rows[0].stable_id;
    let template = session.batches[0].clone();
    for page in 2..=5000 {
        let row = collection_test_row(&format!("Other {page}"));
        let mut batch = template.clone();
        batch.page = page;
        batch.source_ids = vec![row.stable_id.clone()];
        session.rows.push(row);
        session.batches.push(batch);
    }
    for album in [false, true] {
        let mut times = vec![];
        for i in 0..32 {
            let start = std::time::Instant::now();
            if album {
                std::hint::black_box(
                    AlbumPickerSearch::new(&session, template.page, id, "").unwrap(),
                );
            } else {
                std::hint::black_box(
                    TrackPickerSearch::new(&session, template.page, id, "").unwrap(),
                );
            }
            if i > 0 {
                times.push(start.elapsed().as_secs_f64() * 1000.);
            }
        }
        times.sort_by(f64::total_cmp);
        println!("PICKER_PLAN album={album} median_ms={:.5}", times[15]);
    }
}

#[test]
fn picker_projection_falls_back_to_legacy_batch_rows() {
    let (mut session, rows, _) = selected_release_session();
    session.batches[0].representative_artist = None;
    session.batches[0].album_labels.clear();
    let mut duplicate = rows[0].clone();
    duplicate.artist = "Different artist".into();
    session.rows.push(duplicate);
    for ids in [
        vec![rows[0].stable_id.clone()],
        vec![
            rows[1].stable_id.clone(),
            rows[0].stable_id.clone(),
            "missing".into(),
        ],
    ] {
        session.batches[0].source_ids = ids;
        let batch = &session.batches[0];
        let expected = batch_projection(batch, &batch_rows(batch, &source_row_map(&session)));
        let plan = TrackPickerSearch::new(&session, 1, &rows[0].stable_id, "").unwrap();
        assert_eq!(
            plan.term(),
            track_search_term(&rows[0].artist, &rows[0].track)
        );
        assert_eq!(
            plan.finish(vec![], &CollectionMembership::default()).1,
            expected
        );
    }
}

#[test]
#[ignore = "release album classification timing"]
fn audit_discovery_classification() {
    let rows = (0..25)
        .map(|i| collection_test_row(&format!("Song number {i}")))
        .collect::<Vec<_>>();
    let names = rows.iter().map(|row| row.track.clone()).collect::<Vec<_>>();
    let albums = (0..3)
        .map(|i| {
            collection_album_for_rows(
                &format!("spotify:album:{i}"),
                &rows,
                &(0..25).collect::<Vec<_>>(),
            )
            .matching
        })
        .collect::<Vec<_>>();
    let mut baseline = None;
    for double in [true, false] {
        let mut times = vec![];
        for i in 0..12 {
            let mut candidates = albums.clone();
            let start = std::time::Instant::now();
            if double {
                classify_album_candidates_by_name(&names, &mut candidates);
            }
            classify_album_candidates_for_rows(&rows, &mut candidates);
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            assert_eq!(
                &candidates,
                baseline.get_or_insert_with(|| candidates.clone())
            );
            if i > 0 {
                times.push(elapsed);
            }
        }
        times.sort_by(f64::total_cmp);
        println!("DISCOVERY double={double} median_ms={:.5}", times[5]);
    }
}

#[tokio::test]
#[ignore = "release membership lookup timing"]
async fn audit_collection_identity() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_host(
        dir.path(),
        Library::new(),
        SpotifyLibraryState {
            account_id: "spotify".into(),
            complete: true,
            saved_tracks: (0..50000)
                .map(|i| (format!("spotify:track:{i:022}"), None))
                .collect(),
            saved_albums: Default::default(),
        },
        crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
        Service::new(dir.path()),
    );
    let guard = state.spotify_membership.lock().await;
    for old in [true, false] {
        let mut times = vec![];
        for i in 0..22 {
            let start = std::time::Instant::now();
            let id = if old {
                let cached = guard.snapshot();
                cached.is_exact().then_some(cached.account_id)
            } else {
                guard.inspect(known_account_id)
            };
            let elapsed = start.elapsed().as_secs_f64() * 1e6;
            assert_eq!(id.as_deref(), Some("spotify"));
            if i > 0 {
                times.push(elapsed);
            }
        }
        times.sort_by(f64::total_cmp);
        println!("IDENTITY old={old} median_us={:.4}", times[10]);
    }
    drop(guard);
    let mut partial = state.spotify_membership.snapshot();
    partial.complete = false;
    state.spotify_membership.set_for_test(partial);
    for old in [true, false] {
        let mut times = vec![];
        let n = if old { 1 } else { 1000 };
        for _ in 0..22 {
            let start = std::time::Instant::now();
            for _ in 0..n {
                let id = if old {
                    let cached = state.spotify_membership.snapshot();
                    (!cached.account_id.is_empty()).then_some(cached.account_id)
                } else {
                    cached_spotify_account(&state.spotify_membership)
                };
                assert_eq!(id.as_deref(), Some("spotify"));
            }
            times.push(start.elapsed().as_secs_f64() * 1e6 / n as f64);
        }
        times.remove(0);
        times.sort_by(f64::total_cmp);
        println!("SYNC_IDENTITY old={old} median_us={:.4}", times[10]);
    }
}

#[tokio::test]
#[ignore = "release preview mutation timing with test-store durability"]
async fn audit_collection_preview_commit() {
    let mut times = Vec::new();
    let rows = (0..1000)
        .map(|i| collection_test_row(&format!("Track {i}")))
        .collect::<Vec<_>>();
    let session = collection_session(&rows);
    let candidate =
        collection_album_for_rows("spotify:album:preview", &rows, &(0..25).collect::<Vec<_>>());
    for i in 0..12 {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path());
        service.save(session.clone()).await.unwrap();
        let candidate = candidate.clone();
        let start = std::time::Instant::now();
        service
            .cache_collection_album("user", "spotify", 1, "Artist", candidate)
            .await
            .unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        let saved = service.snapshot().await.unwrap();
        assert_eq!(
            saved.collection_album_matches[&1].cached_candidates.len(),
            1
        );
        assert!(saved.collection_album_matches[&1]
            .selected_album_uris
            .is_empty());
        if i > 0 {
            times.push(elapsed);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "PREVIEW_COMMIT median_ms={:.4} min={:.4} max={:.4}",
        times[5], times[0], times[10]
    );
}

#[tokio::test]
async fn collection_reply_rejects_replaced_batch_and_wrong_album_without_caching() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let before = collection_session(&[collection_test_row("One")]);
    let after = collection_session(&[collection_test_row("Two")]);
    let uri = "spotify:album:requested";
    let binding = AccountBinding {
        lastfm_username: "user".into(),
        spotify_account_id: "spotify".into(),
    };
    let make = |album| collection_album(album, "Artist", &[("One", "spotify:track:1")]);
    service.save(after.clone()).await.unwrap();
    for add in [false, true] {
        for (snapshot, returned) in [(&before, uri), (&after, "spotify:album:wrong")] {
            let plan = AlbumRequest::prepare(snapshot, 1, "Artist", uri, add).unwrap();
            assert_eq!(plan.fetch_uri(), Some(uri));
            service
                .finish_album_request(
                    &binding,
                    plan,
                    Some(make(returned)),
                    &CollectionMembership::default(),
                    &LastFmMappings::default(),
                )
                .await
                .unwrap_err();
            let saved = service.snapshot().await.unwrap();
            assert!(saved.collection_album_matches.is_empty());
            assert_eq!(saved.matches, after.matches);
        }
    }
}

#[test]
fn late_collection_preview_keeps_newer_cached_album_and_selection() {
    let session = collection_session(&[collection_test_row("One")]);
    let uri = "spotify:album:one";
    let preview = AlbumRequest::prepare(&session, 1, "Artist", uri, false).unwrap();
    let add = AlbumRequest::prepare(&session, 1, "Artist", uri, true).unwrap();
    let candidate = |track| collection_album(uri, "Artist", &[("One", track)]);
    let membership = CollectionMembership::default();
    let mappings = LastFmMappings::default();
    let (session, _) = add
        .finish(
            session,
            Some(candidate("spotify:track:new")),
            &membership,
            &mappings,
        )
        .unwrap();
    let (session, _) = preview
        .finish(
            session,
            Some(candidate("spotify:track:late")),
            &membership,
            &mappings,
        )
        .unwrap();
    let state = &session.collection_album_matches[&1];
    assert_eq!(state.selected_album_uris, [uri]);
    assert_eq!(state.cached_candidates, [candidate("spotify:track:new")]);
    assert_eq!(
        AlbumRequest::prepare(&session, 1, "Artist", uri, true)
            .unwrap()
            .fetch_uri(),
        None
    );
}

#[tokio::test]
async fn collection_preview_cannot_commit_after_accept_all_freezes_review() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = collection_session(&[collection_test_row("One")]);
    let uri = "spotify:album:one";
    let request = AlbumRequest::prepare(&session, 1, "Artist", uri, false).unwrap();
    service.save(session).await.unwrap();
    let state = test_host(
        dir.path(),
        Library::new(),
        SpotifyLibraryState::default(),
        crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
        Arc::clone(&service),
    );
    let cases = application::UseCases::new(
        application::Owners {
            service: &state.lastfm_import,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || Err("unexpected provider".into()),
        || Ok(true),
    );
    let transition = service.begin_review_transition().await.unwrap();
    let started = std::cell::Cell::new(false);
    let accept = cases.accept_all(|| started.set(true), || {});
    tokio::pin!(accept);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(20), &mut accept)
            .await
            .is_err()
    );
    assert!(!started.get());
    assert!(service.sync_snapshot().await.accept_all.is_none());
    drop(transition);
    accept.await.unwrap();
    assert!(started.get());
    assert!(service.sync_snapshot().await.accept_all.is_some());
    let error = service
        .finish_album_request(
            &AccountBinding {
                lastfm_username: "user".into(),
                spotify_account_id: "spotify".into(),
            },
            request,
            Some(collection_album(
                uri,
                "Artist",
                &[("One", "spotify:track:one")],
            )),
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap_err();
    assert!(error.message.contains("Accept All"));
    assert!(service
        .snapshot()
        .await
        .unwrap()
        .collection_album_matches
        .is_empty());
}

#[tokio::test]
async fn delayed_add_respects_failed_retry_even_when_page_number_changes() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = collection_session(&[collection_test_row("One")]);
    let uri = "spotify:album:one";
    let request = AlbumRequest::prepare(&session, 1, "Artist", uri, true).unwrap();
    let mut plan =
        apply_test_plan_for(&session, 7, &session.rows[0].stable_id, "spotify:track:one");
    plan.spotify_account_id = "spotify".into();
    service.save(session).await.unwrap();
    service.enqueue_apply_plan(plan, None).await.unwrap();
    let id = service.next_apply_job().await.unwrap().id;
    service.claim_apply_job(&id).await.unwrap();
    service.fail_apply_job(&id, "retry".into()).await.unwrap();
    let work = detail_work(
        &service.snapshot().await.unwrap(),
        &service.sync_snapshot().await.apply_queue,
        1,
        "Artist",
        "",
    )
    .unwrap();
    assert!(!work.seed && !work.needs_match && work.collection_owner.is_none());
    let err = service
        .finish_album_request(
            &AccountBinding {
                lastfm_username: "user".into(),
                spotify_account_id: "spotify".into(),
            },
            request,
            Some(collection_album(
                uri,
                "Artist",
                &[("One", "spotify:track:one")],
            )),
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap_err();
    assert!(err.message.contains("pending or failed"));
    assert!(service
        .snapshot()
        .await
        .unwrap()
        .collection_album_matches
        .is_empty());
    assert_eq!(
        service.sync_snapshot().await.apply_queue[0].status,
        ApplyJobStatus::Failed
    );
}

#[test]
#[ignore = "release rerank across four selected albums"]
fn audit_selected_album_rerank() {
    let rows = (0..1_000)
        .map(|index| {
            let title = (index as u64)
                .wrapping_mul(0x9e37_79b9_7f4a_7c15)
                .rotate_left(17);
            collection_test_row(&format!("{title:016x}"))
        })
        .collect::<Vec<_>>();
    let mut session = collection_session(&rows);
    let batch_id = session.batches[0].page;
    let albums = (0..8)
        .map(|album| {
            let start = album * 25;
            collection_album_for_rows(
                &format!("spotify:album:collection-{album}"),
                &rows,
                &(start..start + 25).collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    session.collection_album_matches.insert(
        batch_id,
        CollectionAlbumMatchState {
            cached_candidates: albums,
            selected_album_uris: (0..4)
                .map(|album| format!("spotify:album:collection-{album}"))
                .collect(),
            ..CollectionAlbumMatchState::default()
        },
    );

    let mut times = Vec::new();
    for i in 0..6 {
        let mut work = session.clone();
        let start = std::time::Instant::now();
        rerank_collection_session(
            &mut work,
            batch_id,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        let count = work
            .matches
            .values()
            .filter(|result| !result.track_matches.is_empty())
            .count();
        assert_eq!(count, 100);
        assert!(work.matches.values().all(|r| r.candidates.len() == 10));
        if i > 0 {
            times.push(elapsed);
        }
    }
    times.sort_by(f64::total_cmp);
    println!(
        "RERANK median_ms={:.3} min={:.3} max={:.3}",
        times[2], times[0], times[4]
    );
}

#[test]
fn selected_album_cutoff_does_not_resolve_ties_or_leak_removed_tracks() {
    let row = collection_test_row("One");
    let mut session = collection_session(std::slice::from_ref(&row));
    let cached_candidates = (0..12)
        .map(|index| {
            collection_album(
                &format!("spotify:album:{index}"),
                "Artist",
                &[("One", &format!("spotify:track:{index}"))],
            )
        })
        .collect::<Vec<_>>();
    session.collection_album_matches.insert(
        1,
        CollectionAlbumMatchState {
            selected_album_uris: cached_candidates
                .iter()
                .map(|c| c.matching.uri.clone())
                .collect(),
            cached_candidates,
            ..Default::default()
        },
    );
    let rerank = |session: &mut LastFmImportSessionV2| {
        rerank_collection_session(
            session,
            1,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .unwrap()
    };
    rerank(&mut session);
    let first = session.matches[&row.stable_id].clone();
    assert_eq!(first.candidates.len(), 10);
    assert!(first.track_matches.is_empty());
    let remaining = (0..12)
        .map(|i| format!("spotify:track:{i}"))
        .find(|uri| !first.candidates.iter().any(|c| &c.uri == uri))
        .unwrap();
    rerank(&mut session);
    assert_eq!(session.matches[&row.stable_id], first);
    let selected = &mut session
        .collection_album_matches
        .get_mut(&1)
        .unwrap()
        .selected_album_uris;
    let album = remaining.replace("spotify:track:", "spotify:album:");
    selected.retain(|uri| uri == &album);
    rerank(&mut session);
    let result = &session.matches[&row.stable_id];
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.track_matches[&row.stable_id], remaining);
}

#[test]
#[ignore = "release membership preparation and lookup"]
fn audit_collection_membership_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    library.add_all((0..50000).map(|i| retune_core::model::NewTrack {
        uri: format!("spotify:track:{i:022}"),
        ..Default::default()
    }));
    assert_eq!(library.tracks().len(), 50000);
    let spotify = SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        saved_tracks: (25000..75000)
            .map(|i| (format!("spotify:track:{i:022}"), None))
            .collect(),
        saved_albums: (0..1000)
            .map(|i| {
                let uri = format!("spotify:album:{i}");
                (
                    uri.clone(),
                    SavedAlbumRecord {
                        uri,
                        name: "Release".into(),
                        artists: vec![],
                        release_date: None,
                        album_type: None,
                        added_at: None,
                        track_uris: (0..10)
                            .map(|j| format!("spotify:track:{:022}", 75000 + 10 * i + j))
                            .collect(),
                    }
                    .into(),
                )
            })
            .collect(),
    };
    let state = test_host(
        dir.path(),
        library,
        spotify,
        crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
        Service::new(dir.path()),
    );
    let keys = (0..100)
        .map(|i| format!("spotify:track:{:022}", i * 1000))
        .collect::<Vec<_>>();
    let mut times = vec![];
    for _ in 0..12 {
        let start = std::time::Instant::now();
        let membership = collection_membership_from(&state.library, &state.spotify_membership);
        let hits = keys.iter().filter(|key| membership.contains(key)).count();
        assert!(membership.contains_album("spotify:album:999"));
        drop(membership);
        times.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!(hits, 85);
    }
    let cold = times.remove(0);
    times.sort_by(f64::total_cmp);
    println!(
        "MEMBERSHIP cold_ms={cold:.5} median_ms={:.5} min={:.5} max={:.5}",
        times[5], times[0], times[10]
    );
}

#[test]
fn membership_snapshots_pin_aliases_and_album_indexes_until_replaced() {
    use retune_core::model::{
        MergePlayCount, NewTrack, TrackEdit, TrackMergeOptions, TrackMergeTarget,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut library = Library::new();
    let ids = ["one", "two"].map(|uri| {
        library.add(NewTrack {
            uri: uri.into(),
            name: uri.into(),
            ..Default::default()
        })
    });
    library
        .merge_tracks(
            &ids,
            TrackMergeTarget::Existing(ids[0]),
            TrackMergeOptions {
                edit: TrackEdit::default(),
                rating: None,
                play_count: MergePlayCount::Highest,
                merged_at: 100,
            },
        )
        .unwrap();
    let spotify = SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        saved_tracks: (1..2)
            .map(|i| (format!("spotify:track:{i:022}"), None))
            .collect(),
        saved_albums: (0..1)
            .map(|i| {
                let uri = format!("spotify:album:{i}");
                (
                    uri.clone(),
                    SavedAlbumRecord {
                        uri,
                        name: "Release".into(),
                        artists: vec![],
                        release_date: None,
                        album_type: None,
                        added_at: None,
                        track_uris: (0..10)
                            .map(|j| format!("spotify:track:{:022}", 75000 + 10 * i + j))
                            .collect(),
                    }
                    .into(),
                )
            })
            .collect(),
    };
    let state = test_host(
        dir.path(),
        library,
        spotify,
        crate::lastfm::connection::Service::new_for_test(dir.path(), true, false),
        Service::new(dir.path()),
    );

    let snapshot = || collection_membership_from(&state.library, &state.spotify_membership);
    let old = snapshot();
    let key = format!("spotify:track:{:022}", 75000);
    assert!(old.contains(&key));
    state
        .library
        .owner()
        .mutate(|library| {
            *library = Library::new();
            Ok(())
        })
        .unwrap();
    let mut changed = state.spotify_membership.snapshot();
    changed.complete = false;
    state.spotify_membership.set_for_test(changed.clone());
    assert!(!snapshot().contains(&key));
    changed.complete = true;
    changed.saved_albums.clear();
    state.spotify_membership.set_for_test(changed);
    let new = snapshot();
    for uri in ["one", "two", &key] {
        assert!(old.contains(uri));
        assert!(!new.contains(uri));
    }
}

fn collection_edit_fixture(size: usize) -> LastFmImportSessionV2 {
    let rows = release_test_rows();
    let mut session = collection_session(&rows);
    let page = session.batches[0].page;
    let uri = "spotify:album:one";
    session.collection_album_matches.insert(
        page,
        CollectionAlbumMatchState {
            cached_candidates: vec![collection_album_for_rows(uri, &rows, &[0, 1, 2])],
            selected_album_uris: vec![uri.into()],
            ..Default::default()
        },
    );
    for i in 0..size {
        let mut row = rows[0].clone();
        row.artist = format!("Other artist {i}");
        row.stable_id = source_id(&row.artist, &row.album, &row.track);
        let mut batch = session.batches[0].clone();
        batch.page = 100 + i as u32;
        batch.source_ids = vec![row.stable_id.clone()];
        batch.representative_artist = Some(row.artist.clone());
        session.batches.push(batch);
        let candidates = (0..10)
            .map(|j| {
                collection_candidate(
                    &format!("spotify:track:{i:018}{j:04}"),
                    "One",
                    &row.artist,
                    false,
                )
            })
            .collect();
        session
            .matches
            .insert(row.stable_id.clone(), collection_result(&row, candidates));
        session.rows.push(row);
    }
    session
}

#[test]
#[ignore = "release single album edit"]
fn audit_collection_session_edit() {
    let mut session = std::sync::Arc::new(collection_edit_fixture(5000));
    let page = session.batches[0].page;
    let uri = "spotify:album:one";
    let mut samples = vec![];
    for i in 0..12 {
        let enabled = i % 2 == 0;
        let start = std::time::Instant::now();
        let (patch, _) = CollectionPatch::stage(&session, "user", "spotify", page, None, |s| {
            set_collection_import(s, page, "Artist", uri, enabled)
        })
        .unwrap();
        patch.unwrap().apply(std::sync::Arc::make_mut(&mut session));
        samples.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!(
            session.collection_album_matches[&page].full_album_choices[uri],
            enabled
        );
    }
    samples.remove(0);
    samples.sort_by(f64::total_cmp);
    println!(
        "SESSION_EDIT median_ms={:.6} min={} max={}",
        samples[5], samples[0], samples[10]
    );
}

#[tokio::test]
async fn queued_collection_edits_preserve_readers_and_skip_noops() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let original = collection_edit_fixture(10);
    let page = original.batches[0].page;
    let uri = "spotify:album:one";
    service.save(original.clone()).await.unwrap();
    let reader = service.snapshot_for_work().await.unwrap().unwrap();
    let toggle =
        |account| service.set_collection_album_import("user", account, page, "Artist", uri, true);
    assert!(toggle("other").await.is_err());
    assert_eq!(service.snapshot().await.unwrap(), original);
    toggle("spotify").await.unwrap();
    let after = service.snapshot_for_work().await.unwrap().unwrap();
    let (expected, _) = set_collection_import(original.clone(), page, "Artist", uri, true).unwrap();
    assert_eq!(*reader.session, original);
    assert_eq!(*after.session, expected);
    toggle("spotify").await.unwrap();
    let same = service.snapshot_for_work().await.unwrap().unwrap();
    assert!(Arc::ptr_eq(&after.session, &same.session));
    service.wait_for_queued_writes().await;
    assert_eq!(Service::new(dir.path()).snapshot().await.unwrap(), expected);
}

#[test]
fn collection_patch_matches_whole_session_removal() {
    let mut session = collection_edit_fixture(10);
    let page = session.batches[0].page;
    let uri = "spotify:album:one";
    let membership = CollectionMembership::default();
    let mappings = LastFmMappings::default();
    rerank_collection_session(&mut session, page, &membership, &mappings).unwrap();
    let remove = |s| remove_collection_selection(s, page, "Artist", uri, &membership, &mappings);
    let (expected, _) = remove(session.clone()).unwrap();
    let (patch, _) =
        CollectionPatch::stage(&session, "user", "spotify", page, None, remove).unwrap();
    patch.unwrap().apply(&mut session);
    assert_eq!(session, expected);
}

#[test]
#[ignore = "release single album save"]
fn audit_collection_choice_save() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let mut session = collection_edit_fixture(5000);
    let page = session.batches[0].page;
    store.save(&session).unwrap();
    let mut times = vec![];
    for i in 0..12 {
        session
            .collection_album_matches
            .get_mut(&page)
            .unwrap()
            .full_album_choices
            .insert("spotify:album:one".into(), i % 2 == 0);
        let start = std::time::Instant::now();
        store.save_drafts_or_checkpoint(&session).unwrap();
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    times.remove(0);
    times.sort_by(f64::total_cmp);
    let base = fs::metadata(store.path()).unwrap().len();
    let bytes = fs::metadata(store.layout_path())
        .map(|m| m.len())
        .unwrap_or(base);
    println!(
        "CHOICE_SAVE median_ms={:.4} min={:.3} max={:.3} base={} bytes={}",
        times[5], times[0], times[10], base, bytes
    );
    assert!(ImportSessionStore::new(dir.path()).load().unwrap().unwrap() == session);
}

#[tokio::test]
async fn album_choice_overlay_survives_restart_and_compacts_on_removal() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    service.set_importer_window_open(true);
    let session = collection_edit_fixture(3);
    let page = session.batches[0].page;
    let uri = "spotify:album:one";
    service.save(session).await.unwrap();
    let base = fs::read(service.store.path()).unwrap();
    let path = service.store.layout_path();
    service
        .set_collection_album_import("user", "spotify", page, "Artist", uri, true)
        .await
        .unwrap();
    service.wait_for_queued_writes().await;
    assert_eq!(base, fs::read(service.store.path()).unwrap());
    let restart = Service::new(dir.path());
    restart.set_importer_window_open(true);
    assert!(
        restart.snapshot().await.unwrap().collection_album_matches[&page].full_album_choices[uri]
    );
    restart
        .set_collection_album_import("user", "spotify", page, "Artist", uri, false)
        .await
        .unwrap();
    restart.wait_for_queued_writes().await;
    restart
        .rename_batch("user", "spotify", page, "Artist", "Release", "Edited")
        .await
        .unwrap();
    restart.wait_for_queued_writes().await;
    let persisted = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    assert_eq!(
        persisted.batches[0].presentation_name.as_deref(),
        Some("Edited")
    );
    assert!(!persisted.collection_album_matches[&page].full_album_choices[uri]);
    assert_eq!(base, fs::read(service.store.path()).unwrap());
    let stale = fs::read(&path).unwrap();
    restart
        .remove_collection_album(
            "user",
            "spotify",
            page,
            "Artist",
            uri,
            &CollectionMembership::default(),
            &LastFmMappings::default(),
        )
        .await
        .unwrap();
    restart.wait_for_queued_writes().await;
    assert!(!path.exists());
    fs::write(path, stale).unwrap();
    let persisted = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    assert!(persisted.collection_album_matches[&page]
        .selected_album_uris
        .is_empty());
    assert!(persisted.collection_album_matches[&page]
        .full_album_choices
        .is_empty());
}

#[test]
fn legacy_drafts_inherit_choices_and_invalid_targets_fail_before_changes() {
    use crate::lastfm::layout::ReviewDrafts;
    let mut session = collection_edit_fixture(1);
    let page = session.batches[0].page;
    session
        .collection_album_matches
        .get_mut(&page)
        .unwrap()
        .full_album_choices
        .insert("spotify:album:one".into(), true);
    let original = session.clone();
    let legacy = serde_json::json!({"options":{},"names":{}});
    serde_json::from_value::<ReviewDrafts>(legacy.clone())
        .unwrap()
        .restore(&mut session)
        .unwrap();
    assert_eq!(original, session);
    for (batch, uri) in [(page, "spotify:album:other"), (999, "spotify:album:one")] {
        let mut invalid = legacy.clone();
        invalid["names"][page.to_string()] = serde_json::json!("Do not publish");
        invalid["album_choices"][batch.to_string()][uri] = serde_json::json!(true);
        assert!(serde_json::from_value::<ReviewDrafts>(invalid)
            .unwrap()
            .restore(&mut session)
            .is_err());
        assert_eq!(original, session);
    }
}

#[test]
#[ignore = "release page projection and combine"]
fn audit_portable_page() {
    let mut session = collection_edit_fixture(5000);
    let mut hints = QueueRowHints::default();
    hints.page(Some(&session), &[], 0, 1).unwrap();
    let mut pages = vec![];
    let mut merges = vec![];
    for _ in 0..22 {
        let start = std::time::Instant::now();
        let page = hints
            .detail_page(&session, &[], session.batches[0].page, "Artist", "Release")
            .unwrap();
        pages.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!((page.rows.len(), page.page_count), (3, 5001));
        let batches = session.batches.clone();
        let start = std::time::Instant::now();
        let (target, _, _) = combine_review_batches(&mut session, &[100, 101]).unwrap();
        merges.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!((target, session.batches.len()), (100, 5000));
        session.batches = batches;
        session.page_options.remove(&batch_options_key(target));
        session.collection_album_matches.remove(&target);
    }
    for (name, mut times) in [("page", pages), ("combine", merges)] {
        times.remove(0);
        times.sort_by(f64::total_cmp);
        println!(
            "PORTABLE_PAGE {name} median={:.6} min={} max={}",
            times[10], times[0], times[20]
        );
    }
}

#[test]
fn detail_pages_validate_cached_positions_and_fall_back_after_reordering() {
    let mut session = collection_edit_fixture(3);
    let page = session.batches[0].page;
    let mut hints = QueueRowHints::default();
    hints.page(Some(&session), &[], 0, 1).unwrap();
    let detail = |session: &LastFmImportSessionV2| {
        hints.detail_page(session, &[], page, "Artist", "Release")
    };
    let before = detail(&session).unwrap();
    session.rows.reverse();
    assert_eq!(detail(&session).unwrap(), before);
    session.batches.reverse();
    let moved = detail(&session).unwrap();
    assert_eq!((moved.page_number, moved.page_count), (4, 4));
    assert_eq!(moved.rows, before.rows);
    session.rows.pop();
    assert!(detail(&session).is_none());
}

#[test]
fn combine_rejects_duplicate_source_records_without_editing_batches() {
    let mut session = collection_edit_fixture(3);
    session.rows.push(session.rows[3].clone());
    let original = session.clone();
    assert!(combine_review_batches(&mut session, &[100, 101]).is_err());
    assert_eq!(session, original);
}

#[test]
fn duplicate_batch_pages_cannot_mask_a_missing_combine_target() {
    let mut session = collection_edit_fixture(2);
    session.batches[2].page = 100;
    session
        .page_options
        .insert(batch_options_key(101), Default::default());
    let before = session.clone();
    assert!(combine_review_batches(&mut session, &[100, 101]).is_err());
    assert_eq!(session, before);
}

#[tokio::test]
#[ignore = "release sync control reads"]
async fn audit_sync_control_reads() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    {
        let mut guard = service.sync_state.lock().await;
        let sync = std::sync::Arc::make_mut(&mut *guard);
        sync.lastfm_username = Some("user".into());
        sync.spotify_account_id = Some("spotify".into());
        sync.synced_through = Some(100);
        sync.backlog = (0..25000)
            .map(|i| event("Artist", "Album", &format!("Song {i}"), i))
            .collect();
    }
    let mut times = vec![];
    for _ in 0..12 {
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            let worker = service
                .inspect_sync(|s| next_job(&s.apply_queue).is_some() || s.accept_all.is_some())
                .await;
            let bound = service
                .inspect_sync(|s| s.spotify_account_id.is_some())
                .await;
            let (owner, _) = service
                .inspect_sync(|s| {
                    (
                        s.lastfm_username.as_deref() == Some("user"),
                        s.active.as_ref().map(|r| r.cache_id.clone()),
                    )
                })
                .await;
            let plan = service
                .inspect_sync(|state| {
                    crate::lastfm::sync::SyncPlan::prepare(
                        "user",
                        700,
                        state.synced_through,
                        state.active.is_some(),
                        state.spotify_account_id.as_deref(),
                        Some("spotify"),
                    )
                })
                .await;
            let active = service.inspect_sync(|s| s.active.is_some()).await;
            assert!(
                !worker
                    && bound
                    && owner
                    && !active
                    && matches!(
                        plan,
                        crate::lastfm::sync::SyncPlan::Continue {
                            bind_spotify: false,
                            window: crate::lastfm::sync::Window::Current
                        }
                    )
            );
        }
        // Milliseconds per five-read sequence over 1,000 repetitions.
        times.push(start.elapsed().as_secs_f64());
    }
    times.remove(0);
    times.sort_by(f64::total_cmp);
    println!(
        "SYNC_CONTROL median_ms={:.6} min={} max={}",
        times[5], times[0], times[10]
    );
}

#[test]
#[ignore = "release import status before review decisions"]
fn audit_fresh_status() {
    let row = collection_test_row("Track");
    let mut session = collection_session(&[row]);
    let template = session.rows[0].clone();
    session.rows = (0..25000)
        .map(|i| SourceRow {
            stable_id: i.to_string(),
            ..template.clone()
        })
        .collect();
    session.matches.clear();
    session.batches.clear();
    let mut times = vec![];
    for _ in 0..22 {
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let view = state_view(Some(std::hint::black_box(&session)));
            assert_eq!(std::hint::black_box(view).remaining, 25000);
        }
        times.push(start.elapsed().as_secs_f64() * 1e6 / 100.);
    }
    times.remove(0);
    times.sort_by(f64::total_cmp);
    println!(
        "FRESH_STATUS median_us={:.5} min={} max={}",
        times[10], times[0], times[20]
    );
}

#[tokio::test]
#[ignore = "release timing for an idle apply worker and unchanged sync status"]
async fn audit_worker_controls() {
    let directory = tempfile::tempdir().unwrap();
    let service = Service::new(directory.path());
    set_sync_problem(&service, Some("previous error".into()))
        .await
        .unwrap();
    set_sync_problem(&service, None).await.unwrap();
    let mut idle = vec![];
    let mut clear = vec![];
    for _ in 0..23 {
        let start = std::time::Instant::now();
        use crate::lastfm::worker::{drain_apply, Handoff};
        let run = service.claim_apply_runner().unwrap();
        let handoff = drain_apply(
            service.as_ref(),
            run,
            |_| async { panic!("idle") },
            |_| panic!("idle"),
        )
        .await
        .unwrap();
        assert_eq!(handoff, Handoff::Idle);
        idle.push(start.elapsed().as_nanos());
        let start = std::time::Instant::now();
        set_sync_problem(&service, None).await.unwrap();
        set_sync_problem(&service, None).await.unwrap();
        clear.push(start.elapsed().as_nanos());
    }
    idle.sort_unstable();
    clear.sort_unstable();
    println!("WORKER idle_ns={} clear_pair_ns={}", idle[11], clear[11]);
}

#[tokio::test]
async fn unchanged_sync_problem_keeps_the_durable_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    set_sync_problem(&service, Some("paused".into()))
        .await
        .unwrap();
    let path = dir.path().join("lastfm-sync.json");
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000))
        .unwrap();
    drop(file);
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    set_sync_problem(&service, Some("paused".into()))
        .await
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    assert_eq!(
        service
            .incremental_store
            .load()
            .unwrap()
            .sync_problem
            .as_ref()
            .map(|problem| problem.message.as_str()),
        Some("paused")
    );
    set_sync_problem(&service, None).await.unwrap();
    assert_eq!(service.incremental_store.load().unwrap().sync_problem, None);
}

#[tokio::test]
#[ignore = "release importer progress notification preparation"]
async fn audit_progress_notification() {
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, _state) = test_app_state(dir.path(), Library::new(), &[]);
    let mut session = apply_test_session();
    session.lastfm_username = "user".into();
    session.cache_id = snapshot_cache_id("user", session.history_to);
    service.save(session).await.unwrap();
    let mut times = vec![];
    for _ in 0..31 {
        let start = std::time::Instant::now();
        for _ in 0..100 {
            check_progress_owner(&service, &lastfm).await.unwrap();
        }
        times.push(start.elapsed().as_nanos() / 100);
    }
    times.sort_unstable();
    assert_eq!(
        service.owner_phase().await.unwrap().phase,
        ImportPhase::Review
    );
    println!("NOTIFY median_ns={}", times[15]);
}

#[tokio::test]
async fn progress_only_notification_still_suspends_a_changed_owner() {
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, _state) = test_app_state(dir.path(), Library::new(), &[]);
    service.save(apply_test_session()).await.unwrap();
    check_progress_owner(&service, &lastfm).await.unwrap();
    assert_eq!(
        service.owner_phase().await.unwrap().phase,
        ImportPhase::Suspended
    );
}

#[tokio::test]
#[ignore = "release page handoff without network or disk"]
async fn audit_page_handoff() {
    let tracks: Vec<_> = (0..200)
        .map(|i| scrobble("Album Artist", "Release", "Track", i + 1))
        .collect();
    let mut timings = vec![];
    for _ in 0..51 {
        let pages: Arc<Vec<_>> = Arc::new(
            (1..=4)
                .map(|n| std::sync::Mutex::new(Some(parsed_page(n, 4, tracks.clone()))))
                .collect(),
        );
        let start = std::time::Instant::now();
        let outcome = crate::lastfm::page_window::fetch_window(
            4,
            4,
            move |n| {
                let page = pages[n as usize - 1].lock().unwrap().take().unwrap();
                std::future::ready(Ok(page))
            },
            |n, page| {
                assert_eq!(n, page.page);
                assert_eq!(page.tracks.len(), 200);
                std::hint::black_box(page);
                std::future::ready(Ok(()))
            },
        )
        .await
        .unwrap();
        timings.push(start.elapsed().as_nanos());
        assert_eq!(outcome, vec![4, 3, 2, 1]);
    }
    timings.sort_unstable();
    println!("HANDOFF median_ns={} p95_ns={}", timings[25], timings[48]);
}

#[tokio::test]
async fn incremental_window_errors_leave_history_retry_state_alone() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = apply_test_session();
    session.retryable_error = Some(RetryableError {
        problem: "unrelated history".into(),
        attempt: 3,
        retryable: true,
    });
    service.save(session.clone()).await.unwrap();
    for failure in [
        FetchFailure::Retryable("sync retry".into()),
        FetchFailure::Permanent("sync failed".into()),
    ] {
        let retry = matches!(failure, FetchFailure::Retryable(_));
        #[derive(Clone)]
        struct Failed(FetchFailure);
        impl crate::lastfm::download::PageSource for Failed {
            async fn fetch(
                &self,
                _: &str,
                _: u32,
                _: u64,
                _: u64,
            ) -> crate::lastfm::page_window::SourcePageFetchResult {
                Err(self.0.clone())
            }
            async fn wait(&self, _: &str) -> Result<(), UserMessage> {
                Err("retry interrupted".into())
            }
        }
        let range = IncrementalRange {
            from: 10,
            to: 20,
            cache_id: incremental_cache_id("user", 10, 20),
            next_page: 1,
            total_pages: Some(1),
            ..Default::default()
        };
        service
            .mutate_sync(|state| {
                state.lastfm_username = Some("user".into());
                state.active = Some(range.clone());
                Ok(())
            })
            .await
            .unwrap();
        let error =
            crate::lastfm::download::download(service.as_ref(), &Failed(failure), "user", &range)
                .await
                .unwrap_err();
        assert_eq!(
            error.message,
            if retry {
                "retry interrupted"
            } else {
                "sync failed"
            }
        );
        assert_eq!(service.committed_sync().await.active.as_ref(), Some(&range));
        let current = service.snapshot().await.unwrap();
        assert_eq!(current.phase, session.phase);
        assert_eq!(current.retryable_error, session.retryable_error);
    }
}

#[tokio::test]
#[ignore = "release historical import measurements with fake transport"]
async fn audit_history_download() {
    let response = |n: usize| {
        let tracks=(0..n).map(|i|serde_json::json!({"artist":{"#text":" Artist "},"album":{"#text":" Album "},"name":format!(" Song {i} "),"date":{"uts":(100+i).to_string()}})).collect::<Vec<_>>();
        let mut json = recent_tracks_response(1, 1, serde_json::json!(tracks));
        json["recenttracks"]["@attr"]["total"] = serde_json::json!(n.to_string());
        json
    };
    let full = response(200);
    let mut times = Vec::new();
    for _ in 0..32 {
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let parsed =
                super::source::parse_recent_tracks_page(std::hint::black_box(&full)).unwrap();
            assert_eq!(parsed.tracks.len(), 200);
            std::hint::black_box(parsed);
        }
        times.push(start.elapsed().as_nanos() / 100);
    }
    times.remove(0);
    times.sort_unstable();
    eprintln!("HISTORY_TX parse=200 median_ns={}", times[15]);
    for n in [0, 20] {
        let mut times = vec![];
        for _ in 0..12 {
            let dir = tempfile::tempdir().unwrap();
            let (lastfm, executor, service, _state) =
                test_app_state_with_lastfm_executor(dir.path(), Library::new());
            service.start_or_resume("user", 1000, None).await.unwrap();
            executor.queue_json(response(n));
            let start = std::time::Instant::now();
            run_import(lastfm, service.clone(), "user".into(), || async {}).await;
            times.push(start.elapsed().as_nanos());
            let saved = service.snapshot().await.unwrap();
            assert_eq!(
                saved.phase,
                if n == 0 {
                    ImportPhase::Done
                } else {
                    ImportPhase::Review
                }
            );
            assert_eq!(executor.requests().len(), 1);
            assert_eq!(saved.included_scrobbles, n as u64);
            assert_eq!(saved.downloaded_pages, 1);
            assert_eq!(saved.rows.len(), n);
        }
        times.remove(0);
        times.sort_unstable();
        eprintln!("HISTORY_TX rows={n} median_ns={}", times[5]);
    }
}

#[tokio::test]
async fn one_page_history_uses_probe_once_and_applies_cutoff_before_review() {
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, executor, service, _state) =
        test_app_state_with_lastfm_executor(dir.path(), Library::new());
    service.start_or_resume("user", 1000, None).await.unwrap();
    executor.queue_json(recent_tracks_response(
        1,
        1,
        serde_json::json!([
        {"artist":" Artist ","album":" Album ","name":" Song ","date":{"uts":"999"}},
        {"artist":"Artist","album":"Album","name":"Late","date":{"uts":"1000"}},
        {"@attr":{"nowplaying":"true"}},
        {"name":"Missing date"}
        ]),
    ));
    run_import(lastfm, service.clone(), "user".into(), || async {}).await;
    assert_eq!(executor.requests().len(), 1);
    let saved = service.snapshot().await.unwrap();
    assert_eq!(saved.phase, ImportPhase::Review);
    assert_eq!(
        (
            saved.downloaded_pages,
            saved.included_scrobbles,
            saved.skipped_now_playing,
            saved.skipped_undated
        ),
        (1, 1, 1, 1)
    );
    assert_eq!(saved.rows.len(), 1);
    assert_eq!(saved.rows[0].track, "Song");
}

#[tokio::test]
#[ignore = "release benchmark from validated page cache to published review"]
async fn audit_history_publication() {
    for (plays, titles, tie) in [(40_000u32, 400, 1), (40_000, 400, 8), (4_000, 4_000, 1)] {
        let total = plays / 200;
        let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 100_000);
        session
            .record_history_metadata(total, plays.into())
            .unwrap();
        session.phase = ImportPhase::Aggregating;
        session.downloaded_pages = total;
        session.included_scrobbles = plays.into();
        session.next_page = 0;
        let mut manifest = RawCacheManifest {
            version: SESSION_VERSION,
            cache_id: session.cache_id.clone(),
            lastfm_username: "user".into(),
            history_to: session.history_to,
            total_pages: total,
            pages: BTreeMap::new(),
        };
        let mut files = vec![];
        for page in 1..=total {
            let tracks = (0..200)
                .map(|i| {
                    let n = plays - (page - 1) * 200 - i - 1;
                    let title = n % titles;
                    scrobble(
                        &format!("Artist {}", title / 20),
                        &format!("Album {}", title / 10),
                        &format!("Title {title}"),
                        u64::from(1 + n / tie),
                    )
                })
                .collect();
            let bytes = serde_json::to_vec(&CachedRawPage {
                lastfm_username: "user".into(),
                history_to: session.history_to,
                total_pages: total,
                parsed: parsed_page(page, total, tracks),
            })
            .unwrap();
            manifest.pages.insert(page, bytes.len() as u64);
            files.push((page, bytes));
        }
        let mut times = vec![];
        for _ in 0..8 {
            let dir = tempfile::tempdir().unwrap();
            let (lastfm, service, _state) = test_app_state(dir.path(), Library::new(), &[]);
            let cache = service.store.cache_path(&session.cache_id).unwrap();
            fs::create_dir_all(&cache).unwrap();
            for (page, bytes) in &files {
                fs::write(
                    service.store.page_path(&session.cache_id, *page).unwrap(),
                    bytes,
                )
                .unwrap();
            }
            fs::write(
                service.store.manifest_path(&session.cache_id).unwrap(),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            service.save(session.clone()).await.unwrap();
            let start = std::time::Instant::now();
            service.aggregate_cached(Some(&lastfm)).await.unwrap();
            times.push(start.elapsed().as_nanos());
            let saved = service.snapshot().await.unwrap();
            assert_eq!(saved.phase, ImportPhase::Review);
            assert_eq!(saved.rows.len(), titles as usize);
            assert_eq!(
                saved.rows.iter().map(|r| r.play_count).sum::<u64>(),
                u64::from(plays)
            );
            assert!(!cache.exists());
        }
        times.remove(0);
        times.sort_unstable();
        eprintln!(
            "PUBLISH_TX plays={plays} titles={titles} tie={tie} median_ns={}",
            times[3]
        );
    }
}

#[tokio::test]
async fn a_bad_final_history_page_cannot_publish_partial_counts_or_remove_a_new_review() {
    for replacement in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (lastfm, service, _state) = test_app_state(dir.path(), Library::new(), &[]);
        service.start_or_resume("user", 100, None).await.unwrap();
        service.set_metadata(2, 2).await.unwrap();
        for page in [2, 1] {
            service
                .checkpoint_page(
                    page,
                    parsed_page(page, 2, vec![scrobble("Artist", "Album", "Track", 10)]),
                )
                .await
                .unwrap();
        }
        let snapshot = service.snapshot_for_work().await.unwrap().unwrap();
        let path = service.store.page_path(&snapshot.cache_id, 2).unwrap();
        fs::write(path, b"broken").unwrap();
        if replacement {
            let mut newer = service.snapshot().await.unwrap();
            newer.phase = ImportPhase::Done;
            service.save(newer).await.unwrap();
        }
        let result = crate::lastfm::publication::publish_history(
            service.as_ref(),
            lastfm.as_ref(),
            snapshot,
        )
        .await;
        assert!(result.unwrap_err().message.contains("corrupt"));
        let saved = service.snapshot().await;
        assert_eq!(
            saved.as_ref().map(|s| s.phase),
            Some(if replacement {
                ImportPhase::Done
            } else {
                ImportPhase::Downloading
            })
        );
        assert_eq!(Service::new(dir.path()).snapshot().await, saved);
    }
}

#[tokio::test]
async fn history_owner_rejection_suspends_only_the_original_aggregation() {
    for switched in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (lastfm, service, _state) = test_app_state(dir.path(), Library::new(), &[]);
        service
            .start_or_resume("previous", 100, None)
            .await
            .unwrap();
        service.set_metadata(1, 0).await.unwrap();
        service
            .checkpoint_page(1, parsed_page(1, 1, vec![]))
            .await
            .unwrap();
        let snapshot = service.snapshot_for_work().await.unwrap().unwrap();
        let path = service.store.cache_path(&snapshot.cache_id).unwrap();
        if switched {
            let replacement = LastFmImportSessionV2::new("user".into(), "spotify".into(), 200);
            service.save(replacement).await.unwrap();
        }
        crate::lastfm::publication::publish_history(service.as_ref(), lastfm.as_ref(), snapshot)
            .await
            .unwrap();
        let saved = service.snapshot().await.unwrap();
        assert_eq!(
            saved.phase,
            if switched {
                ImportPhase::Downloading
            } else {
                ImportPhase::Suspended
            }
        );
        assert!(path.exists());
        assert!(saved.rows.is_empty());
    }
}

#[tokio::test]
#[ignore = "release review match publication with 50k cached candidates"]
async fn audit_review_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = collection_edit_fixture(5000);
    let batch = session.batches.last().unwrap();
    let page = batch.page;
    let mut result = session.matches[&batch.source_ids[0]].clone();
    service.save(session).await.unwrap();
    let base_bytes = fs::metadata(service.store.path()).unwrap().len();
    for case in ["repeat", "invalid", "changed"] {
        let mut samples = Vec::new();
        for n in 0..12 {
            if case == "changed" {
                result.search_term = format!("new query {n}");
            }
            let mut input = vec![result.clone()];
            if case == "invalid" {
                input[0].source_id = "foreign".into();
            }
            let start = std::time::Instant::now();
            let saved = service
                .set_matches("user", "spotify", page, input, None)
                .await;
            let elapsed = start.elapsed().as_nanos();
            assert_eq!(saved.is_err(), case == "invalid");
            if n > 0 {
                samples.push(elapsed);
            }
        }
        samples.sort_unstable();
        eprintln!("MUTATION_TX case={case} median_ns={}", samples[5]);
    }
    let overlay_bytes = fs::metadata(service.store.layout_path()).unwrap().len();
    eprintln!("MATCH_BYTES base={base_bytes} overlay={overlay_bytes}");
    assert_eq!(
        ImportSessionStore::new(dir.path())
            .load()
            .unwrap()
            .unwrap()
            .matches[&result.source_id],
        result
    );
    assert_eq!(
        service.snapshot().await.unwrap().matches[&result.source_id],
        result
    );
}

#[tokio::test]
async fn match_publication_validates_before_dedup_and_binds_even_without_changes() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = collection_edit_fixture(0);
    let batch = &session.batches[0];
    let page = batch.page;
    let original = session.matches[&batch.source_ids[0]].clone();
    session.spotify_account_id = None;
    service.save(session).await.unwrap();
    let publish =
        |results| service.set_matches("user", "spotify", page, results, Some(CountMode::Overwrite));
    let mut forbidden = original.clone();
    forbidden.selected_uri = Some("spotify:album:other".into());
    assert!(publish(vec![forbidden, original.clone()]).await.is_err());
    assert_eq!(service.snapshot().await.unwrap().spotify_account_id, None);
    publish(vec![original.clone()]).await.unwrap();
    let reader = service.snapshot_for_work().await.unwrap().unwrap();
    assert_eq!(reader.spotify_account_id.as_deref(), Some("spotify"));
    assert_eq!(reader.default_count_mode, CountMode::Overwrite);
    let mut changed = original.clone();
    changed.search_term.push_str(" remastered");
    publish(vec![changed.clone(), original.clone()])
        .await
        .unwrap();
    let same = service.snapshot_for_work().await.unwrap().unwrap();
    assert!(Arc::ptr_eq(&reader.session, &same.session));
    publish(vec![original.clone(), changed.clone()])
        .await
        .unwrap();
    assert_eq!(reader.matches[&original.source_id], original);
    let saved = Service::new(dir.path()).snapshot().await.unwrap();
    assert_eq!(saved.matches[&original.source_id], changed);
    assert_eq!(saved.default_count_mode, CountMode::Overwrite);
}

#[tokio::test]
async fn abandoned_match_save_publishes_before_next_writer() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = collection_edit_fixture(0);
    session.search_terms = false;
    let page = session.batches[0].page;
    let mut changed = session.matches.values().next().unwrap().clone();
    changed.search_term.push_str(" remastered");
    service.save(session).await.unwrap();
    let hook = crate::store::SaveHook::new(false);
    service.store.arm_save(Arc::clone(&hook));
    let writer = {
        let service = Arc::clone(&service);
        let result = changed.clone();
        tokio::spawn(async move {
            service
                .set_matches("user", "spotify", page, vec![result], None)
                .await
        })
    };
    while !hook.is_reached() {
        assert!(!writer.is_finished());
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    writer.abort();
    let cancelled = writer.await;
    hook.release();
    assert!(cancelled.unwrap_err().is_cancelled());
    service
        .set_search_terms("user", "spotify", true)
        .await
        .unwrap();
    let saved = Service::new(dir.path()).snapshot().await.unwrap();
    assert_eq!(saved.matches[&changed.source_id], changed);
    assert!(saved.search_terms);
}

#[tokio::test]
async fn match_overlay_accumulates_across_restarts_and_compacts_with_drafts() {
    let dir = tempfile::tempdir().unwrap();
    let mut expected = collection_edit_fixture(8);
    let store = ImportSessionStore::new(dir.path());
    store.save(&expected).unwrap();
    let base = fs::read(store.path()).unwrap();
    for (i, label) in [(1, "first"), (2, "second"), (1, "updated")] {
        let service = Service::new(dir.path());
        let batch = &expected.batches[i];
        let result = expected.matches.get_mut(&batch.source_ids[0]).unwrap();
        result.search_term = label.into();
        service
            .set_match("user", "spotify", batch.page, result.clone())
            .await
            .unwrap();
        assert_eq!(fs::read(store.path()).unwrap(), base);
        assert!(store.layout_path().is_file());
        assert_eq!(store.load().unwrap().unwrap(), expected);
    }
    let stale = fs::read(store.layout_path()).unwrap();
    expected.batches[0].presentation_name = Some("new draft".into());
    store.save_drafts_or_checkpoint(&expected).unwrap();
    assert!(!store.layout_path().exists());
    fs::write(store.layout_path(), stale).unwrap();
    assert_eq!(store.load().unwrap().unwrap(), expected);
    expected.batches[0].presentation_name = Some("second draft".into());
    store.save_drafts_or_checkpoint(&expected).unwrap();
    assert!(store.layout_path().exists());
    let service = Service::new(dir.path());
    let batch = &expected.batches[1];
    let result = expected.matches.get_mut(&batch.source_ids[0]).unwrap();
    result.search_term = "after draft".into();
    service
        .set_match("user", "spotify", batch.page, result.clone())
        .await
        .unwrap();
    assert!(!store.layout_path().exists());
    assert_eq!(store.load().unwrap().unwrap(), expected);
}

#[tokio::test]
async fn match_overlay_rejects_corrupt_changes_and_failed_writes_preserve_the_prior_save() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = collection_edit_fixture(4);
    service.save(session.clone()).await.unwrap();
    let batch = &session.batches[1];
    let mut result = session.matches[&batch.source_ids[0]].clone();
    result.search_term = "committed".into();
    service
        .set_match("user", "spotify", batch.page, result.clone())
        .await
        .unwrap();
    session
        .matches
        .insert(result.source_id.clone(), result.clone());
    let hook = crate::store::SaveHook::new(true);
    service.store.arm_save(Arc::clone(&hook));
    result.search_term = "failed".into();
    let page = batch.page;
    let task = {
        let service = Arc::clone(&service);
        tokio::spawn(async move { service.set_match("user", "spotify", page, result).await })
    };
    while !hook.is_reached() {
        assert!(!task.is_finished());
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    hook.release();
    assert!(task.await.unwrap().is_err());
    assert!(service
        .set_search_terms("user", "spotify", true)
        .await
        .unwrap_err()
        .message
        .contains("recovery"));
    let store = ImportSessionStore::new(dir.path());
    assert_eq!(store.load().unwrap().unwrap(), session);
    let path = store.layout_path();
    let overlay: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut foreign = overlay.clone();
    foreign["matches"][0]["sourceId"] = "foreign".into();
    let mut duplicate = overlay.clone();
    duplicate["matches"]
        .as_array_mut()
        .unwrap()
        .push(overlay["matches"][0].clone());
    for invalid in [foreign, duplicate] {
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        let mut problems = Vec::new();
        assert!(store.load_reporting(&mut problems).unwrap().is_some());
        assert_eq!(problems.len(), 1);
        assert!(!path.exists());
    }
}

/// An import with a synced song that an older version left in the history
/// under its incremental ID, and a new play of that song.
#[cfg(test)]
fn replayed_song() -> (LastFmImportSessionV2, ExternalScrobble, String) {
    use crate::lastfm::reconciliation::ReviewBacklog;
    let mut session = apply_test_session();
    let play = |timestamp| event("Illenium", "Remixes", "Feels Like You", timestamp);
    ReviewBacklog::aggregate(&[play(5)]).replace(&mut session);
    session.incremental_source_keys.clear();
    let id = session.rows.last().unwrap().stable_id.clone();
    assert!(id.starts_with("incremental:"));
    session.decisions.insert(
        id.clone(),
        RowDecision {
            status: RowStatus::Skipped,
        },
    );
    // Large enough for the store to keep changes in a separate layout.
    for i in 0..200 {
        session
            .count_modes
            .insert(format!("spotify:track:{i}"), CountMode::Sum);
    }
    (session, play(90), id)
}

#[test]
fn a_new_play_of_a_song_in_the_history_gets_its_own_row() {
    use crate::lastfm::reconciliation::{ParkedReview, ReviewBacklog};
    let (session, play, id) = replayed_song();
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    store.save(&session).unwrap();
    let layout = ReviewBacklog::aggregate(std::slice::from_ref(&play))
        .plan(&session)
        .build(None);
    assert!(store.save_layout(&layout).unwrap());

    let mut loaded = store.load().unwrap().unwrap();
    assert_eq!(loaded.rows.len(), session.rows.len() + 1);
    let new = loaded.rows.last().unwrap().clone();
    assert_ne!(new.stable_id, id);
    assert_eq!((new.play_count, new.latest), (1, 90));
    assert_eq!(loaded.decisions, session.decisions);
    let old = loaded.rows.iter().find(|row| row.stable_id == id).unwrap();
    assert_eq!((old.play_count, old.latest), (1, 5));

    // The same backlog finds the same row, and another play adds to it.
    assert!(ReviewBacklog::aggregate(std::slice::from_ref(&play)).matches(&loaded));
    assert!(ParkedReview::capture(&loaded, 0).is_some());
    let again = [play.clone(), play];
    assert!(ReviewBacklog::aggregate(&again)
        .refresh(&mut loaded)
        .is_ok());
    assert_eq!(loaded.rows.last().unwrap().stable_id, new.stable_id);
    assert_eq!(loaded.rows.last().unwrap().play_count, 2);
}

#[test]
fn a_layout_that_lists_a_replayed_song_twice_is_repaired() {
    use crate::lastfm::reconciliation::ReviewBacklog;
    for custom in [false, true] {
        let (mut session, play, id) = replayed_song();
        if custom {
            let batch = session
                .batches
                .iter_mut()
                .find(|batch| batch.source_ids.contains(&id))
                .unwrap();
            batch.custom = true;
        }
        let dir = tempfile::tempdir().unwrap();
        let store = ImportSessionStore::new(dir.path());
        store.save(&session).unwrap();
        let layout = ReviewBacklog::aggregate(std::slice::from_ref(&play))
            .plan(&session)
            .build(None);
        assert!(store.save_layout(&layout).unwrap());
        let good = store.load().unwrap().unwrap();
        let new = good.rows.last().unwrap().stable_id.clone();

        // What earlier versions saved: one ID for both rows.
        let path = store.layout_path();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let layout = &mut saved["layout"];
        let row = layout["rows"].as_array_mut().unwrap().last_mut().unwrap();
        row["stableId"] = id.clone().into();
        let keys = layout["keys"].as_object_mut().unwrap();
        let key = keys.remove(&new).unwrap();
        keys.insert(id.clone(), key);
        if custom {
            // The new row had no group of its own.
            let batches = layout["batches"].as_array_mut().unwrap();
            batches.retain(|batch| batch["sourceIds"] != serde_json::json!([new]));
        } else {
            for batch in layout["batches"].as_array_mut().unwrap() {
                for member in batch["sourceIds"].as_array_mut().unwrap() {
                    if *member == serde_json::json!(new) {
                        *member = id.clone().into();
                    }
                }
            }
        }
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();

        let mut problems = Vec::new();
        let loaded = store.load_reporting(&mut problems).unwrap().unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(loaded.rows, good.rows);
        assert_eq!(loaded.decisions, session.decisions);
        let mut members = loaded
            .batches
            .iter()
            .flat_map(|batch| batch.source_ids.clone())
            .collect::<Vec<_>>();
        let mut rows = loaded
            .rows
            .iter()
            .map(|row| row.stable_id.clone())
            .collect::<Vec<_>>();
        members.sort();
        rows.sort();
        assert_eq!(members, rows);
        assert!(ReviewBacklog::aggregate(&[play]).matches(&loaded));
    }
}

#[tokio::test]
#[ignore = "release match overlay growth with 50k cached candidates"]
async fn audit_match_overlay_growth() {
    for count in [1usize, 100, 1000, 4000] {
        let dir = tempfile::tempdir().unwrap();
        let service = Service::new(dir.path());
        let mut session = collection_edit_fixture(5000);
        // Time the seed separately from the next single-source edits.
        let mut target = session.batches.pop().unwrap();
        for _ in 1..count {
            target
                .source_ids
                .extend(session.batches.pop().unwrap().source_ids);
        }
        let page = target.page;
        let results = target
            .source_ids
            .iter()
            .map(|id| {
                let mut result = session.matches[id].clone();
                result.search_term.push_str(" updated");
                result
            })
            .collect::<Vec<_>>();
        let mut single = results[0].clone();
        session.batches.push(target);
        service.save(session).await.unwrap();
        let seed = std::time::Instant::now();
        service
            .set_matches("user", "spotify", page, results, None)
            .await
            .unwrap();
        let seed_ns = seed.elapsed().as_nanos();
        let mut samples = Vec::new();
        for n in 0..12 {
            single.search_term = format!("query {n}");
            let input = single.clone();
            let start = std::time::Instant::now();
            service
                .set_match("user", "spotify", page, input)
                .await
                .unwrap();
            if n > 0 {
                samples.push(start.elapsed().as_nanos());
            }
        }
        samples.sort_unstable();
        let bytes = fs::metadata(dir.path().join("lastfm-import-matches.json"))
            .or_else(|_| fs::metadata(service.store.layout_path()))
            .unwrap()
            .len();
        eprintln!(
            "GROWTH keys={count} bytes={bytes} seed_ns={seed_ns} median_ns={}",
            samples[5]
        );
        assert_eq!(
            service.store.load().unwrap().unwrap(),
            service.snapshot().await.unwrap()
        );
    }
}

#[tokio::test]
#[ignore = "release match journal including periodic compaction"]
async fn audit_match_overlay_growth_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let mut session = collection_edit_fixture(5000);
    let mut batches = Vec::new();
    for i in 0..64 {
        let mut batch = session.batches.pop().unwrap();
        for _ in 1..64 {
            batch
                .source_ids
                .extend(session.batches.pop().unwrap().source_ids);
        }
        let updates = batch
            .source_ids
            .iter()
            .map(|id| {
                let mut result = session.matches[id].clone();
                result.search_term = format!("changed {i}");
                result
            })
            .collect::<Vec<_>>();
        batches.push((batch, updates));
    }
    session
        .batches
        .extend(batches.iter().map(|(b, _)| b.clone()));
    service.save(session).await.unwrap();
    let mut saves = Vec::new();
    let mut compact = Vec::new();
    let mut generation = None;
    for (batch, updates) in batches {
        let start = std::time::Instant::now();
        service
            .set_matches("user", "spotify", batch.page, updates, None)
            .await
            .unwrap();
        let elapsed = start.elapsed().as_nanos();
        saves.push(elapsed);
        // Inspect the compacted generation outside the timed call.
        use std::io::Read;
        let mut header = [0; 128];
        if let Ok(mut file) = fs::File::open(service.store.layout_path()) {
            file.read_exact(&mut header).unwrap();
            if String::from_utf8_lossy(&header).contains("compacted") && generation != Some(header)
            {
                compact.push(elapsed);
                generation = Some(header);
            }
        } else {
            compact.push(elapsed);
        }
    }
    saves.sort_unstable();
    compact.sort_unstable();
    eprintln!(
        "GROWTH_SEQUENCE total_ns={} p95_ns={} max_ns={} checkpoints={} compact_ns={}",
        saves.iter().sum::<u128>(),
        saves[60],
        saves[63],
        compact.len(),
        compact.get(compact.len() / 2).copied().unwrap_or_default()
    );
    let disk = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    assert_eq!(disk, service.snapshot().await.unwrap());
}

#[tokio::test]
async fn match_journal_replays_edits_and_ignores_the_previous_generation_after_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let store = ImportSessionStore::new(dir.path());
    let path = dir.path().join("lastfm-import-matches.json");
    let mut expected = collection_edit_fixture(512);
    let mut batch = expected.batches[1].clone();
    batch.source_ids = expected
        .batches
        .drain(1..)
        .flat_map(|b| b.source_ids)
        .collect();
    expected.batches.push(batch.clone());
    store.save(&expected).unwrap();
    let base = fs::read(store.path()).unwrap();
    let mut stale = vec![];
    for (range, term) in [
        (0..256, "initial"),
        (0..1, "old"),
        (0..1, "new"),
        (256..510, "more"),
        (510..511, "compact"),
    ] {
        let mut updates = Vec::new();
        for id in &batch.source_ids[range] {
            let result = expected.matches.get_mut(id).unwrap();
            result.search_term = term.into();
            updates.push(result.clone());
        }
        Service::new(dir.path())
            .set_matches("user", "spotify", batch.page, updates, None)
            .await
            .unwrap();
        assert_eq!(store.load().unwrap().unwrap(), expected);
        if term == "old" {
            stale = fs::read(&path).unwrap();
        }
    }
    assert_eq!(fs::read(store.path()).unwrap(), base);
    fs::write(&path, stale).unwrap();
    assert_eq!(store.load().unwrap().unwrap(), expected);
    expected.batches[0].presentation_name = Some("draft".into());
    store.save_drafts_or_checkpoint(&expected).unwrap();
    assert!(!path.exists());
    assert!(!store.layout_path().exists());
    assert_eq!(store.load().unwrap().unwrap(), expected);
}

#[tokio::test]
async fn failed_match_journal_compaction_preserves_committed_edits() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = collection_edit_fixture(512);
    let mut batch = session.batches[1].clone();
    batch.source_ids = session
        .batches
        .drain(1..)
        .flat_map(|b| b.source_ids)
        .collect();
    session.batches.push(batch.clone());
    let service = Service::new(dir.path());
    service.save(session.clone()).await.unwrap();
    let mut results = Vec::new();
    for id in &batch.source_ids {
        let result = session.matches.get_mut(id).unwrap();
        result.search_term = "new".into();
        results.push(result.clone());
    }
    for updates in [&results[..256], &results[256..511]] {
        service
            .set_matches("user", "spotify", batch.page, updates.to_vec(), None)
            .await
            .unwrap();
    }
    let store = ImportSessionStore::new(dir.path());
    let before = store.load().unwrap().unwrap();
    let hook = crate::store::SaveHook::new(true);
    service.store.arm_save(Arc::clone(&hook));
    let writer = {
        let service = Arc::clone(&service);
        tokio::spawn(async move {
            service
                .set_match("user", "spotify", batch.page, results.pop().unwrap())
                .await
        })
    };
    while !hook.is_reached() {
        assert!(!writer.is_finished());
        tokio::task::yield_now().await;
    }
    hook.wait_until_reached();
    hook.release();
    assert!(writer.await.unwrap().is_err());
    assert_eq!(store.load().unwrap().unwrap(), before);
    let path = dir.path().join("lastfm-import-matches.json");
    let mut journal: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut damaged = vec![b"{".to_vec()];
    for invalid in ["", "0123456789abcdef0123456789abcdeg"] {
        journal["generation"] = invalid.into();
        damaged.push(serde_json::to_vec(&journal).unwrap());
    }
    for journal in damaged {
        fs::write(&path, journal).unwrap();
        // Only the journal is left out. The compacted edits under it stay.
        let mut problems = Vec::new();
        let loaded = store.load_reporting(&mut problems).unwrap().unwrap();
        assert_eq!(problems.len(), 1);
        assert!(!path.exists());
        let edited = loaded.matches.values().filter(|m| m.search_term == "new");
        assert_eq!(edited.count(), 256);
    }
}

#[tokio::test]
async fn match_journal_parent_sync_failure_blocks_writes_until_reload() {
    for pending in [1, 255] {
        let dir = tempfile::tempdir().unwrap();
        let mut session = collection_edit_fixture(512);
        let mut batch = session.batches[1].clone();
        batch.source_ids = session
            .batches
            .drain(1..)
            .flat_map(|b| b.source_ids)
            .collect();
        session.batches.push(batch.clone());
        let service = Service::new(dir.path());
        service.save(session.clone()).await.unwrap();
        let changes = batch
            .source_ids
            .iter()
            .map(|id| {
                let mut result = session.matches[id].clone();
                result.search_term = "changed".into();
                result
            })
            .collect::<Vec<_>>();
        for updates in [&changes[..256], &changes[256..256 + pending]] {
            service
                .set_matches("user", "spotify", batch.page, updates.to_vec(), None)
                .await
                .unwrap();
        }
        // One pending source exercises journal replacement. With 255 the
        // next change commits a new layout, leaving the old journal stale.
        service.store.fail_next_overlay_parent_sync();
        let next = &changes[256 + pending];
        assert!(service
            .set_match("user", "spotify", batch.page, next.clone())
            .await
            .is_err());
        let mut later = next.clone();
        later.search_term = "later".into();
        let blocked = service
            .set_match("user", "spotify", batch.page, later.clone())
            .await
            .unwrap_err();
        assert!(blocked.message.contains("recovery"));
        let restarted = Service::new(dir.path());
        let loaded = restarted.snapshot().await.unwrap();
        assert_eq!(&loaded.matches[&next.source_id], next);
        restarted
            .set_match("user", "spotify", batch.page, later.clone())
            .await
            .unwrap();
        let disk = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
        assert_eq!(disk.matches[&next.source_id], later);
    }
}

#[tokio::test]
async fn review_receipt_only_attaches_ready_visible_neighbors() {
    check_review_receipt(false).await;
    check_review_receipt(true).await;
}

async fn check_review_receipt(contended: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (_, service, state) = test_app_state(dir.path(), Library::new(), &[]);
    let mut session = apply_test_session_with_two_batches();
    session.lastfm_username = "user".into();
    session.cache_id =
        crate::lastfm::review::snapshot_cache_id(&session.lastfm_username, session.history_to);
    session.spotify_account_id = Some("spotify".into());
    assert!(QueueRowHints::default()
        .ready_detail_page(&session, &[], 2, "Artist", "Album")
        .is_none());
    for row in &session.rows {
        let mut matched = collection_match(row);
        matched
            .candidates_mut()
            .push(exact_collection_track(row, "spotify:track:shared"));
        matched.confidence = Some(Confidence::Exact);
        matched.selected_uri = Some("spotify:track:shared".into());
        matched
            .track_matches
            .insert(row.stable_id.clone(), "spotify:track:shared".into());
        session.matches.insert(row.stable_id.clone(), matched);
    }
    service.save(session).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..Default::default()
    });
    let provider_calls = std::sync::atomic::AtomicUsize::new(0);
    let use_cases = application::UseCases::new(
        application::Owners {
            service: &state.lastfm_import,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || {
            provider_calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err::<Arc<crate::spotify_session::Provider>, _>(
                "provider should not be resolved".into(),
            )
        },
        || Ok(true),
    )
    .with_receipt_budget(Duration::from_secs(10));

    let key = |batch_id| {
        Some(ReviewBatchKey {
            batch_id,
            artist: "Artist".into(),
            album: "Album".into(),
        })
    };
    let catalog = || review::collection_membership_from(&state.library, &state.spotify_membership);
    assert!(service
        .ready_neighbor(key(2).unwrap(), "other", catalog())
        .is_none());
    assert!(service
        .ready_neighbor(key(3).unwrap(), "user", catalog())
        .is_none());
    let controls = service
        .page_for_work(1, "Artist", "Album")
        .await
        .unwrap()
        .unwrap()
        .controls;
    let window = service
        .queue_view(
            QueueRequest::Open {
                base: None,
                selected: Some(1),
                sort: QueueSort::Plays,
                query: "artist".into(),
                states: None,
                archived: false,
            },
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let target = |revision, query: &str| ReviewView {
        revision,
        sort: QueueSort::Plays,
        query: query.into(),
        states: None,
    };
    assert!(service
        .advance_hint(&key(1).unwrap(), target(window.revision + 1, "artist"))
        .is_none());
    assert!(service
        .advance_hint(&key(1).unwrap(), target(window.revision, "other"))
        .is_none());
    assert!(service
        .advance_hint(&key(2).unwrap(), target(window.revision, "artist"))
        .is_none());
    let mut held = None;
    let receipt = use_cases
        .apply(
            key(1).unwrap(),
            &["source".into()],
            true,
            false,
            controls,
            Some(ReviewTarget::View(target(window.revision, "artist"))),
            || {
                if contended {
                    held = Some(service.sync_state.clone().try_lock_owned().unwrap());
                }
            },
            || {},
        )
        .await
        .unwrap();
    assert_eq!(receipt.step, ReviewStep::Advance);
    let hint = receipt.advance.unwrap();
    assert_eq!(hint.applied, 1);
    let next = hint.next.unwrap();
    assert_eq!(next.page, 2);
    assert!(next.source_search.is_empty());
    if contended {
        assert!(receipt.prepared.is_none());
    } else {
        assert_eq!(receipt.prepared.unwrap().batch_id, 2);
    }
    drop(held);
    assert_eq!(
        service.incremental_store.load().unwrap().apply_queue.len(),
        1
    );
    assert_eq!(provider_calls.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
#[ignore = "release successive review actions with synthetic Spotify responses"]
async fn audit_review_progression() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(dir.path(), Library::new(), &[]);
    service.set_importer_window_open(true);
    let mut session = apply_test_session();
    session.lastfm_username = lastfm_username(&lastfm).await.unwrap();
    session.cache_id =
        crate::lastfm::review::snapshot_cache_id(&session.lastfm_username, session.history_to);
    session.spotify_account_id = Some("spotify".into());
    let template = session.rows.pop().unwrap();
    let batch = session.batches.pop().unwrap();
    let mut keys = vec![];
    let mut responses = vec![];
    for i in 1..=10_000 {
        let artist = format!("Artist {i:05}");
        let mut row = template.clone();
        row.artist = artist.clone();
        row.variants[0].artist = artist.clone();
        row.stable_id = source_id(&artist, &row.album, &row.track);
        let mut b = batch.clone();
        b.source_ids = vec![row.stable_id.clone()];
        b.page = i;
        b.collection_shaped = Some(false);
        if i <= 13 {
            let id = format!("{i:022}");
            responses.push(album_search_response(vec![album_summary_json(
                &id, "Album", &artist, 1,
            )]));
            responses.push(album_response(&id, "Album", &artist, &["Song"]));
            keys.push((
                ReviewBatchKey {
                    batch_id: i,
                    artist,
                    album: "Album".into(),
                },
                row.stable_id.clone(),
            ));
        }
        session.rows.push(row);
        session.batches.push(b);
    }
    service.save(session).await.unwrap();
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..Default::default()
    });
    let client = Arc::new(fake_client(responses, ""));
    let app = application::UseCases::new(
        application::Owners {
            service: &service,
            lastfm: &lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || Err::<Arc<crate::spotify_session::Provider>, _>("unexpected provider".into()),
        || Ok(true),
    );
    let provider = || Ok(client.clone());
    let connected = || Ok(true);
    let fetch = |key, intent| {
        lazy_match_page(
            &service,
            &lastfm,
            &state.spotify_membership,
            &state.library,
            &state.cooldown_store,
            &provider,
            &connected,
            key,
            intent,
        )
    };
    let mut revision = app
        .queue_view(projection_open())
        .await
        .unwrap()
        .unwrap()
        .revision;
    let mut samples = [Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut page = fetch(keys[0].0.clone(), DetailIntent::Open)
        .await
        .unwrap()
        .0
        .unwrap();
    for n in 0..12 {
        let (key, id) = &keys[n];
        assert_eq!(page.batch_id, key.batch_id);
        let next = keys[n + 1].0.clone();
        let start = Instant::now();
        let (prefetch, changed, _) = fetch(next.clone(), DetailIntent::Prepare).await.unwrap();
        assert!(prefetch.is_none());
        assert!(changed);
        std::hint::black_box(serde_json::to_vec(&prefetch).unwrap());
        let matched = start.elapsed().as_nanos();
        app.apply(
            key.clone(),
            std::slice::from_ref(id),
            true,
            false,
            page.controls,
            None,
            || {},
            || {},
        )
        .await
        .unwrap();
        let accepted = start.elapsed().as_nanos();
        let (opened, changed, _) = app.page(next).await.unwrap();
        assert!(!changed);
        std::hint::black_box(serde_json::to_vec(&opened).unwrap());
        page = opened.unwrap();
        let shown = start.elapsed().as_nanos();
        let window = app
            .queue_view(resume_review(revision, ""))
            .await
            .unwrap()
            .unwrap();
        revision = window.revision;
        std::hint::black_box(serde_json::to_vec(&window).unwrap());
        let total = start.elapsed().as_nanos();
        if n > 0 {
            for (sample, value) in samples.iter_mut().zip([
                matched,
                accepted - matched,
                shown - accepted,
                total - shown,
                total,
            ]) {
                sample.push(value);
            }
        }
    }
    assert_eq!(client.transport().requests().len(), 26);
    assert_eq!(
        service.incremental_store.load().unwrap().apply_queue.len(),
        12
    );
    for (stage, mut values) in ["match", "accept", "open", "refresh", "cycle"]
        .into_iter()
        .zip(samples)
    {
        let last = values[10];
        values.sort_unstable();
        eprintln!("PROGRESSION {stage} median_ns={} last_ns={last}", values[5]);
    }
}

#[test]
fn pending_batch_lookup_preserves_ambiguity_and_moved_source_identity() {
    let mut session = apply_test_session_with_two_batches();
    let mut plan = apply_test_plan(&session);
    plan.batch_source_ids = vec!["source".into()];
    let mut jobs = Vec::new();
    ReviewJobs {
        apply_queue: &mut jobs,
        accept_all: &mut None,
    }
    .enqueue(plan, None)
    .unwrap();
    jobs.resize(5, jobs[0].clone());
    jobs[1].plan.committed_ids = vec!["source-two".into()];
    jobs[1].plan.batch_source_ids.clear();
    jobs[2].plan.committed_ids.clear();
    jobs[3].plan.batch_source_ids.push("source-two".into());
    let mut hints = QueueRowHints::default();
    hints.all(&session, &[]).unwrap();
    session.rows.reverse();
    session.batches[0].page = 8;
    let mut duplicate = session.batches[0].clone();
    duplicate.page = 9;
    for ambiguous in [false, true] {
        if ambiguous {
            session.batches.push(duplicate.clone());
        }
        let expected = jobs
            .iter()
            .filter_map(|job| decision_batch(&session, &job.plan).map(|batch| batch.page))
            .collect::<BTreeSet<_>>();
        assert_eq!(hidden_apply_batches(&session, &jobs), expected);
        let page = hints.page(Some(&session), &jobs, 0, 10).unwrap();
        let remaining = session
            .batches
            .iter()
            .filter(|b| !expected.contains(&b.page))
            .map(|b| b.page)
            .collect::<Vec<_>>();
        assert_eq!(
            page.items.iter().map(|item| item.page).collect::<Vec<_>>(),
            remaining
        );
    }
}

#[tokio::test]
#[ignore = "release picker search and correction with synthetic Spotify responses"]
async fn audit_manual_correction() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(dir.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..Default::default()
    });
    let mut session = collection_edit_fixture(5000);
    let batch = session.batches.last().unwrap().page;
    let row = session.rows.last().unwrap().clone();
    session.matches.remove(&row.stable_id);
    service.save(session).await.unwrap();
    let tracks = (0..10)
        .map(|n| {
            serde_json::json!({
                "id":format!("t{n}"),"uri":format!("spotify:track:t{n}"), "name":row.track,
                "artists":[{"id":"artist","name":row.artist}], "duration_ms":180000+n*1000,
                "album":{"id":"album","name":format!("Release {n}"),"uri":"spotify:album:album"}
            })
        })
        .collect::<Vec<_>>();
    let client = Arc::new(fake_client(
        [Response::json(
            200,
            serde_json::json!({
                "tracks":{"items":tracks,"next":null,"total":10}
            }),
        )],
        "",
    ));
    let provider = || Ok(client.clone());
    let mut samples = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for n in 0..10 {
        let start = Instant::now();
        let (page, _) = change_import_track_with_source(
            &service,
            &lastfm,
            &state.spotify_membership,
            &state.library,
            &provider,
            &|| Ok(true),
            batch,
            &row.stable_id,
            "manual query",
        )
        .await
        .unwrap();
        assert_eq!(
            page.unwrap().rows[0]
                .match_result
                .as_ref()
                .unwrap()
                .candidates
                .len(),
            10
        );
        let search = start.elapsed().as_nanos();
        let uri = format!("spotify:track:t{}", n % 2);
        for repeat in [false, true] {
            let start = Instant::now();
            let page = select_import_matches(
                &service,
                &lastfm,
                &state.spotify_membership,
                &provider,
                || Ok(true),
                batch,
                &[(row.stable_id.clone(), uri.clone())],
            )
            .await
            .unwrap();
            let mut page = page.unwrap();
            review::project_snapshot_matches(
                &mut page,
                &review::collection_membership_from(&state.library, &state.spotify_membership),
            );
            std::hint::black_box(serde_json::to_vec(&page).unwrap());
            let visible = start.elapsed().as_nanos();
            assert_eq!(
                matched_track_uri(page.rows[0].match_result.as_ref().unwrap(), &row.stable_id)
                    .as_ref(),
                Some(&uri)
            );
            while service.has_queued_writer() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let drained = start.elapsed().as_nanos();
            if n > 0 {
                if repeat {
                    samples[3].push(visible);
                } else {
                    samples[0].push(search);
                    samples[1].push(visible);
                    samples[2].push(drained);
                }
            }
        }
    }
    assert_eq!(client.transport().requests().len(), 1);
    let restored = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    assert_eq!(
        matched_track_uri(&restored.matches[&row.stable_id], &row.stable_id).as_deref(),
        Some("spotify:track:t1")
    );
    for (stage, mut times) in ["search", "correct", "drain", "repeat"]
        .into_iter()
        .zip(samples)
    {
        times.sort_unstable();
        eprintln!("CORRECT {stage} median_ns={}", times[4]);
    }
}

#[tokio::test]
async fn manual_corrections_replay_on_restart_and_sync_failure_blocks_new_edits() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = collection_edit_fixture(20);
    let batch = session.batches.last().unwrap();
    let id = &batch.source_ids[0];
    let candidates = &session.matches[id].candidates;
    service.save(session.clone()).await.unwrap();
    let base = fs::read(service.store.path()).unwrap();
    let choose = |index: usize| {
        service.select_match("user", "spotify", batch.page, id, &candidates[index].uri)
    };
    choose(1).await.unwrap();
    service.wait_for_queued_writes().await;
    assert_eq!(fs::read(service.store.path()).unwrap(), base);
    let restored = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    assert_eq!(
        matched_track_uri(&restored.matches[id], id).as_ref(),
        Some(&candidates[1].uri)
    );
    service.store.fail_next_overlay_parent_sync();
    choose(2).await.unwrap();
    service.wait_for_queued_writes().await;
    assert!(choose(3).await.unwrap_err().message.contains("recovery"));
}

#[tokio::test]
async fn manual_correction_rejects_an_already_accepted_batch() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let session = apply_test_session();
    service.save(session.clone()).await.unwrap();
    service
        .enqueue_apply_plan(apply_test_plan(&session), None)
        .await
        .unwrap();
    let reason = service
        .select_match(
            "lastfm-user",
            "spotify-user",
            1,
            "source",
            "spotify:track:other",
        )
        .await
        .unwrap_err();
    assert!(reason.message.contains("pending or failed"), "{reason}");
}

#[tokio::test]
async fn cold_release_open_and_manual_search_keep_the_chosen_edition_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (lastfm, service, state) = test_app_state(dir.path(), Library::new(), &[]);
    state.spotify_membership.set_for_test(SpotifyLibraryState {
        account_id: "spotify".into(),
        complete: true,
        ..Default::default()
    });
    let (mut session, rows, _) = selected_release_session();
    session.matches.clear();
    service.save(session).await.unwrap();
    let client = Arc::new(fake_client(
        [
            album_search_response(vec![]),
            album_search_response(vec![
                album_summary_json("first", "Release", "Artist", 3),
                album_summary_json("second", "Release", "Artist", 3),
            ]),
            album_response("first", "Release", "Artist", &["One", "Two", "Three"]),
            album_response("second", "Release", "Artist", &["One", "Two", "Three"]),
        ],
        "",
    ));
    let provider = || Ok(client.clone());
    let key = ReviewBatchKey {
        batch_id: 1,
        artist: "Artist".into(),
        album: "Release".into(),
    };
    let (cold, changed, _) = lazy_match_page(
        &service,
        &lastfm,
        &state.spotify_membership,
        &state.library,
        &state.cooldown_store,
        &provider,
        &|| Ok(true),
        key,
        DetailIntent::Open,
    )
    .await
    .unwrap();
    assert!(changed);
    assert_eq!(cold.unwrap().rows.len(), 3);
    let (page, _) = change_import_album_with_source(
        &service,
        &lastfm,
        &state.spotify_membership,
        &provider,
        &|| Ok(true),
        1,
        &rows[0].stable_id,
        "artist release alternate",
        |_| {},
    )
    .await
    .unwrap();
    let page = page.unwrap();
    assert!(page
        .rows
        .iter()
        .all(|row| row.match_result.as_ref().unwrap().candidates.len() == 2));
    let picked = select_import_matches(
        &service,
        &lastfm,
        &state.spotify_membership,
        &provider,
        || Ok(true),
        1,
        &[(rows[0].stable_id.clone(), "spotify:album:second".into())],
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(client.transport().requests().len(), 4);
    service.wait_for_queued_writes().await;
    let restored = ImportSessionStore::new(dir.path()).load().unwrap().unwrap();
    for row in picked.rows {
        let result = row.match_result.unwrap();
        assert_eq!(result.selected_uri.as_deref(), Some("spotify:album:second"));
        assert_eq!(
            restored.matches[&row.source.stable_id].selected_uri,
            result.selected_uri
        );
    }
}

#[tokio::test]
async fn accept_all_selects_a_pending_release_under_the_existing_transition() {
    let dir = tempfile::tempdir().unwrap();
    let service = Service::new(dir.path());
    let (mut session, rows, uri) = selected_release_session();
    for result in session.matches.values_mut() {
        result.selected_uri = None;
        result.track_matches.clear();
        result.confidence = None;
    }
    let cursor = AcceptAllCursor {
        session_id: session.cache_id.clone(),
        lastfm_username: session.lastfm_username.clone(),
        spotify_account_id: session.spotify_account_id.clone().unwrap(),
        next_batch_index: 0,
    };
    service.save(session).await.unwrap();
    service
        .mutate_sync(|sync| {
            sync.accept_all = Some(cursor);
            Ok(())
        })
        .await
        .unwrap();
    assert!(service
        .select_match("user", "spotify", 1, &rows[0].stable_id, &uri)
        .await
        .unwrap_err()
        .message
        .contains("Accept All"));
    assert!(tokio::time::timeout(
        Duration::from_secs(5),
        enqueue_next_accept_all_job(&service)
    )
    .await
    .expect("Accept All must not reacquire its transition")
    .unwrap());
    service.wait_for_queued_writes().await;
    let persisted = service.incremental_store.load().unwrap();
    assert_eq!(persisted.accept_all.unwrap().next_batch_index, 1);
    assert_eq!(persisted.apply_queue.len(), 1);
    assert_eq!(
        persisted.apply_queue[0].plan.committed_ids.len(),
        rows.len()
    );
    let saved = service.store.load().unwrap().unwrap();
    for row in rows {
        assert_eq!(
            saved.matches[&row.stable_id].selected_uri.as_ref(),
            Some(&uri)
        );
    }
}
