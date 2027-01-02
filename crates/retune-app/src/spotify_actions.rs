//! Explicit Spotify library edits shared by interactive and import hosts.
pub(crate) mod writes;
use crate::{
    message::{MessageCode, UserMessage},
    persistence::{LibraryOwner, OverlayStore, WritePolicy},
    spotify_browse::{self as provider, saved_album_record, AlbumContentError},
    spotify_session::SpotifySession,
    spotify_sync::{
        self as sync, spotify_new_track_identity, spotify_track_identity, MembershipEdit,
        MembershipGuard, PublishedMembership,
    },
};
use retune_core::model::{Library, NewTrack, SourceId, TrackRecord};
use retune_spotify::{
    client::{Album, HttpTransport, SpotifyClient, Transport},
    spotify_id,
};
use std::future::Future;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// Hand the serialization gate to blocking writes so cancellation cannot release it early.
pub trait ActionGuard: MembershipGuard {
    type Error: From<String> + From<UserMessage> + Send;
    type Gate: Send + 'static;
    fn edit(
        &mut self,
        edit: MembershipEdit,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
    fn take_gate(&mut self) -> Self::Gate;
    fn restore_gate(&mut self, gate: Self::Gate);
}
pub trait ActionErrors<E> {
    fn failure(
        &self,
        error: retune_spotify::Error,
        now: Option<u64>,
    ) -> impl Future<Output = E> + Send;
}
pub async fn membership_edit<M: sync::Membership>(
    session: &SpotifySession,
    revision: u64,
    membership: &M,
) -> Result<
    (
        Arc<SpotifyClient<HttpTransport>>,
        M::Guard,
        tokio::sync::OwnedRwLockReadGuard<()>,
    ),
    UserMessage,
> {
    let provider = session.provider()?;
    let (guard, grant) = session
        .prepare_edit(revision, async {
            Ok::<_, UserMessage>(membership.lock().await)
        })
        .await?;
    Ok((provider, guard, grant))
}

pub async fn mutation_client(
    session: &SpotifySession,
    revision: u64,
) -> Result<
    (
        Arc<SpotifyClient<HttpTransport>>,
        tokio::sync::OwnedRwLockReadGuard<()>,
    ),
    UserMessage,
> {
    let provider = session.provider()?;
    let grant = session.commit_revision(revision).await?;
    Ok((provider, grant))
}
pub fn album_id(uri: &str) -> Option<&str> {
    spotify_id(uri, "album").ok()
}
fn track_id(uri: &str) -> Option<&str> {
    spotify_id(uri, "track").ok()
}
pub fn validate_spotify_track_uris(uris: &[String]) -> Result<(), UserMessage> {
    if uris.iter().any(|uri| track_id(uri).is_none()) {
        return Err("Expected Spotify track URIs".into());
    }
    Ok(())
}

pub fn album_library_uris(uri: &str) -> Vec<String> {
    vec![uri.to_owned()]
}

fn album_track_uris(album: &Album) -> Vec<String> {
    album
        .tracks
        .as_ref()
        .into_iter()
        .flat_map(|page| &page.items)
        .map(|track| track.uri.clone())
        .collect()
}

pub fn preserve_track_before_removal(library: &mut Library, uri: &str) {
    // Keep history durable before the remote write. If later local persistence
    // fails, a complete sync must not prune this still-visible entry.
    let existing = library.get_by_uri(uri).map(|track| NewTrack {
        uri: track.uri.clone(),
        source: track.source,
        ..NewTrack::default()
    });
    if let Some(track) = existing {
        library.add_retune_track(track);
    }
}

/// Reconcile an explicit unsave after Spotify membership has been persisted.
/// A retry is safe even when the previous call finished the remote write only.
pub fn apply_track_removal(
    library: &mut Library,
    membership: &PublishedMembership,
    uri: &str,
) -> Result<Option<u64>, UserMessage> {
    let Some(track) = library.get_by_uri(uri) else {
        return Ok(None);
    };
    let id = track.id;
    let canonical = track.uri.clone();
    // The alias map already resolves merged sources directly to their survivor.
    let saved = |source: &str| {
        membership.state().saved_tracks.contains_key(source)
            || membership.albums_for_track(source).next().is_some()
    };
    let referenced = saved(&canonical)
        || library
            .track_aliases()
            .iter()
            .any(|(source, target)| target == &canonical && saved(source));
    if referenced {
        library
            .set_track_enabled(id, false)
            .map_err(|error| error.to_string())?;
    } else {
        library.remove_tracks(&[id])?;
    }
    Ok(Some(id.0))
}

fn spotify_track_match<'a>(library: &'a Library, incoming: &NewTrack) -> Option<&'a TrackRecord> {
    if let Some(track) = library.get_by_uri(&incoming.uri) {
        return Some(track);
    }
    let incoming_identity = spotify_new_track_identity(incoming);
    library
        .known_tracks()
        .find(|existing| {
            existing.uri == incoming.uri
                || (existing.name == incoming.name
                    && incoming_identity.is_some()
                    && spotify_track_identity(existing).as_ref() == incoming_identity.as_ref())
        })
        .map(|track| library.get_by_uri(&track.uri).unwrap_or(track))
}

