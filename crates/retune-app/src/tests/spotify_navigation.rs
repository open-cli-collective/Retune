//! What each step of Spotify browsing costs, without a frontend. Requests are
//! exact and time is simulated, so a change here is a real regression.
use crate::message::UserMessage;
use crate::spotify_browse::{
    ArtistAlbumsPage, ArtistCooldowns, Cooldown, CooldownKind, RecentArtists,
};
use retune_spotify::{client::*, tokens::*};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::time::Instant;

const REQUEST_MS: u128 = 200;
const RELEASES: u32 = 30;

#[derive(Default)]
struct Spotify {
    sent: Mutex<Vec<String>>,
    refuse: AtomicBool,
    /// Followed artists whose cursors lead back to each other.
    cycle: AtomicBool,
}

impl Transport for Spotify {
    fn send(&self, request: Request) -> SendFuture<'_> {
        Box::pin(async move {
            let path = request.url.split_once("/v1").unwrap().1.to_owned();
            self.sent.lock().unwrap().push(path.clone());
            tokio::time::sleep(Duration::from_millis(REQUEST_MS as u64)).await;
            Ok(if self.refuse.load(Ordering::Relaxed) {
                Response::quota_exceeded(Some(3_600))
            } else if self.cycle.load(Ordering::Relaxed) && path.starts_with("/me/following") {
                let next = if path.ends_with("after=a") { "b" } else { "a" };
                Response::json(
                    200,
                    serde_json::json!({"artists": {
                        "items": [], "next": next, "cursors": {"after": next}, "total": 4
                    }}),
                )
            } else {
                Response::json(200, reply(&path))
            })
        })
    }
}

fn reply(path: &str) -> serde_json::Value {
    let artist = serde_json::json!({
        "id": "artist", "uri": "spotify:artist:artist", "name": "Artist",
        "genres": ["pop"], "images": [], "followers": {"total": 10}
    });
    let album = |n: u32| {
        serde_json::json!({
            "id": format!("album{n}"), "uri": format!("spotify:album:album{n}"),
            "name": format!("Album {n}"), "artists": [artist], "images": [],
            "total_tracks": 1, "album_type": "album", "release_date": "2020-01-01"
        })
    };
    if path.starts_with("/me/following") {
        let (names, next) = match path.split("after=").nth(1) {
            None => (["beta", "Zeta"], Some("Zeta")),
            Some(_) => (["Alpha", "gamma"], None),
        };
        let artist = |name| serde_json::json!({"id": name, "name": name});
        return serde_json::json!({"artists": {
            "items": names.map(artist), "next": next, "cursors": {"after": next}, "total": 4
        }});
    }
    if path.starts_with("/me/library/contains") {
        return serde_json::json!([true]);
    }
    if path.starts_with("/me/library") {
        return serde_json::json!({});
    }
    if let Some(offset) = path.split("offset=").nth(1) {
        let offset: u32 = offset.split('&').next().unwrap().parse().unwrap();
        let end = (offset + 10).min(RELEASES);
        return serde_json::json!({
            "items": (offset..end).map(album).collect::<Vec<_>>(),
            "total": RELEASES, "next": (end < RELEASES).then_some("next")
        });
    }
    if path.starts_with("/albums/") {
        let mut album = album(0);
        album["tracks"] = serde_json::json!({
            "items": [{"id": "t", "uri": "spotify:track:t", "name": "Track", "artists": [artist],
                "duration_ms": 1000, "track_number": 1, "disc_number": 1}],
            "total": 1, "next": null
        });
        return album;
    }
    artist
}

struct NoCooldown;
impl ArtistCooldowns for NoCooldown {
    async fn active(&self, _now: u64) -> Result<Option<Cooldown>, UserMessage> {
        Ok(None)
    }
    async fn record(&self, _: &str, _: CooldownKind, _: u64, _: u64) -> Result<(), UserMessage> {
        Ok(())
    }
}

struct Opened {
    header_ms: u128,
    releases_ms: u128,
    releases: Result<ArtistAlbumsPage, UserMessage>,
    following: Result<bool, UserMessage>,
}

struct App {
    client: SpotifyClient<Spotify>,
    recent: RecentArtists,
    revision: u64,
}

impl App {
    fn new() -> Self {
        Self {
            client: SpotifyClient::new(
                "client",
                Spotify::default(),
                InMemoryTokenStore::new(Some(Tokens {
                    access: "access".into(),
                    refresh: "refresh".into(),
                    expires_at: u64::MAX,
                    scopes: String::new(),
                    playback_credentials: None,
                })),
            ),
            recent: RecentArtists::default(),
            revision: 1,
        }
    }

