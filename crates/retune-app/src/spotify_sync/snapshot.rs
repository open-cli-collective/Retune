use super::{
    spotify_new_track_identity, spotify_track_identity, SavedAlbumRecord, SpotifyLibraryState,
    SpotifyTrackIdentity,
};
use retune_core::model::{Library, NewTrack};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum LibraryKind {
    Tracks,
    Albums,
    Shows,
    Episodes,
    Audiobooks,
}

impl LibraryKind {
    /// Default order for a complete library snapshot.
    pub const ALL: [Self; 5] = [
        Self::Tracks,
        Self::Albums,
        Self::Shows,
        Self::Episodes,
        Self::Audiobooks,
    ];

    pub const fn phase(self) -> &'static str {
        match self {
            Self::Tracks => "Syncing saved tracks…",
            Self::Albums => "Syncing saved albums…",
            Self::Shows => "Syncing saved shows…",
            Self::Episodes => "Syncing saved episodes…",
            Self::Audiobooks => "Syncing saved audiobooks…",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tracks => "tracks",
            Self::Albums => "albums",
            Self::Shows => "podcasts",
            Self::Episodes => "episodes",
            Self::Audiobooks => "audiobooks",
        }
    }
}

pub struct Snapshot {
    pub batches: Vec<Vec<NewTrack>>,
    pub genres_degraded: bool,
    pub partial: bool,
    pub quota_exhausted: bool,
    pub progress: Option<SectionProgress>,
    pub account_id: Option<String>,
    pub saved_tracks: Option<BTreeMap<String, Option<u64>>>,
    pub saved_albums: Option<BTreeMap<String, std::sync::Arc<SavedAlbumRecord>>>,
    pub section_progress: SectionProgress,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SectionProgress {
    pub label: &'static str,
    pub done: u32,
    pub total: Option<u32>,
}

pub struct SyncBatch {
    pub track_count: usize,
    pub done: u32,
    pub total: Option<u32>,
    pub section: LibraryKind,
}

pub trait MediaProvider: Send + Sync {
    fn complete_snapshot(
        &self,
        on_section: &mut (dyn FnMut(LibraryKind) + Send),
        on_batch: &(dyn Fn(SyncBatch) + Send + Sync),
    ) -> impl std::future::Future<Output = Result<Vec<Snapshot>, String>> + Send;
    fn earliest_cooldown(&self) -> Option<u64> {
        None
    }
    fn request_counts(&self) -> BTreeMap<String, u64> {
        BTreeMap::new()
    }
}

#[derive(Clone, Copy, Serialize)]
pub struct SyncProgressCount {
    pub tracks: u64,
    pub fraction: f64,
}

#[derive(Default)]
pub struct SyncProgressState {
    pub tracks: u64,
    sections: [(u32, Option<u32>); 5],
    high_water: f64,
}

impl SyncProgressState {
    pub fn update(&mut self, batch: &SyncBatch) -> SyncProgressCount {
        self.tracks += batch.track_count as u64;
        let index = LibraryKind::ALL
            .iter()
            .position(|kind| *kind == batch.section)
            .expect("unknown sync section");
        self.sections[index] = (batch.done, batch.total);
        let fraction = self
            .sections
            .iter()
            .enumerate()
            .map(|(section, (done, total))| {
                if section < index {
                    1.0
                } else {
                    total.map_or(0.0, |total| {
                        if total == 0 {
                            1.0
                        } else {
                            f64::from(*done) / f64::from(total)
                        }
                    })
                }
            })
            .sum::<f64>()
            / LibraryKind::ALL.len() as f64;
        self.high_water = self.high_water.max(fraction.clamp(0.0, 1.0));
        SyncProgressCount {
            tracks: self.tracks,
            fraction: self.high_water,
        }
    }
}

pub struct SnapshotOutcome {
    pub account_id: Option<String>,
    pub tracks: Vec<retune_core::model::NewTrack>,
    pub genres_degraded: bool,
    pub partial: bool,
    pub quota_exhausted: bool,
    pub progress: Vec<SectionProgress>,
    pub earliest_cooldown: Option<u64>,
    pub request_counts: std::collections::BTreeMap<String, u64>,
    pub spotify_library: Option<SpotifyLibraryState>,
}

use std::sync::Arc;
struct SpotifyTrackIndex {
    uris: HashMap<String, usize>,
    identities: HashMap<Arc<SpotifyTrackIdentity>, BTreeSet<usize>>,
    by_index: Vec<(String, Option<Arc<SpotifyTrackIdentity>>)>,
}

impl SpotifyTrackIndex {
    fn new(library: &Library) -> Self {
        let mut index = Self {
            uris: HashMap::new(),
            identities: HashMap::new(),
            by_index: Vec::with_capacity(library.tracks().len()),
        };
        let mut seen = HashSet::new();
        for track in library
            .known_tracks()
            .filter(|track| seen.insert(track.uri.as_str()))
        {
            let position = index.by_index.len();
            index.insert(
                library.canonical_uri(&track.uri).to_owned(),
                spotify_track_identity(track),
            );
            index.uris.entry(track.uri.clone()).or_insert(position);
        }
        index
    }

