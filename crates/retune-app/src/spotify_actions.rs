//! Explicit Spotify library edits shared by interactive and import hosts.
use crate::{
    persistence::{LibraryOwner, OverlayStore, WritePolicy},
    spotify_browse::{self as provider, saved_album_record, AlbumContentError},
    spotify_session::SpotifySession,
    spotify_sync::{
        self as sync, spotify_new_track_identity, spotify_track_identity, MembershipGuard,
        SpotifyLibraryState,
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
    type Error: From<String> + Send;
    type Gate: Send + 'static;
    fn replace(
        &mut self,
        next: SpotifyLibraryState,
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
    membership: &M,
) -> Result<
    (
        Arc<SpotifyClient<HttpTransport>>,
        M::Guard,
        tokio::sync::OwnedRwLockReadGuard<()>,
    ),
    String,
> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let (guard, grant) = session
        .prepare_edit(revision, async { Ok::<_, String>(membership.lock().await) })
        .await?;
    Ok((provider, guard, grant))
}

pub async fn mutation_client(
    session: &SpotifySession,
) -> Result<
    (
        Arc<SpotifyClient<HttpTransport>>,
        tokio::sync::OwnedRwLockReadGuard<()>,
    ),
    String,
> {
    let provider = session.provider()?;
    let grant = session
        .commit_revision(session.revision_for(&provider)?)
        .await?;
    Ok((provider, grant))
}
pub fn album_id(uri: &str) -> Option<&str> {
    spotify_id(uri, "album").ok()
}
fn track_id(uri: &str) -> Option<&str> {
    spotify_id(uri, "track").ok()
}
pub fn validate_spotify_track_uris(uris: &[String]) -> Result<(), String> {
    if uris.len() > retune_spotify::client::MAX_LIBRARY_WRITE_URIS {
        return Err(format!(
            "Cannot add more than {} Spotify tracks at once.",
            retune_spotify::client::MAX_LIBRARY_WRITE_URIS
        ));
    }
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
    membership: &SpotifyLibraryState,
    uri: &str,
) -> Result<Option<u64>, String> {
    let Some(track) = library.get_by_uri(uri) else {
        return Ok(None);
    };
    let id = track.id;
    let canonical = track.uri.clone();
    let referenced = membership
        .saved_tracks
        .keys()
        .chain(
            membership
                .saved_albums
                .values()
                .flat_map(|album| &album.track_uris),
        )
        .any(|uri| library.canonical_uri(uri) == canonical);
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
        Err(AlbumContentError::Other(message)) => return Err(G::Error::from(message)),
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
    let current = membership.published();
    if let Err(error) = provider.save_to_library(&album_uris).await {
        return Err(cooldown_store.failure(error, None).await);
    }
    if current.state().is_exact() {
        let mut next = current.state().clone();
        next.add_saved_album(album_record);
        membership.replace(next).await?;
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
    cached_tracks: Vec<NewTrack>,
    added_at: u64,
) -> Result<Vec<u64>, G::Error> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let ((mut guard, prepared), _grant) = session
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
    commit_tracks(
        provider.as_ref(),
        &mut guard,
        library_owner,
        cooldown_store,
        prepared,
    )
    .await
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

async fn prepare_tracks<T: Transport, E: From<String>>(
    provider: &SpotifyClient<T>,
    library_owner: &LibraryOwner<impl OverlayStore, impl WritePolicy>,
    cooldown_store: &(impl ActionErrors<E> + Sync),
    uris: Vec<String>,
    cached_tracks: Vec<retune_core::model::NewTrack>,
    added_at: u64,
) -> Result<PreparedTracks, E> {
    let mut seen = HashSet::new();
    let uris = uris
        .into_iter()
        .filter(|uri| seen.insert(uri.clone()))
        .collect::<Vec<_>>();
    if uris.iter().any(|uri| track_id(uri).is_none()) {
        return Err("Expected Spotify track URIs".to_string().into());
    }
    let requested_uris = uris.clone();
    if requested_uris.is_empty() {
        return Ok(PreparedTracks {
            requested_uris,
            tracks: HashMap::new(),
            added_at,
        });
    }
    let initially_present = library_owner.read(|library| {
        let known = library
            .known_tracks()
            .map(|track| track.uri.as_str())
            .collect::<HashSet<_>>();
        requested_uris
            .iter()
            .filter(|uri| {
                known.contains(uri.as_str()) || known.contains(library.canonical_uri(uri))
            })
            .cloned()
            .collect::<HashSet<_>>()
    })?;
    let missing_uris = uris
        .into_iter()
        .filter(|uri| !initially_present.contains(uri))
        .collect::<Vec<_>>();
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
    let current = membership.published();
    let next = if current.state().is_exact() {
        let mut next = current.state().clone();
        for uri in &requested_uris {
            next.add_saved_track(uri.clone(), Some(added_at));
        }
        Some(next)
    } else {
        None
    };
    if let Err(error) = provider.save_to_library(&requested_uris).await {
        return Err(cooldown_store.failure(error, None).await);
    }
    if let Some(next) = next {
        membership.replace(next).await?;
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
                            "The local library changed while Spotify tracks were being saved; retry the action."
                                .to_string()
                        })?;
                        Ok(library.upsert(track).0)
                    })
                    .collect::<Result<Vec<_>, String>>()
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
    let current = membership.published();
    if !current.state().is_exact() {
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
        Err(AlbumContentError::Other(message)) => return Err(G::Error::from(message)),
    };
    let uris = tracks
        .iter()
        .map(|track| track.uri.clone())
        .collect::<Vec<_>>();
    let aliases = library_owner.read(|library| sync::spotify_track_aliases(library, &tracks))?;
    let album_uris = album_library_uris(&album.uri);
    remove_from_library(provider, cooldown_store, &album_uris, unix_now()).await?;
    let mut next = current.state().clone();
    next.saved_albums.remove(&album.uri);
    membership.replace(next).await?;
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
    let current = membership.published();
    if !current.state().is_exact() {
        return Err("Sync Spotify before removing a saved track so Retune can preserve tracks supplied by saved albums.".to_string().into());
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
    if current.state().saved_tracks.contains_key(&uri) {
        let mut next = current.state().clone();
        next.saved_tracks.remove(&uri);
        remove_from_library(
            provider,
            cooldown_store,
            std::slice::from_ref(&uri),
            unix_now(),
        )
        .await?;
        membership.replace(next).await?;
    }
    let gate = membership.take_gate();
    let published = membership.published();
    let (excluded, gate) = library_owner
        .mutate_async_owned(
            move |library| {
                apply_track_removal(
                    library,
                    published.state(),
                    aliases.get(&uri).unwrap_or(&uri),
                )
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
