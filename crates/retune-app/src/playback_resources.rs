use retune_spotify::client::{SpotifyClient, Transport};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use retune_core::{
    browse::BrowseIndex,
    model::{Library, TrackRecord},
    playlist::NotPlayable,
};
use retune_spotify::{catalog::SpotifyCatalog, client::Track as SpotifyTrack};
use serde::Deserialize;

use crate::{
    message::{MessageCode, UserMessage},
    playback::SnapshotTrack,
    playlists::{PlaylistCache, PlaylistSnapshot},
};

const MAX_RESOURCE_URI_BYTES: usize = 2_048;
/// Tracks outside the library still need distinct IDs in the queue. They
/// start here.
pub(crate) const OUTSIDE_LIBRARY: u64 = 1 << 40;

#[derive(Clone, Debug, Deserialize)]
pub struct PlaybackResource {
    pub id: u64,
    pub uri: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LibraryOrder {
    Source,
    Display(u64),
    Positions(Vec<usize>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryQueue {
    pub revision: u64,
    pub order: LibraryOrder,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlaylistQueue {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positions: Option<Vec<usize>>,
    pub metadata: u64,
    pub id: String,
    pub generation: u64,
}

impl PlaylistQueue {
    /// Whether the rows this came with are still what these snapshots show.
    /// Editing a library track changes its row without changing the playlist.
    pub(crate) fn is_current(
        &self,
        playlists: &PlaylistSnapshot,
        library: &crate::library::BrowseSnapshot,
    ) -> bool {
        self.generation == playlists.generation() && self.metadata == library.metadata
    }
}

#[derive(Debug)]
pub struct PreparedRows {
    pub tracks: Vec<Option<SnapshotTrack>>,
    pub enabled: Vec<bool>,
    pub missing: Vec<(usize, PlaybackResource)>,
}

pub enum PlaylistResolution {
    Indexed(crate::playback::QueueTracks, usize),
    Mixed(PreparedRows),
}

// Merged occurrences share the survivor's library identity. Positions
// distinguish repeated entries even when the displayed order changes.
pub fn resolve_playlist(
    request: &PlaylistQueue,
    snapshot: &PlaylistSnapshot,
    view: &crate::library::BrowseSnapshot,
    start: Option<usize>,
    catalog: &Mutex<SpotifyCatalog>,
) -> Result<PlaylistResolution, UserMessage> {
    let playlists = snapshot.cache();
    if !request.is_current(snapshot, view) {
        return Err(MessageCode::PlaylistChanged.into());
    }
    let (list_index, playlist) = playlists
        .playlists
        .iter()
        .enumerate()
        .find(|(_, p)| p.id == request.id)
        .ok_or(MessageCode::PlaylistNotFound)?;
    validate_size(playlist.tracks.len(), start.unwrap_or(0))?;
    let positions =
        view.playlist_positions()
            .resolve::<UserMessage>(snapshot, list_index, || {
                // Validate the entire playlist, including rows after a missing match.
                for uri in playlist.tracks.iter() {
                    validate_uri(uri)?;
                }
                // Only playlist-only entries require synthetic identities.
                Ok(playlist
                    .tracks
                    .iter()
                    .map(|uri| view.position_at_uri(view.library().canonical_uri(uri)))
                    .collect())
            })?;
    // Validate every supplied permutation and read enabled flags on every play.
    let order =
        retune_core::playlist::positions(playlist.tracks.len(), request.positions.as_deref())?;
    if let Some(mapping) = positions {
        let positions = order.map(|i| mapping[i]).collect();
        let (positions, resolved) = enabled_positions(positions, start, view.library())?;
        return Ok(PlaylistResolution::Indexed(
            crate::playback::QueueTracks::indexed(view.shared_library(), positions)?,
            resolved,
        ));
    }
    let rows = order.map(|i| {
        let uri = &playlist.tracks[i];
        let track = view.resolved_track(uri);
        let id = track.map_or(OUTSIDE_LIBRARY + i as u64, |track| track.id.0);
        (id, uri.as_str(), track)
    });
    prepare_rows(rows, playlists, catalog).map(PlaylistResolution::Mixed)
}

// Positions refer to the complete browse projection, never to raw IDs or
// filesystem paths. Resolve enabled state from the current library snapshot.
#[cfg(test)]
pub fn resolve_library(
    order: LibraryOrder,
    start: Option<usize>,
    library: &Library,
    index: &BrowseIndex,
) -> Result<(Vec<usize>, usize), UserMessage> {
    resolve_library_display(order, start, library, index, None)
}

pub fn resolve_library_display(
    order: LibraryOrder,
    start: Option<usize>,
    library: &Library,
    index: &BrowseIndex,
    display: Option<&crate::browse::DisplayOrder>,
) -> Result<(Vec<usize>, usize), UserMessage> {
    match order {
        LibraryOrder::Source => resolve_rows(0..index.source_len(), start, library, index),
        LibraryOrder::Positions(rows) => resolve_rows(rows.into_iter(), start, library, index),
        LibraryOrder::Display(token) => {
            let rows = display
                .filter(|view| view.revision == token)
                .ok_or(MessageCode::LibraryChanged)?
                .positions();
            resolve_rows(rows.iter().map(|&row| row as usize), start, library, index)
        }
    }
}

fn resolve_rows(
    rows: impl ExactSizeIterator<Item = usize>,
    start: Option<usize>,
    library: &Library,
    index: &BrowseIndex,
) -> Result<(Vec<usize>, usize), UserMessage> {
    validate_size(rows.len(), start.unwrap_or(0))?;
    let mut tracks = Vec::with_capacity(rows.len());
    for row in rows {
        let position = index
            .storage_position(row)
            .ok_or("Invalid playback queue position.")?;
        let track = library
            .tracks()
            .get(position)
            .ok_or("Invalid playback queue position.")?;
        validate_uri(&track.uri)?;
        tracks.push(position);
    }
    enabled_positions(tracks, start, library)
}

// Both sources supply validated storage positions. Filter in place and keep
// the explicitly clicked occurrence even if its track is disabled.
fn enabled_positions(
    tracks: Vec<usize>,
    start: Option<usize>,
    library: &Library,
) -> Result<(Vec<usize>, usize), UserMessage> {
    retune_core::playlist::retain_playable(tracks, start, |_, &position| {
        library.tracks()[position].enabled
    })
    .map_err(not_playable)
}

// A single URI only needs a string comparison per candidate. For larger
// queues scan once and keep the first occurrence of each requested URI.
fn first_matches<'a, T>(
    requested: &HashSet<&str>,
    mut candidates: impl Iterator<Item = (&'a str, &'a T)>,
) -> HashMap<&'a str, &'a T> {
    let mut matches = HashMap::new();
    if requested.is_empty() {
        return matches;
    }
    if requested.len() == 1 {
        let target = *requested.iter().next().unwrap();
        if let Some((uri, track)) = candidates.find(|(uri, _)| *uri == target) {
            matches.insert(uri, track);
        }
        return matches;
    }
    for (uri, track) in candidates {
        if requested.contains(uri) {
            matches.entry(uri).or_insert(track);
            if matches.len() == requested.len() {
                break;
            }
        }
    }
    matches
}

pub(crate) async fn resolve_resources<T: Transport>(
    resources: Vec<PlaybackResource>,
    start_index: Option<usize>,
    library: crate::library::BrowseSnapshot,
    playlists: Arc<crate::playlists::PlaylistCache>,
    catalog: Arc<Mutex<SpotifyCatalog>>,
    client: Option<&SpotifyClient<T>>,
) -> Result<(Vec<SnapshotTrack>, usize), UserMessage> {
    let prepared = tokio::task::spawn_blocking(move || {
        resolve_cached(
            &resources,
            start_index.unwrap_or(0),
            &library,
            &playlists,
            &catalog,
        )
    })
    .await
    .map_err(|error| error.to_string())??;
    finish_resources(prepared, start_index, client).await
}

pub(crate) async fn finish_resources<T: Transport>(
    prepared: PreparedRows,
    start_index: Option<usize>,
    client: Option<&SpotifyClient<T>>,
) -> Result<(Vec<SnapshotTrack>, usize), UserMessage> {
    let PreparedRows {
        tracks: mut resolved,
        enabled,
        missing,
    } = prepared;
    // Keep duplicate occurrences and caller IDs, but hydrate each exact URI once.
    let mut fetched_rows = HashMap::<&str, usize>::new();
    for (i, resource) in &missing {
        if let Some(&first) = fetched_rows.get(resource.uri.as_str()) {
            let mut track = resolved[first].clone().expect("validated response");
            track.id = resource.id;
            resolved[*i] = Some(track);
            continue;
        }
        let id = retune_spotify::spotify_id(&resource.uri, "track")
            .map_err(|_| "Spotify episode metadata is unavailable.".to_string())?;
        let fetched = client
            .ok_or_else(|| {
                MessageCode::SpotifyNotConnected.saying("Connect to Spotify to play this track.")
            })?
            .track(id)
            .await?;
        if fetched.uri != resource.uri {
            return Err("Spotify returned a different playback resource.".into());
        }
        resolved[*i] = Some(from_spotify(resource, &fetched));
        if missing.len() > 1 {
            fetched_rows.insert(&resource.uri, *i);
        }
    }
    let tracks = resolved
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| "Playback resource metadata is unavailable.".to_string())?;
    finish(tracks, start_index, &enabled)
}

pub fn resolve_cached(
    resources: &[PlaybackResource],
    start_index: usize,
    view: &crate::library::BrowseSnapshot,
    playlists: &PlaylistCache,
    catalog: &Mutex<SpotifyCatalog>,
) -> Result<PreparedRows, UserMessage> {
    validate_request(resources, start_index)?;
    let library = view.library();
    // Single requests need no temporary maps. For multiple cold lookups
    // keep the one-pass scan instead of walking the library once per row.
    if resources.len() == 1 || view.has_uri_index() {
        let rows = resources.iter().map(|resource| {
            let track = view
                .play_position(&resource.uri)
                .map(|i| &library.tracks()[i]);
            (resource.id, resource.uri.as_str(), track)
        });
        return prepare_rows(rows, playlists, catalog);
    }
    let requested = resources
        .iter()
        .map(|resource| library.canonical_uri(&resource.uri))
        .collect::<HashSet<_>>();
    let library_by_uri = first_matches(
        &requested,
        library
            .tracks()
            .iter()
            .map(|track| (track.uri.as_str(), track)),
    );
    let rows = resources.iter().map(|resource| {
        let track = library_by_uri
            .get(library.canonical_uri(&resource.uri))
            .copied();
        (resource.id, resource.uri.as_str(), track)
    });
    prepare_rows(rows, playlists, catalog)
}

fn prepare_rows<'a>(
    rows: impl ExactSizeIterator<Item = (u64, &'a str, Option<&'a TrackRecord>)>,
    playlists: &PlaylistCache,
    catalog: &Mutex<SpotifyCatalog>,
) -> Result<PreparedRows, UserMessage> {
    let mut tracks = Vec::with_capacity(rows.len());
    let mut enabled = Vec::with_capacity(rows.len());
    let mut pending = Vec::new();
    for (id, uri, track) in rows {
        if let Some(track) = track {
            tracks.push(Some(SnapshotTrack::from_library(id, track)));
            enabled.push(track.enabled);
        } else if uri.starts_with("file://") {
            return Err(MessageCode::FileNotInLibrary.into());
        } else {
            pending.push((tracks.len(), id, uri));
            tracks.push(None);
            enabled.push(true);
        }
    }
    let unresolved = pending.iter().map(|&(_, _, uri)| uri).collect();
    let playlist_by_uri = first_matches(
        &unresolved,
        playlists
            .playlists
            .iter()
            .flat_map(|playlist| playlist.spotify_tracks.iter())
            .map(|track| (track.uri.as_str(), track)),
    );
    let mut missing = Vec::new();
    for (i, id, uri) in pending {
        let Some(track) = playlist_by_uri.get(uri) else {
            missing.push((
                i,
                PlaybackResource {
                    id,
                    uri: uri.to_owned(),
                },
            ));
            continue;
        };
        tracks[i] = Some(SnapshotTrack {
            id,
            uri: track.uri.clone(),
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            duration_secs: track.duration / 1_000,
        });
    }
    if !missing.is_empty() {
        let catalog = catalog.lock().expect("Spotify catalog mutex poisoned");
        missing.retain(|(i, resource)| {
            tracks[*i] = catalog
                .complete_track(&resource.uri)
                .map(|track| from_spotify(resource, &track));
            tracks[*i].is_none()
        });
    }
    Ok(PreparedRows {
        tracks,
        enabled,
        missing,
    })
}

pub fn finish(
    tracks: Vec<SnapshotTrack>,
    start_index: Option<usize>,
    enabled: &[bool],
) -> Result<(Vec<SnapshotTrack>, usize), UserMessage> {
    if enabled.len() != tracks.len() {
        return Err("Playback start index is out of range.".into());
    }
    retune_core::playlist::retain_playable(tracks, start_index, |index, _| enabled[index])
        .map_err(not_playable)
}

fn not_playable(reason: NotPlayable) -> UserMessage {
    match reason {
        NotPlayable::StartOutOfRange => "Playback start index is out of range.".into(),
        NotPlayable::NothingEnabled => MessageCode::NoEnabledTrack.into(),
    }
}

pub fn from_spotify(resource: &PlaybackResource, track: &SpotifyTrack) -> SnapshotTrack {
    SnapshotTrack {
        id: resource.id,
        uri: track.uri.clone(),
        name: track.name.clone(),
        art: track
            .artists
            .first()
            .map(|artist| artist.name.clone())
            .unwrap_or_default(),
        alb: track
            .album
            .as_ref()
            .map(|album| album.name.clone())
            .unwrap_or_default(),
        duration_secs: track.duration_ms.unwrap_or_default() / 1_000,
    }
}

pub(crate) fn validate_request(
    resources: &[PlaybackResource],
    start_index: usize,
) -> Result<(), UserMessage> {
    validate_size(resources.len(), start_index)?;
    for resource in resources {
        validate_uri(&resource.uri)?;
    }
    Ok(())
}

pub(crate) fn validate_size(len: usize, start_index: usize) -> Result<(), UserMessage> {
    if len == 0 {
        return Err(MessageCode::NothingToPlay.into());
    }
    if start_index >= len {
        return Err("Playback start index is out of range.".into());
    }
    Ok(())
}

fn validate_uri(uri: &str) -> Result<(), UserMessage> {
    if uri.len() > MAX_RESOURCE_URI_BYTES {
        return Err("Playback resource URI is too long.".into());
    }
    if uri.starts_with("file://") {
        return Ok(());
    }
    // Check the common fixed prefixes directly. The alphanumeric check also
    // rejects any extra fields, including a trailing colon.
    let valid_id = |id: &str| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_alphanumeric());
    if uri
        .strip_prefix("spotify:track:")
        .or_else(|| uri.strip_prefix("spotify:episode:"))
        .is_some_and(valid_id)
    {
        return Ok(());
    }
    if uri.strip_prefix("spotify:chapter:").is_some_and(valid_id) {
        return Err(MessageCode::AudiobooksUnsupported.into());
    }
    Err("Playback resource URI is invalid or unsupported.".into())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use retune_core::model::{NewTrack, SourceId};

