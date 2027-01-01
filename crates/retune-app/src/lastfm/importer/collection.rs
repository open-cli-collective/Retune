use super::*;
use crate::message::{MessageCode, UserMessage};

#[cfg(test)]
pub(super) async fn album_candidates<T: retune_spotify::client::Transport>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    query: &str,
    source_album: Option<&str>,
    source_artist: Option<&str>,
    source_track_names: &[String],
) -> Result<Vec<AlbumCandidate>, UserMessage> {
    let mode = match (source_album, source_artist) {
        (Some(album), Some(artist)) => AlbumDiscovery::Automatic {
            album,
            artist,
            source_count: source_track_names.len(),
        },
        _ => AlbumDiscovery::Manual,
    };
    let (mut candidates, _) = album_candidates_with_source(provider, query, mode, |_| {}).await?;
    classify_album_candidates_by_name(source_track_names, &mut candidates);
    Ok(candidates)
}

pub(super) async fn album_candidates_with_source<T: retune_spotify::client::Transport>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    query: &str,
    mode: AlbumDiscovery<'_>,
    preview: impl FnOnce(&[crate::spotify_browse::SearchAlbum]),
) -> Result<(Vec<AlbumCandidate>, retune_spotify::client::SearchSource), UserMessage> {
    let (results, source) =
        crate::spotify_provider::search_albums_with_source(provider, query).await?;
    let candidates = mode
        .retrieve(results.items, preview, |uri| async move {
            crate::spotify_provider::album_tracks(provider, &uri).await
        })
        .await?;
    Ok((candidates, source))
}

pub(super) async fn fetch_complete_collection_album<T>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    uri: &str,
) -> Result<retune_spotify::client::Album, UserMessage>
where
    T: retune_spotify::client::Transport,
{
    let album = provider
        .album(crate::spotify_provider::spotify_id(uri, "album")?)
        .await
        .map_err(|error| error.to_string())?;
    if !album_tracks_complete(&album) {
        return Err(MessageCode::SpotifyUnavailable
            .saying("Spotify returned incomplete album tracks; try again later."));
    }
    Ok(album)
}