pub async fn remove_from_library<T: Transport, E>(
    provider: &SpotifyClient<T>,
    cooldown_store: &(impl ActionErrors<E> + Sync),
    uris: &[String],
    now: u64,
) -> Result<(), E> {
    match provider.remove_from_library(uris).await {
        Ok(()) => Ok(()),
        Err(error) => Err(cooldown_store.failure(error, Some(now)).await),
    }
}

pub struct AlbumSaveResult {
    pub album_uri: String,
}

// The locked variant preserves those explicit dependencies for its single caller.
#[allow(clippy::too_many_arguments)]
pub async fn save_album_locked<T: Transport, G: ActionGuard>(
    provider: &SpotifyClient<T>,
    membership: &mut G,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    uri: &str,
    name: &str,
    artist: &str,
    added_at: u64,
) -> Result<AlbumSaveResult, G::Error> {
    album_id(uri).ok_or_else(|| "Expected a Spotify album URI".to_string())?;
    let (album, mut tracks) = match provider::album_content(provider, uri, Some(added_at)).await {
        Ok(content) => content,
        Err(AlbumContentError::Spotify(error)) => {
            return Err(cooldown_store.failure(error, None).await)
        }
        Err(AlbumContentError::Other(message)) => return Err(message.into()),
    };
    for track in &mut tracks {
        if track.alb.is_empty() {
            track.alb = name.to_owned();
        }
        if track.art.is_empty() {
            track.art = artist.to_owned();
        }
    }
    let track_uris = album_track_uris(&album);
    let album_record = saved_album_record(&album, track_uris, Some(added_at));
    let album_uris = vec![album.uri.clone()];
    if let Err(error) = provider.save_to_library(&album_uris).await {
        return Err(cooldown_store.failure(error, None).await);
    }
    if membership.published().state().is_exact() {
        membership
            .edit(MembershipEdit::SaveAlbum(album_record))
            .await?;
    }
    let gate = membership.take_gate();
    let ((), gate) = library_owner
        .mutate_async_owned(
            move |library| {
                for track in tracks {
                    if spotify_track_match(library, &track)
                        .is_none_or(|existing| existing.uri == track.uri)
                    {
                        library.upsert(track);
                    }
                }
                Ok(())
            },
            gate,
        )
        .await
        .map_err(G::Error::from)?;
    membership.restore_gate(gate);
    Ok(AlbumSaveResult {
        album_uri: album.uri,
    })
}

struct PreparedTracks {
    requested_uris: Vec<String>,
    tracks: HashMap<String, NewTrack>,
    added_at: u64,
}

