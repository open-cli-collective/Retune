use crate::{restore_latch::RestoreMutationState, store::FsOverlayStore, AppState};
use retune_app::{
    spotify_actions::ActionErrors,
    track_edits::{DecisionTrack, MergeEdit, TrackEdits, TrackMergePreview},
};
use retune_core::model::NewTrack;
use tauri::Manager;

fn edits(
    state: &AppState,
) -> TrackEdits<
    '_,
    FsOverlayStore,
    RestoreMutationState,
    impl Fn() -> std::sync::Arc<retune_app::spotify_sync::PublishedMembership> + '_,
> {
    TrackEdits {
        library: &state.library,
        membership: || state.spotify_membership.published(),
        playback: &state.playback,
    }
}

pub(crate) async fn notify_edit<T>(
    library: &crate::library_state::LibraryState,
    edit: impl std::future::Future<Output = Result<T, String>>,
    notify: impl FnOnce() -> Result<(), String>,
) -> Result<T, String> {
    let before = library.read_snapshot();
    let result = edit.await;
    if result.is_ok() || !std::sync::Arc::ptr_eq(&before, &library.read_snapshot()) {
        let emitted = notify();
        // Preserve the persistence error even if delivery also failed.
        return result.and_then(|value| emitted.map(|()| value));
    }
    result
}

async fn publish_edit<T>(
    app: &tauri::AppHandle,
    state: &AppState,
    edit: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    notify_edit(&state.library, edit, || {
        crate::emit_main(app, "library-changed", ()).map_err(|e| e.to_string())
    })
    .await
}

async fn lookup(state: &AppState, id: String) -> Result<NewTrack, String> {
    let provider = crate::provider_from(state)?;
    let revision = state.spotify_session.revision_for(&provider)?;
    let track = match provider.track(&id).await {
        Ok(track) => track,
        Err(error) => {
            return Err(state
                .cooldown_store
                .failure(error, None)
                .await
                .into_message())
        }
    };
    let _grant = state.spotify_session.commit_revision(revision).await?;
    Ok(retune_spotify::normalize::track(&track, None, None))
}

#[tauri::command]
pub(super) async fn get_track_merge(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    target_uri: Option<String>,
) -> Result<TrackMergePreview, String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    service
        .preview(ids, target_uri, |id| lookup(&state, id))
        .await
}

#[tauri::command]
pub(super) async fn merge_library_tracks(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    target_uri: String,
    edit: MergeEdit,
    expected_revision: String,
) -> Result<u64, String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    publish_edit(
        &app,
        &state,
        service.merge(ids, target_uri, edit, expected_revision, |id| {
            lookup(&state, id)
        }),
    )
    .await
}

#[tauri::command]
pub(super) async fn remove_retune_tracks(
    app: tauri::AppHandle,
    ids: Vec<u64>,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    publish_edit(&app, &state, service.remove(ids)).await
}

#[tauri::command]
pub(super) async fn undo_track_merge(app: tauri::AppHandle, id: u64) -> Result<(), String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    publish_edit(&app, &state, service.undo(id)).await
}

#[tauri::command]
pub(super) async fn removed_retune_tracks(
    app: tauri::AppHandle,
) -> Result<Vec<DecisionTrack>, String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    service.removed().await
}

