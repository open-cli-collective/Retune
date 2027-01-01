//! Deciding what the Last.fm importer does with each batch. Every change is
//! announced, so other views of the importer refresh.
mod activity;
use super::{AppEvent, Services};
use crate::lastfm::{
    importer::{
        AcceptAllSummary, CollectionAlbumCandidate, CountMode, ImportMatchSelection,
        ImportPageView, ImportQueuePage, ImportStateView, ReviewAction, ReviewBatchKey,
    },
    review::{
        DetailIntent, QueueRequest, QueueWindow, ReviewControls, ReviewEdits,
        LASTFM_QUEUE_PAGE_LIMIT,
    },
};
use crate::message::{MessageCode, UserMessage};
pub(super) use activity::ReviewActivity;

use crate::spotify_provider::SearchAlbum;

pub(crate) fn validate_queue_view(view: &QueueRequest) -> Result<(), UserMessage> {
    match view {
        QueueRequest::Open { query, .. }
        | QueueRequest::Focus { query, .. }
        | QueueRequest::Filter { query, .. }
            if query.len() > 1024 || query.split_whitespace().nth(32).is_some() =>
        {
            Err(MessageCode::TextTooLong
                .saying("Last.fm filters support up to 1024 bytes and 32 words."))
        }
        QueueRequest::Open { states, .. }
        | QueueRequest::Focus { states, .. }
        | QueueRequest::Filter { states, .. }
            if states.as_ref().is_some_and(|words| words.longest() > 1024) =>
        {
            Err(MessageCode::TextTooLong.into())
        }
        QueueRequest::Rows { pages, .. } if pages.len() > LASTFM_QUEUE_PAGE_LIMIT => {
            Err("Invalid Last.fm queue window.".into())
        }
        _ => Ok(()),
    }
}

/// A durable decision and its optional replacement navigation snapshot.
/// Missing navigation calls for a fresh read, never another write.
#[derive(serde::Serialize, schemars::JsonSchema)]
pub struct ReviewUpdate {
    pub revision: u64,
    pub state: ImportStateView,
    pub queue: Option<QueueWindow>,
}

/// Validate the follow-up before dispatching any destructive work.
struct ReviewController {
    view: QueueRequest,
}

impl ReviewController {
    fn new(view: QueueRequest) -> Result<Self, UserMessage> {
        validate_queue_view(&view)?;
        if !matches!(view, QueueRequest::Open { .. }) {
            return Err(MessageCode::ImportQueueExpired.into());
        }
        Ok(Self { view })
    }

    async fn commit(
        self,
        services: &Services,
        key: ReviewBatchKey,
        action: ReviewAction,
    ) -> Result<ReviewUpdate, UserMessage> {
        let turn = std::sync::Arc::new(services.review_activity.begin());
        let importer = services.importer();
        let publication = turn.clone();
        let events = services.events.clone();
        let (mut state, revision) = importer
            .review(key, action, move |sweep| {
                if sweep {
                    let _ = events(AppEvent::ImportChanged);
                    return 0;
                }
                let revision = publication.committed();
                let _ = events(AppEvent::ImportReviewCommitted { revision });
                revision
            })
            .await?;
        // Publication is independent of the completed mutation. An expired
        // session, lost account or failed read must never invite a second save.
        let queue = if turn.current() {
            importer
                .review_window(self.view, &mut state)
                .await
                .unwrap_or_default()
                .filter(|_| turn.current())
        } else {
            None
        };
        Ok(ReviewUpdate {
            revision,
            state,
            queue,
        })
    }
}

#[test]
fn review_controller_checks_the_follow_up_before_committing() {
    use crate::api::ImportQueueSort;
    let open = |query| QueueRequest::Open {
        base: Some(1),
        sort: ImportQueueSort::Plays,
        selected: Some(2),
        states: None,
        query,
        archived: false,
    };
    assert!(ReviewController::new(open(String::new())).is_ok());
    assert!(ReviewController::new(open("x".repeat(1025))).is_err());
    assert!(ReviewController::new(QueueRequest::Rows {
        revision: 1,
        pages: vec![2]
    })
    .is_err());
}

type Page = Result<Option<ImportPageView>, UserMessage>;

impl Services {
    /// A Spotify search can start or end a pause, which the sync status shows.
    fn searched(&self, network_search: bool) {
        if network_search {
            let _ = self.emit(AppEvent::SyncStatusChanged);
        }
    }

    pub async fn import_state(&self) -> Result<ImportStateView, UserMessage> {
        self.importer().state(crate::unix_now()).await
    }

