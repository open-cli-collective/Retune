use super::{AlbumCandidate, CollectionAlbumCandidate};
pub(crate) use crate::lastfm::review::matching::*;
pub(super) fn collection_album_candidate(
    album: &retune_spotify::client::Album,
    membership: &dyn CollectionLookup,
) -> CollectionAlbumCandidate {
    let artist = album
        .artists
        .first()
        .map(|artist| artist.name.clone())
        .unwrap_or_default();
    let tracks = album
        .tracks
        .as_ref()
        .map(|page| page.items.as_slice())
        .unwrap_or_default();
    let matching = AlbumCandidate {
        uri: album.uri.clone(),
        name: album.name.clone(),
        artist: artist.clone(),
        in_library: membership.contains_album(&album.uri),
        track_uris: tracks.iter().map(|track| track.uri.clone()).collect(),
        track_names: tracks.iter().map(|track| track.name.clone()).collect(),
        track_artists: tracks
            .iter()
            .map(|track| {
                track
                    .artists
                    .first()
                    .map(|artist| artist.name.clone())
                    .unwrap_or_else(|| artist.clone())
            })
            .collect(),
        track_albums: vec![album.name.clone(); tracks.len()],
        track_durations: tracks
            .iter()
            .map(|track| track.duration_ms.unwrap_or_default() / 1_000)
            .collect(),
        relation: None,
    };
    CollectionAlbumCandidate {
        matching,
        image_url: crate::spotify_provider::image_url(&album.images),
        release_date: album.release_date.clone(),
        album_type: album.album_type.clone(),
        total_tracks: album.total_tracks.max(tracks.len() as u32),
        track_numbers: tracks.iter().map(|track| track.track_number).collect(),
    }
}

pub(super) fn album_tracks_complete(album: &retune_spotify::client::Album) -> bool {
    let Some(tracks) = album.tracks.as_ref() else {
        return false;
    };
    tracks.skipped == 0
        && tracks.items.len().saturating_add(tracks.skipped)
            >= album.total_tracks.max(tracks.total) as usize
}