pub(super) async fn ensure_review_mutable(service: &Service) -> Result<(), UserMessage> {
    if service.sync_state.lock().await.accept_all.is_some() {
        return Err(MessageCode::ImportAcceptAllRunning.saying("Accept All is applying the confirmed review; wait for it to finish before changing choices."));
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AccountBinding {
    pub(super) lastfm_username: String,
    pub(super) spotify_account_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewBatchKey {
    pub batch_id: u32,
    pub artist: String,
    pub album: String,
}

/// Older clients may still supply an explicit neighbor.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum ReviewTarget {
    Batch(ReviewBatchKey),
    View(crate::lastfm::review::ReviewView),
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn current_account_binding<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    membership_guard: &crate::spotify_membership::SpotifyMembershipGuard,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    require_provider: bool,
    require_spotify_binding: bool,
    allow_suspended: bool,
) -> Result<
    (
        AccountBinding,
        Option<Arc<retune_spotify::client::SpotifyClient<T>>>,
    ),
    UserMessage,
>
where
    T: retune_spotify::client::Transport,
{
    if !connection_state()? {
        return Err(MessageCode::SpotifyNotConnected
            .saying("Connect Spotify before importing its library."));
    }
    let lastfm_username = lastfm
        .state()
        .await
        .username
        .ok_or(MessageCode::LastfmNotConnected)?;
    let cached_id = membership_guard.inspect(known_account_id);
    let provider = (cached_id.is_none() || require_provider)
        .then(provider)
        .transpose()?;
    let spotify_account_id = if let Some(id) = cached_id {
        id
    } else {
        provider
            .as_ref()
            .expect("an unknown account resolves a provider")
            .me()
            .await
            .map_err(|error| format!("Could not identify the connected Spotify account: {error}"))?
            .account_id()
            .ok_or_else(|| {
                MessageCode::SpotifyNotConnected.saying("Spotify did not return an immutable account ID. Reconnect Spotify before continuing.")
            })?
            .to_owned()
    };
    let Some(owner) = service.owner_phase().await else {
        return Err(MessageCode::ImportNotActive.into());
    };
    if !owner_account_matches(
        &owner,
        &lastfm_username,
        &spotify_account_id,
        require_spotify_binding,
    ) {
        service.suspend_for_account_mismatch().await?;
        return Err(MessageCode::ImportAccountMismatch.into());
    }
    if owner.phase == ImportPhase::Suspended && !allow_suspended {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The Last.fm import is suspended for account safety."));
    }
    Ok((
        AccountBinding {
            lastfm_username,
            spotify_account_id,
        },
        provider,
    ))
}

fn publish_review<R: Send + 'static>(
    write: impl std::future::Future<Output = Result<(), UserMessage>> + Send + 'static,
    publish: impl FnOnce() -> R + Send + 'static,
) -> tokio::task::JoinHandle<Result<R, UserMessage>> {
    crate::tasks::spawn(async move {
        write.await?;
        Ok(publish())
    })
}

#[cfg(test)]
#[tokio::test]
async fn review_notification_survives_the_requester() {
    let (finish, wait) = tokio::sync::oneshot::channel();
    let (published, receipt) = tokio::sync::oneshot::channel();
    let request = publish_review(async move { wait.await.unwrap() }, move || {
        published.send(()).unwrap()
    });
    drop(request);
    finish.send(Ok(())).unwrap();
    receipt.await.unwrap();
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn review_import<T, R: Send + 'static>(
    service: &Arc<Service>,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    key: ReviewBatchKey,
    action: ReviewAction,
    publish: impl FnOnce() -> R + Send + 'static,
) -> Result<(ImportStateView, R), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let membership_guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    drop(membership_guard);
    // Once dispatched, the save and notification outlive the requesting
    // window. Follow-up reads and backlog work remain cancellable.
    let writer = Arc::clone(service);
    let username = binding.lastfm_username.clone();
    let account = binding.spotify_account_id.clone();
    let published = publish_review(
        async move {
            writer
                .review_action(
                    &username,
                    &account,
                    key.batch_id,
                    action,
                    &key.artist,
                    &key.album,
                )
                .await
        },
        publish,
    )
    .await
    .map_err(|error| error.to_string())??;
    if action.sweeps_backlog() {
        service
            .sweep_backlog_with_mappings(
                library,
                &binding.lastfm_username,
                &binding.spotify_account_id,
            )
            .await?;
    }
    Ok((current_import_view(service, lastfm).await?, published))
}

pub(super) async fn update_import_options<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    key: ReviewBatchKey,
    options: ReviewControls,
) -> Result<(), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let membership_guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    drop(membership_guard);
    service
        .update_options_queued(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            key.batch_id,
            &key.artist,
            &key.album,
            options,
        )
        .await
}

pub(super) async fn update_import_count_mode<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    target_uri: &str,
    mode: CountMode,
) -> Result<ImportStateView, UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let membership_guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    drop(membership_guard);
    service
        .set_count_mode_queued(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            target_uri,
            mode,
        )
        .await?;
    current_import_view(service, lastfm).await
}

pub(super) async fn update_import_search_terms<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    show: bool,
) -> Result<ImportStateView, UserMessage>
where
    T: retune_spotify::client::Transport,
{
    let membership_guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    drop(membership_guard);
    service
        .set_search_terms_queued(&binding.lastfm_username, &binding.spotify_account_id, show)
        .await?;
    current_import_view(service, lastfm).await
}

