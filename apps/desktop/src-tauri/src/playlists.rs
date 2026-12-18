use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use retune_core::model::Library;
use retune_spotify::{
    client::{Playlist, SpotifyClient, Track, Transport},
    tokens::Tokens,
    Error,
};
use serde::{Deserialize, Serialize};

const PLAYLIST_PAGE_SIZE: u32 = 50;
const TRACK_PAGE_SIZE: u32 = 50;
pub(crate) const MAX_PLAYLIST_NAME_BYTES: usize = 1024;
pub(crate) const MAX_PLAYLIST_ID_BYTES: usize = 1024;
pub(crate) const MAX_PLAYLIST_URI_BYTES: usize = 4096;
pub(crate) const MAX_PLAYLIST_VECTOR_ITEMS: usize = 10_000;
pub(crate) const TRACK_METADATA_VERSION: u8 = 2;
pub const RECONNECT_HINT: &str = "Reconnect to Spotify to enable playlists (File → Account).";
pub const STALE_PLAYLIST: &str = "Playlist changed elsewhere — reloaded.";

pub(crate) fn validate_playlist_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_PLAYLIST_ID_BYTES {
        return Err("Playlist ID is invalid or too long.".into());
    }
    Ok(())
}

pub(crate) fn validate_playlist_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > MAX_PLAYLIST_NAME_BYTES {
        return Err("Playlist name is required and must not be too long.".into());
    }
    Ok(())
}

pub(crate) fn validate_playlist_ids(ids: &[String]) -> Result<(), String> {
    if ids.len() > MAX_PLAYLIST_VECTOR_ITEMS {
        return Err("Too many playlist IDs were supplied.".into());
    }
    ids.iter().try_for_each(|id| validate_playlist_id(id))
}

pub(crate) fn validate_playlist_uris(uris: &[String]) -> Result<(), String> {
    if uris.len() > MAX_PLAYLIST_VECTOR_ITEMS {
        return Err("Too many track URIs were supplied.".into());
    }
    if uris
        .iter()
        .any(|uri| uri.is_empty() || uri.len() > MAX_PLAYLIST_URI_BYTES)
    {
        return Err("A track URI is invalid or too long.".into());
    }
    Ok(())
}