    pub async fn import_queue(
        &self,
        cursor: usize,
        limit: usize,
    ) -> Result<ImportQueuePage, UserMessage> {
        if limit == 0 || limit > LASTFM_QUEUE_PAGE_LIMIT {
            return Err(format!(
                "Last.fm import queue limit must be between 1 and {LASTFM_QUEUE_PAGE_LIMIT}."
            )
            .into());
        }
        self.importer().queue(cursor, limit).await
    }

    /// `None` when there is nothing to open. A revision that has expired fails
    /// with `ImportQueueExpired`.
    pub async fn import_queue_window(
        &self,
        request: QueueRequest,
    ) -> Result<Option<QueueWindow>, UserMessage> {
        validate_queue_view(&request)?;
        let opening = matches!(request, QueueRequest::Open { .. });
        match self.importer().queue_view(request).await? {
            None if !opening => Err(MessageCode::ImportQueueExpired.into()),
            window => Ok(window),
        }
    }

    /// `prepare_only` finds matches ahead of time and returns no page.
    pub async fn import_page(&self, key: ReviewBatchKey, prepare_only: bool) -> Page {
        let cases = self.importer();
        let (page, changed, network_search) = if prepare_only {
            cases.detail(key, DetailIntent::Prepare).await?
        } else {
            cases.page(key).await?
        };
        if changed || network_search {
            self.import_changed();
        }
        self.searched(network_search);
        Ok(page)
    }

    /// Refresh the editor without an extra read or publishing its private inputs.
    pub async fn resume_import_page(
        &self,
        key: ReviewBatchKey,
        prepare_only: bool,
        edits: Option<ReviewEdits>,
    ) -> Page {
        let mut page = self.import_page(key, prepare_only).await?;
        if let (Some(page), Some(edits)) = (&mut page, edits) {
            page.resume_edits(edits);
        }
        Ok(page)
    }

    pub async fn combine_import_batches(&self, batch_ids: &[u32]) -> Page {
        let page = self.importer().combine_batches(batch_ids).await?;
        self.import_changed();
        Ok(page)
    }

    pub async fn rename_import_batch(
        &self,
        key: ReviewBatchKey,
        name: &str,
    ) -> Result<(), UserMessage> {
        self.importer().rename_batch(key, name).await?;
        self.import_changed();
        Ok(())
    }

    /// Save once and reconcile the caller's queue in the same round trip.
    pub async fn commit_import_review(
        &self,
        key: ReviewBatchKey,
        action: ReviewAction,
        view: QueueRequest,
    ) -> Result<ReviewUpdate, UserMessage> {
        ReviewController::new(view)?.commit(self, key, action).await
    }

    pub async fn review_import_batch(
        &self,
        key: ReviewBatchKey,
        action: ReviewAction,
    ) -> Result<ImportStateView, UserMessage> {
        let _turn = self.review_activity.begin();
        let events = self.events.clone();
        let (view, ()) = self
            .importer()
            .review(key, action, move |_| {
                let _guard = &_turn;
                let _ = events(AppEvent::ImportChanged);
            })
            .await?;
        Ok(view)
    }

    pub async fn set_import_options(
        &self,
        key: ReviewBatchKey,
        options: ReviewControls,
    ) -> Result<(), UserMessage> {
        self.importer().options(key, options).await?;
        self.import_changed();
        Ok(())
    }

    pub async fn set_import_count_mode(
        &self,
        target_uri: &str,
        mode: CountMode,
    ) -> Result<ImportStateView, UserMessage> {
        let view = self.importer().count_mode(target_uri, mode).await?;
        self.import_changed();
        Ok(view)
    }

    pub async fn show_import_search_terms(
        &self,
        show: bool,
    ) -> Result<ImportStateView, UserMessage> {
        let view = self.importer().search_terms(show).await?;
        self.import_changed();
        Ok(view)
    }

    pub async fn select_import_matches(
        &self,
        batch_id: u32,
        selections: Vec<ImportMatchSelection>,
    ) -> Page {
        self.review_editor(None)
            .select_import_matches(batch_id, selections)
            .await
    }

    pub async fn search_import_albums(
        &self,
        batch_id: u32,
        artist: &str,
        query: &str,
    ) -> Result<Vec<CollectionAlbumCandidate>, UserMessage> {
        let (albums, network_search) = self
            .importer()
            .search_collection_albums(batch_id, artist, query)
            .await?;
        if network_search {
            self.import_changed();
        }
        self.searched(network_search);
        Ok(albums)
    }