    /// The reads an artist page makes. It asks for the follow state last.
    async fn open_artist(&self, now: u64) -> Opened {
        let start = Instant::now();
        let header = async {
            self.client.artist("artist").await.unwrap();
            let header_ms = start.elapsed().as_millis();
            (header_ms, self.following(now).await)
        };
        let releases = async {
            let releases = self.releases(0, now).await;
            (releases, start.elapsed().as_millis())
        };
        let ((header_ms, following), (releases, releases_ms)) = tokio::join!(header, releases);
        Opened {
            header_ms,
            releases_ms,
            releases,
            following,
        }
    }

    async fn releases(&self, offset: u32, now: u64) -> Result<ArtistAlbumsPage, UserMessage> {
        self.recent
            .visit(self.revision, "artist")
            .releases(&self.client, &NoCooldown, "artist", offset, now, |at| {
                at.to_string()
            })
            .await
    }

    async fn following(&self, now: u64) -> Result<bool, UserMessage> {
        self.recent
            .visit(self.revision, "artist")
            .following(&self.client, "artist", now)
            .await
    }

    async fn follow(&self, follow: bool, now: u64) -> Result<(), UserMessage> {
        self.recent
            .follow(&self.client, self.revision, "artist", follow, now)
            .await
    }

    fn requests(&self) -> usize {
        std::mem::take(&mut *self.client.transport().sent.lock().unwrap()).len()
    }

    fn refuse(&self, refuse: bool) {
        self.client
            .transport()
            .refuse
            .store(refuse, Ordering::Relaxed);
    }
}

#[tokio::test(start_paused = true)]
async fn returning_to_an_artist_needs_no_requests() {
    let app = App::new();

    let cold = app.open_artist(0).await;
    assert_eq!(app.requests(), 3);
    // Either may go first. Neither waits for the follow state.
    assert_eq!(cold.header_ms.min(cold.releases_ms), REQUEST_MS);
    assert_eq!(cold.header_ms.max(cold.releases_ms), 2 * REQUEST_MS);
    assert_eq!(cold.releases.unwrap().albums.len(), 10);

    assert_eq!(app.releases(10, 0).await.unwrap().albums.len(), 10);
    assert_eq!(app.requests(), 1);
    app.client.album("album0").await.unwrap();
    assert_eq!(app.requests(), 1);

    let back = app.open_artist(60).await;
    assert_eq!(app.requests(), 0);
    assert_eq!((back.header_ms, back.releases_ms), (0, 0));
    assert_eq!(back.following, Ok(true));
    let releases = back.releases.unwrap();
    assert_eq!(releases.albums.len(), 20);
    assert_eq!(releases.next_offset, Some(20));

    let last = app.releases(20, 60).await.unwrap();
    assert_eq!((last.albums.len(), last.next_offset), (10, None));
    assert_eq!(app.releases(0, 60).await.unwrap().albums.len(), 30);
    assert_eq!(app.requests(), 1);

    // Follow state can change elsewhere, so it is checked again first.
    app.open_artist(5 * 60).await;
    assert_eq!(app.requests(), 1);
    let expired = app.open_artist(60 * 60).await;
    assert_eq!(app.requests(), 2);
    assert_eq!(expired.releases.unwrap().albums.len(), 10);
}

#[tokio::test(start_paused = true)]
async fn a_known_artist_opens_while_spotify_refuses_requests() {
    let app = App::new();
    app.open_artist(0).await;
    app.requests();
    app.refuse(true);

    // Only the follow state has expired.
    let opened = app.open_artist(10 * 60).await;
    assert_eq!((opened.header_ms, opened.releases_ms), (0, 0));
    assert_eq!(opened.releases.unwrap().albums.len(), 10);
    assert!(opened.following.is_err());
    assert_eq!(app.requests(), 1);

    // Neither refusal is remembered.
    assert!(app.releases(10, 10 * 60).await.is_err());
    app.refuse(false);
    assert_eq!(app.following(10 * 60).await, Ok(true));
    assert_eq!(app.releases(10, 10 * 60).await.unwrap().albums.len(), 10);
}