    use super::*;
    use crate::playlists::{CachedPlaylist, CachedTrack, PlaylistSession, TRACK_METADATA_VERSION};

    fn add(library: &mut Library, uri: &str, name: &str) -> u64 {
        library
            .add(NewTrack {
                uri: uri.into(),
                source: SourceId::Music,
                name: name.into(),
                art: "canonical artist".into(),
                alb: "canonical album".into(),
                duration: Duration::from_secs(42),
                ..NewTrack::default()
            })
            .0
    }

    fn resource(id: u64, uri: &str) -> PlaybackResource {
        PlaybackResource {
            id,
            uri: uri.into(),
        }
    }

    #[test]
    fn single_and_multi_uri_lookups_keep_the_first_match() {
        let candidates = [("other", &0), ("a", &1), ("a", &2), ("b", &3)];
        for requested in [HashSet::from(["a"]), HashSet::from(["a", "b"])] {
            let found = first_matches(&requested, candidates.into_iter());
            assert_eq!(found.len(), requested.len());
            assert_eq!(*found["a"], 1);
        }
    }

    #[test]
    fn pinned_display_plays_the_clicked_order_and_rejects_expired_handles() {
        let mut library = Library::new();
        add(&mut library, "file:///a", "A");
        add(&mut library, "file:///b", "B");
        let snapshot = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let sessions = Mutex::new(crate::browse::BrowseSession::default());
        let revision = sessions
            .lock()
            .unwrap()
            .version_for(&snapshot, SourceId::Music);
        let indexes = sessions.lock().unwrap().indexes().clone();
        let index = &BrowseIndex::build(snapshot.library(), SourceId::Music, 1 << 20).unwrap();
        let show = |desc| {
            let sort = crate::track_order::TrackSort {
                column: Some(crate::track_order::SortColumn::Name),
                desc,
                ignore_leading_the: false,
            };
            crate::browse::display_order(
                &snapshot, &sessions, revision, &indexes, index, sort, None,
            )
            .0
            .revision
        };
        let token = show(true);
        let pinned = sessions
            .lock()
            .unwrap()
            .pinned_order(revision, token)
            .unwrap();
        let next = show(false);
        let resolve = |id| {
            resolve_library_display(
                LibraryOrder::Display(id),
                Some(1),
                snapshot.library(),
                index,
                Some(&pinned),
            )
        };
        assert!(resolve(next).is_err());
        let expected = resolve_library(
            LibraryOrder::Positions(vec![1, 0]),
            Some(1),
            snapshot.library(),
            index,
        )
        .unwrap();
        assert_eq!(resolve(token).unwrap(), expected);
    }