pub(crate) fn validate_playlist_indices(indices: &[u32]) -> Result<(), String> {
    if indices.len() > MAX_PLAYLIST_VECTOR_ITEMS {
        return Err("Too many playlist positions were supplied.".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct PlaylistCache {
    #[serde(deserialize_with = "read_playlists")]
    pub playlists: Vec<CachedPlaylist>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedPlaylist {
    pub id: String,
    pub name: String,
    pub snapshot_id: String,
    pub owned: bool,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub track_count: usize,
    pub tracks: PlaylistOrder,
    #[serde(default)]
    pub track_metadata_version: u8,
    #[serde(default)]
    pub shadow: Option<crate::shadow_playlists::Shadow>,
    #[serde(default, alias = "non_library_tracks")]
    pub spotify_tracks: Arc<[CachedTrack]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CachedTrack {
    pub uri: String,
    pub name: String,
    pub art: String,
    pub alb: String,
    pub duration: u64,
    #[serde(default)]
    pub disc_no: Option<u32>,
    #[serde(default)]
    pub track_no: Option<u32>,
    #[serde(default)]
    pub release_date: Option<String>,
}

/// The URI sequence is authoritative, including gaps in legacy metadata and
/// duplicate occurrences. Aligned metadata already contains that exact list.
#[derive(Clone, Debug, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct PlaylistOrder {
    source: UriSource,
    positions: Option<Arc<[usize]>>,
}

#[derive(Clone, Debug)]
enum UriSource {
    Metadata(Arc<[CachedTrack]>),
    Explicit(Arc<[String]>),
}

impl From<Vec<String>> for PlaylistOrder {
    fn from(uris: Vec<String>) -> Self {
        Self {
            source: UriSource::Explicit(uris.into()),
            positions: None,
        }
    }
}

impl Default for PlaylistOrder {
    fn default() -> Self {
        Vec::new().into()
    }
}

impl PlaylistOrder {
    pub fn metadata(rows: Arc<[CachedTrack]>) -> Self {
        Self {
            source: UriSource::Metadata(rows),
            positions: None,
        }
    }

    fn reuse_metadata(&mut self, rows: &Arc<[CachedTrack]>) {
        if self.len() != rows.len() {
            return;
        }
        if self.iter().eq(rows.iter().map(|t| &t.uri)) {
            *self = Self::metadata(Arc::clone(rows));
            return;
        }
        // A saved reorder leaves the metadata array in its original order.
        // Positions resolve URI text only. Display metadata continues to use
        // the first matching record, even when a URI occurs multiple times.
        let by_uri: HashMap<_, _> = rows
            .iter()
            .enumerate()
            .map(|(i, row)| (row.uri.as_str(), i))
            .collect();
        let positions = self
            .iter()
            .map(|uri| by_uri.get(uri.as_str()).copied())
            .collect::<Option<Arc<[usize]>>>();
        if positions.is_some() {
            *self = Self {
                source: UriSource::Metadata(Arc::clone(rows)),
                positions,
            };
        }
    }

    pub fn len(&self) -> usize {
        match &self.source {
            UriSource::Metadata(rows) => rows.len(),
            UriSource::Explicit(uris) => uris.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, i: usize) -> Option<&String> {
        let i = match &self.positions {
            Some(order) => *order.get(i)?,
            None => i,
        };
        match &self.source {
            UriSource::Metadata(rows) => rows.get(i).map(|row| &row.uri),
            UriSource::Explicit(uris) => uris.get(i),
        }
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &String> + Clone {
        (0..self.len()).map(|i| &self[i])
    }
}

impl std::ops::Index<usize> for PlaylistOrder {
    type Output = String;
    fn index(&self, i: usize) -> &String {
        self.get(i).expect("playlist position out of bounds")
    }
}

impl PartialEq for PlaylistOrder {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for PlaylistOrder {}

impl Serialize for PlaylistOrder {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

fn read_playlists<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<CachedPlaylist>, D::Error> {
    struct Lists;
    impl<'de> serde::de::Visitor<'de> for Lists {
        type Value = Vec<CachedPlaylist>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a sequence of playlists")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut lists = Vec::new();
            while let Some(mut list) = seq.next_element::<CachedPlaylist>()? {
                list.tracks.reuse_metadata(&list.spotify_tracks);
                lists.push(list);
            }
            Ok(lists)
        }
    }
    d.deserialize_seq(Lists)
}

/// Reuse the metadata already shown in playlists; membership remains owned by
/// SpotifyMembership. Technical fields absent from older caches stay unknown.
pub(crate) fn cached_library_tracks(
    cache: &PlaylistCache,
    uris: &[String],
) -> Vec<retune_core::model::NewTrack> {
    let wanted = uris.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut seen = HashSet::new();
    cache
        .playlists
        .iter()
        .flat_map(|playlist| playlist.spotify_tracks.iter())
        .filter(|track| {
            wanted.contains(track.uri.as_str())
                && !track.name.is_empty()
                && !track.art.is_empty()
                && !track.alb.is_empty()
                && track.duration > 0
                && seen.insert(track.uri.as_str())
        })
        .map(|track| retune_core::model::NewTrack {
            uri: track.uri.clone(),
            source: retune_core::model::SourceId::Music,
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            cat: retune_core::UNCATEGORIZED.into(),
            duration: std::time::Duration::from_millis(track.duration),
            disc_no: track.disc_no,
            track_no: track.track_no,
            release_date: track.release_date.clone(),
            kind: Some("Spotify".into()),
            ..Default::default()
        })
        .collect()
}

pub async fn sync<T: Transport>(
    client: &SpotifyClient<T>,
    current: &PlaylistCache,
) -> retune_spotify::Result<PlaylistCache> {
    let user_id = client.me().await?.id;
    let mut refreshed = HashMap::new();
    let mut spotify_order = vec![];
    let mut offset = 0;
    let mut incomplete = false;
    loop {
        let page = client
            .playlists(offset, PLAYLIST_PAGE_SIZE, &user_id)
            .await?;
        incomplete |= page.skipped > 0;
        let count = (page.items.len() + page.skipped) as u32;
        for summary in page.items {
            let cached = current
                .playlists
                .iter()
                .find(|playlist| playlist.id == summary.id)
                .filter(|p| p.shadow.as_ref().is_none_or(|s| s.account == user_id));
            spotify_order.push(summary.id.clone());
            if let Some(shadow) =
                cached.filter(|p| p.shadow.as_ref().is_some_and(|s| s.account == user_id))
            {
                refreshed.insert(summary.id, shadow.clone());
                continue;
            }
            if !summary.owned && !summary.collaborative {
                let mut cached = cached.cloned().unwrap_or_else(|| CachedPlaylist {
                    id: summary.id.clone(),
                    name: summary.name.clone(),
                    snapshot_id: summary.snapshot_id.clone(),
                    owned: false,
                    owner: None,
                    track_count: 0,
                    tracks: Default::default(),
                    shadow: None,
                    track_metadata_version: TRACK_METADATA_VERSION,
                    spotify_tracks: Default::default(),
                });
                cached.name = summary.name;
                cached.snapshot_id = summary.snapshot_id;
                cached.owner = Some(summary.owner.display_name.unwrap_or(summary.owner.id));
                cached.track_count = summary.tracks.total as usize;
                refreshed.insert(summary.id, cached);
                continue;
            }
            refreshed.insert(
                summary.id.clone(),
                if cached.is_some_and(|playlist| {
                    playlist.snapshot_id == summary.snapshot_id
                        && playlist.track_metadata_version == TRACK_METADATA_VERSION
                        && (playlist.track_count == 0 || !playlist.tracks.is_empty())
                }) {
                    let mut cached = cached.expect("checked above").clone();
                    cached.name = summary.name;
                    cached.owned = summary.owned;
                    cached.owner = Some(summary.owner.display_name.unwrap_or(summary.owner.id));
                    cached.track_count = summary.tracks.total as usize;
                    cached
                } else {
                    fetch(client, summary).await?
                },
            );
        }
        offset += count;
        if count == 0 || page.next.is_none() {
            break;
        }
    }
    let mut playlists = current
        .playlists
        .iter()
        .filter_map(|playlist| {
            refreshed.remove(&playlist.id).or_else(|| {
                (playlist
                    .shadow
                    .as_ref()
                    .is_some_and(|s| s.account == user_id)
                    || (incomplete && playlist.shadow.is_none()))
                .then(|| playlist.clone())
            })
        })
        .collect::<Vec<_>>();
    playlists.extend(
        spotify_order
            .into_iter()
            .filter_map(|id| refreshed.remove(&id)),
    );
    Ok(PlaylistCache { playlists })
}

pub fn reorder_playlists(cache: &mut PlaylistCache, ids: &[String]) -> Result<(), String> {
    validate_playlist_ids(ids)?;
    if ids.len() != cache.playlists.len()
        || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        || ids
            .iter()
            .any(|id| !cache.playlists.iter().any(|playlist| &playlist.id == id))
    {
        return Err("Playlist reorder must contain every playlist exactly once.".into());
    }
    let mut by_id = std::mem::take(&mut cache.playlists)
        .into_iter()
        .map(|playlist| (playlist.id.clone(), playlist))
        .collect::<HashMap<_, _>>();
    cache.playlists = ids
        .iter()
        .map(|id| by_id.remove(id).expect("validated playlist id"))
        .collect();
    Ok(())
}

pub async fn unfollow<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    id: &str,
) -> retune_spotify::Result<()> {
    validate_playlist_id(id).map_err(Error::InvalidRequest)?;
    if !cache.playlists.iter().any(|playlist| playlist.id == id) {
        return Err(Error::InvalidRequest(format!("unknown playlist {id}")));
    }
    client.unfollow_playlist(id).await?;
    cache.playlists.retain(|playlist| playlist.id != id);
    Ok(())
}

pub async fn create<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    name: &str,
) -> retune_spotify::Result<()> {
    validate_playlist_name(name).map_err(Error::InvalidRequest)?;
    let created = client.create_playlist(name).await?;
    cache.playlists.push(CachedPlaylist {
        id: created.id,
        name: created.name,
        snapshot_id: created.snapshot_id,
        owned: true,
        owner: None,
        track_count: 0,
        tracks: Default::default(),
        shadow: None,
        track_metadata_version: TRACK_METADATA_VERSION,
        spotify_tracks: Default::default(),
    });
    Ok(())
}

pub async fn add<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    library: &Library,
    id: &str,
    uris: Vec<String>,
) -> Result<(), PlaylistAddError> {
    validate_playlist_id(id)
        .map_err(|message| PlaylistAddError::Spotify(Error::InvalidRequest(message)))?;
    validate_playlist_uris(&uris)
        .map_err(|message| PlaylistAddError::Spotify(Error::InvalidRequest(message)))?;
    reject_local_uris(&uris, |uri| {
        library
            .tracks()
            .iter()
            .find(|track| track.uri == uri)
            .map(|track| track.name.clone())
    })
    .map_err(PlaylistAddError::Local)?;
    let index = cache
        .playlists
        .iter()
        .position(|playlist| playlist.id == id)
        .ok_or_else(|| PlaylistAddError::Unknown(id.into()))?;
    if !cache.playlists[index].owned {
        return Err(PlaylistAddError::ReadOnly);
    }
    let snapshot_id = client.add_playlist_tracks(id, &uris, None).await?;
    let (track_count, tracks, spotify_tracks) = fetch_tracks(client, id).await?;
    let playlist = &mut cache.playlists[index];
    playlist.snapshot_id = snapshot_id;
    playlist.track_count = track_count;
    playlist.tracks = tracks;
    playlist.track_metadata_version = TRACK_METADATA_VERSION;
    playlist.spotify_tracks = spotify_tracks;
    Ok(())
}

#[derive(Debug)]
pub enum PlaylistAddError {
    Local(String),
    Unknown(String),
    ReadOnly,
    Spotify(Error),
}

pub(crate) fn reject_local_uris(
    uris: &[String],
    mut name: impl FnMut(&str) -> Option<String>,
) -> Result<(), String> {
    let local = uris
        .iter()
        .filter(|uri| uri.starts_with("file:"))
        .map(|uri| {
            name(uri).unwrap_or_else(|| {
                crate::localfiles::path_from_file_uri(uri)
                    .ok()
                    .and_then(|path| {
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| uri.clone())
            })
        })
        .collect::<Vec<_>>();
    if local.is_empty() {
        return Ok(());
    }
    let count = local.len();
    let remaining = count.saturating_sub(3);
    let mut message = format!(
        "{count} local file track{} can't be added to Spotify: {}",
        if count == 1 { "" } else { "s" },
        local.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
    );
    if remaining > 0 {
        message.push_str(&format!(" + {remaining} more"));
    }
    message.push_str(". Local files stay local.");
    Err(message)
}

impl From<Error> for PlaylistAddError {
    fn from(error: Error) -> Self {
        Self::Spotify(error)
    }
}

pub async fn reorder<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    id: &str,
    range_start: u32,
    insert_before: u32,
    range_length: u32,
) -> Result<(), PlaylistMutationError> {
    validate_playlist_id(id).map_err(PlaylistMutationError::Other)?;
    let playlist = cache
        .playlists
        .iter()
        .find(|playlist| playlist.id == id)
        .ok_or_else(|| PlaylistMutationError::Other(format!("Unknown playlist {id}")))?;
    if !playlist.owned {
        return Err(PlaylistMutationError::Other(
            "Only your playlists can be reordered.".into(),
        ));
    }
    if playlist.tracks.len() != playlist.track_count {
        return Err(PlaylistMutationError::Other(
            "This playlist contains items Retune cannot safely reorder.".into(),
        ));
    }
    validate_reorder(
        playlist.tracks.len(),
        range_start,
        insert_before,
        range_length,
    )
    .map_err(PlaylistMutationError::Other)?;
    let snapshot_id = playlist.snapshot_id.clone();
    let result = client
        .reorder_playlist_tracks(id, range_start, insert_before, range_length, &snapshot_id)
        .await;
    let new_snapshot = recover_stale_snapshot(client, cache, id, result).await?;
    let playlist = cache
        .playlists
        .iter_mut()
        .find(|playlist| playlist.id == id)
        .expect("playlist still exists");
    reorder_uris(
        &mut playlist.tracks,
        range_start as usize,
        insert_before as usize,
        range_length as usize,
    );
    playlist.snapshot_id = new_snapshot;
    Ok(())
}

#[derive(Debug)]
pub enum PlaylistMutationError {
    Reloaded,
    Spotify(Error),
    Other(String),
}

impl From<Error> for PlaylistMutationError {
    fn from(error: Error) -> Self {
        Self::Spotify(error)
    }
}

async fn recover_stale_snapshot<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    id: &str,
    result: retune_spotify::Result<String>,
) -> Result<String, PlaylistMutationError> {
    match result {
        Ok(snapshot) => Ok(snapshot),
        Err(Error::AmbiguousMutation { .. }) => {
            refresh_one(client, cache, id)
                .await
                .map_err(PlaylistMutationError::Spotify)?;
            Err(PlaylistMutationError::Reloaded)
        }
        Err(Error::Http {
            status: 400 | 409, ..
        }) => {
            refresh_one(client, cache, id)
                .await
                .map_err(PlaylistMutationError::Spotify)?;
            Err(PlaylistMutationError::Reloaded)
        }
        Err(error) => Err(PlaylistMutationError::Spotify(error)),
    }
}

pub async fn remove<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    id: &str,
    indices: &[u32],
) -> Result<(), PlaylistMutationError> {
    validate_playlist_id(id).map_err(PlaylistMutationError::Other)?;
    validate_playlist_indices(indices).map_err(PlaylistMutationError::Other)?;
    let playlist = cache
        .playlists
        .iter()
        .find(|playlist| playlist.id == id)
        .ok_or_else(|| PlaylistMutationError::Other(format!("Unknown playlist {id}")))?;
    if !playlist.owned {
        return Err(PlaylistMutationError::Other(
            "Only your playlists can be changed.".into(),
        ));
    }
    if playlist.tracks.len() != playlist.track_count {
        return Err(PlaylistMutationError::Other(
            "This playlist contains items Retune cannot safely remove.".into(),
        ));
    }
    if indices.is_empty() {
        return Err(PlaylistMutationError::Other(
            "Select at least one track to remove.".into(),
        ));
    }
    let selected = indices
        .iter()
        .map(|index| *index as usize)
        .collect::<HashSet<_>>();
    if selected.len() != indices.len()
        || selected.iter().any(|index| *index >= playlist.tracks.len())
    {
        return Err(PlaylistMutationError::Other(
            "Playlist removal selection is invalid.".into(),
        ));
    }
    let selected_uris = selected
        .iter()
        .map(|index| playlist.tracks[*index].as_str())
        .collect::<HashSet<_>>();
    if playlist
        .tracks
        .iter()
        .enumerate()
        .any(|(index, uri)| selected_uris.contains(uri.as_str()) && !selected.contains(&index))
    {
        return Err(PlaylistMutationError::Other(
            "Select every occurrence of a duplicate track before removing it.".into(),
        ));
    }
    let mut seen = HashSet::new();
    let uris = indices
        .iter()
        .map(|index| playlist.tracks[*index as usize].clone())
        .filter(|uri| seen.insert(uri.clone()))
        .collect::<Vec<_>>();
    let snapshot_id = playlist.snapshot_id.clone();
    let result = client.remove_playlist_tracks(id, &uris, &snapshot_id).await;
    let new_snapshot = recover_stale_snapshot(client, cache, id, result).await?;
    let (track_count, tracks, spotify_tracks) = fetch_tracks(client, id).await?;
    let playlist = cache
        .playlists
        .iter_mut()
        .find(|playlist| playlist.id == id)
        .expect("playlist still exists");
    playlist.snapshot_id = new_snapshot;
    playlist.track_count = track_count;
    playlist.tracks = tracks;
    playlist.track_metadata_version = TRACK_METADATA_VERSION;
    playlist.spotify_tracks = spotify_tracks;
    Ok(())
}

#[derive(Debug)]
pub(crate) enum PlaylistFailure {
    ReconnectRequired,
    Spotify(Error),
}

pub(crate) fn classify_error(error: Error, tokens: Option<&Tokens>) -> PlaylistFailure {
    if matches!(error, Error::Http { status: 403, .. })
        && tokens.is_some_and(|tokens| !tokens.missing_scopes().is_empty())
    {
        PlaylistFailure::ReconnectRequired
    } else {
        PlaylistFailure::Spotify(error)
    }
}

async fn refresh_one<T: Transport>(
    client: &SpotifyClient<T>,
    cache: &mut PlaylistCache,
    id: &str,
) -> retune_spotify::Result<()> {
    let user_id = client.me().await?.id;
    let mut offset = 0;
    loop {
        let page = client
            .playlists(offset, PLAYLIST_PAGE_SIZE, &user_id)
            .await?;
        let count = (page.items.len() + page.skipped) as u32;
        if let Some(summary) = page.items.into_iter().find(|playlist| playlist.id == id) {
            let refreshed = fetch(client, summary).await?;
            if let Some(existing) = cache
                .playlists
                .iter_mut()
                .find(|playlist| playlist.id == id)
            {
                *existing = refreshed;
            } else {
                cache.playlists.push(refreshed);
            }
            return Ok(());
        }
        offset += count;
        if count == 0 || page.next.is_none() {
            return Err(Error::InvalidRequest(format!("unknown playlist {id}")));
        }
    }
}

async fn fetch<T: Transport>(
    client: &SpotifyClient<T>,
    summary: Playlist,
) -> retune_spotify::Result<CachedPlaylist> {
    let (track_count, tracks, spotify_tracks) = fetch_tracks(client, &summary.id).await?;
    Ok(CachedPlaylist {
        id: summary.id,
        name: summary.name,
        snapshot_id: summary.snapshot_id,
        owned: summary.owned,
        owner: Some(summary.owner.display_name.unwrap_or(summary.owner.id)),
        track_count,
        tracks,
        shadow: None,
        track_metadata_version: TRACK_METADATA_VERSION,
        spotify_tracks,
    })
}

async fn fetch_tracks<T: Transport>(
    client: &SpotifyClient<T>,
    id: &str,
) -> retune_spotify::Result<(usize, PlaylistOrder, Arc<[CachedTrack]>)> {
    let mut spotify_tracks = vec![];
    let mut track_count = None;
    let mut offset = 0;
    loop {
        let page = client.playlist_tracks(id, offset, TRACK_PAGE_SIZE).await?;
        track_count.get_or_insert(page.total as usize);
        let count = (page.items.len() + page.skipped) as u32;
        for track in page.items {
            spotify_tracks.push(cached_track(&track));
        }
        offset += count;
        if count == 0 || page.next.is_none() {
            break;
        }
    }
    let spotify_tracks: Arc<[CachedTrack]> = spotify_tracks.into();
    Ok((
        track_count.unwrap_or_default(),
        PlaylistOrder::metadata(Arc::clone(&spotify_tracks)),
        spotify_tracks,
    ))
}

fn cached_track(track: &Track) -> CachedTrack {
    CachedTrack {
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
        duration: track.duration_ms.unwrap_or_default(),
        disc_no: track.disc_number,
        track_no: track.track_number,
        release_date: track
            .album
            .as_ref()
            .and_then(|album| album.release_date.clone()),
    }
}

fn validate_reorder(
    track_count: usize,
    range_start: u32,
    insert_before: u32,
    range_length: u32,
) -> Result<(), String> {
    let start = range_start as usize;
    let length = range_length as usize;
    if length == 0
        || start
            .checked_add(length)
            .is_none_or(|end| end > track_count)
        || insert_before as usize > track_count
    {
        return Err("Playlist reorder range is out of bounds.".into());
    }
    Ok(())
}

fn reorder_uris(order: &mut PlaylistOrder, start: usize, insert_before: usize, length: usize) {
    let len = order.len();
    let positions = order.positions.get_or_insert_with(|| (0..len).collect());
    let positions = Arc::make_mut(positions);
    let destination = if insert_before > start {
        insert_before.saturating_sub(length)
    } else {
        insert_before
    };
    if destination < start {
        positions[destination..start + length].rotate_right(length);
    } else if destination > start {
        positions[start..destination + length].rotate_left(length);
    }
}

#[cfg(test)]
mod tests {
    use crate::store::FsPlaylistStore;
    use retune_core::model::NewTrack;
    use retune_spotify::{
        client::{fake_client, FakeTransport, Method, Response},
        tokens::InMemoryTokenStore,
    };

    use super::*;

    #[test]
    fn complete_and_reordered_uri_sequences_borrow_metadata_and_round_trip() {
        let wire = |uris: &[&str]| {
            serde_json::json!({"playlists": [{
                "id":"p", "name":"Mix", "snapshot_id":"s", "owned":true, "tracks":uris,
                "non_library_tracks": (["a","b","a"].map(|uri| serde_json::json!({
                    "uri":uri, "name":"n", "art":"artist", "alb":"album", "duration":1
                })))
            }]})
        };
        for uris in [
            vec!["a", "b", "a"],
            vec!["a", "a", "b"],
            vec!["a", "missing", "b"],
            vec!["a", "missing"],
            vec![],
        ] {
            let cache: PlaylistCache = serde_json::from_value(wire(&uris)).unwrap();
            let list = &cache.playlists[0];
            let complete = uris.len() == 3 && !uris.contains(&"missing");
            assert_eq!(
                matches!(list.tracks.source, UriSource::Metadata(_)),
                complete
            );
            assert_eq!(list.tracks.positions.is_some(), uris == ["a", "a", "b"]);
            if let UriSource::Metadata(rows) = &list.tracks.source {
                assert!(Arc::ptr_eq(rows, &list.spotify_tracks));
            }
            assert_eq!(list.tracks.iter().collect::<Vec<_>>(), uris);
            let saved = serde_json::to_value(&cache).unwrap();
            assert_eq!(saved["playlists"][0]["tracks"], serde_json::json!(uris));
            assert_eq!(
                serde_json::from_value::<PlaylistCache>(saved).unwrap(),
                cache
            );
        }
    }

    #[test]
    fn range_moves_only_detach_positions_from_older_snapshots() {
        let original: PlaylistOrder = ["a", "b", "c", "d", "a"].map(String::from).to_vec().into();
        let mut next = original.clone();
        reorder_uris(&mut next, 1, 5, 2);
        assert_eq!(next.iter().collect::<Vec<_>>(), ["a", "d", "a", "b", "c"]);
        let previous = next.clone();
        reorder_uris(&mut next, 3, 1, 2);
        assert_eq!(original, next);
        assert_eq!(
            previous.iter().collect::<Vec<_>>(),
            ["a", "d", "a", "b", "c"]
        );
        assert!(next.get(5).is_none());
        assert!(std::ptr::eq(&original[1], &previous[3]));
    }

    fn cached() -> PlaylistCache {
        PlaylistCache {
            playlists: vec![CachedPlaylist {
                id: "playlist".into(),
                name: "Old name".into(),
                snapshot_id: "same".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["spotify:track:1".into(), "spotify:track:2".into()].into(),
                shadow: None,
                track_metadata_version: TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        }
    }

    fn shadowed() -> PlaylistCache {
        let mut cache = cached();
        cache.playlists[0].owned = false;
        cache.playlists[0].shadow = Some(crate::shadow_playlists::Shadow {
            account: "user".into(),
            refreshed_at: 10,
            attempted_at: 10,
            error: None,
        });
        cache
    }

    #[test]
    fn shadow_failure_keeps_tracks_and_survives_disk_round_trip() {
        let mut cache = shadowed();
        let before = cache.playlists[0].clone();
        assert!(crate::shadow_playlists::apply_refresh(
            &mut cache.playlists[0],
            Err("offline".into()),
            30
        )
        .is_err());
        assert_eq!(cache.playlists[0].tracks, before.tracks);
        assert_eq!(cache.playlists[0].snapshot_id, before.snapshot_id);
        assert_eq!(cache.playlists[0].shadow.as_ref().unwrap().refreshed_at, 10);
        assert_eq!(
            cache.playlists[0].shadow.as_ref().unwrap().error.as_deref(),
            Some("offline")
        );
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();
        assert_eq!(store.load().unwrap(), cache);
        let mut legacy = serde_json::to_value(cached()).unwrap();
        legacy["playlists"][0]
            .as_object_mut()
            .unwrap()
            .remove("shadow");
        assert!(serde_json::from_value::<PlaylistCache>(legacy)
            .unwrap()
            .playlists[0]
            .shadow
            .is_none());
    }

    #[tokio::test]
    async fn web_sync_preserves_shadows_only_for_the_same_account() {
        for (user, summaries, expected) in [
            ("user", serde_json::json!([]), true),
            ("other", serde_json::json!([]), false),
            (
                "user",
                serde_json::json!([{
                    "id": "playlist", "name": "Web summary", "snapshot_id": "web",
                    "owner": {"id": "spotify"}, "tracks": {"total": 999}
                }]),
                true,
            ),
        ] {
            let client = fake_client(
                [
                    Response::json(200, serde_json::json!({"id": user})),
                    Response::json(200, serde_json::json!({"items": summaries, "next": null})),
                ],
                &retune_spotify::auth::SCOPES,
            );
            let current = shadowed();
            let synced = sync(&client, &current).await.unwrap();
            if expected {
                assert_eq!(synced, current);
            } else {
                assert!(synced.playlists.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn shadow_content_is_read_only() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = shadowed();
        assert!(matches!(
            add(
                &client,
                &mut cache,
                &Library::new(),
                "playlist",
                vec!["spotify:track:new".into()]
            )
            .await,
            Err(PlaylistAddError::ReadOnly)
        ));
        assert!(reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .is_err());
        assert!(remove(&client, &mut cache, "playlist", &[0]).await.is_err());
        assert!(client.transport().requests().is_empty());
    }

    fn ordered() -> PlaylistCache {
        let mut cache = cached();
        for id in ["second", "third"] {
            let mut playlist = cache.playlists[0].clone();
            playlist.id = id.into();
            playlist.name = id.into();
            cache.playlists.push(playlist);
        }
        cache
    }

    #[test]
    fn legacy_track_cache_deserializes_for_refresh() {
        let playlist: CachedPlaylist = serde_json::from_value(serde_json::json!({
            "id": "playlist",
            "name": "Playlist",
            "snapshot_id": "snapshot",
            "owned": true,
            "tracks": ["spotify:track:one"],
            "non_library_tracks": [{
                "uri": "spotify:track:one",
                "name": "Song",
                "art": "Artist",
                "alb": "Album",
                "duration": 180000
            }]
        }))
        .unwrap();

        assert_eq!(playlist.track_metadata_version, 0);
        assert_eq!(playlist.spotify_tracks[0].track_no, None);
    }

    #[test]
    fn playlist_reorder_validates_atomically_and_persists() {
        let mut cache = ordered();
        let before = serde_json::to_vec(&cache).unwrap();
        assert!(reorder_playlists(&mut cache, &["playlist".into(), "second".into()]).is_err());
        assert_eq!(serde_json::to_vec(&cache).unwrap(), before);
        assert!(reorder_playlists(
            &mut cache,
            &["playlist".into(), "second".into(), "second".into()]
        )
        .is_err());
        assert_eq!(serde_json::to_vec(&cache).unwrap(), before);

        reorder_playlists(
            &mut cache,
            &["third".into(), "playlist".into(), "second".into()],
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();
        assert_eq!(
            store
                .load()
                .unwrap()
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["third", "playlist", "second"]
        );
    }

    fn local_track(uri: &str, name: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: "Genre".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            name: name.into(),
            duration: std::time::Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    fn local_uri_guard_accepts_spotify_and_names_local_tracks() {
        assert_eq!(
            reject_local_uris(&["spotify:track:one".into()], |_| None),
            Ok(())
        );
        assert_eq!(
            reject_local_uris(&["file:///tmp/Fallback%20name.mp3".into()], |_| {
                Some("Library name".into())
            }),
            Err(
                "1 local file track can't be added to Spotify: Library name. Local files stay local."
                    .into()
            )
        );
    }

    #[test]
    fn local_uri_guard_bounds_reported_names() {
        let root = std::env::temp_dir();
        let uris = (1..=5)
            .map(|index| crate::localfiles::file_uri(&root.join(format!("Track {index}.mp3"))))
            .collect::<Vec<_>>();

        assert_eq!(
            reject_local_uris(&uris, |_| None),
            Err("5 local file tracks can't be added to Spotify: Track 1.mp3, Track 2.mp3, Track 3.mp3 + 2 more. Local files stay local.".into())
        );
    }

    #[test]
    fn forbidden_with_missing_scopes_is_typed_reconnect_regardless_of_body() {
        let tokens = Tokens {
            access: String::new(),
            refresh: String::new(),
            expires_at: 0,
            scopes: "user-library-read".into(),
            playback_credentials: None,
        };
        for body in ["Insufficient client scope", "different response wording"] {
            assert!(matches!(
                classify_error(
                    Error::Http {
                        endpoint: "/playlists/id/tracks".into(),
                        status: 403,
                        body: body.into(),
                    },
                    Some(&tokens),
                ),
                PlaylistFailure::ReconnectRequired
            ));
        }
    }

    #[test]
    fn spotify_failure_containing_reconnect_copy_remains_spotify_failure() {
        let error = Error::Http {
            endpoint: "/playlists/id/tracks".into(),
            status: 500,
            body: RECONNECT_HINT.into(),
        };

        assert!(matches!(
            classify_error(error, None),
            PlaylistFailure::Spotify(Error::Http { status: 500, body, .. })
                if body == RECONNECT_HINT
        ));
    }

    #[tokio::test]
    async fn add_rejects_mixed_local_uris_before_transport_or_playlist_validation() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut library = Library::new();
        library.add(local_track("file:///tmp/local.mp3", "Local song"));

        let error = add(
            &client,
            &mut PlaylistCache::default(),
            &library,
            "missing",
            vec!["spotify:track:one".into(), "file:///tmp/local.mp3".into()],
        )
        .await
        .unwrap_err();

        assert!(
            matches!(error, PlaylistAddError::Local(message) if message.contains("Local song"))
        );
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn playlist_ipc_limits_accept_large_ordered_add_and_reject_one_over_without_effects() {
        let responses = (0..MAX_PLAYLIST_VECTOR_ITEMS / 100)
            .map(|index| {
                Response::json(201, serde_json::json!({"snapshot_id": format!("s{index}")}))
            })
            .chain([Response::json(
                200,
                serde_json::json!({"items": [], "next": null, "total": 0}),
            )]);
        let client = fake_client(responses, &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        cache.playlists[0].track_count = 0;
        cache.playlists[0].tracks = Default::default();
        let uris = (0..MAX_PLAYLIST_VECTOR_ITEMS)
            .map(|index| format!("spotify:track:{index}"))
            .collect::<Vec<_>>();

        add(
            &client,
            &mut cache,
            &Library::new(),
            "playlist",
            uris.clone(),
        )
        .await
        .unwrap();

        let requests = client.transport().requests();
        assert_eq!(requests.len(), MAX_PLAYLIST_VECTOR_ITEMS / 100 + 1);
        let sent = requests[..MAX_PLAYLIST_VECTOR_ITEMS / 100]
            .iter()
            .flat_map(|request| {
                serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()["uris"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|uri| uri.as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(sent, uris);

        let rejected_client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut rejected_cache = cached();
        let before = rejected_cache.clone();
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        store.save(&rejected_cache).unwrap();
        let error = add(
            &rejected_client,
            &mut rejected_cache,
            &Library::new(),
            "playlist",
            vec!["spotify:track:x".into(); MAX_PLAYLIST_VECTOR_ITEMS + 1],
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            PlaylistAddError::Spotify(Error::InvalidRequest(_))
        ));
        assert!(rejected_client.transport().requests().is_empty());
        assert_eq!(rejected_cache, before);
        assert_eq!(store.load().unwrap(), before);
    }

    #[tokio::test]
    async fn oversized_playlist_name_is_rejected_before_provider_or_cache_changes() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        let before = cache.clone();
        let directory = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(directory.path());
        store.save(&cache).unwrap();

        assert!(create(
            &client,
            &mut cache,
            &"n".repeat(MAX_PLAYLIST_NAME_BYTES + 1)
        )
        .await
        .is_err());

        assert!(client.transport().requests().is_empty());
        assert_eq!(cache, before);
        assert_eq!(store.load().unwrap(), before);
    }

    #[tokio::test]
    async fn oversized_reorder_and_remove_vectors_are_rejected_without_effects() {
        let mut reordered = ordered();
        let before_reorder = reordered.clone();
        assert!(reorder_playlists(
            &mut reordered,
            &vec!["playlist".into(); MAX_PLAYLIST_VECTOR_ITEMS + 1]
        )
        .is_err());
        assert_eq!(reordered, before_reorder);

        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut removed = cached();
        let before_remove = removed.clone();
        assert!(remove(
            &client,
            &mut removed,
            "playlist",
            &vec![0; MAX_PLAYLIST_VECTOR_ITEMS + 1]
        )
        .await
        .is_err());
        assert!(client.transport().requests().is_empty());
        assert_eq!(removed, before_remove);
    }

    #[tokio::test]
    async fn create_inserts_empty_owned_playlist_and_persists() {
        let client = fake_client(
            [Response::json(
                201,
                serde_json::json!({
                    "id": "new", "name": "Road Trip", "snapshot_id": "snapshot"
                }),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = PlaylistCache::default();

        create(&client, &mut cache, "Road Trip").await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = FsPlaylistStore::new(dir.path());
        store.save(&cache).unwrap();

        assert_eq!(store.load().unwrap(), cache);
        assert!(cache.playlists[0].tracks.is_empty());
        assert!(cache.playlists[0].owned);
    }

    #[tokio::test]
    async fn legacy_playlist_cache_refreshes_spotify_metadata_for_all_tracks() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Collaborative", "snapshot_id": "same", "collaborative": true,
                            "owner": {"id": "other", "display_name": "Other"},
                            "items": {"total": 2}
                        }],
                        "next": null
                    }),
                ),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [
                            {"is_local": false, "item": {
                                "uri": "spotify:track:1", "name": "Library track",
                                "artists": [],
                                "album": {"id": "one", "uri": "spotify:album:one", "name": "Library Album", "release_date": "1999", "images": []},
                                "duration_ms": 1000, "disc_number": 2, "track_number": 7
                            }},
                            {"is_local": false, "item": {
                                "uri": "spotify:track:2", "name": "Followed track",
                                "artists": [{"id": "artist", "name": "Artist"}],
                                "album": {"id": "album", "uri": "spotify:album:album", "name": "Album", "release_date": "2024-03-01", "images": []},
                                "duration_ms": 2345, "disc_number": 1, "track_number": 3
                            }}
                        ],
                        "next": null, "total": 2
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;
        current.playlists[0].track_metadata_version = 0;

        let synced = sync(&client, &current).await.unwrap();

        let playlist = &synced.playlists[0];
        let snapshot = playlist.clone();
        assert!(Arc::ptr_eq(
            &playlist.spotify_tracks,
            &snapshot.spotify_tracks
        ));
        assert_eq!(playlist.track_count, 2);
        assert!(!playlist.owned);
        assert_eq!(
            playlist.tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:1", "spotify:track:2"]
        );
        assert_eq!(
            &*playlist.spotify_tracks,
            &[
                CachedTrack {
                    uri: "spotify:track:1".into(),
                    name: "Library track".into(),
                    art: String::new(),
                    alb: "Library Album".into(),
                    duration: 1000,
                    disc_no: Some(2),
                    track_no: Some(7),
                    release_date: Some("1999".into()),
                },
                CachedTrack {
                    uri: "spotify:track:2".into(),
                    name: "Followed track".into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 2345,
                    disc_no: Some(1),
                    track_no: Some(3),
                    release_date: Some("2024-03-01".into()),
                }
            ]
        );
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            url::Url::parse(&requests[2].url).unwrap().path(),
            "/v1/playlists/playlist/items"
        );
    }

    #[tokio::test]
    async fn unchanged_followed_playlist_snapshot_skips_track_fetch() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "New name", "snapshot_id": "same",
                            "owner": {"id": "other", "display_name": "Owner Name"},
                            "tracks": {"total": 2}
                        }],
                        "next": null
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;

        let synced = sync(&client, &current).await.unwrap();

        assert_eq!(synced.playlists[0].name, "New name");
        assert_eq!(synced.playlists[0].owner.as_deref(), Some("Owner Name"));
        assert!(!synced.playlists[0].owned);
        assert_eq!(synced.playlists[0].tracks.len(), 2);
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].url.ends_with("/me"));
        assert!(requests[1].url.contains("/me/playlists?"));
    }

    #[tokio::test]
    async fn unchanged_empty_followed_playlist_snapshot_skips_track_fetch() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Empty", "snapshot_id": "same",
                            "owner": {"id": "other"}, "tracks": {"total": 0}
                        }],
                        "next": null
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut current = cached();
        current.playlists[0].owned = false;
        current.playlists[0].track_count = 0;
        current.playlists[0].tracks = Default::default();

        let synced = sync(&client, &current).await.unwrap();

        assert!(synced.playlists[0].tracks.is_empty());
        let requests = client.transport().requests();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].url.ends_with("/me"));
        assert!(requests[1].url.contains("/me/playlists?"));
    }

    #[tokio::test]
    async fn followed_playlist_with_empty_cache_does_not_request_forbidden_items() {
        let summary = || {
            Response::json(
                200,
                serde_json::json!({
                    "items": [{
                        "id": "playlist", "name": "Followed", "snapshot_id": "same",
                        "owner": {"id": "other", "display_name": "Other"},
                        "tracks": {"total": 3}
                    }],
                    "next": null
                }),
            )
        };
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                summary(),
                Response::json(200, serde_json::json!({"id": "user"})),
                summary(),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let current = PlaylistCache::default();

        let skipped = sync(&client, &current).await.unwrap();
        assert_eq!(skipped.playlists[0].track_count, 3);
        let synced_again = sync(&client, &skipped).await.unwrap();
        assert!(synced_again.playlists[0].tracks.is_empty());
        assert_eq!(
            client
                .transport()
                .requests()
                .iter()
                .filter(|request| {
                    url::Url::parse(&request.url)
                        .is_ok_and(|url| url.path() == "/v1/playlists/playlist/items")
                })
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn sync_keeps_cached_order_drops_missing_and_appends_new_in_spotify_order() {
        let mut current = ordered();
        current.playlists.swap(0, 1);
        let summaries = |items: serde_json::Value| {
            Response::json(
                200,
                serde_json::json!({
                    "items": items, "next": null
                }),
            )
        };
        let summary = |id: &str| {
            serde_json::json!({
                "id": id, "name": id, "snapshot_id": "same",
                "owner": {"id": "user"}, "tracks": {"total": 2}
            })
        };
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                summaries(serde_json::json!([
                    summary("playlist"),
                    summary("newa"),
                    summary("second"),
                    summary("newb")
                ])),
                Response::json(
                    200,
                    serde_json::json!({"items": [], "next": null, "total": 0}),
                ),
                Response::json(
                    200,
                    serde_json::json!({"items": [], "next": null, "total": 0}),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );

        let synced = sync(&client, &current).await.unwrap();

        assert_eq!(
            synced
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["second", "playlist", "newa", "newb"]
        );
    }

    #[tokio::test]
    async fn skipped_playlist_summary_retains_unmatched_cached_playlists() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"id": "user"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{
                            "id": "playlist", "name": "Current name", "snapshot_id": "same",
                            "owner": {"id": "user"}, "tracks": {"total": 2}
                        }, null],
                        "next": null,
                        "total": 2
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );

        let synced = sync(&client, &ordered()).await.unwrap();

        assert_eq!(
            synced
                .playlists
                .iter()
                .map(|playlist| playlist.id.as_str())
                .collect::<Vec<_>>(),
            ["playlist", "second", "third"]
        );
        assert_eq!(synced.playlists[0].name, "Current name");
    }

    #[tokio::test]
    async fn unfollow_removes_only_after_success() {
        for owned in [true, false] {
            let mut cache = cached();
            cache.playlists[0].owned = owned;
            let client = fake_client(
                [Response::json(200, serde_json::Value::Null)],
                &retune_spotify::auth::SCOPES,
            );
            unfollow(&client, &mut cache, "playlist").await.unwrap();
            assert!(cache.playlists.is_empty());
            let request = &client.transport().requests()[0];
            assert_eq!(request.method, Method::Delete);
            assert_eq!(
                url::Url::parse(&request.url).unwrap().path(),
                "/v1/me/library"
            );
        }

        for status in [403, 500] {
            let mut cache = cached();
            let before = serde_json::to_vec(&cache).unwrap();
            let responses = std::iter::repeat_n(
                Response::json(status, serde_json::json!({"error": {"message": "no"}})),
                3,
            );
            let client = fake_client(responses, &retune_spotify::auth::SCOPES);
            assert!(unfollow(&client, &mut cache, "playlist").await.is_err());
            assert_eq!(serde_json::to_vec(&cache).unwrap(), before);
        }
    }

    #[tokio::test]
    async fn signed_out_unfollow_does_not_touch_transport_or_cache() {
        let mut cache = cached();
        let client = SpotifyClient::new(
            "client",
            FakeTransport::default(),
            InMemoryTokenStore::new(None),
        );

        assert!(matches!(
            unfollow(&client, &mut cache, "playlist").await,
            Err(Error::MissingToken)
        ));
        assert_eq!(cache, cached());
        assert!(client.transport().requests().is_empty());
    }

    fn stale_refresh_responses() -> [Response; 4] {
        [
            Response::json(
                409,
                serde_json::json!({"error": {"message": "Snapshot mismatch"}}),
            ),
            Response::json(200, serde_json::json!({"id": "user"})),
            Response::json(
                200,
                serde_json::json!({
                    "items": [{
                        "id": "playlist", "name": "Fresh", "snapshot_id": "fresh",
                        "owner": {"id": "user"}, "tracks": {"total": 1}
                    }],
                    "next": null
                }),
            ),
            Response::json(
                200,
                serde_json::json!({
                    "items": [{"is_local": false, "track": {
                        "uri": "spotify:track:fresh", "name": "Fresh",
                        "artists": [], "album": null, "duration_ms": 1000
                    }}],
                    "next": null, "total": 1
                }),
            ),
        ]
    }

    #[tokio::test]
    async fn stale_reorder_refreshes_tracks_and_reports_reload() {
        let client = fake_client(stale_refresh_responses(), &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(cache.playlists[0].owner.as_deref(), Some("user"));
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:fresh"]
        );
    }

    #[tokio::test]
    async fn ambiguous_reorder_refreshes_before_another_mutation_is_offered() {
        let mut responses = stale_refresh_responses();
        responses[0] = Response::json(500, serde_json::json!({}));
        let client = fake_client(responses, &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(client.transport().requests().len(), 4);
    }

    #[tokio::test]
    async fn successful_reorder_updates_cached_order_and_snapshot() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({"snapshot_id": "reordered"}),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();

        reorder(&client, &mut cache, "playlist", 0, 2, 1)
            .await
            .unwrap();

        assert_eq!(cache.playlists[0].snapshot_id, "reordered");
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:2", "spotify:track:1"]
        );
    }

    #[tokio::test]
    async fn remove_refreshes_canonical_tracks_after_success() {
        let client = fake_client(
            [
                Response::json(200, serde_json::json!({"snapshot_id": "removed"})),
                Response::json(
                    200,
                    serde_json::json!({
                        "items": [{"is_local": false, "track": {
                            "uri": "spotify:track:2", "name": "Two",
                            "artists": [], "album": null, "duration_ms": 1000
                        }}],
                        "next": null, "total": 1
                    }),
                ),
            ],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();

        remove(&client, &mut cache, "playlist", &[0]).await.unwrap();

        assert_eq!(cache.playlists[0].snapshot_id, "removed");
        assert_eq!(cache.playlists[0].track_count, 1);
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:2"]
        );
        let request = &client.transport().requests()[0];
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&request.body).unwrap()["items"],
            serde_json::json!([{"uri": "spotify:track:1"}])
        );
    }

    #[tokio::test]
    async fn remove_rejects_unsafe_selections_before_writing() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[2]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        cache.playlists[0].owned = false;
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[0]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        cache.playlists[0].owned = true;
        cache.playlists[0].track_count = 3;
        assert!(matches!(
            remove(&client, &mut cache, "playlist", &[0]).await,
            Err(PlaylistMutationError::Other(_))
        ));
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn remove_rejects_unselected_duplicate_uri() {
        let client = fake_client([], &retune_spotify::auth::SCOPES);
        let mut cache = cached();
        cache.playlists[0].tracks = vec![cache.playlists[0].tracks[0].clone(); 2].into();

        let error = remove(&client, &mut cache, "playlist", &[0])
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Other(_)));
        assert!(client.transport().requests().is_empty());
    }

    #[tokio::test]
    async fn stale_remove_refreshes_tracks_and_reports_reload() {
        let client = fake_client(stale_refresh_responses(), &retune_spotify::auth::SCOPES);
        let mut cache = cached();

        let error = remove(&client, &mut cache, "playlist", &[0])
            .await
            .unwrap_err();

        assert!(matches!(error, PlaylistMutationError::Reloaded));
        assert_eq!(cache.playlists[0].snapshot_id, "fresh");
        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["spotify:track:fresh"]
        );
    }

    #[tokio::test]
    async fn block_reorder_preserves_internal_order() {
        let client = fake_client(
            [Response::json(
                200,
                serde_json::json!({"snapshot_id": "reordered"}),
            )],
            &retune_spotify::auth::SCOPES,
        );
        let mut cache = cached();
        cache.playlists[0].track_count = 4;
        cache.playlists[0].tracks = ["1", "2", "3", "4"].map(String::from).to_vec().into();

        reorder(&client, &mut cache, "playlist", 1, 4, 2)
            .await
            .unwrap();

        assert_eq!(
            cache.playlists[0].tracks.iter().collect::<Vec<_>>(),
            ["1", "4", "2", "3"]
        );
    }
}