/// Interactive saves can be cancelled during both gate acquisition and metadata reads.
pub async fn save_tracks<G: ActionGuard>(
    session: &SpotifySession,
    membership: &impl sync::Membership<Guard = G>,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    uris: Vec<String>,
    cached_tracks: impl FnOnce(&[String]) -> Vec<NewTrack>,
    revision: u64,
) -> Result<(Vec<u64>, G, tokio::sync::OwnedRwLockReadGuard<()>), G::Error> {
    let provider = session.provider()?;
    // Playlist lookup can walk the entire cache. Keep it outside the gate.
    // prepare_tracks rechecks the current catalog under the gate and fetches
    // any newly missing metadata from the provider.
    let missing = missing_tracks(&library_owner.browse_snapshot(), &uris);
    let cached_tracks = if missing.is_empty() {
        vec![]
    } else {
        cached_tracks(&missing)
    };
    let added_at = crate::unix_now();
    let ((mut guard, prepared), grant) = session
        .prepare_edit(revision, async {
            let guard = membership.lock().await;
            let prepared = prepare_tracks(
                provider.as_ref(),
                library_owner,
                cooldown_store,
                uris,
                cached_tracks,
                added_at,
            )
            .await?;
            Ok::<_, G::Error>((guard, prepared))
        })
        .await?;
    let ids = commit_tracks(
        provider.as_ref(),
        &mut guard,
        library_owner,
        cooldown_store,
        prepared,
    )
    .await?;
    Ok((ids, guard, grant))
}

pub async fn save_tracks_locked<T: Transport, G: ActionGuard>(
    provider: &SpotifyClient<T>,
    membership: &mut G,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    uris: Vec<String>,
    cached_tracks: Vec<retune_core::model::NewTrack>,
    added_at: u64,
) -> Result<Vec<u64>, G::Error> {
    let prepared = prepare_tracks(
        provider,
        library_owner,
        cooldown_store,
        uris,
        cached_tracks,
        added_at,
    )
    .await?;
    commit_tracks(
        provider,
        membership,
        library_owner,
        cooldown_store,
        prepared,
    )
    .await
}

// A warm browse index covers active rows only. Check archives separately
// and retain both the raw and canonical identity for merged recordings.
fn missing_tracks(view: &crate::library::BrowseSnapshot, uris: &[String]) -> Vec<String> {
    let library = view.library();
    let warm = view.has_uri_index();
    let mut candidates = uris.iter().filter(|uri| {
        !warm || (view.resolved_track(uri).is_none() && view.track_at_uri(uri).is_none())
    });
    let active = (!warm).then(|| library.tracks().iter());
    let mut rows = active
        .into_iter()
        .flatten()
        .chain(library.archived_tracks());
    if uris.len() == 1 {
        let Some(uri) = candidates.next() else {
            return vec![];
        };
        let canonical = library.canonical_uri(uri);
        return if rows.any(|row| row.uri == *uri || row.uri == canonical) {
            vec![]
        } else {
            vec![uri.clone()]
        };
    }
    let candidates = candidates.collect::<Vec<_>>();
    if candidates.is_empty() {
        return vec![];
    }
    let wanted = candidates
        .iter()
        .flat_map(|uri| [uri.as_str(), library.canonical_uri(uri)])
        .collect::<HashSet<_>>();
    let present = rows
        .map(|row| row.uri.as_str())
        .filter(|uri| wanted.contains(uri))
        .collect::<HashSet<_>>();
    candidates
        .into_iter()
        .filter(|uri| {
            !present.contains(uri.as_str()) && !present.contains(library.canonical_uri(uri))
        })
        .cloned()
        .collect()
}

async fn prepare_tracks<T: Transport, E: From<String> + From<UserMessage>>(
    provider: &SpotifyClient<T>,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<E> + Sync),
    uris: Vec<String>,
    cached_tracks: Vec<NewTrack>,
    added_at: u64,
) -> Result<PreparedTracks, E> {
    let mut uris = uris;
    if uris.len() > 1 {
        let mut seen = HashSet::new();
        uris.retain(|uri| seen.insert(uri.clone()));
    }
    if uris.iter().any(|uri| track_id(uri).is_none()) {
        return Err("Expected Spotify track URIs".to_string().into());
    }
    let requested_uris = uris;
    let missing_uris = missing_tracks(&library_owner.browse_snapshot(), &requested_uris);
    let mut tracks = cached_tracks
        .into_iter()
        .map(|mut track| {
            track.added_at = Some(added_at);
            (track.uri.clone(), track)
        })
        .collect::<HashMap<_, _>>();
    for uri in &missing_uris {
        if let Some(track) = tracks.get_mut(uri) {
            if track.cat == retune_core::UNCATEGORIZED {
                if let Some(genre) = provider.cached_track_genre(uri) {
                    track.cat = genre;
                }
            }
            continue;
        }
        let track = match provider
            .track(track_id(uri).expect("validated above"))
            .await
        {
            Ok(track) => track,
            Err(error) => return Err(cooldown_store.failure(error, None).await),
        };
        let mut normalized = retune_spotify::normalize::track(&track, None, None);
        if let Some(genre) = provider.cached_track_genre(uri) {
            normalized.cat = genre;
        }
        normalized.added_at = Some(added_at);
        tracks.insert(uri.clone(), normalized);
    }
    Ok(PreparedTracks {
        requested_uris,
        tracks,
        added_at,
    })
}

