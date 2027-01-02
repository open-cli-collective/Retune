//! Everything a frontend can use. Open a data folder with `load`, connect the
//! services with `Services::open`, then `start` them. Actions are methods of
//! `Services`; what happens meanwhile arrives as `AppEvent`s.
#[cfg(feature = "media-keys")]
pub use crate::media_keys::MediaKeys;
pub use crate::{
    archive::FullRestore,
    artwork::Cover,
    durable_file::atomic_write,
    handover::{chosen_frontend, data_folder, installed_frontend, saved_language, start_frontend},
    lastfm::{
        connection::{credentials_from, Credentials, LastFmState},
        importer::{
            model::{ImportApplyFinished, ImportStateView, SyncStatus},
            ReviewBatchKey, ReviewTarget,
        },
        review::{
            model::{
                AcceptAllSummary, AlbumCandidate, AlbumRelation, CollectionAlbumCandidate,
                CollectionAlbumCoverage, CollectionAlbumPreviewCoverage, CollectionCoverage,
                CollectionMatchView, CollectionTrackMatchStatus, CollectionTrackStatus, Confidence,
                CountMode, ImportDefaults, ImportMatchSelection, ImportPhase, ImportQueueItem,
                ImportQueuePage, MatchResult, QueueStatus as ImportQueueStatus, RetryableError,
                ReviewAction, RowDecision, RowStatus, SourceRow, SourceVariant,
            },
            AlbumChoice, AlbumMatch, ImportPageItem, ImportPageView, LibraryMatchInfo,
            QueueEntry as ImportQueueEntry, QueuePatch as ImportQueuePatch,
            QueueRequest as ImportQueueRequest, QueueSort as ImportQueueSort,
            QueueWindow as ImportQueueWindow, ReviewAdvance, ReviewControls, ReviewCursor,
            ReviewDraft, ReviewEdits, ReviewReceipt, ReviewStep, ReviewView,
            StateWords as ImportStateWords, LASTFM_QUEUE_PAGE_LIMIT,
        },
        status::SyncProgress as PlaySyncProgress,
    },
    library::{LibraryChanges, LibraryRevision},
    library_view::{RatingView, SelectionDto, TrackInfoView},
    local_files::{FailedImport, ImportSummary},
    message::{MessageCode, UserMessage},
    playback::{
        AudioCacheUsage, PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt,
        PlaybackAuthorizationReason, PlaybackBackend, PlayerStateEvent, PreloadRequest,
        QueueRequest, RepeatMode, TransportPreference,
    },
    playback_resources::{LibraryOrder, LibraryQueue, PlaybackResource, PlaylistQueue},
    playlist_view::{
        ExternalTrack, PlaylistListView, PlaylistRow, PlaylistTrackView, PlaylistTracksReply,
        ShadowView,
    },
    playlists::Shadow,
    relink::RelinkPlan,
    request::{
        method_names, schema, Artwork, BackupReply, Following, InvalidRequest, OnProgress,
        PlayReply, Progress, Request, TrackId,
    },
    serve::{serve, Output},
    services::{
        review::{ReviewEditor, ReviewUpdate},
        AppEvent, Background, BackupImport, BrowseSelection, ClientEvents, ClientUpdate,
        ConnectionState, Host, KnownView, ListRow, ListSource, NavigationRequest, PlaylistTracks,
        Queue, Services, Song, SongBrowser, SongFacet, SongFocus, SongGroups, SongList,
        SongPlayback, SongQuery, SongRead, SongReply, SongSelection, SongView, Sort, SpotifyChange,
        SpotifyDestination, SpotifyNavigation, SpotifySyncStatus, SpotifyUpdate, Track,
        TrackActivity, TrackCursor, TrackFilter, TrackList, TrackPage, TrackRef, IMPORTER_WINDOW,
    },
    settings::{BrowserPanes, SettingsPatch, SettingsView, Theme},
    shadow_playlists::{Candidate as ShadowCandidate, Progress as ShadowProgress},
    spotify_actions::writes::Edit as SpotifyMembershipChange,
    spotify_browse::{
        AlbumPageTrackView, AlbumPageView, ArtistPageView, Cooldown, CooldownKind, SearchAlbum,
        SearchArtist, SearchGroup, SearchTrack, SpotifyBackTarget, SpotifyHistory, SpotifyQuery,
        SpotifyReleases, SpotifyRoute, SpotifyRouteAction, SpotifyRouteRequest, SpotifySearch,
        SpotifySearchPage, SpotifyTracks,
    },
    spotify_provider::{ArtistAlbumsPage, SearchResults},
    spotify_sync::{LibraryKind, SectionProgress, SyncProgressCount},
    startup::{load, FirstLibrary, StartupFiles},
    suggestions::MetadataValues,
    track_edits::{
        DecisionTrack, GetInfoEdit, GetInfoTargets, LibrarySources, MergeEdit, RatingChange,
        TrackMergePreview,
    },
    track_order::{SortColumn, TrackSort},
    track_selection::TrackSelection,
};
pub use retune_audio::Artwork as CoverImage;
pub use retune_core::model::{MergePlayCount, SourceId};
/// The genre of tracks without one.
pub use retune_core::UNCATEGORIZED;

/// Where users create the Spotify app that `spotify_client_id` belongs to.
pub const SPOTIFY_APPS_PAGE: &str = "https://developer.spotify.com/dashboard";
/// The redirect URI that the Spotify app needs, exactly like this.
pub const SPOTIFY_REDIRECT_URI: &str = "http://127.0.0.1:8898/callback";

#[test]
fn the_redirect_uri_is_the_one_that_sign_in_uses() {
    use retune_spotify::auth;
    let used = auth::loopback_redirect_uri(auth::OAUTH_LOOPBACK_PORT, auth::WEB_CALLBACK_PATH);
    assert_eq!(used.unwrap(), SPOTIFY_REDIRECT_URI);
}

/// The log target of messages that belong in a problem report.
pub const DIAGNOSTICS_LOG_TARGET: &str = "retune::diagnostics";
