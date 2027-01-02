//! A running Retune without a frontend. `Services::open` connects every
//! service to one app-data directory, `start` begins background work, and the
//! methods here run the actions a user can take. A host supplies an event
//! callback and a way to open URLs; it adds windows, prompts or output.
mod backup;
mod browse;
mod clients;
mod handover;
mod importer;
mod importer_window;
mod library;
mod lists;
mod local_import;
mod playback;
mod player;
mod playlists;
pub(crate) mod review;
mod settings;
mod spotify;
mod startup;
pub(crate) mod views;

pub use backup::BackupImport;
pub use browse::{SpotifyChange, SpotifyDestination, SpotifyNavigation, SpotifyUpdate};
use clients::Clients;
pub use clients::{ClientEvents, ClientUpdate};
use importer_window::ImporterWindow;
pub use importer_window::IMPORTER_WINDOW;
pub use lists::{
    ListRow, ListSource, PlaylistTracks, Queue, Song, SongBrowser, SongFacet, SongFocus,
    SongGroups, SongList, SongPlayback, SongQuery, SongRead, SongReply, SongSelection, SongView,
    Sort, Track, TrackActivity, TrackCursor, TrackFilter, TrackList, TrackPage, TrackRef,
};
use player::Player;
pub use spotify::{ConnectionState, SpotifySyncStatus};
pub use startup::Background;
use views::FirstView;
pub use views::{BrowseSelection, KnownView, NavigationRequest};

use crate::{
    artwork::LocalArtworkCache,
    lastfm::{self, connection},
    local_files::ImportSummary,
    message::UserMessage,
    playback::{
        AudioSettings, Playback, PlaybackAuthorizationPrompt, PlaybackEffects, PlayerStateEvent,
    },
    restore_latch::RestoreMutationState,
    settings::Theme,
    spotify_membership::SpotifyMembership,
    spotify_session::SpotifySession,
    spotify_sync::{SyncOrchestrator, SyncProgressCount},
    startup::{DataFolderLock, StartupFiles},
    store::{
        FsArtistGenresStore, FsCooldownStore, FsOverlayStore, FsPlaylistStore, FsSettingsStore,
        FsSpotifyCatalogStore, FsSpotifyLibraryStore, FsTokenStore, LibraryState, PlaylistState,
        SettingsState,
    },
    track_order::TrackSort,
    Application,
};
use retune_spotify::{
    catalog::SpotifyCatalog,
    tokens::{CachedTokenStore, EncryptedFsTokenStore, TokenStore},
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64},
        Arc, Mutex,
    },
};
use tokio::sync::watch;

pub type SharedTokenStore = Arc<CachedTokenStore<Box<dyn TokenStore>>>;

/// Something a frontend may want to show. State changes carry no data: read
/// the current state from `Services`.
#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "event", content = "data", rename_all = "camelCase")]
pub enum AppEvent {
    LibraryChanged,
    SpotifyChanged(SpotifyChange),
    PlaylistsChanged,
    /// Carries the theme when that changed.
    SettingsChanged(Option<Theme>),
    ConnectionChanged(ConnectionState),
    SyncStatusChanged,
    /// Nothing means the sync finished.
    SyncProgress(Option<UserMessage>),
    SyncProgressCount(SyncProgressCount),
    /// Scheduled or automatic sync failed. The cached library is unchanged.
    SyncFailed,
    LastfmChanged,
    /// The importer's window asks to show the account and its settings.
    LastfmSettingsWanted,
    ImportChanged,
    /// Echoed in the commit reply. Independent of the queue index revision.
    ImportReviewCommitted {
        revision: u64,
    },
    /// The originating editor receives the updated detail in its reply.
    ImportDetailReturned {
        editor: String,
        batch_id: u32,
    },
    ImportApplyFinished(lastfm::importer::model::ImportApplyFinished),
    Player(PlayerStateEvent),
    PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt),
    LocalImportStarted,
    LocalImportFailed,
    LocalImportComplete(ImportSummary),
    Notice(UserMessage),
    OperationError(UserMessage),
    OperationRecovered,
}

