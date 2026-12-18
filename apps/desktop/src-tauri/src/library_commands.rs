use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use retune_core::{
    browse::{self, BrowseIndex, Selection},
    model::{
        AlbumKey, EffectiveRating, Library, Rating, SourceId, TrackEdit, TrackId, TrackRecord,
    },
    search::SearchIndex,
};
use retune_spotify::normalize::UNCATEGORIZED;
use serde::{Deserialize, Serialize};
use tauri::Manager;

use crate::{localfiles, notify_error, AppState};

const MAX_LIBRARY_METADATA_BYTES: usize = 4 * 1024;
const MAX_LIBRARY_BATCH_IDS: usize = 10_000;
const MAX_LIBRARY_SELECTION_ITEMS: usize = 1024;

pub(super) fn project_library<T>(
    library: &crate::library_state::LibraryState,
    project: impl FnOnce(&Library) -> T,
) -> T {
    let snapshot = library.read_snapshot();
    project(&snapshot)
}

#[derive(Default, Deserialize)]
pub(super) struct SelectionDto {
    #[serde(default)]
    cat: Vec<String>,
    #[serde(default)]
    art: Vec<String>,
    #[serde(default)]
    alb: Vec<String>,
}

#[derive(Default)]
pub(super) struct BrowseRevision {
    metadata: u64,
    source: Option<SourceId>,
    version: u64,
    searches: Vec<SearchCandidates>,
    indexes: BrowseIndexes,
    initial: Option<tauri::async_runtime::JoinHandle<serde_json::Result<String>>>,
}

#[derive(Clone, Default)]
struct BrowseIndexes {
    navigation: Arc<OnceLock<Option<BrowseIndex>>>,
    search: Arc<OnceLock<Option<SearchIndex>>>,
}

struct SearchCandidates {
    query: String,
    positions: Arc<Vec<usize>>,
}

impl BrowseRevision {
    // Reserve the initial music revision before exposing the state to commands.
    // The first browse consumes the worker, even if it needs a different view.
    pub(super) fn startup(library: &crate::library_state::LibraryState) -> Self {
        let mut revisions = Self::default();
        let snapshot = library.browse_snapshot(None);
        let revision = revisions.version_for(snapshot.metadata, SourceId::Music);
        let indexes = revisions.indexes.clone();
        revisions.initial = Some(tauri::async_runtime::spawn_blocking(move || {
            let view = browse_view(
                &snapshot.library,
                SourceId::Music,
                SelectionDto::default(),
                None,
                revision,
                None,
                Some(&indexes),
            );
            serde_json::to_string(&BrowseReply {
                view,
                stats_revision: snapshot.stats,
                play_updates: None,
                overlay: None,
            })
        }));
        revisions
    }

    fn take_initial(
        &mut self,
        snapshot: &crate::library_state::BrowseSnapshot,
        source: SourceId,
        sel: &SelectionDto,
        query: Option<&str>,
    ) -> Option<tauri::async_runtime::JoinHandle<serde_json::Result<String>>> {
        let initial = self.initial.take()?;
        (source == SourceId::Music
            && snapshot.metadata == self.metadata
            && snapshot.stats == 0
            && sel.cat.is_empty()
            && sel.art.is_empty()
            && sel.alb.is_empty()
            && query.unwrap_or_default().is_empty())
        .then_some(initial)
    }

    fn version_for(&mut self, metadata: u64, source: SourceId) -> u64 {
        if self.source != Some(source) || self.metadata != metadata {
            if self.metadata != metadata {
                self.indexes.search = Arc::default();
            }
            self.indexes.navigation = Arc::default();
            self.searches.clear();
            self.version += 1;
            self.metadata = metadata;
            self.source = Some(source);
        }
        self.version
    }

    pub(super) fn catalog_source(&self, revision: u64, metadata: u64) -> Option<SourceId> {
        self.source
            .filter(|_| self.version == revision && self.metadata == metadata)
    }

