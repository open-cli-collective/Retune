//! Every request a frontend can send as data, with its reply.
//!
//! The list below is the only place that names them. The command line, the
//! `retune serve` protocol and its schema all follow from it. A frontend in
//! Rust can call the methods of `Services` directly instead.
use crate::{
    api::*,
    lastfm::importer::{model::SyncStatus, ReviewBatchKey},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use schemars::{generate::SchemaSettings, JsonSchema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{path::PathBuf, sync::Arc};

#[derive(Serialize, JsonSchema)]
pub struct PlaylistPage {
    generation: u64,
    rows: PlaylistTracks,
}

/// Reports on a request that is still running.
pub type OnProgress<'a> = &'a (dyn Fn(Progress) + Send + Sync);

#[derive(Debug, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Progress {
    /// Of copying a playlist.
    Shadow(ShadowProgress),
    /// Found so far, by `changeImportAlbum`.
    Albums(Vec<SearchAlbum>),
}

/// Keep the typed result until the caller chooses its representation.
pub(crate) trait ReplyEncoder {
    type Output;
    fn encode<T: Serialize>(self, result: T) -> serde_json::Result<Self::Output>;
}

struct AsValue;
impl ReplyEncoder for AsValue {
    type Output = Value;
    fn encode<T: Serialize>(self, result: T) -> serde_json::Result<Value> {
        serde_json::to_value(result)
    }
}

macro_rules! requests {
    (|$services:ident, $progress:ident| $(
        $(#[doc = $doc:literal])+
        $name:ident { $($(#[$attr:meta])* $field:ident: $type:ty),* $(,)? } -> $reply:ty = $run:expr;
    )+) => {
        /// As data, a request is an object with its name as the only key, and
        /// its parameters as the value.
        #[derive(Deserialize, JsonSchema)]
        #[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
        pub enum Request {
            $($(#[doc = $doc])+ $name { $($(#[$attr])* $field: $type),* },)+
        }

        impl Services {
            /// Replies with JSON. An empty reply means that it is done.
            pub async fn request(
                self: &Arc<Self>,
                request: Request,
                $progress: OnProgress<'_>,
            ) -> Result<Value, UserMessage> {
                self.request_with(request, $progress, AsValue).await
            }

            pub(crate) async fn request_with<E: ReplyEncoder>(
                self: &Arc<Self>,
                request: Request,
                $progress: OnProgress<'_>,
                encoder: E,
            ) -> Result<E::Output, UserMessage> {
                let $services = self;
                match request {
                    $(Request::$name { $($field),* } => {
                        // Boxed, so that waiting takes no more room than the
                        // one request that is running.
                        let reply: Result<$reply, UserMessage> = Box::pin(async { $run }).await;
                        encoder.encode(reply?).map_err(|error| error.to_string().into())
                    })+
                }
            }
        }

        impl Request {
            /// The name `read` knows it by.
            pub fn method(&self) -> String {
                camel_case(match self {
                    $(Self::$name { .. } => stringify!($name),)+
                })
            }
        }

        const NAMES: &[&str] = &[$(stringify!($name)),+];

        fn replies(schemas: &mut SchemaGenerator) -> Vec<(&'static str, Value)> {
            vec![$((stringify!($name), schemas.subschema_for::<$reply>().into())),+]
        }
    };
}

requests! { |services, progress|
    // The library

    /// List tracks, with the genres, artists and albums to narrow them by.
    ListTracks { #[serde(default)] filter: TrackFilter, #[serde(default)] sort: Sort } -> TrackPage
        = services.tracks(filter, sort).await;
    /// Everything known about a track.
    GetTrack { id: u64 } -> TrackInfoView = services.track_info(id).await;
    /// The names already in use, for completion.
    ListNames {} -> Option<MetadataValues> = services.metadata_values(None).await;
    /// List genres.
    ListGenres {} -> Vec<String> = services.genres().await;
    /// Click a star of a track. The current rating's star clears it.
    ClickTrackStar { id: u64, stars: u8 } -> () = services.click_track_star(id, stars).await;
    /// Rate an album, or clear its rating.
    RateAlbum { artist: String, album: String, stars: Option<u8>, #[serde(default = "music")] source: SourceId } -> ()
        = services.rate_album(source, artist, album, stars).await;
    /// Tracks that are not enabled only play when chosen.
    EnableTracks { ids: Vec<u64>, enabled: bool } -> () = {
        for id in ids {
            services.set_track_enabled(id, enabled).await?;
        }
        Ok(())
    };
    /// Change the names or rating of tracks. Files are not modified.
    EditTracks { ids: Vec<u64>, edit: GetInfoEdit } -> () = {
        let targets = match ids[..] {
            [id] => GetInfoTargets::One(id),
            _ => GetInfoTargets::Batch(ids),
        };
        services.edit_tracks(targets, edit).await
    };
    /// What merging duplicates would combine, and the revision `mergeTracks`
    /// needs.
    PreviewMerge { ids: Vec<u64>, target: Option<String> } -> TrackMergePreview
        = services.preview_merge(ids, target).await;
    /// Merge duplicates into the target track. The reply has its ID.
    MergeTracks { ids: Vec<u64>, target: String, edit: MergeEdit, revision: String } -> TrackId
        = services.merge_tracks(ids, target, edit, revision).await.map(TrackId::new);
    /// Split a merged track again.
    UndoMerge { id: u64 } -> () = services.undo_merge(id).await;
    /// Remove tracks from Retune only, not from Spotify or the disk.
    RemoveTracks { ids: Vec<u64> } -> () = services.remove_tracks(ids).await;
    /// List tracks removed from Retune.
    ListRemovedTracks {} -> Vec<DecisionTrack> = services.removed_tracks().await;
    /// Bring back a removed track.
    RestoreTrack { uri: String } -> TrackId = services.restore_track(uri).await.map(TrackId::new);
    /// Add audio files and folders.
    AddFiles { paths: Vec<PathBuf> } -> ImportSummary = services.import_local_files(paths).await;
    /// A track's cover: a link, or the image of a local file.
    GetArtwork { uri: String, #[serde(default = "cover_width")] width: u32 } -> Option<Artwork>
        = Ok(services.artwork(&uri, width.clamp(1, 2048)).await?.map(Artwork::from));

    // Playback

    /// What is playing. While playing, the position can be a second behind.
    GetPlayer {} -> PlayerStateEvent = Ok(services.player());
    /// What is playing, in the order it plays.
    GetQueue {} -> Queue = services.track_list(ListSource::Queue).await.map(Queue);
    /// Play the tracks that `listTracks` lists for the same parameters.
    /// Without a start, shuffle may choose the first track.
    PlayLibrary { #[serde(default)] filter: TrackFilter, #[serde(default)] sort: Sort, start: Option<usize> } -> PlayReply
        = services.until_started(services.play_library(filter, sort, start)).await.map(PlayReply::from);
    /// `start` is a position in the sorted list.
    PlayPlaylist { id: String, #[serde(default)] sort: Sort, start: Option<usize> } -> PlayReply
        = services.until_started(services.play_playlist(&id, sort, start)).await.map(PlayReply::from);
    /// Library IDs, or addresses such as `spotify:track:...`.
    PlayTracks { tracks: Vec<TrackRef>, start: Option<usize> } -> PlayReply
        = services.until_started(services.play_tracks(&tracks, start)).await.map(PlayReply::from);
    /// Add tracks to the end of the queue, by library ID or address. Without a
    /// queue they become one, and wait until something plays them.
    AddToQueue { tracks: Vec<TrackRef> } -> () = services.add_to_queue(&tracks).await;
    /// Play the track at a position of the queue. With the `revision` of the
    /// queue it was read from, this fails if the queue has changed since.
    PlayQueued { position: usize, revision: Option<u64> } -> PlayReply = {
        let play = async {
            let revision = match revision {
                Some(revision) => revision,
                None => services.track_list(ListSource::Queue).await?.queue_revision().unwrap_or(0),
            };
            services.play_queued(revision, position).await
        };
        services.until_started(play).await.map(PlayReply::from)
    };
    /// Pause if playing, otherwise resume.
    TogglePlayback {} -> () = services.toggle_playback().await;
    /// Pause or resume this track if it is the current one, otherwise play it.
    /// `started` is also true after a pause.
    ToggleTrack { track: TrackRef } -> PlayReply = {
        if services.toggle_if_current(&track).await? {
            return Ok(PlayOutcome::Started.into());
        }
        let play = services.play_tracks(std::slice::from_ref(&track), None);
        services.until_started(play).await.map(PlayReply::from)
    };
    /// Pause playback.
    Pause {} -> () = services.set_playing(false).await;
    /// Continue paused or stopped playback.
    Resume {} -> () = services.set_playing(true).await;
    /// Stop at the current track. `resume` starts it again.
    Stop {} -> () = services.stop().await;
    /// Play the next track.
    Next {} -> () = services.step(1).await;
    /// Play the previous track.
    Previous {} -> () = services.step(-1).await;
    /// Go to a position in the current track.
    Seek { seconds: u64 } -> () = services.seek(seconds).await;
    /// From 0 to 100.
    SetVolume { percent: u8 } -> ()
        = services.set_transport(TransportPreference::Volume(percent.min(100))).await;
    /// Choose what plays after the last track.
    SetRepeat { mode: RepeatMode } -> ()
        = services.set_transport(TransportPreference::Repeat(mode)).await;
    /// Play in a random order, or in the order of the list.
    SetShuffle { on: bool } -> ()
        = services.set_transport(TransportPreference::Shuffle(on)).await;
    /// A play request that waits until Spotify playback is allowed.
    GetPendingPlay {} -> Option<PlaybackAuthorizationPrompt> = Ok(services.pending_play());
    /// Forget the play request that waits.
    CancelPendingPlay {} -> () = {
        services.cancel_pending_play();
        Ok(())
    };
    /// Reply once playback has stopped and the importer has nothing left to
    /// do. Paused playback has not stopped. Fails with the last problem since
    /// the work began.
    WaitUntilIdle {} -> PlayerStateEvent = services.wait_until_idle().await;

    // Spotify

    /// Whether the account is connected.
    GetConnection {} -> ConnectionState = services.connection().await;
    /// Send a page to open, wait until the user approved it in a browser on
    /// this computer, and read the library. If playback here is not allowed
    /// yet, a second page asks for that.
    ConnectSpotify {} -> () = services.connect_spotify().await;
    /// Allow playback on this computer. Works like `connectSpotify`.
    AllowSpotifyPlayback {} -> () = services.authorize_spotify_playback().await;
    /// Sign out of Spotify.
    DisconnectSpotify {} -> () = services.disconnect_spotify().await;
    /// Read saved music and playlists from Spotify.
    SyncSpotify {} -> SpotifySyncStatus = {
        services.sync_spotify().await?;
        services.sync_status().await
    };
    /// When the last sync ran, and when the next one will.
    GetSyncStatus {} -> SpotifySyncStatus = services.sync_status().await;
    /// Find artists, albums and tracks, up to ten of each per page.
    SearchSpotify { query: String, #[serde(default)] offset: u32 } -> SearchResults
        = services.search_spotify(&query, offset).await;
    /// An album with its tracks, and which of them are saved.
    GetSpotifyAlbum { uri: String } -> AlbumPageView = services.spotify_album(&uri).await;
    /// An artist, and whether you follow them.
    GetSpotifyArtist { id: String } -> ArtistPageView = services.spotify_artist(&id).await;
    /// List an artist's releases.
    GetSpotifyArtistAlbums { id: String, #[serde(default)] offset: u32 } -> ArtistAlbumsPage
        = services.spotify_artist_albums(&id, offset).await;
    /// Whether you follow an artist.
    GetFollowing { id: String } -> Following
        = services.follows_artist(&id).await.map(|following| Following { following });
    /// List the artists you follow, by name.
    ListFollowedArtists {} -> Arc<[SearchArtist]> = services.followed_artists().await;
    /// Follow an artist, or stop following them.
    FollowArtist { id: String, follow: bool } -> () = services.follow_artist(&id, follow).await;
    /// Save an album to the Spotify library.
    SaveSpotifyAlbum { uri: String, name: String, artist: String } -> ()
        = services.save_spotify_album(&uri, &name, &artist).await;
    /// Remove an album from the Spotify library.
    UnsaveSpotifyAlbum { uri: String } -> () = services.unsave_spotify_album(uri).await;
    /// The reply has the tracks' library IDs.
    SaveSpotifyTracks { uris: Vec<String> } -> Vec<u64> = services.save_spotify_tracks(uris).await;
    /// Remove a track from the Spotify library.
    UnsaveSpotifyTrack { uri: String } -> () = services.unsave_spotify_track(uri).await;
    /// Navigate or restore a Spotify playback origin without loading any music.
    ResolveSpotifyRoute { route: SpotifyRouteRequest } -> SpotifyRoute = route.resolve();
    /// Find a track's album or artist.
    FindTrackPage { uri: String, to: SpotifyDestination } -> SpotifyNavigation
        = services.track_destination(&uri, to).await;

    // Playlists

    /// List playlists, and whether each contains all the given tracks.
    ListPlaylists { #[serde(default)] uris: Vec<String> } -> Vec<PlaylistListView>
        = services.list_playlists(&uris).await;
    /// A playlist's tracks. `position` is the place to use in
    /// `moveInPlaylist` and `removeFromPlaylist`, however the list is sorted.
    ListPlaylistTracks { id: String, #[serde(default)] sort: Sort } -> PlaylistTracks
        = services.sorted_playlist(id, sort).await;
    /// Rows and the generation to return with position edits in this serve session.
    OpenPlaylist { id: String, #[serde(default)] sort: Sort } -> PlaylistPage = services.sorted_playlist(id,sort).await.map(|rows| PlaylistPage { generation:rows.generation(),rows });
    /// Create an empty playlist.
    CreatePlaylist { name: String } -> PlaylistListView = services.create_playlist(&name).await;
    /// Delete your playlist, or stop following someone else's.
    DeletePlaylist { id: String } -> () = services.unfollow_playlist(&id).await;
    /// Add tracks to the end of a playlist.
    AddToPlaylist { id: String, uris: Vec<String> } -> () = services.add_to_playlist(&id, uris).await;
    /// Add every track of an album to the end of a playlist.
    AddAlbumToPlaylist { id: String, album: String, label: Option<String> } -> ()
        = services.add_album_to_playlist(&id, album, label.as_deref()).await;
    /// Move tracks in front of another position. Positions start at 0.
    MoveInPlaylist { id: String, from: u32, before: u32, generation: Option<u64>, #[serde(default = "one")] count: u32 } -> ()
        = services.move_in_playlist_at(&id, from, before, count, generation).await;
    /// Remove tracks by position.
    RemoveFromPlaylist { id: String, positions: Vec<u32>, generation:Option<u64> } -> ()
        = services.remove_from_playlist_at(&id, &positions,generation).await;
    /// Set the order of the playlist list.
    OrderPlaylists { ids: Vec<String> } -> () = services.reorder_playlists(&ids).await;
    /// Other people's playlists that can be copied.
    ListShadowCandidates {} -> Vec<ShadowCandidate> = services.shadow_candidates().await;
    /// Keep a copy of someone else's playlist. Reports progress.
    ShadowPlaylist { id: String, account: Option<String> } -> ()
        = services.shadow_playlist(id, account, |at| progress(Progress::Shadow(at))).await;
    /// Keep a copy as it is, and stop updating it.
    StopShadowing { id: String } -> () = services.stop_shadowing(id).await;
    /// Update one copy, or all of them. `force` also updates recent copies.
    /// Reports progress.
    RefreshShadows { id: Option<String>, #[serde(default)] force: bool } -> ()
        = services.refresh_shadows(id, force, |at| progress(Progress::Shadow(at))).await;

    // Settings and backups

    /// All settings.
    GetSettings {} -> SettingsView = Ok(services.settings());
    /// Change only the settings in `patch`.
    UpdateSettings { patch: SettingsPatch } -> SettingsView = {
        services.update_settings(patch).await?;
        Ok(services.settings())
    };
    /// How much cached Spotify audio is on disk.
    GetAudioCache {} -> AudioCacheUsage = services.audio_cache_usage(None).await;
    /// Optionally keep audio of the current streaming quality.
    ClearAudioCache { #[serde(default)] only_other_qualities: bool } -> AudioCacheUsage
        = services.clear_audio_cache(None, only_other_qualities).await;
    /// Save the library, settings and playlists to a file.
    ExportBackup { file: PathBuf } -> () = services.export_backup(file).await;
    /// Add a backup to the library, or replace the library with it. Replacing
    /// cannot be undone.
    ImportBackup { file: PathBuf, #[serde(default)] replace: bool } -> BackupReply = {
        let backup = services.read_backup(file, replace).await?;
        let tracks = backup.track_count();
        services.apply_backup(backup).await?;
        Ok(BackupReply { tracks })
    };

    // Last.fm

    /// Whether the Last.fm account is connected.
    GetLastfm {} -> LastFmState = Ok(services.lastfm().await);
    /// Send a page to open. Send `finishLastfm` once the user approved it.
    ConnectLastfm {} -> LastFmState = services.connect_lastfm().await;
    /// Finish signing in after `connectLastfm`, and read new plays.
    FinishLastfm {} -> LastFmState = {
        services.forget_problem();
        services.finish_lastfm().await
    };
    /// Sign out of Last.fm.
    DisconnectLastfm {} -> LastFmState = services.disconnect_lastfm().await;
    /// Send the event `lastfmSettingsWanted` to the frontend. For a window that
    /// belongs to it, but has no settings.
    ShowLastfmSettings {} -> () = services.show_lastfm_settings();
    /// Read plays recorded since the last sync.
    SyncPlays {} -> ImportStateView = {
        services.forget_problem();
        services.sync_plays().await
    };
    /// How far reading new plays has come.
    GetPlaySync {} -> SyncStatus = Ok(services.play_sync_status().await);

    // The importer of the Last.fm history

    /// Download the full history, or continue. Continues after the reply.
    StartImport { defaults: Option<ImportDefaults> } -> ImportStateView = {
        services.forget_problem();
        services.start_import(defaults).await
    };
    /// Say that someone looks at the importer, and when they stop. Until then
    /// it stays in memory, and so do the revisions of `searchImportBatches`.
    SetImporterOpen { open: bool } -> () = {
        services.set_importer_open(open);
        Ok(())
    };
    /// How far the importer has come.
    GetImport {} -> ImportStateView = services.import_state().await;
    /// List batches to review, up to 100 at a time.
    ListImportBatches { #[serde(default)] cursor: usize, #[serde(default = "page_limit")] limit: usize } -> ImportQueuePage
        = services.import_queue(cursor, limit).await;
    /// Search and sort batches. Use current for one row and its neighbors,
    /// or open for the full navigation index. For more rows,
    /// ask for rows by its `revision`. Fails with `import-queue-expired` when
    /// the batches have changed since: open it again.
    SearchImportBatches { request: ImportQueueRequest } -> ImportQueueWindow = {
        let window = services.import_queue_window(request).await?;
        window.ok_or_else(|| MessageCode::NothingToReview.into())
    };
    /// A batch and its matches. `prepareOnly` finds matches for later, and
    /// replies without them.
    GetImportBatch { batch: ReviewBatchKey, #[serde(default)] prepare_only: bool, edits: Option<ReviewEdits> } -> Option<ImportPageView>
        = services.resume_import_page(batch, prepare_only, edits).await;
    /// Review several batches as one.
    CombineImportBatches { batches: Vec<u32> } -> Option<ImportPageView>
        = services.combine_import_batches(&batches).await;
    /// Give a batch another name.
    RenameImportBatch { batch: ReviewBatchKey, name: String } -> ()
        = services.rename_import_batch(batch, &name).await;
    /// Commit a decision and reopen the queue. Supply current, or open with its
    /// last confirmed base. A null queue means read again without resubmitting.
    CommitImportReview { batch: ReviewBatchKey, action: ReviewAction, view: ImportQueueRequest } -> ReviewUpdate
        = services.commit_import_review(batch, action, view).await;
    /// Archive, skip, ignore or restore a batch.
    ReviewImportBatch { batch: ReviewBatchKey, action: ReviewAction } -> ImportStateView
        = services.review_import_batch(batch, action).await;
    /// Save the choices for a batch: the `controls` of `getImportBatch`.
    SetImportOptions { batch: ReviewBatchKey, options: ReviewControls } -> ()
        = services.set_import_options(batch, options).await;
    /// What to do with the plays a track already has.
    SetImportCountMode { uri: String, mode: CountMode } -> ImportStateView
        = services.set_import_count_mode(&uri, mode).await;
    /// Show search terms in the importer.
    ShowImportSearchTerms { show: bool } -> ImportStateView
        = services.show_import_search_terms(show).await;
    /// Choose the matches of rows.
    SelectImportMatches { batch: u32, matches: Vec<ImportMatchSelection> } -> Option<ImportPageView>
        = services.select_import_matches(batch, matches).await;
    /// Match a batch against several albums.
    MatchSeveralAlbums { batch: ReviewBatchKey } -> Option<ImportPageView>
        = services.activate_import_collection(batch).await;
    /// Find albums for a batch with tracks from several.
    SearchImportAlbums { batch: u32, artist: String, query: String } -> Vec<CollectionAlbumCandidate>
        = services.search_import_albums(batch, &artist, &query).await;
    /// How an album would match.
    PreviewImportAlbum { batch: u32, artist: String, uri: String } -> Option<ImportPageView>
        = services.try_import_album(batch, &artist, &uri, false).await;
    /// Add an album to match against.
    AddImportAlbum { batch: u32, artist: String, uri: String } -> Option<ImportPageView>
        = services.try_import_album(batch, &artist, &uri, true).await;
    /// Stop matching against an added album.
    RemoveImportAlbum { batch: u32, artist: String, uri: String } -> Option<ImportPageView>
        = services.remove_import_album(batch, &artist, &uri).await;
    /// Import an added album, or use it only for matching.
    IncludeImportAlbum { batch: u32, artist: String, uri: String, include: bool } -> Option<ImportPageView>
        = services.set_import_album_included(batch, &artist, &uri, include).await;
    /// Search for another track for one row.
    ChangeImportTrack { batch: u32, row: String, query: String } -> Option<ImportPageView>
        = services.change_import_track(batch, &row, &query).await;
    /// Search for another album for the batch of a row. Reports the albums
    /// as progress before it matches them.
    ChangeImportAlbum { batch: u32, row: String, query: String } -> Option<ImportPageView>
        = services.change_import_album(batch, &row, &query, |albums| {
            progress(Progress::Albums(albums.to_vec()))
        }).await;
    /// Accept rows of a batch, by default every row with a match. Continues
    /// after the reply. `archiveRest` archives the rows that are not accepted.
    /// Options default to saved values. For `next`, send the active queue view
    /// or an explicit neighbor. The reply may include a ready, matched page.
    AcceptImport {
        batch: ReviewBatchKey,
        rows: Option<Vec<String>>,
        #[serde(default)] archive_rest: bool,
        options: Option<ReviewControls>,
        next: Option<ReviewTarget>,
    } -> ReviewReceipt = {
        let (rows, options) = match (rows, options) {
            (Some(rows), Some(options)) => (rows, options),
            (rows, options) => {
                let page = services.import_page(batch.clone(), false).await?;
                let page = page.ok_or(MessageCode::ImportBatchNotFound)?;
                let rows = rows.unwrap_or_else(|| page.review_selection().map(str::to_owned).collect());
                (rows, options.unwrap_or(page.controls))
            }
        };
        services.forget_problem();
        services.apply_import(batch, &rows, true, archive_rest, options, next).await
    };
    /// Try a failed batch again.
    RetryImport { batch: u32 } -> ImportStateView = {
        services.forget_problem();
        services.retry_import(batch).await
    };
    /// Count the batches with a confident match.
    PreviewAcceptAll {} -> AcceptAllSummary = services.prepare_accept_all().await;
    /// Accept every batch with a confident match. Continues after the reply.
    AcceptAllImports {} -> ImportStateView = {
        services.forget_problem();
        services.accept_all_imports().await
    };
}

fn music() -> SourceId {
    SourceId::Music
}

fn cover_width() -> u32 {
    300
}

fn one() -> u32 {
    1
}

fn page_limit() -> usize {
    LASTFM_QUEUE_PAGE_LIMIT
}

#[derive(Serialize, JsonSchema)]
pub struct TrackId {
    pub id: u64,
}

impl TrackId {
    fn new(id: u64) -> Self {
        Self { id }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct Following {
    pub following: bool,
}

#[derive(Serialize, JsonSchema)]
pub struct BackupReply {
    pub tracks: usize,
}

/// Has either a `url`, or `data` and usually its `mime` type.
#[derive(Default, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Artwork {
    pub url: Option<String>,
    pub mime: Option<String>,
    /// The image as base64.
    pub data: Option<String>,
}

impl From<Cover> for Artwork {
    fn from(cover: Cover) -> Self {
        match cover {
            Cover::Url(url) => Self {
                url: Some(url),
                ..Self::default()
            },
            Cover::Image(image) => Self {
                url: None,
                mime: image.mime,
                data: Some(STANDARD.encode(image.bytes)),
            },
        }
    }
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlayReply {
    pub started: bool,
    /// Why not: Spotify has to be connected first (`connect`), or playback on
    /// this computer allowed first (`allowPlayback`). The request waits, and
    /// starts by itself after `connectSpotify` or `allowSpotifyPlayback`.
    pub needs: Option<&'static str>,
}

impl From<PlayOutcome> for PlayReply {
    fn from(outcome: PlayOutcome) -> Self {
        let needs = match outcome {
            PlayOutcome::Started => None,
            PlayOutcome::Connect => Some("connect"),
            PlayOutcome::PlaybackAuthorizationRequired(_) => Some("allowPlayback"),
        };
        Self {
            started: needs.is_none(),
            needs,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum InvalidRequest {
    UnknownMethod(String),
    Params(String),
}

impl Request {
    /// The only way in for requests as data. `null` means no parameters.
    pub fn read(method: &str, params: Value) -> Result<Self, InvalidRequest> {
        if !method_names().iter().any(|name| name == method) {
            return Err(InvalidRequest::UnknownMethod(method.into()));
        }
        let params = match params {
            Value::Null => json!({}),
            Value::Object(_) => params,
            _ => return Err(InvalidRequest::Params("expected an object".into())),
        };
        let request = Map::from_iter([(method.to_owned(), params)]);
        serde_json::from_value(Value::Object(request))
            .map_err(|error| InvalidRequest::Params(error.to_string()))
    }
}

/// The names of all requests, as `read` expects them. Every frontend needs them,
/// but only `retune schema` needs the schema, which would be large in the others.
pub fn method_names() -> &'static [String] {
    static METHODS: std::sync::LazyLock<Vec<String>> =
        std::sync::LazyLock::new(|| NAMES.iter().map(|name| camel_case(name)).collect());
    &METHODS
}

fn camel_case(name: &str) -> String {
    let (first, rest) = name.split_at(1);
    first.to_lowercase() + rest
}

/// Describes every request, reply and event as JSON Schema, for frontends in
/// other languages.
pub fn schema() -> Value {
    let mut schemas = SchemaSettings::draft2020_12().into_generator();
    let requests: Value = Request::json_schema(&mut schemas).into();
    let mut methods = Map::new();
    for (name, reply) in replies(&mut schemas) {
        let name = camel_case(name);
        let request = requests["oneOf"]
            .as_array()
            .and_then(|all| {
                all.iter()
                    .find(|one| one["properties"].get(&name).is_some())
            })
            .expect("every request has a schema");
        let mut method = Map::new();
        if let Some(description) = request.get("description") {
            method.insert("description".into(), description.clone());
        }
        method.insert("params".into(), request["properties"][&name].clone());
        method.insert("result".into(), reply);
        methods.insert(name, method.into());
    }
    let progress: Value = schemas.subschema_for::<Progress>().into();
    let event: Value = schemas.subschema_for::<AppEvent>().into();
    let failure: Value = schemas.subschema_for::<UserMessage>().into();
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "methods": methods,
        "event": event,
        "progress": progress,
        "failure": failure,
        "$defs": schemas.take_definitions(true),
    })
}
