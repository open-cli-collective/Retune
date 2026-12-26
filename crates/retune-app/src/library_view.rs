//! Library browse projections shared by native and serialized hosts.
use crate::browse::{
    display_order, matches_query, ordered_matches, BrowseIndexes, BrowseSession, DisplayUpdate,
    QueryMatches,
};
use crate::track_order::{TextRanks, TrackSort};
use crate::track_selection::TrackSelection;
use crate::BrowseRequest;
use retune_core::{
    browse::{self, BrowseIndex, Selection},
    model::{AlbumKey, EffectiveRating, Library, Rating, SourceId, TrackRecord},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
#[derive(Default, Deserialize)]
pub struct SelectionDto {
    #[serde(default, rename = "genres")]
    pub cat: Vec<String>,
    #[serde(default, rename = "artists")]
    pub art: Vec<String>,
    #[serde(default, rename = "albums")]
    pub alb: Vec<String>,
}

/// Native readers can access any row with complete labels. Only serialization
/// compresses adjacent runs, so access never depends on a preceding row.
pub struct BrowseRows<'a> {
    library: &'a Library,
    tracks: Vec<&'a TrackRecord>,
}

impl<'a> BrowseRows<'a> {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.tracks.len()
    }
    pub(crate) fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.tracks.iter().map(|track| track.id.0)
    }
    #[cfg(test)]
    pub fn get(&self, index: usize) -> Option<TrackView<'a>> {
        self.tracks
            .get(index)
            .map(|track| TrackView::from_track(track, self.library.effective_rating(track)))
    }
    pub fn iter(&self) -> impl ExactSizeIterator<Item = TrackView<'a>> + '_ {
        self.tracks
            .iter()
            .map(|track| TrackView::from_track(track, self.library.effective_rating(track)))
    }
}

impl Serialize for BrowseRows<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut previous = None;
        serializer.collect_seq(self.iter().map(|mut row| {
            let labels = (row.art, row.alb, row.cat);
            if let Some((art, alb, cat)) = previous.replace(labels) {
                if row.art == art {
                    row.art = None;
                }
                if row.alb == alb {
                    row.alb = None;
                }
                if row.cat == cat {
                    row.cat = None;
                }
            }
            row
        }))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowseTracks<'a> {
    Tracks(BrowseRows<'a>),
    TrackIds(Vec<u64>),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseView<'a> {
    pub facets: FacetsView,
    pub revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_revision: Option<u64>,
    #[serde(flatten)]
    pub tracks: BrowseTracks<'a>,
    pub album_rating: Option<u8>,
    pub album_rating_artist: Option<String>,
    pub album_rating_ambiguous: bool,
    pub counts: CountsView,
}

/// Build once per complete source in a native host. Revision numbers are
/// local to an Application. Keep this lookup with its originating view.
#[cfg(test)]
pub struct SourceOrder {
    revision: u64,
    positions: HashMap<u64, usize>,
}

#[cfg(test)]
impl BrowseView<'_> {
    pub fn source_order(&self) -> Option<SourceOrder> {
        let revision = self.queue_revision?;
        let BrowseTracks::Tracks(rows) = &self.tracks else {
            return None;
        };
        let positions = rows
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.0, i))
            .collect();
        Some(SourceOrder {
            revision,
            positions,
        })
    }
}

#[cfg(test)]
impl SourceOrder {
    /// Return source rows for rendering and LibraryOrder::Positions, in the
    /// order they are shown. Narrow hits without a sort arrive in storage order.
    pub fn matching_rows(&self, matches: &QueryMatches) -> Option<Vec<usize>> {
        if matches.revision != self.revision {
            return None;
        }
        let Some(ids) = &matches.matching_ids else {
            return Some((0..self.positions.len()).collect());
        };
        let mut rows = ids
            .iter()
            .map(|id| self.positions.get(id).copied())
            .collect::<Option<Vec<_>>>()?;
        if !matches.source_ordered && !matches.display_ordered {
            rows.sort_unstable();
        }
        Some(rows)
    }
}

#[derive(Serialize)]
pub struct FacetsView {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "genres")]
    pub cats: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "artists")]
    pub arts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "albums")]
    pub albs: Option<Vec<String>>,
}