#[tokio::test(start_paused = true)]
async fn overlapping_opens_share_requests() {
    let app = App::new();
    let (first, second) = tokio::join!(app.releases(0, 0), app.releases(0, 0));
    assert_eq!(first, second);
    let (first, second) = tokio::join!(app.following(0), app.following(0));
    assert_eq!(first, second);
    assert_eq!(app.requests(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_new_connection_forgets_the_previous_account() {
    let mut app = App::new();
    app.open_artist(0).await;
    app.requests();

    app.revision = 2;
    app.releases(0, 0).await.unwrap();
    app.following(0).await.unwrap();
    assert_eq!(app.requests(), 2);

    // Late work from the old connection neither reads nor replaces the new one.
    app.revision = 1;
    app.releases(0, 0).await.unwrap();
    assert_eq!(app.requests(), 1);
    app.revision = 2;
    app.releases(0, 0).await.unwrap();
    assert_eq!(app.requests(), 0);
}

#[tokio::test(start_paused = true)]
async fn following_an_artist_updates_what_the_next_visit_shows() {
    let app = App::new();
    assert_eq!(app.following(0).await, Ok(true));
    app.follow(false, 0).await.unwrap();
    app.requests();
    assert_eq!(app.following(0).await, Ok(false));
    assert_eq!(app.requests(), 0);

    // A refused write may still have landed, so ask again.
    app.refuse(true);
    app.follow(true, 0).await.unwrap_err();
    app.refuse(false);
    app.requests();
    assert_eq!(app.following(0).await, Ok(true));
    assert_eq!(app.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn followed_artists_load_once_and_sort_by_name() {
    let app = App::new();
    let names = |revision, now| {
        let followed = app.recent.followed(revision);
        let client = &app.client;
        async move {
            let artists = followed.artists(client, now).await.unwrap();
            let names = artists.iter().map(|artist| artist.name.clone());
            names.collect::<Vec<_>>().join(" ")
        }
    };
    assert_eq!(names(1, 0).await, "Alpha beta gamma Zeta");
    assert_eq!(app.requests(), 2);
    names(1, 4 * 60).await;
    assert_eq!(app.requests(), 0);
    app.recent
        .follow(&app.client, 1, "beta", false, 4 * 60)
        .await
        .unwrap();
    assert_eq!(app.requests(), 1);
    assert_eq!(names(1, 4 * 60).await, "Alpha gamma Zeta");
    assert_eq!(app.requests(), 0);
    names(1, 6 * 60).await;
    assert_eq!(
        app.requests(),
        2,
        "unfollowing does not extend the list TTL"
    );
    // Cancelled after Spotify received it, so it may have been applied.
    let sent = Duration::from_millis(REQUEST_MS as u64 / 2);
    let cancelled = tokio::time::timeout(sent, app.follow(true, 7 * 60)).await;
    assert!(cancelled.is_err());
    assert_eq!(app.requests(), 1);
    names(1, 7 * 60).await;
    assert_eq!(app.requests(), 2);
    names(1, 13 * 60).await;
    assert_eq!(app.requests(), 2, "another app may have changed it");
    names(2, 13 * 60).await;
    assert_eq!(app.requests(), 2, "another account follows others");
}

#[tokio::test(start_paused = true)]
async fn followed_artists_stop_when_the_pages_repeat() {
    let app = App::new();
    let cycle = &app.client.transport().cycle;
    let followed = app.recent.followed(1);
    cycle.store(true, Ordering::Relaxed);
    let read = followed.artists(&app.client, 0);
    let read = tokio::time::timeout(Duration::from_secs(60), read).await;
    assert!(read.expect("the read must end").is_err());
    assert_eq!(app.requests(), 3);

    // The incomplete list is not remembered.
    cycle.store(false, Ordering::Relaxed);
    assert_eq!(followed.artists(&app.client, 0).await.unwrap().len(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_later_page_alone_is_not_reused_as_the_start() {
    let app = App::new();
    app.releases(0, 0).await.unwrap();
    // The artist page stayed open past the hour before loading more.
    let page = app.releases(10, 60 * 60).await.unwrap();
    assert_eq!(page.albums[0].uri, "spotify:album:album10");
    app.requests();
    let start = app.releases(0, 60 * 60).await.unwrap();
    assert_eq!(start.albums[0].uri, "spotify:album:album0");
    assert_eq!(app.requests(), 1);
}

#[tokio::test(start_paused = true)]
async fn only_recent_artists_are_kept() {
    let app = App::new();
    app.releases(0, 0).await.unwrap();
    for id in 0..31 {
        app.recent.visit(1, &format!("other{id}"));
    }
    app.requests();
    app.releases(0, 0).await.unwrap();
    assert_eq!(app.requests(), 0);
    for id in 0..32 {
        app.recent.visit(1, &format!("other{id}"));
    }
    app.releases(0, 0).await.unwrap();
    assert_eq!(app.requests(), 1);
}
