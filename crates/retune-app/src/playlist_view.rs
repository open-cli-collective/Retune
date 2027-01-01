//! Playlist membership, catalog references and fallback metadata for any host.
use crate::{
    library_view::{rating_view, RatingView},
    message::{MessageCode, UserMessage},
    playlists,
};
use retune_core::model::SourceId;
use serde::Serialize;
use std::collections::HashMap;

/// A playlist of someone else that is read through the player.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ShadowView {
    pub account: String,
    pub refreshed_at: u64,
    pub attempted_at: u64,
    /// Why the last refresh failed. The tracks from before are still there.
    pub error: Option<UserMessage>,
}

impl From<&playlists::Shadow> for ShadowView {
    fn from(shadow: &playlists::Shadow) -> Self {
        Self {
            account: shadow.account.clone(),
            refreshed_at: shadow.refreshed_at,
            attempted_at: shadow.attempted_at,
            error: shadow.error.clone(),
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistListView {
    pub id: String,
    pub name: String,
    pub owned: bool,
    pub owner: Option<String>,
    pub contains: bool,
    pub track_count: usize,
    pub items_available: bool,
    pub shadow: Option<ShadowView>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistTrackView<'a> {
    pub id: Option<u64>,
    pub uri: &'a str,
    /// The playlist's own Spotify URI when the library plays a local file for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_uri: Option<&'a str>,
    pub name: &'a str,
    #[serde(rename = "artist")]
    pub art: &'a str,
    #[serde(rename = "album")]
    pub alb: &'a str,
    #[serde(rename = "genre")]
    pub cat: &'a str,
    pub disc_no: Option<u32>,
    pub track_no: Option<u32>,
    pub duration_secs: u64,
    pub enabled: bool,
    pub play_count: u32,
    pub last_played_at: Option<u64>,
    pub added_at: Option<u64>,
    pub release_date: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub bitrate_kbps: Option<u32>,
    pub overridden: bool,
    pub is_local: bool,
    pub rating: Option<RatingView>,
}

#[cfg(test)]
pub fn playlist_list_views(
    cache: &playlists::PlaylistCache,
    uris: &[String],
) -> Vec<PlaylistListView> {
    cache
        .playlists
        .iter()
        .map(|playlist| playlist_list_view(playlist, uris))
        .collect()
}
pub fn playlist_list_view(
    playlist: &playlists::CachedPlaylist,
    uris: &[String],
) -> PlaylistListView {
    PlaylistListView {
        id: playlist.id.clone(),
        name: playlist.name.clone(),
        owned: playlist.owned,
        owner: playlist.owner.clone(),
        shadow: playlist.shadow.as_ref().map(ShadowView::from),
        contains: !uris.is_empty()
            && uris
                .iter()
                .all(|uri| playlist.tracks.iter().any(|item| item == uri)),
        track_count: playlist.track_count,
        items_available: playlist.owned || playlist.track_count == 0 || !playlist.tracks.is_empty(),
    }
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum PlaylistRow<'a> {
    Catalog(u64),
    External(Box<ExternalTrack<'a>>),
    Full(Box<PlaylistTrackView<'a>>),
}

// Playlist-only tracks have no library overlay. Keep this tuple aligned with
// ExternalTrack in spotifyGateway.ts.
#[derive(Clone, Serialize)]
pub struct ExternalTrack<'a>(
    pub &'a str,
    pub &'a str,
    pub &'a str,
    pub &'a str,
    pub u64,
    pub Option<u32>,
    pub Option<u32>,
    pub Option<&'a str>,
);

#[derive(Serialize)]
pub struct PlaylistTracksReply<'a> {
    pub queue: crate::playback_resources::PlaylistQueue,
    pub revision: String,
    pub rows: Option<Vec<PlaylistRow<'a>>>,
    /// The library that `Catalog` rows refer to.
    #[serde(skip)]
    pub library: std::sync::Arc<retune_core::model::Library>,
    #[serde(skip)]
    pub(crate) snapshot: &'a crate::library::BrowseSnapshot,
}

pub fn playlist_track_views<'a>(
    playlists: &'a playlists::PlaylistCache,
    view: &'a crate::library::BrowseSnapshot,
    id: &str,
    source: Option<SourceId>,
    preview: impl FnOnce(&[PlaylistRow<'a>]),
) -> Result<Vec<PlaylistRow<'a>>, UserMessage> {
    let playlist = playlists
        .playlists
        .iter()
        .find(|playlist| playlist.id == id)
        .ok_or(MessageCode::PlaylistNotFound)?;
    // Consume metadata only as far as needed for the visible prefix. Keep
    // the first occurrence even for duplicates and reordered playlists.
    let mut metadata = playlist.spotify_tracks.iter().peekable();
    let mut cached_by_uri = HashMap::with_capacity(playlist.spotify_tracks.len());
    let mut projected = playlist.tracks.iter().map(|uri| {
        // Most orders follow the metadata. A single entry lookup handles
        // both a new row and a duplicate whose first occurrence must win.
        let cached = if let Some(track) = metadata.next_if(|track| track.uri == *uri) {
            Some(*cached_by_uri.entry(track.uri.as_str()).or_insert(track))
        } else {
            cached_by_uri.get(uri.as_str()).copied().or_else(|| {
                for track in metadata.by_ref() {
                    cached_by_uri.entry(track.uri.as_str()).or_insert(track);
                    if track.uri == *uri {
                        return Some(track);
                    }
                }
                None
            })
        };
        if let Some(track) = view.resolved_track(uri) {
            let supplemental = cached.is_some_and(|extra| {
                (track.disc_no.is_none() && extra.disc_no.is_some())
                    || (track.track_no.is_none() && extra.track_no.is_some())
                    || (track.release_date.is_none() && extra.release_date.is_some())
            });
            if source == Some(track.source) && !supplemental && !track.uri.starts_with("file:") {
                return PlaylistRow::Catalog(track.id.0);
            }
            PlaylistRow::Full(Box::new(PlaylistTrackView {
                id: Some(track.id.0),
                uri: &track.uri,
                playlist_uri: track.uri.starts_with("file:").then_some(uri.as_str()),
                name: &track.name,
                art: &track.art,
                alb: &track.alb,
                cat: &track.cat,
                disc_no: track
                    .disc_no
                    .or_else(|| cached.and_then(|track| track.disc_no)),
                track_no: track
                    .track_no
                    .or_else(|| cached.and_then(|track| track.track_no)),
                duration_secs: track.duration.as_secs(),
                enabled: track.enabled,
                play_count: track.play_count,
                last_played_at: track.last_played_at,
                added_at: track.added_at,
                release_date: track
                    .release_date
                    .as_deref()
                    .or_else(|| cached.and_then(|track| track.release_date.as_deref())),
                kind: track.kind.as_deref(),
                bitrate_kbps: track.bitrate_kbps,
                overridden: track
                    .orig_cat
                    .as_ref()
                    .is_some_and(|original| original != &track.cat),
                is_local: track.uri.starts_with("file:"),
                rating: view.library().effective_rating(track).map(rating_view),
            }))
        } else {
            PlaylistRow::External(Box::new(ExternalTrack(
                uri,
                cached.map(|track| track.name.as_str()).unwrap_or_default(),
                cached.map(|track| track.art.as_str()).unwrap_or_default(),
                cached.map(|track| track.alb.as_str()).unwrap_or_default(),
                cached.map_or(0, |track| track.duration / 1000),
                cached.and_then(|track| track.disc_no),
                cached.and_then(|track| track.track_no),
                cached.and_then(|track| track.release_date.as_deref()),
            )))
        }
    });
    let mut rows = Vec::with_capacity(playlist.tracks.len());
    if playlist.tracks.len() >= 4096 {
        rows.extend(projected.by_ref().take(64));
        preview(&rows);
    }
    rows.extend(projected);
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retune_core::model::{Library, NewTrack};
    use std::time::Duration;
    fn merged_library(target: &str) -> Library {
        use retune_core::model::{
            MergePlayCount, Rating, TrackEdit, TrackMergeOptions, TrackMergeTarget,
        };
        let mut library = Library::new();
        let ids = [target, "spotify:track:two"].map(|uri| {
            library.add(NewTrack {
                uri: uri.into(),
                name: uri.into(),
                ..Default::default()
            })
        });
        for i in 0..65 {
            library.record_play(if i < 63 { target } else { "spotify:track:two" }, i + 1);
        }
        library
            .merge_tracks(
                &ids,
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: TrackEdit {
                        cat: Some("Holiday".into()),
                        ..Default::default()
                    },
                    play_count: MergePlayCount::Sum,
                    rating: Rating::new(4),
                    merged_at: 100,
                },
            )
            .unwrap();
        library
    }

    #[test]
    fn merged_playlist_rows_and_sorted_playback_share_the_survivor() {
        use crate::playback_resources::{resolve_playlist, PlaylistQueue, PlaylistResolution};
        let view = crate::library::LibrarySession::new(merged_library("spotify:track:one"))
            .browse_snapshot(None);
        let survivor = &view.library().tracks()[0];
        let alias = "spotify:track:two";
        for other in ["spotify:track:one", "spotify:track:outside"] {
            let cache:playlists::PlaylistCache=serde_json::from_value(serde_json::json!({"playlists":[{"id":"mix","name":"Mix","owned":true,"snapshot_id":"s","tracks":[alias,other,alias]}]})).unwrap();
            let rows = playlist_track_views(&cache, &view, "mix", None, |_| {}).unwrap();
            let PlaylistRow::Full(track) = &rows[0] else {
                panic!("missing merged library metadata")
            };
            assert_eq!(
                (
                    track.play_count,
                    track.cat,
                    track.rating.as_ref().unwrap().stars
                ),
                (65, "Holiday", 4)
            );
            assert_eq!(
                (track.id, track.uri),
                (Some(survivor.id.0), survivor.uri.as_str())
            );
            let compact =
                playlist_track_views(&cache, &view, "mix", Some(SourceId::Music), |_| {}).unwrap();
            assert!(matches!(compact[2],PlaylistRow::Catalog(id) if id==survivor.id.0));
            let snapshot = playlists::PlaylistSession::new(cache).snapshot().unwrap();
            let request = PlaylistQueue {
                id: "mix".into(),
                generation: snapshot.generation(),
                metadata: view.metadata,
                positions: Some(vec![1, 2, 0]),
            };
            match resolve_playlist(&request, &snapshot, &view, Some(1), &Default::default())
                .unwrap()
            {
                PlaylistResolution::Indexed(queue, start) => {
                    assert_eq!(other, survivor.uri);
                    assert_eq!(queue.library_positions().unwrap(), &[0, 0, 0]);
                    assert_eq!(start, 1);
                }
                PlaylistResolution::Mixed(rows) => {
                    assert_eq!(other, "spotify:track:outside");
                    assert_eq!(rows.tracks[1].as_ref().unwrap().id, survivor.id.0);
                    assert_eq!(rows.missing[0].1.id, (1 << 40) + 1);
                }
            }
            assert_eq!(snapshot.cache().playlists[0].tracks[0], alias);
        }
    }

    #[test]
    fn spotify_alias_of_a_local_record_keeps_the_file_indicator() {
        let file = "file:///music/one.flac";
        let view = crate::library::LibrarySession::new(merged_library(file)).browse_snapshot(None);
        let cache:playlists::PlaylistCache=serde_json::from_value(serde_json::json!({"playlists":[{"id":"mix","name":"Mix","owned":true,"snapshot_id":"s","tracks":["spotify:track:two"]}]})).unwrap();
        let rows =
            playlist_track_views(&cache, &view, "mix", Some(SourceId::Music), |_| {}).unwrap();
        assert!(
            matches!(&rows[0],PlaylistRow::Full(track) if track.is_local && track.uri==file && track.playlist_uri==Some("spotify:track:two"))
        );
    }

    #[test]
    fn merged_search_fallback_respects_exact_provider_membership() {
        use crate::{
            spotify_browse::{mark_track_membership, SearchTrack},
            spotify_sync::SpotifyLibraryState,
        };
        let view = crate::library::LibrarySession::new(merged_library("spotify:track:one"))
            .browse_snapshot(None);
        let mut rows = [SearchTrack {
            uri: "spotify:track:two".into(),
            name: String::new(),
            artist: String::new(),
            alb: String::new(),
            duration_secs: 0,
            image_url: None,
            album_uri: None,
            in_library: false,
        }];
        let mut state = SpotifyLibraryState {
            account_id: "alice".into(),
            ..Default::default()
        };
        state.add_saved_track("spotify:track:one".into(), Some(1));
        mark_track_membership(&view, &state, &mut rows);
        assert!(rows[0].in_library);
        state.complete = true;
        mark_track_membership(&view, &state, &mut rows);
        assert!(!rows[0].in_library);
    }

    #[test]
    fn playlist_view_fills_missing_library_fields_from_spotify() {
        let mut library = Library::new();
        let id = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            name: "Song".into(),
            duration: Duration::from_secs(180),
            ..NewTrack::default()
        });
        let mut playlists = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 1,
                tracks: vec!["spotify:track:one".into()].into(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: vec![playlists::CachedTrack {
                    uri: "spotify:track:one".into(),
                    name: "Song".into(),
                    art: "Artist".into(),
                    alb: "Album".into(),
                    duration: 180_000,
                    disc_no: Some(2),
                    track_no: Some(7),
                    release_date: Some("1999".into()),
                }]
                .into(),
            }],
        };

        let view = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let tracks =
            playlist_track_views(&playlists, &view, "playlist", Some(SourceId::Music), |_| {})
                .unwrap();

        let PlaylistRow::Full(track) = &tracks[0] else {
            panic!("missing Spotify fields")
        };
        assert_eq!(track.id, Some(id.0));
        assert_eq!((track.disc_no, track.track_no), (Some(2), Some(7)));
        assert_eq!(track.release_date, Some("1999"));

        let empty = crate::library::LibrarySession::new(Library::new()).browse_snapshot(None);
        let outside = playlist_track_views(&playlists, &empty, "playlist", None, |_| {}).unwrap();
        assert_eq!(
            serde_json::to_value(outside).unwrap(),
            serde_json::json!([[
                "spotify:track:one",
                "Song",
                "Artist",
                "Album",
                180,
                2,
                7,
                "1999"
            ]])
        );

        let mut aligned = playlists.clone();
        let mut second = aligned.playlists[0].spotify_tracks[0].clone();
        second.name = "Later".into();
        let list = &mut aligned.playlists[0];
        list.spotify_tracks = [list.spotify_tracks[0].clone(), second].into();
        list.tracks = playlists::PlaylistOrder::metadata(list.spotify_tracks.clone());
        let duplicates = playlist_track_views(&aligned, &empty, "playlist", None, |_| {}).unwrap();
        assert_eq!(serde_json::to_value(duplicates).unwrap()[1][1], "Song");

        // The first metadata entry wins even if the request starts out of order
        // and duplicate URIs span the preview boundary.
        let mut large = playlists.clone();
        let list = &mut large.playlists[0];
        let mut duplicate = list.spotify_tracks[0].clone();
        duplicate.name = "Later".into();
        list.spotify_tracks = [list.spotify_tracks[0].clone(), duplicate].into();
        let mut uris = vec!["spotify:track:one".to_string(); 10_000];
        uris[0] = "spotify:track:missing".into();
        list.tracks = uris.into();
        let mut prefix = None;
        let all = playlist_track_views(&large, &empty, "playlist", None, |rows| {
            prefix = Some(serde_json::to_value(rows).unwrap());
        })
        .unwrap();
        assert_eq!(all.len(), 10_000);
        let prefix = prefix.unwrap();
        assert_eq!(prefix[0][1], "");
        assert_eq!(prefix[1][1], "Song");
        assert_eq!(
            prefix,
            serde_json::to_value(&all[..prefix.as_array().unwrap().len()]).unwrap()
        );
        assert_eq!(serde_json::to_value(&all[9999]).unwrap()[1], "Song");

        playlists.playlists[0].spotify_tracks = Default::default();
        for source in [None, Some(SourceId::Podcasts), Some(SourceId::Music)] {
            let rows = playlist_track_views(&playlists, &view, "playlist", source, |_| {}).unwrap();
            if source == Some(SourceId::Music) {
                assert_eq!(
                    serde_json::to_value(rows).unwrap(),
                    serde_json::json!([id.0])
                );
            } else {
                assert!(matches!(rows[0], PlaylistRow::Full(_)));
            }
        }
    }

    #[test]
    fn playlist_membership_requires_all_nonempty_uris() {
        let mut cache = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "playlist".into(),
                name: "Playlist".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 2,
                tracks: vec!["one".into(), "two".into()].into(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };

        assert!(playlist_list_views(&cache, &["one".into(), "two".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &["one".into(), "missing".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &["missing".into()])[0].contains);
        assert!(!playlist_list_views(&cache, &[])[0].contains);
        assert!(playlist_list_views(&cache, &[])[0].items_available);
        cache.playlists[0].owned = false;
        cache.playlists[0].tracks = Default::default();
        assert!(!playlist_list_views(&cache, &[])[0].items_available);
    }
}