pub type EventSink = Arc<dyn Fn(AppEvent) -> Result<(), String> + Send + Sync>;
pub type UrlOpener = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// What a frontend supplies.
pub struct Host {
    /// Sent to Last.fm as the client version.
    pub version: String,
    /// Development builds keep credentials in files only the user can read.
    /// Release builds must pass false, so credentials stay encrypted.
    pub development_credentials: bool,
    pub lastfm: Option<connection::Credentials>,
    /// Called from any thread. Return quickly and do not call back into a
    /// service that may be publishing the event.
    pub events: EventSink,
    pub open_url: UrlOpener,
}

pub struct Services {
    pub(crate) library: LibraryState,
    pub(crate) application: Application,
    pub(crate) spotify_membership: SpotifyMembership,
    pub(crate) settings: SettingsState,
    pub(crate) cooldown_store: FsCooldownStore,
    pub(crate) artist_genres_store: FsArtistGenresStore,
    pub(crate) playlists: PlaylistState,
    pub(crate) token_store: SharedTokenStore,
    pub(crate) spotify_catalog: Arc<Mutex<SpotifyCatalog>>,
    pub(crate) spotify_session: SpotifySession,
    pub(crate) local_artwork_cache: LocalArtworkCache,
    pub(crate) playback: Arc<Playback>,
    pub(crate) lastfm: Arc<connection::Service>,
    pub(crate) lastfm_import: Arc<lastfm::importer::Service>,
    player: Arc<watch::Sender<Player>>,
    pub(crate) sync_orchestrator: SyncOrchestrator,
    pub(crate) restore_mutations: Arc<RestoreMutationState>,
    sync_membership_store: FsSpotifyLibraryStore,
    spotify_catalog_store: FsSpotifyCatalogStore,
    spotify_catalog_saved_generation: Arc<AtomicU64>,
    spotify_catalog_flush_gate: Arc<Mutex<()>>,
    /// What would otherwise run, and keep the services alive, without end.
    background: Mutex<Vec<tokio::task::AbortHandle>>,
    maintenance: Arc<Mutex<startup::Maintenance>>,
    playback_effects: PlaybackEffects,
    local_import_active: Arc<AtomicBool>,
    boot: Mutex<Option<startup::Boot>>,
    importer_window: Arc<ImporterWindow>,
    /// Held while another frontend is started, and until this one has quit.
    switching: tokio::sync::Mutex<()>,
    shadow_authorized: watch::Sender<bool>,
    hydrated: tokio::sync::watch::Sender<u8>,
    first_view: Mutex<Option<FirstView>>,
    missing_after_restore: bool,
    pub(crate) app_data_dir: PathBuf,
    development_credentials: bool,
    clients: Arc<Clients>,
    events: EventSink,
    open_url: UrlOpener,
    _data_folder: Option<DataFolderLock>,
}

impl Services {
    pub fn missing_after_restore(&self) -> bool {
        self.missing_after_restore
    }

