use retune_core::model::{NewTrack, TrackRecord};
use retune_spotify::client::Profile;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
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
    pub saved_albums: BTreeMap<String, SavedAlbumRecord>,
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

impl SpotifyLibraryState {
    pub fn is_exact(&self) -> bool {
        self.complete && !self.account_id.is_empty()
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
        self.saved_albums.insert(album.uri.clone(), album);
    }

    pub fn merge_earliest_times(self, incoming: Self) -> Self {
        if self.account_id != incoming.account_id {
            return incoming;
        }
        let mut merged = incoming;
        for (uri, added_at) in self.saved_tracks {
            if let Some(current) = merged.saved_tracks.get_mut(&uri) {
                *current = earliest_added_at(*current, added_at);
            }
        }
        for (uri, existing) in self.saved_albums {
            if let Some(current) = merged.saved_albums.get_mut(&uri) {
                current.added_at = earliest_added_at(existing.added_at, current.added_at);
            }
        }
        merged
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
    pub fn refreshed(&self, track: &NewTrack) -> Self {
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

/// Saved album tracks are indexed once per published provider snapshot.
/// Readers can retain this revision without holding the membership gate.
pub struct PublishedMembership {
    pub state: SpotifyLibraryState,
    album_tracks: std::sync::OnceLock<HashSet<String>>,
}

impl PublishedMembership {
    pub fn new(state: SpotifyLibraryState) -> Arc<Self> {
        Arc::new(Self {
            state,
            album_tracks: Default::default(),
        })
    }

    pub fn album_index_ready(&self) -> bool {
        self.album_tracks.get().is_some()
    }
    pub fn album_contains(&self, uri: &str) -> bool {
        self.state.is_exact()
            && self
                .album_tracks
                .get_or_init(|| {
                    self.state
                        .saved_albums
                        .values()
                        .flat_map(|album| album.track_uris.iter().cloned())
                        .collect()
                })
                .contains(uri)
    }
}

pub fn immutable_account_id(profile: &Profile) -> Result<&str, String> {
    profile.account_id().ok_or_else(|| {
        "Spotify did not return an immutable account ID. Reconnect Spotify before continuing."
            .into()
    })
}

pub fn reconcile_spotify_account(
    mut current: SpotifyLibraryState,
    profile: &Profile,
) -> Result<(SpotifyLibraryState, bool), String> {
    let account_id = immutable_account_id(profile)?;
    if current.account_id == profile.id {
        current.account_id = account_id.to_owned();
        Ok((current, false))
    } else if !current.account_id.is_empty() && current.account_id != account_id {
        Ok((
            SpotifyLibraryState {
                account_id: account_id.to_owned(),
                ..SpotifyLibraryState::default()
            },
            true,
        ))
    } else {
        Ok((current, false))
    }
}

pub fn rebase_sync_membership(
    baseline: &SpotifyLibraryState,
    current: &SpotifyLibraryState,
    mut incoming: SpotifyLibraryState,
) -> SpotifyLibraryState {
    if !baseline.is_exact()
        || !current.is_exact()
        || baseline.account_id != current.account_id
        || current.account_id != incoming.account_id
    {
        return current.clone().merge_earliest_times(incoming);
    }
    for uri in baseline.saved_tracks.keys() {
        if !current.saved_tracks.contains_key(uri) {
            incoming.saved_tracks.remove(uri);
        }
    }
    for (uri, added_at) in &current.saved_tracks {
        if baseline.saved_tracks.get(uri) != Some(added_at) {
            incoming.saved_tracks.insert(uri.clone(), *added_at);
        }
    }
    for uri in baseline.saved_albums.keys() {
        if !current.saved_albums.contains_key(uri) {
            incoming.saved_albums.remove(uri);
        }
    }
    for (uri, album) in &current.saved_albums {
        if baseline.saved_albums.get(uri) != Some(album) {
            incoming.saved_albums.insert(uri.clone(), album.clone());
        }
    }
    current.clone().merge_earliest_times(incoming)
}

pub fn normalize_sync_baseline(
    mut baseline: SpotifyLibraryState,
    profile_id: &str,
    account_id: &str,
) -> SpotifyLibraryState {
    if baseline.account_id == profile_id {
        baseline.account_id = account_id.to_owned();
    }
    baseline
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
