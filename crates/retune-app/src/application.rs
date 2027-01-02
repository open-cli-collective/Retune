//! Host-independent commands over pinned library and playlist snapshots.
//! Hosts choose when to schedule work and whether to serialize the reply.
use crate::{
    browse::{BrowseIndexes, BrowseSession},
    library::BrowseSnapshot,
    library_view::{
        navigation_index, project_browse, BrowseReply, BrowseTracks, BrowseView, LibraryNavigation,
        NavigationHistory, Projection, SelectionDto, TrackView,
    },
    message::{MessageCode, UserMessage},
    playback::QueueTracks,
    playback_resources::{resolve_library_display, LibraryOrder, LibraryQueue},
    playlists::{plan_rows, PlaylistSnapshot, RowPlan},
    track_order::TrackSort,
    track_selection::TrackSelection,
};
use retune_core::model::SourceId;
use std::sync::{Arc, Mutex, OnceLock};

/// The source index is immutable and pinned to this lookup. Displayed
/// positions stay in source coordinates all the way to playback.
pub(crate) struct LibraryPlan {
    revision: u64,
    source: Arc<OnceLock<Option<retune_core::browse::BrowseIndex>>>,
    order: Option<Vec<usize>>,
}

impl LibraryPlan {
    #[cfg(test)]
    pub(crate) fn shares_source(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
    }
    #[cfg(test)]
    pub(crate) fn uses_source_order(&self) -> bool {
        self.order.is_none()
    }
    fn index(&self) -> &retune_core::browse::BrowseIndex {
        self.source
            .get()
            .and_then(Option::as_ref)
            .expect("plan pins a populated navigation index")
    }
    pub(crate) fn len(&self) -> usize {
        self.order
            .as_ref()
            .map_or_else(|| self.index().source_len(), Vec::len)
    }
    pub(crate) fn source_row(&self, row: usize) -> Option<usize> {
        match &self.order {
            Some(order) => order.get(row).copied(),
            None => (row < self.len()).then_some(row),
        }
    }
    pub(crate) fn position(&self, row: usize) -> Option<usize> {
        self.index().storage_position(self.source_row(row)?)
    }
    pub(crate) fn queue(&self) -> LibraryQueue {
        Self::playback(self.revision, self.order.clone())
    }
    /// The grouped browser retains original display positions. Translate
    /// only the visible subset, avoiding a copy of the full display order.
    pub(crate) fn selected_queue(&self, visible: &[usize]) -> LibraryQueue {
        if visible.len() == self.len() {
            return self.queue();
        }
        let order = visible
            .iter()
            .map(|&i| self.source_row(i).expect("visible display row"))
            .collect();
        Self::playback(self.revision, Some(order))
    }

    pub(crate) fn into_queue(self) -> LibraryQueue {
        Self::playback(self.revision, self.order)
    }
    fn playback(revision: u64, order: Option<Vec<usize>>) -> LibraryQueue {
        LibraryQueue {
            revision,
            order: order.map_or(LibraryOrder::Source, LibraryOrder::Positions),
        }
    }
}

/// Share one instance across navigation, playlist reads and playback so all
/// three interpret revision handles in the same namespace.
#[derive(Default)]
pub struct Application {
    session: Arc<Mutex<BrowseSession>>,
    history: Mutex<NavigationHistory>,
}

/// The default asks for all music, in the library's own order.
pub struct BrowseRequest {
    pub source: SourceId,
    pub query: Option<String>,
    pub known_revision: Option<u64>,
    pub known_stats: Option<u64>,
    pub sort: TrackSort,
}

impl Default for BrowseRequest {
    fn default() -> Self {
        Self {
            source: SourceId::Music,
            query: None,
            known_revision: None,
            known_stats: None,
            sort: TrackSort::default(),
        }
    }
}

pub enum NavigationTarget {
    Explicit(SelectionDto),
    Saved(u64),
}

/// The host can retry with explicit filters if a saved handle was displaced.
#[derive(Debug, PartialEq, Eq)]
pub struct HistoryMiss;