    /// Shows how an album would match, or with `add` keeps it as a match.
    pub async fn try_import_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        add: bool,
    ) -> Page {
        self.review_editor(None)
            .try_import_album(batch_id, artist, uri, add)
            .await
    }

    pub async fn remove_import_album(&self, batch_id: u32, artist: &str, uri: &str) -> Page {
        self.review_editor(None)
            .remove_import_album(batch_id, artist, uri)
            .await
    }

    pub async fn set_import_album_included(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        included: bool,
    ) -> Page {
        self.review_editor(None)
            .set_import_album_included(batch_id, artist, uri, included)
            .await
    }

    pub async fn change_import_track(&self, batch_id: u32, id: &str, query: &str) -> Page {
        self.review_editor(None)
            .change_import_track(batch_id, id, query)
            .await
    }

    /// `preview` gets the albums found before they are matched.
    pub async fn change_import_album(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
        preview: impl FnOnce(&[SearchAlbum]) + Send,
    ) -> Page {
        self.review_editor(None)
            .change_import_album(batch_id, id, query, preview)
            .await
    }

    /// Matches one artist's batch against several albums at once.
    pub async fn activate_import_collection(&self, key: ReviewBatchKey) -> Page {
        self.review_editor(None)
            .activate_import_collection(key)
            .await
    }

    /// Counts what `accept_all_imports` would queue.
    pub async fn prepare_accept_all(&self) -> Result<AcceptAllSummary, UserMessage> {
        let (summary, changed, network_search) = self.importer().prepare_accept_all().await?;
        if changed || network_search {
            self.import_changed();
        }
        self.searched(network_search);
        Ok(summary)
    }
}

/// Only commands that return an authoritative replacement detail go through
/// this handle. The origin is a routing hint, never an account or permission.
pub struct ReviewEditor<'a> {
    services: &'a Services,
    origin: Option<&'a str>,
}

impl Services {
    pub fn review_editor<'a>(&'a self, origin: Option<&'a str>) -> ReviewEditor<'a> {
        ReviewEditor {
            services: self,
            origin,
        }
    }
}

fn detail_event(origin: Option<&str>, batch: Option<u32>) -> AppEvent {
    match (origin, batch) {
        (Some(editor), Some(batch_id)) if !editor.is_empty() => AppEvent::ImportDetailReturned {
            editor: editor.into(),
            batch_id,
        },
        _ => AppEvent::ImportChanged,
    }
}

impl ReviewEditor<'_> {
    fn publish(&self, page: Option<ImportPageView>) -> Page {
        let _ = self
            .services
            .emit(detail_event(self.origin, page.as_ref().map(|p| p.batch_id)));
        Ok(page)
    }

    pub async fn select_import_matches(
        &self,
        batch_id: u32,
        selections: Vec<ImportMatchSelection>,
    ) -> Page {
        let page = self
            .services
            .importer()
            .select_matches(batch_id, selections)
            .await?;
        self.publish(page)
    }

    pub async fn try_import_album(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        add: bool,
    ) -> Page {
        let page = self
            .services
            .importer()
            .preview_or_add_collection_album(batch_id, artist, uri, add)
            .await?;
        self.publish(page)
    }

    pub async fn remove_import_album(&self, batch_id: u32, artist: &str, uri: &str) -> Page {
        let page = self
            .services
            .importer()
            .remove_collection_album(batch_id, artist, uri)
            .await?;
        self.publish(page)
    }

    pub async fn set_import_album_included(
        &self,
        batch_id: u32,
        artist: &str,
        uri: &str,
        included: bool,
    ) -> Page {
        let page = self
            .services
            .importer()
            .set_collection_album_import(batch_id, artist, uri, included)
            .await?;
        self.publish(page)
    }

    pub async fn change_import_track(&self, batch_id: u32, id: &str, query: &str) -> Page {
        let (page, network_search) = self
            .services
            .importer()
            .change_track(batch_id, id, query)
            .await?;
        self.services.searched(network_search);
        self.publish(page)
    }

    pub async fn change_import_album(
        &self,
        batch_id: u32,
        id: &str,
        query: &str,
        preview: impl FnOnce(&[SearchAlbum]) + Send,
    ) -> Page {
        let (page, network_search) = self
            .services
            .importer()
            .change_album(batch_id, id, query, preview)
            .await?;
        self.services.searched(network_search);
        self.publish(page)
    }

    pub async fn activate_import_collection(&self, key: ReviewBatchKey) -> Page {
        let page = self.services.importer().activate_collection(key).await?;
        self.publish(page)
    }
}

#[test]
fn only_an_addressed_detail_can_replace_a_read() {
    assert!(
        matches!(detail_event(Some("editor"),Some(7)),AppEvent::ImportDetailReturned{editor,batch_id:7} if editor=="editor")
    );
    for (origin, page) in [(None, Some(7)), (Some(""), Some(7)), (Some("editor"), None)] {
        assert!(matches!(
            detail_event(origin, page),
            AppEvent::ImportChanged
        ));
    }
}
