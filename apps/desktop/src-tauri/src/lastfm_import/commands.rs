use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use retune_app::api::{
    AcceptAllSummary, CollectionAlbumCandidate, CountMode, ImportApplyFinished, ImportDefaults,
    ImportMatchSelection, ImportPageView, ImportQueuePage, ImportQueueRequest, ImportQueueWindow,
    ImportStateView, ReviewAction, ReviewBatchKey, ReviewControls, ReviewEdits, ReviewReceipt,
    ReviewTarget, ReviewUpdate, SyncStatus, UserMessage, LASTFM_QUEUE_PAGE_LIMIT,
};

const IMPORT_WINDOWS: [&str; 2] = ["main", "lastfm-importer"];

fn emit_to_import_windows<T: Clone + Serialize>(
    app: &tauri::AppHandle,
    event: &str,
    payload: T,
) -> Result<(), String> {
    for label in IMPORT_WINDOWS {
        if app.get_webview_window(label).is_some() {
            app.emit_to(label, event, payload.clone())
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn emit_review_commit(app: &tauri::AppHandle, revision: u64) -> Result<(), String> {
    notify_review_windows(app, |_| serde_json::json!({ "revision": revision }))
}

pub(crate) fn emit_import_invalidated(
    app: &tauri::AppHandle,
    reply: Option<(&str, u32)>,
) -> Result<(), String> {
    notify_review_windows(app, |label| {
        reply
            .filter(|(origin, _)| *origin == label)
            .map(|(_, id)| id)
    })
}

fn notify_review_windows<T: Serialize + Clone>(
    app: &tauri::AppHandle,
    payload: impl Fn(&str) -> T,
) -> Result<(), String> {
    for label in ["preferences", "main", "lastfm-importer"] {
        if app.get_webview_window(label).is_some() {
            app.emit_to(label, "lastfm-import-changed", payload(label))
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

pub(crate) fn emit_apply_finished(
    app: &tauri::AppHandle,
    payload: ImportApplyFinished,
) -> Result<(), String> {
    emit_to_import_windows(app, "lastfm-import-apply-finished", payload)
}

#[tauri::command]
pub(crate) async fn lastfm_sync_status(app: tauri::AppHandle) -> SyncStatus {
    app.state::<crate::AppState>()
        .services
        .play_sync_status()
        .await
}

#[tauri::command]
pub(crate) async fn sync_lastfm_plays(
    app: tauri::AppHandle,
) -> Result<ImportStateView, UserMessage> {
    app.state::<crate::AppState>().services.sync_plays().await
}

pub(crate) fn build_importer_window(
    app: &tauri::AppHandle,
    language: Option<&str>,
) -> tauri::Result<tauri::WebviewWindow> {
    let window =
        WebviewWindowBuilder::new(app, "lastfm-importer", WebviewUrl::App("index.html".into()))
            .title(text!("title-importer"))
            .inner_size(1320.0, 840.0)
            .resizable(true);
    crate::language::tell(window, language).build()
}

#[tauri::command]
pub(crate) async fn open_lastfm_importer(app: tauri::AppHandle) -> Result<(), UserMessage> {
    let services = std::sync::Arc::clone(&app.state::<crate::AppState>().services);
    services.set_importer_open(true);
    if let Some(window) = app.get_webview_window("lastfm-importer") {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let result = build_importer_window(&app, services.settings().language.as_deref());
    if result.is_err() && app.get_webview_window("lastfm-importer").is_none() {
        services.set_importer_open(false);
    }
    result.map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn lastfm_import_state(
    app: tauri::AppHandle,
) -> Result<ImportStateView, UserMessage> {
    app.state::<crate::AppState>().services.import_state().await
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum QueueResponse {
    Window(ImportQueueWindow),
    Page(ImportQueuePage),
}

#[tauri::command]
pub(crate) async fn lastfm_import_queue(
    app: tauri::AppHandle,
    cursor: Option<usize>,
    limit: Option<usize>,
    view: Option<ImportQueueRequest>,
) -> Result<QueueResponse, UserMessage> {
    let cursor = cursor.unwrap_or_default();
    let limit = limit.unwrap_or(LASTFM_QUEUE_PAGE_LIMIT);
    let state = app.state::<crate::AppState>();
    if let Some(request) = view {
        if let Some(window) = state.services.import_queue_window(request).await? {
            return Ok(QueueResponse::Window(window));
        }
    }
    state
        .services
        .import_queue(cursor, limit)
        .await
        .map(QueueResponse::Page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_page(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    prepare_only: Option<bool>,
    edits: Option<ReviewEdits>,
) -> Result<Option<ImportPageView>, UserMessage> {
    let state = app.state::<crate::AppState>();
    let key = ReviewBatchKey {
        batch_id,
        artist,
        album,
    };
    state
        .services
        .resume_import_page(key, prepare_only.unwrap_or(false), edits)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_combine_batches(
    app: tauri::AppHandle,
    batch_ids: Vec<u32>,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .combine_import_batches(&batch_ids)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_rename_batch(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    name: String,
) -> Result<(), UserMessage> {
    app.state::<crate::AppState>()
        .services
        .rename_import_batch(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            &name,
        )
        .await
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum ReviewResponse {
    State(Box<ImportStateView>),
    Update(Box<ReviewUpdate>),
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_review(
    app: tauri::AppHandle,
    batch_id: u32,
    action: ReviewAction,
    artist: String,
    album: String,
    view: Option<ImportQueueRequest>,
) -> Result<ReviewResponse, UserMessage> {
    let state = app.state::<crate::AppState>();
    let key = ReviewBatchKey {
        batch_id,
        artist,
        album,
    };
    if let Some(view) = view {
        let update = state
            .services
            .commit_import_review(key, action, view)
            .await?;
        Ok(ReviewResponse::Update(Box::new(update)))
    } else {
        state
            .services
            .review_import_batch(key, action)
            .await
            .map(Box::new)
            .map(ReviewResponse::State)
    }
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_options(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    options: ReviewControls,
) -> Result<(), UserMessage> {
    app.state::<crate::AppState>()
        .services
        .set_import_options(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            options,
        )
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_count_mode(
    app: tauri::AppHandle,
    target_uri: String,
    mode: CountMode,
) -> Result<ImportStateView, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .set_import_count_mode(&target_uri, mode)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_search_terms(
    app: tauri::AppHandle,
    show: bool,
) -> Result<ImportStateView, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .show_import_search_terms(show)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_select_match(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    id: String,
    uri: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .select_import_matches(batch_id, vec![ImportMatchSelection { id, uri }])
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_select_matches(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    selections: Vec<ImportMatchSelection>,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .select_import_matches(batch_id, selections)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_search_albums(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    query: String,
) -> Result<Vec<CollectionAlbumCandidate>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .search_import_albums(batch_id, &artist, &query)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_preview_album(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .try_import_album(batch_id, &artist, &uri, false)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_add_album(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .try_import_album(batch_id, &artist, &uri, true)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_remove_album(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .remove_import_album(batch_id, &artist, &uri)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_set_album_import(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    artist: String,
    uri: String,
    enabled: bool,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .set_import_album_included(batch_id, &artist, &uri, enabled)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_change_track(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    id: String,
    query: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .change_import_track(batch_id, &id, &query)
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_change_album(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    id: String,
    query: String,
    webview: tauri::Webview,
    preview: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Option<ImportPageView>, UserMessage> {
    let preview = preview.map(|id| id.channel_on(webview));
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .change_import_album(batch_id, &id, &query, |items| {
            if let Some(channel) = preview {
                let _ = channel.send(items.to_vec());
            }
        })
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_activate_collection(
    app: tauri::AppHandle,
    window: tauri::Window,
    batch_id: u32,
    artist: String,
    album: String,
) -> Result<Option<ImportPageView>, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .review_editor(Some(window.label()))
        .activate_import_collection(ReviewBatchKey {
            batch_id,
            artist,
            album,
        })
        .await
}

#[tauri::command(rename_all = "camelCase")]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn lastfm_import_apply(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    selected_ids: Vec<String>,
    archive_batch: bool,
    archive_remainder: bool,
    options: ReviewControls,
    next: Option<ReviewTarget>,
) -> Result<ReviewReceipt, UserMessage> {
    let state = app.state::<crate::AppState>();
    state
        .services
        .apply_import(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            &selected_ids,
            archive_batch,
            archive_remainder,
            options,
            next,
        )
        .await
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_retry_apply(
    app: tauri::AppHandle,
    batch_id: u32,
) -> Result<ImportStateView, UserMessage> {
    let state = app.state::<crate::AppState>();
    state.services.retry_import(batch_id).await
}

#[tauri::command]
pub(crate) async fn lastfm_import_prepare_accept_all(
    app: tauri::AppHandle,
) -> Result<AcceptAllSummary, UserMessage> {
    app.state::<crate::AppState>()
        .services
        .prepare_accept_all()
        .await
}

#[tauri::command]
pub(crate) async fn lastfm_import_accept_all(
    app: tauri::AppHandle,
) -> Result<ImportStateView, UserMessage> {
    let state = app.state::<crate::AppState>();
    state.services.accept_all_imports().await
}

#[tauri::command]
pub(crate) async fn start_lastfm_import(
    app: tauri::AppHandle,
    defaults: Option<ImportDefaults>,
) -> Result<ImportStateView, UserMessage> {
    let state = app.state::<crate::AppState>();
    state.services.start_import(defaults).await
}
