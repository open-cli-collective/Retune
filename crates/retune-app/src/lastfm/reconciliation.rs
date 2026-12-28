//! Incremental Last.fm play attribution and unresolved review rows.
use super::review::model::{ApplyPlan, HistoryUpdate};
use super::review::{
    model::{ImportPhase, LastFmImportSessionV2, LastFmMappings, SourceRow},
    normalize_for_match, record_variant, source_album_key, source_id, QueueChanges,
    ReviewClusterCache,
};
use crate::message::UserMessage;
use retune_core::model::{AlbumKey, HistoryChange, HistoryCount, Library, Rating, TrackEdit};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::{BTreeMap, HashMap, HashSet};
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrobbleMetadata {
    pub artist: String,
    pub album: String,
    pub track: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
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

// The keys borrow one pass's input. Bound auxiliary memory even when
// every play has different metadata.
const MAX_SPELLINGS: usize = 4096;
impl ExternalScrobble {
    fn spelling(&self) -> (&str, &str, &str) {
        (&self.artist, &self.album, &self.track)
    }
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Ignored,
    Unresolved,
    Track(&'a str),
}

fn mapped_target<'a>(
    event: &ExternalScrobble,
    mappings: &'a LastFmMappings,
    available: &impl Fn(&str) -> bool,
) -> Target<'a> {
    let album = (!mappings.ignored_albums.is_empty() || !mappings.album_mappings.is_empty())
        .then(|| source_album_key(&event.artist, &event.album));
    if album
        .as_ref()
        .is_some_and(|key| mappings.ignored_albums.contains(key))
        || (!mappings.ignored_artists.is_empty()
            && mappings
                .ignored_artists
                .contains(&normalize_for_match(&event.artist)))
    {
        return Target::Ignored;
    }
    let direct = if mappings.track_mappings.is_empty() {
        None
    } else {
        mappings
            .track_mappings
            .get(&source_id(&event.artist, &event.album, &event.track))
    };
    let uri = direct.or_else(|| {
        mappings
            .album_mappings
            .get(album.as_ref()?)?
            .track_uris_by_name
            .get(&normalize_for_match(&event.track))
    });
    match uri {
        Some(uri) if available(uri) => Target::Track(uri),
        _ => Target::Unresolved,
    }
}

#[cfg(test)]
pub fn reconcile_incremental<'a>(
    events: impl IntoIterator<Item = &'a ExternalScrobble>,
    receipts: &[AcceptedScrobbleReceipt],
    mappings: &LastFmMappings,
    available_library_uris: &BTreeSet<String>,
    from: u64,
    to: u64,
) -> ReconciliationResult {
    reconcile_with(
        events,
        receipts,
        mappings,
        |uri| available_library_uris.contains(uri),
        from,
        to,
    )
}

/// Remote history includes archived identities. Manual mapping sweeps use
/// only visible tracks, as before. Defer both indexes until a mapping hits.
pub fn reconcile_history<'a>(
    events: impl IntoIterator<Item = &'a ExternalScrobble>,
    receipts: &[AcceptedScrobbleReceipt],
    mappings: &LastFmMappings,
    catalog: &crate::library::BrowseSnapshot,
) -> ReconciliationResult {
    let archived = std::cell::OnceCell::new();
    reconcile_with(
        events,
        receipts,
        mappings,
        |uri| {
            let canonical = catalog.library().canonical_uri(uri);
            catalog.position_at_uri(canonical).is_some()
                || archived
                    .get_or_init(|| {
                        catalog
                            .library()
                            .removed_tracks()
                            .iter()
                            .map(|t| t.uri.as_str())
                            .collect::<std::collections::HashSet<_>>()
                    })
                    .contains(canonical)
        },
        0,
        u64::MAX,
    )
}

pub fn reconcile_visible(
    backlog: &[ExternalScrobble],
    mappings: &LastFmMappings,
    catalog: &crate::library::BrowseSnapshot,
) -> ReconciliationResult {
    reconcile_with(
        backlog,
        &[],
        mappings,
        |uri| catalog.resolved_track(uri).is_some(),
        0,
        u64::MAX,
    )
}

