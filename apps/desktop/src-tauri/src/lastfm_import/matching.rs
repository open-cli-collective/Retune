use super::{
    normalize_catalog_text, normalize_for_match, source_artists_compatible, AlbumCandidate,
    CollectionAlbumCandidate,
};
pub(crate) use retune_app::lastfm::review::matching::*;
fn album_summary_title_tier(source: &str, candidate: &str) -> Option<u8> {
    let source_compact = normalize_for_match(source);
    let candidate_compact = normalize_for_match(candidate);
    if source_compact.is_empty() || candidate_compact.is_empty() {
        return None;
    }
    if source_compact == candidate_compact {
        return Some(0);
    }
    if normalized_word_sequences(source) == normalized_word_sequences(candidate) {
        return Some(1);
    }
    if titles_share_contained_words(source, candidate) {
        return Some(2);
    }
    let source_tokens = significant_title_tokens(source);
    let candidate_tokens = significant_title_tokens(candidate);
    let shorter = source_tokens.len().min(candidate_tokens.len());
    (shorter > 0 && source_tokens.intersection(&candidate_tokens).count() * 5 >= shorter * 4)
        .then_some(3)
}

fn album_summary_track_rank(source_count: usize, candidate_count: u32) -> (u8, u32) {
    if candidate_count == 0 {
        (1, u32::MAX)
    } else {
        (0, candidate_count.abs_diff(source_count as u32))
    }
}

pub(super) fn supported_album_summaries(
    summaries: Vec<crate::provider::SearchAlbum>,
    source_album: &str,
    source_artist: &str,
    source_track_names: &[String],
) -> Vec<crate::provider::SearchAlbum> {
    let mut supported = summaries
        .into_iter()
        .enumerate()
        .filter_map(|(spotify_order, album)| {
            let title_tier = album_summary_title_tier(source_album, &album.name)?;
            let track_rank = album_summary_track_rank(source_track_names.len(), album.track_count);
            let artist_rank =
                if normalize_catalog_text(source_artist) == normalize_catalog_text(&album.artist) {
                    0
                } else if source_artists_compatible(source_artist, &album.artist) {
                    1
                } else {
                    2
                };
            Some((title_tier, track_rank, artist_rank, spotify_order, album))
        })
        .collect::<Vec<_>>();
    let Some(strongest_title_tier) = supported.iter().map(|item| item.0).min() else {
        return Vec::new();
    };
    supported.retain(|item| item.0 == strongest_title_tier);
    supported.sort_by_key(|(title_tier, track_rank, artist_rank, spotify_order, _)| {
        (*title_tier, *track_rank, *artist_rank, *spotify_order)
    });
    supported
        .into_iter()
        .take(3)
        .map(|(_, _, _, _, album)| album)
        .collect()
}

pub(super) fn collection_album_summary(
    album: crate::provider::SearchAlbum,
) -> CollectionAlbumCandidate {
    CollectionAlbumCandidate {
        matching: AlbumCandidate {
            uri: album.uri,
            name: album.name,
            artist: album.artist,
            in_library: album.in_library,
            track_uris: Vec::new(),
            track_names: Vec::new(),
            track_artists: Vec::new(),
            track_albums: Vec::new(),
            track_durations: Vec::new(),
            relation: None,
        },
        image_url: album.image_url,
        release_date: album.year.clone(),
        album_type: album.album_type,
        total_tracks: album.track_count,
        track_numbers: Vec::new(),
    }
}

pub(super) fn collection_album_candidate(
    album: &retune_spotify::client::Album,
    membership: &CollectionMembership,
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
        image_url: crate::provider::image_url(&album.images),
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
