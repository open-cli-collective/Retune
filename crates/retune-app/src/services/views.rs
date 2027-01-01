//! The library as a window reads it: JSON that names only what changed since
//! the window last looked.
use super::Services;
use crate::{
    library::BrowseSnapshot,
    library_view::SelectionDto,
    message::UserMessage,
    suggestions::{genre_values, MetadataValues},
    track_edits::validate_metadata,
    track_order::TrackSort,
    track_selection::TrackSelection,
    BrowseRequest, InitialMusic, NavigationTarget,
};
use retune_core::model::SourceId;
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

/// The first screen, prepared while the window is still loading.
pub(crate) enum FirstView {
    Reserved(InitialMusic),
    Prepared {
        metadata: u64,
        sort: TrackSort,
        json: JoinHandle<serde_json::Result<String>>,
    },
}

impl FirstView {
    pub(crate) fn prepare(self) -> Self {
        let Self::Reserved(music) = self else {
            return self;
        };
        Self::Prepared {
            metadata: music.metadata(),
            sort: music.sort(),
            json: crate::tasks::spawn_blocking(move || {
                let json = serde_json::to_string(&music.project());
                crate::tasks::spawn_blocking(move || music.prepare_sorting());
                json
            }),
        }
    }

    // The first browse consumes the worker, even if it needs a different view.
    pub(crate) fn take(
        first: &Mutex<Option<Self>>,
        snapshot: &BrowseSnapshot,
        source: SourceId,
        sel: &SelectionDto,
        query: Option<&str>,
        wanted: TrackSort,
    ) -> Option<JoinHandle<serde_json::Result<String>>> {
        let first = first.lock().expect("first view mutex poisoned").take()?;
        let Self::Prepared {
            metadata,
            sort,
            json,
        } = first
        else {
            return None;
        };
        (source == SourceId::Music
            && snapshot.metadata == metadata
            && snapshot.stats == 0
            && wanted.canonical() == sort
            && sel.cat.is_empty()
            && sel.art.is_empty()
            && sel.alb.is_empty()
            && query.unwrap_or_default().is_empty())
        .then_some(json)
    }
}

pub(crate) fn validate_browse_input(
    sel: &SelectionDto,
    query: Option<&str>,
) -> Result<(), UserMessage> {
    for (label, values) in [
        ("Genre selection", sel.cat.as_slice()),
        ("Artist selection", sel.art.as_slice()),
        ("Album selection", sel.alb.as_slice()),
    ] {
        values
            .iter()
            .try_for_each(|value| validate_metadata(label, value))?;
    }
    if let Some(query) = query {
        validate_metadata("Search query", query)?;
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum BrowseSelection {
    Explicit(SelectionDto),
    Saved(u64),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum NavigationRequest {
    Enabled(bool),
    Refresh(TrackSelection),
}

/// The client's copy of the library, and how it wants rows sorted.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownView {
    /// Unknown until the window has read the settings.
    pub sort: Option<TrackSort>,
    pub known_revision: Option<u64>,
    pub known_stats: Option<u64>,
    pub known_order: Option<u64>,
}

impl Services {
    /// Call on memory pressure or when no window needs the startup snapshot.
    /// Search and text ranks rebuild on demand. Playback handles stay valid.
    pub fn release_browse_caches(&self) {
        let first = self
            .first_view
            .lock()
            .expect("first view mutex poisoned")
            .take();
        drop(first);
        self.application.release_browse_caches();
    }

    /// Starts on the unfiltered music view, for a frontend whose first
    /// `window_view` asks for it.
    pub fn prepare_first_view(&self) {
        let mut first = self.first_view.lock().expect("first view mutex poisoned");
        *first = first.take().map(FirstView::prepare);
    }

    /// Always library order without a sort, or the saved sort when navigating.
    pub async fn window_view(
        self: &Arc<Self>,
        source: SourceId,
        sel: BrowseSelection,
        query: Option<String>,
        view: Option<KnownView>,
        navigate: Option<NavigationRequest>,
    ) -> Result<String, UserMessage> {
        let KnownView {
            sort,
            known_revision,
            known_stats,
            known_order,
        } = view.unwrap_or_default();
        let (navigate, tracks) = match navigate {
            Some(NavigationRequest::Refresh(selection)) => (true, Some(selection)),
            Some(NavigationRequest::Enabled(value)) => (value, None),
            None => (false, None),
        };
        let sort = sort.unwrap_or_else(|| {
            if navigate {
                TrackSort::saved(&self.settings.shared())
            } else {
                TrackSort::default()
            }
        });
        if tracks
            .as_ref()
            .is_some_and(|selection| selection.ids.len() > 256)
        {
            return Err("Too many selected rows for refresh".into());
        }
        let explicit = match &sel {
            BrowseSelection::Explicit(value) => Some(value),
            BrowseSelection::Saved(_) if navigate => None,
            BrowseSelection::Saved(_) => return Err("Expected explicit filters".into()),
        };
        validate_browse_input(
            explicit.unwrap_or(&SelectionDto::default()),
            query.as_deref(),
        )?;
        let snapshot = self.library.browse_snapshot(known_stats);
        let first = explicit.and_then(|value| {
            FirstView::take(
                &self.first_view,
                &snapshot,
                source,
                value,
                query.as_deref(),
                sort,
            )
        });
        if let Some(worker) = first {
            if let (None, Ok(Ok(json))) = (&tracks, worker.await) {
                return Ok(json);
            }
        }
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || {
            let application = &services.application;
            let request = BrowseRequest {
                source,
                query,
                known_revision,
                known_stats,
                sort,
            };
            let target = match (navigate, sel) {
                (false, BrowseSelection::Explicit(filters)) => {
                    let reply = application.inspect(&snapshot, request, filters);
                    return serde_json::to_string(&reply).map_err(|error| error.to_string());
                }
                (false, BrowseSelection::Saved(_)) => {
                    return Err("Expected explicit filters".into())
                }
                (true, BrowseSelection::Explicit(filters)) => NavigationTarget::Explicit(filters),
                (true, BrowseSelection::Saved(token)) => NavigationTarget::Saved(token),
            };
            match application.navigate(&snapshot, request, target, tracks, known_order) {
                Ok(reply) => serde_json::to_string(&reply).map_err(|error| error.to_string()),
                Err(_) => Ok(r#"{"historyMiss":true}"#.into()),
            }
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(Into::into)
    }

    /// The names already in use, for completion. `None` if `known` is current.
    pub async fn metadata_values(
        &self,
        known: Option<u64>,
    ) -> Result<Option<MetadataValues>, UserMessage> {
        let snapshot = self.library.browse_snapshot(None);
        if known == Some(snapshot.metadata) {
            return Ok(None);
        }
        crate::tasks::spawn_blocking(move || snapshot.metadata_values(known))
            .await
            .map_err(|error| error.to_string())
            .map_err(Into::into)
    }

    pub async fn genres(&self) -> Result<Vec<String>, UserMessage> {
        let library = self.library.read_snapshot();
        crate::tasks::spawn_blocking(move || genre_values(&library))
            .await
            .map_err(|error| error.to_string())
            .map_err(Into::into)
    }
}
