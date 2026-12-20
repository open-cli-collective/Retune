use serde::Serialize;
use tauri::{Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use super::application::{Owners, UseCases};
use super::model::{ApplyFailure, ImportApplyFinished};
use super::{
    apply::{apply_failure_event, apply_work_pending, execute_apply_job},
    current_import_view, enqueue_next_accept_all_job, lastfm_username, recover_before_apply_job,
    AcceptAllSummary, CollectionAlbumCandidate, CountMode, ImportDefaults, ImportMatchSelection,
    ImportPageView, ImportPhase, ImportQueuePage, ImportStateView, PageOptions, ReviewAction,
    ReviewApplyJob, ReviewBatchKey, Service, LASTFM_QUEUE_PAGE_LIMIT,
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

fn emit_import_invalidated(app: &tauri::AppHandle) -> Result<(), String> {
    app.emit_to("preferences", "lastfm-import-changed", ())
        .map_err(|error| error.to_string())?;
    emit_to_import_windows(app, "lastfm-import-changed", ())
}

fn emit_apply_finished(app: &tauri::AppHandle, payload: ImportApplyFinished) -> Result<(), String> {
    emit_to_import_windows(app, "lastfm-import-apply-finished", payload)
}

async fn emit_import_changed(
    app: &tauri::AppHandle,
    service: &Service,
    lastfm: &crate::lastfm::Service,
) -> Result<ImportStateView, String> {
    let view = current_import_view(service, lastfm).await?;
    emit_import_invalidated(app)?;
    Ok(view)
}

pub(super) fn use_cases(
    state: &crate::AppState,
) -> UseCases<
    '_,
    impl Fn() -> Result<std::sync::Arc<crate::SpotifyProvider>, String> + '_,
    impl Fn() -> Result<bool, String> + '_,
> {
    UseCases::new(
        Owners {
            service: &state.lastfm_import,
            lastfm: &state.lastfm,
            membership: &state.spotify_membership,
            library: &state.library,
            settings: &state.settings,
            cooldown_store: &state.cooldown_store,
        },
        || crate::provider_from(state),
        || crate::stored_connection_state(&state.token_store).map(|state| state.connected),
    )
}

pub(crate) async fn resume_persisted_import(app: tauri::AppHandle) {
    let state = app.state::<crate::AppState>();
    let service = std::sync::Arc::clone(&state.lastfm_import);
    let Some(owner) = service.owner_phase().await else {
        return;
    };
    if !matches!(
        owner.phase,
        ImportPhase::Downloading | ImportPhase::Aggregating
    ) {
        return;
    }
    let username = owner.lastfm_username;
    let requires_identity_check = owner.phase == ImportPhase::Aggregating;
    let live_username = if requires_identity_check {
        lastfm_username(state.lastfm.as_ref()).await.ok()
    } else {
        None
    };
    if requires_identity_check && live_username.as_deref() != Some(username.as_str()) {
        if service.suspend_for_account_mismatch().await.is_ok() {
            let _ = emit_import_invalidated(&app);
        }
        return;
    }
    if let Some(run) = service.claim_runner() {
        let _run = run;
        let lastfm = std::sync::Arc::clone(&state.lastfm);
        let progress_app = app.clone();
        let progress_service = std::sync::Arc::clone(&service);
        let progress_lastfm = std::sync::Arc::clone(&lastfm);
        super::run_import(lastfm, service, username, move || {
            let app = progress_app.clone();
            let service = std::sync::Arc::clone(&progress_service);
            let lastfm = std::sync::Arc::clone(&progress_lastfm);
            async move {
                let _ = emit_import_changed(&app, &service, &lastfm).await;
            }
        })
        .await;
    }
}

async fn run_apply_job(
    app: &tauri::AppHandle,
    service: std::sync::Arc<Service>,
    job: &ReviewApplyJob,
) -> Result<(), ApplyFailure> {
    let state = app.state::<crate::AppState>();
    recover_before_apply_job(
        &state.library,
        &state.lastfm,
        &state.spotify_membership,
        &service,
    )
    .await?;
    if job.plan.session_id.is_empty() {
        return Err("Last.fm apply job has no session identity.".into());
    }
    let worker_app = app.clone();
    execute_apply_job(&service, job, move |stage, plan| {
        let app = worker_app.clone();
        Box::pin(async move {
            let state = app.state::<crate::AppState>();
            let result = use_cases(&state)
                .run_apply_effect(stage, &plan, || {
                    app.emit_to("main", "library-changed", ())
                        .map_err(|error| error.to_string())
                })
                .await;
            result
        })
    })
    .await?;
    log::info!(target: "lastfm_import", "apply complete job={}", job.id);
    if let Err(error) = emit_apply_finished(
        app,
        ImportApplyFinished::Succeeded {
            batch_id: service.apply_event_page(&job.plan).await,
        },
    ) {
        log::warn!(
            target: "lastfm_import",
            "apply completion notification failed job={} error={error}",
            job.id
        );
    }
    Ok(())
}

fn start_apply_worker(app: tauri::AppHandle, service: std::sync::Arc<Service>) {
    let Some(run) = service.claim_apply_runner() else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let mut restart_worker = true;
        loop {
            let next = match service.next_apply_job().await {
                Some(next) => next,
                None => match enqueue_next_accept_all_job(&service).await {
                    Ok(true) => continue,
                    Ok(false) => break,
                    Err(error) => {
                        log::warn!(target: "lastfm_import", "accept-all resume failed: {error}");
                        restart_worker = false;
                        break;
                    }
                },
            };
            let job = match service.claim_apply_job(&next.id).await {
                Ok(Some(job)) => job,
                Ok(None) => continue,
                Err(error) => {
                    log::error!(target: "lastfm_import", "apply claim failed: {error}");
                    restart_worker = false;
                    break;
                }
            };
            if let Err(error) = run_apply_job(&app, std::sync::Arc::clone(&service), &job).await {
                let _ = service.fail_apply_job_with(&job.id, error.clone()).await;
                let _ = emit_apply_finished(
                    &app,
                    apply_failure_event(service.apply_event_page(&job.plan).await, &error),
                );
                restart_worker = false;
                break;
            }
        }
        drop(run);
        if restart_worker && apply_work_pending(&service).await {
            start_apply_worker(app.clone(), std::sync::Arc::clone(&service));
        } else {
            let lastfm = std::sync::Arc::clone(&app.state::<crate::AppState>().lastfm);
            let _ = emit_import_changed(&app, &service, &lastfm).await;
        }
    });
}

