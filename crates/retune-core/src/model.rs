use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

#[path = "track_decisions.rs"]
mod decisions;
#[path = "fingerprint.rs"]
mod fingerprint;
#[path = "tracks.rs"]
mod tracks;
use decisions::TrackDecisions;
pub use decisions::{MergePlayCount, MergeRecord, TrackMergeOptions, TrackMergeTarget};
pub use fingerprint::LibraryFingerprint;
pub use tracks::Tracks;

/// Sentinel genre for tracks whose provider metadata carries no genre.
pub const UNCATEGORIZED: &str = "Uncategorized";

/// Stable local identifier, assigned when a record enters the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TrackId(pub u64);

/// A provider URI can address an active or removed merge survivor.
#[derive(Clone, Copy)]
pub enum HistoryCount {
    Add(u64),
    AtLeast(Option<u64>),
}

pub struct HistoryChange<'a> {
    pub uri: &'a str,
    pub count: HistoryCount,
    pub earliest: Option<u64>,
    pub latest: Option<u64>,
}

impl HistoryChange<'_> {
    fn apply(&self, track: &mut TrackRecord) {
        match self.count {
            HistoryCount::Add(n) => {
                track.play_count = track
                    .play_count
                    .saturating_add(n.min(u32::MAX as u64) as u32)
            }
            HistoryCount::AtLeast(Some(n)) => {
                track.play_count = track.play_count.max(n.min(u32::MAX as u64) as u32)
            }
            HistoryCount::AtLeast(None) => {}
        }
        merge_history_times(track, self.earliest, self.latest);
    }
}

/// Media-type source. Adding a media type is a new variant + a label map in
/// the UI layer — never a new layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceId {
    Music,
    Podcasts,
    Audiobooks,
}

/// A star rating, 1..=5. Construction is validated; storage is infallible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct Rating(u8);

impl Rating {
    pub fn new(stars: u8) -> Option<Self> {
        (1..=5).contains(&stars).then_some(Self(stars))
    }

    pub fn stars(self) -> u8 {
        self.0
    }
}

impl TryFrom<u8> for Rating {
    type Error = String;

    fn try_from(v: u8) -> Result<Self, Self::Error> {
        Rating::new(v).ok_or_else(|| format!("rating out of range 1..=5: {v}"))
    }
}

impl From<Rating> for u8 {
    fn from(r: Rating) -> u8 {
        r.0
    }
}

/// One overlay track record. `cat`/`art`/`alb` are the three generic facets
/// ("category / artist-field / album-field"); what they're *called* is a
/// per-source UI concern (Music: Genre/Artist/Album, Podcasts:
/// Category/Podcaster/Show, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackRecord {
    pub id: TrackId,
    /// Whether this track participates in ordinary sequential playback.
    /// Missing serialized values default on; only exclusions occupy the overlay.
    pub enabled: bool,
    pub play_count: u32,
    pub last_played_at: Option<u64>,
    /// Per-track rating override. `None` means "inherit from album".
    pub rating: Option<Rating>,
    metadata: Arc<TrackMetadata>,
}

/// Shared across snapshots even when playback state or ratings change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackMetadata {
    /// Provider URI (e.g. `spotify:track:…`). Carries the media kind and is
    /// the dedupe key for merge and all provider-facing operations.
    pub uri: String,
    pub source: SourceId,
    classification: Arc<TrackClassification>,
    pub art: String,
    pub alb: String,
    pub name: String,
    pub duration: Duration,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub added_at: Option<u64>,
    pub release_date: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

/// Exact category and media labels shared within a batch of tracks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackClassification {
    /// Overlay-normalized category (genre for music).
    pub cat: String,
    pub kind: Option<String>,
    /// The provider's original category, recorded the first time `cat`
    /// diverges from it. The "●" override marker shows iff
    /// `orig_cat.is_some() && cat != orig_cat`.
    pub orig_cat: Option<String>,
}

impl std::ops::Deref for TrackMetadata {
    type Target = TrackClassification;
    fn deref(&self) -> &Self::Target {
        &self.classification
    }
}

impl std::ops::DerefMut for TrackMetadata {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.classification)
    }
}

impl TrackRecord {
    fn share_classification(&mut self, pool: &mut HashSet<Arc<TrackClassification>>) {
        if let Some(shared) = pool.get(&self.classification) {
            self.classification = Arc::clone(shared);
        } else {
            pool.insert(Arc::clone(&self.classification));
        }
    }
}

impl std::ops::Deref for TrackRecord {
    type Target = TrackMetadata;
    fn deref(&self) -> &Self::Target {
        &self.metadata
    }
}

impl std::ops::DerefMut for TrackRecord {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.metadata)
    }
}

// Keep the original flat field order, defaults, and single-pass decoding.
// A getter tells Serde's remote derive to construct via From<TrackWire>,
// since the metadata fields are reached through Deref.
impl TrackRecord {
    fn wire_id(&self) -> TrackId {
        self.id
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "TrackRecord")]
struct TrackWire {
    #[serde(getter = "TrackRecord::wire_id")]
    id: TrackId,
    uri: String,
    source: SourceId,
    cat: String,
    art: String,
    alb: String,
    name: String,
    duration: Duration,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    track_no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disc_no: Option<u32>,
    #[serde(default)]
    play_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_played_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release_date: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bitrate_kbps: Option<u32>,
    rating: Option<Rating>,
    orig_cat: Option<String>,
}

impl From<TrackWire> for TrackRecord {
    fn from(row: TrackWire) -> Self {
        Self {
            id: row.id,
            enabled: row.enabled,
            play_count: row.play_count,
            last_played_at: row.last_played_at,
            rating: row.rating,
            metadata: Arc::new(TrackMetadata {
                uri: row.uri,
                source: row.source,
                classification: Arc::new(TrackClassification {
                    cat: row.cat,
                    kind: row.kind,
                    orig_cat: row.orig_cat,
                }),
                art: row.art,
                alb: row.alb,
                name: row.name,
                duration: row.duration,
                track_no: row.track_no,
                disc_no: row.disc_no,
                added_at: row.added_at,
                release_date: row.release_date,
                bitrate_kbps: row.bitrate_kbps,
            }),
        }
    }
}

impl Serialize for TrackRecord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        TrackWire::serialize(self, serializer)
    }
}
impl<'de> Deserialize<'de> for TrackRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        TrackWire::deserialize(deserializer)
    }
}

/// Album identity is deliberately the (source, artist-text, album-text)
/// tuple — iTunes semantics. Editing a track's `art`/`alb` re-parents it;
/// normalizing two editions to one name merges their groups. See
/// docs/architecture/library.md.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AlbumKey {
    pub source: SourceId,
    pub art: String,
    pub alb: String,
}