pub(super) async fn select_import_matches<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    batch_id: u32,
    selections: &[(String, String)],
) -> Result<Option<ImportPageView>, UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let membership_guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let (artist, album) = service
        .select_matches(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            batch_id,
            selections,
        )
        .await?;
    check_progress_owner(service, lastfm).await?;
    service.page_for_work(batch_id, &artist, &album).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn search_collection_albums_with_source<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    batch_id: u32,
    artist: &str,
    query: &str,
) -> Result<
    (
        Vec<CollectionAlbumCandidate>,
        retune_spotify::client::SearchSource,
    ),
    UserMessage,
>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let Some(search) = CollectionSearch::parse(query)? else {
        return Ok((Vec::new(), retune_spotify::client::SearchSource::Cache));
    };
    let (initial, target, resolved_provider) = {
        let guard = spotify_membership.lock().await;
        let (binding, resolved_provider) = current_account_binding(
            service,
            lastfm,
            &guard,
            provider,
            connection_state,
            true,
            true,
            false,
        )
        .await?;
        let session = service
            .snapshot_for_work()
            .await?
            .ok_or(MessageCode::ImportNotActive)?;
        let target = CollectionTarget::capture(&session, batch_id, artist)?;
        drop(guard);
        (
            binding,
            target,
            resolved_provider.expect("required provider is resolved"),
        )
    };
    let (output, source) = match search {
        CollectionSearch::Direct(uri) => {
            let album = fetch_complete_collection_album(resolved_provider.as_ref(), &uri).await?;
            (
                CollectionResults::Album(Box::new(collection_album_candidate(
                    &album,
                    &CollectionMembership::default(),
                ))),
                retune_spotify::client::SearchSource::Cache,
            )
        }
        CollectionSearch::Text(term) => {
            let (results, source) = crate::spotify_provider::search_albums_with_source(
                resolved_provider.as_ref(),
                &term,
            )
            .await?;
            (CollectionResults::Summaries(results.items), source)
        }
    };
    let guard = spotify_membership.lock().await;
    let current = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    if current != initial {
        service.suspend_for_account_mismatch().await?;
        return Err(MessageCode::ImportAccountMismatch.saying("The connected Spotify account changed while searching; the import is suspended for safety."));
    }
    let session = service
        .snapshot_for_work()
        .await?
        .ok_or(MessageCode::ImportNotActive)?;
    target.validate(&session)?;
    let output = output.finish(|uri| {
        guard.inspect(|state| state.is_exact() && state.saved_albums.contains_key(uri))
    });
    drop(guard);
    Ok((output, source))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn preview_or_add_collection_album<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    batch_id: u32,
    artist: &str,
    uri: &str,
    add: bool,
) -> Result<(Option<ImportPageView>, ImportStateView), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    if !valid_collection_album_uri(uri) {
        return Err(MessageCode::SpotifyLinkInvalid {
            expected: "album".into(),
        }
        .saying("Choose a valid Spotify album URI."));
    }
    ensure_review_mutable(service).await?;
    let (expected, request, resolved_provider) = {
        let guard = spotify_membership.lock().await;
        let (binding, resolved) = current_account_binding(
            service,
            lastfm,
            &guard,
            provider,
            connection_state,
            true,
            true,
            false,
        )
        .await?;
        let (plan, _lease) = service
            .read_review(|session| AlbumRequest::prepare(session, batch_id, artist, uri, add))
            .await?;
        (
            binding,
            plan?,
            resolved.expect("required provider is resolved"),
        )
    };
    let fetched = if let Some(uri) = request.fetch_uri() {
        Some(fetch_complete_collection_album(resolved_provider.as_ref(), uri).await?)
    } else {
        None
    };
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    if binding != expected {
        service.suspend_for_account_mismatch().await?;
        return Err(MessageCode::ImportAccountMismatch.saying("The connected Spotify account changed while loading the album; the import is suspended for safety."));
    }
    let membership = collection_membership_from(library, spotify_membership);
    let mappings = service
        .mappings_for(&binding.lastfm_username, Some(&binding.spotify_account_id))
        .await?;
    let candidate = fetched
        .as_ref()
        .map(|album| collection_album_candidate(album, &membership));
    let actual_album = service
        .finish_album_request(&binding, request, candidate, &membership, &mappings)
        .await?;
    let page = service
        .page_for_work(batch_id, artist, &actual_album)
        .await?;
    let view = service.state().await;
    drop(guard);
    Ok((page, view))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn remove_collection_album<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    batch_id: u32,
    artist: &str,
    uri: &str,
) -> Result<(Option<ImportPageView>, ImportStateView), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    if !valid_collection_album_uri(uri) {
        return Err(MessageCode::SpotifyLinkInvalid {
            expected: "album".into(),
        }
        .saying("Choose a valid Spotify album URI."));
    }
    ensure_review_mutable(service).await?;
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let membership = collection_membership_from(library, spotify_membership);
    let mappings = service
        .mappings_for(&binding.lastfm_username, Some(&binding.spotify_account_id))
        .await?;
    let actual_album = service
        .remove_collection_album(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            batch_id,
            artist,
            uri,
            &membership,
            &mappings,
        )
        .await?;
    let page = service
        .page_for_work(batch_id, artist, &actual_album)
        .await?;
    let view = service.state().await;
    drop(guard);
    Ok((page, view))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn set_collection_album_import<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    batch_id: u32,
    artist: &str,
    uri: &str,
    enabled: bool,
) -> Result<(Option<ImportPageView>, ImportStateView), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    if !valid_collection_album_uri(uri) {
        return Err(MessageCode::SpotifyLinkInvalid {
            expected: "album".into(),
        }
        .saying("Choose a valid Spotify album URI."));
    }
    ensure_review_mutable(service).await?;
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let actual_album = service
        .set_collection_album_import(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            batch_id,
            artist,
            uri,
            enabled,
        )
        .await?;
    let page = service
        .page_for_work(batch_id, artist, &actual_album)
        .await?;
    let view = service.state().await;
    drop(guard);
    Ok((page, view))
}

