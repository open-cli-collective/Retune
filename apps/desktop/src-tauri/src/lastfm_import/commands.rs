use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use retune_app::lastfm::{
    importer::{
        model::{ImportApplyFinished, SyncStatus},
        AcceptAllSummary, CollectionAlbumCandidate, CountMode, ImportDefaults,
        ImportMatchSelection, ImportPageView, ImportQueuePage, ImportStateView, ReviewAction,
        ReviewBatchKey,
    },
    review::{DetailIntent, QueueRequest, QueueWindow, ReviewControls, LASTFM_QUEUE_PAGE_LIMIT},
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

pub(crate) fn emit_import_invalidated(app: &tauri::AppHandle) -> Result<(), String> {
    app.emit_to("preferences", "lastfm-import-changed", ())
        .map_err(|error| error.to_string())?;
    emit_to_import_windows(app, "lastfm-import-changed", ())
}

pub(crate) fn emit_apply_finished(
    app: &tauri::AppHandle,
    payload: ImportApplyFinished,
) -> Result<(), String> {
    emit_to_import_windows(app, "lastfm-import-apply-finished", payload)
}

fn queue_page_request(
    cursor: Option<usize>,
    limit: Option<usize>,
) -> Result<(usize, usize), String> {
    let cursor = cursor.unwrap_or_default();
    let limit = limit.unwrap_or(LASTFM_QUEUE_PAGE_LIMIT);
    if limit == 0 || limit > LASTFM_QUEUE_PAGE_LIMIT {
        return Err(format!(
            "Last.fm import queue limit must be between 1 and {LASTFM_QUEUE_PAGE_LIMIT}."
        ));
    }
    Ok((cursor, limit))
}

#[tauri::command]
pub(crate) async fn lastfm_sync_status(app: tauri::AppHandle) -> SyncStatus {
    app.state::<crate::AppState>()
        .lastfm_import
        .sync_status()
        .await
}

#[tauri::command]
pub(crate) async fn sync_lastfm_plays(app: tauri::AppHandle) -> Result<ImportStateView, String> {
    app.state::<crate::AppState>().services.sync_plays().await
}

#[tauri::command]
pub(crate) async fn open_lastfm_importer(app: tauri::AppHandle) -> Result<(), String> {
    let service = std::sync::Arc::clone(&app.state::<crate::AppState>().lastfm_import);
    service.set_importer_window_open(true);
    if let Some(window) = app.get_webview_window("lastfm-importer") {
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let result = WebviewWindowBuilder::new(
        &app,
        "lastfm-importer",
        WebviewUrl::App("index.html".into()),
    )
    .title("Last.fm importer")
    .inner_size(1320.0, 840.0)
    .resizable(true)
    .build();
    if result.is_err() && app.get_webview_window("lastfm-importer").is_none() {
        service.set_importer_window_open(false);
    }
    result.map(|_| ()).map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn lastfm_import_state(app: tauri::AppHandle) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let result = state.importer().state(crate::unix_now()).await;
    result
}

fn validate_queue_view(view: &QueueRequest) -> Result<(), String> {
    match view {
        QueueRequest::Open { query, .. }
        | QueueRequest::Focus { query, .. }
        | QueueRequest::Filter { query, .. }
            if query.len() > 1024 || query.split_whitespace().nth(32).is_some() =>
        {
            Err("Last.fm filters support up to 1024 bytes and 32 words.".into())
        }
        QueueRequest::Rows { pages, .. } if pages.len() > LASTFM_QUEUE_PAGE_LIMIT => {
            Err("Invalid Last.fm queue window.".into())
        }
        _ => Ok(()),
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum QueueResponse {
    Window(QueueWindow),
    Page(ImportQueuePage),
}

#[tauri::command]
pub(crate) async fn lastfm_import_queue(
    app: tauri::AppHandle,
    cursor: Option<usize>,
    limit: Option<usize>,
    view: Option<QueueRequest>,
) -> Result<QueueResponse, String> {
    let (cursor, limit) = queue_page_request(cursor, limit)?;
    let state = app.state::<crate::AppState>();
    let cases = state.importer();
    if let Some(request) = view {
        validate_queue_view(&request)?;
        let opening = matches!(request, QueueRequest::Open { .. });
        if let Some(window) = cases.queue_view(request).await? {
            return Ok(QueueResponse::Window(window));
        }
        if !opening {
            return Err("Last.fm queue snapshot expired.".into());
        }
    }
    cases.queue(cursor, limit).await.map(QueueResponse::Page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_page(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    prepare_only: Option<bool>,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let cases = state.importer();
    let key = ReviewBatchKey {
        batch_id,
        artist,
        album,
    };
    let (page, changed, network_search) = if prepare_only.unwrap_or(false) {
        cases.detail(key, DetailIntent::Prepare).await?
    } else {
        cases.page(key).await?
    };
    if changed || network_search {
        let _ = emit_import_invalidated(&app);
    }
    if network_search {
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_combine_batches(
    app: tauri::AppHandle,
    batch_ids: Vec<u32>,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state.importer().combine_batches(&batch_ids).await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_rename_batch(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    name: String,
) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    state
        .importer()
        .rename_batch(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            &name,
        )
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_review(
    app: tauri::AppHandle,
    batch_id: u32,
    action: ReviewAction,
    artist: String,
    album: String,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = state
        .importer()
        .review(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            action,
        )
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_options(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
    options: ReviewControls,
) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    state
        .importer()
        .options(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            options,
        )
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_count_mode(
    app: tauri::AppHandle,
    target_uri: String,
    mode: CountMode,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = state.importer().count_mode(&target_uri, mode).await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_search_terms(
    app: tauri::AppHandle,
    show: bool,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = state.importer().search_terms(show).await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_select_match(
    app: tauri::AppHandle,
    batch_id: u32,
    id: String,
    uri: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .select_matches(batch_id, vec![ImportMatchSelection { id, uri }])
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_select_matches(
    app: tauri::AppHandle,
    batch_id: u32,
    selections: Vec<ImportMatchSelection>,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .select_matches(batch_id, selections)
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_search_albums(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    query: String,
) -> Result<Vec<CollectionAlbumCandidate>, String> {
    let state = app.state::<crate::AppState>();
    let (result, network_search) = state
        .importer()
        .search_collection_albums(batch_id, &artist, &query)
        .await?;
    if network_search {
        emit_import_invalidated(&app).map_err(|error| error.to_string())?;
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    Ok(result)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_preview_album(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .preview_or_add_collection_album(batch_id, &artist, &uri, false)
        .await?;
    let _ = emit_import_invalidated(&app);
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_add_album(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .preview_or_add_collection_album(batch_id, &artist, &uri, true)
        .await?;
    let _ = emit_import_invalidated(&app);
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_remove_album(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    uri: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .remove_collection_album(batch_id, &artist, &uri)
        .await?;
    let _ = emit_import_invalidated(&app);
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_collection_set_album_import(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    uri: String,
    enabled: bool,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .set_collection_album_import(batch_id, &artist, &uri, enabled)
        .await?;
    let _ = emit_import_invalidated(&app);
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_change_track(
    app: tauri::AppHandle,
    batch_id: u32,
    id: String,
    query: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let (page, network_search) = state.importer().change_track(batch_id, &id, &query).await?;
    if network_search {
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_change_album(
    app: tauri::AppHandle,
    batch_id: u32,
    id: String,
    query: String,
    webview: tauri::Webview,
    preview: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let preview = preview.map(|id| id.channel_on(webview));
    let (page, network_search) = state
        .importer()
        .change_album(batch_id, &id, &query, |items| {
            if let Some(channel) = preview {
                let _ = channel.send(items.to_vec());
            }
        })
        .await?;
    if network_search {
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_activate_collection(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = state
        .importer()
        .activate_collection(ReviewBatchKey {
            batch_id,
            artist,
            album,
        })
        .await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(page)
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
    next: Option<ReviewBatchKey>,
) -> Result<retune_app::lastfm::review::ReviewReceipt, String> {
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
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    state.services.retry_import(batch_id).await
}

#[tauri::command]
pub(crate) async fn lastfm_import_prepare_accept_all(
    app: tauri::AppHandle,
) -> Result<AcceptAllSummary, String> {
    let state = app.state::<crate::AppState>();
    let (summary, changed, network_search) = state.importer().prepare_accept_all().await?;
    if changed || network_search {
        let _ = emit_import_invalidated(&app);
    }
    if network_search {
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    Ok(summary)
}

#[tauri::command]
pub(crate) async fn lastfm_import_accept_all(
    app: tauri::AppHandle,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    state.services.accept_all_imports().await
}

#[tauri::command]
pub(crate) async fn start_lastfm_import(
    app: tauri::AppHandle,
    defaults: Option<ImportDefaults>,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    state.services.start_import(defaults).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_view_bounds_utf8_bytes_and_terms_before_dispatch() {
        use retune_app::lastfm::review::QueueSort;
        for (query, valid) in [
            ("é".repeat(512), true),
            ("é".repeat(513), false),
            ("a ".repeat(32), true),
            ("a ".repeat(33), false),
        ] {
            for request in [
                QueueRequest::Open {
                    base: None,
                    query: query.clone(),
                    sort: QueueSort::Artist,
                    archived: false,
                    selected: None,
                },
                QueueRequest::Filter {
                    selected: None,
                    query,
                    sort: QueueSort::Plays,
                    archived: true,
                    revision: 1,
                },
            ] {
                assert_eq!(validate_queue_view(&request).is_ok(), valid);
            }
        }
    }

    #[test]
    fn queue_page_request_maps_defaults_and_rejects_invalid_limits() {
        assert_eq!(IMPORT_WINDOWS, ["main", "lastfm-importer"]);
        assert_eq!(
            queue_page_request(None, None),
            Ok((0, LASTFM_QUEUE_PAGE_LIMIT))
        );
        assert!(queue_page_request(None, Some(0)).is_err());
        assert!(queue_page_request(None, Some(LASTFM_QUEUE_PAGE_LIMIT + 1)).is_err());
    }

    #[test]
    fn apply_failure_wire_contract_is_closed_and_stable() {
        use retune_app::lastfm::{review::model::ApplyFailureCode, worker::apply_failure_event};
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../test/fixtures/ipc-contracts.json"))
                .unwrap();
        assert_eq!(
            serde_json::to_value(ImportApplyFinished::Succeeded { batch_id: 4 }).unwrap(),
            fixture["importApplyFinished"]["succeeded"]
        );
        assert_eq!(
            serde_json::to_value(ApplyFailureCode::SpotifyRateLimited).unwrap(),
            serde_json::json!("spotify-rate-limited")
        );
        assert_eq!(
            serde_json::to_value(ApplyFailureCode::SpotifyQuotaExhausted).unwrap(),
            serde_json::json!("spotify-quota-exhausted")
        );
        assert_eq!(
            serde_json::to_value(ApplyFailureCode::ApplyFailed).unwrap(),
            serde_json::json!("apply-failed")
        );
        assert_eq!(
            serde_json::to_value(apply_failure_event(
                4,
                &retune_app::lastfm::importer::model::ApplyFailure {
                    code: ApplyFailureCode::SpotifyRateLimited,
                    message: "try later".into(),
                    endpoint_family: Some("/me/library".into()),
                    retry_at: Some(8_000),
                    ambiguous_outcome: false,
                },
            ))
            .unwrap(),
            fixture["importApplyFinished"]["failed"]
        );
    }
}