pub(crate) async fn resume_persisted_apply(app: tauri::AppHandle) {
    let service = std::sync::Arc::clone(&app.state::<crate::AppState>().lastfm_import);
    let next_job = service.next_apply_job().await;
    let accept_all = service.sync_snapshot().await.accept_all;
    if apply_work_pending(&service).await {
        log::info!(
            target: "lastfm_import",
            "apply resume queued_job={} accept_all={}",
            next_job.as_ref().map(|job| job.id.as_str()).unwrap_or("none"),
            accept_all.is_some()
        );
        start_apply_worker(app, service);
    }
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
pub(crate) async fn lastfm_sync_status(app: tauri::AppHandle) -> super::model::SyncStatus {
    app.state::<crate::AppState>()
        .lastfm_import
        .sync_status()
        .await
}

#[tauri::command]
pub(crate) async fn sync_lastfm_plays(app: tauri::AppHandle) -> Result<ImportStateView, String> {
    sync_plays(app, false).await
}

pub(crate) async fn poll_plays(app: tauri::AppHandle) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(
            retune_app::lastfm::reconciliation::POLL_SECONDS,
        ))
        .await;
        let state = app.state::<crate::AppState>();
        if !state.lastfm.state().await.connected {
            continue;
        }
        let status = state.lastfm_import.sync_status().await;
        if status.syncing || status.sync_problem.as_deref() == Some(crate::lastfm::PRO_REQUIRED) {
            continue;
        }
        let _ = sync_plays(app.clone(), true).await;
    }
}