#[tauri::command]
pub(super) async fn restore_retune_track(
    app: tauri::AppHandle,
    uri: String,
) -> Result<u64, String> {
    let state = app.state::<AppState>();
    let service = edits(&state);
    publish_edit(&app, &state, service.restore(uri)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        library_state::LibraryState,
        store::{FsOverlayStore, OverlayStore, SavedAlbumRecord},
        sync,
    };

    use crate::store::SpotifyLibraryState;
    use retune_app::track_edits::{apply_merge, library_sources, preview};
    use retune_core::model::{Library, MergePlayCount, TrackId};
    #[tokio::test]
    #[ignore = "release structural rollover timings"]
    async fn audit_structural_rollover() {
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            art: "Artist".into(),
            alb: format!("Album {}", i / 10),
            cat: "Rock".into(),
            ..Default::default()
        }));
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        store.save(&library).unwrap();
        let state = LibraryState::new(library, store.clone());
        let playback = retune_app::playback::Playback::default();
        let service = TrackEdits {
            library: &state,
            playback: &playback,
            membership: || retune_app::spotify_sync::PublishedMembership::new(Default::default()),
        };
        let reload = || {
            let start = std::time::Instant::now();
            let loaded = store.load().unwrap().unwrap();
            let elapsed = start.elapsed();
            assert_eq!(loaded, state.snapshot());
            elapsed
        };
        let clean = reload();
        let mut times = vec![];
        for _ in 0..32 {
            let track = state.read_snapshot().tracks()[25000].clone();
            let start = std::time::Instant::now();
            service.remove(vec![track.id.0]).await.unwrap();
            times.push(start.elapsed());
            let start = std::time::Instant::now();
            service.restore(track.uri.clone()).await.unwrap();
            times.push(start.elapsed());
        }
        let full = reload();
        let id = state.read_snapshot().tracks()[25000].id;
        let start = std::time::Instant::now();
        service.remove(vec![id.0]).await.unwrap();
        let rollover = start.elapsed();
        let _ = reload();
        times.sort();
        eprintln!(
            "ROLLOVER p50 {:?} p95 {:?} checkpoint {rollover:?} clean {clean:?} full {full:?}",
            times[31], times[60]
        );
    }

    #[tokio::test]
    #[ignore = "release temporary overlay timings"]
    async fn audit_track_edit_publication() {
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            art: "Artist".into(),
            alb: format!("Album {}", i / 10),
            cat: "Rock".into(),
            ..Default::default()
        }));
        let ids = [library.tracks()[25000].id.0, library.tracks()[25001].id.0];
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        store.save(&library).unwrap();
        let state = LibraryState::new(library, store.clone());
        let playback = retune_app::playback::Playback::default();
        let membership = retune_app::spotify_sync::PublishedMembership::new(Default::default());
        let service = TrackEdits {
            library: &state,
            playback: &playback,
            membership: || membership.clone(),
        };
        let lookup = |_| async { panic!("unexpected provider request") };
        let target = "spotify:track:25000".to_string();
        let mut samples = [vec![], vec![], vec![], vec![]];
        for _ in 0..5 {
            let preview = service
                .preview(ids.to_vec(), Some(target.clone()), lookup)
                .await
                .unwrap();
            let start = std::time::Instant::now();
            let id = service
                .merge(
                    ids.to_vec(),
                    target.clone(),
                    edit(),
                    preview.revision,
                    lookup,
                )
                .await
                .unwrap();
            samples[0].push(start.elapsed());
            let start = std::time::Instant::now();
            service.undo(id).await.unwrap();
            samples[1].push(start.elapsed());
            let start = std::time::Instant::now();
            service.remove(vec![id]).await.unwrap();
            samples[2].push(start.elapsed());
            let start = std::time::Instant::now();
            assert_eq!(service.restore(target.clone()).await.unwrap(), id);
            samples[3].push(start.elapsed());
        }
        assert_eq!(store.load().unwrap().unwrap(), state.snapshot());
        for (label, mut times) in ["merge", "undo", "remove", "restore"]
            .into_iter()
            .zip(samples)
        {
            times.sort();
            eprintln!("EDIT durable {label} {:?}", times[2]);
        }
    }

    fn edit() -> MergeEdit {
        MergeEdit {
            name: "Chosen title".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            cat: "Rock".into(),
            rating: Some(4),
            play_count: MergePlayCount::Highest,
        }
    }
    fn fixture() -> (Library, Vec<u64>) {
        let mut library = Library::new();
        let ids = ["one", "two", "three"]
            .map(|name| {
                library
                    .add(NewTrack {
                        uri: format!("spotify:track:{name}"),
                        name: name.into(),
                        art: "Artist".into(),
                        alb: "Album".into(),
                        ..NewTrack::default()
                    })
                    .0
            })
            .to_vec();
        library.merge_history_absolute("spotify:track:one", Some(114), Some(10), Some(20));
        library.merge_history_absolute("spotify:track:three", Some(18), Some(5), Some(30));
        (library, ids)
    }
    fn token(library: &Library, ids: &[u64]) -> String {
        preview(
            library,
            &retune_app::spotify_sync::PublishedMembership::default(),
            ids,
            Some("spotify:track:one".into()),
            None,
        )
        .unwrap()
        .revision
    }

    #[test]
    fn merge_rejects_stale_history_and_failed_save_leaves_live_and_durable_library_unchanged() {
        let (mut library, ids) = fixture();
        let stale = token(&library, &ids);
        library.record_play("spotify:track:one", 40);
        let unchanged = library.clone();
        assert!(apply_merge(
            &mut library,
            &ids,
            "spotify:track:one",
            None,
            edit(),
            &stale
        )
        .unwrap_err()
        .contains("changed"));
        assert_eq!(library, unchanged);
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        store.save(&library).unwrap();
        let blocked = directory.path().join("blocked");
        std::fs::write(&blocked, b"not a directory").unwrap();
        let state = LibraryState::new(library.clone(), FsOverlayStore::new(&blocked));
        let current = token(&library, &ids);
        // A blocked destination proves that the owning transaction never
        // publishes a merge before its durable overlay has been saved.
        assert!(state
            .mutate(|library| apply_merge(
                library,
                &ids,
                "spotify:track:one",
                None,
                edit(),
                &current
            ))
            .is_err());
        assert_eq!(state.snapshot(), unchanged);
        assert_eq!(store.load().unwrap(), Some(unchanged));
    }

    #[test]
    fn sync_and_explicit_unsave_respect_merged_and_hidden_tracks() {
        let (mut library, ids) = fixture();
        let current = token(&library, &ids);
        apply_merge(
            &mut library,
            &ids,
            "spotify:track:one",
            None,
            edit(),
            &current,
        )
        .unwrap();
        let mut membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        membership.saved_albums.insert(
            "spotify:album:album".into(),
            SavedAlbumRecord {
                uri: "spotify:album:album".into(),
                name: "Album".into(),
                artists: vec!["Artist".into()],
                release_date: None,
                album_type: Some("album".into()),
                added_at: None,
                track_uris: vec!["spotify:track:two".into()],
            }
            .into(),
        );
        let incoming = vec![NewTrack {
            uri: "spotify:track:two".into(),
            name: "Provider title".into(),
            ..NewTrack::default()
        }];
        library =
            sync::candidate_from_snapshot(&library, false, incoming.clone(), Some(&membership))
                .unwrap();
        assert_eq!(library.tracks().len(), 1);
        assert_eq!(library.tracks()[0].play_count, 114);
        assert_eq!(library.tracks()[0].name, "Chosen title");
        crate::spotify_membership::apply_track_removal(
            &mut library,
            &crate::spotify_membership::PublishedMembership::new(membership.clone()),
            "spotify:track:one",
        )
        .unwrap();
        assert!(!library.tracks()[0].enabled);
        membership.saved_albums.clear();
        membership.add_saved_track("spotify:track:two".into(), Some(3));
        crate::spotify_membership::apply_track_removal(
            &mut library,
            &crate::spotify_membership::PublishedMembership::new(membership.clone()),
            "spotify:track:one",
        )
        .unwrap();
        assert!(!library.tracks()[0].enabled);
        membership.saved_tracks.clear();
        crate::spotify_membership::apply_track_removal(
            &mut library,
            &crate::spotify_membership::PublishedMembership::new(membership.clone()),
            "spotify:track:one",
        )
        .unwrap();
        assert!(library.tracks().is_empty());
        assert_eq!(library.removed_tracks()[0].play_count, 114);
        library =
            sync::candidate_from_snapshot(&library, false, incoming, Some(&membership)).unwrap();
        assert!(library.tracks().is_empty());
        assert_eq!(
            crate::spotify_membership::apply_track_removal(
                &mut library,
                &crate::spotify_membership::PublishedMembership::new(membership.clone()),
                "spotify:track:one"
            )
            .unwrap(),
            None
        );
        let mut library = retune_core::io::import(&retune_core::io::export_json(&library)).unwrap();
        library.restore_track("spotify:track:two").unwrap();
        library.undo_track_merge(TrackId(ids[0])).unwrap();
        assert_eq!(library.tracks().len(), 3);
    }

    #[test]
    fn an_unsave_with_incomplete_local_finalization_cannot_be_pruned_by_sync() {
        let (mut library, ids) = fixture();
        crate::spotify_membership::preserve_track_before_removal(&mut library, "spotify:track:one");
        let mut library = retune_core::io::import(&retune_core::io::export_json(&library)).unwrap();
        let membership = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..Default::default()
        };
        library =
            sync::candidate_from_snapshot(&library, false, vec![], Some(&membership)).unwrap();
        assert_eq!(library.get(TrackId(ids[0])).unwrap().play_count, 114);
        crate::spotify_membership::apply_track_removal(
            &mut library,
            &crate::spotify_membership::PublishedMembership::new(membership.clone()),
            "spotify:track:one",
        )
        .unwrap();
        assert!(library.tracks().is_empty());
        assert_eq!(library.removed_tracks()[0].play_count, 114);
    }

    #[test]
    fn sources_separate_saved_tracks_albums_files_and_unknown_membership() {
        let (library, _) = fixture();
        let mut membership = SpotifyLibraryState::default();
        assert_eq!(
            library_sources(
                &library,
                &retune_app::spotify_sync::PublishedMembership::default(),
                "spotify:track:one"
            )
            .saved_track,
            None
        );
        membership.add_saved_track("spotify:track:one".into(), None);
        let membership = retune_app::spotify_sync::PublishedMembership::new(membership);
        assert_eq!(
            library_sources(&library, &membership, "spotify:track:one").saved_track,
            Some(true)
        );
        assert!(library_sources(&library, &membership, "file:///song.mp3").local_file);
    }
}
