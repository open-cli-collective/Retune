use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::playlists::{
    reorder_uris, CachedPlaylist, CachedTrack, PlaylistCache, PlaylistOrder, TRACK_METADATA_VERSION,
};
use retune_core::model::Library;
use retune_spotify::{
    client::{Playlist, SpotifyClient, Track, Transport},
    tokens::Tokens,
    Error,
};

const PLAYLIST_PAGE_SIZE: u32 = 50;
const TRACK_PAGE_SIZE: u32 = 50;
pub const MAX_PLAYLIST_NAME_BYTES: usize = 1024;
pub const MAX_PLAYLIST_ID_BYTES: usize = 1024;
pub const MAX_PLAYLIST_URI_BYTES: usize = 4096;
pub const MAX_PLAYLIST_VECTOR_ITEMS: usize = 10_000;

pub const RECONNECT_HINT: &str = "Reconnect to Spotify to enable playlists (File → Account).";
pub const STALE_PLAYLIST: &str = "Playlist changed elsewhere — reloaded.";

pub fn validate_playlist_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_PLAYLIST_ID_BYTES {
        return Err("Playlist ID is invalid or too long.".into());
    }
    Ok(())
}

pub fn validate_playlist_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > MAX_PLAYLIST_NAME_BYTES {
        return Err("Playlist name is required and must not be too long.".into());
    }
    Ok(())
}

pub fn validate_playlist_ids(ids: &[String]) -> Result<(), String> {
    if ids.len() > MAX_PLAYLIST_VECTOR_ITEMS {
        return Err("Too many playlist IDs were supplied.".into());
    }
    ids.iter().try_for_each(|id| validate_playlist_id(id))
}