    #[test]
    fn indexed_playback_keeps_display_order_and_explicit_disabled_target() {
        let mut library = Library::new();
        let last = add(&mut library, "file:///last", "last");
        library.add(NewTrack {
            source: SourceId::Podcasts,
            uri: "file:///other".into(),
            ..Default::default()
        });
        let first = library.add(NewTrack {
            uri: "file:///first".into(),
            art: "AAA".into(),
            ..Default::default()
        });
        let index = BrowseIndex::build(&library, SourceId::Music, usize::MAX).unwrap();
        let resolve = |library: &Library, order, start| {
            let (positions, start) = resolve_library(order, start, library, &index).unwrap();
            (
                positions
                    .into_iter()
                    .map(|i| {
                        let t = &library.tracks()[i];
                        SnapshotTrack::from_library(t.id.0, t)
                    })
                    .collect::<Vec<_>>(),
                start,
            )
        };
        let (tracks, start) = resolve(&library, LibraryOrder::Source, Some(1));
        assert_eq!((tracks[0].id, tracks[1].id, start), (first.0, last, 1));
        let order = || LibraryOrder::Positions(vec![1, 0, 1, 0]);
        let (tracks, _) = resolve(&library, order(), None);
        assert_eq!(
            tracks.iter().map(|t| t.id).collect::<Vec<_>>(),
            [last, first.0, last, first.0]
        );
        library.set_track_enabled(first, false).unwrap();
        let (tracks, start) = resolve(&library, order(), Some(3));
        assert_eq!(
            tracks.iter().map(|t| t.id).collect::<Vec<_>>(),
            [last, last, first.0]
        );
        assert_eq!(start, 2);
        let (tracks, _) = resolve(&library, order(), None);
        assert_eq!(tracks.len(), 2);
        for rows in [vec![], vec![2], vec![0]] {
            assert!(
                resolve_library(LibraryOrder::Positions(rows), None, &library, &index).is_err()
            );
        }
        assert!(resolve_library(LibraryOrder::Source, Some(2), &library, &index).is_err());
    }

