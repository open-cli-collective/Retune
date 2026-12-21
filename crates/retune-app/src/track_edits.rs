//! UI-independent previews, history checks and durable local library decisions.
use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
};

use crate::{
    persistence::{LibraryState, OverlayStore, WritePolicy},
    playback::Playback,
    spotify_sync::{PublishedMembership, SpotifyLibraryState},
};
use retune_core::model::{
    EffectiveRating, Library, MergePlayCount, NewTrack, Rating, TrackEdit, TrackId,
    TrackMergeOptions, TrackMergeTarget, TrackRecord,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
pub const MAX_LIBRARY_METADATA_BYTES: usize = 4 * 1024;
pub const MAX_LIBRARY_BATCH_IDS: usize = 10_000;
pub fn validate_metadata(label: &str, value: &str) -> Result<(), String> {
    if value.len() > MAX_LIBRARY_METADATA_BYTES {
        return Err(format!("{label} is too long."));
    }
    Ok(())
}

pub fn validate_track_ids(ids: &[u64]) -> Result<(), String> {
    if ids.len() > MAX_LIBRARY_BATCH_IDS {
        return Err("Too many track IDs were supplied.".into());
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySources {
    pub saved_track: Option<bool>,
    pub saved_albums: Vec<String>,
    pub whole_album: bool,
    pub membership_known: bool,
    pub retained: bool,
    pub local_file: bool,
}

pub fn library_sources(
    library: &Library,
    membership: &SpotifyLibraryState,
    uri: &str,
) -> LibrarySources {
    let local_file = uri.starts_with("file:");
    LibrarySources {
        saved_track: if !uri.starts_with("spotify:track:") {
            Some(false)
        } else if membership.saved_tracks.contains_key(uri) {
            Some(true)
        } else {
            membership.is_exact().then_some(false)
        },
        saved_albums: membership
            .saved_albums
            .values()
            .filter(|album| album.track_uris.iter().any(|track| track == uri))
            .map(|album| album.name.clone())
            .collect(),
        whole_album: membership.saved_albums.values().any(|album| {
            album.album_type.as_deref() == Some("album")
                && album.track_uris.iter().any(|track| track == uri)
        }),
        membership_known: local_file || membership.is_exact(),
        retained: library.is_retained(uri),
        local_file,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionTrack {
    pub id: Option<u64>,
    pub uri: String,
    pub name: String,
    pub art: String,
    pub alb: String,
    pub cat: String,
    pub rating: Option<u8>,
    pub play_count: u32,
    pub added_at: Option<u64>,
    pub last_played_at: Option<u64>,
    pub duration_secs: u64,
    pub enabled: bool,
    pub sources: LibrarySources,
}

impl DecisionTrack {
    pub fn from_track(
        library: &Library,
        membership: &SpotifyLibraryState,
        track: &TrackRecord,
    ) -> Self {
        Self {
            id: Some(track.id.0),
            uri: track.uri.clone(),
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            cat: track.cat.clone(),
            rating: library.effective_rating(track).map(|rating| match rating {
                EffectiveRating::Explicit(r) | EffectiveRating::Inherited(r) => r.stars(),
            }),
            play_count: track.play_count,
            added_at: track.added_at,
            last_played_at: track.last_played_at,
            duration_secs: track.duration.as_secs(),
            enabled: track.enabled,
            sources: library_sources(library, membership, &track.uri),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackMergePreview {
    pub tracks: Vec<DecisionTrack>,
    pub target: Option<DecisionTrack>,
    pub revision: String,
}

fn selected_tracks<'a>(library: &'a Library, ids: &[u64]) -> Result<Vec<&'a TrackRecord>, String> {
    validate_track_ids(ids)?;
    if ids.len() < 2 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err("Select at least two distinct tracks to merge.".into());
    }
    let selected = ids.iter().copied().map(TrackId).collect::<Vec<_>>();
    let tracks = library
        .active_positions(&selected)
        .ok_or("A selected track is no longer in the library. Reopen the merge dialog.")?
        .into_iter()
        .map(|i| &library.tracks()[i])
        .collect::<Vec<_>>();
    if tracks.iter().any(|track| track.source != tracks[0].source) {
        return Err("Choose tracks of the same media type.".into());
    }
    Ok(tracks)
}

fn revision(library: &Library, tracks: &[&TrackRecord], target: Option<&TrackRecord>) -> String {
    let mut hasher = DefaultHasher::new();
    for track in tracks.iter().copied().chain(target) {
        serde_json::to_vec(track)
            .expect("track serialization")
            .hash(&mut hasher);
        serde_json::to_vec(&library.album_rating(&retune_core::model::AlbumKey::of(track)))
            .expect("rating serialization")
            .hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

pub fn preview(
    library: &Library,
    membership: &SpotifyLibraryState,
    ids: &[u64],
    target_uri: Option<String>,
    external: Option<NewTrack>,
) -> Result<TrackMergePreview, String> {
    let tracks = selected_tracks(library, ids)?;
    let mut temporary = Library::new();
    let external_id = external.map(|track| temporary.add(track));
    let target = if let Some(uri) = target_uri.as_deref() {
        library
            .get_by_uri(uri)
            .or_else(|| external_id.and_then(|id| temporary.get(id)))
    } else {
        tracks.iter().copied().max_by_key(|track| {
            (
                library_sources(library, membership, &track.uri).whole_album,
                track.play_count,
            )
        })
    };
    let revision = revision(library, &tracks, target);
    let target = target.map(|track| {
        let mut view = DecisionTrack::from_track(library, membership, track);
        if library.get_by_uri(&track.uri).is_none() {
            view.id = None;
        }
        view
    });
    Ok(TrackMergePreview {
        tracks: tracks
            .into_iter()
            .map(|track| DecisionTrack::from_track(library, membership, track))
            .collect(),
        target,
        revision,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeEdit {
    pub name: String,
    pub art: String,
    pub alb: String,
    pub cat: String,
    pub rating: Option<u8>,
    pub play_count: MergePlayCount,
}

pub fn apply_merge(
    library: &mut Library,
    ids: &[u64],
    target_uri: &str,
    external: Option<NewTrack>,
    edit: MergeEdit,
    expected_revision: &str,
) -> Result<u64, String> {
    let tracks = selected_tracks(library, ids)?;
    let mut temporary = Library::new();
    let external_id = external.clone().map(|track| temporary.add(track));
    let local = tracks
        .iter()
        .copied()
        .find(|track| track.uri == library.canonical_uri(target_uri))
        .or_else(|| library.get_by_uri(target_uri));
    let target = local
        .or_else(|| external_id.and_then(|id| temporary.get(id)))
        .ok_or("The chosen recording is no longer available.")?;
    if revision(library, &tracks, Some(target)) != expected_revision {
        return Err("These tracks changed while the dialog was open. Reload the merge preview and review the updated history.".into());
    }
    let target = if let Some(track) = local {
        TrackMergeTarget::Existing(track.id)
    } else {
        TrackMergeTarget::New(Box::new(
            external.ok_or("The chosen recording is no longer available.")?,
        ))
    };
    let rating = edit
        .rating
        .map(|stars| Rating::new(stars).ok_or("Rating must be 1 through 5."))
        .transpose()?;
    for (label, value) in [
        ("Title", &edit.name),
        ("Artist", &edit.art),
        ("Album", &edit.alb),
        ("Genre", &edit.cat),
    ] {
        validate_metadata(label, value)?;
    }
    let ids = ids.iter().map(|id| TrackId(*id)).collect::<Vec<_>>();
    library
        .merge_tracks(
            &ids,
            target,
            TrackMergeOptions {
                edit: TrackEdit {
                    name: Some(edit.name),
                    art: Some(edit.art),
                    alb: Some(edit.alb),
                    cat: Some(edit.cat),
                },
                rating,
                play_count: edit.play_count,
                merged_at: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            },
        )
        .map(|id| id.0)
}

pub struct TrackEdits<'a, S, P, M> {
    pub library: &'a LibraryState<S, P>,
    pub membership: M,
    pub playback: &'a Playback,
}

fn validate_uri(uri: &str) -> Result<(), String> {
    if uri.len() > 2048 {
        return Err("Recording URI is too long.".into());
    }
    Ok(())
}

impl<S: OverlayStore, P: WritePolicy, M: Fn() -> std::sync::Arc<PublishedMembership> + Sync>
    TrackEdits<'_, S, P, M>
{
    async fn external_target<F: Future<Output = Result<NewTrack, String>>>(
        &self,
        ids: &[u64],
        uri: Option<&str>,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<Option<NewTrack>, String> {
        validate_track_ids(ids)?;
        let Some(uri) = uri else { return Ok(None) };
        validate_uri(uri)?;
        {
            let view = self.library.browse_snapshot(None);
            let library = view.library();
            if view.track_at_uri(library.canonical_uri(uri)).is_some() {
                return Ok(None);
            }
            if library.archived_tracks().any(|track| track.uri == uri) {
                return Err(
                    "Restore this recording to Retune before choosing it for a merge.".into(),
                );
            }
        }
        let id = retune_spotify::spotify_id(uri, "track")
            .map_err(|_| "Choose an existing library entry or a Spotify track.")?;
        lookup(id.to_owned()).await.map(Some)
    }

    pub async fn preview<F: Future<Output = Result<NewTrack, String>>>(
        &self,
        ids: Vec<u64>,
        target_uri: Option<String>,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<TrackMergePreview, String> {
        let external = self
            .external_target(&ids, target_uri.as_deref(), lookup)
            .await?;
        let membership = (self.membership)();
        let library = self.library.read_snapshot();
        tokio::task::spawn_blocking(move || {
            preview(&library, &membership.state, &ids, target_uri, external)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn merge<F: Future<Output = Result<NewTrack, String>>>(
        &self,
        ids: Vec<u64>,
        uri: String,
        edit: MergeEdit,
        expected: String,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<u64, String> {
        let external = self.external_target(&ids, Some(&uri), lookup).await?;
        let (id, excluded) = self
            .library
            .mutate_async(move |library| {
                let id = apply_merge(library, &ids, &uri, external, edit, &expected)?;
                let mut excluded = ids;
                excluded.retain(|&original| original != id);
                Ok((id, excluded))
            })
            .await?;
        self.playback.exclude_tracks(&excluded).await;
        Ok(id)
    }

    pub async fn undo(&self, id: u64) -> Result<(), String> {
        let restored = self
            .library
            .mutate_async(move |library| library.undo_track_merge(TrackId(id)))
            .await?;
        if !restored.contains(&TrackId(id)) {
            self.playback.exclude_track(id).await;
        }
        Ok(())
    }

    pub async fn remove(&self, ids: Vec<u64>) -> Result<(), String> {
        validate_track_ids(&ids)?;
        let removed = self
            .library
            .mutate_async(move |library| {
                library.remove_tracks(&ids.iter().copied().map(TrackId).collect::<Vec<_>>())?;
                Ok(ids)
            })
            .await?;
        self.playback.exclude_tracks(&removed).await;
        Ok(())
    }

    pub async fn removed(&self) -> Result<Vec<DecisionTrack>, String> {
        let membership = (self.membership)();
        let library = self.library.read_snapshot();
        tokio::task::spawn_blocking(move || removed_tracks(&library, &membership.state))
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn restore(&self, uri: String) -> Result<u64, String> {
        validate_uri(&uri)?;
        self.library
            .mutate_async(move |library| {
                library
                    .restore_track(&uri)
                    .or_else(|| library.get_by_uri(&uri).map(|track| track.id))
                    .map(|id| id.0)
                    .ok_or_else(|| "This track is no longer in Removed tracks.".to_string())
            })
            .await
    }
}

fn removed_tracks(library: &Library, membership: &SpotifyLibraryState) -> Vec<DecisionTrack> {
    library
        .removed_tracks()
        .iter()
        .map(|track| DecisionTrack::from_track(library, membership, track))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotify_sync::SavedAlbumRecord;
    #[derive(Default)]
    struct Policy;
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), String> {
            Ok(())
        }
        fn mark_recovery_required(&self) {
            panic!("unexpected recovery")
        }
    }
    #[derive(Default)]
    struct Store(std::sync::Mutex<Option<Library>>);
    impl OverlayStore for Store {
        type Error = String;
        fn load(&self) -> Result<Option<Library>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, library: &Library) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(library.clone());
            Ok(())
        }
    }
    async fn offline(_: String) -> Result<NewTrack, String> {
        panic!("local decision made a remote request")
    }

    #[tokio::test]
    async fn local_edits_round_trip_without_a_window_or_provider() {
        let mut library = Library::new();
        let ids = ["a", "b", "c"].map(|uri| {
            library
                .add(NewTrack {
                    uri: uri.into(),
                    ..Default::default()
                })
                .0
        });
        library.record_play("b", 10);
        let state = LibraryState::<_, Policy>::new(library, Store::default());
        let playback = Playback::default();
        let service = TrackEdits {
            library: &state,
            playback: &playback,
            membership: || PublishedMembership::new(Default::default()),
        };
        let selected = ids[..2].to_vec();
        let preview = service
            .preview(selected.clone(), None, offline)
            .await
            .unwrap();
        assert_eq!(preview.target.unwrap().id, Some(ids[1]));
        let id = service
            .merge(
                selected.clone(),
                "b".into(),
                edit(),
                preview.revision,
                offline,
            )
            .await
            .unwrap();
        assert!(service
            .preview(selected.clone(), None, offline)
            .await
            .is_err());
        assert!(service.remove(vec![ids[0]]).await.is_err());
        service.undo(id).await.unwrap();
        service.remove(selected).await.unwrap();
        assert_eq!(service.removed().await.unwrap().len(), 2);
        assert!(service
            .preview(ids.to_vec(), Some("b".into()), offline)
            .await
            .err()
            .unwrap()
            .contains("Restore"));
        assert_eq!(service.restore("b".into()).await.unwrap(), id);
        assert_eq!(service.restore("b".into()).await.unwrap(), id);
        assert_eq!(
            state.read_snapshot().get(TrackId(id)).unwrap().play_count,
            1
        );
    }

    #[test]
    #[ignore = "release library edit timings"]
    fn audit_track_edit_library() {
        fn measure<T, R>(name: &str, setup: impl Fn() -> T, run: impl Fn(&mut T) -> R) {
            let mut samples = Vec::new();
            for _ in 0..11 {
                let mut input = setup();
                let start = std::time::Instant::now();
                let out = run(&mut input);
                samples.push(start.elapsed());
                std::hint::black_box(out);
            }
            samples.sort();
            eprintln!("EDIT {name} {:?}", samples[5]);
        }
        let mut library = Library::new();
        let uri = |i: usize| format!("spotify:track:{i}");
        library.add_all((0..50000).map(|i| NewTrack {
            uri: uri(i),
            name: format!("Song {i}"),
            art: "Artist".into(),
            alb: format!("Album {}", i / 10),
            cat: "Rock".into(),
            ..Default::default()
        }));
        let mut state = SpotifyLibraryState {
            complete: true,
            account_id: "test".into(),
            ..Default::default()
        };
        for i in 0..5000 {
            state.add_saved_album(SavedAlbumRecord {
                uri: format!("spotify:album:{i}"),
                name: format!("Album {i}"),
                artists: vec!["Artist".into()],
                album_type: Some("album".into()),
                release_date: None,
                added_at: None,
                track_uris: (i * 10..i * 10 + 10).map(uri).collect(),
            });
        }
        let published = crate::spotify_sync::PublishedMembership::new(state);
        for pos in [0, 25000, 49998] {
            let ids = [library.tracks()[pos].id.0, library.tracks()[pos + 1].id.0];
            let target = uri(pos);
            let token = revision(
                &library,
                &selected_tracks(&library, &ids).unwrap(),
                library.get_by_uri(&target),
            );
            if pos == 25000 {
                measure(
                    "select",
                    || (),
                    |_| selected_tracks(&library, &ids).unwrap(),
                );
                measure(
                    "preview",
                    || (),
                    |_| preview(&library, &published.clone().state, &ids, None, None).unwrap(),
                );
            }
            let merge =
                |l: &mut Library| apply_merge(l, &ids, &target, None, edit(), &token).unwrap();
            measure(&format!("merge-{pos}"), || library.clone(), merge);
            measure(
                &format!("remove-{pos}"),
                || library.clone(),
                |l| l.remove_tracks(&ids.map(TrackId)).unwrap(),
            );
            if pos == 25000 {
                let mut merged = library.clone();
                let id = merge(&mut merged);
                measure(
                    "undo",
                    || merged.clone(),
                    |l| l.undo_track_merge(TrackId(id)).unwrap(),
                );
                let mut removed = library.clone();
                removed
                    .remove_tracks(&(0..100).map(|i| library.tracks()[i].id).collect::<Vec<_>>())
                    .unwrap();
                measure(
                    "removed",
                    || (),
                    |_| removed_tracks(&removed, &published.clone().state),
                );
                measure(
                    "restore",
                    || removed.clone(),
                    |l| l.restore_track("spotify:track:99").unwrap(),
                );
            }
        }
    }

    fn edit() -> MergeEdit {
        MergeEdit {
            name: "Chosen title".into(),
            art: "Artist".into(),
            alb: "Album".into(),
            cat: "Rock".into(),
            rating: Some(4),
            play_count: MergePlayCount::Highest,
        }
    }
}