fn reconcile_with<'a>(
    events: impl IntoIterator<Item = &'a ExternalScrobble>,
    receipts: &[AcceptedScrobbleReceipt],
    mappings: &LastFmMappings,
    available: impl Fn(&str) -> bool,
    from: u64,
    to: u64,
) -> ReconciliationResult {
    let mut result = ReconciliationResult::default();
    let mut targets = HashMap::new();
    let has_rules = !(mappings.ignored_artists.is_empty()
        && mappings.ignored_albums.is_empty()
        && mappings.track_mappings.is_empty()
        && mappings.album_mappings.is_empty());
    let mut matcher = super::receipts::ReceiptMatcher::new(receipts);
    for event in events
        .into_iter()
        .filter(|event| event.timestamp >= from && event.timestamp < to)
    {
        if let Some(receipt) = matcher.take(event) {
            result.consumed_receipts.push(receipt.clone());
            continue;
        }
        // Receipts are consumed per event. Only the mapping result is stable
        // across plays with identical metadata in this reconciliation.
        let target = if !has_rules {
            Target::Unresolved
        } else if let Some(&known) = targets.get(&event.spelling()) {
            known
        } else {
            let resolved = mapped_target(event, mappings, &available);
            if targets.len() < MAX_SPELLINGS {
                targets.insert(event.spelling(), resolved);
            }
            resolved
        };
        let target = match target {
            Target::Ignored => continue,
            Target::Unresolved => {
                result.unresolved.push(event.clone());
                continue;
            }
            Target::Track(uri) => uri,
        };
        result
            .increments
            .entry(target.to_owned())
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
        result
            .latest
            .entry(target.to_owned())
            .and_modify(|latest| *latest = (*latest).max(event.timestamp))
            .or_insert(event.timestamp);
    }
    result
}

#[cfg(test)]
pub fn apply_incremental_updates(
    library: &mut Library,
    increments: &BTreeMap<String, u64>,
    latest: &BTreeMap<String, u64>,
) {
    library.apply_play_increments(increments, latest);
}

/// Only data needed for the local stage crosses into the blocking transaction.
pub struct LocalEdits {
    history: Vec<HistoryUpdate>,
    tracks: Vec<String>,
    whole_album: bool,
    genre: Option<String>,
    rating: Option<u8>,
}
impl ApplyPlan {
    pub fn local_edits(&self) -> Option<LocalEdits> {
        (!self.updates.is_empty() || !self.metadata_uris.is_empty()).then(|| LocalEdits {
            history: self.updates.clone(),
            tracks: self.metadata_uris.clone(),
            whole_album: self.options.whole_album,
            genre: self.options.genre.clone(),
            rating: self.options.rating,
        })
    }
}
impl LocalEdits {
    pub fn apply(self, library: &mut Library) -> Result<(), UserMessage> {
        apply_metadata(
            library,
            &self.tracks,
            self.whole_album,
            self.genre.as_deref(),
            self.rating,
        )?;
        apply_history_updates(library, &self.history);
        Ok(())
    }
}

pub fn apply_history_updates(library: &mut Library, updates: &[HistoryUpdate]) {
    let changes = updates
        .iter()
        .map(|update| HistoryChange {
            uri: &update.uri,
            count: HistoryCount::AtLeast(update.play_count),
            earliest: update.earliest,
            latest: update.latest,
        })
        .collect::<Vec<_>>();
    library.apply_history(&changes);
}

pub fn apply_metadata(
    library: &mut Library,
    tracks: &[String],
    whole_album: bool,
    genre: Option<&str>,
    rating: Option<u8>,
) -> Result<(), UserMessage> {
    let genre = genre.map(str::trim).filter(|genre| !genre.is_empty());
    let rating = rating
        .map(|stars| Rating::new(stars).ok_or("Rating must be between 1 and 5."))
        .transpose()?;
    if genre.is_none() && rating.is_none() {
        return Ok(());
    }
    let mut ids = library
        .active_ids_for_uris(tracks)
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    if genre.is_some() || !whole_album {
        let edit = TrackEdit {
            cat: genre.map(str::to_owned),
            ..Default::default()
        };
        library
            .edit_all(&ids, &edit, rating.filter(|_| !whole_album).map(Some))
            .map_err(|error| error.to_string())?;
    }
    if let Some((stars, first)) = rating
        .filter(|_| whole_album)
        .zip(ids.first().and_then(|id| library.get(*id)))
    {
        library.set_album_rating(AlbumKey::of(first), Some(stars));
    }
    Ok(())
}

fn incremental_source_id(source_key: &str) -> String {
    format!("incremental:{source_key}")
}