    #[test]
    fn local_resources_require_exact_membership_and_use_canonical_metadata() {
        let mut library = Library::new();
        add(&mut library, "file:///music/song.flac", "canonical name");
        let library = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let resolved = resolve_cached(
            &[resource(999, "file:///music/song.flac")],
            0,
            &library,
            &PlaylistCache::default(),
            &Mutex::default(),
        )
        .unwrap()
        .tracks
        .pop()
        .flatten()
        .unwrap();
        assert_eq!(
            (resolved.id, resolved.name.as_str()),
            (999, "canonical name")
        );
        assert!(resolve_cached(
            &[resource(1, "file:///etc/passwd")],
            0,
            &library,
            &PlaylistCache::default(),
            &Mutex::default(),
        )
        .is_err());
    }

    #[test]
    fn spotify_uris_require_exact_kinds_and_one_ascii_id() {
        for kind in ["track", "episode"] {
            let prefix = format!("spotify:{kind}:");
            assert!(validate_uri(&format!("{prefix}a09Z")).is_ok());
            for bad in ["", "a:", "a:b", "é", "a-b", "a ", "a\0"] {
                assert!(validate_uri(&format!("{prefix}{bad}")).is_err());
            }
        }
        for uri in [
            "spotify:tracks:a",
            "Spotify:track:a",
            "spotify:album:a",
            "spotify:chapter:a:",
        ] {
            assert_eq!(
                validate_uri(uri).unwrap_err().message,
                "Playback resource URI is invalid or unsupported."
            );
        }
    }