async fn sync_plays(app: tauri::AppHandle, background: bool) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let worker_app = app.clone();
    let changed_app = app.clone();
    let mut publications = state.library.subscribe();
    let before = publications.current();
    let mut starting = true;
    let result = use_cases(&state)
        .sync(
            || {
                start_apply_worker(
                    worker_app.clone(),
                    std::sync::Arc::clone(&state.lastfm_import),
                )
            },
            || {
                if !background || !starting {
                    let _ = emit_import_invalidated(&changed_app);
                }
                starting = false;
            },
        )
        .await;
    // A recovered journal or a backlog sweep can publish before a later
    // request fails. The library still needs to see those committed counts.
    if publications.current() != before {
        if let Err(error) = app.emit_to("main", "library-changed", ()) {
            log::warn!("Could not refresh Last.fm play counts: {error}");
        }
    }
    match &result {
        Ok(view) if !view.syncing => {
            log::info!(target: crate::diagnostics::LOG_TARGET, "Last.fm sync completed; {} plays pending review.", view.pending_review)
        }
        Ok(_) => {}
        Err(error) => {
            log::warn!(target: crate::diagnostics::LOG_TARGET, "Last.fm sync failed: {error}");
        }
    }
    result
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
    let result = use_cases(&state).state(crate::unix_now()).await;
    result
}