/// Older versions left synced songs in the history under their incremental
/// IDs. A new play of one of those songs needs an ID of its own.
pub(super) fn history_ids(session: &LastFmImportSessionV2) -> HashSet<&str> {
    session
        .rows
        .iter()
        .map(|row| row.stable_id.as_str())
        .filter(|id| {
            id.starts_with("incremental:") && !session.incremental_source_keys.contains_key(*id)
        })
        .collect()
}

/// The ID for a new play of a song whose own ID is in the history.
pub(super) fn replayed_id(id: &str, history: &HashSet<&str>) -> String {
    let mut id = id.to_owned();
    while history.contains(id.as_str()) {
        id.push_str("\u{1f}again");
    }
    id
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
    // Exact spellings borrow the input only for this pass. Cap the extra
    // index so a backlog of entirely unique titles stays bounded.
    let mut spellings = HashMap::new();
    for scrobble in scrobbles {
        let spelling = scrobble.spelling();
        let index = if let Some(&index) = spellings.get(&spelling) {
            index
        } else {
            let source_key = source_id(&scrobble.artist, &scrobble.album, &scrobble.track);
            let index = if let Some(index) = row_indices.get(&source_key).copied() {
                index
            } else {
                let stable_id = incremental_source_id(&source_key);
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
            if spellings.len() < MAX_SPELLINGS {
                spellings.insert(spelling, index);
            }
            index
        };
        record_variant(
            &mut rows[index],
            spelling.0,
            spelling.1,
            spelling.2,
            scrobble.timestamp,
        );
    }
}

#[test]
fn repeated_spellings_match_individual_aggregation() {
    let event = |track: &str, timestamp| ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: track.into(),
        timestamp,
        submitted: None,
    };
    let events = [
        event("Song", 9),
        event("Another", 3),
        event("SONG!", 7),
        event("Song", 1),
        event("SONG!", 14),
    ];
    let mut rows = Vec::new();
    let mut keys = BTreeMap::new();
    for event in &events {
        aggregate_incremental_scrobbles(&mut rows, &mut keys, std::slice::from_ref(event));
    }
    let together = ReviewBacklog::aggregate(&events);
    assert_eq!(together.rows, rows);
    assert_eq!(together.keys, keys);
    assert_eq!(rows[0].variants.len(), 2);
    assert_eq!(
        (rows[0].play_count, rows[0].earliest, rows[0].latest),
        (4, 1, 14)
    );
}

/// The committed backlog is the durable source of repeat counts, timestamps
/// and spelling variants. Structural edits still require a session checkpoint.
pub struct ReviewBacklog {
    rows: Vec<SourceRow>,
    keys: BTreeMap<String, String>,
    /// It is only ever used for one import, whose history stays the same.
    separated: bool,
}