    #[test]
    fn queue_validation_preserves_duplicates_and_rejects_bad_kinds_and_bounds() {
        let mut library = Library::new();
        add(&mut library, "spotify:track:abc123", "one");
        let library = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let resources = vec![
            resource(1, "spotify:track:abc123"),
            resource(2, "spotify:track:abc123"),
        ];
        assert_eq!(
            resolve_cached(
                &resources,
                1,
                &library,
                &PlaylistCache::default(),
                &Mutex::default(),
            )
            .unwrap()
            .tracks
            .len(),
            2
        );
        assert_eq!(
            resolve_cached(
                &[resource(1, "spotify:chapter:abc")],
                0,
                &library,
                &PlaylistCache::default(),
                &Mutex::default(),
            )
            .unwrap_err()
            .reason,
            MessageCode::AudiobooksUnsupported
        );
        assert!(resolve_cached(
            &[resource(1, "spotify:album:abc")],
            0,
            &library,
            &PlaylistCache::default(),
            &Mutex::default(),
        )
        .is_err());
        assert_eq!(
            resolve_cached(
                &vec![resource(1, "spotify:track:abc123"); 1_001],
                0,
                &library,
                &PlaylistCache::default(),
                &Mutex::default(),
            )
            .unwrap()
            .tracks
            .len(),
            1_001
        );
        assert_eq!(
            resolve_cached(
                &vec![resource(1, "spotify:track:abc"); 100_001],
                0,
                &library,
                &PlaylistCache::default(),
                &Mutex::default(),
            )
            .unwrap()
            .tracks
            .len(),
            100_001
        );
        assert!(resolve_cached(
            &resources,
            resources.len(),
            &library,
            &PlaylistCache::default(),
            &Mutex::default(),
        )
        .is_err());
    }