pub struct TrackView<'a> {
    pub id: u64,
    pub uri: &'a str,
    pub name: &'a str,
    pub art: Option<&'a str>,
    pub alb: Option<&'a str>,
    pub cat: Option<&'a str>,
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

impl<'a> TrackView<'a> {
    pub fn from_track(track: &'a TrackRecord, rating: Option<EffectiveRating>) -> Self {
        Self {
            id: track.id.0,
            uri: &track.uri,
            name: &track.name,
            art: Some(&track.art),
            alb: Some(&track.alb),
            cat: Some(&track.cat),
            disc_no: track.disc_no,
            track_no: track.track_no,
            duration_secs: track.duration.as_secs(),
            enabled: track.enabled,
            play_count: track.play_count,
            last_played_at: track.last_played_at,
            added_at: track.added_at,
            release_date: track.release_date.as_deref(),
            kind: track.kind.as_deref(),
            bitrate_kbps: track.bitrate_kbps,
            overridden: track
                .orig_cat
                .as_ref()
                .is_some_and(|original| original != &track.cat),
            is_local: track.uri.starts_with("file:"),
            rating: rating.map(rating_view),
        }
    }
}

// The gateway restores named fields. Keep this order in sync with BrowseRow.
impl Serialize for TrackView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeTuple;
        let mut row = serializer.serialize_tuple(19)?;
        row.serialize_element(&self.id)?;
        row.serialize_element(&self.uri)?;
        row.serialize_element(&self.name)?;
        row.serialize_element(&self.art)?;
        row.serialize_element(&self.alb)?;
        row.serialize_element(&self.cat)?;
        row.serialize_element(&self.disc_no)?;
        row.serialize_element(&self.track_no)?;
        row.serialize_element(&self.duration_secs)?;
        row.serialize_element(&self.enabled)?;
        row.serialize_element(&self.play_count)?;
        row.serialize_element(&self.last_played_at)?;
        row.serialize_element(&self.added_at)?;
        row.serialize_element(&self.release_date)?;
        row.serialize_element(&self.kind)?;
        row.serialize_element(&self.bitrate_kbps)?;
        row.serialize_element(&self.overridden)?;
        row.serialize_element(&self.is_local)?;
        row.serialize_element(&self.rating)?;
        row.end()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