impl ReviewBacklog {
    pub fn aggregate(events: &[ExternalScrobble]) -> Self {
        let mut rows = Vec::new();
        let mut keys = BTreeMap::new();
        aggregate_incremental_scrobbles(&mut rows, &mut keys, events);
        Self {
            rows,
            keys,
            separated: false,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Looks at the whole history, so only the first time.
    fn separate_from_history(&mut self, session: &LastFmImportSessionV2) {
        if std::mem::replace(&mut self.separated, true) {
            return;
        }
        let history = history_ids(session);
        if history.is_empty() {
            return;
        }
        for row in &mut self.rows {
            if history.contains(row.stable_id.as_str()) {
                let id = replayed_id(&row.stable_id, &history);
                if let Some(key) = self.keys.remove(&row.stable_id) {
                    self.keys.insert(id.clone(), key);
                }
                row.stable_id = id;
            }
        }
    }

    pub(super) fn same_sources(&mut self, session: &LastFmImportSessionV2) -> bool {
        self.separate_from_history(session);
        self.keys == session.incremental_source_keys
    }

    pub fn matches(&mut self, session: &LastFmImportSessionV2) -> bool {
        self.same_sources(session)
            && (self.keys.is_empty()
                || session
                    .rows
                    .iter()
                    .filter(|row| self.keys.contains_key(&row.stable_id))
                    .eq(self.rows.iter()))
    }

    /// On failure neither the session nor the incoming rows have changed.
    pub fn refresh(self, session: &mut LastFmImportSessionV2) -> Result<(), Self> {
        self.refresh_tracking(session, &mut QueueChanges::default())
    }

    pub fn refresh_tracking(
        mut self,
        session: &mut LastFmImportSessionV2,
        changes: &mut QueueChanges,
    ) -> Result<(), Self> {
        if self.same_sources(session) && refresh_play_totals(session, &mut self.rows, changes) {
            Ok(())
        } else {
            Err(self)
        }
    }

    pub fn plan(mut self, session: &LastFmImportSessionV2) -> super::layout::LayoutPlan {
        self.separate_from_history(session);
        super::layout::LayoutPlan::new(session, self.rows, self.keys)
    }

    #[cfg(test)]
    pub fn replace(mut self, session: &mut LastFmImportSessionV2) {
        self.separate_from_history(session);
        replace_rows(session, self.rows, self.keys, None);
    }

    pub fn replace_cached(
        mut self,
        session: &mut LastFmImportSessionV2,
        cache: &mut ReviewClusterCache,
    ) {
        self.separate_from_history(session);
        replace_rows(session, self.rows, self.keys, Some(cache));
    }
}

#[cfg(test)]
pub fn rebuild_backlog(session: &mut LastFmImportSessionV2, backlog: &[ExternalScrobble]) {
    if let Err(projection) = ReviewBacklog::aggregate(backlog).refresh(session) {
        projection.replace(session);
    }
}

/// Restore derived selections and absolute play totals after applying any
/// saved layout. A changed owner or source set requires normal reconciliation.
/// Returns whether a later structural save must include refreshed matches.
#[must_use]
pub fn restore_review(
    session: &mut LastFmImportSessionV2,
    username: Option<&str>,
    account: Option<&str>,
    backlog: &[ExternalScrobble],
) -> bool {
    let changed = super::review::refresh_cached_album_matches(session);
    if !session.incremental_source_keys.is_empty()
        && super::review::review_phase_allowed(session.phase)
        && username == Some(session.lastfm_username.as_str())
        && account == session.spotify_account_id.as_deref()
    {
        let _ = ReviewBacklog::aggregate(backlog).refresh(session);
    }
    changed
}

#[test]
fn restore_only_replays_absolute_totals_for_matching_owners_and_sources() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Track".into(),
        timestamp: 1,
        submitted: None,
    };
    rebuild_backlog(&mut session, std::slice::from_ref(&play));
    let repeats = vec![play.clone(), play.clone(), play.clone()];
    for (user, account) in [("different", "spotify"), ("user", "other")] {
        assert!(!restore_review(
            &mut session,
            Some(user),
            Some(account),
            &repeats
        ));
        assert_eq!(session.rows[0].play_count, 1);
    }
    let other = ExternalScrobble {
        track: "Other".into(),
        ..play
    };
    assert!(!restore_review(
        &mut session,
        Some("user"),
        Some("spotify"),
        &[other]
    ));
    assert_eq!(session.rows[0].track, "Track");
    for _ in 0..2 {
        assert!(!restore_review(
            &mut session,
            Some("user"),
            Some("spotify"),
            &repeats
        ));
        assert_eq!(session.rows[0].play_count, 3);
    }
}

/// Membership depends on the ordered source labels, never the play totals.
/// Only the representative of a merged release can change on a repeat play.
fn refresh_play_totals(
    session: &mut LastFmImportSessionV2,
    updated: &mut Vec<SourceRow>,
    changes: &mut QueueChanges,
) -> bool {
    let mut pages = Vec::new();
    let Some(labels) = updated_labels(session, updated, |page| pages.push(page)) else {
        return false;
    };
    let start = session.rows.len() - updated.len();
    for page in pages {
        changes.changed(page);
    }
    for (index, artist, album) in labels {
        session.batches[index].representative_artist = Some(artist);
        session.batches[index].representative_album = Some(album);
    }
    session.rows.truncate(start);
    session.rows.append(updated);
    true
}

