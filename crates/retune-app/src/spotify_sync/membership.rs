use retune_core::model::{NewTrack, TrackRecord};
use retune_spotify::client::Profile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SpotifyLibraryState {
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub saved_tracks: BTreeMap<String, Option<u64>>,
    #[serde(default)]
    pub saved_albums: BTreeMap<String, Arc<SavedAlbumRecord>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct SavedAlbumRecord {
    pub uri: String,
    pub name: String,
    pub artists: Vec<String>,
    pub release_date: Option<String>,
    pub album_type: Option<String>,
    pub added_at: Option<u64>,
    pub track_uris: Vec<String>,
}

/// Local record of a provider-confirmed action. Replay never contacts Spotify.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum MembershipEdit {
    SaveTracks { uris: Vec<String>, added_at: u64 },
    RemoveTrack(String),
    SaveAlbum(SavedAlbumRecord),
    RemoveAlbum(String),
}

impl MembershipEdit {
    pub fn apply(self, state: &mut SpotifyLibraryState) {
        match self {
            Self::SaveTracks { uris, added_at } => {
                for uri in uris {
                    state.add_saved_track(uri, Some(added_at));
                }
            }
            Self::RemoveTrack(uri) => {
                state.saved_tracks.remove(&uri);
            }
            Self::SaveAlbum(album) => state.add_saved_album(album),
            Self::RemoveAlbum(uri) => {
                state.saved_albums.remove(&uri);
            }
        }
    }
    pub fn candidate(&self, before: &SpotifyLibraryState) -> SpotifyLibraryState {
        let mut next = before.clone();
        self.clone().apply(&mut next);
        next
    }
}

impl SpotifyLibraryState {
    pub fn is_exact(&self) -> bool {
        self.complete && !self.account_id.is_empty()
    }

    /// The account verified for the current grant. A partial sync leaves the
    /// saved sets unknown, not the account; connecting and disconnecting clear it.
    pub fn known_account(&self) -> Option<&str> {
        (!self.account_id.is_empty()).then_some(self.account_id.as_str())
    }

    pub fn add_saved_track(&mut self, uri: String, added_at: Option<u64>) {
        self.saved_tracks
            .entry(uri)
            .and_modify(|known| *known = earliest_added_at(*known, added_at))
            .or_insert(added_at);
    }

    pub fn add_saved_album(&mut self, mut album: SavedAlbumRecord) {
        if let Some(existing) = self.saved_albums.get(&album.uri) {
            album.added_at = earliest_added_at(existing.added_at, album.added_at);
        }
        self.saved_albums.insert(album.uri.clone(), Arc::new(album));
    }

    pub fn merge_earliest_times(&self, incoming: Self) -> Self {
        if self.account_id != incoming.account_id {
            return incoming;
        }
        let mut merged = incoming;
        merge_dates(
            &self.saved_tracks,
            &mut merged.saved_tracks,
            |v| *v,
            |v, date| *v = date,
        );
        merge_dates(
            &self.saved_albums,
            &mut merged.saved_albums,
            |a| a.added_at,
            |a, date| {
                if a.added_at != date {
                    Arc::make_mut(a).added_at = date;
                }
            },
        );
        merged
    }
}

fn merge_dates<V>(
    current: &BTreeMap<String, V>,
    incoming: &mut BTreeMap<String, V>,
    date: impl Fn(&V) -> Option<u64>,
    set: impl Fn(&mut V, Option<u64>),
) {
    let mut old = current.iter().peekable();
    for (key, value) in incoming {
        while old.peek().is_some_and(|(k, _)| *k < key) {
            old.next();
        }
        if let Some((_, prior)) = old.next_if(|(k, _)| *k == key) {
            set(value, earliest_added_at(date(value), date(prior)));
        }
    }
}