impl AlbumKey {
    pub fn of(track: &TrackRecord) -> Self {
        Self {
            source: track.source,
            art: track.art.clone(),
            alb: track.alb.clone(),
        }
    }
}

/// The user's overlay library: all track records plus album-level ratings.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Library {
    tracks: Tracks,
    #[serde(serialize_with = "album_rating_serde::serialize")]
    album_ratings: Arc<BTreeMap<AlbumKey, Rating>>,
    next_id: u64,
    #[serde(
        skip_serializing_if = "TrackDecisions::is_empty",
        serialize_with = "TrackDecisions::serialize"
    )]
    decisions: Arc<TrackDecisions>,
}

#[derive(Deserialize)]
struct LibraryWire {
    tracks: Tracks,
    album_ratings: Vec<(AlbumKey, Rating)>,
    next_id: u64,
    #[serde(default)]
    decisions: TrackDecisions,
}

impl<'de> Deserialize<'de> for Library {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let LibraryWire {
            tracks,
            album_ratings,
            next_id: _stored_next_id,
            mut decisions,
        } = LibraryWire::deserialize(deserializer)?;
        decisions.rebuild_aliases().map_err(D::Error::custom)?;
        let count = tracks.len() + decisions.removed.len();
        let mut identity_by_id = HashMap::with_capacity(count);
        let mut identity_by_uri = HashMap::with_capacity(count);
        for track in tracks.iter().chain(&decisions.removed) {
            if identity_by_id
                .insert(track.id, track.uri.as_str())
                .is_some()
            {
                return Err(D::Error::custom(format!(
                    "duplicate track id {}",
                    track.id.0
                )));
            }
            if track.uri.is_empty() {
                return Err(D::Error::custom("track uri must not be empty"));
            }
            if identity_by_uri
                .insert(track.uri.as_str(), track.id)
                .is_some()
            {
                return Err(D::Error::custom(format!(
                    "duplicate track uri {:?}",
                    track.uri
                )));
            }
        }
        // Aliases must end at a live or removed track, before journal-only
        // identities are added to the same maps for conflict checks.
        for (source, target) in &decisions.aliases {
            if identity_by_uri.contains_key(source.as_str())
                || !identity_by_uri.contains_key(target.as_str())
            {
                return Err(D::Error::custom(
                    "A track merge must resolve to one live or removed target.",
                ));
            }
        }
        let mut ids = HashSet::new();
        if !decisions.merges.is_empty() {
            ids.extend(identity_by_id.keys().copied());
        }
        for track in decisions
            .merges
            .iter()
            .flat_map(|merge| merge.before.iter().chain(std::iter::once(&merge.after)))
        {
            if track.uri.is_empty()
                || identity_by_id
                    .insert(track.id, &track.uri)
                    .is_some_and(|uri| uri != track.uri)
                || identity_by_uri
                    .insert(&track.uri, track.id)
                    .is_some_and(|id| id != track.id)
            {
                return Err(D::Error::custom("Conflicting archived track identities."));
            }
        }
        // Replay undo against identities only: every journal must consume its
        // current target and restore originals that are not already present.
        for merge in decisions.merges.iter().rev() {
            if !ids.remove(&merge.after.id)
                || merge
                    .before
                    .iter()
                    .any(|track| track.source != merge.after.source || !ids.insert(track.id))
            {
                return Err(D::Error::custom("Conflicting track merge history."));
            }
        }
        if decisions
            .retained
            .iter()
            .any(|uri| !identity_by_uri.contains_key(uri.as_str()))
        {
            return Err(D::Error::custom("Unknown retained track identity."));
        }
        let next_id = match identity_by_id.keys().map(|id| id.0).max() {
            None => 0,
            Some(max) => max
                .checked_add(1)
                .ok_or_else(|| D::Error::custom(format!("track id {max} exhausts the id space")))?,
        };
        drop(identity_by_uri);
        drop(identity_by_id);
        drop(ids);
        let mut ratings = BTreeMap::new();
        for (key, rating) in album_ratings {
            if ratings.insert(key, rating).is_some() {
                return Err(D::Error::custom("duplicate album rating key"));
            }
        }
        Ok(Self {
            tracks,
            album_ratings: Arc::new(ratings),
            next_id,
            decisions: Arc::new(decisions),
        })
    }
}

mod album_rating_serde {
    use std::collections::BTreeMap;

    use serde::{Serialize, Serializer};

    use super::{AlbumKey, Rating};

    pub fn serialize<S>(
        ratings: &BTreeMap<AlbumKey, Rating>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        ratings.iter().collect::<Vec<_>>().serialize(serializer)
    }
}

/// Absolute, replay-safe values for fields changed by ordinary listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackState {
    pub id: TrackId,
    pub enabled: bool,
    pub rating: Option<Rating>,
    pub play_count: u32,
    pub last_played_at: Option<u64>,
}

impl TrackState {
    pub fn click_star(&mut self, stars: Rating) {
        self.rating = (self.rating != Some(stars)).then_some(stars);
    }

    pub fn record_play(&mut self, played_at: u64) {
        self.play_count = self.play_count.saturating_add(1);
        self.last_played_at = Some(
            self.last_played_at
                .map_or(played_at, |last| last.max(played_at)),
        );
    }
}

impl From<&TrackRecord> for TrackState {
    fn from(t: &TrackRecord) -> Self {
        Self {
            id: t.id,
            enabled: t.enabled,
            rating: t.rating,
            play_count: t.play_count,
            last_played_at: t.last_played_at,
        }
    }
}

