//! What the current Spotify connection already loaded for recently opened
//! artists. Going back to one of them should not spend requests or lose pages.
use super::{
    artist_releases, required_artist_follow_state, search_artist, ArtistAlbumsPage,
    ArtistCooldowns, SearchAlbum, SearchArtist,
};
use crate::message::UserMessage;
use retune_spotify::client::{SpotifyClient, Transport};
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::Mutex as AsyncMutex;

const ARTISTS: usize = 32;
/// New releases are rare. Follow state can change in another Spotify app.
const RELEASES_SECS: u64 = 60 * 60;
const FOLLOWING_SECS: u64 = 5 * 60;

#[derive(Default)]
pub struct RecentArtists(Mutex<Recent>);

#[derive(Default)]
struct Recent {
    revision: u64,
    /// Oldest first.
    artists: VecDeque<(String, Arc<RecentArtist>)>,
    followed: Arc<FollowedArtists>,
}

impl RecentArtists {
    pub(crate) fn retire_before(&self, revision: u64) {
        let mut recent = self.0.lock().expect("recent artists mutex poisoned");
        if revision > recent.revision {
            recent.forget(revision);
        }
    }

    /// A session revision covers one account and client, so a newer one drops
    /// everything. Work from an older one gets a visit that nobody else sees.
    pub fn visit(&self, revision: u64, id: &str) -> Arc<RecentArtist> {
        let mut recent = self.0.lock().expect("recent artists mutex poisoned");
        if revision < recent.revision {
            return Arc::default();
        }
        if revision > recent.revision {
            recent.forget(revision);
        }
        let known = recent.artists.iter().position(|(known, _)| known == id);
        let visit = known
            .and_then(|index| recent.artists.remove(index))
            .unwrap_or_else(|| (id.to_owned(), Arc::default()));
        let artist = Arc::clone(&visit.1);
        recent.artists.push_back(visit);
        if recent.artists.len() > ARTISTS {
            recent.artists.pop_front();
        }
        artist
    }

    pub fn followed(&self, revision: u64) -> Arc<FollowedArtists> {
        let mut recent = self.0.lock().expect("recent artists mutex poisoned");
        if revision < recent.revision {
            return Arc::default();
        }
        if revision > recent.revision {
            recent.forget(revision);
        }
        Arc::clone(&recent.followed)
    }

    pub async fn follow<T: Transport>(
        &self,
        provider: &SpotifyClient<T>,
        revision: u64,
        artist_id: &str,
        follow: bool,
        now: u64,
    ) -> Result<(), UserMessage> {
        let followed = self.followed(revision);
        // Held across the write, so neither a cancelled write nor an
        // overlapping read can leave the old list behind.
        let mut list = followed.0.lock().await;
        let previous = list.take();
        self.visit(revision, artist_id)
            .follow(provider, artist_id, follow, now)
            .await?;
        // Keep the original expiry. A new follow may lack a display record.
        if let Some(mut cached) = previous.filter(|entry| entry.fresh(now, FOLLOWING_SECS)) {
            let present = cached.value.iter().any(|artist| artist.id == artist_id);
            if !follow && present {
                cached.value = cached
                    .value
                    .iter()
                    .filter(|artist| artist.id != artist_id)
                    .cloned()
                    .collect::<Vec<_>>()
                    .into();
            }
            if !follow || present {
                *list = Some(cached);
            }
        }
        Ok(())
    }
}

impl Recent {
    fn forget(&mut self, revision: u64) {
        *self = Self {
            revision,
            ..Self::default()
        };
    }
}

/// Everyone the user follows, by name.
#[derive(Default)]
pub struct FollowedArtists(AsyncMutex<Option<Loaded<Arc<[SearchArtist]>>>>);

