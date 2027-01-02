//! Spotify result projection and browsing independent of the desktop runtime.
mod navigation;
mod route;
pub use route::{SpotifyBackTarget, SpotifyRoute, SpotifyRouteAction, SpotifyRouteRequest};
pub(crate) mod reads;
pub use navigation::{SpotifyHistory, SpotifyQuery};
mod search;
mod selection;
use crate::{
    library::BrowseSnapshot,
    library_view::{rating_view, RatingView},
    message::{MessageCode, UserMessage},
    spotify_sync::{SavedAlbumRecord, SpotifyLibraryState},
};
use retune_core::model::{AlbumKey, Library, NewTrack, Rating, SourceId};
use retune_spotify::{
    client::{Album, Artist, HttpTransport, Image, Page, SearchSource, SpotifyClient, Transport},
    spotify_id,
};
pub use search::{SpotifyReleases, SpotifySearch, SpotifySearchPage};
pub use selection::SpotifyTracks;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

mod artists;
pub use artists::RecentArtists;

const SEARCH_PAGE_SIZE: u32 = 10;
/// Album search metadata before the provider supplies its tracks.
#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SearchAlbum {
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub year: Option<String>,
    pub image_url: Option<String>,
    pub album_type: Option<String>,
    pub track_count: u32,
    pub in_library: bool,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SearchArtist {
    pub id: String,
    pub name: String,
    /// The first one Spotify names.
    pub genre: Option<String>,
    pub followers: Option<u64>,
    pub image_url: Option<String>,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct ArtistAlbumsPage {
    pub albums: Vec<SearchAlbum>,
    pub next_offset: Option<u32>,
    pub total: u32,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SearchTrack {
    pub uri: String,
    pub name: String,
    pub artist: String,
    #[serde(rename = "album")]
    pub alb: String,
    pub duration_secs: u64,
    pub image_url: Option<String>,
    pub album_uri: Option<String>,
    pub in_library: bool,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
#[schemars(rename = "{T}Group")]
pub struct SearchGroup<T> {
    pub items: Vec<T>,
    pub total: u32,
    pub next_offset: Option<u32>,
}

#[derive(
    Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub artists: SearchGroup<SearchArtist>,
    pub albums: SearchGroup<SearchAlbum>,
    pub tracks: SearchGroup<SearchTrack>,
}

pub struct SearchResultsWithSource {
    pub results: SearchResults,
    pub source: SearchSource,
}

pub fn title_case(value: &str) -> String {
    value
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn artist_genre(artist: &Artist) -> Option<String> {
    artist.genres.first().map(|genre| title_case(genre))
}

fn artist_followers(artist: &Artist) -> Option<u64> {
    let followers = artist.followers.as_ref()?;
    Some(followers.total)
}

fn search_artist(artist: Artist) -> SearchArtist {
    SearchArtist {
        genre: artist_genre(&artist),
        followers: artist_followers(&artist),
        image_url: image_url(&artist.images),
        id: artist.id,
        name: artist.name,
    }
}

pub fn image_url(images: &[Image]) -> Option<String> {
    image_url_at_least(images, 64)
}

pub fn image_url_at_least(images: &[Image], min_width: u32) -> Option<String> {
    select_image(
        images.iter().map(|image| (image.width, image.url.as_str())),
        min_width,
    )
}

pub(crate) fn select_image<'a>(
    images: impl Iterator<Item = (Option<u32>, &'a str)> + Clone,
    min_width: u32,
) -> Option<String> {
    images
        .clone()
        .filter(|(width, _)| width.is_some_and(|w| w >= min_width))
        .min_by_key(|(width, _)| *width)
        .or_else(|| images.max_by_key(|(width, _)| *width))
        .map(|(_, url)| url.to_owned())
}

fn album_track_count(album: &Album) -> u32 {
    album.total_tracks.max(
        album
            .tracks
            .as_ref()
            .map(|tracks| tracks.total)
            .unwrap_or_default(),
    )
}

fn search_album(album: Album) -> SearchAlbum {
    SearchAlbum {
        artist: album
            .artists
            .first()
            .map(|artist| artist.name.clone())
            .unwrap_or_default(),
        year: album
            .release_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .map(str::to_owned),
        image_url: image_url(&album.images),
        album_type: album.album_type.as_deref().map(title_case),
        track_count: album_track_count(&album),
        in_library: false,
        uri: album.uri,
        name: album.name,
    }
}

pub fn saved_album_record(
    album: &Album,
    track_uris: Vec<String>,
    added_at: Option<u64>,
) -> SavedAlbumRecord {
    SavedAlbumRecord {
        uri: album.uri.clone(),
        name: album.name.clone(),
        artists: album
            .artists
            .iter()
            .map(|artist| artist.name.clone())
            .collect(),
        release_date: album.release_date.clone(),
        album_type: album.album_type.clone(),
        added_at,
        track_uris,
    }
}

fn search_group<T, U>(page: Page<T>, offset: u32, map: impl FnMut(T) -> U) -> SearchGroup<U> {
    let count = (page.items.len() + page.skipped) as u32;
    SearchGroup {
        items: page.items.into_iter().map(map).collect(),
        total: page.total,
        next_offset: (page.next.is_some() && count > 0).then_some(offset + count),
    }
}

pub async fn search_with_source<T: Transport>(
    client: &SpotifyClient<T>,
    query: &str,
    offset: u32,
) -> Result<SearchResultsWithSource, UserMessage> {
    let response = SpotifyClient::search_with_types_with_source(
        client,
        query,
        "artist,album,track",
        offset,
        SEARCH_PAGE_SIZE,
    )
    .await?;
    let results = response.results;
    Ok(SearchResultsWithSource {
        results: SearchResults {
            artists: search_group(results.artists, offset, search_artist),
            albums: search_group(results.albums, offset, search_album),
            tracks: search_group(results.tracks, offset, |track| SearchTrack {
                uri: track.uri,
                name: track.name,
                artist: track
                    .artists
                    .first()
                    .map(|artist| artist.name.clone())
                    .unwrap_or_default(),
                alb: track
                    .album
                    .as_ref()
                    .map(|album| album.name.clone())
                    .unwrap_or_default(),
                duration_secs: track.duration_ms.unwrap_or_default() / 1_000,
                image_url: track
                    .album
                    .as_ref()
                    .and_then(|album| image_url(&album.images)),
                album_uri: track.album.map(|album| album.uri),
                in_library: false,
            }),
        },
        source: response.source,
    })
}

pub async fn search_albums_with_source<T: Transport>(
    client: &SpotifyClient<T>,
    query: &str,
) -> Result<(SearchGroup<SearchAlbum>, SearchSource), UserMessage> {
    let response =
        SpotifyClient::search_with_types_with_source(client, query, "album", 0, SEARCH_PAGE_SIZE)
            .await?;
    Ok((
        search_group(response.results.albums, 0, search_album),
        response.source,
    ))
}

pub async fn search_tracks_with_source<T: Transport>(
    client: &SpotifyClient<T>,
    query: &str,
) -> Result<(SearchGroup<SearchTrack>, SearchSource), UserMessage> {
    let response =
        SpotifyClient::search_with_types_with_source(client, query, "track", 0, SEARCH_PAGE_SIZE)
            .await?;
    Ok((
        search_group(response.results.tracks, 0, |track| SearchTrack {
            uri: track.uri,
            name: track.name,
            artist: track
                .artists
                .first()
                .map(|artist| artist.name.clone())
                .unwrap_or_default(),
            alb: track
                .album
                .as_ref()
                .map(|album| album.name.clone())
                .unwrap_or_default(),
            duration_secs: track.duration_ms.unwrap_or_default() / 1_000,
            image_url: track
                .album
                .as_ref()
                .and_then(|album| image_url(&album.images)),
            album_uri: track.album.map(|album| album.uri),
            in_library: false,
        }),
        response.source,
    ))
}

pub async fn album_tracks<T: Transport>(
    client: &SpotifyClient<T>,
    album: &str,
) -> Result<Vec<NewTrack>, UserMessage> {
    album_content(client, album, None)
        .await
        .map(|(_, tracks)| tracks)
        .map_err(|error| match error {
            AlbumContentError::Spotify(error) => error.into(),
            AlbumContentError::Other(message) => message.into(),
        })
}

#[derive(Debug)]
pub enum AlbumContentError {
    Spotify(retune_spotify::Error),
    Other(String),
}

impl std::fmt::Display for AlbumContentError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spotify(error) => error.fmt(formatter),
            Self::Other(message) => formatter.write_str(message),
        }
    }
}

