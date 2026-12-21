pub(crate) use retune_app::library_view::{rating_view, RatingView};
use retune_app::{
    library_view::SelectionDto, track_selection::TrackSelection, Application, BrowseRequest,
    NavigationTarget,
};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
#[cfg(test)]
use {
    retune_app::{
        browse::{query_matches, BrowseIndexes, BrowseSession},
        library_view::{
            album_rating_view, browse_view, counts, library_totals, project_browse, BrowseTracks,
            TrackView,
        },
    },
    retune_core::browse::{self, Selection},
};
#[cfg(test)]
use {retune_core::search::SearchIndex, std::sync::OnceLock};

use retune_core::model::{AlbumKey, Library, Rating, SourceId, TrackEdit, TrackId, TrackRecord};
use retune_spotify::normalize::UNCATEGORIZED;
use serde::{Deserialize, Serialize};
use tauri::Manager;

use crate::{localfiles, notify_error, AppState};

use retune_app::track_edits::{validate_metadata, validate_track_ids};
#[cfg(test)]
use retune_app::track_edits::{MAX_LIBRARY_BATCH_IDS, MAX_LIBRARY_METADATA_BYTES};
const MAX_LIBRARY_SELECTION_ITEMS: usize = 1024;

pub(super) fn project_library<T>(
    library: &crate::library_state::LibraryState,
    project: impl FnOnce(&Library) -> T,
) -> T {
    let snapshot = library.read_snapshot();
    project(&snapshot)
}

pub(super) struct BrowseRevision {
    pub(super) application: Application,
    metadata: u64,
    initial: Mutex<Option<tauri::async_runtime::JoinHandle<serde_json::Result<String>>>>,
}
impl BrowseRevision {
    // Reserve the initial music revision before exposing the state to commands.
    // The first browse consumes the worker, even if it needs a different view.
    pub(super) fn startup(library: &crate::library_state::LibraryState) -> Self {
        let snapshot = library.browse_snapshot(None);
        let metadata = snapshot.metadata;
        let (application, music) = Application::with_initial_music(snapshot);
        let initial = Some(tauri::async_runtime::spawn_blocking(move || {
            serde_json::to_string(&music.project())
        }));
        Self {
            application,
            metadata,
            initial: Mutex::new(initial),
        }
    }