/// Reserved before commands become available. Running this job later cannot
/// change the active source or overwrite a newer revision.
pub struct InitialMusic {
    snapshot: BrowseSnapshot,
    indexes: BrowseIndexes,
    session: Arc<Mutex<BrowseSession>>,
    sort: TrackSort,
}

impl InitialMusic {
    /// The library revision this view was reserved for.
    pub fn metadata(&self) -> u64 {
        self.snapshot.metadata
    }

    /// The sorting this view was prepared with.
    pub fn sort(&self) -> TrackSort {
        self.sort
    }

    pub fn project(&self) -> BrowseReply<BrowseView<'_>> {
        let mut navigation = LibraryNavigation::new(SourceId::Music, SelectionDto::default(), None);
        navigation.sort = self.sort;
        let reply = navigation.project(&self.snapshot, &self.session, None, None);
        let Projection::Browse(view) = reply.view else {
            unreachable!("a first view always has its rows");
        };
        BrowseReply {
            view,
            display: reply.display,
            ignore_leading_the: reply.ignore_leading_the,
            stats_revision: reply.stats_revision,
            selection_reset: None,
            history_revision: None,
            track_selection: None,
            play_updates: None,
            overlay: None,
        }
    }

    /// Prepare the text columns, so that the first click on one is quick.
    pub fn prepare_sorting(&self) {
        self.indexes
            .ranks
            .prepare(self.snapshot.library(), self.sort.ignore_leading_the);
    }
}

impl Application {
    pub(crate) fn release_browse_caches(&self) {
        crate::browse::release_caches(&self.session);
    }

    pub fn with_initial_music(snapshot: BrowseSnapshot, sort: TrackSort) -> (Self, InitialMusic) {
        let mut session = BrowseSession::default();
        session.version_for(&snapshot, SourceId::Music);
        let indexes = session.indexes().clone();
        let session = Arc::new(Mutex::new(session));
        (
            Self {
                session: Arc::clone(&session),
                history: Mutex::default(),
            },
            InitialMusic {
                snapshot,
                indexes,
                session,
                sort: sort.canonical(),
            },
        )
    }