impl Library {
    /// Positions are scoped to a catalog snapshot. Never patch a different ID.
    pub fn apply_track_state(
        &mut self,
        position: usize,
        state: TrackState,
    ) -> Result<(), UnknownTrack> {
        let track = self
            .tracks
            .get_mut(position)
            .filter(|t| t.id == state.id)
            .ok_or(UnknownTrack(state.id))?;
        track.enabled = state.enabled;
        track.rating = state.rating;
        track.play_count = state.play_count;
        track.last_played_at = state.last_played_at;
        Ok(())
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn tracks(&self) -> &Tracks {
        &self.tracks
    }

    pub fn get(&self, id: TrackId) -> Option<&TrackRecord> {
        self.track_position(id)
            .map(|position| &self.tracks[position])
    }

    /// Freshly allocated IDs often coincide with storage positions. Verify
    /// the hint before falling back to sparse IDs and merged identities.
    pub fn track_position(&self, id: TrackId) -> Option<usize> {
        if let Ok(i) = usize::try_from(id.0)
            && self.tracks.get(i).is_some_and(|track| track.id == id)
        {
            return Some(i);
        }
        self.tracks
            .iter()
            .position(|track| track.id == id)
            .or_else(|| {
                let original = self.known_tracks().find(|track| track.id == id)?;
                let uri = self.canonical_uri(&original.uri);
                self.tracks.iter().position(|track| track.uri == uri)
            })
    }

    fn track_mut(&mut self, id: TrackId) -> Result<&mut TrackRecord, UnknownTrack> {
        let position = self.track_position(id).ok_or(UnknownTrack(id))?;
        Ok(&mut self.tracks[position])
    }

    /// Adds a record for `uri` if absent, assigning a fresh [`TrackId`].
    /// If a record with the same `uri` exists, it is left untouched (its
    /// overlay edits win) and its id is returned.
    pub fn add(&mut self, incoming: NewTrack) -> TrackId {
        if let Some(track) = self.tracks.iter().find(|track| track.uri == incoming.uri) {
            return track.id;
        }

        if let Some(id) = self.inactive_uri_id(&incoming.uri) {
            return id;
        }

        self.push(incoming)
    }

    /// Adds a batch in order, returning how many records were new.
    pub fn add_all(&mut self, incoming: impl IntoIterator<Item = NewTrack>) -> usize {
        let mut uris = self
            .tracks
            .iter()
            .map(|track| track.uri.clone())
            .collect::<HashSet<_>>();
        uris.extend(self.inactive_uris().cloned());
        let before = self.tracks.len();
        let mut labels = HashSet::new();
        for track in incoming {
            if uris.insert(track.uri.clone()) {
                let index = self.tracks.len();
                self.push(track);
                self.tracks[index].share_classification(&mut labels);
            }
        }
        self.tracks.len() - before
    }

    fn push(&mut self, incoming: NewTrack) -> TrackId {
        let id = self.fresh_id();
        self.tracks.push(
            TrackWire {
                id,
                uri: incoming.uri,
                source: incoming.source,
                cat: incoming.cat,
                art: incoming.art,
                alb: incoming.alb,
                name: incoming.name,
                duration: incoming.duration,
                enabled: true,
                track_no: incoming.track_no,
                disc_no: incoming.disc_no,
                play_count: 0,
                last_played_at: None,
                added_at: incoming.added_at,
                release_date: incoming.release_date,
                kind: incoming.kind,
                bitrate_kbps: incoming.bitrate_kbps,
                rating: None,
                orig_cat: None,
            }
            .into(),
        );
        id
    }

    /// Adds a new record or refreshes the provider category of an existing one.
    pub fn upsert(&mut self, incoming: NewTrack) -> TrackId {
        if let Some(index) = self
            .tracks
            .iter()
            .position(|track| track.uri == incoming.uri)
        {
            return Self::update(&mut self.tracks[index], incoming);
        }
        if let Some(id) = self.inactive_uri_id(&incoming.uri) {
            return id;
        }
        self.push(incoming)
    }

    /// Upserts a batch in order using one transient URI index.
    pub fn upsert_all(&mut self, incoming: impl IntoIterator<Item = NewTrack>) {
        let inactive = self.inactive_uris().cloned().collect::<HashSet<_>>();
        let mut indexes = self
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| (track.uri.clone(), index))
            .collect::<HashMap<_, _>>();
        let mut labels = HashSet::new();
        for track in incoming {
            if inactive.contains(track.uri.as_str()) {
                continue;
            }
            let index = if let Some(&index) = indexes.get(&track.uri) {
                Self::update(&mut self.tracks[index], track);
                index
            } else {
                let index = self.tracks.len();
                indexes.insert(track.uri.clone(), index);
                self.push(track);
                index
            };
            self.tracks[index].share_classification(&mut labels);
        }
    }

    fn update(track: &mut TrackRecord, incoming: NewTrack) -> TrackId {
        track.track_no = incoming.track_no;
        track.disc_no = incoming.disc_no;
        if track.kind != incoming.kind {
            track.kind = incoming.kind;
        }
        track.bitrate_kbps = incoming.bitrate_kbps;
        track.release_date = incoming.release_date;
        track.added_at = match (track.added_at, incoming.added_at) {
            (Some(existing), Some(discovered)) => Some(existing.min(discovered)),
            (None, discovered) => discovered,
            (existing, None) => existing,
        };
        if let Some(original) = &track.orig_cat {
            if original != &incoming.cat {
                track.orig_cat = Some(incoming.cat);
            }
        } else if track.cat != incoming.cat {
            track.cat = incoming.cat;
        }
        track.id
    }

    /// Edits the user-facing fields of one track (Get Info). Setting `cat`
    /// to a new value records `orig_cat` on first divergence; setting it
    /// back to the original leaves `orig_cat` in place (the marker equality
    /// check hides it).
    pub fn edit(&mut self, id: TrackId, edit: TrackEdit) -> Result<(), UnknownTrack> {
        let track = self.track_mut(id)?;
        Self::apply_edit(track, &edit);
        Ok(())
    }

    /// Validate every active ID before modifying the first row.
    pub fn edit_all(
        &mut self,
        ids: &[TrackId],
        edit: &TrackEdit,
        rating_change: Option<Option<Rating>>,
    ) -> Result<(), UnknownTrack> {
        let targets = self.resolve_active_positions(ids)?;
        for index in targets {
            let track = &mut self.tracks[index];
            Self::apply_edit(track, edit);
            if let Some(rating) = rating_change {
                track.rating = rating;
            }
        }
        Ok(())
    }

    fn apply_edit(track: &mut TrackRecord, edit: &TrackEdit) {
        if let Some(name) = &edit.name {
            track.name.clone_from(name);
        }
        if let Some(art) = &edit.art {
            track.art.clone_from(art);
        }
        if let Some(alb) = &edit.alb {
            track.alb.clone_from(alb);
        }
        if let Some(cat) = &edit.cat {
            if track.orig_cat.is_none() && cat != &track.cat {
                track.orig_cat = Some(track.cat.clone());
            }
            track.cat.clone_from(cat);
        }
    }

    /// Star-click semantics on a track: clicking always sets an explicit
    /// override at `stars` — even if it equals the inherited value — except
    /// that clicking the value matching the current *explicit* override
    /// clears it (reverts to inherited).
    pub fn click_track_star(&mut self, id: TrackId, stars: Rating) -> Result<(), UnknownTrack> {
        let track = self.track_mut(id)?;
        let mut state = TrackState::from(&*track);
        state.click_star(stars);
        track.rating = state.rating;
        Ok(())
    }

    /// Directly sets or clears a track's explicit override — the Get Info
    /// form semantic, distinct from [`Self::click_track_star`]'s toggle.
    pub fn set_track_rating(
        &mut self,
        id: TrackId,
        rating: Option<Rating>,
    ) -> Result<(), UnknownTrack> {
        let track = self.track_mut(id)?;
        track.rating = rating;
        Ok(())
    }