fn updated_labels(
    session: &LastFmImportSessionV2,
    updated: &[SourceRow],
    mut changed_page: impl FnMut(u32),
) -> Option<Vec<(usize, String, String)>> {
    let start = session.rows.len().checked_sub(updated.len())?;
    if updated.is_empty()
        || updated.len() != session.incremental_source_keys.len()
        || session.rows[start..]
            .iter()
            .zip(updated.iter())
            .any(|(old, new)| {
                old.stable_id != new.stable_id
                    || old.artist != new.artist
                    || old.album != new.album
                    || old.track != new.track
            })
    {
        return None;
    }

    // Reject incomplete or legacy membership before touching the live rows.
    let mut positions = session
        .rows
        .iter()
        .enumerate()
        .map(|(i, row)| (row.stable_id.as_str(), i))
        .collect::<HashMap<_, _>>();
    if positions.len() != session.rows.len() {
        return None;
    }
    let mut indices = Vec::new();
    let mut labels = Vec::new();
    for (index, batch) in session.batches.iter().enumerate() {
        if batch.page == 0
            || batch.source_ids.is_empty()
            || batch.collection_shaped.is_none()
            || batch.representative_album.is_none()
            || batch.representative_artist.is_none()
        {
            return None;
        }
        indices.clear();
        let mut changed = false;
        let mut count_changed = false;
        for id in &batch.source_ids {
            let i = positions.remove(id.as_str())?;
            indices.push(i);
            if i >= start {
                let incoming = &updated[i - start];
                // A timestamp or spelling change also affects display order or search.
                changed |= session.rows[i] != *incoming;
                count_changed |= session.rows[i].play_count != incoming.play_count;
            }
        }
        if changed {
            changed_page(batch.page);
        }
        if count_changed && !batch.custom && batch.collection_shaped == Some(true) {
            let (artist, album) = super::review::representative_label(indices.iter().map(|&i| {
                if i < start {
                    &session.rows[i]
                } else {
                    &updated[i - start]
                }
            }));
            labels.push((index, artist.to_owned(), album.to_owned()));
        }
    }
    if !positions.is_empty() {
        return None;
    }
    Some(labels)
}

#[derive(Serialize, Deserialize)]
struct ParkedSource {
    artist: String,
    album: String,
    track: String,
    done: bool,
}

/// Enough information to refresh the closed importer's summary. The actual
/// rows and automatic labels are reconstructed on demand from the sync file.
#[derive(Serialize, Deserialize)]
pub struct ParkedReview {
    sources: Vec<ParkedSource>,
    historical_matches: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImportOwnerPhase {
    pub cache_id: String,
    pub lastfm_username: String,
    pub spotify_account_id: Option<String>,
    pub phase: ImportPhase,
}

impl ImportOwnerPhase {
    pub fn requires_spotify_ownership(&self) -> bool {
        self.spotify_account_id.is_some()
            && matches!(
                self.phase,
                ImportPhase::Review | ImportPhase::Done | ImportPhase::Suspended
            )
    }
}

impl From<&LastFmImportSessionV2> for ImportOwnerPhase {
    fn from(session: &LastFmImportSessionV2) -> Self {
        Self {
            cache_id: session.cache_id.clone(),
            lastfm_username: session.lastfm_username.clone(),
            spotify_account_id: session.spotify_account_id.clone(),
            phase: session.phase,
        }
    }
}

impl ParkedReview {
    /// A different binding or changed membership needs full reconciliation.
    /// An empty backlog may predate the first sync account binding.
    pub fn restored_total(
        &self,
        owner: &ImportOwnerPhase,
        username: Option<&str>,
        account: Option<&str>,
        backlog: &[ExternalScrobble],
    ) -> Option<u64> {
        if !super::review::review_phase_allowed(owner.phase)
            || username.is_some_and(|user| user != owner.lastfm_username)
            || account.is_some_and(|id| Some(id) != owner.spotify_account_id.as_deref())
            || (!backlog.is_empty()
                && (username != Some(owner.lastfm_username.as_str())
                    || account != owner.spotify_account_id.as_deref()))
        {
            return None;
        }
        self.exact_total(backlog)
            .or_else(|| self.matched_plays(&ReviewBacklog::aggregate(backlog)))
    }

    pub fn capture(session: &LastFmImportSessionV2, matched: u64) -> Option<Self> {
        use super::review::model::RowStatus;
        let count = session.incremental_source_keys.len();
        let start = session.rows.len().checked_sub(count)?;
        let rows = &session.rows[start..];
        // A very large backlog should not keep the review resident by proxy.
        let bytes = count * std::mem::size_of::<ParkedSource>();
        if bytes
            + rows
                .iter()
                .map(|row| row.artist.len() + row.album.len() + row.track.len())
                .sum::<usize>()
            > 1024 * 1024
        {
            return None;
        }
        if count > 0 {
            updated_labels(session, rows, |_| {})?;
        }
        let mut historical_matches = matched;
        let mut sources = Vec::with_capacity(count);
        for row in rows {
            let key = source_id(&row.artist, &row.album, &row.track);
            if session.incremental_source_keys.get(&row.stable_id) != Some(&key)
                || !row.stable_id.starts_with(&incremental_source_id(&key))
            {
                return None;
            }
            let done = session
                .decisions
                .get(&row.stable_id)
                .is_some_and(|d| d.status == RowStatus::Done);
            if done {
                historical_matches = historical_matches.checked_sub(row.play_count)?;
            }
            sources.push(ParkedSource {
                artist: row.artist.clone(),
                album: row.album.clone(),
                track: row.track.clone(),
                done,
            });
        }
        Some(Self {
            sources,
            historical_matches,
        })
    }