pub struct RatingView {
    pub stars: u8,
    pub explicit: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CountsView {
    pub tracks: usize,
    pub total_secs: u64,
    #[serde(flatten)]
    pub totals: Option<LibraryTotals>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryTotals {
    pub overlay_edits: usize,
    pub per_source: PerSourceView,
}

#[derive(Serialize)]
pub struct PerSourceView {
    pub music: usize,
    pub podcasts: usize,
    pub audiobooks: usize,
}

pub fn album_rating_view(
    library: &Library,
    selection: &Selection,
    tracks: &[&TrackRecord],
) -> (Option<u8>, Option<String>, bool) {
    if selection.alb().len() != 1 {
        return (None, None, false);
    }
    let Some((first, rest)) = tracks.split_first() else {
        return (None, None, true);
    };
    if rest.iter().any(|track| {
        track.source != first.source || track.art != first.art || track.alb != first.alb
    }) {
        return (None, None, true);
    }
    let album = AlbumKey::of(first);
    (
        library.album_rating(&album).map(Rating::stars),
        Some(album.art),
        false,
    )
}

pub fn library_totals(library: &Library) -> LibraryTotals {
    let mut overlay_edits = library.active_album_rating_count();
    let mut per_source = PerSourceView {
        music: 0,
        podcasts: 0,
        audiobooks: 0,
    };
    for track in library.tracks() {
        match track.source {
            SourceId::Music => per_source.music += 1,
            SourceId::Podcasts => per_source.podcasts += 1,
            SourceId::Audiobooks => per_source.audiobooks += 1,
        }
        overlay_edits += usize::from(track.rating.is_some())
            + usize::from(!track.enabled)
            + usize::from(
                track
                    .orig_cat
                    .as_ref()
                    .is_some_and(|original| original != &track.cat),
            );
    }

    LibraryTotals {
        overlay_edits,
        per_source,
    }
}

pub fn counts(visible: &[&TrackRecord], totals: Option<LibraryTotals>) -> CountsView {
    CountsView {
        tracks: visible.len(),
        total_secs: visible.iter().map(|track| track.duration.as_secs()).sum(),
        totals,
    }
}

pub fn rating_view(rating: EffectiveRating) -> RatingView {
    match rating {
        EffectiveRating::Explicit(rating) => RatingView {
            stars: rating.stars(),
            explicit: true,
        },
        EffectiveRating::Inherited(rating) => RatingView {
            stars: rating.stars(),
            explicit: false,
        },
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseReply<T> {
    #[serde(flatten)]
    pub view: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_reset: Option<SelectionReset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_selection: Option<TrackSelection>,
    /// The sorted order of the complete source. Its rows stay in library
    /// order, so that they keep their numbers. All other rows arrive sorted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<DisplayUpdate>,
    /// Artists and albums are listed as if a leading "The" were not there.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignore_leading_the: bool,
    pub stats_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub play_updates: Option<Vec<(u64, u32, Option<u64>)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlay: Option<OverlayUpdates>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayUpdates {
    pub tracks: Vec<(u64, bool, Option<RatingView>)>,
    pub overlay_edits: usize,
}

fn changed_tracks(
    library: &Library,
    source: SourceId,
    mut positions: Vec<usize>,
) -> impl Iterator<Item = &TrackRecord> {
    positions.sort_unstable();
    positions.dedup();
    positions
        .into_iter()
        .map(|i| &library.tracks()[i])
        .filter(move |track| track.source == source)
}

/// Project against one pinned snapshot. The host chooses the wire format.
pub fn project_browse<'a>(
    snapshot: &'a crate::library::BrowseSnapshot,
    revisions: &Mutex<BrowseSession>,
    sel: SelectionDto,
    request: BrowseRequest,
) -> BrowseReply<Projection<'a>> {
    let mut lookup = LibraryNavigation::new(request.source, sel, request.query);
    lookup.sort = request.sort;
    lookup.project_inner(
        snapshot,
        revisions,
        request.known_revision,
        request.known_stats,
        false,
    )
}

/// One view's navigation state. Separate windows and one-off lookups never
/// overwrite another reader's selection.
#[derive(Clone, Debug)]
pub struct LibraryNavigation {
    pub source: SourceId,
    pub selection: Arc<Selection>,
    pub sort: TrackSort,
    /// The order this view shows now.
    pub known_order: Option<u64>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SelectionReset {
    Cat,
    Art,
}

impl From<SelectionDto> for Selection {
    fn from(sel: SelectionDto) -> Self {
        let mut selection = Self::default();
        selection.select_cat(sel.cat);
        selection.select_art(sel.art);
        selection.select_alb(sel.alb);
        selection
    }
}

pub(crate) fn navigation_index<'a>(
    slots: &'a BrowseIndexes,
    library: &Library,
    source: SourceId,
) -> Option<&'a BrowseIndex> {
    slots
        .navigation
        .get_or_init(|| BrowseIndex::build(library, source, 32 * 1024 * 1024))
        .as_ref()
}

/// One bounded slot per source. A displaced handle must miss, even when a
/// different window or a late reply has replaced that source's selection.
#[derive(Default)]
pub struct NavigationHistory {
    next: u64,
    slots: HashMap<SourceId, (u64, Arc<Selection>)>,
}

impl NavigationHistory {
    pub fn remember(&mut self, navigation: &LibraryNavigation) -> Option<u64> {
        let source = navigation.source;
        if *navigation.selection == Selection::default() {
            self.slots.remove(&source);
            return None;
        }
        if let Some((revision, saved)) = self.slots.get(&source) {
            if Arc::ptr_eq(saved, &navigation.selection) {
                return Some(*revision);
            }
        }
        self.next += 1;
        self.slots
            .insert(source, (self.next, navigation.selection.clone()));
        Some(self.next)
    }

    pub fn restore(
        &self,
        source: SourceId,
        revision: u64,
        query: Option<String>,
    ) -> Option<LibraryNavigation> {
        let (saved, selection) = self.slots.get(&source)?;
        (*saved == revision).then(|| LibraryNavigation {
            source,
            selection: selection.clone(),
            sort: TrackSort::default(),
            known_order: None,
            query,
        })
    }
}

impl LibraryNavigation {
    pub fn new(source: SourceId, sel: SelectionDto, query: Option<String>) -> Self {
        Self {
            source,
            selection: Arc::new(sel.into()),
            sort: TrackSort::default(),
            known_order: None,
            query,
        }
    }

    fn reconcile(
        &mut self,
        library: &Library,
        indexes: &BrowseIndexes,
    ) -> (Option<SelectionReset>, Option<browse::Facets>) {
        use browse::Facet;
        if *self.selection == Selection::default() {
            return (None, None);
        }
        let missing = match navigation_index(indexes, library, self.source) {
            Some(index) => index.missing_facet(&self.selection),
            None => {
                // A valid scan already produced the exact columns we will send.
                // A reset changes their parent groups and requires fresh columns.
                let columns = browse::facets(library, self.source, &self.selection);
                match columns.missing_facet(&self.selection) {
                    None => return (None, Some(columns)),
                    missing => missing,
                }
            }
        };
        let reset = match missing {
            None => None,
            Some(Facet::Category) => {
                Arc::make_mut(&mut self.selection).select_cat(Vec::new());
                Some(SelectionReset::Cat)
            }
            Some(Facet::Artist | Facet::Album) => {
                Arc::make_mut(&mut self.selection).select_art(Vec::new());
                Some(SelectionReset::Art)
            }
        };
        (reset, None)
    }

    /// Reconcile and project from the same pinned snapshot. A query with no
    /// hits does not invalidate the underlying selection.
    pub fn project<'a>(
        &mut self,
        snapshot: &'a crate::library::BrowseSnapshot,
        revisions: &Mutex<BrowseSession>,
        known_revision: Option<u64>,
        known_stats: Option<u64>,
    ) -> BrowseReply<Projection<'a>> {
        self.project_inner(snapshot, revisions, known_revision, known_stats, true)
    }