fn earliest_added_at(current: Option<u64>, discovered: Option<u64>) -> Option<u64> {
    match (current, discovered) {
        (Some(current), Some(discovered)) => Some(current.min(discovered)),
        (None, discovered) => discovered,
        (current, None) => current,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpotifyTrackIdentity {
    source: retune_core::model::SourceId,
    art: String,
    alb: String,
    disc_no: Option<u32>,
    track_no: Option<u32>,
    name: String,
    duration: std::time::Duration,
    release_date: Option<String>,
}

impl SpotifyTrackIdentity {
    pub(super) fn matches_slot(&self, track: &NewTrack) -> bool {
        self.disc_no == track.disc_no
            && self.track_no == track.track_no
            && self.release_date == track.release_date
    }
    pub(super) fn refreshed(&self, track: &NewTrack) -> Self {
        Self {
            disc_no: track.disc_no,
            track_no: track.track_no,
            release_date: track.release_date.clone(),
            ..self.clone()
        }
    }
}

pub fn spotify_track_identity(track: &TrackRecord) -> Option<SpotifyTrackIdentity> {
    track
        .uri
        .starts_with("spotify:track:")
        .then(|| SpotifyTrackIdentity {
            source: track.source,
            art: track.art.clone(),
            alb: track.alb.clone(),
            disc_no: track.disc_no,
            track_no: track.track_no,
            name: track.name.clone(),
            duration: track.duration,
            release_date: track.release_date.clone(),
        })
}

pub fn spotify_new_track_identity(track: &NewTrack) -> Option<SpotifyTrackIdentity> {
    track
        .uri
        .starts_with("spotify:track:")
        .then(|| SpotifyTrackIdentity {
            source: track.source,
            art: track.art.clone(),
            alb: track.alb.clone(),
            disc_no: track.disc_no,
            track_no: track.track_no,
            name: track.name.clone(),
            duration: track.duration,
            release_date: track.release_date.clone(),
        })
}

#[test]
fn shared_album_dates_detach_only_on_change() {
    let mut original = SpotifyLibraryState::default();
    for key in ["a", "b"] {
        original.add_saved_album(SavedAlbumRecord {
            uri: key.into(),
            name: key.into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: Some(5),
            track_uris: vec!["one".into()],
        });
    }
    let mut old = original.clone();
    Arc::make_mut(old.saved_albums.get_mut("a").unwrap()).added_at = Some(1);
    let merged = old.merge_earliest_times(original.clone());
    assert_eq!(original.saved_albums["a"].added_at, Some(5));
    assert_eq!(merged.saved_albums["a"].added_at, Some(1));
    assert!(Arc::ptr_eq(
        &original.saved_albums["b"],
        &merged.saved_albums["b"]
    ));
    let json = serde_json::to_value(&merged).unwrap();
    assert_eq!(json["saved_albums"]["a"]["track_uris"][0], "one");
    assert_eq!(
        serde_json::from_value::<SpotifyLibraryState>(json).unwrap(),
        merged
    );
}

// Chain positions into the existing records, never copies of track URIs.
// Insert in reverse map order so a walk yields the original album order.
struct AlbumIndex {
    albums: Vec<Arc<SavedAlbumRecord>>,
    hash: RandomState,
    heads: Vec<usize>,
    links: Vec<AlbumLink>,
}

struct AlbumLink {
    hash: u64,
    album: usize,
    track: usize,
    next: usize,
}

impl AlbumIndex {
    fn build(state: &SpotifyLibraryState) -> Self {
        let albums: Vec<_> = state
            .saved_albums
            .values()
            .filter(|a| !a.track_uris.is_empty())
            .cloned()
            .collect();
        let count = albums.iter().map(|a| a.track_uris.len()).sum::<usize>();
        let hash = RandomState::new();
        let mut heads = vec![count; count.max(1)];
        let mut links = Vec::with_capacity(count);
        for (album, record) in albums.iter().enumerate().rev() {
            for (track, uri) in record.track_uris.iter().enumerate() {
                let tag = hash.hash_one(uri.as_str());
                let bucket = tag as usize % heads.len();
                let next = std::mem::replace(&mut heads[bucket], links.len());
                links.push(AlbumLink {
                    hash: tag,
                    album,
                    track,
                    next,
                });
            }
        }
        Self {
            albums,
            hash,
            heads,
            links,
        }
    }

    fn matching<'a>(&'a self, uri: &'a str) -> impl Iterator<Item = &'a SavedAlbumRecord> {
        let tag = self.hash.hash_one(uri);
        let mut position = self.heads[tag as usize % self.heads.len()];
        let mut last = None;
        std::iter::from_fn(move || {
            while let Some(link) = self.links.get(position) {
                position = link.next;
                if link.hash != tag {
                    continue;
                }
                let album = &self.albums[link.album];
                if last != Some(link.album) && album.track_uris[link.track] == uri {
                    last = Some(link.album);
                    return Some(album.as_ref());
                }
            }
            None
        })
    }
}

/// Saved album tracks are indexed once per published provider snapshot.
/// Readers can retain this revision without holding the membership gate.
#[derive(Clone, Default)]
pub struct PublishedMembership {
    state: SpotifyLibraryState,
    album_tracks: Arc<std::sync::OnceLock<AlbumIndex>>,
}

impl PublishedMembership {
    /// Replace the entire publication to change membership. The reverse
    /// index is valid for exactly this set of immutable records.
    pub fn state(&self) -> &SpotifyLibraryState {
        &self.state
    }

    pub fn new(state: SpotifyLibraryState) -> Arc<Self> {
        Arc::new(Self {
            state,
            album_tracks: Default::default(),
        })
    }

    pub(super) fn refreshed(self: &Arc<Self>, state: SpotifyLibraryState) -> Arc<Self> {
        if self.state.account_id != state.account_id
            || self.state.saved_albums != state.saved_albums
        {
            return Self::new(state);
        }
        if self.state.complete == state.complete && self.state.saved_tracks == state.saved_tracks {
            return self.clone();
        }
        Arc::new(Self {
            state,
            album_tracks: self.album_tracks.clone(),
        })
    }

    #[cfg(test)]
    pub(crate) fn index_storage(&self) -> usize {
        let index = self.album_tracks.get().unwrap();
        index.heads.capacity() * std::mem::size_of::<usize>()
            + index.links.capacity() * std::mem::size_of::<AlbumLink>()
            + index.albums.capacity() * std::mem::size_of::<Arc<SavedAlbumRecord>>()
    }

    pub(super) fn apply(&mut self, edit: MembershipEdit) {
        if matches!(
            &edit,
            MembershipEdit::SaveAlbum(_) | MembershipEdit::RemoveAlbum(_)
        ) {
            self.album_tracks = Default::default();
        }
        edit.apply(&mut self.state);
    }

    #[cfg(test)]
    pub fn album_index_ready(&self) -> bool {
        self.album_tracks.get().is_some()
    }
    // Known album sources remain useful on a partial snapshot. Only an exact
    // snapshot can answer the importer’s authoritative membership question.
    pub(crate) fn albums_for_track<'a>(
        &'a self,
        uri: &'a str,
    ) -> impl Iterator<Item = &'a SavedAlbumRecord> {
        self.album_tracks
            .get_or_init(|| AlbumIndex::build(&self.state))
            .matching(uri)
    }

    pub fn album_contains(&self, uri: &str) -> bool {
        self.state.is_exact() && self.albums_for_track(uri).next().is_some()
    }
}

