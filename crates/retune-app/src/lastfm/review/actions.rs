use super::*;
use crate::message::{MessageCode, UserMessage};
#[allow(clippy::too_many_arguments)]
pub fn apply_review_action(
    session: Option<LastFmImportSessionV2>,
    persisted: PersistedLastFmMappings,
    username: &str,
    spotify_account_id: &str,
    batch_id: u32,
    action: ReviewAction,
    artist: &str,
    album: &str,
) -> Result<(LastFmImportSessionV2, PersistedLastFmMappings), UserMessage> {
    let Some(mut session) = session else {
        return Err(MessageCode::ImportNotActive.into());
    };
    if session.lastfm_username != username
        || session
            .spotify_account_id
            .as_deref()
            .is_some_and(|bound| bound != spotify_account_id)
        || !review_phase_allowed(session.phase)
    {
        return Err(MessageCode::ImportNotActive
            .saying("The Last.fm import is no longer active for this account or phase."));
    }
    if session.spotify_account_id.is_none() {
        session.spotify_account_id = Some(spotify_account_id.to_owned());
    }
    let Some(batch) = requested_batch(&session, batch_id, artist, album) else {
        return Err(MessageCode::ImportBatchNotFound.into());
    };
    if batch.custom
        && matches!(
            action,
            ReviewAction::IgnoreAlbum | ReviewAction::IgnoreArtist
        )
    {
        return Err(MessageCode::ImportNotForThisBatch
            .saying("Album- and artist-wide ignore are unavailable for a custom batch."));
    }
    let batch_ids = &batch.source_ids;
    let scoped_ids = match action {
        ReviewAction::IgnoreAlbum | ReviewAction::Restore | ReviewAction::SkipAlbum => {
            batch_scope_source_ids(&session, &batch)
        }
        _ => Vec::new(),
    };
    match action {
        ReviewAction::ArchiveBatch => {
            session
                .archived_source_ids
                .extend(batch_ids.iter().cloned());
        }
        ReviewAction::IgnoreAlbum => {
            for source_id in &scoped_ids {
                if is_actionable(&session, source_id) {
                    session.decisions.insert(
                        source_id.clone(),
                        RowDecision {
                            status: RowStatus::IgnoredAlbum,
                        },
                    );
                }
            }
        }
        ReviewAction::IgnoreArtist => ignore_artist(&mut session, artist),
        ReviewAction::SkipAlbum => {
            for source_id in &scoped_ids {
                if is_actionable(&session, source_id) {
                    session.decisions.insert(
                        source_id.clone(),
                        RowDecision {
                            status: RowStatus::Skipped,
                        },
                    );
                }
            }
        }
        ReviewAction::UnarchiveBatch => {
            for source_id in batch_ids {
                session.archived_source_ids.remove(source_id);
            }
        }
        ReviewAction::Restore => {
            for source_id in &scoped_ids {
                let decision = default_decision(&session, source_id);
                if matches!(
                    decision.status,
                    RowStatus::IgnoredAlbum | RowStatus::Skipped
                ) {
                    session
                        .decisions
                        .insert(source_id.clone(), RowDecision::default());
                }
            }
        }
    }
    update_review_phase(&mut session);
    if matches!(
        action,
        ReviewAction::ArchiveBatch | ReviewAction::SkipAlbum | ReviewAction::UnarchiveBatch
    ) {
        return Ok((session, persisted));
    }
    if persisted
        .lastfm_username
        .as_deref()
        .is_some_and(|existing| existing != username)
        || persisted
            .spotify_account_id
            .as_deref()
            .is_some_and(|existing| existing != spotify_account_id)
    {
        return Err(MessageCode::ImportAccountMismatch
            .saying("Last.fm mappings belong to another account and are dormant."));
    }
    let mut mappings = persisted.mappings;
    match action {
        ReviewAction::ArchiveBatch | ReviewAction::UnarchiveBatch => unreachable!(),
        ReviewAction::IgnoreAlbum => mappings
            .ignored_albums
            .extend(source_album_keys_for_ids(&session, &scoped_ids)),
        ReviewAction::Restore => {
            for key in source_album_keys_for_ids(&session, &scoped_ids) {
                mappings.ignored_albums.remove(&key);
            }
        }
        ReviewAction::IgnoreArtist => {
            mappings
                .ignored_artists
                .insert(super::normalize_for_match(artist));
        }
        ReviewAction::SkipAlbum => unreachable!(),
    }
    Ok((
        session,
        PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some(username.to_owned()),
            spotify_account_id: Some(spotify_account_id.to_owned()),
            dormant: false,
            mappings,
        },
    ))
}

pub fn batch_scope_source_ids(session: &LastFmImportSessionV2, batch: &ImportBatch) -> Vec<String> {
    if batch.custom {
        return batch.source_ids.clone();
    }
    let rows_by_id = source_row_map(session);
    let target = batch_projection(batch, &batch_rows(batch, &rows_by_id));
    review_batches_for_read(session)
        .iter()
        .filter(|candidate| {
            let candidate_projection =
                batch_projection(candidate, &batch_rows(candidate, &rows_by_id));
            candidate_projection.collection_shaped == target.collection_shaped
                && candidate_projection.representative_artist == target.representative_artist
                && candidate_projection.representative_album == target.representative_album
        })
        .flat_map(|candidate| candidate.source_ids.iter().cloned())
        .collect()
}

pub fn source_album_keys_for_ids(
    session: &LastFmImportSessionV2,
    source_ids: &[String],
) -> BTreeSet<String> {
    let rows = source_row_map(session);
    let identities = source_ids
        .iter()
        .filter_map(|id| rows.get(id.as_str()))
        .map(|row| (row.artist.as_str(), row.album.as_str()))
        .collect::<BTreeSet<_>>();
    let has_named_album = identities.iter().any(|(_, album)| !album.is_empty());
    identities
        .into_iter()
        .filter(|(_, album)| !has_named_album || !album.is_empty())
        .map(|(artist, album)| source_album_key(artist, album))
        .collect()
}

pub fn ignore_artist(session: &mut LastFmImportSessionV2, artist: &str) {
    let ids = session
        .rows
        .iter()
        .filter(|row| row.artist == artist && is_actionable(session, &row.stable_id))
        .map(|row| row.stable_id.clone())
        .collect::<Vec<_>>();
    for id in ids {
        session.decisions.insert(
            id,
            RowDecision {
                status: RowStatus::IgnoredArtist,
            },
        );
    }
}