    fn matching_index(
        &self,
        library: &Library,
        track: &retune_core::model::NewTrack,
    ) -> Option<usize> {
        let uri = self.uris.get(&track.uri).copied();
        // A user merge or explicit restoration takes precedence over a
        // coincidental metadata match earlier in the provider order.
        if let Some(position) = uri {
            if self.uri(position) != track.uri || library.is_retained(&track.uri) {
                return Some(position);
            }
        }
        let identity = spotify_new_track_identity(track).and_then(|identity| {
            self.identities
                .get(&identity)
                .and_then(|indexes| indexes.first().copied())
        });
        uri.into_iter().chain(identity).min()
    }

    fn uri(&self, index: usize) -> &str {
        &self.by_index[index].0
    }

    fn insert(&mut self, uri: String, identity: Option<SpotifyTrackIdentity>) {
        let identity = identity.map(Arc::new);
        let index = self.by_index.len();
        self.uris.entry(uri.clone()).or_insert(index);
        if let Some(identity) = &identity {
            self.identities
                .entry(identity.clone())
                .or_default()
                .insert(index);
        }
        self.by_index.push((uri, identity));
    }

    fn refresh(&mut self, index: usize, track: &retune_core::model::NewTrack) {
        let Some(old) = self.by_index[index].1.clone() else {
            return;
        };
        if old.matches_slot(track) {
            return;
        }
        if let Some(indexes) = self.identities.get_mut(&old) {
            indexes.remove(&index);
            if indexes.is_empty() {
                self.identities.remove(&old);
            }
        }
        let refreshed = Arc::new(old.refreshed(track));
        self.identities
            .entry(refreshed.clone())
            .or_default()
            .insert(index);
        self.by_index[index].1 = Some(refreshed);
    }
}

pub async fn snapshot<P: MediaProvider>(
    provider: &P,
    mut progress: impl FnMut(&str) + Send,
    on_batch: &(dyn Fn(SyncBatch) + Send + Sync),
) -> Result<SnapshotOutcome, String> {
    let mut incoming = vec![];
    let mut genres_degraded = false;
    let mut partial = false;
    let mut quota_exhausted = false;
    let mut section_progress = vec![];
    let mut account_id = None;
    let mut saved_tracks = None;
    let mut saved_albums = None;
    let mut on_section = |kind: LibraryKind| progress(kind.phase());
    for snapshot in provider
        .complete_snapshot(&mut on_section, on_batch)
        .await?
    {
        genres_degraded |= snapshot.genres_degraded;
        partial |= snapshot.partial;
        quota_exhausted |= snapshot.quota_exhausted;
        if let Some(progress) = snapshot.progress {
            section_progress.push(progress);
        }
        if let Some(id) = snapshot.account_id {
            if account_id.as_ref().is_some_and(|known| known != &id) {
                return Err("Spotify account changed during the snapshot.".into());
            }
            account_id = Some(id);
        }
        if snapshot.saved_tracks.is_some() {
            saved_tracks = snapshot.saved_tracks;
        }
        if snapshot.saved_albums.is_some() {
            saved_albums = snapshot.saved_albums;
        }
        for batch in snapshot.batches {
            incoming.extend(batch);
        }
    }
    let spotify_library = if partial {
        None
    } else {
        match (account_id.clone(), saved_tracks, saved_albums) {
            (Some(account_id), Some(saved_tracks), Some(saved_albums)) => {
                Some(SpotifyLibraryState {
                    account_id,
                    complete: true,
                    saved_tracks,
                    saved_albums,
                })
            }
            _ => None,
        }
    };
    Ok(SnapshotOutcome {
        account_id,
        tracks: incoming,
        genres_degraded,
        partial,
        quota_exhausted,
        progress: section_progress,
        earliest_cooldown: provider.earliest_cooldown(),
        request_counts: provider.request_counts(),
        spotify_library,
    })
}

pub fn candidate_from_snapshot(
    current: &Library,
    first_sync: bool,
    incoming: Vec<retune_core::model::NewTrack>,
    spotify_library: Option<&SpotifyLibraryState>,
) -> Result<Library, String> {
    build_candidate(current, first_sync, incoming, spotify_library).map(|(library, _)| library)
}

fn build_candidate(
    current: &Library,
    first_sync: bool,
    incoming: Vec<retune_core::model::NewTrack>,
    spotify_library: Option<&SpotifyLibraryState>,
) -> Result<(Library, HashMap<String, String>), String> {
    let mut candidate = if first_sync {
        without_fixtures(current)?
    } else {
        current.clone()
    };
    let aliases = apply_in_memory_with_aliases(&mut candidate, incoming);
    if let Some(spotify_library) = spotify_library {
        prune_unreferenced_spotify_music_with_aliases(&mut candidate, spotify_library, &aliases);
    }
    Ok((candidate, aliases))
}

pub fn prune_unreferenced_spotify_music_with_aliases(
    library: &mut Library,
    spotify_library: &SpotifyLibraryState,
    aliases: &HashMap<String, String>,
) -> usize {
    if !spotify_library.is_exact() {
        return 0;
    }
    let referenced = referenced_local_uris(library, spotify_library, aliases);
    let uris = library
        .tracks()
        .iter()
        .filter(|track| {
            track.source == retune_core::model::SourceId::Music
                && track.uri.starts_with("spotify:track:")
                && !referenced.contains(track.uri.as_str())
                && !library.is_retained(&track.uri)
        })
        .map(|track| track.uri.clone())
        .collect::<Vec<_>>();
    library.remove_uris(&uris)
}

pub fn prune_unreferenced_spotify_tracks_with_aliases(
    library: &mut Library,
    spotify_library: &SpotifyLibraryState,
    candidates: &[String],
    aliases: &HashMap<String, String>,
) -> usize {
    if !spotify_library.is_exact() {
        return 0;
    }
    let referenced = referenced_local_uris(library, spotify_library, aliases);
    let mut seen = HashSet::new();
    let uris = candidates
        .iter()
        .map(|uri| library.canonical_uri(aliases.get(uri).unwrap_or(uri)))
        .filter(|uri| seen.insert(*uri))
        .filter(|uri| !referenced.contains(*uri))
        .filter(|uri| !library.is_retained(uri))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    library.remove_uris(&uris)
}

pub fn spotify_track_aliases(
    library: &Library,
    incoming: &[retune_core::model::NewTrack],
) -> HashMap<String, String> {
    let index = SpotifyTrackIndex::new(library);
    incoming
        .iter()
        .filter_map(|track| {
            index
                .matching_index(library, track)
                .map(|existing| (track.uri.clone(), index.uri(existing).to_owned()))
        })
        .collect()
}

fn referenced_local_uris<'a>(
    library: &'a Library,
    state: &'a SpotifyLibraryState,
    aliases: &'a HashMap<String, String>,
) -> HashSet<&'a str> {
    let mut referenced = HashSet::with_capacity(state.saved_tracks.len());
    for uri in state
        .saved_tracks
        .keys()
        .chain(state.saved_albums.values().flat_map(|a| &a.track_uris))
    {
        referenced.insert(library.canonical_uri(uri));
        if let Some(local) = aliases.get(uri) {
            referenced.insert(library.canonical_uri(local));
        }
    }
    referenced
}