    #[test]
    fn playlist_positions_are_bound_to_both_snapshots_and_preserve_occurrences() {
        let mut library = Library::new();
        let uri = "spotify:track:inLibrary".to_string();
        let id = library.add(retune_core::model::NewTrack {
            uri: uri.clone(),
            ..Default::default()
        });
        let view = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let outside = "spotify:track:outside".to_string();
        let cache = PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "list".into(),
                name: "List".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 4,
                shadow: None,
                tracks: vec![outside.clone(), uri.clone(), outside, uri].into(),
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };
        let mut request = PlaylistQueue {
            positions: None,
            id: "list".into(),
            generation: 0,
            metadata: view.metadata,
        };
        let snapshot = PlaylistSession::new(cache).snapshot().unwrap();
        let resolve = |req: &PlaylistQueue, index| {
            resolve_playlist(req, &snapshot, &view, Some(index), &Mutex::default())
        };
        let PlaylistResolution::Mixed(rows) = resolve(&request, 3).unwrap() else {
            panic!()
        };
        assert_eq!(rows.tracks[1].as_ref().unwrap().id, id.0);
        assert_eq!(rows.tracks[3].as_ref().unwrap().id, id.0);
        assert_eq!(rows.missing[0].1.id, 1 << 40);
        assert_eq!(rows.missing[1].1.id, (1 << 40) + 2);
        assert!(resolve(&request, 4).is_err());
        assert!(request.is_current(&snapshot, &view));
        request.generation += 1;
        assert!(!request.is_current(&snapshot, &view));
        assert!(resolve(&request, 3).is_err());
        request.generation -= 1;
        request.positions = Some(vec![2, 0, 3, 1]);
        let PlaylistResolution::Mixed(sorted) = resolve(&request, 1).unwrap() else {
            panic!()
        };
        assert_eq!(sorted.missing[0].1.id, (1 << 40) + 2);
        assert_eq!(sorted.missing[1].1.id, 1 << 40);
        assert_eq!(sorted.tracks[2].as_ref().unwrap().id, id.0);
        request.metadata += 1;
        assert!(!request.is_current(&snapshot, &view));
        assert!(resolve(&request, 3).is_err());
    }

    #[test]
    fn indexed_playlist_keeps_the_clicked_disabled_occurrence_in_display_order() {
        let mut library = Library::new();
        let a = "spotify:track:a".to_owned();
        let b = "spotify:track:b".to_owned();
        let id = library.add(NewTrack {
            uri: a.clone(),
            ..Default::default()
        });
        library.add(NewTrack {
            uri: b.clone(),
            ..Default::default()
        });
        library.set_track_enabled(id, false).unwrap();
        let view = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let cache = PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "list".into(),
                name: "List".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 4,
                shadow: None,
                tracks: vec![a.clone(), a, b.clone(), b].into(),
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };
        let request = PlaylistQueue {
            positions: Some(vec![0, 3, 1, 2]),
            id: "list".into(),
            generation: 0,
            metadata: view.metadata,
        };
        let snapshot = PlaylistSession::new(cache).snapshot().unwrap();
        let plan = |start| {
            let PlaylistResolution::Indexed(queue, index) =
                resolve_playlist(&request, &snapshot, &view, start, &Mutex::default()).unwrap()
            else {
                panic!("expected a lazy catalog queue")
            };
            (queue.library_positions().unwrap().to_vec(), index)
        };
        assert_eq!(plan(Some(2)), (vec![1, 0, 1], 1));
        assert_eq!(plan(None), (vec![1, 1], 0));
    }

    #[test]
    fn indexed_and_cold_requests_keep_duplicates_misses_and_explicit_ids() {
        let mut library = Library::new();
        add(&mut library, "spotify:track:a", "A");
        let view = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let input = [
            resource(7, "spotify:track:a"),
            resource(8, "spotify:track:b"),
            resource(9, "spotify:track:a"),
        ];
        let resolve = || {
            resolve_cached(
                &input,
                2,
                &view,
                &PlaylistCache::default(),
                &Mutex::default(),
            )
            .unwrap()
        };
        let cold = resolve();
        assert!(!view.has_uri_index());
        assert_eq!(view.position_at_uri("spotify:track:a"), Some(0));
        for rows in [cold, resolve()] {
            assert_eq!(rows.tracks[0].as_ref().unwrap().id, 7);
            assert_eq!(rows.tracks[2].as_ref().unwrap().id, 9);
            assert_eq!(rows.missing.len(), 1);
            assert_eq!(rows.missing[0].0, 1);
        }
    }

    #[test]
    fn cached_resolution_uses_the_first_playlist_match() {
        let playlist = |id: &str, name: &str| CachedPlaylist {
            id: id.into(),
            name: id.into(),
            snapshot_id: id.into(),
            owned: true,
            owner: None,
            track_count: 1,
            tracks: vec!["spotify:track:same".into()].into(),
            shadow: None,
            track_metadata_version: TRACK_METADATA_VERSION,
            spotify_tracks: vec![CachedTrack {
                uri: "spotify:track:same".into(),
                name: name.into(),
                art: String::new(),
                alb: String::new(),
                duration: 1_000,
                disc_no: None,
                track_no: None,
                release_date: None,
            }]
            .into(),
        };
        let playlists = PlaylistCache {
            playlists: vec![playlist("first", "First"), playlist("second", "Second")],
        };

        let resolved = resolve_cached(
            &[resource(1, "spotify:track:same")],
            0,
            &crate::library::LibrarySession::new(Library::new()).browse_snapshot(None),
            &playlists,
            &Mutex::default(),
        )
        .unwrap()
        .tracks;

        assert_eq!(resolved[0].as_ref().unwrap().name, "First");
    }

    #[test]
    fn finish_keeps_selected_disabled_track_and_filters_other_disabled_tracks() {
        let tracks = [1, 2, 3]
            .map(|id| SnapshotTrack {
                id,
                uri: format!("spotify:track:id{id}"),
                name: String::new(),
                art: String::new(),
                alb: String::new(),
                duration_secs: 1,
            })
            .to_vec();
        let (collection, index) = finish(tracks.clone(), None, &[false, false, true]).unwrap();
        assert_eq!(
            collection.iter().map(|track| track.id).collect::<Vec<_>>(),
            [3]
        );
        assert_eq!(index, 0);
        assert!(finish(tracks.clone(), None, &[false, false, false]).is_err());
        let (tracks, index) = finish(tracks, Some(1), &[false, false, true]).unwrap();
        assert_eq!(
            tracks.iter().map(|track| track.id).collect::<Vec<_>>(),
            [2, 3]
        );
        assert_eq!(index, 0);
    }

    #[test]
    #[ignore = "responsiveness benchmark; run with --release --ignored --nocapture"]
    fn audit_playback_resolution_costs() {
        use std::{hint::black_box, time::Instant};

        let mut library = Library::new();
        library.add_all((0..50_000).map(|index| NewTrack {
            uri: format!("spotify:track:library{index}"),
            name: format!("Library {index}"),
            ..NewTrack::default()
        }));
        let playlist_tracks = (0..50_000)
            .map(|index| CachedTrack {
                uri: format!("spotify:track:playlist{index}"),
                name: format!("Playlist {index}"),
                art: String::new(),
                alb: String::new(),
                duration: 1_000,
                disc_no: None,
                track_no: None,
                release_date: None,
            })
            .collect::<Vec<_>>();
        let playlists = PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "large".into(),
                name: "Large".into(),
                snapshot_id: "large".into(),
                owned: true,
                owner: None,
                track_count: playlist_tracks.len(),
                tracks: playlist_tracks
                    .iter()
                    .map(|track| track.uri.clone())
                    .collect::<Vec<_>>()
                    .into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: playlist_tracks.into(),
            }],
        };
        let catalog = Mutex::default();
        let session = crate::library::LibrarySession::new(library);
        let view = session.browse_snapshot(None);
        assert_eq!(
            view.position_at_uri("spotify:track:library49999"),
            Some(49999)
        );
        let cases = [
            (
                "last-library",
                vec![resource(1, "spotify:track:library49999")],
            ),
            (
                "last-playlist",
                vec![resource(2, "spotify:track:playlist49999")],
            ),
            (
                "album-tail",
                (49980..50000)
                    .map(|i| resource(i, &format!("spotify:track:library{i}")))
                    .collect(),
            ),
            (
                "one-library-large-caches",
                vec![resource(0, "spotify:track:library0")],
            ),
            (
                "library-50000",
                (0..50_000)
                    .map(|index| resource(index, &format!("spotify:track:library{index}")))
                    .collect(),
            ),
            (
                "mixed-5000",
                (0..2_500)
                    .flat_map(|index| {
                        [
                            resource(index, &format!("spotify:track:library{index}")),
                            resource(index, &format!("spotify:track:playlist{index}")),
                        ]
                    })
                    .collect(),
            ),
        ];
        for (name, resources) in cases {
            let run = || {
                let PreparedRows {
                    tracks, enabled, ..
                } = resolve_cached(&resources, 0, &view, &playlists, &catalog).unwrap();
                let tracks = tracks.into_iter().collect::<Option<Vec<_>>>().unwrap();
                finish(tracks, Some(0), &enabled).unwrap().0
            };
            let expected = resources
                .iter()
                .map(|resource| resource.uri.as_str())
                .collect::<Vec<_>>();
            let actual = run();
            assert_eq!(
                actual
                    .iter()
                    .map(|track| track.uri.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
            let mut samples = Vec::with_capacity(7);
            for _ in 0..7 {
                let start = Instant::now();
                black_box(run());
                samples.push(start.elapsed().as_secs_f64() * 1_000.0);
            }
            samples.sort_by(f64::total_cmp);
            println!(
                "PLAYBACK fixture=responsiveness-v1 case={name} samples=7 median_ms={:.6} min={:.3} max={:.3}",
                samples[3], samples[0], samples[6]
            );
        }
    }
    #[test]
    #[ignore = "release session timing"]
    fn audit_session_paths() {
        fn measure<T>(label: &str, n: u32, mut run: impl FnMut() -> T) {
            use std::{hint::black_box, time::Instant};
            black_box(run());
            let mut samples = (0..21)
                .map(|_| {
                    let now = Instant::now();
                    for _ in 0..n {
                        black_box(run());
                    }
                    now.elapsed() / n
                })
                .collect::<Vec<_>>();
            samples.sort();
            eprintln!("{label} median {:?}", samples[10]);
        }
        let mut library = Library::new();
        library.add_all((0..50000).map(|i| NewTrack {
            uri: format!("spotify:track:{i:022}"),
            name: format!("Song {i}"),
            ..Default::default()
        }));
        let uris = library
            .tracks()
            .iter()
            .take(10000)
            .map(|t| t.uri.clone())
            .collect::<Vec<_>>();
        let cache: PlaylistCache = serde_json::from_value(serde_json::json!({
            "playlists": [{
                "id": "list", "name": "Mix", "owned": true,
                "snapshot_id": "s", "tracks": uris
            }]
        }))
        .unwrap();
        let session = crate::library::LibrarySession::new(library);
        let view = session.browse_snapshot(None);
        let index = BrowseIndex::build(view.library(), SourceId::Music, usize::MAX).unwrap();
        let snapshot = PlaylistSession::new(cache).snapshot().unwrap();
        let mut request = PlaylistQueue {
            positions: None,
            id: "list".into(),
            generation: snapshot.generation(),
            metadata: view.metadata,
        };
        let catalog = Mutex::default();
        measure("snapshot", 50000, || session.browse_snapshot(Some(0)));
        measure("library", 20, || {
            resolve_library(LibraryOrder::Source, Some(50), view.library(), &index).unwrap()
        });
        measure("uncached mapping", 20, || {
            view.playlist_positions().clear();
            resolve_playlist(&request, &snapshot, &view, Some(50), &catalog).unwrap()
        });
        measure("playlist", 20, || {
            resolve_playlist(&request, &snapshot, &view, Some(50), &catalog).unwrap()
        });
        request.positions = Some((0..10000).rev().collect());
        measure("reverse", 20, || {
            resolve_playlist(&request, &snapshot, &view, Some(50), &catalog).unwrap()
        });
    }
}