impl FollowedArtists {
    pub async fn artists<T: Transport>(
        &self,
        provider: &SpotifyClient<T>,
        now: u64,
    ) -> Result<Arc<[SearchArtist]>, UserMessage> {
        let mut followed = self.0.lock().await;
        if let Some(loaded) = followed
            .as_ref()
            .filter(|loaded| loaded.fresh(now, FOLLOWING_SECS))
        {
            return Ok(Arc::clone(&loaded.value));
        }
        let mut artists = vec![];
        let mut after: Option<String> = None;
        let mut visited = HashSet::new();
        loop {
            let page = provider.followed_artists(after.as_deref()).await?;
            artists.extend(page.artists.into_iter().map(search_artist));
            let Some(next) = page.after else { break };
            // Pages that lead back to an earlier one would never end.
            if !visited.insert(next.clone()) {
                return Err("Spotify repeated a page of the artists you follow. Try again.".into());
            }
            after = Some(next);
        }
        artists.sort_by_cached_key(|artist| artist.name.to_lowercase());
        let value: Arc<[_]> = artists.into();
        *followed = Some(Loaded {
            value: Arc::clone(&value),
            at: now,
        });
        Ok(value)
    }
}

struct Loaded<T> {
    value: T,
    at: u64,
}

impl<T> Loaded<T> {
    fn fresh(&self, now: u64, secs: u64) -> bool {
        now.checked_sub(self.at).is_some_and(|age| age < secs)
    }
}

/// Each lock is held across its request, so overlapping opens share one.
/// Failures are not remembered.
#[derive(Default)]
pub struct RecentArtist {
    releases: AsyncMutex<Option<Loaded<ArtistAlbumsPage>>>,
    following: AsyncMutex<Option<Loaded<bool>>>,
}

impl RecentArtist {
    /// An offset that is already loaded returns every loaded page, so a
    /// returning view shows them all. Library membership is left unmarked.
    pub async fn releases<T: Transport>(
        &self,
        provider: &SpotifyClient<T>,
        cooldowns: &impl ArtistCooldowns,
        artist_id: &str,
        offset: u32,
        now: u64,
        format_time: impl Fn(u64) -> String,
    ) -> Result<ArtistAlbumsPage, UserMessage> {
        let mut releases = self.releases.lock().await;
        let loaded = releases
            .as_mut()
            .filter(|loaded| loaded.fresh(now, RELEASES_SECS));
        if let Some(loaded) = &loaded {
            if loaded.value.next_offset.is_none_or(|next| offset < next) {
                return Ok(loaded.value.clone());
            }
        }
        let page =
            artist_releases(provider, cooldowns, artist_id, offset, now, format_time).await?;
        match loaded {
            Some(loaded) if loaded.value.next_offset == Some(offset) => {
                append(&mut loaded.value, page.clone());
            }
            _ if offset == 0 => {
                *releases = Some(Loaded {
                    value: page.clone(),
                    at: now,
                });
            }
            // Without the earlier pages this one cannot be reused.
            _ => {}
        }
        Ok(page)
    }

    pub async fn following<T: Transport>(
        &self,
        provider: &SpotifyClient<T>,
        artist_id: &str,
        now: u64,
    ) -> Result<bool, UserMessage> {
        let mut following = self.following.lock().await;
        if let Some(loaded) = following
            .as_ref()
            .filter(|loaded| loaded.fresh(now, FOLLOWING_SECS))
        {
            return Ok(loaded.value);
        }
        let value =
            required_artist_follow_state(artist_id, provider.is_following_artist(artist_id).await)?;
        *following = Some(Loaded { value, at: now });
        Ok(value)
    }

    pub async fn follow<T: Transport>(
        &self,
        provider: &SpotifyClient<T>,
        artist_id: &str,
        follow: bool,
        now: u64,
    ) -> Result<(), UserMessage> {
        let mut following = self.following.lock().await;
        // A failed or cancelled write may still have reached Spotify.
        *following = None;
        provider.follow_artist(artist_id, follow).await?;
        *following = Some(Loaded {
            value: follow,
            at: now,
        });
        Ok(())
    }
}

/// A release added between requests can shift one album onto two pages.
fn append(loaded: &mut ArtistAlbumsPage, page: ArtistAlbumsPage) {
    let known: HashSet<String> = loaded
        .albums
        .iter()
        .map(|album| album.uri.clone())
        .collect();
    loaded.albums.extend(
        page.albums
            .into_iter()
            .filter(|album: &SearchAlbum| !known.contains(&album.uri)),
    );
    loaded.next_offset = page.next_offset;
    loaded.total = page.total;
}