pub fn apply_in_memory_with_aliases(
    library: &mut Library,
    incoming: Vec<retune_core::model::NewTrack>,
) -> HashMap<String, String> {
    let mut aliases = HashMap::with_capacity(incoming.len());
    let mut index = SpotifyTrackIndex::new(library);
    let mut accepted = Vec::with_capacity(incoming.len());
    let provider_genres = std::cell::OnceCell::new();
    for mut track in incoming {
        if track.cat == retune_spotify::normalize::UNCATEGORIZED {
            let genres = provider_genres.get_or_init(|| {
                library
                    .tracks()
                    .iter()
                    .map(|t| (t.uri.as_str(), t.orig_cat.as_ref().unwrap_or(&t.cat)))
                    .collect::<HashMap<_, _>>()
            });
            if let Some(existing) = genres
                .get(track.uri.as_str())
                .filter(|genre| genre.as_str() != retune_spotify::normalize::UNCATEGORIZED)
            {
                track.cat.clone_from(existing);
            }
        }
        let incoming_uri = &track.uri;
        let existing = index.matching_index(library, &track);
        let existing_uri = existing.map(|existing| index.uri(existing));
        aliases.insert(
            incoming_uri.clone(),
            existing_uri.unwrap_or(incoming_uri).to_owned(),
        );
        if existing_uri.is_none_or(|uri| uri == incoming_uri.as_str()) {
            if let Some(existing) = existing {
                index.refresh(existing, &track);
            } else {
                index.insert(track.uri.clone(), spotify_new_track_identity(&track));
            }
            accepted.push(track);
        }
    }
    library.upsert_all(accepted);
    aliases
}

