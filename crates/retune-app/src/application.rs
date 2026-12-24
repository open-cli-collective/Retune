//! Host-independent commands over pinned library and playlist snapshots.
//! Hosts choose when to schedule work and whether to serialize the reply.
use crate::{
    browse::{BrowseIndexes, BrowseSession},
    library::BrowseSnapshot,
    library_view::{
        browse_view, project_browse, BrowseReply, BrowseView, LibraryNavigation, NavigationHistory,
        Projection, SelectionDto,
    },
    playback::QueueTracks,
    playback_resources::{resolve_library_display, LibraryOrder, LibraryQueue},
    playlists::{plan_rows, PlaylistSnapshot, RowPlan},
    track_selection::TrackSelection,
};
use retune_core::model::SourceId;
use std::sync::Mutex;

/// Share one instance across navigation, playlist reads and playback so all
/// three interpret revision handles in the same namespace.
#[derive(Default)]
pub struct Application {
    session: Mutex<BrowseSession>,
    history: Mutex<NavigationHistory>,
}

pub struct BrowseRequest {
    pub source: SourceId,
    pub query: Option<String>,
    pub known_revision: Option<u64>,
    pub known_stats: Option<u64>,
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
    revision: u64,
    indexes: BrowseIndexes,
}

impl InitialMusic {
    /// The library revision this view was reserved for.
    pub fn metadata(&self) -> u64 {
        self.snapshot.metadata
    }

    pub fn project(&self) -> BrowseReply<BrowseView<'_>> {
        BrowseReply {
            view: browse_view(
                self.snapshot.library(),
                SourceId::Music,
                SelectionDto::default(),
                None,
                self.revision,
                None,
                Some(&self.indexes),
            ),
            stats_revision: self.snapshot.stats,
            selection_reset: None,
            history_revision: None,
            track_selection: None,
            play_updates: None,
            overlay: None,
        }
    }
}

impl Application {
    pub fn with_initial_music(snapshot: BrowseSnapshot) -> (Self, InitialMusic) {
        let mut session = BrowseSession::default();
        let revision = session.version_for(&snapshot, SourceId::Music);
        let indexes = session.indexes().clone();
        (
            Self {
                session: Mutex::new(session),
                history: Mutex::default(),
            },
            InitialMusic {
                snapshot,
                revision,
                indexes,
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
        project_browse(
            snapshot,
            &self.session,
            request.source,
            filters,
            request.query,
            request.known_revision,
            request.known_stats,
        )
    }

    pub fn navigate<'a>(
        &self,
        snapshot: &'a BrowseSnapshot,
        request: BrowseRequest,
        target: NavigationTarget,
        selection: Option<TrackSelection>,
        display_revision: Option<u64>,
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
        navigation.display_revision = display_revision;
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

    pub fn set_display_order(
        &self,
        revision: u64,
        stats: Option<u64>,
        positions: Vec<u32>,
    ) -> Option<u64> {
        self.session
            .lock()
            .expect("browse revision mutex poisoned")
            .set_display_order(revision, stats, positions)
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
    ) -> Result<impl FnOnce() -> Result<(QueueTracks, usize), String> + Send + 'static, String>
    {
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
                .ok_or("Library view unavailable.")?;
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
