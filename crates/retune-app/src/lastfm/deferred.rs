//! Spotify library saves for accepted batches. Play counts and edits are
//! local, so a Spotify limit only postpones the save.
use super::{
    review::{collection_selected_albums, decision_batch, model::*},
    storage::DeferredSaves,
};
use crate::message::UserMessage;
use crate::persistence::{LibraryState, OverlayStore, WritePolicy};
use retune_core::model::{NewTrack, SourceId};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    future::Future,
    ops::Deref,
};

pub trait SaveHost: Sync {
    /// Keeps the connected Spotify account from changing while it is held.
    type Account: Send;
    /// The limit Spotify applies to library saves right now.
    fn limit(&self) -> Result<Option<ApplyFailure>, UserMessage>;
    /// Save the plan's albums and tracks to the Spotify library.
    fn save(
        &self,
        account: &mut Self::Account,
        plan: &ApplyPlan,
    ) -> impl Future<Output = Result<(), ApplyFailure>> + Send;
}

/// Saves a batch the user just accepted.
pub trait UpstreamHost: SaveHost {
    type Review: Deref<Target = LastFmImportSessionV2> + Send + Sync;
    /// Fail if other accounts are connected than the plan was made for.
    fn verify_accounts(
        &self,
        account: &Self::Account,
        plan: &ApplyPlan,
    ) -> impl Future<Output = Result<(), ApplyFailure>> + Send;
    fn review(&self) -> impl Future<Output = Result<Option<Self::Review>, UserMessage>> + Send;
    fn now(&self) -> u64;
}

/// Sends the saves that waited.
pub trait ResendHost: SaveHost {
    fn lock_account(&self) -> impl Future<Output = (Self::Account, String)> + Send;
}

/// Save now, or queue the save if Spotify is limiting them. `Ok` means the
/// local stages can go ahead.
pub async fn save_or_postpone<H: UpstreamHost, S: OverlayStore, P: WritePolicy, Q: WritePolicy>(
    host: &H,
    library: &LibraryState<S, P>,
    waiting: &DeferredSaves<Q>,
    account: &mut H::Account,
    plan: &ApplyPlan,
) -> Result<(), ApplyFailure> {
    let limited = match host.limit()? {
        Some(limited) if plan.membership != ApplyMembership::None => {
            host.verify_accounts(account, plan).await?;
            limited
        }
        _ => match host.save(account, plan).await {
            Err(limited) if limited.is_spotify_limit() => limited,
            saved => return saved,
        },
    };
    if !materialize(host, library, plan).await? {
        return Err(limited);
    }
    waiting
        .add(ApplyPlan {
            batch_source_ids: Vec::new(),
            updates: Vec::new(),
            mappings: Vec::new(),
            ..plan.clone()
        })
        .await?;
    log::warn!(
        target: "lastfm_import",
        "batch={} applied without its Spotify save, which waits for the limit to end (until {:?}): {}",
        plan.batch_id,
        limited.retry_at,
        limited.message
    );
    Ok(())
}

/// Add the plan's new tracks from the saved matches. Returns false, with
/// nothing added, if Retune has no details for one of them.
async fn materialize<H: UpstreamHost, S: OverlayStore, P: WritePolicy>(
    host: &H,
    library: &LibraryState<S, P>,
    plan: &ApplyPlan,
) -> Result<bool, ApplyFailure> {
    let missing = library.owner().read(|library| {
        let known = library
            .known_tracks()
            .map(|track| track.uri.as_str())
            .collect::<HashSet<_>>();
        edited_uris(plan)
            .into_iter()
            .filter(|uri| {
                !known.contains(uri.as_str()) && !known.contains(library.canonical_uri(uri))
            })
            .collect::<Vec<_>>()
    })?;
    if missing.is_empty() {
        return Ok(true);
    }
    let mut cached = host
        .review()
        .await?
        .map(|review| cached_tracks(&review, plan, host.now()))
        .unwrap_or_default();
    let (mut tracks, mut unknown) = (Vec::new(), Vec::new());
    for uri in missing {
        match cached.remove(uri) {
            Some(track) => tracks.push(track),
            None => unknown.push(uri),
        }
    }
    if !unknown.is_empty() {
        log::warn!(
            target: "lastfm_import",
            "batch={} must wait for Spotify: no saved details for {unknown:?}",
            plan.batch_id
        );
        return Ok(false);
    }
    library
        .mutate_async(move |library| {
            library.upsert_all(tracks);
            Ok(())
        })
        .await?;
    Ok(true)
}