async fn commit_tracks<T: Transport, G: ActionGuard>(
    provider: &SpotifyClient<T>,
    membership: &mut G,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    prepared: PreparedTracks,
) -> Result<Vec<u64>, G::Error> {
    let PreparedTracks {
        requested_uris,
        mut tracks,
        added_at,
    } = prepared;
    if requested_uris.is_empty() {
        return Ok(vec![]);
    }
    if let Err(error) = provider.save_to_library(&requested_uris).await {
        return Err(cooldown_store.failure(error, None).await);
    }
    if membership.published().state().is_exact() {
        membership
            .edit(MembershipEdit::SaveTracks {
                uris: requested_uris.clone(),
                added_at,
            })
            .await?;
    }
    let gate = membership.take_gate();
    let result = library_owner
        .mutate_async_owned(
            move |library| {
                requested_uris
                    .iter()
                    .map(|uri| {
                        library.restore_track(uri);
                        if let Some(track) = library.get_by_uri(uri) {
                            return Ok(track.id.0);
                        }
                        let track = tracks.remove(uri).ok_or_else(|| {
                            MessageCode::LibraryChanged.saying("The local library changed while Spotify tracks were being saved; retry the action.")
                        })?;
                        Ok(library.upsert(track).0)
                    })
                    .collect::<Result<Vec<_>, UserMessage>>()
            },
            gate,
        )
        .await
        .map_err(G::Error::from)?;
    membership.restore_gate(result.1);
    Ok(result.0)
}

