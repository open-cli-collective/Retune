use super::service::ImportOwnerPhase;
use super::*;
use crate::message::{MessageCode, UserMessage};

#[cfg(test)]
pub(super) async fn automatic_collection_album_seed<T>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    artist: &str,
    album: &str,
    rows: &[SourceRow],
) -> Result<(Vec<CollectionAlbumCandidate>, Option<String>), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    automatic_collection_album_seed_with_source(provider, artist, album, rows)
        .await
        .map(|(candidates, selected_uri, _)| (candidates, selected_uri))
}

pub(super) async fn automatic_collection_album_seed_with_source<T>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    artist: &str,
    album: &str,
    rows: &[SourceRow],
) -> Result<
    (
        Vec<CollectionAlbumCandidate>,
        Option<String>,
        retune_spotify::client::SearchSource,
    ),
    UserMessage,
>
where
    T: retune_spotify::client::Transport,
{
    let (candidates, source) = album_candidates_with_source(
        provider,
        &album_search_term(artist, album),
        AlbumDiscovery::Automatic {
            album,
            artist,
            source_count: rows.len(),
        },
        |_| {},
    )
    .await?;
    let (candidates, selected) = collection_seed(album, rows, candidates);
    Ok((candidates, selected, source))
}

#[cfg(test)]
pub(super) async fn match_batch<T>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    artist: &str,
    album: &str,
    collection_shaped: bool,
    rows: &[SourceRow],
) -> Result<Vec<MatchResult>, UserMessage>
where
    T: retune_spotify::client::Transport,
{
    match_batch_with_source(provider, artist, album, collection_shaped, rows)
        .await
        .map(|(matches, _)| matches)
}

pub(super) async fn match_batch_with_source<T>(
    provider: &retune_spotify::client::SpotifyClient<T>,
    artist: &str,
    album: &str,
    collection_shaped: bool,
    rows: &[SourceRow],
) -> Result<(Vec<MatchResult>, retune_spotify::client::SearchSource), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    if album.is_empty() || collection_shaped {
        return Ok((Vec::new(), retune_spotify::client::SearchSource::Cache));
    }
    let search_term = album_search_term(artist, album);
    let (candidates, source) = album_candidates_with_source(
        provider,
        &search_term,
        AlbumDiscovery::Automatic {
            album,
            artist,
            source_count: rows.len(),
        },
        |_| {},
    )
    .await?;
    Ok((
        release_matches(album, rows, search_term, candidates),
        source,
    ))
}

pub(super) async fn current_matching_account<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    membership_guard: &crate::spotify_membership::SpotifyMembershipGuard,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: impl FnOnce() -> Result<bool, UserMessage>,
    require_provider: bool,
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
    let current = current_account_binding(
        service,
        lastfm,
        membership_guard,
        provider,
        connection_state,
        require_provider,
        false,
        false,
    )
    .await?;
    let Some(owner) = service.owner_phase().await else {
        return Err(MessageCode::ImportNotActive.into());
    };
    if !review_phase_allowed(owner.phase) {
        return Err(MessageCode::ImportNotActive
            .saying("Last.fm matching is available only after source review begins."));
    }
    Ok(current)
}

pub(super) fn owner_account_matches(
    owner: &ImportOwnerPhase,
    username: &str,
    spotify_account_id: &str,
    require_spotify_binding: bool,
) -> bool {
    owner.lastfm_username == username
        && owner
            .spotify_account_id
            .as_deref()
            .map_or(!require_spotify_binding, |bound| {
                bound == spotify_account_id
            })
}

pub(super) async fn cached_spotify_binding_is_current(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
) -> Result<Option<bool>, UserMessage> {
    let Some(owner) = service.owner_phase().await else {
        return Ok(Some(false));
    };
    let Some(expected) = owner.spotify_account_id.as_deref() else {
        return Ok(Some(true));
    };
    if different_account_connected(&owner, lastfm, spotify_membership).await {
        service.suspend_for_account_mismatch().await?;
        return Ok(Some(false));
    }
    if !review_phase_allowed(owner.phase) {
        return Ok(Some(false));
    }
    Ok(spotify_membership.inspect(|cached| cached_spotify_identity_matches(expected, cached)))
}

pub(super) fn known_account_id(library: &crate::store::SpotifyLibraryState) -> Option<String> {
    library.known_account().map(str::to_owned)
}

pub(super) fn cached_spotify_identity_matches(
    expected: &str,
    library: &crate::store::SpotifyLibraryState,
) -> Option<bool> {
    library.known_account().map(|account| account == expected)
}