    fn project_inner<'a>(
        &mut self,
        snapshot: &'a crate::library::BrowseSnapshot,
        revisions: &Mutex<BrowseSession>,
        known_revision: Option<u64>,
        known_stats: Option<u64>,
        repair: bool,
    ) -> BrowseReply<Projection<'a>> {
        let source = self.source;
        // Capture the slot under the same lock as its revision. A late build
        // cannot install positions in another source or metadata generation.
        let (revision, indexes) = {
            let mut state = revisions.lock().expect("browse revision mutex poisoned");
            let revision = state.version_for(snapshot, source);
            (revision, state.indexes().clone())
        };
        let library = snapshot.library();
        let (selection_reset, scanned) = if repair {
            self.reconcile(library, &indexes)
        } else {
            (None, None)
        };
        let stats_revision = snapshot.stats;
        // The client needs a complete bridge from its own cursor. If the history
        // expired, even a matching metadata revision must receive fresh rows.
        let reuse = known_revision == Some(revision) && snapshot.changed.is_some();
        let mut overlay = None;
        let play_updates = if reuse && known_stats != Some(stats_revision) {
            use crate::library::RowChange;
            let mut plays = Vec::new();
            let mut edits = None;
            for change in snapshot.changed.as_deref().unwrap_or_default() {
                match change {
                    RowChange::Play(position) => plays.extend(*position),
                    RowChange::Plays(rows) => plays.extend_from_slice(rows),
                    RowChange::Overlay(positions) => edits
                        .get_or_insert_with(Vec::new)
                        .extend_from_slice(positions),
                }
            }
            if let Some(edits) = edits {
                overlay = Some(OverlayUpdates {
                    tracks: changed_tracks(library, source, edits)
                        .map(|track| {
                            (
                                track.id.0,
                                track.enabled,
                                library.effective_rating(track).map(rating_view),
                            )
                        })
                        .collect(),
                    overlay_edits: library_totals(library).overlay_edits,
                });
            }
            Some(
                changed_tracks(library, source, plays)
                    .map(|track| (track.id.0, track.play_count, track.last_played_at))
                    .collect(),
            )
        } else {
            None
        };
        // A one-off lookup never replaces the order a window shows.
        let complete = *self.selection == Selection::default()
            && (reuse || self.query.as_deref().unwrap_or_default().trim().is_empty());
        let display = self
            .sort
            .needed()
            .filter(|_| complete && (repair || reuse))
            .and_then(|sort| {
                let index = navigation_index(&indexes, library, source)?;
                Some(display_order(
                    snapshot,
                    revisions,
                    revision,
                    &indexes,
                    index,
                    sort,
                    // Complete rows need their complete order.
                    self.known_order.filter(|_| reuse),
                ))
            });
        let view = if reuse && *self.selection == Selection::default() {
            let view = ordered_matches(
                library,
                source,
                self.query.as_deref().unwrap_or_default(),
                revision,
                revisions,
                display.as_ref().map(|(order, _)| order),
            );
            Projection::Matches(view)
        } else {
            let view = project_selection(
                library,
                self,
                scanned,
                revision,
                reuse.then_some(revision),
                Some(&indexes),
                display.is_none(),
            );
            Projection::Browse(view)
        };
        BrowseReply {
            selection_reset,
            history_revision: None,
            track_selection: None,
            display: display.map(|(_, update)| update),
            ignore_leading_the: self.sort.ignore_leading_the,
            view,
            stats_revision,
            play_updates,
            overlay,
        }
    }
}
#[derive(Serialize)]
#[serde(untagged)]
pub enum Projection<'a> {
    Matches(QueryMatches),
    Browse(BrowseView<'a>),
}