#[cfg(test)]
mod provider_tests {
    use std::time::Duration;

    use retune_core::model::{NewTrack, SourceId};
    use retune_spotify::client::{fake_client, Response};

    use super::*;
    use crate::playlists::{CachedPlaylist, CachedTrack, PlaylistCache, TRACK_METADATA_VERSION};

    fn resource(id: u64, uri: &str) -> PlaybackResource {
        PlaybackResource {
            id,
            uri: uri.into(),
        }
    }

    fn playlist_track(uri: &str, name: &str) -> PlaylistCache {
        PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 1,
                tracks: vec![uri.into()].into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: vec![CachedTrack {
                    uri: uri.into(),
                    name: name.into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 42_000,
                    disc_no: None,
                    track_no: None,
                    release_date: None,
                }]
                .into(),
            }],
        }
    }

    #[tokio::test]
    async fn catalog_fills_only_playlist_misses_and_preserves_duplicate_entries() {
        let mut catalog = SpotifyCatalog::default();
        for uri in ["spotify:track:a", "spotify:track:b"] {
            catalog.observe_track(&retune_spotify::client::Track {
                uri: uri.into(),
                name: "Catalog".into(),
                duration_ms: Some(10000),
                track_number: Some(1),
                disc_number: Some(1),
                album: None,
                artists: vec![],
            });
        }
        let client = fake_client(Vec::<Response>::new(), "");
        let (tracks, _) = resolve_resources(
            vec![
                resource(1, "spotify:track:b"),
                resource(2, "spotify:track:a"),
                resource(3, "spotify:track:b"),
            ],
            Some(0),
            crate::library::LibrarySession::new(Library::new()).browse_snapshot(None),
            playlist_track("spotify:track:a", "Playlist").into(),
            Arc::new(Mutex::new(catalog)),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!(
            tracks
                .iter()
                .map(|t| (t.id, t.name.as_str()))
                .collect::<Vec<_>>(),
            [(1, "Catalog"), (2, "Playlist"), (3, "Catalog")]
        );
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn resolver_hydrates_episode_and_track_from_playlist_metadata() {
        let client = fake_client(Vec::<Response>::new(), "");
        for (uri, name) in [
            ("spotify:episode:episode1", "Episode"),
            ("spotify:track:track1", "Playlist Track"),
        ] {
            let (tracks, index) = resolve_resources(
                vec![resource(7, uri)],
                Some(0),
                crate::library::LibrarySession::new(Library::new()).browse_snapshot(None),
                playlist_track(uri, name).into(),
                Default::default(),
                Some(&client),
            )
            .await
            .unwrap();
            assert_eq!((tracks[0].id, tracks[0].name.as_str(), index), (7, name, 0));
        }
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn resolver_hydrates_an_uncached_spotify_track_from_the_provider() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({
                    "uri": "spotify:track:track2",
                    "name": "Remote Track",
                    "duration_ms": 42000,
                    "artists": [{"id": "artist1", "name": "Artist"}],
                    "album": {"id": "album1", "uri": "spotify:album:album1", "name": "Album"}
                }),
            )],
            "",
        );
        let (tracks, index) = resolve_resources(
            vec![
                resource(8, "spotify:track:track2"),
                resource(9, "spotify:track:track2"),
            ],
            Some(1),
            crate::library::LibrarySession::new(Library::new()).browse_snapshot(None),
            PlaylistCache::default().into(),
            Default::default(),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!((tracks[0].id, tracks[0].name.as_str()), (8, "Remote Track"));
        assert_eq!(index, 1);
        assert_eq!((tracks[1].id, tracks[1].name.as_str()), (9, "Remote Track"));
        assert_eq!(client.transport().requests().len(), 1);
    }

    #[tokio::test]
    async fn resolver_preserves_a_mixed_local_and_spotify_queue() {
        let mut library = Library::new();
        library.add(NewTrack {
            uri: "file:///music/local.flac".into(),
            source: SourceId::Music,
            name: "Local".into(),
            duration: Duration::from_secs(10),
            ..NewTrack::default()
        });
        let client = fake_client(Vec::<Response>::new(), "");
        let resources = [
            resource(999, "file:///music/local.flac"),
            resource(9, "spotify:track:track3"),
        ];
        let (tracks, index) = resolve_resources(
            resources.to_vec(),
            Some(1),
            crate::library::LibrarySession::new(library).browse_snapshot(None),
            playlist_track("spotify:track:track3", "Spotify").into(),
            Default::default(),
            Some(&client),
        )
        .await
        .unwrap();
        assert_eq!(
            tracks.iter().map(|track| track.id).collect::<Vec<_>>(),
            vec![999, 9]
        );
        assert_eq!(index, 1);
        assert!(client.transport().requests().is_empty());
    }
}