    /// Connects the services. Does no network work and emits nothing.
    pub fn open(
        files: StartupFiles,
        host: Host,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let player = Player::watch();
        let importer_window = Arc::<ImporterWindow>::default();
        let clients = Arc::<Clients>::default();
        let events: EventSink = {
            let clients = Arc::downgrade(&clients);
            let player = Arc::clone(&player);
            let importer_window = Arc::clone(&importer_window);
            Arc::new(move |event| {
                Player::observe(&player, &event);
                importer_window.event(&event);
                if let Some(clients) = clients.upgrade() {
                    clients.publish(&event);
                }
                (host.events)(event)
            })
        };
        let StartupFiles {
            missing_after_restore,
            app_data_dir,
            lock,
            library,
            fingerprints,
            recovery_notice,
            spotify_library,
            spotify_library_store,
            playlists,
            settings,
            startup_cooldown,
            handover,
        } = files;
        let app_data_dir = app_data_dir.as_path();
        let spotify_catalog = Arc::new(Mutex::new(SpotifyCatalog::default()));
        let spotify_catalog_store = FsSpotifyCatalogStore::new(app_data_dir);
        let spotify_catalog_saved_generation = Arc::new(AtomicU64::new(0));
        let spotify_catalog_flush_gate = Arc::new(Mutex::new(()));
        let catalog_hydration = startup::spawn_catalog_hydration(
            Arc::clone(&spotify_catalog),
            Arc::clone(&spotify_catalog_saved_generation),
            Arc::clone(&spotify_catalog_flush_gate),
            {
                let store = spotify_catalog_store.clone();
                move || store.load()
            },
        );
        // Development builds keep tokens in a 0600 plaintext file. Release
        // keeps only the encryption key in the native credential store.
        let backing: Box<dyn TokenStore> = if host.development_credentials {
            Box::new(FsTokenStore::new(app_data_dir))
        } else {
            Box::new(EncryptedFsTokenStore::new(app_data_dir).map_err(std::io::Error::other)?)
        };
        let token_store = Arc::new(CachedTokenStore::new(backing));
        let lastfm_events = Arc::clone(&events);
        let lastfm = connection::Service::new_unhydrated(
            app_data_dir,
            host.development_credentials,
            settings.lastfm_scrobbling,
            host.lastfm,
            &host.version,
            Arc::new(move |_| {
                let _ = lastfm_events(AppEvent::LastfmChanged);
            }),
        );
        let restore_mutations = Arc::new(RestoreMutationState::default());
        let lastfm_import = lastfm::importer::Service::new_unhydrated_with_restore_state(
            app_data_dir,
            Arc::clone(&restore_mutations),
        );
        let spotify_session = SpotifySession::configured(
            &settings.spotify_client_id,
            Arc::clone(&token_store),
            Arc::clone(&spotify_catalog),
        );
        let playback = Arc::new(Playback::new(
            settings.repeat,
            settings.shuffle,
            settings.volume,
            settings.play_threshold_percent,
            AudioSettings {
                bitrate: settings.streaming_bitrate,
                normalize: settings.normalize_volume,
                gapless: settings.gapless,
                cache_gb: settings.audio_cache_gb,
            },
            Some(app_data_dir.to_owned()),
        ));
        playback.set_requested_backend(settings.playback_backend);
        let (playback_effects, playback_worker) = PlaybackEffects::channel();
        let boot = startup::Boot {
            recovery_notice,
            cooldown: startup_cooldown,
            catalog_hydration,
            playback_worker,
            handover,
        };
        let library = LibraryState::from_checkpoint(
            library,
            FsOverlayStore::new(app_data_dir),
            Arc::clone(&restore_mutations),
            fingerprints,
        );
        let (application, initial_music) = Application::with_initial_music(
            library.browse_snapshot(None),
            TrackSort::saved(&settings),
        );
        Ok(Arc::new(Self {
            library,
            application,
            sync_membership_store: spotify_library_store.clone(),
            spotify_membership: SpotifyMembership::new_with_restore_state(
                spotify_library,
                spotify_library_store,
                Arc::clone(&restore_mutations),
            ),
            settings: SettingsState::new_with_restore_state(
                settings,
                FsSettingsStore::new(app_data_dir),
                Arc::clone(&restore_mutations),
            ),
            cooldown_store: FsCooldownStore::new(app_data_dir),
            artist_genres_store: FsArtistGenresStore::new(app_data_dir),
            playlists: PlaylistState::new_with_restore_state(
                playlists,
                FsPlaylistStore::new(app_data_dir),
                Arc::clone(&restore_mutations),
            ),
            token_store,
            spotify_catalog,
            spotify_catalog_store,
            spotify_catalog_saved_generation,
            spotify_catalog_flush_gate,
            local_artwork_cache: LocalArtworkCache::new(app_data_dir.join("artwork-cache")),
            playback,
            playback_effects,
            lastfm,
            lastfm_import,
            spotify_session,
            sync_orchestrator: SyncOrchestrator::default(),
            background: Default::default(),
            maintenance: Default::default(),
            local_import_active: Arc::new(AtomicBool::new(false)),
            restore_mutations,
            boot: Mutex::new(Some(boot)),
            switching: tokio::sync::Mutex::default(),
            shadow_authorized: watch::channel(false).0,
            hydrated: tokio::sync::watch::channel(0).0,
            first_view: Mutex::new(Some(FirstView::Reserved(initial_music))),
            app_data_dir: app_data_dir.to_owned(),
            missing_after_restore,
            development_credentials: host.development_credentials,
            player,
            clients,
            events,
            open_url: host.open_url,
            importer_window,
            _data_folder: Some(lock),
        }))
    }