pub fn validate_playlist_uris(uris: &[String]) -> Result<(), String> {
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

pub fn validate_playlist_indices(indices: &[u32]) -> Result<(), String> {
    if indices.len() > MAX_PLAYLIST_VECTOR_ITEMS {
        return Err("Too many playlist positions were supplied.".into());
    }
    Ok(())
}

fn by_id(cache: &PlaylistCache) -> HashMap<&str, &CachedPlaylist> {
    let mut index = HashMap::with_capacity(cache.playlists.len());
    for p in &cache.playlists {
        index.entry(p.id.as_str()).or_insert(p);
    }
    index
}

pub async fn sync<T: Transport>(
    client: &SpotifyClient<T>,
    current: &PlaylistCache,
) -> retune_spotify::Result<PlaylistCache> {
    sync_inner(client, current, false).await
}
pub(crate) async fn reconcile<T: Transport>(
    client: &SpotifyClient<T>,
    current: &PlaylistCache,
) -> retune_spotify::Result<PlaylistCache> {
    sync_inner(client, current, true).await
}
fn checked_page_end(
    offset: u32,
    count: u32,
    total: u32,
    more: bool,
) -> retune_spotify::Result<u32> {
    let end = offset
        .checked_add(count)
        .ok_or_else(|| Error::InvalidRequest("Playlist offset overflow.".into()))?;
    if (more && (count == 0 || end >= total)) || (!more && end != total) {
        return Err(Error::InvalidRequest(
            "Spotify returned a truncated playlist page. Refresh playlists before editing.".into(),
        ));
    }
    Ok(end)
}

async fn sync_inner<T: Transport>(
    client: &SpotifyClient<T>,
    current: &PlaylistCache,
    strict: bool,
) -> retune_spotify::Result<PlaylistCache> {
    let user_id = client.me().await?.id;
    let index = by_id(current);
    let mut refreshed = HashMap::new();
    let mut spotify_order = vec![];
    let mut offset = 0;
    let mut incomplete = false;
    let mut expected = None;
    loop {
        let page = client
            .playlists(offset, PLAYLIST_PAGE_SIZE, &user_id)
            .await?;
        if strict {
            if page.skipped > 0 || *expected.get_or_insert(page.total) != page.total {
                return Err(Error::InvalidRequest("Spotify returned an incomplete playlist listing. Refresh playlists before editing.".into()));
            }
            checked_page_end(
                offset,
                page.items.len() as u32,
                page.total,
                page.next.is_some(),
            )?;
        }
        incomplete |= page.skipped > 0;
        let count = (page.items.len() + page.skipped) as u32;
        for summary in page.items {
            let cached = index
                .get(summary.id.as_str())
                .copied()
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
                cached.owned = false;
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
    const INVALID: &str = "Playlist reorder must contain every playlist exactly once.";
    if ids.len() != cache.playlists.len() {
        return Err(INVALID.into());
    }
    let mut positions: HashMap<_, _> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    // Validate the complete permutation before touching the candidate.
    let mut destinations = cache
        .playlists
        .iter()
        .map(|p| positions.remove(p.id.as_str()).ok_or(INVALID))
        .collect::<Result<Vec<_>, _>>()?;
    for i in 0..destinations.len() {
        while destinations[i] != i {
            let j = destinations[i];
            cache.playlists.swap(i, j);
            destinations.swap(i, j);
        }
    }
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
    let (track_count, tracks, spotify_tracks) = fetch_tracks(client, id)
        .await
        .map_err(PlaylistAddError::Refresh)?;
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
    Refresh(Error),
    Spotify(Error),
}

pub fn reject_local_uris(
    uris: &[String],
    mut name: impl FnMut(&str) -> Option<String>,
) -> Result<(), String> {
    let local = uris
        .iter()
        .filter(|uri| uri.starts_with("file:"))
        .map(|uri| {
            name(uri).unwrap_or_else(|| {
                retune_audio::path_from_file_uri(uri)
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
    Refresh(Error),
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
                .map_err(PlaylistMutationError::Refresh)?;
            Err(PlaylistMutationError::Reloaded)
        }
        Err(Error::Http {
            status: 400 | 409, ..
        }) => {
            refresh_one(client, cache, id)
                .await
                .map_err(PlaylistMutationError::Refresh)?;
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
    let (track_count, tracks, spotify_tracks) = fetch_tracks(client, id)
        .await
        .map_err(PlaylistMutationError::Refresh)?;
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
pub enum PlaylistFailure {
    ReconnectRequired,
    Spotify(Error),
}

pub fn classify_error(error: Error, tokens: Option<&Tokens>) -> PlaylistFailure {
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
        if *track_count.get_or_insert(page.total as usize) != page.total as usize {
            return Err(Error::InvalidRequest(
                "Playlist size changed during refresh.".into(),
            ));
        }
        let count = (page.items.len() + page.skipped) as u32;
        offset = checked_page_end(offset, count, page.total, page.next.is_some())?;
        for track in page.items {
            spotify_tracks.push(cached_track(&track));
        }
        if page.next.is_none() {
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

#[cfg(test)]
mod measurements {
    use super::*;
    use std::{hint::black_box, time::Instant};
    #[test]
    #[ignore = "release playlist timings"]
    fn audit_playlist_lifecycle() {
        fn measure<T>(name: &str, mut run: impl FnMut() -> T) {
            black_box(run());
            let mut times = (0..15)
                .map(|_| {
                    let start = Instant::now();
                    black_box(run());
                    start.elapsed()
                })
                .collect::<Vec<_>>();
            times.sort();
            eprintln!("{name} median={:?} p95={:?}", times[7], times[14]);
        }
        let cache = PlaylistCache {
            playlists: (0..5000)
                .map(|i| CachedPlaylist {
                    id: format!("playlist{i:05}"),
                    name: format!("Playlist {i}"),
                    snapshot_id: "revision".into(),
                    owned: true,
                    owner: None,
                    track_count: 0,
                    tracks: Default::default(),
                    shadow: None,
                    track_metadata_version: TRACK_METADATA_VERSION,
                    spotify_tracks: Default::default(),
                })
                .collect(),
        };
        let ids = cache
            .playlists
            .iter()
            .rev()
            .map(|p| p.id.clone())
            .collect::<Vec<_>>();
        measure("sidebar", || {
            let mut next = cache.clone();
            reorder_playlists(&mut next, &ids).unwrap();
            next
        });
        measure("summaries", || {
            let index = by_id(&cache);
            ids.iter()
                .map(|id| index[id.as_str()].track_count)
                .sum::<usize>()
        });
        measure("created", || {
            crate::playlist_view::playlist_list_view(cache.playlists.last().unwrap(), &[])
        });
        let session = crate::playlists::PlaylistSession::new(cache);
        measure("sync_base", || session.snapshot().unwrap().into_cache());
        let mut lib = Library::new();
        lib.add_all((0..50000).map(|i| retune_core::model::NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            ..Default::default()
        }));
        let library = crate::library::LibrarySession::new(lib);
        measure("add_snapshot", || library.snapshot().as_ref().clone());
    }
}