    /// Captured sources have unique normalized identities. If every spelling
    /// is exact and first appearances match their order, count directly.
    /// Otherwise fall back to normalized aggregation, including variants.
    pub(super) fn exact_total(&self, events: &[ExternalScrobble]) -> Option<u64> {
        let mut seen = HashMap::with_capacity(self.sources.len());
        let mut total = self.historical_matches;
        for event in events {
            let key = (
                event.artist.as_str(),
                event.album.as_str(),
                event.track.as_str(),
            );
            let next = seen.len();
            let done = match seen.entry(key) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let source = self.sources.get(next)?;
                    if key
                        != (
                            source.artist.as_str(),
                            source.album.as_str(),
                            source.track.as_str(),
                        )
                    {
                        return None;
                    }
                    entry.insert(source.done);
                    source.done
                }
            };
            if done {
                total = total.checked_add(1)?;
            }
        }
        (seen.len() == self.sources.len()).then_some(total)
    }

    pub fn matched_plays(&self, backlog: &ReviewBacklog) -> Option<u64> {
        if self.sources.len() != backlog.rows.len() {
            return None;
        }
        let mut total = self.historical_matches;
        for (source, row) in self.sources.iter().zip(&backlog.rows) {
            if source.artist != row.artist || source.album != row.album || source.track != row.track
            {
                return None;
            }
            if source.done {
                total = total.checked_add(row.play_count)?;
            }
        }
        Some(total)
    }
}

fn replace_rows(
    session: &mut LastFmImportSessionV2,
    rows: Vec<SourceRow>,
    keys: BTreeMap<String, String>,
    cache: Option<&mut ReviewClusterCache>,
) {
    super::layout::LayoutPlan::new(session, rows, keys)
        .build(cache)
        .apply(session);
}

/// Scrobbles carry the start time, but players usually submit them later.
/// Keep a short open tail so polling mid-song does not seal its start time.
pub const POLL_SECONDS: u64 = 300;
pub fn settled_through(now: u64) -> u64 {
    now.saturating_sub(600)
}

#[test]
fn a_play_submitted_after_the_next_poll_remains_in_the_following_window() {
    let start = 1000;
    let first = settled_through(start + 30);
    let second = settled_through(start + 30 + POLL_SECONDS);
    let third = settled_through(start + 30 + POLL_SECONDS * 2);
    assert!(!(first..second).contains(&start));
    assert!((second..third).contains(&start));
    assert_eq!(settled_through(30), 0);
}

#[test]
#[ignore = "release benchmark with RETUNE_APPLY_FIXTURE pointing at a copied session"]
fn audit_cluster_changes() {
    use super::review::model::LastFmImportSessionV2;
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut session: LastFmImportSessionV2 = serde_json::from_slice(
        &std::fs::read(std::env::var("RETUNE_APPLY_FIXTURE").unwrap()).unwrap(),
    )
    .unwrap();
    let play = |i: u64| ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: format!("Song {}", i % 400),
        timestamp: i + 1,
        submitted: None,
    };
    let mut backlog = (0..800).map(play).collect::<Vec<_>>();
    let mut cache = ReviewClusterCache::default();
    for change in ["replace", "repeat", "new title", "new album"] {
        match change {
            "repeat" => backlog.push(play(800)),
            "new album" => backlog.push(ExternalScrobble {
                album: "Different Album".into(),
                ..play(803)
            }),
            "new title" => backlog.push(ExternalScrobble {
                track: "New title".into(),
                ..play(801)
            }),
            _ => {}
        }
        let mut rebuilt = session.clone();
        let start = std::time::Instant::now();
        if let Err(p) = ReviewBacklog::aggregate(&backlog).refresh(&mut session) {
            p.replace_cached(&mut session, &mut cache);
        }
        let elapsed = start.elapsed();
        ReviewBacklog::aggregate(&backlog).replace(&mut rebuilt);
        assert!(rebuilt == session, "{change} differs from full rebuild");
        let mut hash = DefaultHasher::new();
        serde_json::to_vec(&session).unwrap().hash(&mut hash);
        eprintln!(
            "CLUSTER {change} {elapsed:?} rows={} batches={} digest={}",
            session.rows.len(),
            session.batches.len(),
            hash.finish()
        );
    }
}