    pub(crate) fn emit(&self, event: AppEvent) -> Result<(), String> {
        (self.events)(event)
    }

    pub fn notify_error(&self, error: impl Into<UserMessage>) {
        let error = error.into();
        log::error!("{error}");
        let _ = self.emit(AppEvent::OperationError(error));
    }
}

#[cfg(test)]
impl Services {
    pub(crate) fn set_test_events(&mut self, sink: EventSink) {
        self.events = sink;
    }

    /// Services over a scratch directory that contact nothing.
    pub(crate) fn for_test(
        app_data_dir: impl AsRef<std::path::Path>,
        library: retune_core::model::Library,
        spotify_library: crate::store::SpotifyLibraryState,
        lastfm: Arc<connection::Service>,
        lastfm_import: Arc<lastfm::importer::Service>,
    ) -> Self {
        let app_data_dir = app_data_dir.as_ref();
        let restore_mutations = lastfm_import.restore_mutations();
        let spotify_library_store = FsSpotifyLibraryStore::new(app_data_dir);
        let library = LibraryState::new_with_restore_state(
            library,
            FsOverlayStore::new(app_data_dir),
            Arc::clone(&restore_mutations),
        );
        Self {
            application: Application::with_initial_music(
                library.browse_snapshot(None),
                Default::default(),
            )
            .0,
            library,
            sync_membership_store: spotify_library_store.clone(),
            spotify_membership: SpotifyMembership::new_with_restore_state(
                spotify_library,
                spotify_library_store,
                Arc::clone(&restore_mutations),
            ),
            settings: SettingsState::new_with_restore_state(
                Default::default(),
                FsSettingsStore::new(app_data_dir),
                Arc::clone(&restore_mutations),
            ),
            cooldown_store: FsCooldownStore::new(app_data_dir),
            artist_genres_store: FsArtistGenresStore::new(app_data_dir),
            playlists: PlaylistState::new_with_restore_state(
                Default::default(),
                FsPlaylistStore::new(app_data_dir),
                Arc::clone(&restore_mutations),
            ),
            token_store: Arc::new(CachedTokenStore::new(
                Box::new(FsTokenStore::new(app_data_dir)) as Box<dyn TokenStore>,
            )),
            spotify_catalog: Default::default(),
            spotify_catalog_store: FsSpotifyCatalogStore::new(app_data_dir),
            spotify_catalog_saved_generation: Default::default(),
            spotify_catalog_flush_gate: Default::default(),
            local_artwork_cache: LocalArtworkCache::new(app_data_dir.join("artwork-cache")),
            playback: Default::default(),
            playback_effects: PlaybackEffects::channel().0,
            lastfm,
            lastfm_import,
            spotify_session: SpotifySession::default(),
            sync_orchestrator: SyncOrchestrator::default(),
            background: Default::default(),
            maintenance: Default::default(),
            local_import_active: Default::default(),
            restore_mutations,
            boot: Mutex::new(None),
            importer_window: Default::default(),
            switching: tokio::sync::Mutex::default(),
            shadow_authorized: watch::channel(false).0,
            hydrated: tokio::sync::watch::channel(0).0,
            first_view: Mutex::new(None),
            app_data_dir: app_data_dir.to_owned(),
            missing_after_restore: false,
            development_credentials: true,
            player: Player::watch(),
            clients: Arc::default(),
            events: Arc::new(|_| Ok(())),
            open_url: Arc::new(|_| Err("Tests do not open a browser.".into())),
            _data_folder: None,
        }
    }
}