    pub(super) fn playback_index(
        &self,
        revision: u64,
        metadata: u64,
    ) -> Result<Arc<OnceLock<Option<BrowseIndex>>>, String> {
        if self.catalog_source(revision, metadata).is_none() {
            return Err("Library changed before playback. Select the track again.".into());
        }
        Ok(Arc::clone(&self.indexes.navigation))
    }

    fn candidates(&self, revision: u64, query: &str) -> Option<Arc<Vec<usize>>> {
        if self.version != revision {
            return None;
        }
        // Every hit must contain every substring of the normalized query.
        self.searches
            .iter()
            .filter(|entry| query.contains(&entry.query))
            .min_by_key(|entry| entry.positions.len())
            .map(|entry| Arc::clone(&entry.positions))
    }

    fn remember(&mut self, revision: u64, query: String, positions: Vec<usize>, limit: usize) {
        if self.version != revision {
            return;
        }
        // Bound both retained search text and total track positions. Entries are
        // newest first so backspacing can reuse a recent, broader result.
        self.searches.retain(|entry| entry.query != query);
        self.searches.insert(
            0,
            SearchCandidates {
                query,
                positions: Arc::new(positions),
            },
        );
        self.searches.truncate(8);
        let mut retained = 0;
        self.searches.retain(|entry| {
            retained += entry.positions.len();
            retained <= limit
        });
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum BrowseTracks<'a> {
    Tracks(Vec<TrackView<'a>>),
    TrackIds(Vec<u64>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowseView<'a> {
    facets: FacetsView,
    revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_revision: Option<u64>,
    #[serde(flatten)]
    tracks: BrowseTracks<'a>,
    album_rating: Option<u8>,
    album_rating_artist: Option<String>,
    album_rating_ambiguous: bool,
    counts: CountsView,
}

#[derive(Serialize)]
struct FacetsView {
    #[serde(skip_serializing_if = "Option::is_none")]
    cats: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    albs: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MetadataValues {
    arts: Vec<String>,
    albs: Vec<String>,
    cats: Vec<String>,
}

struct TrackView<'a> {
    id: u64,
    uri: &'a str,
    name: &'a str,
    art: Option<&'a str>,
    alb: Option<&'a str>,
    cat: Option<&'a str>,
    disc_no: Option<u32>,
    track_no: Option<u32>,
    duration_secs: u64,
    enabled: bool,
    play_count: u32,
    last_played_at: Option<u64>,
    added_at: Option<u64>,
    release_date: Option<&'a str>,
    kind: Option<&'a str>,
    bitrate_kbps: Option<u32>,
    overridden: bool,
    is_local: bool,
    rating: Option<RatingView>,
}

impl<'a> TrackView<'a> {
    fn from_track(track: &'a TrackRecord, rating: Option<EffectiveRating>) -> Self {
        Self {
            id: track.id.0,
            uri: &track.uri,
            name: &track.name,
            art: Some(&track.art),
            alb: Some(&track.alb),
            cat: Some(&track.cat),
            disc_no: track.disc_no,
            track_no: track.track_no,
            duration_secs: track.duration.as_secs(),
            enabled: track.enabled,
            play_count: track.play_count,
            last_played_at: track.last_played_at,
            added_at: track.added_at,
            release_date: track.release_date.as_deref(),
            kind: track.kind.as_deref(),
            bitrate_kbps: track.bitrate_kbps,
            overridden: track
                .orig_cat
                .as_ref()
                .is_some_and(|original| original != &track.cat),
            is_local: track.uri.starts_with("file:"),
            rating: rating.map(rating_view),
        }
    }
}

// The gateway restores named fields. Keep this order in sync with BrowseRow.
impl Serialize for TrackView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut row = serializer.serialize_tuple(19)?;
        row.serialize_element(&self.id)?;
        row.serialize_element(&self.uri)?;
        row.serialize_element(&self.name)?;
        row.serialize_element(&self.art)?;
        row.serialize_element(&self.alb)?;
        row.serialize_element(&self.cat)?;
        row.serialize_element(&self.disc_no)?;
        row.serialize_element(&self.track_no)?;
        row.serialize_element(&self.duration_secs)?;
        row.serialize_element(&self.enabled)?;
        row.serialize_element(&self.play_count)?;
        row.serialize_element(&self.last_played_at)?;
        row.serialize_element(&self.added_at)?;
        row.serialize_element(&self.release_date)?;
        row.serialize_element(&self.kind)?;
        row.serialize_element(&self.bitrate_kbps)?;
        row.serialize_element(&self.overridden)?;
        row.serialize_element(&self.is_local)?;
        row.serialize_element(&self.rating)?;
        row.end()
    }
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
    sources: crate::library_track_commands::LibrarySources,
    merged_sources: Vec<crate::library_track_commands::DecisionTrack>,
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
            sources: crate::library_track_commands::library_sources(
                library, membership, &track.uri,
            ),
            merged_sources: library
                .merge_sources(track.id)
                .into_iter()
                .map(|original| {
                    crate::library_track_commands::DecisionTrack::from_track(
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

pub(super) fn validate_metadata(label: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_LIBRARY_METADATA_BYTES {
        return Err(format!("{label} is too long."));
    }
    Ok(())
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

pub(super) fn validate_track_ids(ids: &[u64]) -> Result<(), String> {
    if ids.len() > MAX_LIBRARY_BATCH_IDS {
        return Err("Too many track IDs were supplied.".into());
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct RatingView {
    stars: u8,
    explicit: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CountsView {
    tracks: usize,
    total_secs: u64,
    #[serde(flatten)]
    totals: Option<LibraryTotals>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryTotals {
    overlay_edits: usize,
    per_source: PerSourceView,
}

#[derive(Serialize)]
struct PerSourceView {
    music: usize,
    podcasts: usize,
    audiobooks: usize,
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

fn album_rating_view(
    library: &Library,
    selection: &Selection,
    tracks: &[&TrackRecord],
) -> (Option<u8>, Option<String>, bool) {
    if selection.alb().len() != 1 {
        return (None, None, false);
    }
    let albums = tracks
        .iter()
        .map(|track| AlbumKey::of(track))
        .collect::<BTreeSet<_>>();
    if albums.len() != 1 {
        return (None, None, true);
    }
    let album = albums.into_iter().next().expect("one album key");
    (
        library.album_rating(&album).map(Rating::stars),
        Some(album.art),
        false,
    )
}

fn library_totals(library: &Library) -> LibraryTotals {
    let mut overlay_edits = library.active_album_rating_count();
    let mut per_source = PerSourceView {
        music: 0,
        podcasts: 0,
        audiobooks: 0,
    };
    for track in library.tracks() {
        match track.source {
            SourceId::Music => per_source.music += 1,
            SourceId::Podcasts => per_source.podcasts += 1,
            SourceId::Audiobooks => per_source.audiobooks += 1,
        }
        overlay_edits += usize::from(track.rating.is_some())
            + usize::from(!track.enabled)
            + usize::from(
                track
                    .orig_cat
                    .as_ref()
                    .is_some_and(|original| original != &track.cat),
            );
    }

    LibraryTotals {
        overlay_edits,
        per_source,
    }
}

fn counts(visible: &[&TrackRecord], totals: Option<LibraryTotals>) -> CountsView {
    CountsView {
        tracks: visible.len(),
        total_secs: visible.iter().map(|track| track.duration.as_secs()).sum(),
        totals,
    }
}

pub(crate) fn rating_view(rating: EffectiveRating) -> RatingView {
    match rating {
        EffectiveRating::Explicit(rating) => RatingView {
            stars: rating.stars(),
            explicit: true,
        },
        EffectiveRating::Inherited(rating) => RatingView {
            stars: rating.stars(),
            explicit: false,
        },
    }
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueryMatches {
    revision: u64,
    // None means the complete cached source still matches.
    matching_ids: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_secs: Option<u64>,
}

fn matches_query(track: &TrackRecord, query: &str) -> bool {
    query.is_empty()
        || [&track.name, &track.art, &track.alb, &track.cat]
            .iter()
            .any(|value| value.to_lowercase().contains(query))
}

fn query_matches(
    library: &Library,
    source: SourceId,
    query: &str,
    revision: u64,
    revisions: &Mutex<BrowseRevision>,
) -> QueryMatches {
    let query = query.trim().to_lowercase();
    // An unchanged complete source already carries its duration.
    let complete = QueryMatches {
        revision,
        matching_ids: None,
        total_secs: None,
    };
    if query.is_empty() {
        return complete;
    }
    // Build only on demand, outside the revision lock. A late query may
    // finish using its own index but cannot populate a newer generation.
    let (previous, slot) = {
        let state = revisions.lock().expect("browse revision mutex poisoned");
        let slot = (state.version == revision && !query.contains('\0'))
            .then(|| Arc::clone(&state.indexes.search));
        (state.candidates(revision, &query), slot)
    };
    let index = slot.as_ref().and_then(|slot| {
        slot.get_or_init(|| SearchIndex::build(library, 32 * 1024 * 1024))
            .as_ref()
    });
    let matches = |i, track: &TrackRecord| {
        index
            .and_then(|index| index.matches(i, &query))
            .unwrap_or_else(|| matches_query(track, &query))
    };
    let tracks = library.tracks();
    let mut positions = Vec::new();
    // Only partial results are cached, so a refinement cannot match all.
    if let Some(prior) = previous {
        for &index in prior.iter() {
            if matches(index, &tracks[index]) {
                positions.push(index);
            }
        }
    } else {
        let mut count = 0;
        for (index, track) in tracks.iter().enumerate() {
            if track.source == source {
                count += 1;
                if matches(index, track) {
                    positions.push(index);
                }
            }
        }
        if positions.len() == count {
            return complete;
        }
    }
    let mut total_secs = 0;
    let mut ids = Vec::with_capacity(positions.len());
    for &index in &positions {
        total_secs += tracks[index].duration.as_secs();
        ids.push(tracks[index].id.0);
    }
    revisions
        .lock()
        .expect("browse revision mutex poisoned")
        .remember(revision, query, positions, tracks.len());
    QueryMatches {
        revision,
        matching_ids: Some(ids),
        total_secs: Some(total_secs),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowseReply<T> {
    #[serde(flatten)]
    view: T,
    stats_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    play_updates: Option<Vec<(u64, u32, Option<u64>)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overlay: Option<OverlayUpdates>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OverlayUpdates {
    tracks: Vec<(u64, bool, Option<RatingView>)>,
    overlay_edits: usize,
}

fn changed_tracks(
    library: &Library,
    source: SourceId,
    mut positions: Vec<usize>,
) -> impl Iterator<Item = &TrackRecord> {
    positions.sort_unstable();
    positions.dedup();
    positions
        .into_iter()
        .map(|i| &library.tracks()[i])
        .filter(move |track| track.source == source)
}

fn browse_json(
    snapshot: crate::library_state::BrowseSnapshot,
    revisions: &Mutex<BrowseRevision>,
    source: SourceId,
    sel: SelectionDto,
    query: Option<String>,
    known_revision: Option<u64>,
    known_stats: Option<u64>,
) -> serde_json::Result<String> {
    // Capture the slot under the same lock as its revision. A late build
    // cannot install positions in another source or metadata generation.
    let (revision, indexes) = {
        let mut state = revisions.lock().expect("browse revision mutex poisoned");
        let revision = state.version_for(snapshot.metadata, source);
        (revision, state.indexes.clone())
    };
    let library = &snapshot.library;
    let stats_revision = snapshot.stats;
    // The client needs a complete bridge from its own cursor. If the history
    // expired, even a matching metadata revision must receive fresh rows.
    let reuse = known_revision == Some(revision) && snapshot.changed.is_some();
    let mut overlay = None;
    let play_updates = if reuse && known_stats != Some(stats_revision) {
        use crate::library_state::RowChange;
        let mut plays = Vec::new();
        let mut edits = None;
        for change in snapshot.changed.unwrap_or_default() {
            match change {
                RowChange::Play(position) => plays.extend(position),
                RowChange::Overlay(positions) => edits
                    .get_or_insert_with(Vec::new)
                    .extend_from_slice(&positions),
            }
        }
        if let Some(edits) = edits {
            overlay = Some(OverlayUpdates {
                tracks: changed_tracks(library, source, edits)
                    .map(|track| {
                        (
                            track.id.0,
                            track.enabled,
                            library.effective_rating(track).map(rating_view),
                        )
                    })
                    .collect(),
                overlay_edits: library_totals(library).overlay_edits,
            });
        }
        Some(
            changed_tracks(library, source, plays)
                .map(|track| (track.id.0, track.play_count, track.last_played_at))
                .collect(),
        )
    } else {
        None
    };
    if reuse && sel.cat.is_empty() && sel.art.is_empty() && sel.alb.is_empty() {
        let view = query_matches(
            library,
            source,
            query.as_deref().unwrap_or_default(),
            revision,
            revisions,
        );
        serde_json::to_string(&BrowseReply {
            view,
            stats_revision,
            play_updates,
            overlay,
        })
    } else {
        let view = browse_view(
            library,
            source,
            sel,
            query,
            revision,
            reuse.then_some(revision),
            Some(&indexes),
        );
        serde_json::to_string(&BrowseReply {
            view,
            stats_revision,
            play_updates,
            overlay,
        })
    }
}

#[tauri::command]
pub(super) async fn browse(
    app: tauri::AppHandle,
    source: SourceId,
    sel: SelectionDto,
    query: Option<String>,
    known_revision: Option<u64>,
    known_stats: Option<u64>,
) -> Result<tauri::ipc::Response, String> {
    validate_browse_input(&sel, query.as_deref())?;
    let snapshot = app.state::<AppState>().library.browse_snapshot(known_stats);
    let initial = app
        .state::<Mutex<BrowseRevision>>()
        .lock()
        .expect("browse revision mutex poisoned")
        .take_initial(&snapshot, source, &sel, query.as_deref());
    if let Some(worker) = initial {
        if let Ok(Ok(json)) = worker.await {
            return Ok(tauri::ipc::Response::new(json));
        }
    }
    tauri::async_runtime::spawn_blocking(move || {
        let revisions = app.state::<Mutex<BrowseRevision>>();
        let json = browse_json(
            snapshot,
            &revisions,
            source,
            sel,
            query,
            known_revision,
            known_stats,
        );
        json.map(tauri::ipc::Response::new)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

fn browse_view<'a>(
    library: &'a Library,
    source: SourceId,
    sel: SelectionDto,
    query: Option<String>,
    revision: u64,
    known_revision: Option<u64>,
    indexes: Option<&BrowseIndexes>,
) -> BrowseView<'a> {
    let mut selection = Selection::default();
    selection.select_cat(sel.cat);
    selection.select_art(sel.art);
    selection.select_alb(sel.alb);

    let query = query.unwrap_or_default().trim().to_lowercase();
    let index = indexes.and_then(|slots| {
        slots
            .navigation
            .get_or_init(|| BrowseIndex::build(library, source, 32 * 1024 * 1024))
            .as_ref()
    });
    let (facet_view, selected_tracks) = if let Some(index) = index {
        // Never build or wait for a library-wide text index just to search
        // a small selection. A warm index uses the same storage positions.
        let search = indexes
            .and_then(|slots| slots.search.get())
            .and_then(Option::as_ref);
        let (facets, positions) = index.project(&selection, |i| {
            query.is_empty()
                || search
                    .and_then(|text| text.matches(i, &query))
                    .unwrap_or_else(|| matches_query(&library.tracks()[i], &query))
        });
        (
            facets,
            positions
                .into_iter()
                .map(|i| &library.tracks()[i])
                .collect::<Vec<_>>(),
        )
    } else {
        (
            browse::facets(library, source, &selection),
            browse::matching_tracks(library, source, &selection, |track| {
                matches_query(track, &query)
            }),
        )
    };
    let (album_rating, album_rating_artist, album_rating_ambiguous) =
        album_rating_view(library, &selection, &selected_tracks);
    // The complete source already holds global counts and unchanged columns.
    // Overlay deltas carry updated edit counts even for hidden tracks.
    let reuse = known_revision == Some(revision);
    let counts = counts(&selected_tracks, (!reuse).then(|| library_totals(library)));
    let tracks = if reuse {
        BrowseTracks::TrackIds(selected_tracks.iter().map(|track| track.id.0).collect())
    } else {
        // Runs are local to this reply. Compare to the original track so
        // a run of any length needs only one copy of each exact label.
        let mut previous: Option<&TrackRecord> = None;
        BrowseTracks::Tracks(
            selected_tracks
                .into_iter()
                .map(|track| {
                    let mut row = TrackView::from_track(track, library.effective_rating(track));
                    if let Some(last) = previous.replace(track) {
                        if last.art == track.art {
                            row.art = None;
                        }
                        if last.alb == track.alb {
                            row.alb = None;
                        }
                        if last.cat == track.cat {
                            row.cat = None;
                        }
                    }
                    row
                })
                .collect(),
        )
    };

    BrowseView {
        revision,
        queue_revision: (index.is_some()
            && !reuse
            && query.is_empty()
            && selection == Selection::default())
        .then_some(revision),
        facets: FacetsView {
            cats: (!reuse).then_some(facet_view.cats),
            arts: (!reuse || !selection.cat().is_empty()).then_some(facet_view.arts),
            albs: (!reuse || !selection.cat().is_empty() || !selection.art().is_empty())
                .then_some(facet_view.albs),
        },
        tracks,
        album_rating,
        album_rating_artist,
        album_rating_ambiguous,
        counts,
    }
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
        let membership = state.spotify_membership.snapshot();
        let library = state.library.lock().expect("library mutex poisoned");
        let track = library
            .get(TrackId(id))
            .ok_or_else(|| format!("unknown track id {id}"))?;
        Ok(TrackInfoView::from_track(&library, track, &membership))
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
        let mut revisions = BrowseRevision::startup(&state);
        let snapshot = state.browse_snapshot(None);
        let task = revisions
            .take_initial(&snapshot, source, &empty, None)
            .unwrap();
        assert!(revisions
            .take_initial(&snapshot, source, &empty, None)
            .is_none());
        let live = browse_json(
            snapshot,
            &Mutex::new(revisions),
            source,
            SelectionDto::default(),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(task.await.unwrap().unwrap(), live);

        let mut filtered = BrowseRevision::startup(&state);
        assert!(filtered
            .take_initial(&state.browse_snapshot(None), source, &empty, Some("q"))
            .is_none());
        assert!(filtered.initial.is_none());
        let mut played = BrowseRevision::startup(&state);
        let mut edited = BrowseRevision::startup(&state);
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
        let versions = Mutex::new(BrowseRevision::default());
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
        let versions = Mutex::new(BrowseRevision::default());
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
        let versions = Mutex::new(BrowseRevision::default());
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
        let versions = Mutex::new(BrowseRevision::default());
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
        assert!(versions.lock().unwrap().searches.is_empty());
    }

    #[test]
    fn browse_revision_is_bound_to_one_source_and_metadata_generation() {
        let mut versions = BrowseRevision::default();
        let revision = versions.version_for(1, SourceId::Music);
        assert!(versions.playback_index(revision, 1).is_ok());
        assert!(versions.playback_index(revision, 2).is_err());
        let first = Arc::clone(&versions.indexes.navigation);
        assert_eq!(revision, versions.version_for(1, SourceId::Music));
        assert!(Arc::ptr_eq(&first, &versions.indexes.navigation));
        let podcasts = versions.version_for(1, SourceId::Podcasts);
        assert_ne!(revision, podcasts);
        assert!(versions.playback_index(revision, 1).is_err());
        assert!(!Arc::ptr_eq(&first, &versions.indexes.navigation));
        let returned = versions.version_for(1, SourceId::Music);
        assert_ne!(returned, revision);
        let previous = Arc::clone(&versions.indexes.navigation);
        assert_ne!(returned, versions.version_for(2, SourceId::Music));
        assert!(!Arc::ptr_eq(&previous, &versions.indexes.navigation));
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
    fn search_index_is_lazy_and_tracks_only_metadata_revisions() {
        let mut library = fixture::library();
        let revisions = Mutex::new(BrowseRevision::default());
        let source = SourceId::Music;
        let rev = revisions.lock().unwrap().version_for(0, source);
        let old = Arc::clone(&revisions.lock().unwrap().indexes.search);
        let cleared = query_matches(&library, source, "  ", rev, &revisions);
        assert_eq!(
            serde_json::to_value(cleared).unwrap(),
            serde_json::json!({"revision": rev, "matchingIds": null})
        );
        assert!(old.get().is_none());
        let search = |lib: &Library, version| {
            query_matches(lib, source, "eag", version, &revisions).matching_ids
        };
        let hits = search(&library, rev);
        assert!(old.get().unwrap().is_some());
        let id = library.tracks()[0].id;
        library.set_track_enabled(id, false).unwrap();
        library
            .click_track_star(id, Rating::new(3).unwrap())
            .unwrap();
        assert_eq!(search(&library, rev), hits);
        assert!(Arc::ptr_eq(&old, &revisions.lock().unwrap().indexes.search));
        let next = revisions.lock().unwrap().version_for(1, source);
        let new = Arc::clone(&revisions.lock().unwrap().indexes.search);
        assert!(!Arc::ptr_eq(&old, &new));
        search(&library, rev);
        assert!(new.get().is_none());
        library.add(NewTrack {
            uri: "local:extra".into(),
            name: "Eagle".into(),
            ..Default::default()
        });
        assert_eq!(
            search(&library, next),
            query_matches(&library, source, "eag", next, &Mutex::default()).matching_ids
        );
        assert!(new.get().unwrap().is_some());
    }

    #[test]
    fn search_refinements_and_backspacing_agree_with_cold_scans() {
        let library = Arc::new(fixture::library());
        let revisions = Mutex::new(BrowseRevision::default());
        let source = SourceId::Music;
        let version = revisions.lock().unwrap().version_for(1, source);
        for query in [
            "  EAG ",
            "eagles",
            "the eagles",
            "eag",
            "eaglezzz",
            "eaglezzzz",
            "queen",
            "",
        ] {
            let hits = query_matches(&library, source, query, version, &revisions);
            let cold = query_matches(&library, source, query, version, &Mutex::default());
            assert_eq!(hits.matching_ids, cold.matching_ids);
            assert_eq!(hits.total_secs, cold.total_secs);
        }
        let mut state = revisions.lock().unwrap();
        assert!(state.candidates(version, "eaglezzzzz").unwrap().is_empty());
        assert!(state.candidates(version, "eagles").is_some());
        let next = state.version_for(2, source);
        state.remember(version, "late".into(), vec![0], 10);
        assert!(state.searches.is_empty());
        assert!(state.candidates(next, "eagles").is_none());
    }

    #[test]
    fn search_history_bounds_entries_and_retained_positions() {
        let mut state = BrowseRevision::default();
        for i in 0..12 {
            state.remember(0, i.to_string(), vec![], 3);
        }
        assert_eq!(state.searches.len(), 8);
        state.remember(0, "first".into(), vec![0, 1], 3);
        state.remember(0, "second".into(), vec![1, 2], 3);
        assert_eq!(state.searches.len(), 1);
        assert_eq!(state.searches[0].query, "second");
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