pub(super) async fn activate_collection<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    key: ReviewBatchKey,
) -> Result<(Option<ImportPageView>, ImportStateView), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let membership = collection_membership_from(library, spotify_membership);
    let mappings = service
        .mappings_for(&binding.lastfm_username, Some(&binding.spotify_account_id))
        .await?;
    let actual_album = service
        .activate_collection_batch(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            key.batch_id,
            &key.artist,
            &key.album,
            &membership,
            &mappings,
        )
        .await?;
    let page = service
        .page_for_work(key.batch_id, &key.artist, &actual_album)
        .await?;
    drop(guard);
    let view = current_import_view(service, lastfm).await?;
    Ok((page, view))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn change_import_track_with_source<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    batch_id: u32,
    id: &str,
    query: &str,
) -> Result<(Option<ImportPageView>, retune_spotify::client::SearchSource), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let (membership, resolved_provider) = {
        let guard = spotify_membership.lock().await;
        let (_, resolved_provider) = current_account_binding(
            service,
            lastfm,
            &guard,
            provider,
            connection_state,
            true,
            true,
            false,
        )
        .await?;
        let membership = collection_membership_from(library, spotify_membership);
        drop(guard);
        (
            membership,
            resolved_provider.expect("required provider is resolved"),
        )
    };
    let session = service
        .snapshot_for_work()
        .await?
        .ok_or(MessageCode::ImportNotActive)?;
    let plan = TrackPickerSearch::new(&session, batch_id, id, query)?;
    let (candidates, source) = if let Some(uri) = plan.direct_uri() {
        let track = resolved_provider
            .track(crate::spotify_provider::spotify_id(uri, "track")?)
            .await
            .map_err(|error| error.to_string())?;
        let artist = track
            .artists
            .first()
            .map(|artist| artist.name.clone())
            .unwrap_or_default();
        let album = track
            .album
            .as_ref()
            .map(|album| album.name.clone())
            .unwrap_or_default();
        (
            vec![AlbumCandidate {
                uri: track.uri.clone(),
                name: track.name.clone(),
                artist: artist.clone(),
                in_library: membership.contains(&track.uri),
                track_uris: vec![track.uri],
                track_names: vec![track.name],
                track_artists: vec![artist],
                track_albums: vec![album],
                track_durations: vec![track.duration_ms.unwrap_or_default() / 1_000],
                relation: None,
            }],
            retune_spotify::client::SearchSource::Cache,
        )
    } else {
        let (results, source) = crate::spotify_provider::search_tracks_with_source(
            resolved_provider.as_ref(),
            plan.term(),
        )
        .await?;
        (
            results
                .items
                .into_iter()
                .map(|track| AlbumCandidate {
                    uri: track.uri.clone(),
                    name: track.name.clone(),
                    artist: track.artist.clone(),
                    in_library: membership.contains(&track.uri),
                    track_uris: vec![track.uri.clone()],
                    track_names: vec![track.name.clone()],
                    track_artists: vec![track.artist],
                    track_albums: vec![track.alb],
                    track_durations: vec![track.duration_secs],
                    relation: None,
                })
                .collect(),
            source,
        )
    };
    let (result, projection) = plan.finish(candidates, &membership);
    let _lease = session.into_lease();
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let _transition = service.begin_collection_edit(batch_id).await?;
    service
        .set_match(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            batch_id,
            result,
        )
        .await?;
    drop(_transition);
    check_progress_owner(service, lastfm).await?;
    let page = service
        .page_for_work(
            batch_id,
            &projection.representative_artist,
            &projection.representative_album,
        )
        .await?;
    Ok((page, source))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn change_import_album_with_source<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    batch_id: u32,
    id: &str,
    query: &str,
    preview: impl FnOnce(&[crate::spotify_browse::SearchAlbum]),
) -> Result<(Option<ImportPageView>, retune_spotify::client::SearchSource), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    ensure_review_mutable(service).await?;
    let resolved_provider = {
        let guard = spotify_membership.lock().await;
        let (_, resolved_provider) = current_account_binding(
            service,
            lastfm,
            &guard,
            provider,
            connection_state,
            true,
            true,
            false,
        )
        .await?;
        drop(guard);
        resolved_provider.expect("required provider is resolved")
    };
    let session = service
        .snapshot_for_work()
        .await?
        .ok_or(MessageCode::ImportNotActive)?;
    let plan = AlbumPickerSearch::new(&session, batch_id, id, query)?;
    let (candidates, source) = if let Some(uri) = plan.direct_uri() {
        (
            vec![
                collection_album_candidate(
                    &fetch_complete_collection_album(resolved_provider.as_ref(), uri).await?,
                    &CollectionMembership::default(),
                )
                .matching,
            ],
            retune_spotify::client::SearchSource::Cache,
        )
    } else {
        album_candidates_with_source(
            resolved_provider.as_ref(),
            plan.term(),
            AlbumDiscovery::Manual,
            preview,
        )
        .await?
    };
    let projection = plan.projection().clone();
    let matches = plan.finish(candidates);
    let _lease = session.into_lease();
    let guard = spotify_membership.lock().await;
    let binding = current_account_binding(
        service,
        lastfm,
        &guard,
        provider,
        connection_state,
        false,
        true,
        false,
    )
    .await?
    .0;
    let _transition = service.begin_collection_edit(batch_id).await?;
    service
        .set_matches(
            &binding.lastfm_username,
            &binding.spotify_account_id,
            batch_id,
            matches,
            None,
        )
        .await?;
    drop(_transition);
    check_progress_owner(service, lastfm).await?;
    let page = service
        .page_for_work(
            batch_id,
            &projection.representative_artist,
            &projection.representative_album,
        )
        .await?;
    Ok((page, source))
}
