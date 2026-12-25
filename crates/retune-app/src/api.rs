//! Everything a frontend can use. Open a data folder with `load`, connect the
//! services with `Services::open`, then `start` them. Actions are methods of
//! `Services`; what happens meanwhile arrives as `AppEvent`s.
pub use crate::{
    artwork::Cover,
    lastfm::{
        connection::{credentials_from, Credentials, LastFmState},
        importer::{
            model::{ImportApplyFinished, ImportStateView, SyncStatus},
            ReviewBatchKey,
        },
        review::{
            model::{
                AcceptAllSummary, AlbumCandidate, AlbumRelation, ApplyFailureCode,
                CollectionAlbumCandidate, CollectionAlbumCoverage, CollectionAlbumPreviewCoverage,
                CollectionCoverage, CollectionMatchView, CollectionTrackMatchStatus,
                CollectionTrackStatus, Confidence, CountMode, ImportDefaults, ImportMatchSelection,
                ImportPhase, ImportQueueItem, ImportQueuePage, MatchResult,
                QueueStatus as ImportQueueStatus, RetryableError, ReviewAction, RowDecision,
                RowStatus, SourceRow, SourceVariant,
            },
            AlbumChoice, AlbumMatch, ImportPageItem, ImportPageView, LibraryMatchInfo,
            QueueEntry as ImportQueueEntry, QueuePatch as ImportQueuePatch,
            QueueRequest as ImportQueueRequest, QueueSort as ImportQueueSort,
            QueueWindow as ImportQueueWindow, ReviewControls, ReviewCursor, ReviewDraft,
            ReviewReceipt, ReviewStep, LASTFM_QUEUE_PAGE_LIMIT,
        },
        status::SyncProgress as PlaySyncProgress,
    },
    library_view::{RatingView, SelectionDto, TrackInfoView},
    local_files::{FailedImport, ImportSummary},
    playback::{
        AudioCacheUsage, PlayOutcome, PlayRequest, PlaybackAuthorizationPrompt,
        PlaybackAuthorizationReason, PlaybackBackend, PlayerStateEvent, PreloadRequest,
        QueueRequest, RepeatMode, TransportPreference,
    },
    playback_resources::{LibraryOrder, LibraryQueue, PlaybackResource, PlaylistQueue},
    playlist_view::{
        ExternalTrack, PlaylistListView, PlaylistRow, PlaylistTrackView, PlaylistTracksReply,
    },
    playlists::Shadow,
    request::{
        method_names, schema, Artwork, BackupReply, Following, InvalidRequest, OnProgress,
        PlayReply, Request, TrackId,
    },
    services::{
        AppEvent, Background, BackupImport, BrowseSelection, ConnectionState, Host, KnownView,
        ListRow, ListSource, NavigationRequest, PlaylistTracks, Queue, Services, Sort,
        SpotifyDestination, SpotifyNavigation, SpotifySyncStatus, Track, TrackFilter, TrackList,
        TrackPage, TrackRef,
    },
    settings::{BrowserPanes, SettingsPatch, SettingsView, Theme},
    shadow_playlists::{Candidate as ShadowCandidate, Progress as ShadowProgress},
    spotify_browse::{
        AlbumPageTrackView, AlbumPageView, ArtistPageView, Cooldown, CooldownKind, SearchAlbum,
        SearchArtist, SearchGroup, SearchTrack,
    },
    spotify_provider::{ArtistAlbumsPage, SearchResults},
    spotify_sync::SyncProgressCount,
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

/// The log target of messages that belong in a problem report.
pub const DIAGNOSTICS_LOG_TARGET: &str = "retune::diagnostics";