    fn take_initial(
        &self,
        snapshot: &retune_app::library::BrowseSnapshot,
        source: SourceId,
        sel: &SelectionDto,
        query: Option<&str>,
    ) -> Option<tauri::async_runtime::JoinHandle<serde_json::Result<String>>> {
        let initial = self
            .initial
            .lock()
            .expect("initial browse mutex poisoned")
            .take()?;
        (source == SourceId::Music
            && snapshot.metadata == self.metadata
            && snapshot.stats == 0
            && sel.cat.is_empty()
            && sel.art.is_empty()
            && sel.alb.is_empty()
            && query.unwrap_or_default().is_empty())
        .then_some(initial)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataValues {
    arts: Vec<String>,
    albs: Vec<String>,
    cats: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackInfoView {
    id: u64,
    uri: String,
    local_path: Option<String>,
    source: SourceId,
    name: String,
    art: String,
    alb: String,
    cat: String,
    orig_cat: Option<String>,
    rating: Option<RatingView>,
    inherited_rating: Option<u8>,
    genres: Vec<String>,
    enabled: bool,
    play_count: u32,
    added_at: Option<u64>,
    last_played_at: Option<u64>,
    sources: retune_app::track_edits::LibrarySources,
    merged_sources: Vec<retune_app::track_edits::DecisionTrack>,
    latest_merge_at: Option<u64>,
}

impl TrackInfoView {
    fn from_track(
        library: &Library,
        track: &TrackRecord,
        membership: &crate::store::SpotifyLibraryState,
    ) -> Self {
        Self {
            enabled: track.enabled,
            play_count: track.play_count,
            added_at: track.added_at,
            last_played_at: track.last_played_at,
            sources: retune_app::track_edits::library_sources(library, membership, &track.uri),
            merged_sources: library
                .merge_sources(track.id)
                .into_iter()
                .map(|original| {
                    retune_app::track_edits::DecisionTrack::from_track(
                        library, membership, original,
                    )
                })
                .collect(),
            latest_merge_at: library.latest_merge_at(track.id),
            id: track.id.0,
            uri: track.uri.clone(),
            local_path: localfiles::path_from_file_uri(&track.uri)
                .ok()
                .map(|path| path.to_string_lossy().into_owned()),
            source: track.source,
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            cat: track.cat.clone(),
            orig_cat: track.orig_cat.clone(),
            rating: library.effective_rating(track).map(rating_view),
            inherited_rating: library
                .album_rating(&AlbumKey::of(track))
                .map(Rating::stars),
            genres: library
                .tracks()
                .iter()
                .filter(|candidate| candidate.source == track.source)
                .map(|candidate| candidate.cat.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TrackEditDto {
    name: Option<String>,
    art: Option<String>,
    alb: Option<String>,
    cat: Option<String>,
    /// Present = set (`stars: n`) or clear (`stars: null`) the explicit
    /// track rating in the same transaction; absent = leave it untouched.
    rating_change: Option<RatingChangeDto>,
}

#[derive(Deserialize)]
struct RatingChangeDto {
    stars: Option<u8>,
}

fn validate_track_edit(edit: &TrackEditDto) -> Result<(), String> {
    for (label, value) in [
        ("Track name", edit.name.as_deref()),
        ("Artist", edit.art.as_deref()),
        ("Album", edit.alb.as_deref()),
        ("Genre", edit.cat.as_deref()),
    ] {
        if let Some(value) = value {
            validate_metadata(label, value)?;
        }
    }
    Ok(())
}

fn validate_browse_input(sel: &SelectionDto, query: Option<&str>) -> Result<(), String> {
    for (label, values) in [
        ("Genre selection", sel.cat.as_slice()),
        ("Artist selection", sel.art.as_slice()),
        ("Album selection", sel.alb.as_slice()),
    ] {
        if values.len() > MAX_LIBRARY_SELECTION_ITEMS {
            return Err(format!("{label} has too many items."));
        }
        values
            .iter()
            .try_for_each(|value| validate_metadata(label, value))?;
    }
    if let Some(query) = query {
        validate_metadata("Search query", query)?;
    }
    Ok(())
}

fn collect_metadata_values(library: &Library) -> MetadataValues {
    let mut arts = BTreeSet::new();
    let mut albs = BTreeSet::new();
    let mut cats = BTreeSet::new();
    for track in library.tracks() {
        if !track.art.is_empty() {
            arts.insert(track.art.clone());
        }
        if !track.alb.is_empty() {
            albs.insert(track.alb.clone());
        }
        if !track.cat.is_empty() && track.cat != UNCATEGORIZED {
            cats.insert(track.cat.clone());
        }
    }
    let sort = |values: BTreeSet<String>| {
        let mut values = values.into_iter().collect::<Vec<_>>();
        values.sort_by_key(|value| value.to_lowercase());
        values
    };
    MetadataValues {
        arts: sort(arts),
        albs: sort(albs),
        cats: sort(cats),
    }
}

fn collect_genre_values(library: &Library) -> Vec<String> {
    let mut cats = library
        .tracks()
        .iter()
        .filter(|track| !track.cat.is_empty() && track.cat != UNCATEGORIZED)
        .map(|track| track.cat.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    cats.sort_by_key(|value| value.to_lowercase());
    cats
}

fn rating_change(edit: &TrackEditDto) -> Result<Option<Option<Rating>>, String> {
    edit.rating_change
        .as_ref()
        .map(|change| {
            change
                .stars
                .map(|stars| {
                    Rating::new(stars).ok_or_else(|| format!("invalid star rating {stars}"))
                })
                .transpose()
        })
        .transpose()
}

fn apply_track_info(
    library: &mut Library,
    id: u64,
    edit: &TrackEditDto,
    rating_change: Option<Option<Rating>>,
) -> Result<(), String> {
    validate_track_edit(edit)?;
    library
        .edit(
            TrackId(id),
            TrackEdit {
                name: edit.name.clone(),
                art: edit.art.clone(),
                alb: edit.alb.clone(),
                cat: edit.cat.clone(),
            },
        )
        .map_err(|error| error.to_string())?;
    if let Some(rating) = rating_change {
        library
            .set_track_rating(TrackId(id), rating)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn apply_track_infos(
    library: &mut Library,
    ids: &[u64],
    edit: &TrackEditDto,
) -> Result<(), String> {
    validate_track_ids(ids)?;
    validate_track_edit(edit)?;
    if ids.is_empty() {
        return Err("at least one track id is required".into());
    }
    let rating_change = rating_change(edit)?;
    let ids = ids.iter().copied().map(TrackId).collect::<Vec<_>>();
    library
        .edit_all(
            &ids,
            &TrackEdit {
                name: edit.name.clone(),
                art: edit.art.clone(),
                alb: edit.alb.clone(),
                cat: edit.cat.clone(),
            },
            rating_change,
        )
        .map_err(|error| error.to_string())
}

fn run_local_import(
    app: &tauri::AppHandle,
    paths: &[PathBuf],
) -> Result<localfiles::ImportSummary, String> {
    let state = app.state::<AppState>();
    let summary = prepare_and_commit_import(&state.library, || localfiles::prepare_paths(paths))?;
    for failure in &summary.failed {
        log::warn!(
            "local import failed for {}: {}",
            failure.path,
            failure.reason
        );
    }
    crate::emit_main(app, "library-changed", ()).map_err(|error| error.to_string())?;
    if let Some(error) = format_import_failures(&summary) {
        crate::emit_main_event(app, crate::main_events::MainEvent::OperationError(error))
            .map_err(|error| error.to_string())?;
    }
    crate::emit_main_event(
        app,
        crate::main_events::MainEvent::LocalImportComplete(summary.clone()),
    )
    .map_err(|error| error.to_string())?;
    Ok(summary)
}

fn prepare_and_commit_import(
    library: &crate::library_state::LibraryState,
    prepare: impl FnOnce() -> localfiles::PreparedImport,
) -> Result<localfiles::ImportSummary, String> {
    let prepared = prepare();
    library.mutate(move |library| Ok(localfiles::commit_prepared(library, prepared)))
}

pub(super) fn launch_local_import(app: tauri::AppHandle, paths: Vec<PathBuf>) {
    let Some(_claim) =
        LocalImportClaim::acquire(Arc::clone(&app.state::<AppState>().local_import_active))
    else {
        notify_error(&app, "A local import is already running.".into());
        return;
    };
    let _ = crate::emit_main(&app, "local-import-started", ());
    drop(tauri::async_runtime::spawn_blocking(move || {
        let _claim = _claim;
        if let Err(error) = run_local_import(&app, &paths) {
            notify_error(&app, error);
            let _ = crate::emit_main(&app, "local-import-failed", ());
        }
    }));
}

struct LocalImportClaim(Arc<AtomicBool>);

impl LocalImportClaim {
    fn acquire(active: Arc<AtomicBool>) -> Option<Self> {
        active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then_some(Self(active))
    }
}

impl Drop for LocalImportClaim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn format_import_failures(summary: &localfiles::ImportSummary) -> Option<String> {
    if summary.failure_count == 0 {
        return None;
    }
    let mut lines = summary
        .failed
        .iter()
        .take(5)
        .map(|failure| format!("{} — {}", failure.path, failure.reason))
        .collect::<Vec<_>>();
    if summary.failure_count > lines.len() {
        lines.push(format!("+ {} more", summary.failure_count - lines.len()));
    }
    Some(format!(
        "Some files could not be imported:\n{}",
        lines.join("\n")
    ))
}

#[cfg(test)]
fn browse_json(
    snapshot: retune_app::library::BrowseSnapshot,
    revisions: &Mutex<BrowseSession>,
    source: SourceId,
    sel: SelectionDto,
    query: Option<String>,
    known_revision: Option<u64>,
    known_stats: Option<u64>,
) -> serde_json::Result<String> {
    serde_json::to_string(&project_browse(
        &snapshot,
        revisions,
        source,
        sel,
        query,
        known_revision,
        known_stats,
    ))
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum BrowseSelection {
    Explicit(SelectionDto),
    Saved(u64),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum NavigationRequest {
    Enabled(bool),
    Refresh(TrackSelection),
    #[serde(rename_all = "camelCase")]
    Ordered {
        display_revision: u64,
        selection: Option<TrackSelection>,
    },
}

#[tauri::command]
pub(super) async fn set_library_display_order(
    app: tauri::AppHandle,
    revision: u64,
    stats: Option<u64>,
    positions: Vec<u32>,
) -> Option<u64> {
    app.state::<BrowseRevision>()
        .application
        .set_display_order(revision, stats, positions)
}

#[tauri::command]
pub(super) async fn browse(
    app: tauri::AppHandle,
    source: SourceId,
    sel: BrowseSelection,
    query: Option<String>,
    known_revision: Option<u64>,
    known_stats: Option<u64>,
    navigate: Option<NavigationRequest>,
) -> Result<tauri::ipc::Response, String> {
    let (navigate, tracks, display_revision) = match navigate {
        Some(NavigationRequest::Ordered {
            display_revision,
            selection,
        }) => (true, selection, Some(display_revision)),
        Some(NavigationRequest::Refresh(selection)) => (true, Some(selection), None),
        Some(NavigationRequest::Enabled(value)) => (value, None, None),
        None => (false, None, None),
    };
    if tracks
        .as_ref()
        .is_some_and(|selection| selection.ids.len() > 256)
    {
        return Err("Too many selected rows for refresh".into());
    }
    let explicit = match &sel {
        BrowseSelection::Explicit(value) => Some(value),
        BrowseSelection::Saved(_) if navigate => None,
        BrowseSelection::Saved(_) => return Err("Expected explicit filters".into()),
    };
    validate_browse_input(
        explicit.unwrap_or(&SelectionDto::default()),
        query.as_deref(),
    )?;
    let snapshot = app.state::<AppState>().library.browse_snapshot(known_stats);
    let initial = explicit.and_then(|value| {
        app.state::<BrowseRevision>()
            .take_initial(&snapshot, source, value, query.as_deref())
    });
    if let Some(worker) = initial {
        if let (None, Ok(Ok(json))) = (&tracks, worker.await) {
            return Ok(tauri::ipc::Response::new(json));
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let revisions = app.state::<BrowseRevision>();
        let application = &revisions.application;
        let request = BrowseRequest {
            source,
            query,
            known_revision,
            known_stats,
        };
        let reply = match (navigate, sel) {
            (false, BrowseSelection::Explicit(filters)) => {
                application.inspect(&snapshot, request, filters)
            }
            (false, BrowseSelection::Saved(_)) => return Err("Expected explicit filters".into()),
            (true, selection) => {
                let target = match selection {
                    BrowseSelection::Explicit(filters) => NavigationTarget::Explicit(filters),
                    BrowseSelection::Saved(token) => NavigationTarget::Saved(token),
                };
                let Ok(reply) =
                    application.navigate(&snapshot, request, target, tracks, display_revision)
                else {
                    return Ok(tauri::ipc::Response::new(
                        r#"{"historyMiss":true}"#.to_owned(),
                    ));
                };
                reply
            }
        };
        let json = serde_json::to_string(&reply);
        json.map(tauri::ipc::Response::new)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn metadata_values(app: tauri::AppHandle) -> Result<MetadataValues, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        project_library(&state.library, collect_metadata_values)
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn genre_values(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        project_library(&state.library, collect_genre_values)
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) async fn click_track_star(
    app: tauri::AppHandle,
    id: u64,
    stars: u8,
) -> Result<(), String> {
    let rating = Rating::new(stars).ok_or_else(|| "rating must be 1 through 5".to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .library
            .click_track_star(TrackId(id), rating)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn set_track_enabled(
    app: tauri::AppHandle,
    id: u64,
    enabled: bool,
) -> Result<(), String> {
    let mutation_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        mutation_app
            .state::<AppState>()
            .library
            .set_track_enabled(TrackId(id), enabled)
    })
    .await
    .map_err(|error| error.to_string())??;
    let state = app.state::<AppState>();
    if !enabled {
        state.playback.exclude_track(id).await;
    }
    Ok(())
}

#[tauri::command]
pub(super) async fn set_album_rating(
    app: tauri::AppHandle,
    source: SourceId,
    art: String,
    alb: String,
    stars: Option<u8>,
) -> Result<(), String> {
    validate_metadata("Artist", &art)?;
    validate_metadata("Album", &alb)?;
    let rating = stars
        .map(|stars| Rating::new(stars).ok_or_else(|| "rating must be 1 through 5".to_string()))
        .transpose()?;
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .library
            .set_album_rating(AlbumKey { source, art, alb }, rating)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn get_track(app: tauri::AppHandle, id: u64) -> Result<TrackInfoView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let membership = state.spotify_membership.published();
        let library = state.library.read_snapshot();
        let track = library
            .get(TrackId(id))
            .ok_or_else(|| format!("unknown track id {id}"))?;
        Ok(TrackInfoView::from_track(
            &library,
            track,
            &membership.state,
        ))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn edit_track(
    app: tauri::AppHandle,
    id: u64,
    edit: TrackEditDto,
) -> Result<(), String> {
    validate_track_edit(&edit)?;
    let rating_change = rating_change(&edit)?;
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .library
            .edit_tracks(|library| apply_track_info(library, id, &edit, rating_change))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(super) async fn set_track_infos(
    app: tauri::AppHandle,
    ids: Vec<u64>,
    edit: TrackEditDto,
) -> Result<(), String> {
    validate_track_ids(&ids)?;
    validate_track_edit(&edit)?;
    let mutation_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        mutation_app
            .state::<AppState>()
            .library
            .edit_tracks(|library| apply_track_infos(library, &ids, &edit))
    })
    .await
    .map_err(|error| error.to_string())??;
    crate::emit_main(&app, "library-changed", ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use retune_core::model::NewTrack;

    use crate::{
        fixture,
        library_state::LibraryState,
        store::{FsOverlayStore, OverlayStore},
    };

    use super::*;

    #[test]
    #[ignore = "release benchmark on a temporary library"]
    fn audit_get_info_saves() {
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            art: "Artist".into(),
            alb: format!("Album {}", i / 10),
            cat: "Rock".into(),
            ..Default::default()
        }));
        let dir = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(dir.path());
        store.save(&library).unwrap();
        let state = LibraryState::new(library, store.clone());
        for count in [1, 100, 1000, 10000] {
            let ids = state
                .read_snapshot()
                .tracks()
                .iter()
                .skip(25000)
                .take(count)
                .map(|t| t.id.0)
                .collect::<Vec<_>>();
            let mut times = Vec::new();
            for i in 0..5 {
                let edit = TrackEditDto {
                    alb: Some(format!("Edited {count} {i}")),
                    rating_change: Some(RatingChangeDto {
                        stars: (i % 2 == 0).then_some(4),
                    }),
                    ..Default::default()
                };
                let start = std::time::Instant::now();
                if count == 1 {
                    state
                        .edit_tracks(|lib| {
                            apply_track_info(lib, ids[0], &edit, rating_change(&edit)?)
                        })
                        .unwrap();
                } else {
                    state
                        .edit_tracks(|lib| apply_track_infos(lib, &ids, &edit))
                        .unwrap();
                }
                times.push(start.elapsed());
            }
            times.sort();
            eprintln!("INFO {count} {:?}", times[2]);
            assert_eq!(store.load().unwrap().unwrap(), state.snapshot());
        }
    }

    #[test]
    fn local_import_claim_is_single_flight_and_releases_on_drop() {
        let active = Arc::new(AtomicBool::new(false));
        let claim = LocalImportClaim::acquire(Arc::clone(&active)).unwrap();
        assert!(LocalImportClaim::acquire(Arc::clone(&active)).is_none());
        drop(claim);
        assert!(LocalImportClaim::acquire(active).is_some());
    }

    #[test]
    fn slow_import_preparation_does_not_block_reads_or_lose_a_concurrent_write() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(LibraryState::new(
            Library::new(),
            FsOverlayStore::new(directory.path()),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let worker = std::thread::spawn(move || {
            prepare_and_commit_import(&worker_state, || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                localfiles::prepare_paths(Vec::<PathBuf>::new())
            })
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        assert_eq!(state.lock().unwrap().tracks().len(), 0);
        state
            .mutate(|library| {
                library.add(metadata_track(
                    "spotify:track:concurrent",
                    "Rock",
                    "Artist",
                    "Album",
                ));
                Ok(())
            })
            .unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().imported, 0);
        assert_eq!(state.lock().unwrap().tracks().len(), 1);
    }

    #[test]
    fn delayed_projection_does_not_block_a_library_writer() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(LibraryState::new(
            Library::new(),
            FsOverlayStore::new(directory.path()),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let original = state.read_snapshot();
        let projection_state = Arc::clone(&state);
        let projection = std::thread::spawn(move || {
            project_library(&projection_state, |snapshot| {
                assert!(std::ptr::eq(snapshot, original.as_ref()));
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                assert!(snapshot.tracks().is_empty());
            });
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        let (writer_done_tx, writer_done_rx) = mpsc::channel();
        let writer_state = Arc::clone(&state);
        let writer = std::thread::spawn(move || {
            writer_state
                .mutate(|library| {
                    library.add(metadata_track(
                        "spotify:track:writer",
                        "Rock",
                        "Artist",
                        "Album",
                    ));
                    Ok(())
                })
                .unwrap();
            writer_done_tx.send(()).unwrap();
        });
        writer_done_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("a delayed projection must not retain the library guard");

        release_tx.send(()).unwrap();
        writer.join().unwrap();
        projection.join().unwrap();
        assert_eq!(state.snapshot().tracks().len(), 1);
    }

    fn metadata_track(uri: &str, cat: &str, art: &str, alb: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            duration: Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    fn track_view_derives_local_state_from_uri() {
        let mut library = Library::new();
        let local = library.add(metadata_track(
            "file:///tmp/song.mp3",
            "Genre",
            "Artist",
            "Album",
        ));
        let spotify = library.add(metadata_track(
            "spotify:track:track",
            "Genre",
            "Artist",
            "Album",
        ));

        assert!(TrackView::from_track(library.get(local).unwrap(), None).is_local);
        assert!(!TrackView::from_track(library.get(spotify).unwrap(), None).is_local);
    }

    #[tokio::test]
    async fn startup_reply_matches_live_browse_once_and_rejects_intervening_writes() {
        let directory = tempfile::tempdir().unwrap();
        let state = LibraryState::new(fixture::library(), FsOverlayStore::new(directory.path()));
        let source = SourceId::Music;
        let empty = SelectionDto::default();
        let revisions = BrowseRevision::startup(&state);
        let snapshot = state.browse_snapshot(None);
        let task = revisions
            .take_initial(&snapshot, source, &empty, None)
            .unwrap();
        assert!(revisions
            .take_initial(&snapshot, source, &empty, None)
            .is_none());
        let live = serde_json::to_string(&revisions.application.inspect(
            &snapshot,
            BrowseRequest {
                source,
                query: None,
                known_revision: None,
                known_stats: None,
            },
            SelectionDto::default(),
        ))
        .unwrap();
        assert_eq!(task.await.unwrap().unwrap(), live);

        let filtered = BrowseRevision::startup(&state);
        assert!(filtered
            .take_initial(&state.browse_snapshot(None), source, &empty, Some("q"))
            .is_none());
        assert!(filtered.initial.lock().unwrap().is_none());
        let played = BrowseRevision::startup(&state);
        let edited = BrowseRevision::startup(&state);
        let library = state.read_snapshot();
        let track = &library.tracks()[0];
        state.record_play(&track.uri, 123).unwrap();
        assert!(played
            .take_initial(&state.browse_snapshot(None), source, &empty, None)
            .is_none());
        state
            .mutate(|lib| {
                lib.set_track_enabled(track.id, !track.enabled).unwrap();
                Ok(())
            })
            .unwrap();
        assert!(edited
            .take_initial(&state.browse_snapshot(None), source, &empty, None)
            .is_none());
    }

    #[test]
    fn album_updates_respect_artist_source_and_explicit_overrides() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let first = library.add(metadata_track("one", "Rock", "Queen", "Live"));
        let second = library.add(metadata_track("two", "Rock", "Queen", "Live"));
        library.add(metadata_track("three", "Jazz", "Ella", "Live"));
        library.add(NewTrack {
            source: SourceId::Podcasts,
            ..metadata_track("four", "Rock", "Queen", "Live")
        });
        library.set_track_rating(first, Rating::new(5)).unwrap();
        let key = AlbumKey::of(library.get(first).unwrap());
        let state = LibraryState::new(library, FsOverlayStore::new(directory.path()));
        let versions = Mutex::new(BrowseSession::default());
        let browse = |stats| -> serde_json::Value {
            let sel = SelectionDto {
                art: vec!["Queen".into()],
                alb: vec!["Live".into()],
                ..Default::default()
            };
            serde_json::from_str(
                &browse_json(
                    state.browse_snapshot(Some(stats)),
                    &versions,
                    SourceId::Music,
                    sel,
                    None,
                    Some(1),
                    Some(stats),
                )
                .unwrap(),
            )
            .unwrap()
        };
        state.set_album_rating(key.clone(), Rating::new(3)).unwrap();
        let rated = browse(0);
        assert_eq!(rated["albumRating"], 3);
        assert_eq!(
            rated["overlay"]["tracks"],
            serde_json::json!([[second.0,true,{"stars":3,"explicit":false}]])
        );
        assert!(rated["counts"].get("overlayEdits").is_none());
        assert!(rated["facets"].get("arts").is_none());
        assert_eq!(rated["facets"]["albs"], serde_json::json!(["Live"]));
        assert_eq!(rated["overlay"]["overlayEdits"], 2);
        state.set_album_rating(key.clone(), None).unwrap();
        let cleared = browse(1);
        assert!(cleared["albumRating"].is_null());
        assert_eq!(
            cleared["overlay"]["tracks"],
            serde_json::json!([[second.0, true, null]])
        );
        state
            .edit_tracks(|lib| {
                lib.set_track_rating(second, Rating::new(2))
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        state.set_album_rating(key, Rating::new(4)).unwrap();
        let masked = browse(3);
        assert_eq!(masked["albumRating"], 4);
        assert_eq!(masked["overlay"]["tracks"], serde_json::json!([]));
        assert_eq!(masked["overlay"]["overlayEdits"], 3);
    }

    #[test]
    fn toggling_inclusion_patches_the_current_value_and_skips_no_ops() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let id = library.add(metadata_track("file:///song", "Rock", "Queen", "Debut"));
        let state = LibraryState::new(library, FsOverlayStore::new(directory.path()));
        let versions = Mutex::new(BrowseSession::default());
        let set_enabled = |enabled| {
            state
                .edit_tracks(|lib| {
                    lib.set_track_enabled(id, enabled)
                        .map_err(|e| e.to_string())
                })
                .unwrap()
        };
        let browse = |stats| -> serde_json::Value {
            serde_json::from_str(
                &browse_json(
                    state.browse_snapshot(Some(stats)),
                    &versions,
                    SourceId::Music,
                    SelectionDto::default(),
                    None,
                    Some(1),
                    Some(stats),
                )
                .unwrap(),
            )
            .unwrap()
        };
        set_enabled(false);
        set_enabled(false);
        let disabled = browse(0);
        assert_eq!(disabled["statsRevision"], 1);
        assert_eq!(
            disabled["overlay"]["tracks"],
            serde_json::json!([[id.0, false, null]])
        );
        assert_eq!(disabled["overlay"]["overlayEdits"], 1);
        set_enabled(true);
        let restored = browse(0);
        assert_eq!(restored["revision"], 1);
        assert_eq!(
            restored["overlay"]["tracks"],
            serde_json::json!([[id.0, true, null]])
        );
        assert_eq!(restored["overlay"]["overlayEdits"], 0);
    }

    #[test]
    fn rating_only_edits_keep_searches_but_changed_text_requires_rows() {
        let directory = tempfile::tempdir().unwrap();
        let mut library = Library::new();
        let id = library.add(metadata_track("file:///one", "Rock", "Queen", "Debut"));
        let other = library.add(metadata_track("file:///two", "Jazz", "Ella", "Live"));
        let state = LibraryState::new(library, FsOverlayStore::new(directory.path()));
        let versions = Mutex::new(BrowseSession::default());
        let browse = |stats, query: &str| -> serde_json::Value {
            serde_json::from_str(
                &browse_json(
                    state.browse_snapshot(Some(stats)),
                    &versions,
                    SourceId::Music,
                    SelectionDto::default(),
                    Some(query.into()),
                    Some(1),
                    Some(stats),
                )
                .unwrap(),
            )
            .unwrap()
        };
        browse(0, "ell");
        let candidates = versions.lock().unwrap().candidates(1, "ell").unwrap();
        state
            .edit_tracks(|lib| {
                lib.click_track_star(id, Rating::new(4).unwrap())
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        state.record_play("file:///one", 123).unwrap();
        let result = browse(0, "ella");
        assert_eq!(result["matchingIds"], serde_json::json!([other.0]));
        assert_eq!(
            result["overlay"]["tracks"],
            serde_json::json!([[id.0,true,{"stars":4,"explicit":true}]])
        );
        assert_eq!(result["overlay"]["overlayEdits"], 1);
        assert_eq!(result["playUpdates"], serde_json::json!([[id.0, 1, 123]]));
        // Get Info sends existing metadata along with the rating.
        let mut edit = TrackEditDto {
            name: None,
            art: Some("Queen".into()),
            alb: None,
            cat: None,
            rating_change: Some(RatingChangeDto { stars: None }),
        };
        state
            .edit_tracks(|lib| {
                apply_track_infos(
                    lib,
                    &[id.0, other.0],
                    &TrackEditDto {
                        name: None,
                        art: None,
                        alb: None,
                        cat: None,
                        rating_change: Some(RatingChangeDto { stars: Some(5) }),
                    },
                )
            })
            .unwrap();
        assert_eq!(browse(2, "ella")["overlay"]["overlayEdits"], 2);
        state
            .edit_tracks(|lib| apply_track_info(lib, id.0, &edit, rating_change(&edit)?))
            .unwrap();
        assert_eq!(
            browse(3, "ella")["overlay"]["tracks"],
            serde_json::json!([[id.0, true, null]])
        );
        assert!(Arc::ptr_eq(
            &candidates,
            &versions.lock().unwrap().candidates(1, "ell").unwrap()
        ));
        edit.art = Some("Ella".into());
        state
            .edit_tracks(|lib| apply_track_info(lib, id.0, &edit, rating_change(&edit)?))
            .unwrap();
        let changed = browse(4, "ella");
        assert_ne!(changed["revision"], 1);
        assert_eq!(changed["tracks"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn plays_keep_search_candidates_and_patch_hidden_rows_until_a_metadata_edit() {
        let directory = tempfile::tempdir().unwrap();
        let library = fixture::library();
        let first = &library.tracks()[0];
        let (id, uri, count) = (first.id, first.uri.clone(), first.play_count);
        let other = library
            .tracks()
            .iter()
            .find(|t| t.source != SourceId::Music)
            .unwrap()
            .uri
            .clone();
        let state = LibraryState::new(library, FsOverlayStore::new(directory.path()));
        let versions = Mutex::new(BrowseSession::default());
        let browse = |revision, stats, query: &str, cat: Vec<String>| -> serde_json::Value {
            let json = browse_json(
                state.browse_snapshot(stats),
                &versions,
                SourceId::Music,
                SelectionDto {
                    cat,
                    art: vec![],
                    alb: vec![],
                },
                Some(query.to_owned()),
                revision,
                stats,
            )
            .unwrap();
            serde_json::from_str(&json).unwrap()
        };
        let full = browse(None, None, "", vec![]);
        let revision = full["revision"].as_u64().unwrap();
        assert_eq!(full["statsRevision"], 0);
        let hits = browse(Some(revision), Some(0), "queen", vec![]);
        assert!(hits["matchingIds"].is_array());
        let prior = versions
            .lock()
            .unwrap()
            .candidates(revision, "queen")
            .unwrap();
        let old = state.read_snapshot();
        state.record_play(&uri, 200).unwrap();
        state.record_play(&uri, 100).unwrap();
        state.record_play(&other, 300).unwrap();
        assert_eq!(old.get(id).unwrap().play_count, count);
        let narrowed = browse(Some(revision), Some(0), "queens", vec![]);
        assert_eq!(narrowed["revision"], revision);
        assert_eq!(narrowed["statsRevision"], 3);
        assert_eq!(
            narrowed["playUpdates"],
            serde_json::json!([[id.0, count + 2, 200]])
        );
        assert!(Arc::ptr_eq(
            &prior,
            &versions
                .lock()
                .unwrap()
                .candidates(revision, "queen")
                .unwrap()
        ));
        let facet = browse(Some(revision), Some(2), "", vec!["Rock".into()]);
        assert!(facet["trackIds"].is_array());
        assert_eq!(facet["playUpdates"], serde_json::json!([]));
        let caught_up = browse(Some(revision), Some(3), "", vec![]);
        assert!(caught_up.get("playUpdates").is_none());
        assert!(caught_up["matchingIds"].is_null());
        assert!(browse(Some(revision), Some(4), "", vec![])["tracks"].is_array());
        state
            .mutate(|lib| {
                lib.edit(
                    id,
                    TrackEdit {
                        name: Some("Queens reunited".into()),
                        ..Default::default()
                    },
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let edited = browse(Some(revision), Some(3), "queens", vec![]);
        assert_ne!(edited["revision"], revision);
        assert_eq!(edited["statsRevision"], 0);
        assert!(edited["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row[0] == id.0));
        assert!(versions
            .lock()
            .unwrap()
            .candidates(edited["revision"].as_u64().unwrap(), "queen")
            .is_none());
    }

    #[test]
    fn browse_only_reuses_rows_for_an_exact_revision_match() {
        let library = fixture::library();
        let response = |known, navigation| {
            let selection = SelectionDto {
                cat: vec!["Rock".into()],
                art: vec![],
                alb: vec![],
            };
            serde_json::to_value(browse_view(
                &library,
                SourceId::Music,
                selection,
                None,
                7,
                known,
                navigation,
            ))
            .unwrap()
        };
        let indexes = BrowseIndexes::default();
        let full = response(None, None);
        assert_eq!(full, response(Some(6), Some(&indexes)));
        assert!(indexes.navigation.get().unwrap().is_some());
        let ids = response(Some(7), Some(&indexes));
        assert_eq!(
            ids,
            response(
                Some(7),
                Some(&BrowseIndexes {
                    navigation: Arc::new(OnceLock::from(None)),
                    ..Default::default()
                })
            )
        );
        assert!(ids.get("tracks").is_none());
        assert!(ids["facets"].get("cats").is_none());
        for key in ["arts", "albs"] {
            assert_eq!(ids["facets"][key], full["facets"][key]);
        }
        assert!(ids["counts"].get("perSource").is_none());
        for key in ["tracks", "totalSecs"] {
            assert_eq!(ids["counts"][key], full["counts"][key]);
        }
        let expected: Vec<_> = full["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| &row[0])
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(ids["trackIds"], serde_json::json!(expected));
    }

    #[test]
    fn filtered_search_reuses_warm_text_without_forcing_a_cold_build() {
        let mut library = Library::new();
        library.add(metadata_track("one", "Rock", "Été", "Live"));
        library.add(metadata_track("two", "Jazz", "Été", "Studio"));
        let indexes = BrowseIndexes::default();
        let project = |query: &str, cache| {
            let sel = SelectionDto {
                cat: vec!["Rock".into()],
                ..Default::default()
            };
            serde_json::to_value(browse_view(
                &library,
                SourceId::Music,
                sel,
                Some(query.into()),
                1,
                Some(1),
                cache,
            ))
            .unwrap()
        };
        let expected = project("ÉTÉ", None);
        assert_eq!(expected["trackIds"].as_array().unwrap().len(), 1);
        assert_eq!(project("ÉTÉ", Some(&indexes)), expected);
        assert!(indexes.search.get().is_none());
        indexes
            .search
            .get_or_init(|| SearchIndex::build(&library, 1024));
        for query in ["ÉTÉ", "Studio", "é\0live", ""] {
            assert_eq!(project(query, Some(&indexes)), project(query, None));
        }
    }

    #[test]
    fn query_matches_agree_with_full_browse_including_zero_and_all() {
        let library = fixture::library();
        for source in [SourceId::Music, SourceId::Podcasts, SourceId::Audiobooks] {
            for query in ["", "  ROCK ", "bohemian", "no such recording"] {
                let selection = SelectionDto {
                    cat: vec![],
                    art: vec![],
                    alb: vec![],
                };
                let full = browse_view(
                    &library,
                    source,
                    selection,
                    Some(query.into()),
                    1,
                    None,
                    None,
                );
                let hits = query_matches(&library, source, query, 1, &Mutex::default());
                assert_eq!(
                    hits.total_secs,
                    hits.matching_ids.as_ref().map(|_| full.counts.total_secs)
                );
                let BrowseTracks::Tracks(rows) = full.tracks else {
                    panic!("expected full rows")
                };
                if query.is_empty() {
                    assert!(hits.matching_ids.is_none());
                }
                let mut actual = hits.matching_ids.unwrap_or_else(|| {
                    library
                        .tracks()
                        .iter()
                        .filter(|track| track.source == source)
                        .map(|track| track.id.0)
                        .collect()
                });
                let mut expected: Vec<_> = rows.iter().map(|row| row.id).collect();
                actual.sort_unstable();
                expected.sort_unstable();
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn browse_repeats_only_identical_adjacent_facets() {
        let mut library = Library::new();
        for (uri, genre) in [("a", "Rock"), ("b", "Rock"), ("c", "rock")] {
            library.add(metadata_track(uri, genre, "Artist", "Album"));
        }
        let view = browse_view(
            &library,
            SourceId::Music,
            SelectionDto {
                cat: vec![],
                art: vec![],
                alb: vec![],
            },
            None,
            1,
            None,
            None,
        );
        let value = serde_json::to_value(view).unwrap();
        let rows = value["tracks"].as_array().unwrap();
        assert_eq!(
            &rows[0].as_array().unwrap()[3..6],
            &["Artist", "Album", "Rock"]
        );
        assert_eq!(
            &rows[1].as_array().unwrap()[3..6],
            &[const { serde_json::Value::Null }; 3]
        );
        assert_eq!(rows[2][3], serde_json::Value::Null);
        assert_eq!(rows[2][4], serde_json::Value::Null);
        assert_eq!(rows[2][5], "rock");
    }

    #[test]
    fn browse_row_matches_the_gateway_fixture() {
        let row = TrackView {
            id: 42,
            uri: "file:///M%C3%BAsica/song.flac",
            name: r#"Song "A" 🎵"#,
            art: Some("Björk"),
            alb: Some("Debut"),
            cat: Some("Rock"),
            disc_no: Some(2),
            track_no: Some(7),
            duration_secs: 231,
            enabled: false,
            play_count: 19,
            last_played_at: Some(1700000123),
            added_at: Some(1600000000),
            release_date: Some("1993-07-05"),
            kind: Some("FLAC"),
            bitrate_kbps: Some(940),
            overridden: true,
            is_local: true,
            rating: Some(RatingView {
                stars: 4,
                explicit: false,
            }),
        };
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../../test/fixtures/browse-row.json")).unwrap();
        assert_eq!(serde_json::to_value(row).unwrap(), expected);
    }

    #[test]
    fn track_view_exposes_metadata_fields() {
        let mut library = Library::new();
        let id = library.add(metadata_track(
            "spotify:track:track",
            "Genre",
            "Artist",
            "Album",
        ));
        library.merge_history_absolute("spotify:track:track", Some(4), Some(100), Some(123));
        library
            .fill_missing_metadata(id, None, Some("Spotify".into()), None)
            .unwrap();
        let view = TrackView::from_track(library.get(id).unwrap(), None);

        assert_eq!((view.play_count, view.last_played_at), (4, Some(123)));
        assert_eq!(view.added_at, Some(100));
        assert_eq!(view.kind, Some("Spotify"));
        assert_eq!(view.bitrate_kbps, None);
    }

    #[test]
    fn track_info_view_decodes_only_local_file_paths() {
        let mut library = Library::new();
        let local_path = std::env::temp_dir().join("Rétune song.mp3");
        let local = library.add(metadata_track(
            &localfiles::file_uri(&local_path),
            "Genre",
            "Artist",
            "Album",
        ));
        let spotify = library.add(metadata_track(
            "spotify:track:track",
            "Genre",
            "Artist",
            "Album",
        ));

        assert_eq!(
            TrackInfoView::from_track(&library, library.get(local).unwrap(), &Default::default())
                .local_path,
            Some(local_path.to_string_lossy().into_owned())
        );
        assert_eq!(
            TrackInfoView::from_track(&library, library.get(spotify).unwrap(), &Default::default())
                .local_path,
            None
        );
    }

    #[test]
    fn import_failure_message_is_bounded() {
        let failures = (1..=7)
            .map(|index| localfiles::FailedImport {
                path: format!("file-{index}"),
                reason: "bad".into(),
            })
            .collect::<Vec<_>>();

        let summary = localfiles::ImportSummary {
            failure_count: failures.len(),
            failed: failures,
            ..localfiles::ImportSummary::default()
        };
        let message = format_import_failures(&summary).unwrap();
        assert!(message.contains("file-1 — bad"));
        assert!(message.contains("file-5 — bad"));
        assert!(!message.contains("file-6 — bad"));
        assert!(message.ends_with("+ 2 more"));
        assert_eq!(
            format_import_failures(&localfiles::ImportSummary::default()),
            None
        );
    }

    #[test]
    fn metadata_values_are_distinct_sorted_and_categorized() {
        let mut library = Library::new();
        library.add(metadata_track("one", "rock", "zebra", "Yellow"));
        library.add(metadata_track("two", "Jazz", "Alpha", "beta"));
        library.add(metadata_track("three", UNCATEGORIZED, "Alpha", "Yellow"));
        library.add(metadata_track("empty", "", "", ""));

        let values = collect_metadata_values(&library);

        assert_eq!(values.arts, ["Alpha", "zebra"]);
        assert_eq!(values.albs, ["beta", "Yellow"]);
        assert_eq!(values.cats, ["Jazz", "rock"]);
        assert_eq!(collect_genre_values(&library), values.cats);
    }

    #[test]
    #[ignore = "type-ahead audit; run with --release --ignored --nocapture"]
    fn audit_typeahead_browse_costs() {
        use std::{hint::black_box, time::Instant};
        for size in [10_000, 50_000] {
            let mut library = Library::new();
            library.add_all((0..size).map(|index| NewTrack {
                name: format!("Track {index}"),
                ..metadata_track(
                    &format!("spotify:track:{index}"),
                    "Rock",
                    &format!("Artist {}", index % 500),
                    &format!("Album {}", index % 5000),
                )
            }));
            let directory = tempfile::tempdir().unwrap();
            let state = LibraryState::new(library, FsOverlayStore::new(directory.path()));
            for (query, expected) in [
                ("", size),
                ("track", size),
                ("track 9876", 1),
                ("missing-match", 0),
            ] {
                let mut samples = Vec::new();
                for iteration in 0..6 {
                    let start = Instant::now();
                    project_library(&state, |snapshot| {
                        let result = browse_view(
                            snapshot,
                            SourceId::Music,
                            SelectionDto {
                                cat: vec![],
                                art: vec![],
                                alb: vec![],
                            },
                            Some(query.into()),
                            1,
                            None,
                            None,
                        );
                        assert!(
                            matches!(&result.tracks, BrowseTracks::Tracks(rows) if rows.len() == expected)
                        );
                        black_box(result);
                    });
                    if iteration > 0 {
                        samples.push(start.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                samples.sort_by(f64::total_cmp);
                println!("TYPEAHEAD browse rows={size} query={query:?} median_ms={:.2} min={:.2} max={:.2}", samples[2], samples[0], samples[4]);
            }
        }
    }

    #[test]
    fn fixture_counts_cover_visible_tracks_and_global_overlay_edits() {
        let library = fixture::library();
        let selection = Selection::default();
        let all_tracks = browse::tracks(&library, SourceId::Music, &selection);
        let all = counts(&all_tracks, Some(library_totals(&library)));
        assert_eq!(all.tracks, 26);
        let all = all.totals.unwrap();
        assert_eq!(all.per_source.music, 26);
        assert_eq!(all.per_source.podcasts, 4);
        assert_eq!(all.per_source.audiobooks, 3);
        assert_eq!(all.overlay_edits, 5);

        let filtered_tracks = all_tracks
            .into_iter()
            .filter(|track| track.name.to_lowercase().contains("bohemian"))
            .collect::<Vec<_>>();
        let filtered = counts(&filtered_tracks, None);
        assert_eq!(filtered.tracks, 1);
    }

    #[test]
    fn batch_edit_applies_category_and_preserves_each_original() {
        let mut library = fixture::library();
        let ids = library
            .tracks()
            .iter()
            .take(2)
            .map(|track| track.id.0)
            .collect::<Vec<_>>();

        apply_track_infos(
            &mut library,
            &ids,
            &TrackEditDto {
                cat: Some("Personal".into()),
                ..TrackEditDto::default()
            },
        )
        .unwrap();

        for id in ids {
            let track = library.get(TrackId(id)).unwrap();
            assert_eq!(track.cat, "Personal");
            assert_eq!(track.orig_cat.as_deref(), Some("Rock"));
        }
    }

    #[test]
    fn batch_edit_without_rating_change_leaves_ratings_unchanged() {
        let mut library = fixture::library();
        let ids = library
            .tracks()
            .iter()
            .take(2)
            .map(|track| track.id.0)
            .collect::<Vec<_>>();
        library
            .set_track_rating(TrackId(ids[0]), Rating::new(2))
            .unwrap();
        library
            .set_track_rating(TrackId(ids[1]), Rating::new(5))
            .unwrap();

        apply_track_infos(
            &mut library,
            &ids,
            &TrackEditDto {
                art: Some("Various Artists".into()),
                ..TrackEditDto::default()
            },
        )
        .unwrap();

        assert_eq!(library.get(TrackId(ids[0])).unwrap().rating, Rating::new(2));
        assert_eq!(library.get(TrackId(ids[1])).unwrap().rating, Rating::new(5));
    }

    #[test]
    fn batch_edit_with_unknown_id_is_atomic() {
        let mut library = fixture::library();
        let before = library.clone();
        let known = library.tracks()[0].id.0;

        let error = apply_track_infos(
            &mut library,
            &[known, u64::MAX],
            &TrackEditDto {
                cat: Some("Personal".into()),
                ..TrackEditDto::default()
            },
        )
        .unwrap_err();

        assert!(error.contains(&u64::MAX.to_string()));
        assert_eq!(library, before);
    }

    #[test]
    fn batch_edit_rejects_empty_ids() {
        let mut library = fixture::library();
        let before = library.clone();

        assert!(apply_track_infos(&mut library, &[], &TrackEditDto::default()).is_err());
        assert_eq!(library, before);
    }

    #[test]
    fn library_edit_limits_accept_exact_and_reject_one_over_without_store_effects() {
        let directory = tempfile::tempdir().unwrap();
        let store = FsOverlayStore::new(directory.path());
        let mut initial = Library::new();
        let id = initial.add(metadata_track(
            "spotify:track:bounded",
            "Rock",
            "Artist",
            "Album",
        ));
        store.save(&initial).unwrap();
        let state = LibraryState::new(initial.clone(), FsOverlayStore::new(directory.path()));

        state
            .mutate(|library| {
                apply_track_infos(
                    library,
                    &vec![id.0; MAX_LIBRARY_BATCH_IDS],
                    &TrackEditDto {
                        name: Some("n".repeat(MAX_LIBRARY_METADATA_BYTES)),
                        ..TrackEditDto::default()
                    },
                )
            })
            .unwrap();
        assert_eq!(
            state.lock().unwrap().get(id).unwrap().name.len(),
            MAX_LIBRARY_METADATA_BYTES
        );
        let accepted = state.lock().unwrap().clone();

        for (ids, edit) in [
            (
                vec![id.0],
                TrackEditDto {
                    cat: Some("g".repeat(MAX_LIBRARY_METADATA_BYTES + 1)),
                    ..TrackEditDto::default()
                },
            ),
            (
                vec![id.0; MAX_LIBRARY_BATCH_IDS + 1],
                TrackEditDto {
                    cat: Some("Jazz".into()),
                    ..TrackEditDto::default()
                },
            ),
        ] {
            assert!(state
                .mutate(|library| apply_track_infos(library, &ids, &edit))
                .is_err());
            assert_eq!(*state.lock().unwrap(), accepted);
            assert_eq!(store.load().unwrap(), Some(accepted.clone()));
        }
    }

    #[test]
    fn album_rating_is_ambiguous_for_same_named_albums_by_different_artists() {
        let mut library = fixture::library();
        let fleetwood_track = library
            .tracks()
            .iter()
            .find(|track| track.art == "Fleetwood Mac")
            .expect("fixture has Fleetwood Mac")
            .id;
        library
            .edit(
                fleetwood_track,
                TrackEdit {
                    alb: Some("Hotel California".into()),
                    ..TrackEdit::default()
                },
            )
            .expect("fixture track exists");
        let mut selection = Selection::default();
        selection.select_alb(vec!["Hotel California".into()]);
        let tracks = browse::tracks(&library, SourceId::Music, &selection);

        assert_eq!(
            album_rating_view(&library, &selection, &tracks),
            (None, None, true)
        );
    }
}