/// Send waiting saves for the connected account until a limit or failure.
/// Returns how many were sent.
pub async fn send_waiting<H: ResendHost, P: WritePolicy>(
    host: &H,
    waiting: &DeferredSaves<P>,
) -> Result<usize, UserMessage> {
    let mut sent = 0;
    while waiting.waiting() > 0 {
        let (mut account, account_id) = host.lock_account().await;
        let Some((id, plan)) = waiting.next(&account_id).await else {
            break;
        };
        if host.limit()?.is_some() {
            break;
        }
        let saved = host.save(&mut account, &plan).await;
        drop(account);
        if let Err(failure) = saved {
            log::warn!(
                target: "lastfm_import",
                "waiting Spotify save batch={} failed and stays queued: code={:?} retry_at={:?} {}",
                plan.batch_id,
                failure.code,
                failure.retry_at,
                failure.message
            );
            // It must not hold up the rest.
            waiting.move_last(id).await;
            break;
        }
        waiting.remove(id).await?;
        log::info!(target: "lastfm_import", "waiting Spotify save sent batch={}", plan.batch_id);
        sent += 1;
    }
    Ok(sent)
}

fn plan_category(plan: &ApplyPlan) -> &str {
    plan.options
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|genre| !genre.is_empty())
        .unwrap_or(retune_core::UNCATEGORIZED)
}

fn add_cached_tracks(
    tracks: &mut BTreeMap<String, NewTrack>,
    wanted: &BTreeSet<&String>,
    matching: &AlbumCandidate,
    category: &str,
    added_at: u64,
    details: impl Fn(usize) -> (Option<u32>, Option<String>),
) {
    for (index, uri) in matching.track_uris.iter().enumerate() {
        if !wanted.contains(uri) || tracks.contains_key(uri) {
            continue;
        }
        let Some(name) = matching
            .track_names
            .get(index)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let (track_no, release_date) = details(index);
        tracks.insert(
            uri.clone(),
            NewTrack {
                uri: uri.clone(),
                source: SourceId::Music,
                cat: category.to_owned(),
                art: matching
                    .track_artists
                    .get(index)
                    .filter(|artist| !artist.is_empty())
                    .unwrap_or(&matching.artist)
                    .clone(),
                alb: matching
                    .track_albums
                    .get(index)
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&matching.name)
                    .clone(),
                name: name.clone(),
                duration: std::time::Duration::from_secs(
                    matching
                        .track_durations
                        .get(index)
                        .copied()
                        .unwrap_or_default(),
                ),
                track_no,
                disc_no: None,
                added_at: Some(added_at),
                release_date,
                kind: Some("Spotify".into()),
                bitrate_kbps: None,
            },
        );
    }
}

pub fn cached_collection_tracks(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    added_at: u64,
) -> Vec<NewTrack> {
    let wanted = plan.metadata_uris.iter().collect::<BTreeSet<_>>();
    let mut tracks = BTreeMap::new();
    let Some(batch) = decision_batch(session, plan) else {
        return Vec::new();
    };
    for album in collection_selected_albums(session, batch.page) {
        add_cached_tracks(
            &mut tracks,
            &wanted,
            &album.matching,
            plan_category(plan),
            added_at,
            |index| {
                (
                    album.track_numbers.get(index).copied().flatten(),
                    album.release_date.clone(),
                )
            },
        );
    }
    tracks.into_values().collect()
}

/// Every track this plan edits that the saved matches can describe.
fn cached_tracks(
    session: &LastFmImportSessionV2,
    plan: &ApplyPlan,
    added_at: u64,
) -> BTreeMap<String, NewTrack> {
    let mut tracks = cached_collection_tracks(session, plan, added_at)
        .into_iter()
        .map(|track| (track.uri.clone(), track))
        .collect();
    let wanted = edited_uris(plan);
    for result in plan
        .committed_ids
        .iter()
        .filter_map(|id| session.matches.get(id))
    {
        for candidate in result.candidates.iter() {
            add_cached_tracks(
                &mut tracks,
                &wanted,
                candidate,
                plan_category(plan),
                added_at,
                |_| (None, None),
            );
        }
    }
    tracks
}

fn edited_uris(plan: &ApplyPlan) -> BTreeSet<&String> {
    plan.metadata_uris
        .iter()
        .chain(plan.updates.iter().map(|update| &update.uri))
        .collect()
}