    /// A one-off lookup must neither repair filters nor replace saved navigation.
    pub fn inspect<'a>(
        &self,
        snapshot: &'a BrowseSnapshot,
        request: BrowseRequest,
        filters: SelectionDto,
    ) -> BrowseReply<Projection<'a>> {
        project_browse(snapshot, &self.session, filters, request)
    }

    pub fn navigate<'a>(
        &self,
        snapshot: &'a BrowseSnapshot,
        request: BrowseRequest,
        target: NavigationTarget,
        selection: Option<TrackSelection>,
        known_order: Option<u64>,
    ) -> Result<BrowseReply<Projection<'a>>, HistoryMiss> {
        let history = || {
            self.history
                .lock()
                .unwrap_or_else(|error| error.into_inner())
        };
        let mut navigation = match target {
            NavigationTarget::Explicit(filters) => {
                LibraryNavigation::new(request.source, filters, request.query)
            }
            NavigationTarget::Saved(token) => history()
                .restore(request.source, token, request.query)
                .ok_or(HistoryMiss)?,
        };
        navigation.sort = request.sort;
        navigation.known_order = known_order;
        let mut reply = navigation.project(
            snapshot,
            &self.session,
            request.known_revision,
            request.known_stats,
        );
        reply.history_revision = history().remember(&navigation);
        if let Some(selection) = selection {
            reply.reconcile_tracks(selection);
        }
        Ok(reply)
    }

    pub(crate) fn library_plan(
        &self,
        snapshot: &BrowseSnapshot,
        request: BrowseRequest,
        filters: SelectionDto,
        keep: Option<&dyn Fn(&TrackView<'_>) -> bool>,
    ) -> Result<LibraryPlan, UserMessage> {
        let source = request.source;
        let (revision, indexes) = {
            let mut session = self.session.lock().expect("browse revision mutex poisoned");
            let revision = session.version_for(snapshot, source);
            (revision, session.indexes().clone())
        };
        let library = snapshot.library();
        let index =
            navigation_index(&indexes, library, source).ok_or(MessageCode::LibraryChanged)?;
        let everything = filters.cat.is_empty()
            && filters.art.is_empty()
            && filters.alb.is_empty()
            && request
                .query
                .as_deref()
                .unwrap_or_default()
                .trim()
                .is_empty();
        if everything {
            // A full-source sort already returns source rows. Stay in those
            // coordinates through the optional activity filter and playback.
            let position = |row| index.storage_position(row).expect("row of this source");
            let ordered = request.sort.needed().map(|sort| {
                indexes.ranks.order_library(
                    library,
                    (0..index.source_len()).map(position),
                    sort,
                    &retune_core::browse::Selection::default(),
                )
            });
            let order = if ordered.is_none() && keep.is_none() {
                None
            } else {
                let row = |i| ordered.as_ref().map_or(i, |order| order[i] as usize);
                let accepted = |&i: &usize| {
                    keep.is_none_or(|keep| {
                        let track = &library.tracks()[position(i)];
                        keep(&TrackView::from_track(
                            track,
                            library.effective_rating(track),
                        ))
                    })
                };
                Some((0..index.source_len()).map(row).filter(accepted).collect())
            };
            return Ok(LibraryPlan {
                revision,
                source: indexes.navigation,
                order,
            });
        }
        let reply = self.inspect(snapshot, request, filters);
        let Projection::Browse(BrowseView {
            tracks: BrowseTracks::Tracks(tracks),
            ..
        }) = &reply.view
        else {
            return Err(MessageCode::LibraryChanged.into());
        };
        let rows: std::collections::HashMap<u64, usize> = (0..index.source_len())
            .filter_map(|row| {
                let position = index.storage_position(row)?;
                Some((library.tracks()[position].id.0, row))
            })
            .collect();
        let row = |id: u64| rows.get(&id).copied();
        let order: Vec<_> = match keep {
            Some(keep) => tracks
                .iter()
                .filter(|track| keep(track))
                .filter_map(|track| row(track.id))
                .collect(),
            None => tracks.ids().filter_map(row).collect(),
        };
        Ok(LibraryPlan {
            revision,
            source: indexes.navigation,
            order: Some(order),
        })
    }

    pub fn plan_playlist(
        &self,
        id: &str,
        playlist: &PlaylistSnapshot,
        snapshot: &BrowseSnapshot,
        known: Option<&str>,
        catalog: Option<(u64, u64)>,
    ) -> (String, RowPlan) {
        plan_rows(id, playlist, snapshot, known, catalog, |revision, _| {
            self.session
                .lock()
                .expect("browse revision mutex poisoned")
                .catalog_source(revision, snapshot)
        })
    }

    /// Capture both handles under one lock at click time. The returned job
    /// can validate and build the queue on a host worker without a lock.
    pub fn pin_library_queue(
        &self,
        snapshot: BrowseSnapshot,
        queue: LibraryQueue,
        start: Option<usize>,
    ) -> Result<
        impl FnOnce() -> Result<(QueueTracks, usize), UserMessage> + Send + 'static,
        UserMessage,
    > {
        let session = self.session.lock().expect("browse revision mutex poisoned");
        let slot = session.playback_index(queue.revision, &snapshot)?;
        let display = match &queue.order {
            LibraryOrder::Display(token) => session.pinned_order(queue.revision, *token),
            _ => None,
        };
        Ok(move || {
            let index = slot
                .get()
                .and_then(Option::as_ref)
                .ok_or(MessageCode::LibraryChanged)?;
            let (positions, start) = resolve_library_display(
                queue.order,
                start,
                snapshot.library(),
                index,
                display.as_ref(),
            )?;
            Ok((
                QueueTracks::indexed(snapshot.shared_library(), positions)?,
                start,
            ))
        })
    }
}