fn validate_queue_view(view: &super::QueueRequest) -> Result<(), String> {
    match view {
        super::QueueRequest::Open { query, .. }
        | super::QueueRequest::Focus { query, .. }
        | super::QueueRequest::Filter { query, .. }
            if query.len() > 1024 || query.split_whitespace().nth(32).is_some() =>
        {
            Err("Last.fm filters support up to 1024 bytes and 32 words.".into())
        }
        super::QueueRequest::Rows { pages, .. } if pages.len() > LASTFM_QUEUE_PAGE_LIMIT => {
            Err("Invalid Last.fm queue window.".into())
        }
        _ => Ok(()),
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum QueueResponse {
    Window(super::QueueWindow),
    Page(ImportQueuePage),
}

#[tauri::command]
pub(crate) async fn lastfm_import_queue(
    app: tauri::AppHandle,
    cursor: Option<usize>,
    limit: Option<usize>,
    view: Option<super::QueueRequest>,
) -> Result<QueueResponse, String> {
    let (cursor, limit) = queue_page_request(cursor, limit)?;
    let state = app.state::<crate::AppState>();
    let cases = use_cases(&state);
    if let Some(request) = view {
        validate_queue_view(&request)?;
        let opening = matches!(request, super::QueueRequest::Open { .. });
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
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let (page, changed, network_search) = use_cases(&state)
        .page(ReviewBatchKey {
            batch_id,
            artist,
            album,
        })
        .await?;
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
    let page = use_cases(&state).combine_batches(&batch_ids).await?;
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
    use_cases(&state)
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
    let view = use_cases(&state)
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
    options: PageOptions,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = use_cases(&state)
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
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_count_mode(
    app: tauri::AppHandle,
    target_uri: String,
    mode: CountMode,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = use_cases(&state).count_mode(&target_uri, mode).await?;
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_search_terms(
    app: tauri::AppHandle,
    show: bool,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let view = use_cases(&state).search_terms(show).await?;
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
    let page = use_cases(&state)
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
    let page = use_cases(&state)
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
    let (result, network_search) = use_cases(&state)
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
    let page = use_cases(&state)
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
    let page = use_cases(&state)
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
    let page = use_cases(&state)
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
    let page = use_cases(&state)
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
    let (page, network_search) = use_cases(&state)
        .change_track(batch_id, &id, &query)
        .await?;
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
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let (view, network_search) = use_cases(&state)
        .change_album(batch_id, &id, &query)
        .await?;
    if network_search {
        crate::spotify_commands::emit_spotify_sync_status(&app)?;
    }
    emit_import_invalidated(&app).map_err(|error| error.to_string())?;
    Ok(view)
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_activate_collection(
    app: tauri::AppHandle,
    batch_id: u32,
    artist: String,
    album: String,
) -> Result<Option<ImportPageView>, String> {
    let state = app.state::<crate::AppState>();
    let page = use_cases(&state)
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
    options: PageOptions,
) -> Result<super::ReviewStep, String> {
    let state = app.state::<crate::AppState>();
    let worker_app = app.clone();
    let changed_app = app.clone();
    let result = use_cases(&state)
        .apply(
            ReviewBatchKey {
                batch_id,
                artist,
                album,
            },
            &selected_ids,
            archive_batch,
            archive_remainder,
            options,
            || {
                start_apply_worker(
                    worker_app.clone(),
                    std::sync::Arc::clone(&state.lastfm_import),
                )
            },
            || {
                let _ = emit_import_invalidated(&changed_app);
            },
        )
        .await;
    result
}

#[tauri::command(rename_all = "camelCase")]
pub(crate) async fn lastfm_import_retry_apply(
    app: tauri::AppHandle,
    batch_id: u32,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let worker_app = app.clone();
    let changed_app = app.clone();
    let result = use_cases(&state)
        .retry_apply(
            batch_id,
            || {
                start_apply_worker(
                    worker_app.clone(),
                    std::sync::Arc::clone(&state.lastfm_import),
                )
            },
            || {
                let _ = emit_import_invalidated(&changed_app);
            },
        )
        .await;
    result
}

#[tauri::command]
pub(crate) async fn lastfm_import_prepare_accept_all(
    app: tauri::AppHandle,
) -> Result<AcceptAllSummary, String> {
    let state = app.state::<crate::AppState>();
    let (summary, changed, network_search) = use_cases(&state).prepare_accept_all().await?;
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
    let worker_app = app.clone();
    let changed_app = app.clone();
    let result = use_cases(&state)
        .accept_all(
            || {
                start_apply_worker(
                    worker_app.clone(),
                    std::sync::Arc::clone(&state.lastfm_import),
                )
            },
            || {
                let _ = emit_import_invalidated(&changed_app);
            },
        )
        .await;
    result
}

#[tauri::command]
pub(crate) async fn start_lastfm_import(
    app: tauri::AppHandle,
    defaults: Option<ImportDefaults>,
) -> Result<ImportStateView, String> {
    let state = app.state::<crate::AppState>();
    let runner_app = app.clone();
    let changed_app = app.clone();
    let result = use_cases(&state)
        .start_import(
            defaults,
            move |run, lastfm, service, username| {
                let runner_app = runner_app.clone();
                tauri::async_runtime::spawn(async move {
                    let _run = run;
                    let progress_app = runner_app.clone();
                    let progress_service = std::sync::Arc::clone(&service);
                    let progress_lastfm = std::sync::Arc::clone(&lastfm);
                    super::run_import(lastfm, service, username, move || {
                        let app = progress_app.clone();
                        let service = std::sync::Arc::clone(&progress_service);
                        let lastfm = std::sync::Arc::clone(&progress_lastfm);
                        async move {
                            let _ = emit_import_changed(&app, &service, &lastfm).await;
                        }
                    })
                    .await;
                });
            },
            || {
                let _ = emit_import_invalidated(&changed_app);
            },
        )
        .await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_view_bounds_utf8_bytes_and_terms_before_dispatch() {
        use super::super::{QueueRequest, QueueSort};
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
}