pub fn without_fixtures(library: &Library) -> Result<Library, String> {
    let mut library = library.clone();
    let uris = library
        .tracks()
        .iter()
        .filter(|track| track.uri.starts_with("fixture:"))
        .map(|track| track.uri.clone())
        .collect::<Vec<_>>();
    library.remove_uris(&uris);
    Ok(library)
}

pub fn prepare_sync_library(
    current_library: &Library,
    first_sync: bool,
    tracks: Vec<retune_core::model::NewTrack>,
    spotify_library: Option<SpotifyLibraryState>,
    unix_now: impl Fn() -> u64,
) -> Result<(Library, Option<SpotifyLibraryState>), String> {
    let needs_dates = spotify_library.as_ref().is_some_and(|state| {
        state
            .saved_albums
            .values()
            .any(|album| album.added_at.is_none())
    });
    let (candidate, aliases) = build_candidate(
        current_library,
        first_sync,
        tracks,
        spotify_library.as_ref(),
    )?;
    if !needs_dates {
        return Ok((candidate, spotify_library));
    }
    let spotify_library = spotify_library.map(|mut merged| {
        let added_times = candidate
            .tracks()
            .iter()
            .map(|track| (track.uri.as_str(), track.added_at))
            .collect::<HashMap<_, _>>();
        for album in merged.saved_albums.values_mut() {
            if album.added_at.is_none() {
                let album = std::sync::Arc::make_mut(album);
                album.added_at = album
                    .track_uris
                    .iter()
                    .filter_map(|uri| {
                        let local_uri = aliases.get(uri).unwrap_or(uri);
                        added_times
                            .get(candidate.canonical_uri(local_uri))
                            .copied()
                            .flatten()
                    })
                    .min()
                    .or_else(|| Some(unix_now()));
            }
        }
        merged
    });
    Ok((candidate, spotify_library))
}

#[test]
#[ignore = "release sync progress timings"]
fn audit_sync_progress() {
    use std::{hint::black_box, time::Instant};
    let tracks = (0..10000)
        .map(|i| NewTrack {
            uri: format!("spotify:track:{i:022}"),
            name: format!("Track {i}"),
            art: "Artist".into(),
            alb: "Album".into(),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let mut samples = Vec::new();
    for _ in 0..21 {
        let mut progress = SyncProgressState::default();
        let start = Instant::now();
        for (i, batch) in tracks.chunks(50).enumerate() {
            let count = progress.update(&black_box(SyncBatch {
                track_count: batch.len(),
                done: ((i + 1) * 50) as u32,
                total: Some(10000),
                section: LibraryKind::Tracks,
            }));
            black_box(count);
        }
        samples.push(start.elapsed());
        assert_eq!(progress.tracks, 10000);
    }
    samples.sort();
    eprintln!("PROGRESS median={:?}", samples[10]);
}

#[test]
#[ignore = "release sync projection timings"]
fn audit_alias_sync() {
    use super::SavedAlbumRecord;
    let mut library = Library::new();
    let song = |i| retune_core::model::NewTrack {
        uri: format!("spotify:track:{i:022}"),
        name: format!("Song {i}"),
        art: "Artist".into(),
        alb: "Album".into(),
        added_at: Some(5),
        ..Default::default()
    };
    library.add_all((0..10_000).map(song));
    let tracks = (0..10_000).map(song).collect::<Vec<_>>();
    let mut state = SpotifyLibraryState {
        account_id: "account".into(),
        complete: true,
        ..Default::default()
    };
    for (i, batch) in tracks.chunks(10).enumerate() {
        state.add_saved_album(SavedAlbumRecord {
            uri: format!("spotify:album:{i}"),
            name: "Album".into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: None,
            track_uris: batch.iter().map(|t| t.uri.clone()).collect(),
        });
    }
    for known in [false, true] {
        if known {
            for album in state.saved_albums.values_mut() {
                Arc::make_mut(album).added_at = Some(5);
            }
        }
        let mut samples = vec![];
        for _ in 0..7 {
            let incoming = tracks.clone();
            let saved = state.clone();
            let start = std::time::Instant::now();
            let (next, membership) =
                prepare_sync_library(&library, false, incoming, Some(saved), || 99).unwrap();
            samples.push(start.elapsed().as_nanos());
            assert_eq!(next.tracks().len(), 10_000);
            assert!(membership
                .unwrap()
                .saved_albums
                .values()
                .all(|album| album.added_at == Some(5)));
        }
        samples.sort_unstable();
        eprintln!("ALIAS known{known} {}", samples[3]);
    }
}