#[cfg(test)]
pub(super) async fn lazy_match_page_with_search<T, F, FFut>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    key: &ReviewBatchKey,
    search: F,
) -> Result<Option<ImportPageView>, UserMessage>
where
    T: retune_spotify::client::Transport,
    F: FnOnce(Vec<SourceRow>) -> FFut,
    FFut: Future<Output = Result<Vec<MatchResult>, UserMessage>>,
{
    let prepared = lazy_match_page_with_search_source(
        service,
        lastfm,
        spotify_membership,
        provider,
        connection_state,
        key,
        |rows| async move {
            search(rows)
                .await
                .map(|matches| (matches, retune_spotify::client::SearchSource::Cache))
        },
    )
    .await?;
    if prepared.is_none() {
        return Ok(None);
    }
    service
        .page_for_work(key.batch_id, &key.artist, &key.album)
        .await
}

pub(super) async fn lazy_match_page_with_search_source<T, F, FFut>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    key: &ReviewBatchKey,
    search: F,
) -> Result<Option<(bool, retune_spotify::client::SearchSource)>, UserMessage>
where
    T: retune_spotify::client::Transport,
    F: FnOnce(Vec<SourceRow>) -> FFut,
    FFut: Future<
        Output = Result<(Vec<MatchResult>, retune_spotify::client::SearchSource), UserMessage>,
    >,
{
    let batch_id = key.batch_id;
    let album = key.album.as_str();
    let _match_guard = service.lazy_match_lock.lock().await;
    let Some((work, _lease)) = service.prepare_detail_search(key).await? else {
        return Ok(None);
    };
    let DetailSearch::Search(rows) = work else {
        let membership_guard = spotify_membership.lock().await;
        current_matching_account(
            service,
            lastfm,
            &membership_guard,
            provider,
            connection_state,
            false,
        )
        .await?;
        drop(membership_guard);
        return Ok(Some((false, retune_spotify::client::SearchSource::Cache)));
    };
    let initial_account = {
        let membership_guard = spotify_membership.lock().await;
        current_matching_account(
            service,
            lastfm,
            &membership_guard,
            provider,
            connection_state,
            false,
        )
        .await?
        .0
    };
    let row_tracks = if album.is_empty() {
        rows.iter()
            .map(|row| (row.stable_id.clone(), row.track.clone()))
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };
    let (results, source) = search(rows).await?;
    let results = if album.is_empty() {
        let current_session = service
            .snapshot_for_work()
            .await?
            .ok_or(MessageCode::ImportNotActive)?;
        results
            .into_iter()
            .map(|result| {
                let source_id = result.source_id.clone();
                preserve_match_selection(
                    result,
                    current_session.matches.get(&source_id),
                    &source_id,
                    row_tracks.get(&source_id).map(String::as_str).unwrap_or(""),
                )
            })
            .collect()
    } else {
        results
    };
    let membership_guard = spotify_membership.lock().await;
    let current_account = current_matching_account(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
    )
    .await?
    .0;
    if current_account != initial_account {
        service.suspend_for_account_mismatch().await?;
        return Err(
            MessageCode::ImportAccountMismatch.saying("The connected Spotify account changed while matching; the import is suspended for safety."),
        );
    }
    let default_count_mode = service
        .mappings_for(
            &current_account.lastfm_username,
            Some(&current_account.spotify_account_id),
        )
        .await?
        .default_count_mode;
    service
        .set_matches(
            &current_account.lastfm_username,
            &current_account.spotify_account_id,
            batch_id,
            results,
            Some(default_count_mode),
        )
        .await?;
    Ok(Some((true, source)))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn lazy_seed_collection_page<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    cooldown_store: &crate::store::FsCooldownStore,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    key: &ReviewBatchKey,
) -> Result<(bool, bool), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    let batch_id = key.batch_id;
    let artist = key.artist.as_str();
    let album = key.album.as_str();
    // ponytail: one importer-wide lock; use per-batch locks only if throughput requires it.
    let _match_guard = service.lazy_match_lock.lock().await;
    let session = service
        .snapshot_for_work()
        .await?
        .ok_or(MessageCode::ImportNotActive)?;
    let Some(rows) = collection_album_seed_rows(&session, batch_id, artist, album) else {
        let membership_guard = spotify_membership.lock().await;
        current_matching_account(
            service,
            lastfm,
            &membership_guard,
            provider,
            connection_state,
            false,
        )
        .await?;
        return Ok((false, false));
    };
    let (initial_account, resolved_provider) = {
        let membership_guard = spotify_membership.lock().await;
        current_matching_account(
            service,
            lastfm,
            &membership_guard,
            provider,
            connection_state,
            true,
        )
        .await?
    };
    let target = CollectionTarget::capture(&session, batch_id, artist)?;
    drop(session);
    let (candidates, selected_uri, source) = automatic_collection_album_seed_with_source(
        resolved_provider
            .as_ref()
            .expect("collection seeding requires a provider")
            .as_ref(),
        artist,
        album,
        &rows,
    )
    .await?;
    clear_search_quota(cooldown_store, source)?;
    let membership_guard = spotify_membership.lock().await;
    let current_account = current_matching_account(
        service,
        lastfm,
        &membership_guard,
        provider,
        connection_state,
        false,
    )
    .await?
    .0;
    if current_account != initial_account {
        service.suspend_for_account_mismatch().await?;
        return Err(
            MessageCode::ImportAccountMismatch.saying("The connected Spotify account changed while matching; the import is suspended for safety."),
        );
    }
    let membership = collection_membership_from(library, spotify_membership);
    let mappings = service
        .mappings_for(
            &current_account.lastfm_username,
            Some(&current_account.spotify_account_id),
        )
        .await?;
    service
        .seed_collection_albums(
            &current_account.lastfm_username,
            &current_account.spotify_account_id,
            target,
            candidates,
            selected_uri,
            &membership,
            &mappings,
        )
        .await?;
    Ok((
        true,
        source == retune_spotify::client::SearchSource::Network,
    ))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn lazy_match_page<T>(
    service: &Service,
    lastfm: &crate::lastfm::connection::Service,
    spotify_membership: &crate::spotify_membership::SpotifyMembership,
    library: &crate::store::LibraryState,
    cooldown_store: &crate::store::FsCooldownStore,
    provider: &impl Fn() -> Result<Arc<retune_spotify::client::SpotifyClient<T>>, UserMessage>,
    connection_state: &impl Fn() -> Result<bool, UserMessage>,
    key: ReviewBatchKey,
    intent: DetailIntent,
) -> Result<(Option<ImportPageView>, bool, bool), UserMessage>
where
    T: retune_spotify::client::Transport,
{
    let batch_id = key.batch_id;
    let artist = key.artist.as_str();
    let album = key.album.as_str();
    let Some((
        DetailWork {
            seed,
            needs_match,
            collection_owner,
        },
        _lease,
    )) = service.classify_detail(&key).await?
    else {
        return Ok((None, false, false));
    };
    let (changed, network_search) = if seed {
        lazy_seed_collection_page(
            service,
            lastfm,
            spotify_membership,
            library,
            cooldown_store,
            provider,
            connection_state,
            &key,
        )
        .await?
    } else if !needs_match {
        if cached_spotify_binding_is_current(service, lastfm, spotify_membership).await?
            == Some(false)
        {
            return Ok((None, false, false));
        }
        if let Some(owner) = collection_owner {
            let (cached_membership_stale, _) = service
                .read_review(|session| {
                    spotify_membership.inspect(|membership_snapshot| {
                        !membership_snapshot.is_exact()
                            || session.collection_album_matches.get(&batch_id).is_some_and(
                                |state| {
                                    state.cached_candidates.iter().any(|candidate| {
                                        candidate.matching.in_library
                                            != membership_snapshot
                                                .saved_albums
                                                .contains_key(&candidate.matching.uri)
                                    })
                                },
                            )
                    })
                })
                .await?;
            if cached_membership_stale {
                let _membership_guard = spotify_membership.lock().await;
                let membership = collection_membership_from(library, spotify_membership);
                let mappings = service
                    .mappings_for(&owner.username, Some(&owner.account_id))
                    .await?;
                service
                    .rerank_cached_detail(&owner, &membership, &mappings)
                    .await?;
            }
        }
        (false, false)
    } else {
        let Some((changed, source)) = lazy_match_page_with_search_source(
            service,
            lastfm,
            spotify_membership,
            provider,
            connection_state,
            &key,
            |rows| async move {
                let provider = provider()?;
                match_batch_with_source(provider.as_ref(), artist, album, false, &rows).await
            },
        )
        .await?
        else {
            return Ok((None, false, false));
        };
        clear_search_quota(cooldown_store, source)?;
        (
            changed,
            source == retune_spotify::client::SearchSource::Network,
        )
    };
    let page = match intent {
        DetailIntent::Open => service.page_for_work(batch_id, artist, album).await?,
        DetailIntent::Prepare => None,
    };
    Ok((page, changed, network_search))
}

#[cfg(test)]
pub(super) fn historical_count_for_target(
    session: &LastFmImportSessionV2,
    target_uri: &str,
    current_rows: &[&SourceRow],
) -> u64 {
    historical_counts_for_targets(
        session,
        &BTreeMap::from([(target_uri.to_owned(), current_rows.to_vec())]),
    )[target_uri]
}
