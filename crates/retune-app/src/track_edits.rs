//! UI-independent previews, history checks and durable local library decisions.
use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
};

use crate::{
    message::{MessageCode, UserMessage},
    persistence::{LibraryState, OverlayStore, WritePolicy},
    playback::Playback,
    spotify_sync::PublishedMembership,
};
use retune_core::model::{
    EffectiveRating, Library, MergePlayCount, MergeRecord, NewTrack, Rating, TrackEdit, TrackId,
    TrackMergeOptions, TrackMergeTarget, TrackRecord, UnknownTrack,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
pub const MAX_LIBRARY_METADATA_BYTES: usize = 4 * 1024;
pub fn validate_metadata(label: &str, value: &str) -> Result<(), UserMessage> {
    if value.len() > MAX_LIBRARY_METADATA_BYTES {
        return Err(MessageCode::TextTooLong.saying(format!("{label} is too long.")));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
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
    membership: &PublishedMembership,
    uri: &str,
) -> LibrarySources {
    let mut sources = base_sources(library, membership, uri);
    for album in membership.albums_for_track(uri) {
        sources.add_album(album);
    }
    sources
}

impl LibrarySources {
    fn add_album(&mut self, album: &crate::spotify_sync::SavedAlbumRecord) {
        self.saved_albums.push(album.name.clone());
        self.whole_album |= album.album_type.as_deref() == Some("album");
    }
}

fn base_sources(library: &Library, membership: &PublishedMembership, uri: &str) -> LibrarySources {
    let membership = membership.state();
    let local_file = uri.starts_with("file:");
    LibrarySources {
        saved_track: if !uri.starts_with("spotify:track:") {
            Some(false)
        } else if membership.saved_tracks.contains_key(uri) {
            Some(true)
        } else {
            membership.is_exact().then_some(false)
        },
        saved_albums: Vec::new(),
        whole_album: false,
        membership_known: local_file || membership.is_exact(),
        retained: library.is_retained(uri),
        local_file,
    }
}

#[derive(Clone, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DecisionTrack {
    pub id: Option<u64>,
    pub uri: String,
    pub name: String,
    #[serde(rename = "artist")]
    pub art: String,
    #[serde(rename = "album")]
    pub alb: String,
    #[serde(rename = "genre")]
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
    pub(crate) fn from_track(
        library: &Library,
        membership: &PublishedMembership,
        track: &TrackRecord,
    ) -> Self {
        Self::with_sources(
            library,
            track,
            library_sources(library, membership, &track.uri),
        )
    }
    fn with_sources(library: &Library, track: &TrackRecord, sources: LibrarySources) -> Self {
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
            sources,
        }
    }
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrackMergePreview {
    pub tracks: Vec<DecisionTrack>,
    pub target: Option<DecisionTrack>,
    pub revision: String,
}

fn selected_tracks<'a>(
    library: &'a Library,
    ids: &[u64],
) -> Result<Vec<&'a TrackRecord>, UserMessage> {
    if ids.len() < 2 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(MessageCode::TooFewTracksToMerge.into());
    }
    let selected = ids.iter().copied().map(TrackId).collect::<Vec<_>>();
    let tracks = library
        .active_positions(&selected)
        .ok_or_else(|| {
            MessageCode::TrackNotInLibrary
                .saying("A selected track is no longer in the library. Reopen the merge dialog.")
        })?
        .into_iter()
        .map(|i| &library.tracks()[i])
        .collect::<Vec<_>>();
    if tracks.iter().any(|track| track.source != tracks[0].source) {
        return Err(MessageCode::MixedMediaToMerge.into());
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

// Active and removed rows each have distinct URIs. Keep iteration in saved
// album order and credit each album only once, even with repeated tracks.
fn decision_tracks<'a>(
    library: &Library,
    membership: &PublishedMembership,
    tracks: impl Iterator<Item = &'a TrackRecord>,
) -> Vec<DecisionTrack> {
    tracks
        .map(|t| DecisionTrack::from_track(library, membership, t))
        .collect()
}

