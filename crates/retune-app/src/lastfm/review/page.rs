//! Build a review page from session state and optional live membership.
use super::*;
use serde::Serialize;
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LibraryMatchInfo {
    pub in_library: bool,
    pub album_in_library: bool,
    pub genres: Vec<String>,
    pub play_count: Option<u64>,
    pub rating: Option<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportPageView {
    // Used only to guard live library metadata projection.
    #[serde(skip)]
    pub spotify_account_id: Option<String>,
    pub batch_id: u32,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub custom_batch: bool,
    pub archived: bool,
    pub collection_shaped: bool,
    pub album_label_count: usize,
    pub page_number: usize,
    pub page_count: usize,
    #[serde(serialize_with = "serialize_rows")]
    #[schemars(with = "Vec<LinkedRow>")]
    pub rows: Vec<ImportPageItem>,
    pub draft: ReviewDraft,
    pub album_match: super::AlbumMatch,
    #[serde(skip)]
    pub(crate) options: PageOptions,
    pub controls: super::ReviewControls,
    pub fuzzy_groups: BTreeMap<String, Vec<String>>,
    pub count_modes: BTreeMap<String, CountMode>,
    pub resolved_counts: BTreeMap<String, u64>,
    pub locked_count_modes: BTreeSet<String>,
    pub collection: Option<CollectionMatchView>,
    pub library_matches: BTreeMap<String, LibraryMatchInfo>,
    #[serde(skip)]
    pub suggested_genre: Option<String>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct LinkedRow {
    #[serde(flatten)]
    row: ImportPageItem,
    /// The row's candidates are those of this earlier row on the page.
    candidates_from: Option<usize>,
}

/// Send each shared candidate list once. References are backward indices in
/// this page's final row order. Stored matches remain self-contained.
fn serialize_rows<S: serde::Serializer>(
    rows: &[ImportPageItem],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    use std::sync::Arc;
    let mut owners = HashMap::new();
    let mut seq = serializer.serialize_seq(Some(rows.len()))?;
    for (index, row) in rows.iter().enumerate() {
        if let Some(result) = &row.match_result {
            if !result.candidates.is_empty() && Arc::strong_count(&result.candidates) > 1 {
                let owner = *owners
                    .entry(Arc::as_ptr(&result.candidates))
                    .or_insert(index);
                if owner != index {
                    let mut row = row.clone();
                    row.match_result.as_mut().unwrap().candidates = Default::default();
                    seq.serialize_element(&LinkedRow {
                        row,
                        candidates_from: Some(owner),
                    })?;
                    continue;
                }
            }
        }
        seq.serialize_element(row)?;
    }
    seq.end()
}

impl QueueRowHints {
    /// An optional neighbor must never initiate a search, seed or rerank.
    pub fn ready_detail_page(
        &self,
        session: &LastFmImportSessionV2,
        jobs: &[ReviewApplyJob],
        batch_id: u32,
        artist: &str,
        album: &str,
    ) -> Option<ImportPageView> {
        let work = detail_work(session, jobs, batch_id, artist, album)?;
        if work.seed || work.needs_match || work.collection_owner.is_some() {
            return None;
        }
        self.detail_page(session, jobs, batch_id, artist, album)
    }

    pub fn detail_page(
        &self,
        session: &LastFmImportSessionV2,
        jobs: &[ReviewApplyJob],
        batch_id: u32,
        artist: &str,
        album: &str,
    ) -> Option<ImportPageView> {
        if session.phase == ImportPhase::Suspended {
            return None;
        }
        let hidden = self.hidden(session, jobs);
        let batches = review_batches_for_read(session);
        let mut visible = batches
            .iter()
            .enumerate()
            .filter(|(_, b)| !hidden.contains(&b.page))
            .enumerate();
        let (number, (index, batch)) = visible.find(|(_, (_, b))| b.page == batch_id)?;
        let rows = self
            .lookup(session, index, batch)
            .unwrap_or_else(|| preview::scoped_rows(session, batch));
        let projection = preview::validate_detail(batch, &rows, artist, album)?;
        let collection_shaped = batch_is_collection_shaped(session, batch, &rows);
        let page_number = number + 1;
        let page_count = page_number + visible.count();
        let options = session.options_for_page_batch(batch, artist, album, &rows);
        let mut items = super::review_items(session, batch, &rows);
        let super::ReviewCounts {
            fuzzy_groups,
            count_modes,
            locked_count_modes,
            resolved_counts,
        } = super::review_counts(session, &rows, &options);
        let collection = (collection_shaped
            || session.collection_album_matches.contains_key(&batch_id))
        .then(|| collection_match_view(session, batch_id, &rows));
        project_picker_hints(&mut items, collection.as_ref());
        let archived = has_archived_review_work(session, &rows);
        let draft = super::ReviewDraft::project(&items, archived);
        Some(ImportPageView {
            controls: super::ReviewControls::project(session, batch, &options, &draft),
            album_match: super::AlbumMatch::project(artist, &items, &draft),
            draft,
            spotify_account_id: session.spotify_account_id.clone(),
            batch_id,
            name: resolved_batch_name(batch, &projection),
            artist: artist.to_owned(),
            album: album.to_owned(),
            custom_batch: batch.custom,
            archived,
            collection_shaped,
            album_label_count: projection.album_labels.len(),
            page_number,
            page_count,
            rows: items,
            options,
            fuzzy_groups,
            count_modes,
            resolved_counts,
            locked_count_modes,
            collection,
            library_matches: BTreeMap::new(),
            suggested_genre: None,
        })
    }
}
pub trait SavedMembership {
    fn exact_account(&self) -> Option<&str>;
    fn saved_album(&self, uri: &str) -> bool;
    fn saved_track(&self, uri: &str) -> bool;
    fn album_track(&self, uri: &str) -> bool;
}

impl ImportPageView {
    /// Resolve live metadata separately from the persisted review draft.
    pub(crate) fn project_library_matches(
        &mut self,
        catalog: &crate::library::BrowseSnapshot,
        spotify: &dyn SavedMembership,
    ) {
        let page = self;
        use retune_core::{AlbumKey, Rating, TrackRecord, UNCATEGORIZED};
        let library = catalog.library();

        let local = |uri: &str| catalog.resolved_track(uri);

        let albums = if let Some(collection) = &page.collection {
            collection
                .cached_albums
                .iter()
                .filter(|album| collection.selected_album_uris.contains(&album.matching.uri))
                .map(|album| (&album.matching.uri, &album.matching))
                .collect::<BTreeMap<_, _>>()
        } else {
            page.rows
                .iter()
                .filter_map(|item| {
                    let result = item.match_result.as_ref()?;
                    let uri = result
                        .selected_uri
                        .as_ref()
                        .filter(|uri| uri.starts_with("spotify:album:"))?;
                    result
                        .candidates
                        .iter()
                        .find(|candidate| &candidate.uri == uri)
                        .map(|candidate| (uri, candidate))
                })
                .collect::<BTreeMap<_, _>>()
        };
        let target_uris = page
            .rows
            .iter()
            .filter_map(|item| {
                matched_track_uri(item.match_result.as_ref()?, &item.source.stable_id)
            })
            .collect::<BTreeSet<_>>();
        let exact = spotify
            .exact_account()
            .is_some_and(|id| page.spotify_account_id.as_deref() == Some(id));
        let mut album_tracks = BTreeSet::new();
        let genres = |tracks: &[&TrackRecord]| {
            tracks
                .iter()
                .map(|track| track.cat.trim())
                .filter(|genre| !genre.is_empty() && *genre != UNCATEGORIZED)
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        };
        let mut matches = BTreeMap::new();
        for (uri, album) in &albums {
            let uris = album.track_uris.iter().collect::<BTreeSet<_>>();
            let mut tracks = uris
                .iter()
                .filter_map(|uri| local(uri.as_str()))
                .collect::<Vec<_>>();
            let in_library = if exact {
                spotify.saved_album(uri)
            } else {
                !uris.is_empty() && tracks.len() == uris.len()
            };
            if in_library {
                album_tracks.extend(album.track_uris.iter().cloned());
            }
            // Coverage is per provider URI. Listening history belongs to each
            // surviving recording, even when several album slots point at it.
            tracks.sort_unstable_by_key(|track| track.id);
            tracks.dedup_by_key(|track| track.id);
            let keys = tracks
                .iter()
                .map(|track| AlbumKey::of(track))
                .collect::<BTreeSet<_>>();
            let rating = if keys.len() == 1 {
                keys.first()
                    .and_then(|key| library.album_rating(key))
                    .map(Rating::stars)
            } else {
                None
            };
            matches.insert(
                (*uri).clone(),
                LibraryMatchInfo {
                    in_library,
                    album_in_library: false,
                    genres: genres(&tracks),
                    play_count: (!tracks.is_empty())
                        .then(|| tracks.iter().map(|track| u64::from(track.play_count)).sum()),
                    rating,
                },
            );
        }
        let album_genres = albums
            .keys()
            .map(|uri| matches.get(*uri).map(|info| info.genres.as_slice()))
            .collect::<Vec<_>>();
        page.suggested_genre = album_genres.first().and_then(|first| {
            let genre = first.filter(|genres| genres.len() == 1)?;
            album_genres
                .iter()
                .all(|other| *other == Some(genre))
                .then(|| genre[0].clone())
        });
        page.controls
            .prefill_genre(&page.options, page.suggested_genre.as_deref());
        for uri in target_uris {
            let track = local(uri.as_str());
            let album_in_library =
                album_tracks.contains(&uri) || (exact && spotify.album_track(&uri));
            matches.insert(
                uri.clone(),
                LibraryMatchInfo {
                    in_library: track.is_some()
                        || album_in_library
                        || (exact && spotify.saved_track(&uri)),
                    album_in_library,
                    genres: genres(&track.into_iter().collect::<Vec<_>>()),
                    play_count: track.map(|track| u64::from(track.play_count)),
                    rating: track
                        .and_then(|track| library.effective_rating(track))
                        .map(|rating| match rating {
                            retune_core::model::EffectiveRating::Explicit(rating)
                            | retune_core::model::EffectiveRating::Inherited(rating) => {
                                rating.stars()
                            }
                        }),
                },
            );
        }
        page.library_matches = matches;
    }
}