#[test]
fn repeats_match_full_reclustering_when_the_representative_changes() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = |album: &str| ExternalScrobble {
        artist: "Artist".into(),
        album: album.into(),
        track: "Theme".into(),
        timestamp: 1,
        submitted: None,
    };
    let mut events = vec![play("Greatest Hits"), play("Greatest Hits Live"), play("")];
    rebuild_backlog(&mut session, &events);
    assert_eq!(session.batches.len(), 1);
    session.batches[0].presentation_name = Some("Keep me".into());
    assert_eq!(
        session.batches[0].representative_album.as_deref(),
        Some("Greatest Hits Live")
    );
    events.extend([play("Greatest Hits"), play(""), play("")]);
    let mut full = session.clone();
    let mut rows = Vec::new();
    let mut keys = BTreeMap::new();
    aggregate_incremental_scrobbles(&mut rows, &mut keys, &events);
    replace_rows(&mut full, rows.clone(), keys, None);
    assert!(refresh_play_totals(
        &mut session,
        &mut rows,
        &mut QueueChanges::default()
    ));
    assert_eq!(session, full);
    assert_eq!(
        session.batches[0].representative_album.as_deref(),
        Some("Greatest Hits")
    );
}

#[test]
fn repeat_refresh_preserves_custom_labels_and_falls_back_on_changed_inputs() {
    let mut session = LastFmImportSessionV2::new("user".into(), "spotify".into(), 1);
    let play = ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: "Song".into(),
        timestamp: 1,
        submitted: None,
    };
    rebuild_backlog(&mut session, std::slice::from_ref(&play));
    session.batches[0].custom = true;
    session.batches[0].collection_shaped = Some(true);
    session.batches[0].representative_artist = Some("Various Artists".into());
    let before = session.batches.clone();
    rebuild_backlog(&mut session, &[play.clone(), play]);
    assert_eq!(session.batches, before);
    assert_eq!(session.rows[0].play_count, 2);
    let mut rows = session.rows.clone();
    rows[0].track = "SONG".into();
    assert!(!refresh_play_totals(
        &mut session,
        &mut rows,
        &mut QueueChanges::default()
    ));
    session.batches[0].source_ids.clear();
    let mut rows = session.rows.clone();
    assert!(!refresh_play_totals(
        &mut session,
        &mut rows,
        &mut QueueChanges::default()
    ));
}

#[test]
fn parked_exact_counts_require_the_same_order_and_spelling() {
    let source = |track: &str, done| ParkedSource {
        artist: "Artist".into(),
        album: "Album".into(),
        track: track.into(),
        done,
    };
    let review = ParkedReview {
        sources: vec![source("One", true), source("Two", false)],
        historical_matches: 7,
    };
    let play = |title: &str| ExternalScrobble {
        artist: "Artist".into(),
        album: "Album".into(),
        track: title.into(),
        timestamp: 1,
        submitted: None,
    };
    let total = |plays: &[ExternalScrobble]| review.matched_plays(&ReviewBacklog::aggregate(plays));
    let exact = [play("One"), play("Two"), play("Two"), play("One")];
    assert_eq!(review.exact_total(&exact), Some(9));
    assert_eq!(review.exact_total(&exact), total(&exact));
    let variant = [play("One"), play("Two"), play("ONE!")];
    assert_eq!(review.exact_total(&variant), None);
    assert_eq!(total(&variant), Some(9));
    assert_eq!(review.exact_total(&[play("Two"), play("One")]), None);
    assert_eq!(review.exact_total(&[play("One")]), None);
    assert_eq!(
        review.exact_total(&[play("One"), play("Two"), play("New")]),
        None
    );
}