pub fn preview(
    library: &Library,
    membership: &PublishedMembership,
    ids: &[u64],
    target_uri: Option<String>,
    external: Option<NewTrack>,
) -> Result<TrackMergePreview, UserMessage> {
    let tracks = selected_tracks(library, ids)?;
    let views = decision_tracks(library, membership, tracks.iter().copied());
    let selected = match target_uri.as_deref() {
        Some(uri) => views
            .iter()
            .position(|t| t.uri == library.canonical_uri(uri)),
        None => views
            .iter()
            .enumerate()
            .max_by_key(|(_, t)| (t.sources.whole_album, t.play_count))
            .map(|(i, _)| i),
    };
    let mut temporary = Library::new();
    let (target, view) = if let Some(i) = selected {
        (tracks[i], views[i].clone())
    } else if let Some(local) = target_uri
        .as_deref()
        .and_then(|uri| library.get_by_uri(uri))
    {
        (local, DecisionTrack::from_track(library, membership, local))
    } else if let Some(external) = external {
        let id = temporary.add(external);
        let target = temporary.get(id).expect("new recording");
        let mut view = DecisionTrack::from_track(library, membership, target);
        view.id = None;
        (target, view)
    } else {
        return Err(MessageCode::MergeTargetGone.into());
    };
    Ok(TrackMergePreview {
        tracks: views,
        target: Some(view),
        revision: revision(library, &tracks, Some(target)),
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MergeEdit {
    pub name: String,
    #[serde(rename = "artist")]
    pub art: String,
    #[serde(rename = "album")]
    pub alb: String,
    #[serde(rename = "genre")]
    pub cat: String,
    pub rating: Option<u8>,
    pub play_count: MergePlayCount,
}

#[cfg(test)]
pub fn apply_merge(
    library: &mut Library,
    ids: &[u64],
    target_uri: &str,
    external: Option<NewTrack>,
    edit: MergeEdit,
    expected_revision: &str,
) -> Result<u64, UserMessage> {
    merge_recorded(library, ids, target_uri, external, edit, expected_revision)
        .map(|r| r.target().0)
}

fn merge_recorded(
    library: &mut Library,
    ids: &[u64],
    target_uri: &str,
    external: Option<NewTrack>,
    edit: MergeEdit,
    expected_revision: &str,
) -> Result<MergeRecord, UserMessage> {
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
        .ok_or(MessageCode::MergeTargetGone)?;
    if revision(library, &tracks, Some(target)) != expected_revision {
        return Err(MessageCode::MergePreviewOutdated.into());
    }
    let target = if let Some(track) = local {
        TrackMergeTarget::Existing(track.id)
    } else {
        TrackMergeTarget::New(Box::new(external.ok_or(MessageCode::MergeTargetGone)?))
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
    Ok(library.merge_recorded(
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
    )?)
}

#[derive(Clone, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GetInfoEdit {
    pub name: Option<String>,
    #[serde(rename = "artist")]
    pub art: Option<String>,
    #[serde(rename = "album")]
    pub alb: Option<String>,
    #[serde(rename = "genre")]
    pub cat: Option<String>,
    /// Present = set (`stars: n`) or clear (`stars: null`) the explicit
    /// track rating in the same transaction; absent = leave it untouched.
    pub rating_change: Option<RatingChange>,
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
pub struct RatingChange {
    pub stars: Option<u8>,
}

fn validate_track_edit(edit: &GetInfoEdit) -> Result<(), UserMessage> {
    for (label, value) in [
        ("Track name", edit.name.as_deref()),
        ("Artist", edit.art.as_deref()),
        ("Album", edit.alb.as_deref()),
        ("Genre", edit.cat.as_deref()),
    ] {
        if let Some(value) = value {
            validate_metadata(label, value)?;
        }
    }
    Ok(())
}

fn rating_change(edit: &GetInfoEdit) -> Result<Option<Option<Rating>>, UserMessage> {
    edit.rating_change
        .as_ref()
        .map(|change| {
            change
                .stars
                .map(|stars| {
                    Rating::new(stars).ok_or_else(|| format!("invalid star rating {stars}").into())
                })
                .transpose()
        })
        .transpose()
}

fn apply_track_info(
    library: &mut Library,
    id: u64,
    edit: &GetInfoEdit,
    rating_change: Option<Option<Rating>>,
) -> Result<(), UserMessage> {
    validate_track_edit(edit)?;
    library
        .edit(
            TrackId(id),
            TrackEdit {
                name: edit.name.clone(),
                art: edit.art.clone(),
                alb: edit.alb.clone(),
                cat: edit.cat.clone(),
            },
        )
        .map_err(track_not_in_library)?;
    if let Some(rating) = rating_change {
        library
            .set_track_rating(TrackId(id), rating)
            .map_err(track_not_in_library)?;
    }
    Ok(())
}

pub fn apply_track_infos(
    library: &mut Library,
    ids: &[u64],
    edit: &GetInfoEdit,
) -> Result<(), UserMessage> {
    validate_track_edit(edit)?;
    if ids.is_empty() {
        return Err("at least one track id is required".into());
    }
    let rating_change = rating_change(edit)?;
    let ids = ids.iter().copied().map(TrackId).collect::<Vec<_>>();
    library
        .edit_all(
            &ids,
            &TrackEdit {
                name: edit.name.clone(),
                art: edit.art.clone(),
                alb: edit.alb.clone(),
                cat: edit.cat.clone(),
            },
            rating_change,
        )
        .map_err(track_not_in_library)
}

fn track_not_in_library(error: UnknownTrack) -> UserMessage {
    MessageCode::TrackNotInLibrary.saying(error.to_string())
}

#[derive(Clone, Serialize, Deserialize)]
pub enum GetInfoTargets {
    One(u64),
    Batch(Vec<u64>),
    Consecutive { first: u64, count: u16 },
}

impl GetInfoTargets {
    // Only compact a validated selection. Never infer a range from endpoints alone.
    pub(crate) fn compact(self) -> Self {
        let Self::Batch(ids) = &self else {
            return self;
        };
        // Longer runs than the stored count can hold keep their full ID list.
        match u16::try_from(ids.len()) {
            Ok(count)
                if count >= 8
                    && ids
                        .windows(2)
                        .all(|pair| pair[0].checked_add(1) == Some(pair[1])) =>
            {
                Self::Consecutive {
                    first: ids[0],
                    count,
                }
            }
            _ => self,
        }
    }

    pub(crate) fn count(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Batch(ids) => ids.len(),
            Self::Consecutive { count, .. } => usize::from(*count),
        }
    }

    pub(crate) fn apply(
        &self,
        library: &mut Library,
        edit: &GetInfoEdit,
    ) -> Result<(), UserMessage> {
        match self {
            Self::One(id) => apply_track_info(library, *id, edit, rating_change(edit)?),
            Self::Batch(ids) => apply_track_infos(library, ids, edit),
            Self::Consecutive { first, count } => {
                if *count == 0 {
                    return Err("Invalid Get Info range length".into());
                }
                let last = first
                    .checked_add(u64::from(*count) - 1)
                    .ok_or("Invalid Get Info range")?;
                apply_track_infos(library, &(*first..=last).collect::<Vec<_>>(), edit)
            }
        }
    }
}

/// Replay only the local decision. Never repeat playback or provider effects.
#[derive(Clone, Serialize, Deserialize)]
pub enum StructuralEdit {
    Metadata(GetInfoTargets, Box<GetInfoEdit>),
    Merge(Box<MergeRecord>),
    Remove(Vec<TrackId>),
    Restore(String, TrackId),
    Undo(TrackId),
}

impl StructuralEdit {
    pub fn replay(self, library: &mut Library) -> Result<(), UserMessage> {
        match self {
            Self::Metadata(ids, edit) => ids.apply(library, &edit),
            Self::Merge(record) => Ok(record.replay(library)?),
            Self::Remove(ids) => Ok(library.remove_tracks(&ids)?),
            Self::Restore(uri, id) => {
                if library.restore_track(&uri) != Some(id) {
                    return Err("Invalid restored track identity".into());
                }
                Ok(())
            }
            Self::Undo(id) => Ok(library.undo_track_merge(id).map(|_| ())?),
        }
    }
}

pub struct TrackEdits<'a, S, P, M> {
    pub library: &'a LibraryState<S, P>,
    pub membership: M,
    pub playback: &'a Playback,
}

fn validate_uri(uri: &str) -> Result<(), UserMessage> {
    if uri.len() > 2048 {
        return Err("Recording URI is too long.".into());
    }
    Ok(())
}

impl<S: OverlayStore, P: WritePolicy, M: Fn() -> std::sync::Arc<PublishedMembership> + Sync>
    TrackEdits<'_, S, P, M>
{
    async fn external_target<F: Future<Output = Result<NewTrack, UserMessage>>>(
        &self,
        uri: Option<&str>,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<Option<NewTrack>, UserMessage> {
        let Some(uri) = uri else { return Ok(None) };
        validate_uri(uri)?;
        let view = self.library.browse_snapshot(None);
        let requested = uri.to_owned();
        let local = tokio::task::spawn_blocking(move || {
            let uri = requested.as_str();
            let library = view.library();
            if view.track_at_uri(library.canonical_uri(uri)).is_some() {
                return Ok::<_, UserMessage>(true);
            }
            if library.archived_tracks().any(|track| track.uri == uri) {
                return Err(MessageCode::TrackRemoved
                    .saying("Restore this recording to Retune before choosing it for a merge."));
            }
            Ok(false)
        })
        .await
        .map_err(|e| e.to_string())??;
        if local {
            return Ok(None);
        }
        let id = retune_spotify::spotify_id(uri, "track")
            .map_err(|_| MessageCode::MergeTargetInvalid)?;
        lookup(id.to_owned()).await.map(Some)
    }

    pub async fn preview<F: Future<Output = Result<NewTrack, UserMessage>>>(
        &self,
        ids: Vec<u64>,
        target_uri: Option<String>,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<TrackMergePreview, UserMessage> {
        let external = self.external_target(target_uri.as_deref(), lookup).await?;
        let membership = (self.membership)();
        let library = self.library.read_snapshot();
        tokio::task::spawn_blocking(move || {
            preview(&library, &membership, &ids, target_uri, external)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn merge<F: Future<Output = Result<NewTrack, UserMessage>>>(
        &self,
        ids: Vec<u64>,
        uri: String,
        edit: MergeEdit,
        expected: String,
        lookup: impl FnOnce(String) -> F,
    ) -> Result<u64, UserMessage> {
        let external = self.external_target(Some(&uri), lookup).await?;
        let publication = self
            .library
            .structural_async(move |library| {
                let record = merge_recorded(library, &ids, &uri, external, edit, &expected)?;
                let id = record.target().0;
                let mut excluded = ids;
                excluded.retain(|&original| original != id);
                Ok((
                    (id, excluded),
                    Some(StructuralEdit::Merge(Box::new(record))),
                ))
            })
            .await?;
        let (id, excluded) = publication.value;
        self.playback.exclude_tracks(&excluded).await;
        publication.status.map(|()| id)
    }

    pub async fn undo(&self, id: u64) -> Result<(), UserMessage> {
        let publication = self
            .library
            .structural_async(move |library| {
                Ok((
                    library.undo_track_merge(TrackId(id))?,
                    Some(StructuralEdit::Undo(TrackId(id))),
                ))
            })
            .await?;
        if !publication.value.contains(&TrackId(id)) {
            self.playback.exclude_track(id).await;
        }
        publication.status
    }

    pub async fn remove(&self, ids: Vec<u64>) -> Result<(), UserMessage> {
        let publication = self
            .library
            .structural_async(move |library| {
                let selected = ids.iter().copied().map(TrackId).collect::<Vec<_>>();
                library.remove_tracks(&selected)?;
                Ok((ids, Some(StructuralEdit::Remove(selected))))
            })
            .await?;
        self.playback.exclude_tracks(&publication.value).await;
        publication.status
    }

    pub async fn removed(&self) -> Result<Vec<DecisionTrack>, UserMessage> {
        let membership = (self.membership)();
        let library = self.library.read_snapshot();
        tokio::task::spawn_blocking(move || removed_tracks(&library, &membership))
            .await
            .map_err(|e| e.to_string().into())
    }

    pub async fn restore(&self, uri: String) -> Result<u64, UserMessage> {
        validate_uri(&uri)?;
        self.library
            .structural_async(move |library| {
                if let Some(id) = library.restore_track(&uri) {
                    return Ok((id.0, Some(StructuralEdit::Restore(uri, id))));
                }
                library
                    .get_by_uri(&uri)
                    .map(|track| (track.id.0, None))
                    .ok_or_else(|| MessageCode::TrackNotRemoved.into())
            })
            .await?
            .finish()
    }
}

fn removed_tracks(library: &Library, membership: &PublishedMembership) -> Vec<DecisionTrack> {
    decision_tracks(library, membership, library.removed_tracks().iter())
}
/// Tell the host after a committed edit, including one whose save reported an
/// error after replacing the published library.
pub async fn notify_edit<
    S: OverlayStore,
    P: WritePolicy,
    T,
    E: From<String> + From<UserMessage>,
>(
    library: &LibraryState<S, P>,
    edit: impl std::future::Future<Output = Result<T, E>>,
    notify: impl FnOnce() -> Result<(), String>,
) -> Result<T, E> {
    let before = library.read_snapshot();
    let result = edit.await;
    if result.is_ok() || !std::sync::Arc::ptr_eq(&before, &library.read_snapshot()) {
        let emitted = notify();
        // Preserve the persistence error even if delivery also failed.
        return result.and_then(|value| Ok(emitted.map(|()| value)?));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spotify_sync::{SavedAlbumRecord, SpotifyLibraryState};
    #[test]
    fn album_sources_agree_for_single_and_batched_views() {
        let mut library = Library::new();
        library.add_all((0..10).map(|i| NewTrack {
            uri: format!("spotify:track:{i}"),
            ..Default::default()
        }));
        let mut state = SpotifyLibraryState::default();
        for (uri, kind) in [("a", "single"), ("b", "album")] {
            state.add_saved_album(SavedAlbumRecord {
                uri: uri.into(),
                name: uri.into(),
                artists: vec![],
                release_date: None,
                album_type: Some(kind.into()),
                added_at: None,
                track_uris: vec!["spotify:track:1".into(); 2],
            });
        }
        let state = PublishedMembership::new(state);
        for size in [2, 10] {
            let rows = decision_tracks(&library, &state, library.tracks().iter().take(size));
            assert_eq!(rows[1].sources.saved_albums, ["a", "b"]);
            assert!(rows[1].sources.whole_album);
            assert!(rows[0].sources.saved_albums.is_empty());
        }
        let ids = library.tracks().iter().map(|t| t.id.0).collect::<Vec<_>>();
        assert_eq!(
            preview(&library, &state, &ids, None, None)
                .unwrap()
                .target
                .unwrap()
                .id,
            Some(ids[1])
        );
    }

    #[derive(Default)]
    struct Policy;
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
            Ok(())
        }
        fn mark_recovery_required(&self) {
            panic!("unexpected recovery")
        }
    }
    #[derive(Default)]
    struct Store(std::sync::Mutex<Option<Library>>, Option<bool>);
    impl OverlayStore for Store {
        type Error = String;
        fn load(&self) -> Result<Option<Library>, String> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, library: &Library) -> Result<(), String> {
            if self.1 != Some(false) {
                *self.0.lock().unwrap() = Some(library.clone());
            }
            if self.1.is_some() {
                return Err("save failed".into());
            }
            Ok(())
        }
    }
    async fn offline(_: String) -> Result<NewTrack, UserMessage> {
        panic!("local decision made a remote request")
    }

    #[test]
    fn get_info_ranges_never_fill_gaps_or_overflow() {
        for ids in [
            vec![1, 2, 3, 4, 5, 6, 8, 9],
            vec![8, 7, 6, 5, 4, 3, 2, 1],
            vec![1, 2, 3, 4, 4, 6, 7, 8],
            // One more than the stored count can hold must not wrap around.
            (1..=u64::from(u16::MAX) + 1).collect(),
        ] {
            assert!(
                matches!(GetInfoTargets::Batch(ids.clone()).compact(),GetInfoTargets::Batch(actual) if actual==ids)
            );
        }
        for (first, count, expected) in [
            (0, 0, "Invalid Get Info range length"),
            (u64::MAX, 2, "Invalid Get Info range"),
        ] {
            assert_eq!(
                GetInfoTargets::Consecutive { first, count }
                    .apply(&mut Library::new(), &GetInfoEdit::default())
                    .unwrap_err()
                    .message,
                expected
            );
        }
    }

    #[tokio::test]
    async fn queue_follows_reconciled_removals_even_on_save_error() {
        for installed in [false, true] {
            let mut library = Library::new();
            let [a, b] = ["a", "b"].map(|uri| {
                library
                    .add(NewTrack {
                        uri: uri.into(),
                        ..Default::default()
                    })
                    .0
            });
            let store = Store(
                std::sync::Mutex::new(Some(library.clone())),
                Some(installed),
            );
            let state = LibraryState::<_, Policy>::new(library, store);
            let playback = Playback::default();
            playback
                .set_test_queue(
                    crate::playback::QueueTracks::indexed(state.read_snapshot(), vec![0, 1])
                        .unwrap(),
                )
                .await;
            let service = TrackEdits {
                library: &state,
                playback: &playback,
                membership: || PublishedMembership::new(Default::default()),
            };
            assert_eq!(
                service.remove(vec![b]).await.unwrap_err().message,
                "save failed"
            );
            assert_eq!(
                playback.test_queue_ids().await,
                if installed { vec![a] } else { vec![a, b] }
            );
        }
    }

    #[tokio::test]
    async fn undo_excludes_a_new_queued_target_only_when_it_disappears() {
        for changed in [false, true] {
            let mut library = Library::new();
            let [a, b, current] = ["a", "b", "current"].map(|uri| {
                library
                    .add(NewTrack {
                        uri: uri.into(),
                        ..Default::default()
                    })
                    .0
            });
            let state = LibraryState::<_, Policy>::new(library, Store::default());
            let playback = Playback::default();
            let service = TrackEdits {
                library: &state,
                playback: &playback,
                membership: || PublishedMembership::new(Default::default()),
            };
            let lookup = |id: String| async move {
                Ok(NewTrack {
                    uri: format!("spotify:track:{id}"),
                    ..Default::default()
                })
            };
            let uri = "spotify:track:new".to_string();
            let preview = service
                .preview(vec![a, b], Some(uri.clone()), lookup)
                .await
                .unwrap();
            assert_eq!(preview.target.unwrap().id, None);
            let target = service
                .merge(vec![a, b], uri, edit(), preview.revision, lookup)
                .await
                .unwrap();
            playback
                .set_test_queue(
                    crate::playback::QueueTracks::indexed(state.read_snapshot(), vec![0, 1])
                        .unwrap(),
                )
                .await;
            assert_eq!(playback.test_queue_ids().await, [current, target]);
            if changed {
                state
                    .mutate(|library| {
                        library
                            .set_track_enabled(TrackId(target), false)
                            .map_err(track_not_in_library)
                    })
                    .unwrap();
            }
            service.undo(target).await.unwrap();
            assert_eq!(
                state.read_snapshot().get(TrackId(target)).is_some(),
                changed
            );
            let expected = if changed {
                vec![current, target]
            } else {
                vec![current]
            };
            assert_eq!(playback.test_queue_ids().await, expected);
        }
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
            .message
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
        let uri = |i: usize| {
            format!(
                "spotify:track:{:022}",
                (i as u64).wrapping_mul(11400714819323198485)
            )
        };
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
        measure("snapshot-clone", || (), |_| published.state().clone());
        let hit = uri(25_000);
        let missing = uri(60_000);
        measure(
            "source-first",
            || PublishedMembership::new(published.state().clone()),
            |fresh| library_sources(&library, fresh, &hit),
        );
        measure(
            "index-build",
            || PublishedMembership::new(published.state().clone()),
            |fresh| fresh.album_contains(&hit),
        );
        assert!(published.album_contains(&hit));
        eprintln!("EDIT memory {}", published.index_storage());
        measure(
            "source-hit",
            || (),
            |_| library_sources(&library, &published, &hit),
        );
        measure(
            "source-miss",
            || (),
            |_| library_sources(&library, &published, &missing),
        );
        // Batch sub-microsecond lookups to stay above the timer resolution.
        for (name, uri) in [("hit-1000", &hit), ("miss-1000", &missing)] {
            measure(
                name,
                || (),
                |_| {
                    for _ in 0..1000 {
                        std::hint::black_box(library_sources(
                            &library,
                            &published,
                            std::hint::black_box(uri),
                        ));
                    }
                },
            );
        }
        let queries = (0..1000)
            .map(|i| uri((i * 127) % 100_000))
            .collect::<Vec<_>>();
        measure(
            "contains-1000",
            || (),
            |_| {
                queries
                    .iter()
                    .filter(|s| published.album_contains(s))
                    .count()
            },
        );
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
                    |_| preview(&library, &published, &ids, None, None).unwrap(),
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
                measure("removed", || (), |_| removed_tracks(&removed, &published));
                measure(
                    "restore",
                    || removed.clone(),
                    |l| l.restore_track(&uri(99)).unwrap(),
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