pub async fn remove_album<T: Transport, G: ActionGuard>(
    provider: &SpotifyClient<T>,
    membership: &mut G,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    uri: String,
    unix_now: impl Fn() -> u64,
) -> Result<(), G::Error> {
    album_id(&uri).ok_or_else(|| "Expected a Spotify album URI".to_string())?;
    if !membership.published().state().is_exact() {
        remove_from_library(
            provider,
            cooldown_store,
            &album_library_uris(&uri),
            unix_now(),
        )
        .await?;
        return Ok(());
    }
    let (album, tracks) = match provider::album_content(provider, &uri, None).await {
        Ok(content) => content,
        Err(AlbumContentError::Spotify(error)) => {
            return Err(cooldown_store.failure(error, None).await)
        }
        Err(AlbumContentError::Other(message)) => return Err(message.into()),
    };
    let uris = tracks
        .iter()
        .map(|track| track.uri.clone())
        .collect::<Vec<_>>();
    let aliases = library_owner.read(|library| sync::spotify_track_aliases(library, &tracks))?;
    let album_uris = album_library_uris(&album.uri);
    remove_from_library(provider, cooldown_store, &album_uris, unix_now()).await?;
    membership
        .edit(MembershipEdit::RemoveAlbum(album.uri))
        .await?;
    let published = membership.published();
    let gate = membership.take_gate();
    let ((), gate) = library_owner
        .mutate_async_owned(
            move |library| {
                sync::prune_unreferenced_spotify_tracks_with_aliases(
                    library,
                    published.state(),
                    &uris,
                    &aliases,
                );
                Ok(())
            },
            gate,
        )
        .await?;
    membership.restore_gate(gate);
    Ok(())
}
pub async fn remove_track<T: Transport, G: ActionGuard>(
    provider: &SpotifyClient<T>,
    membership: &mut G,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<G::Error> + Sync),
    uri: String,
    unix_now: impl Fn() -> u64,
) -> Result<Option<u64>, G::Error> {
    let id = track_id(&uri).ok_or_else(|| "Expected a Spotify track URI".to_string())?;
    if !membership.published().state().is_exact() {
        return Err(UserMessage::from(MessageCode::SpotifyNotSynced).into());
    }
    let needs_alias = library_owner.read(|library| {
        !library.known_tracks().any(|track| track.uri == uri)
            && library.tracks().iter().any(|track| {
                track.source == SourceId::Music && track.uri.starts_with("spotify:track:")
            })
    })?;
    let aliases = if needs_alias {
        let remote_track = match provider.track(id).await {
            Ok(track) => track,
            Err(error) => return Err(cooldown_store.failure(error, None).await),
        };
        let candidate = retune_spotify::normalize::track(&remote_track, None, None);
        library_owner.read(|library| {
            sync::spotify_track_aliases(library, std::slice::from_ref(&candidate))
        })?
    } else {
        std::collections::HashMap::new()
    };
    let local_uri = aliases.get(&uri).unwrap_or(&uri).clone();
    let gate = membership.take_gate();
    let ((), gate) = library_owner
        .mutate_async_owned(
            move |library| {
                preserve_track_before_removal(library, &local_uri);
                Ok(())
            },
            gate,
        )
        .await?;
    membership.restore_gate(gate);
    if membership
        .published()
        .state()
        .saved_tracks
        .contains_key(&uri)
    {
        remove_from_library(
            provider,
            cooldown_store,
            std::slice::from_ref(&uri),
            unix_now(),
        )
        .await?;
        membership
            .edit(MembershipEdit::RemoveTrack(uri.clone()))
            .await?;
    }
    let gate = membership.take_gate();
    let published = membership.published();
    let (excluded, gate) = library_owner
        .mutate_async_owned(
            move |library| {
                apply_track_removal(library, &published, aliases.get(&uri).unwrap_or(&uri))
            },
            gate,
        )
        .await?;
    membership.restore_gate(gate);
    Ok(excluded)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn save_preflight_handles_cold_and_indexed_aliases_and_removed_rows() {
        use retune_core::model::{MergePlayCount, TrackMergeOptions, TrackMergeTarget};
        let mut library = Library::new();
        library.add_all((0..50_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            ..Default::default()
        }));
        let ids = [
            library.tracks()[0].id,
            library.tracks()[1].id,
            library.tracks()[2].id,
        ];
        library
            .merge_tracks(
                &ids[..2],
                TrackMergeTarget::Existing(ids[0]),
                TrackMergeOptions {
                    edit: Default::default(),
                    rating: None,
                    play_count: MergePlayCount::Highest,
                    merged_at: 123,
                },
            )
            .unwrap();
        library.remove_tracks(&ids[2..]).unwrap();
        let view = crate::library::LibrarySession::new(library).browse_snapshot(None);
        let uris = [0, 1, 2, 49999, 50000].map(|n| format!("spotify:track:{n}"));
        for warm in [false, true] {
            if warm {
                assert!(view.track_at_uri(&uris[3]).is_some());
            }
            for uri in &uris[..4] {
                assert!(missing_tracks(&view, std::slice::from_ref(uri)).is_empty());
            }
            assert_eq!(missing_tracks(&view, &uris), uris[4..]);
            assert_eq!(missing_tracks(&view, &uris[4..]), uris[4..]);
            assert_eq!(view.has_uri_index(), warm);
        }
    }

    #[test]
    #[ignore = "release album save matching timings"]
    fn audit_save_matching() {
        let mut library = Library::new();
        let song = |i| NewTrack {
            uri: format!("spotify:track:{i}"),
            name: format!("Song {i}"),
            art: "Artist".into(),
            alb: "Album".into(),
            source: SourceId::Music,
            ..Default::default()
        };
        library.add_all((0..50_000).map(song));
        let album = (50_000..50_012).map(song).collect::<Vec<_>>();
        let run = || {
            album
                .iter()
                .filter(|t| spotify_track_match(&library, t).is_some())
                .count()
        };
        assert_eq!(run(), 0);
        let mut samples = (0..15)
            .map(|_| {
                let start = std::time::Instant::now();
                std::hint::black_box(run());
                start.elapsed()
            })
            .collect::<Vec<_>>();
        samples.sort();
        eprintln!("SAVE match {:?}", samples[7]);
    }
}