#[test]
#[ignore = "release timing of mapping after a receipt miss"]
fn audit_receipt_misses() {
    let events = (0..20_000)
        .map(|i| ExternalScrobble {
            artist: "Artist".into(),
            album: "Album".into(),
            track: format!("Track {}", i % 1000),
            timestamp: i,
            submitted: None,
        })
        .collect::<Vec<_>>();
    let mut mappings = LastFmMappings::default();
    let mut uris = BTreeSet::new();
    for e in &events[..500] {
        let uri = format!("spotify:track:{}", e.timestamp);
        mappings
            .track_mappings
            .insert(source_id(&e.artist, &e.album, &e.track), uri.clone());
        uris.insert(uri);
    }
    mappings.ignored_artists.insert("elsewhere".into());
    mappings.ignored_albums.insert("other".into());
    mappings.album_mappings.insert(
        super::review::source_album_key("Artist", "Album"),
        super::review::model::LastFmAlbumMapping {
            spotify_album_uri: "spotify:album:1".into(),
            track_uris_by_name: BTreeMap::from([("track500".into(), "spotify:track:0".into())]),
        },
    );
    let mut times = Vec::new();
    for _ in 0..22 {
        let start = std::time::Instant::now();
        let result = reconcile_incremental(&events, &[], &mappings, &uris, 0, u64::MAX);
        times.push(start.elapsed().as_nanos());
        assert_eq!(result.increments["spotify:track:0"], 40);
        assert_eq!(result.latest["spotify:track:0"], 19500);
        assert_eq!(result.unresolved.len(), 9980);
    }
    times.remove(0);
    times.sort_unstable();
    eprintln!("MISSES median_ns={} p95_ns={}", times[10], times[19]);
}

#[test]
fn only_downloaded_history_recognizes_archived_targets() {
    use retune_core::model::{NewTrack, SourceId};
    let mut library = Library::new();
    let id = library.add(NewTrack {
        source: SourceId::Music,
        uri: "removed".into(),
        ..Default::default()
    });
    library.remove_tracks(&[id]).unwrap();
    let snapshot = crate::library::LibrarySession::new(library).browse_snapshot(None);
    let event = ExternalScrobble {
        artist: "Artist".into(),
        album: "".into(),
        track: "Song".into(),
        timestamp: 7,
        submitted: None,
    };
    let mut mappings = LastFmMappings::default();
    mappings
        .track_mappings
        .insert(source_id("Artist", "", "Song"), "removed".into());
    let events = [event];
    assert_eq!(
        reconcile_history(&events, &[], &mappings, &snapshot).increments["removed"],
        1
    );
    assert_eq!(
        reconcile_visible(&events, &mappings, &snapshot).unresolved,
        events
    );
}

#[test]
fn mapped_alias_sweeps_visible_plays_and_downloads_continue_after_removal() {
    use retune_core::model::{MergePlayCount, NewTrack, TrackMergeOptions, TrackMergeTarget};
    let mut library = Library::new();
    let ids = ["keeper", "alias", "final"].map(|uri| {
        library.add(NewTrack {
            uri: uri.into(),
            ..Default::default()
        })
    });
    for pair in [[ids[0], ids[1]], [ids[2], ids[0]]] {
        library
            .merge_tracks(
                &pair,
                TrackMergeTarget::Existing(pair[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
    }
    let mut mappings = LastFmMappings::default();
    mappings
        .track_mappings
        .insert(source_id("Artist", "", "Song"), "alias".into());
    let events = [7, 9, 8].map(|timestamp| ExternalScrobble {
        artist: "Artist".into(),
        album: String::new(),
        track: "Song".into(),
        timestamp,
        submitted: None,
    });
    let snapshot = |library: &Library| {
        crate::library::LibrarySession::new(library.clone()).browse_snapshot(None)
    };
    let view = snapshot(&library);
    let result = reconcile_visible(&events, &mappings, &view);
    assert!(result.unresolved.is_empty());
    assert_eq!(result.increments["alias"], 3);
    apply_incremental_updates(&mut library, &result.increments, &result.latest);
    assert_eq!(library.get(ids[2]).unwrap().play_count, 3);
    assert_eq!(library.get(ids[2]).unwrap().last_played_at, Some(9));
    library.remove_tracks(&[ids[2]]).unwrap();
    let hidden = snapshot(&library);
    assert_eq!(
        reconcile_visible(&events, &mappings, &hidden).unresolved,
        events
    );
    assert_eq!(
        reconcile_history(&events, &[], &mappings, &hidden).increments["alias"],
        3
    );
}