#[test]
fn sync_preserves_only_compatible_publications() {
    let mut state = SpotifyLibraryState {
        complete: true,
        account_id: "alice".into(),
        ..Default::default()
    };
    let original = PublishedMembership::new(state.clone());
    assert!(!original.album_contains("x"));
    assert!(Arc::ptr_eq(&original, &original.refreshed(state.clone())));
    state.add_saved_track("x".into(), Some(1));
    let updated = original.refreshed(state.clone());
    assert!(updated.album_index_ready());
    assert!(original.state().saved_tracks.is_empty());
    state.account_id = "bob".into();
    assert!(!updated.refreshed(state).album_index_ready());
}

#[test]
fn album_index_agrees_with_scans_across_collisions_and_replacement() {
    let mut state = SpotifyLibraryState::default();
    for i in (0..32).rev() {
        state.add_saved_album(SavedAlbumRecord {
            uri: format!("album:{i}"),
            name: "Same display name".into(),
            artists: vec![],
            release_date: None,
            album_type: None,
            added_at: None,
            track_uris: vec![
                format!("track:{}", i % 5),
                format!("track:{}", i % 7),
                format!("track:{}", i % 5),
            ],
        });
    }
    let partial = PublishedMembership::new(state.clone());
    assert!(!partial.album_contains("track:0"));
    assert!(!partial.album_index_ready());
    let mut index = AlbumIndex::build(&state);
    // Force every candidate through the equality check, including a miss.
    for i in 0..8 {
        let uri = format!("track:{i}");
        let tag = index.hash.hash_one(uri.as_str());
        index.heads = vec![index.links.len() - 1];
        for (i, link) in index.links.iter_mut().enumerate() {
            link.hash = tag;
            link.next = i.wrapping_sub(1);
        }
        let expected = state
            .saved_albums
            .values()
            .filter(|a| a.track_uris.contains(&uri))
            .map(|a| &a.uri)
            .collect::<Vec<_>>();
        assert_eq!(
            index.matching(&uri).map(|a| &a.uri).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            partial
                .albums_for_track(&uri)
                .map(|a| &a.uri)
                .collect::<Vec<_>>(),
            expected
        );
    }
    state.complete = true;
    state.account_id = "one".into();
    let exact = PublishedMembership::new(state.clone());
    assert!(exact.album_contains("track:0"));
    state.saved_albums.clear();
    state.account_id = "two".into();
    let next = PublishedMembership::new(state);
    assert!(!next.album_contains("track:0"));
    assert!(exact.album_contains("track:0"));
}