    pub fn set_track_enabled(&mut self, id: TrackId, enabled: bool) -> Result<(), UnknownTrack> {
        let track = self.track_mut(id)?;
        track.enabled = enabled;
        Ok(())
    }

    /// Resolve requested URIs in input order. Keep the temporary index bounded
    /// by the batch, even for large libraries. Removed rows follow active rows.
    fn uri_positions<'a>(
        &self,
        uris: impl ExactSizeIterator<Item = &'a str>,
        include_removed: bool,
    ) -> Vec<Option<usize>> {
        let rows = || {
            self.tracks.iter().chain(if include_removed {
                self.removed_tracks()
            } else {
                &[]
            })
        };
        if uris.len() <= 3 {
            return uris
                .map(|uri| {
                    let target = self.canonical_uri(uri);
                    rows().position(|track| track.uri == target)
                })
                .collect();
        }
        let targets = uris.map(|uri| self.canonical_uri(uri)).collect::<Vec<_>>();
        let mut positions = targets
            .iter()
            .map(|&uri| (uri, None))
            .collect::<HashMap<_, _>>();
        let mut left = positions.len();
        for (i, track) in rows().enumerate() {
            if let Some(position) = positions.get_mut(track.uri.as_str()) {
                *position = Some(i);
                left -= 1;
                if left == 0 {
                    break;
                }
            }
        }
        targets.into_iter().map(|uri| positions[uri]).collect()
    }

    pub fn active_ids_for_uris(&self, uris: &[String]) -> Vec<Option<TrackId>> {
        self.uri_positions(uris.iter().map(String::as_str), false)
            .into_iter()
            .map(|pos| pos.map(|i| self.tracks[i].id))
            .collect()
    }

    /// Distinct aliases can contribute independent plays. Apply every change,
    /// including repeated targets, without ever touching archived merge inputs.
    pub fn apply_history(&mut self, changes: &[HistoryChange<'_>]) {
        let positions = self.uri_positions(changes.iter().map(|update| update.uri), true);
        let active = self.tracks.len();
        for (change, position) in changes.iter().zip(positions) {
            let Some(i) = position else { continue };
            let track = if i < active {
                &mut self.tracks[i]
            } else {
                &mut Arc::make_mut(&mut self.decisions).removed[i - active]
            };
            change.apply(track);
        }
    }

    fn history_track_mut(&mut self, uri: &str) -> Option<&mut TrackRecord> {
        let uri = self.canonical_uri(uri).to_owned();
        if let Some(i) = self.tracks.iter().position(|track| track.uri == uri) {
            return self.tracks.get_mut(i);
        }
        let i = self
            .decisions
            .removed
            .iter()
            .position(|track| track.uri == uri)?;
        Arc::make_mut(&mut self.decisions).removed.get_mut(i)
    }

    pub fn record_play(&mut self, uri: &str, played_at: u64) -> bool {
        let Some(track) = self.history_track_mut(uri) else {
            return false;
        };
        let mut state = TrackState::from(&*track);
        state.record_play(played_at);
        track.play_count = state.play_count;
        track.last_played_at = state.last_played_at;
        true
    }

    pub fn merge_history_additive(
        &mut self,
        uri: &str,
        play_count: u64,
        earliest: Option<u64>,
        latest: Option<u64>,
    ) -> bool {
        let Some(track) = self.history_track_mut(uri) else {
            return false;
        };
        HistoryChange {
            uri,
            count: HistoryCount::Add(play_count),
            earliest,
            latest,
        }
        .apply(track);
        true
    }

    pub fn merge_history_absolute(
        &mut self,
        uri: &str,
        play_count: Option<u64>,
        earliest: Option<u64>,
        latest: Option<u64>,
    ) -> bool {
        let Some(track) = self.history_track_mut(uri) else {
            return false;
        };
        HistoryChange {
            uri,
            count: HistoryCount::AtLeast(play_count),
            earliest,
            latest,
        }
        .apply(track);
        true
    }

    pub fn fill_missing_metadata(
        &mut self,
        id: TrackId,
        added_at: Option<u64>,
        kind: Option<String>,
        bitrate_kbps: Option<u32>,
    ) -> Result<bool, UnknownTrack> {
        let track = self.track_mut(id)?;
        Ok(Self::fill_missing_metadata_for(
            track,
            added_at,
            kind,
            bitrate_kbps,
        ))
    }

    /// Atomically fills missing technical metadata using one transient ID index.
    pub fn fill_missing_metadata_all(
        &mut self,
        updates: impl IntoIterator<Item = (TrackId, Option<u64>, Option<String>, Option<u32>)>,
    ) -> Result<bool, UnknownTrack> {
        let updates = updates.into_iter().collect::<Vec<_>>();
        if updates.is_empty() {
            return Ok(false);
        }
        let indexes = self
            .tracks
            .iter()
            .enumerate()
            .map(|(index, track)| (track.id, index))
            .collect::<HashMap<_, _>>();
        let updates = updates
            .into_iter()
            .map(|(id, added_at, kind, bitrate_kbps)| {
                indexes
                    .get(&id)
                    .copied()
                    .map(|index| (index, added_at, kind, bitrate_kbps))
                    .ok_or(UnknownTrack(id))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut changed = false;
        for (index, added_at, kind, bitrate_kbps) in updates {
            changed |= Self::fill_missing_metadata_for(
                &mut self.tracks[index],
                added_at,
                kind,
                bitrate_kbps,
            );
        }
        Ok(changed)
    }

    fn fill_missing_metadata_for(
        track: &mut TrackRecord,
        added_at: Option<u64>,
        kind: Option<String>,
        bitrate_kbps: Option<u32>,
    ) -> bool {
        let mut changed = false;
        if track.added_at.is_none() && added_at.is_some() {
            track.added_at = added_at;
            changed = true;
        }
        if track.kind.is_none() && kind.is_some() {
            track.kind = kind;
            changed = true;
        }
        if track.bitrate_kbps.is_none() && bitrate_kbps.is_some() {
            track.bitrate_kbps = bitrate_kbps;
            changed = true;
        }
        changed
    }

    pub fn set_album_rating(&mut self, key: AlbumKey, rating: Option<Rating>) {
        match rating {
            Some(rating) => {
                Arc::make_mut(&mut self.album_ratings).insert(key, rating);
            }
            None => {
                Arc::make_mut(&mut self.album_ratings).remove(&key);
            }
        }
    }

    pub fn album_rating(&self, key: &AlbumKey) -> Option<Rating> {
        self.album_ratings.get(key).copied()
    }

    /// Count a rated album once if any active track still belongs to it.
    /// Ratings can outlive their last visible track after an edit or removal.
    pub fn active_album_rating_count(&self) -> usize {
        let mut unmatched: HashSet<_> = self
            .album_ratings
            .keys()
            .map(|key| (key.source, key.art.as_str(), key.alb.as_str()))
            .collect();
        for track in &self.tracks {
            if unmatched.is_empty() {
                break;
            }
            unmatched.remove(&(track.source, track.art.as_str(), track.alb.as_str()));
        }
        self.album_ratings.len() - unmatched.len()
    }

    /// Effective rating = track override ?? album rating ?? unrated.
    pub fn effective_rating(&self, track: &TrackRecord) -> Option<EffectiveRating> {
        track.rating.map(EffectiveRating::Explicit).or_else(|| {
            if self.album_ratings.is_empty() {
                return None;
            }
            self.album_rating(&AlbumKey::of(track))
                .map(EffectiveRating::Inherited)
        })
    }

    /// Replaces this library wholesale (File → Restore).
    pub fn restore(&mut self, other: Library) {
        *self = other;
    }

    /// Additive import (File → Merge): dedupe by `uri`, existing records win
    /// and keep their overlay edits; album ratings merge the same way
    /// (existing keys win).
    pub fn merge(&mut self, other: Library) {
        self.merge_imported(other);
    }

    pub fn remove_uris(&mut self, uris: &[String]) -> usize {
        let uris = uris
            .iter()
            .map(String::as_str)
            .filter(|uri| !self.is_retained(uri))
            .collect::<HashSet<_>>();
        if uris.is_empty() {
            return 0;
        }
        let albums = self
            .tracks
            .iter()
            .filter(|track| uris.contains(track.uri.as_str()))
            .map(AlbumKey::of)
            .collect::<BTreeSet<_>>();
        if albums.is_empty() {
            return 0;
        }
        let before = self.tracks.len();
        self.tracks
            .retain(|track| !uris.contains(track.uri.as_str()));
        let retained_albums = self
            .tracks
            .iter()
            .chain(&self.decisions.removed)
            .chain(self.decisions.merges.iter().flat_map(|merge| &merge.before))
            .map(AlbumKey::of)
            .collect::<BTreeSet<_>>();
        Arc::make_mut(&mut self.album_ratings)
            .retain(|album, _| !albums.contains(album) || retained_albums.contains(album));
        before - self.tracks.len()
    }

    fn fresh_id(&mut self) -> TrackId {
        let id = TrackId(self.next_id);
        self.next_id = self.next_id.checked_add(1).expect("track ids exhausted");
        id
    }
}

fn merge_history_times(track: &mut TrackRecord, earliest: Option<u64>, latest: Option<u64>) {
    if let Some(earliest) = earliest {
        track.added_at = Some(track.added_at.map_or(earliest, |known| known.min(earliest)));
    }
    if let Some(latest) = latest {
        track.last_played_at = Some(
            track
                .last_played_at
                .map_or(latest, |known| known.max(latest)),
        );
    }
}

/// A record as it arrives from a provider sync or an import — everything but
/// the local id, which [`Library::add`] assigns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTrack {
    pub uri: String,
    pub source: SourceId,
    pub cat: String,
    pub art: String,
    pub alb: String,
    pub name: String,
    pub duration: Duration,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub added_at: Option<u64>,
    pub release_date: Option<String>,
    pub kind: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

// Manual impl: `SourceId` has no meaningful `Default` to derive from.
impl Default for NewTrack {
    fn default() -> Self {
        Self {
            uri: String::new(),
            source: SourceId::Music,
            cat: String::new(),
            art: String::new(),
            alb: String::new(),
            name: String::new(),
            duration: Duration::ZERO,
            track_no: None,
            disc_no: None,
            added_at: None,
            release_date: None,
            kind: None,
            bitrate_kbps: None,
        }
    }
}

/// Field edits from Get Info. `None` = leave unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackEdit {
    pub name: Option<String>,
    pub art: Option<String>,
    pub alb: Option<String>,
    pub cat: Option<String>,
}

/// An effective rating plus where it came from (drives gold vs. muted stars).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveRating {
    Explicit(Rating),
    Inherited(Rating),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown track id {0:?}")]
pub struct UnknownTrack(pub TrackId);

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(uri: &str, cat: &str, art: &str, alb: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            duration: Duration::from_secs(180),
            ..NewTrack::default()
        }
    }

    fn rating(stars: u8) -> Rating {
        Rating::new(stars).unwrap()
    }

    #[test]
    fn repeated_classifications_share_storage_and_detach_on_edit() {
        let batch = || {
            [
                track("one", "Rock", "A", "X"),
                track("two", "Rock", "B", "Y"),
            ]
        };
        let shared = |library: &Library| {
            Arc::ptr_eq(
                &library.tracks()[0].classification,
                &library.tracks()[1].classification,
            )
        };
        let mut library = Library::new();
        library.add_all(batch());
        assert!(shared(&library));
        let encoded = crate::io::export_json(&library);
        let mut loaded = crate::io::import(&encoded).unwrap();
        assert!(shared(&loaded));
        assert_eq!(crate::io::export_json(&loaded), encoded);
        let id = loaded.tracks()[0].id;
        loaded
            .edit(
                id,
                TrackEdit {
                    cat: Some("Custom".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!shared(&loaded));
        loaded.upsert_all(batch());
        assert_eq!(loaded.tracks()[0].cat, "Custom");
        assert_eq!(loaded.tracks()[0].orig_cat.as_deref(), Some("Rock"));
        assert_eq!(loaded.tracks()[1].cat, "Rock");
        assert_eq!(loaded.tracks()[1].orig_cat, None);
        let mut synced = Library::new();
        synced.upsert_all(batch());
        assert!(shared(&synced));
    }

    #[test]
    fn only_a_metadata_edit_detaches_the_catalog_record() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Band", "Album"));
        let old = library.clone();
        let original = old.get(id).unwrap();
        library.click_track_star(id, rating(5)).unwrap();
        library.set_track_enabled(id, false).unwrap();
        assert!(library.record_play("one", 10));
        let changed = library.get(id).unwrap();
        assert!(Arc::ptr_eq(&original.metadata, &changed.metadata));
        assert_eq!(original.play_count, 0);
        assert_eq!(original.rating, None);
        assert!(original.enabled);
        library
            .edit(
                id,
                TrackEdit {
                    name: Some("Renamed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(original.name, "one");
        assert_eq!(library.get(id).unwrap().name, "Renamed");
        assert!(!Arc::ptr_eq(
            &original.metadata,
            &library.get(id).unwrap().metadata
        ));
        let value = serde_json::to_value(library.get(id).unwrap()).unwrap();
        assert_eq!(value["name"], "Renamed");
        assert_eq!(value["rating"], 5);
        assert_eq!(value["enabled"], false);
        assert!(value.get("metadata").is_none());
    }

    #[test]
    fn live_plays_share_unrelated_decisions_and_album_state() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Band", "Album"));
        let removed = library.add(track("two", "Rock", "Band", "Album"));
        let album = AlbumKey::of(library.get(id).unwrap());
        library.set_album_rating(album.clone(), Some(rating(3)));
        library.remove_tracks(&[removed]).unwrap();
        let old = library.clone();
        assert!(library.record_play("one", 1));
        assert!(Arc::ptr_eq(&library.decisions, &old.decisions));
        assert!(Arc::ptr_eq(&library.album_ratings, &old.album_ratings));
        library.set_album_rating(album.clone(), None);
        assert_eq!(old.album_rating(&album), Some(rating(3)));
        assert!(library.record_play("two", 2));
        assert_eq!(old.removed_tracks()[0].play_count, 0);
        assert_eq!(library.removed_tracks()[0].play_count, 1);
    }

    #[test]
    fn add_deduplicates_uri_and_assigns_stable_unique_ids() {
        let mut library = Library::new();
        let first = library.add(track("one", "Rock", "Artist", "Album"));
        let duplicate = library.add(track("one", "Jazz", "Other", "Changed"));
        let second = library.add(track("two", "Rock", "Artist", "Album"));

        assert_eq!(duplicate, first);
        assert_ne!(second, first);
        assert_eq!(library.tracks().len(), 2);
        assert_eq!(library.get(first).unwrap().cat, "Rock");
    }

    #[test]
    fn upsert_inserts_new_track() {
        let mut library = Library::new();
        let id = library.upsert(track("one", "Rock", "Artist", "Album"));

        assert_eq!(library.tracks().len(), 1);
        assert_eq!(library.get(id).unwrap().cat, "Rock");
    }

    #[test]
    fn upsert_refreshes_unedited_category_without_other_changes() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        library.set_track_rating(id, Some(rating(5))).unwrap();
        library.set_track_enabled(id, false).unwrap();

        let mut changed = track("one", "Metal", "Other", "Changed");
        changed.name = "Changed name".into();
        let existing = library.upsert(changed);

        assert_eq!(existing, id);
        let record = library.get(id).unwrap();
        assert_eq!(record.cat, "Metal");
        assert_eq!(record.name, "one");
        assert_eq!(record.rating, Some(rating(5)));
        assert!(!record.enabled);
    }

    #[test]
    fn upsert_refreshes_provider_track_numbers() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        let mut changed = track("one", "Rock", "Artist", "Album");
        changed.track_no = Some(4);
        changed.disc_no = Some(2);

        library.upsert(changed);

        let record = library.get(id).unwrap();
        assert_eq!((record.disc_no, record.track_no), (Some(2), Some(4)));
    }

    #[test]
    fn upsert_refreshes_provider_metadata_and_preserves_play_overlay() {
        let mut library = Library::new();
        let mut original = track("one", "Rock", "Artist", "Album");
        original.added_at = Some(100);
        let id = library.upsert(original);
        assert!(library.merge_history_absolute("one", Some(9), None, Some(123)));

        let mut changed = track("one", "Rock", "Artist", "Album");
        changed.added_at = Some(200);
        changed.release_date = Some("2024-02-03".into());
        changed.kind = Some("MPEG audio file".into());
        changed.bitrate_kbps = Some(192);
        library.upsert(changed);

        let track = library.get(id).unwrap();
        assert_eq!((track.play_count, track.last_played_at), (9, Some(123)));
        assert_eq!(track.added_at, Some(100));
        assert_eq!(track.release_date.as_deref(), Some("2024-02-03"));
        assert_eq!(track.kind.as_deref(), Some("MPEG audio file"));
        assert_eq!(track.bitrate_kbps, Some(192));
    }

    #[test]
    fn bulk_sync_upsert_matches_sequential_semantics() {
        let mut sequential = Library::new();
        let id = sequential.add(track("same", "Rock", "Artist", "Album"));
        sequential
            .edit(
                id,
                TrackEdit {
                    cat: Some("Personal".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        let mut incoming = track("same", "Metal", "Changed", "Changed");
        incoming.added_at = Some(20);
        let mut earlier = incoming.clone();
        earlier.added_at = Some(10);
        let batch = vec![incoming, track("new", "Jazz", "Artist", "Other"), earlier];
        let mut bulk = sequential.clone();

        for track in batch.clone() {
            sequential.upsert(track);
        }
        bulk.upsert_all(batch);
        assert_eq!(bulk, sequential);
    }

    #[test]
    #[ignore = "release alias ingestion timings"]
    fn audit_alias_ingestion() {
        let mut library = Library::new();
        let song = |i| track(&format!("spotify:track:{i:022}"), "Rock", "Artist", "Album");
        library.add_all((0..50_000).map(song));
        let ids = [library.tracks()[0].id, library.tracks()[1].id];
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
        for kind in ["add", "alias", "album", "batch"] {
            let mut samples = Vec::new();
            for _ in 0..7 {
                let mut next = library.clone();
                let start = std::time::Instant::now();
                match kind {
                    "add" => {
                        next.add(song(50000));
                    }
                    "alias" => assert_eq!(next.upsert(song(1)), ids[0]),
                    "album" => {
                        for i in 50000..50012 {
                            next.upsert(song(i));
                        }
                    }
                    _ => next.upsert_all((50000..50500).map(song)),
                }
                samples.push(start.elapsed().as_nanos());
                assert_eq!(
                    next.tracks().len(),
                    49999
                        + match kind {
                            "add" => 1,
                            "alias" => 0,
                            "album" => 12,
                            _ => 500,
                        }
                );
            }
            samples.sort_unstable();
            eprintln!("ALIAS {kind} {}", samples[3]);
        }
    }

    #[test]
    fn ingestion_respects_active_and_removed_aliases_without_refreshing_metadata() {
        let mut library = Library::new();
        let ids = ["one", "two"].map(|uri| library.add(track(uri, "Rock", "Artist", "Album")));
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
        let alias = track("two", "Wrong", "Artist", "Album");
        for removed in [false, true] {
            if removed {
                library.remove_tracks(&ids[..1]).unwrap();
            }
            let before = library.clone();
            assert_eq!(library.add(alias.clone()), ids[0]);
            assert_eq!(library.upsert(alias.clone()), ids[0]);
            assert_eq!(library.add_all([alias.clone()]), 0);
            library.upsert_all([alias.clone()]);
            assert_eq!(library, before);
        }
    }

    #[test]
    fn history_batches_preserve_order_and_do_not_restore_hidden_tracks() {
        let mut library = Library::new();
        let ids =
            ["one", "two", "hidden"].map(|uri| library.add(track(uri, "Rock", "Artist", "Album")));
        library
            .merge_tracks(
                &ids[..2],
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Sum,
                    merged_at: 1,
                },
            )
            .unwrap();
        library.remove_tracks(&ids[2..]).unwrap();
        let mut sequential = library.clone();
        let changes = [
            ("two", HistoryCount::Add(4)),
            ("hidden", HistoryCount::Add(u64::MAX)),
            ("one", HistoryCount::AtLeast(Some(7))),
            ("missing", HistoryCount::Add(8)),
            ("two", HistoryCount::Add(2)),
        ]
        .map(|(uri, count)| HistoryChange {
            uri,
            count,
            earliest: Some(1),
            latest: Some(100),
        });
        for c in &changes {
            match c.count {
                HistoryCount::Add(n) => {
                    sequential.merge_history_additive(c.uri, n, c.earliest, c.latest)
                }
                HistoryCount::AtLeast(n) => {
                    sequential.merge_history_absolute(c.uri, n, c.earliest, c.latest)
                }
            };
        }
        library.apply_history(&changes);
        assert_eq!(library, sequential);
        assert_eq!(library.get(ids[0]).unwrap().play_count, 9);
        assert_eq!(library.removed_tracks()[0].play_count, u32::MAX);
    }

    #[test]
    fn history_merges_saturate_counts_and_keep_timestamp_extremes() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));

        assert!(library.merge_history_absolute("one", Some(8), Some(100), Some(200)));
        assert_eq!(library.get(id).unwrap().play_count, 8);
        assert!(library.merge_history_absolute("one", Some(3), Some(150), Some(150)));
        assert_eq!(library.get(id).unwrap().play_count, 8);
        assert!(library.merge_history_absolute("one", Some(12), Some(50), Some(250)));
        assert_eq!(library.get(id).unwrap().play_count, 12);
        assert!(library.merge_history_additive("one", u64::MAX, Some(75), Some(225)));

        let track = library.get(id).unwrap();
        assert_eq!(track.play_count, u32::MAX);
        assert_eq!(track.added_at, Some(50));
        assert_eq!(track.last_played_at, Some(250));
        assert!(!library.merge_history_additive("missing", 1, None, None));
        assert!(!library.merge_history_absolute("missing", Some(1), None, None));
    }

    #[test]
    fn record_play_saturates_and_never_moves_latest_time_backward() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        library.merge_history_absolute("one", Some(u32::MAX as u64), None, Some(200));

        assert!(library.record_play("one", 100));
        assert_eq!(library.get(id).unwrap().play_count, u32::MAX);
        assert_eq!(library.get(id).unwrap().last_played_at, Some(200));
        assert!(!library.record_play("missing", 300));
    }

    #[test]
    fn technical_metadata_fills_only_missing_fields() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));

        assert!(
            library
                .fill_missing_metadata(id, Some(10), Some("Spotify".into()), Some(320))
                .unwrap()
        );
        assert!(
            !library
                .fill_missing_metadata(id, Some(20), Some("Other".into()), Some(128))
                .unwrap()
        );
        let record = library.get(id).unwrap();
        assert_eq!(record.added_at, Some(10));
        assert_eq!(record.kind.as_deref(), Some("Spotify"));
        assert_eq!(record.bitrate_kbps, Some(320));
        assert_eq!(
            library.fill_missing_metadata(TrackId(u64::MAX), None, None, None),
            Err(UnknownTrack(TrackId(u64::MAX)))
        );

        let missing = library.add(track("two", "Rock", "Artist", "Album"));
        let before = library.clone();
        assert_eq!(
            library.fill_missing_metadata_all([
                (missing, Some(20), Some("Other".into()), Some(128)),
                (TrackId(u64::MAX), Some(20), None, None),
            ]),
            Err(UnknownTrack(TrackId(u64::MAX)))
        );
        assert_eq!(library, before);
        assert!(
            library
                .fill_missing_metadata_all([(missing, Some(20), Some("Other".into()), Some(128),)])
                .unwrap()
        );
        let missing = library.get(missing).unwrap();
        assert_eq!(missing.added_at, Some(20));
        assert_eq!(missing.kind.as_deref(), Some("Other"));
        assert_eq!(missing.bitrate_kbps, Some(128));
    }

    #[test]
    fn upsert_backfills_added_time_and_keeps_the_earliest_known_value() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));

        let mut discovered = track("one", "Rock", "Artist", "Album");
        discovered.added_at = Some(200);
        library.upsert(discovered);
        assert_eq!(library.get(id).unwrap().added_at, Some(200));

        let mut earlier = track("one", "Rock", "Artist", "Album");
        earlier.added_at = Some(100);
        library.upsert(earlier);
        assert_eq!(library.get(id).unwrap().added_at, Some(100));

        let mut later = track("one", "Rock", "Artist", "Album");
        later.added_at = Some(300);
        library.upsert(later);
        assert_eq!(library.get(id).unwrap().added_at, Some(100));
    }

    #[test]
    fn upsert_refreshes_original_category_without_overwriting_user_edit() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        library
            .edit(
                id,
                TrackEdit {
                    cat: Some("Personal".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();

        library.upsert(track("one", "Metal", "Other", "Changed"));

        let record = library.get(id).unwrap();
        assert_eq!(record.cat, "Personal");
        assert_eq!(record.orig_cat.as_deref(), Some("Metal"));
    }

    #[test]
    fn edit_records_original_category_only_on_first_divergence() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));

        library
            .edit(
                id,
                TrackEdit {
                    cat: Some("Jazz".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        library
            .edit(
                id,
                TrackEdit {
                    cat: Some("Rock".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();

        let record = library.get(id).unwrap();
        assert_eq!(record.cat, "Rock");
        assert_eq!(record.orig_cat.as_deref(), Some("Rock"));
    }

    #[test]
    fn track_star_click_toggles_explicit_override_and_inheritance() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        library.set_album_rating(AlbumKey::of(library.get(id).unwrap()), Some(rating(4)));

        library.click_track_star(id, rating(4)).unwrap();
        assert_eq!(
            library.effective_rating(library.get(id).unwrap()),
            Some(EffectiveRating::Explicit(rating(4)))
        );
        library.click_track_star(id, rating(4)).unwrap();
        assert_eq!(
            library.effective_rating(library.get(id).unwrap()),
            Some(EffectiveRating::Inherited(rating(4)))
        );
    }

    #[test]
    fn active_album_ratings_require_an_exact_live_album_and_count_duplicates_once() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Album"));
        library.add(track("two", "Rock", "Artist", "Album"));
        let key = AlbumKey::of(library.get(id).unwrap());
        assert_eq!(library.active_album_rating_count(), 0);
        for album in [
            key.clone(),
            AlbumKey {
                source: SourceId::Podcasts,
                ..key.clone()
            },
            AlbumKey {
                art: "Other".into(),
                ..key.clone()
            },
            AlbumKey {
                alb: "Other".into(),
                ..key
            },
        ] {
            library.set_album_rating(album, Some(rating(4)));
        }
        assert_eq!(library.active_album_rating_count(), 1);
    }

    #[test]
    fn effective_rating_precedence_and_album_reparenting() {
        let mut library = Library::new();
        let id = library.add(track("one", "Rock", "Artist", "Old"));
        let old = AlbumKey::of(library.get(id).unwrap());
        let target = AlbumKey {
            source: SourceId::Music,
            art: "Artist".into(),
            alb: "Target".into(),
        };
        library.set_album_rating(old, Some(rating(2)));
        library.set_album_rating(target, Some(rating(5)));
        assert_eq!(
            library.effective_rating(library.get(id).unwrap()),
            Some(EffectiveRating::Inherited(rating(2)))
        );

        library
            .edit(
                id,
                TrackEdit {
                    alb: Some("Unrated".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        assert_eq!(library.effective_rating(library.get(id).unwrap()), None);
        library
            .edit(
                id,
                TrackEdit {
                    alb: Some("Target".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        assert_eq!(
            library.effective_rating(library.get(id).unwrap()),
            Some(EffectiveRating::Inherited(rating(5)))
        );

        library.click_track_star(id, rating(3)).unwrap();
        library
            .edit(
                id,
                TrackEdit {
                    alb: Some("Old".into()),
                    ..TrackEdit::default()
                },
            )
            .unwrap();
        assert_eq!(
            library.effective_rating(library.get(id).unwrap()),
            Some(EffectiveRating::Explicit(rating(3)))
        );
    }

    #[test]
    fn restore_replaces_and_merge_preserves_existing_overlays() {
        let mut existing = Library::new();
        let existing_id = existing.add(track("same", "Edited", "Artist", "Album"));
        let existing_key = AlbumKey::of(existing.get(existing_id).unwrap());
        existing.set_album_rating(existing_key.clone(), Some(rating(5)));

        let mut imported = Library::new();
        imported.add(track("same", "Provider", "Artist", "Album"));
        imported.add(track("new", "Fresh", "Artist", "Other"));
        imported.set_album_rating(existing_key.clone(), Some(rating(1)));
        let new_key = AlbumKey {
            source: SourceId::Music,
            art: "Artist".into(),
            alb: "Other".into(),
        };
        imported.set_album_rating(new_key.clone(), Some(rating(3)));

        existing.merge(imported.clone());
        assert_eq!(existing.tracks().len(), 2);
        assert_eq!(existing.get(existing_id).unwrap().cat, "Edited");
        assert_eq!(existing.album_rating(&existing_key), Some(rating(5)));
        assert_eq!(existing.album_rating(&new_key), Some(rating(3)));
        let new_id = existing
            .tracks()
            .iter()
            .find(|track| track.uri == "new")
            .unwrap()
            .id;
        assert_ne!(new_id, existing_id);

        existing.restore(imported.clone());
        assert_eq!(existing, imported);
    }

    #[test]
    fn remove_uris_removes_tracks_and_only_orphaned_album_ratings() {
        let mut library = Library::new();
        let first = library.add(track("one", "Rock", "Artist", "Album"));
        library.add(track("two", "Rock", "Artist", "Album"));
        library.add(track("other", "Rock", "Artist", "Other"));
        let album = AlbumKey::of(library.get(first).unwrap());
        library.set_album_rating(album.clone(), Some(rating(5)));

        assert_eq!(library.remove_uris(&["one".into()]), 1);
        assert_eq!(library.album_rating(&album), Some(rating(5)));
        assert_eq!(library.remove_uris(&["two".into()]), 1);
        assert_eq!(library.album_rating(&album), None);
        assert_eq!(
            library
                .tracks()
                .iter()
                .map(|track| track.uri.as_str())
                .collect::<Vec<_>>(),
            ["other"]
        );
    }

    #[test]
    fn deserialization_rejects_invalid_library_invariants() {
        fn record(id: u64, uri: &str) -> serde_json::Value {
            serde_json::json!({
                "id": id,
                "uri": uri,
                "source": "music",
                "cat": "Rock",
                "art": "Artist",
                "alb": "Album",
                "name": "Track",
                "duration": {"secs": 1, "nanos": 0},
                "rating": null,
                "orig_cat": null
            })
        }
        let album = serde_json::json!({
            "source": "music",
            "art": "Artist",
            "alb": "Album"
        });
        let invalid = [
            (
                serde_json::json!({
                    "tracks": [record(1, "one"), record(1, "two")],
                    "album_ratings": [],
                    "next_id": 2
                }),
                "duplicate track id",
            ),
            (
                serde_json::json!({
                    "tracks": [record(1, "one"), record(2, "one")],
                    "album_ratings": [],
                    "next_id": 3
                }),
                "duplicate track uri",
            ),
            (
                serde_json::json!({
                    "tracks": [record(1, "")],
                    "album_ratings": [],
                    "next_id": 2
                }),
                "track uri must not be empty",
            ),
            (
                serde_json::json!({
                    "tracks": [record(u64::MAX, "one")],
                    "album_ratings": [],
                    "next_id": 0
                }),
                "exhausts the id space",
            ),
            (
                serde_json::json!({
                    "tracks": [],
                    "album_ratings": [[album.clone(), 4], [album, 5]],
                    "next_id": 0
                }),
                "duplicate album rating key",
            ),
        ];

        for (value, expected) in invalid {
            let error = serde_json::from_value::<Library>(value).unwrap_err();
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn embedded_deserialization_recomputes_next_id() {
        #[derive(Deserialize)]
        struct Journal {
            after_library: Library,
        }

        let mut journal: Journal = serde_json::from_value(serde_json::json!({
            "after_library": {
                "tracks": [{
                    "id": 7,
                    "uri": "one",
                    "source": "music",
                    "cat": "Rock",
                    "art": "Artist",
                    "alb": "Album",
                    "name": "Track",
                    "duration": {"secs": 1, "nanos": 0},
                    "rating": null,
                    "orig_cat": null
                }],
                "album_ratings": [],
                "next_id": u64::MAX
            }
        }))
        .unwrap();

        assert_eq!(
            journal
                .after_library
                .add(track("two", "Rock", "Artist", "Album")),
            TrackId(8)
        );
    }
}
