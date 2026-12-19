//! Incremental Last.fm play attribution and unresolved review rows.
use super::review::{
    add_variant,
    model::{LastFmMappings, ParsedScrobble, SourceRow},
    normalize_for_match, source_album_key, source_id,
};
use retune_core::model::Library;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrobbleMetadata {
    pub artist: String,
    pub album: String,
    pub track: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedScrobbleReceipt {
    pub corrected: ScrobbleMetadata,
    pub submitted: ScrobbleMetadata,
    pub timestamp: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalScrobble {
    pub artist: String,
    pub album: String,
    pub track: String,
    pub timestamp: u64,
    #[serde(default)]
    pub submitted: Option<ScrobbleMetadata>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReconciliationResult {
    pub increments: BTreeMap<String, u64>,
    pub latest: BTreeMap<String, u64>,
    pub unresolved: Vec<ExternalScrobble>,
    pub consumed_receipts: Vec<AcceptedScrobbleReceipt>,
}
fn metadata_matches_event(metadata: &ScrobbleMetadata, event: &ExternalScrobble) -> bool {
    let matches = |candidate: &ScrobbleMetadata| {
        normalize_for_match(&metadata.artist) == normalize_for_match(&candidate.artist)
            && normalize_for_match(&metadata.album) == normalize_for_match(&candidate.album)
            && normalize_for_match(&metadata.track) == normalize_for_match(&candidate.track)
    };
    matches(&ScrobbleMetadata {
        artist: event.artist.clone(),
        album: event.album.clone(),
        track: event.track.clone(),
    }) || event.submitted.as_ref().is_some_and(matches)
}

fn mapped_target(event: &ExternalScrobble, mappings: &LastFmMappings) -> Option<Option<String>> {
    let track_key = source_id(&event.artist, &event.album, &event.track);
    if mappings
        .ignored_albums
        .contains(&source_album_key(&event.artist, &event.album))
        || mappings
            .ignored_artists
            .contains(&normalize_for_match(&event.artist))
    {
        return Some(None);
    }
    if let Some(uri) = mappings.track_mappings.get(&track_key) {
        return Some(Some(uri.clone()));
    }
    mappings
        .album_mappings
        .get(&source_album_key(&event.artist, &event.album))
        .and_then(|mapping| {
            mapping
                .track_uris_by_name
                .get(&normalize_for_match(&event.track))
                .cloned()
        })
        .map(Some)
}

pub fn reconcile_incremental(
    events: &[ExternalScrobble],
    receipts: &[AcceptedScrobbleReceipt],
    mappings: &LastFmMappings,
    available_library_uris: &BTreeSet<String>,
    from: u64,
    to: u64,
) -> ReconciliationResult {
    let mut result = ReconciliationResult::default();
    let mut consumed = vec![false; receipts.len()];
    for event in events
        .iter()
        .filter(|event| event.timestamp >= from && event.timestamp < to)
    {
        if let Some(index) = receipts.iter().enumerate().find_map(|(index, receipt)| {
            (!consumed[index]
                && receipt.timestamp == event.timestamp
                && (metadata_matches_event(&receipt.corrected, event)
                    || metadata_matches_event(&receipt.submitted, event)))
            .then_some(index)
        }) {
            consumed[index] = true;
            result.consumed_receipts.push(receipts[index].clone());
            continue;
        }
        let Some(target) = mapped_target(event, mappings) else {
            result.unresolved.push(event.clone());
            continue;
        };
        let Some(target) = target else {
            continue;
        };
        if !available_library_uris.contains(&target) {
            result.unresolved.push(event.clone());
            continue;
        }
        result
            .increments
            .entry(target.clone())
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
        result
            .latest
            .entry(target)
            .and_modify(|latest| *latest = (*latest).max(event.timestamp))
            .or_insert(event.timestamp);
    }
    result
}

pub fn apply_incremental_updates(
    library: &mut Library,
    increments: &BTreeMap<String, u64>,
    latest: &BTreeMap<String, u64>,
) {
    for (uri, increment) in increments {
        library.merge_history_additive(uri, *increment, None, latest.get(uri).copied());
    }
}

fn incremental_source_id(source_key: &str) -> String {
    format!("incremental:{source_key}")
}

pub fn aggregate_incremental_scrobbles(
    rows: &mut Vec<SourceRow>,
    source_keys: &mut BTreeMap<String, String>,
    scrobbles: &[ExternalScrobble],
) {
    let mut row_indices = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            source_keys
                .get(&row.stable_id)
                .map(|source_key| (source_key.clone(), index))
        })
        .collect::<HashMap<_, _>>();
    for scrobble in scrobbles {
        let source_key = source_id(&scrobble.artist, &scrobble.album, &scrobble.track);
        let stable_id = incremental_source_id(&source_key);
        let index = if let Some(index) = row_indices.get(&source_key).copied() {
            index
        } else {
            let index = rows.len();
            rows.push(SourceRow {
                stable_id: stable_id.clone(),
                artist: scrobble.artist.clone(),
                album: scrobble.album.clone(),
                track: scrobble.track.clone(),
                variants: Vec::new(),
                play_count: 0,
                earliest: scrobble.timestamp,
                latest: scrobble.timestamp,
            });
            source_keys.insert(stable_id, source_key.clone());
            row_indices.insert(source_key, index);
            index
        };
        add_variant(
            &mut rows[index],
            &ParsedScrobble {
                artist: scrobble.artist.clone(),
                album: scrobble.album.clone(),
                track: scrobble.track.clone(),
                timestamp: scrobble.timestamp,
            },
        );
    }
}