pub fn immutable_account_id(profile: &Profile) -> Result<&str, String> {
    profile.account_id().ok_or_else(|| {
        "Spotify did not return an immutable account ID. Reconnect Spotify before continuing."
            .into()
    })
}

use std::borrow::Cow;
pub(super) fn normalized_baseline<'a>(
    current: &'a SpotifyLibraryState,
    profile_id: &str,
    account_id: &str,
) -> Cow<'a, SpotifyLibraryState> {
    if current.account_id == profile_id && current.account_id != account_id {
        let mut updated = current.clone();
        updated.account_id = account_id.to_owned();
        Cow::Owned(updated)
    } else {
        Cow::Borrowed(current)
    }
}
pub(super) fn reconciled_account<'a>(
    current: &'a SpotifyLibraryState,
    profile: &Profile,
) -> Result<(Cow<'a, SpotifyLibraryState>, bool), String> {
    let id = immutable_account_id(profile)?;
    if !current.account_id.is_empty()
        && current.account_id != profile.id
        && current.account_id != id
    {
        Ok((
            Cow::Owned(SpotifyLibraryState {
                account_id: id.to_owned(),
                ..Default::default()
            }),
            true,
        ))
    } else {
        Ok((normalized_baseline(current, &profile.id, id), false))
    }
}
#[cfg(test)]
pub fn reconcile_spotify_account(
    current: SpotifyLibraryState,
    profile: &Profile,
) -> Result<(SpotifyLibraryState, bool), String> {
    let (next, reset) = reconciled_account(&current, profile)?;
    Ok((next.into_owned(), reset))
}
pub fn rebase_sync_membership(
    baseline: &SpotifyLibraryState,
    current: &SpotifyLibraryState,
    mut incoming: SpotifyLibraryState,
) -> SpotifyLibraryState {
    if baseline.is_exact()
        && current.is_exact()
        && baseline.account_id == current.account_id
        && current.account_id == incoming.account_id
        && !std::ptr::eq(baseline, current)
    {
        apply_edits(
            &baseline.saved_tracks,
            &current.saved_tracks,
            &mut incoming.saved_tracks,
        );
        apply_edits(
            &baseline.saved_albums,
            &current.saved_albums,
            &mut incoming.saved_albums,
        );
    }
    current.merge_earliest_times(incoming)
}

// Walk the two sorted generations together. Only local edits need a tree lookup.
fn apply_edits<V: Clone + PartialEq>(
    baseline: &BTreeMap<String, V>,
    current: &BTreeMap<String, V>,
    incoming: &mut BTreeMap<String, V>,
) {
    let mut old = baseline.iter().peekable();
    for (key, value) in current {
        while let Some((removed, _)) = old.next_if(|(k, _)| *k < key) {
            incoming.remove(removed);
        }
        if old
            .next_if(|(k, _)| *k == key)
            .is_none_or(|(_, prior)| prior != value)
        {
            incoming.insert(key.clone(), value.clone());
        }
    }
    for (removed, _) in old {
        incoming.remove(removed);
    }
}

#[cfg(test)]
#[test]
fn rebase_keeps_remote_changes_and_local_edits_in_key_order() {
    let state = |entries: &[(&str, u64)]| SpotifyLibraryState {
        account_id: "id".into(),
        complete: true,
        saved_tracks: entries
            .iter()
            .map(|(k, v)| (k.to_string(), Some(*v)))
            .collect(),
        ..Default::default()
    };
    let old = state(&[("b", 2), ("d", 3), ("e", 4), ("g", 7), ("z", 9)]);
    let now = state(&[("a", 1), ("d", 3), ("e", 6), ("g", 7)]);
    let incoming = state(&[("b", 2), ("c", 4), ("d", 9), ("e", 5), ("z", 9)]);
    assert_eq!(
        rebase_sync_membership(&old, &now, incoming),
        state(&[("a", 1), ("c", 4), ("d", 3), ("e", 6)])
    );
}

impl crate::lastfm::review::SavedMembership for PublishedMembership {
    fn exact_account(&self) -> Option<&str> {
        self.state
            .is_exact()
            .then_some(self.state.account_id.as_str())
    }
    fn saved_album(&self, uri: &str) -> bool {
        self.state.saved_albums.contains_key(uri)
    }
    fn saved_track(&self, uri: &str) -> bool {
        self.state.saved_tracks.contains_key(uri)
    }
    fn album_track(&self, uri: &str) -> bool {
        self.album_contains(uri)
    }
}

#[cfg(test)]
pub fn normalize_sync_baseline(
    current: SpotifyLibraryState,
    profile_id: &str,
    account_id: &str,
) -> SpotifyLibraryState {
    normalized_baseline(&current, profile_id, account_id).into_owned()
}