pub async fn album_content<T: Transport>(
    client: &SpotifyClient<T>,
    album: &str,
    added_at: Option<u64>,
) -> Result<(Album, Vec<NewTrack>), AlbumContentError> {
    let album = SpotifyClient::album(
        client,
        spotify_id(album, "album").map_err(AlbumContentError::Other)?,
    )
    .await
    .map_err(AlbumContentError::Spotify)?;
    let normalized: Vec<NewTrack> = album
        .tracks
        .as_ref()
        .map(|page| {
            page.items
                .iter()
                .map(|track| NewTrack {
                    added_at,
                    ..retune_spotify::normalize::track(track, None, Some(&album))
                })
                .collect()
        })
        .unwrap_or_default();
    let tracks = normalized
        .into_iter()
        .map(|mut pending| {
            if let Some(genre) = client.cached_track_genre(&pending.uri) {
                pending.cat = genre;
            }
            pending
        })
        .collect();
    Ok((album, tracks))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CooldownKind {
    Transient,
    Quota,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Cooldown {
    pub kind: CooldownKind,
    pub deadline: u64,
}

pub trait ArtistCooldowns: Sync {
    fn active(
        &self,
        now: u64,
    ) -> impl std::future::Future<Output = Result<Option<Cooldown>, UserMessage>> + Send;
    fn record(
        &self,
        endpoint: &str,
        kind: CooldownKind,
        deadline: u64,
        now: u64,
    ) -> impl std::future::Future<Output = Result<(), UserMessage>> + Send;
}

pub async fn artist_releases<T: Transport>(
    provider: &SpotifyClient<T>,
    cooldown_store: &impl ArtistCooldowns,
    artist_id: &str,
    offset: u32,
    now: u64,
    format_time: impl Fn(u64) -> String,
) -> Result<ArtistAlbumsPage, UserMessage> {
    if let Some(cooldown) = cooldown_store.active(now).await? {
        let time = format_time(cooldown.deadline);
        let quota_exhausted = cooldown.kind == CooldownKind::Quota;
        return Err(limited(quota_exhausted, Some(cooldown.deadline)).saying(
            if quota_exhausted {
                format!("Spotify Development Mode quota is still exhausted; try artist albums again {time}.")
            } else {
                format!("Spotify artist albums are rate limited; try again {time}.")
            },
        ));
    }
    match artist_albums_page(provider, artist_id, offset).await {
        Ok(page) => Ok(page),
        Err(retune_spotify::Error::RateLimited {
            endpoint,
            retry_after_secs,
        }) => {
            let deadline = now.saturating_add(retry_after_secs);
            cooldown_store
                .record(&endpoint, CooldownKind::Transient, deadline, now)
                .await?;
            Err(limited(false, Some(deadline)).saying(format!(
                "Spotify artist albums are rate limited; try again {}.",
                format_time(deadline)
            )))
        }
        Err(retune_spotify::Error::QuotaExceeded {
            endpoint,
            retry_after_secs,
        }) => {
            if let Some(retry_after_secs) = retry_after_secs {
                let deadline = now.saturating_add(retry_after_secs);
                cooldown_store
                    .record(&endpoint, CooldownKind::Quota, deadline, now)
                    .await?;
                Err(limited(true, Some(deadline)).saying(format!(
                    "Spotify Development Mode quota is exhausted; try artist albums again {}.",
                    format_time(deadline)
                )))
            } else {
                Err(limited(true, None).saying("Spotify Development Mode quota is exhausted; try artist albums again after Spotify resets it."))
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn limited(quota_exhausted: bool, resume_at: Option<u64>) -> MessageCode {
    MessageCode::SpotifyLimited {
        quota_exhausted,
        resume_at,
    }
}

pub async fn artist_albums_page<T: Transport>(
    client: &SpotifyClient<T>,
    artist: &str,
    offset: u32,
) -> retune_spotify::Result<ArtistAlbumsPage> {
    let page = client
        .artist_albums(
            spotify_id(artist, "artist").map_err(retune_spotify::Error::InvalidRequest)?,
            offset,
            SEARCH_PAGE_SIZE,
        )
        .await?;
    let count = (page.items.len() + page.skipped) as u32;
    Ok(ArtistAlbumsPage {
        albums: page.items.into_iter().map(search_album).collect(),
        next_offset: (page.next.is_some() && count > 0).then_some(offset + count),
        total: page.total,
    })
}

#[derive(Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPageTrackView {
    pub uri: String,
    pub name: String,
    pub track_no: Option<u32>,
    pub duration_secs: u64,
    pub enabled: bool,
    pub track_id: Option<u64>,
    pub saved_individually: bool,
    pub rating: Option<RatingView>,
}

#[derive(Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPageView {
    pub uri: String,
    pub name: String,
    pub artist: String,
    pub artist_id: String,
    pub album_type: String,
    pub year: Option<String>,
    pub image_url: Option<String>,
    pub total_duration_secs: u64,
    pub saved_album: bool,
    pub content_complete: bool,
    pub added_at: Option<u64>,
    pub album_rating: Option<u8>,
    pub tracks: Vec<AlbumPageTrackView>,
}

#[derive(Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ArtistPageView {
    pub id: String,
    pub name: String,
    /// The first one Spotify names.
    pub genre: Option<String>,
    pub followers: Option<u64>,
    pub image_url: Option<String>,
}

use crate::{spotify_session::SpotifySession, spotify_sync::PublishedMembership};
use std::sync::Arc;

pub async fn search_page<F: std::future::Future<Output = Result<(), UserMessage>>>(
    session: &SpotifySession,
    query: &str,
    offset: u32,
    network_success: impl FnOnce(SearchSource) -> F,
    snapshot: impl FnOnce() -> (BrowseSnapshot, Arc<PublishedMembership>),
) -> Result<SearchResults, UserMessage> {
    retune_spotify::client::validate_search_input(query, offset)?;
    if query.trim().is_empty() {
        return Ok(SearchResults {
            artists: SearchGroup {
                items: vec![],
                total: 0,
                next_offset: None,
            },
            albums: SearchGroup {
                items: vec![],
                total: 0,
                next_offset: None,
            },
            tracks: SearchGroup {
                items: vec![],
                total: 0,
                next_offset: None,
            },
        });
    }
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let query = query.trim();
    let key = reads::Key(revision, query.to_owned(), offset);
    search_results(
        session,
        key,
        async {
            if !provider.load_tokens().await?.is_some() {
                return Err(
                    MessageCode::SpotifyNotConnected.saying("Connect to Spotify to search.")
                );
            }
            search_with_source(provider.as_ref(), query, offset).await
        },
        network_success,
        snapshot,
    )
    .await
}

async fn search_results<F: std::future::Future<Output = Result<(), UserMessage>>>(
    session: &SpotifySession,
    key: reads::Key,
    load: impl std::future::Future<Output = Result<SearchResultsWithSource, UserMessage>>,
    network_success: impl FnOnce(SearchSource) -> F,
    snapshot: impl FnOnce() -> (BrowseSnapshot, Arc<PublishedMembership>),
) -> Result<SearchResults, UserMessage> {
    let revision = key.0;
    let mut results = session
        .searches
        .run(key, async {
            let response = load.await?;
            if response.source == SearchSource::Network {
                let _grant = session.commit_revision(revision).await?;
                network_success(response.source).await?;
            }
            Ok(response.results)
        })
        .await?;
    let _grant = session.commit_revision(revision).await?;
    let (library, membership) = snapshot();
    mark_album_membership(
        library.library(),
        membership.state(),
        &mut results.albums.items,
    );
    mark_track_membership(&library, membership.state(), &mut results.tracks.items);
    Ok(results)
}

pub async fn album_page(
    session: &SpotifySession,
    uri: &str,
    snapshot: impl FnOnce() -> (BrowseSnapshot, Arc<PublishedMembership>),
) -> Result<AlbumPageView, UserMessage> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let id = spotify_id(uri, "album")?;
    album_results(
        session,
        reads::Key(revision, id.to_owned(), 0),
        async { Ok(provider.album(id).await?) },
        snapshot,
    )
    .await
}

async fn album_results(
    session: &SpotifySession,
    key: reads::Key,
    load: impl std::future::Future<Output = Result<Album, UserMessage>>,
    snapshot: impl FnOnce() -> (BrowseSnapshot, Arc<PublishedMembership>),
) -> Result<AlbumPageView, UserMessage> {
    let revision = key.0;
    let album = session.albums.run(key, load).await?;
    let _grant = session.commit_revision(revision).await?;
    let (library, membership) = snapshot();
    Ok(album_page_view(&library, membership.state(), album))
}

pub fn mark_album_membership(
    library: &Library,
    spotify_library: &SpotifyLibraryState,
    albums: &mut [SearchAlbum],
) {
    if spotify_library.is_exact() {
        for album in albums {
            album.in_library = spotify_library.saved_albums.contains_key(&album.uri);
        }
        return;
    }
    // Before the first complete sync, count the requested artist/title pairs once.
    let mut counts = HashMap::new();
    for album in albums.iter() {
        counts.insert((album.artist.as_str(), album.name.as_str()), 0usize);
    }
    if counts.is_empty() {
        return;
    }
    for track in library
        .tracks()
        .iter()
        .filter(|t| t.source == SourceId::Music)
    {
        if let Some(count) = counts.get_mut(&(track.art.as_str(), track.alb.as_str())) {
            *count += 1;
        }
    }
    let saved = albums
        .iter()
        .map(|a| {
            a.track_count > 0
                && counts[&(a.artist.as_str(), a.name.as_str())] >= a.track_count as usize
        })
        .collect::<Vec<_>>();
    for (album, saved) in albums.iter_mut().zip(saved) {
        album.in_library = saved;
    }
}

pub fn mark_track_membership(
    library: &BrowseSnapshot,
    spotify_library: &SpotifyLibraryState,
    tracks: &mut [SearchTrack],
) {
    for track in tracks {
        track.in_library = if spotify_library.is_exact() {
            spotify_library.saved_tracks.contains_key(&track.uri)
        } else {
            library
                .resolved_track(&track.uri)
                .is_some_and(|candidate| candidate.source == SourceId::Music)
        };
    }
}

pub fn album_page_view(
    view: &BrowseSnapshot,
    spotify_library: &SpotifyLibraryState,
    album: Album,
) -> AlbumPageView {
    let artist = album.artists.first();
    let artist_name = artist.map(|artist| artist.name.clone()).unwrap_or_default();
    let total_duration_secs = album
        .tracks
        .as_ref()
        .into_iter()
        .flat_map(|page| &page.items)
        .map(|track| track.duration_ms.unwrap_or_default())
        .sum::<u64>()
        / 1_000;
    let library = view.library();
    let items = album
        .tracks
        .as_ref()
        .map(|p| p.items.as_slice())
        .unwrap_or_default();
    let mut matches = items
        .iter()
        .map(|track| view.resolved_track(&track.uri))
        .collect::<Vec<_>>();
    // Only unresolved tracks need the alternate-release match. Preserve the
    // first active match for each complete Spotify identity. Exact URIs
    // and persistent aliases were already resolved above.
    if matches.iter().any(Option::is_none) {
        let hidden = library
            .removed_tracks()
            .iter()
            .map(|track| track.uri.as_str())
            .collect::<std::collections::HashSet<_>>();
        let candidates = items
            .iter()
            .zip(&matches)
            .map(|(track, m)| {
                // An explicitly hidden recording cannot fall through to a
                // similar active release. Its provider membership stays exact.
                (m.is_none() && !hidden.contains(library.canonical_uri(&track.uri)))
                    .then(|| retune_spotify::normalize::track(track, None, Some(&album)))
            })
            .collect::<Vec<_>>();
        let names = candidates
            .iter()
            .flatten()
            .map(|t| t.name.as_str())
            .collect::<std::collections::HashSet<_>>();
        let mut identities = HashMap::new();
        for (i, track) in candidates.iter().enumerate() {
            if let Some(key) = track
                .as_ref()
                .and_then(crate::spotify_sync::spotify_new_track_identity)
            {
                identities.entry(key).or_insert_with(Vec::new).push(i);
            }
        }
        for record in library.known_tracks() {
            if identities.is_empty() {
                break;
            }
            if !names.contains(record.name.as_str()) {
                continue;
            }
            let Some(key) = crate::spotify_sync::spotify_track_identity(record) else {
                continue;
            };
            let std::collections::hash_map::Entry::Occupied(entry) = identities.entry(key) else {
                continue;
            };
            // Archived metadata can identify an alternate edition, but only
            // an active survivor may supply its ID, rating and enabled state.
            let Some(active) = view.resolved_track(&record.uri) else {
                continue;
            };
            for i in entry.remove() {
                matches[i] = Some(active);
            }
        }
    }
    let local_added_at = matches
        .iter()
        .flatten()
        .filter_map(|record| record.added_at)
        .min();
    let tracks = items
        .iter()
        .zip(matches)
        .map(|(track, local)| {
            let uri = track.uri.clone();
            AlbumPageTrackView {
                uri: uri.clone(),
                name: track.name.clone(),
                track_no: track.track_number,
                duration_secs: track.duration_ms.unwrap_or_default() / 1_000,
                enabled: local.is_none_or(|track| track.enabled),
                track_id: local.map(|track| track.id.0),
                saved_individually: if spotify_library.is_exact() {
                    spotify_library.saved_tracks.contains_key(&uri)
                } else {
                    local.is_some()
                },
                rating: local.and_then(|track| library.effective_rating(track).map(rating_view)),
            }
        })
        .collect::<Vec<_>>();
    let content_complete =
        !tracks.is_empty() && tracks.iter().all(|track| track.track_id.is_some());
    let saved_album = if spotify_library.is_exact() {
        spotify_library.saved_albums.contains_key(&album.uri)
    } else {
        content_complete
    };
    let added_at = spotify_library
        .is_exact()
        .then(|| {
            spotify_library
                .saved_albums
                .get(&album.uri)
                .and_then(|album| album.added_at)
        })
        .flatten()
        .or(local_added_at);
    let album_rating = content_complete
        .then(|| {
            library.album_rating(&AlbumKey {
                source: SourceId::Music,
                art: artist_name.clone(),
                alb: album.name.clone(),
            })
        })
        .flatten()
        .map(Rating::stars);
    AlbumPageView {
        uri: album.uri,
        name: album.name,
        artist: artist_name,
        artist_id: artist.map(|artist| artist.id.clone()).unwrap_or_default(),
        album_type: title_case(album.album_type.as_deref().unwrap_or("album")),
        year: album
            .release_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .map(str::to_owned),
        image_url: image_url_at_least(&album.images, 640),
        total_duration_secs,
        saved_album,
        content_complete,
        added_at,
        album_rating,
        tracks,
    }
}

pub fn required_artist_follow_state(
    artist_id: &str,
    result: retune_spotify::Result<bool>,
) -> Result<bool, UserMessage> {
    result.map_err(|error| {
        UserMessage::from(error).worded(|error| {
            format!("Could not read Spotify follow state for artist {artist_id}: {error}")
        })
    })
}

/// Follow state is separate, so an artist we know opens without a request and
/// a refused follow lookup cannot hide the page.
pub async fn artist_page(
    session: &SpotifySession,
    artist_id: &str,
) -> Result<ArtistPageView, UserMessage> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let artist = provider.artist(spotify_id(artist_id, "artist")?).await?;
    let _grant = session.commit_revision(revision).await?;
    Ok(ArtistPageView {
        genre: artist_genre(&artist),
        followers: artist_followers(&artist),
        image_url: image_url(&artist.images),
        id: artist.id,
        name: artist.name,
    })
}

pub async fn artist_following(
    session: &SpotifySession,
    artist_id: &str,
    now: u64,
) -> Result<bool, UserMessage> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let id = spotify_id(artist_id, "artist")?;
    let following = session
        .recent_artists()
        .visit(revision, id)
        .following(provider.as_ref(), id, now)
        .await?;
    let _grant = session.commit_revision(revision).await?;
    Ok(following)
}