impl BrowseReply<Projection<'_>> {
    pub fn reconcile_tracks(&mut self, mut selection: TrackSelection) {
        use retune_core::model::TrackId;
        let changed = match &self.view {
            // The caller still has the complete, unchanged source.
            Projection::Matches(QueryMatches {
                matching_ids: None, ..
            }) => false,
            Projection::Matches(QueryMatches {
                matching_ids: Some(ids),
                ..
            }) => selection.retain_visible(ids.iter().copied().map(TrackId)),
            Projection::Browse(view) => match &view.tracks {
                BrowseTracks::TrackIds(ids) => {
                    selection.retain_visible(ids.iter().copied().map(TrackId))
                }
                BrowseTracks::Tracks(rows) => {
                    selection.retain_visible(rows.tracks.iter().map(|row| row.id))
                }
            },
        };
        self.track_selection = changed.then_some(selection);
    }
}

#[cfg(test)]
pub fn browse_view<'a>(
    library: &'a Library,
    source: SourceId,
    sel: SelectionDto,
    query: Option<String>,
    revision: u64,
    known_revision: Option<u64>,
    indexes: Option<&BrowseIndexes>,
) -> BrowseView<'a> {
    project_selection(
        library,
        &LibraryNavigation::new(source, sel, query),
        None,
        revision,
        known_revision,
        indexes,
        true,
    )
}

fn project_selection<'a>(
    library: &'a Library,
    navigation: &LibraryNavigation,
    scanned: Option<browse::Facets>,
    revision: u64,
    known_revision: Option<u64>,
    indexes: Option<&BrowseIndexes>,
    sort_rows: bool,
) -> BrowseView<'a> {
    let source = navigation.source;
    let selection = navigation.selection.as_ref();
    let query = navigation
        .query
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    let index = indexes.and_then(|slots| navigation_index(slots, library, source));
    let reuse = known_revision == Some(revision);
    let (mut facet_view, mut selected) = if let Some(index) = index {
        // Never build or wait for a library-wide text index just to search
        // a small selection. A warm index uses the same storage positions.
        let search = indexes
            .and_then(|slots| slots.search.get())
            .and_then(Option::as_ref);
        let matches = |i: usize| {
            query.is_empty()
                || search
                    .and_then(|text| text.matches(i, &query))
                    .unwrap_or_else(|| matches_query(&library.tracks()[i], &query))
        };
        let (facets, positions) = if reuse {
            index.project_delta(selection, matches)
        } else {
            index.project(selection, matches)
        };
        (facets, positions)
    } else {
        (
            scanned.unwrap_or_else(|| browse::facets(library, source, selection)),
            browse::matching_positions(library, source, selection, |track| {
                matches_query(track, &query)
            }),
        )
    };
    let ranks = match indexes {
        Some(slots) => Arc::clone(&slots.ranks),
        None => Arc::<TextRanks>::default(),
    };
    if navigation.sort.ignore_leading_the {
        ranks.order_labels(library, true, &mut facet_view.arts);
        ranks.order_labels(library, false, &mut facet_view.albs);
    }
    let sort = navigation.sort.needed().filter(|_| sort_rows);
    if let Some(sort) = sort {
        let order = ranks.order_library(library, selected.iter().copied(), sort, selection);
        selected = order.iter().map(|&at| selected[at as usize]).collect();
    }
    let selected_tracks: Vec<_> = selected.iter().map(|&i| &library.tracks()[i]).collect();
    let (album_rating, album_rating_artist, album_rating_ambiguous) =
        album_rating_view(library, selection, &selected_tracks);
    // The complete source already holds global counts and unchanged columns.
    // Overlay deltas carry updated edit counts even for hidden tracks.
    let counts = counts(&selected_tracks, (!reuse).then(|| library_totals(library)));
    let tracks = if reuse {
        BrowseTracks::TrackIds(selected_tracks.iter().map(|track| track.id.0).collect())
    } else {
        BrowseTracks::Tracks(BrowseRows {
            library,
            tracks: selected_tracks,
        })
    };

    BrowseView {
        revision,
        queue_revision: (index.is_some()
            && !reuse
            && query.is_empty()
            && sort.is_none()
            && *selection == Selection::default())
        .then_some(revision),
        facets: FacetsView {
            cats: (!reuse).then_some(facet_view.cats),
            arts: (!reuse || !selection.cat().is_empty()).then_some(facet_view.arts),
            albs: (!reuse || !selection.cat().is_empty() || !selection.art().is_empty())
                .then_some(facet_view.albs),
        },
        tracks,
        album_rating,
        album_rating_artist,
        album_rating_ambiguous,
        counts,
    }
}