/// By name.
pub async fn followed_artists(
    session: &SpotifySession,
    now: u64,
) -> Result<Arc<[SearchArtist]>, UserMessage> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let artists = session
        .recent_artists()
        .followed(revision)
        .artists(provider.as_ref(), now)
        .await?;
    let _grant = session.commit_revision(revision).await?;
    Ok(artists)
}

/// The caller holds the grant that came with `provider`.
pub async fn follow_artist(
    session: &SpotifySession,
    provider: &SpotifyClient<HttpTransport>,
    artist_id: &str,
    follow: bool,
    now: u64,
) -> Result<(), UserMessage> {
    let id = spotify_id(artist_id, "artist")?;
    let revision = session.revision_for(provider)?;
    session
        .recent_artists()
        .follow(provider, revision, id, follow, now)
        .await
}

pub async fn artist_albums(
    session: &SpotifySession,
    cooldowns: &impl ArtistCooldowns,
    artist_id: &str,
    offset: u32,
    now: u64,
    format_time: impl Fn(u64) -> String,
    snapshot: impl FnOnce() -> (BrowseSnapshot, Arc<PublishedMembership>),
) -> Result<ArtistAlbumsPage, UserMessage> {
    let provider = session.provider()?;
    let revision = session.revision_for(&provider)?;
    let id = spotify_id(artist_id, "artist")?;
    let outcome = session
        .recent_artists()
        .visit(revision, id)
        .releases(provider.as_ref(), cooldowns, id, offset, now, format_time)
        .await;
    let _grant = session.commit_revision(revision).await?;
    let mut page = outcome?;
    let (library, membership) = snapshot();
    mark_album_membership(library.library(), membership.state(), &mut page.albums);
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn blank_search_needs_no_session_or_snapshots() {
        let result = search_page(
            &SpotifySession::default(),
            "  ",
            0,
            |_| async { panic!("unexpected quota change") },
            || panic!("unexpected library read"),
        )
        .await
        .unwrap();
        assert!(
            result.tracks.items.is_empty()
                && result.albums.items.is_empty()
                && result.artists.items.is_empty()
        );
    }

    fn snapshot(saved: bool) -> (BrowseSnapshot, Arc<PublishedMembership>) {
        let library = crate::library::LibrarySession::new(Library::new());
        let mut state = SpotifyLibraryState {
            account_id: "test".into(),
            complete: true,
            ..Default::default()
        };
        if saved {
            let uri = "spotify:album:a".to_string();
            state.saved_albums.insert(
                uri.clone(),
                Arc::new(SavedAlbumRecord {
                    uri,
                    name: "a".into(),
                    artists: vec![],
                    release_date: None,
                    album_type: None,
                    added_at: None,
                    track_uris: vec![],
                }),
            );
        }
        (
            library.browse_snapshot(None),
            PublishedMembership::new(state),
        )
    }

    #[tokio::test]
    async fn overlapping_browse_reads_share_network_work_but_project_each_snapshot() {
        use std::cell::Cell;
        let session = SpotifySession::default();
        let searches = Cell::new(0);
        let quota = Cell::new(0);
        let albums = Cell::new(0);
        let key = || reads::Key(session.revision(), "a".into(), 0);
        let search = |saved| {
            search_results(
                &session,
                key(),
                async {
                    searches.set(searches.get() + 1);
                    tokio::task::yield_now().await;
                    let fixture: serde_json::Value =
                        serde_json::from_str(include_str!("spotify_browse/search-pages.json"))
                            .unwrap();
                    Ok(SearchResultsWithSource {
                        results: serde_json::from_value(fixture["head"].clone()).unwrap(),
                        source: SearchSource::Network,
                    })
                },
                |_| async {
                    quota.set(quota.get() + 1);
                    Ok(())
                },
                move || snapshot(saved),
            )
        };
        let album = |saved| {
            album_results(
                &session,
                key(),
                async {
                    albums.set(albums.get() + 1);
                    tokio::task::yield_now().await;
                    Ok(serde_json::from_value(
                        serde_json::json!({"id":"a","uri":"spotify:album:a","name":"a"}),
                    )
                    .unwrap())
                },
                move || snapshot(saved),
            )
        };
        let (a, b, c, d) =
            tokio::try_join!(search(false), search(true), album(false), album(true)).unwrap();
        assert_eq!((searches.get(), quota.get(), albums.get()), (1, 1, 1));
        assert!(!a.albums.items[0].in_library && b.albums.items[0].in_library);
        assert!(!c.saved_album && d.saved_album);

        // Let the initializer publish, then change accounts before the
        // second caller can consume the already shared result.
        let mut first = Box::pin(search(false));
        let mut later = Box::pin(search(true));
        let mut album_first = Box::pin(album(false));
        let mut album_later = Box::pin(album(true));
        assert!(futures_util::poll!(&mut first).is_pending());
        assert!(futures_util::poll!(&mut later).is_pending());
        assert!(futures_util::poll!(&mut album_first).is_pending());
        assert!(futures_util::poll!(&mut album_later).is_pending());
        first.await.unwrap();
        album_first.await.unwrap();
        session.invalidate().await;
        assert_eq!(
            later.await.unwrap_err(),
            UserMessage::from(MessageCode::SpotifyConnectionChanged)
        );
        assert_eq!(
            album_later.await.unwrap_err(),
            UserMessage::from(MessageCode::SpotifyConnectionChanged)
        );
        assert_eq!((searches.get(), quota.get(), albums.get()), (2, 2, 2));
    }
}