/// Everything Get Info shows for one track.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrackInfoView {
    pub id: u64,
    pub uri: String,
    pub local_path: Option<String>,
    pub source: SourceId,
    pub name: String,
    #[serde(rename = "artist")]
    pub art: String,
    #[serde(rename = "album")]
    pub alb: String,
    #[serde(rename = "genre")]
    pub cat: String,
    #[serde(rename = "originalGenre")]
    pub orig_cat: Option<String>,
    pub rating: Option<RatingView>,
    pub inherited_rating: Option<u8>,
    pub enabled: bool,
    pub play_count: u32,
    pub added_at: Option<u64>,
    pub last_played_at: Option<u64>,
    pub sources: crate::track_edits::LibrarySources,
    pub merged_sources: Vec<crate::track_edits::DecisionTrack>,
    pub latest_merge_at: Option<u64>,
}

impl TrackInfoView {
    pub(crate) fn from_track(
        library: &Library,
        track: &TrackRecord,
        membership: &crate::spotify_sync::PublishedMembership,
    ) -> Self {
        Self {
            enabled: track.enabled,
            play_count: track.play_count,
            added_at: track.added_at,
            last_played_at: track.last_played_at,
            sources: crate::track_edits::library_sources(library, membership, &track.uri),
            merged_sources: library
                .merge_sources(track.id)
                .into_iter()
                .map(|original| {
                    crate::track_edits::DecisionTrack::from_track(library, membership, original)
                })
                .collect(),
            latest_merge_at: library.latest_merge_at(track.id),
            id: track.id.0,
            uri: track.uri.clone(),
            local_path: crate::local_files::path_from_file_uri(&track.uri)
                .ok()
                .map(|path| path.to_string_lossy().into_owned()),
            source: track.source,
            name: track.name.clone(),
            art: track.art.clone(),
            alb: track.alb.clone(),
            cat: track.cat.clone(),
            orig_cat: track.orig_cat.clone(),
            rating: library.effective_rating(track).map(rating_view),
            inherited_rating: library
                .album_rating(&AlbumKey::of(track))
                .map(Rating::stars),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_source_scoped_and_pins_saved_facets_only() {
        let mut history = NavigationHistory::default();
        let make = |source| {
            LibraryNavigation::new(
                source,
                SelectionDto {
                    art: vec!["Ella".into()],
                    ..Default::default()
                },
                Some("old".into()),
            )
        };
        let music = make(SourceId::Music);
        let token = history.remember(&music).unwrap();
        let podcast = history.remember(&make(SourceId::Podcasts)).unwrap();
        assert!(history.restore(SourceId::Podcasts, token, None).is_none());
        let mut restored = history.restore(SourceId::Music, token, None).unwrap();
        assert!(restored.query.is_none());
        assert!(Arc::ptr_eq(&music.selection, &restored.selection));
        assert_eq!(history.remember(&restored), Some(token));
        Arc::make_mut(&mut restored.selection).select_art(vec![]);
        assert_eq!(history.remember(&restored), None);
        assert!(history.restore(SourceId::Music, token, None).is_none());
        assert!(history.restore(SourceId::Podcasts, podcast, None).is_some());
    }
    use crate::library::{LibrarySession, RowChange};
    use retune_core::model::NewTrack;
    #[test]
    fn navigation_repairs_stale_selections_without_broadening_exact_lookups() {
        let mut library = Library::new();
        for (genre, artist, title) in [("Rock", "A", "Live"), ("Jazz", "B", "Studio")] {
            library.add(NewTrack {
                uri: artist.into(),
                name: artist.into(),
                art: artist.into(),
                cat: genre.into(),
                alb: title.into(),
                ..Default::default()
            });
        }
        let snapshot = LibrarySession::new(library).browse_snapshot(Some(0));
        for scan in [true, false] {
            let mut session = BrowseSession::default();
            let source = SourceId::Music;
            let version = session.version_for(&snapshot, source);
            if scan {
                assert!(session.indexes().navigation.set(None).is_ok());
            }
            let revisions = Mutex::new(session);
            let selection = || SelectionDto {
                cat: vec!["Rock".into()],
                art: vec!["A".into()],
                alb: vec!["Studio".into()],
            };
            let exact = project_browse(
                &snapshot,
                &revisions,
                selection(),
                BrowseRequest {
                    source,
                    query: None,
                    sort: Default::default(),
                    known_revision: None,
                    known_stats: None,
                },
            );
            assert_eq!(exact.selection_reset, None);
            let Projection::Browse(view) = exact.view else {
                panic!()
            };
            assert_eq!(view.counts.tracks, 0);
            let mut nav = LibraryNavigation::new(source, selection(), None);
            let fixed = nav.project(&snapshot, &revisions, Some(version), Some(0));
            assert_eq!(fixed.selection_reset, Some(SelectionReset::Art));
            assert_eq!(nav.selection.cat(), ["Rock"]);
            assert!(nav.selection.art().is_empty() && nav.selection.alb().is_empty());
            let Projection::Browse(view) = fixed.view else {
                panic!()
            };
            assert_eq!(view.counts.tracks, 1);
            Arc::make_mut(&mut nav.selection).select_art(vec!["A".into()]);
            nav.query = Some("no results".into());
            let mut empty = nav.project(&snapshot, &revisions, Some(version), Some(0));
            empty.reconcile_tracks(TrackSelection {
                ids: vec![retune_core::model::TrackId(0)],
                anchor: Some(retune_core::model::TrackId(0)),
            });
            assert_eq!(empty.track_selection, Some(TrackSelection::default()));
            assert_eq!(empty.selection_reset, None);
            assert_eq!(nav.selection.art(), ["A"]);
            nav.query = None;
            Arc::make_mut(&mut nav.selection).select_cat(vec!["Rock".into(), "missing".into()]);
            let restored = nav.project(&snapshot, &revisions, Some(version), Some(0));
            assert_eq!(*nav.selection, Selection::default());
            let json = serde_json::to_value(restored).unwrap();
            assert_eq!(json["selectionReset"], "cat");
            assert_eq!(json.get("matchingIds"), Some(&serde_json::Value::Null));
        }
    }

    #[test]
    fn album_rating_requires_one_nonempty_identity() {
        let mut library = Library::new();
        let mut sel = Selection::default();
        sel.select_alb(vec!["Live".into()]);
        assert_eq!(album_rating_view(&library, &sel, &[]), (None, None, true));
        for (i, artist) in ["A", "A", "B"].into_iter().enumerate() {
            library.add(NewTrack {
                uri: i.to_string(),
                art: artist.into(),
                alb: "Live".into(),
                ..Default::default()
            });
        }
        let rows = library.tracks().iter().collect::<Vec<_>>();
        assert_eq!(
            album_rating_view(&library, &sel, &rows[..2]),
            (None, Some("A".into()), false)
        );
        assert_eq!(album_rating_view(&library, &sel, &rows), (None, None, true));
    }

    #[test]
    fn random_access_keeps_labels_that_the_wire_omits() {
        let mut library = Library::new();
        for uri in ["a", "b", "c"] {
            library.add(NewTrack {
                uri: uri.into(),
                art: "Artist".into(),
                ..Default::default()
            });
        }
        let view = browse_view(
            &library,
            SourceId::Music,
            SelectionDto::default(),
            None,
            1,
            None,
            None,
        );
        let BrowseTracks::Tracks(rows) = view.tracks else {
            panic!()
        };
        assert_eq!(rows.get(2).unwrap().art, Some("Artist"));
        assert!(rows.get(3).is_none());
        let wire = serde_json::to_value(&rows).unwrap();
        assert_eq!(wire[0][3], "Artist");
        assert!(wire[2][3].is_null());
    }

    #[test]
    fn independent_catalogs_do_not_share_navigation_or_search_positions() {
        let revisions = Mutex::default();
        let snapshot = |names: &[&str]| {
            let mut library = Library::new();
            for name in names {
                library.add(NewTrack {
                    uri: name.to_string(),
                    name: name.to_string(),
                    ..Default::default()
                });
            }
            LibrarySession::new(library).browse_snapshot(Some(0))
        };
        let old = snapshot(&["First", "Needle"]);
        let new = snapshot(&["Other"]);
        assert_eq!(old.metadata, new.metadata);
        let source = SourceId::Music;
        let first = project_browse(
            &old,
            &revisions,
            SelectionDto::default(),
            BrowseRequest {
                source,
                query: None,
                sort: Default::default(),
                known_revision: None,
                known_stats: None,
            },
        );
        let Projection::Browse(first) = first.view else {
            panic!()
        };
        let query = |snapshot: &crate::library::BrowseSnapshot, revision| {
            let reply = project_browse(
                snapshot,
                &revisions,
                SelectionDto::default(),
                BrowseRequest {
                    source,
                    query: Some("needle".into()),
                    sort: Default::default(),
                    known_revision: Some(revision),
                    known_stats: Some(0),
                },
            );
            let Projection::Matches(matches) = reply.view else {
                panic!()
            };
            matches.matching_ids.unwrap()
        };
        assert_eq!(query(&old, first.revision).len(), 1);
        let second = project_browse(
            &new,
            &revisions,
            SelectionDto::default(),
            BrowseRequest {
                source,
                query: None,
                sort: Default::default(),
                known_revision: Some(first.revision),
                known_stats: Some(0),
            },
        );
        let Projection::Browse(second) = second.view else {
            panic!()
        };
        assert_ne!(first.revision, second.revision);
        let BrowseTracks::Tracks(rows) = second.tracks else {
            panic!()
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.get(0).unwrap().name, "Other");
        assert!(query(&new, second.revision).is_empty());
    }

    #[test]
    fn a_native_reader_can_follow_overlay_updates_without_serializing() {
        let mut library = Library::new();
        let id = library.add(NewTrack {
            uri: "spotify:track:one".into(),
            name: "One".into(),
            ..Default::default()
        });
        let mut session = LibrarySession::new(library.clone());
        let revisions = Mutex::default();
        let before = session.browse_snapshot(None);
        let first = project_browse(
            &before,
            &revisions,
            SelectionDto::default(),
            BrowseRequest {
                source: SourceId::Music,
                query: None,
                sort: Default::default(),
                known_revision: None,
                known_stats: None,
            },
        );
        let Projection::Browse(initial) = first.view else {
            panic!("expected source")
        };
        library.set_track_enabled(id, false).unwrap();
        session.publish_change(library, RowChange::Overlay([0].into()));
        let after = session.browse_snapshot(Some(0));
        let delta = project_browse(
            &after,
            &revisions,
            SelectionDto::default(),
            BrowseRequest {
                source: SourceId::Music,
                query: None,
                sort: Default::default(),
                known_revision: Some(initial.revision),
                known_stats: Some(0),
            },
        );
        assert!(matches!(delta.view, Projection::Matches(_)));
        assert_eq!(delta.overlay.unwrap().tracks, [(id.0, false, None)]);
        let BrowseTracks::Tracks(rows) = initial.tracks else {
            panic!("expected rows")
        };
        assert!(rows.iter().next().unwrap().enabled);
    }
}
