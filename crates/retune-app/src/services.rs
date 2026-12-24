//! A running Retune without a frontend. `Services::open` connects every
//! service to one app-data directory, `start` begins background work, and the
//! methods here run the actions a user can take. A host supplies an event
//! callback and a way to open URLs; it adds windows, prompts or output.
mod backup;
mod browse;
mod importer;
mod library;
mod lists;
mod local_import;
mod playback;
mod playlists;
mod review;
mod settings;
mod spotify;
mod startup;

pub use backup::BackupImport;
pub use browse::{SpotifyDestination, SpotifyNavigation};
pub use lists::{ListRow, ListSource, TrackList};
pub use spotify::{ConnectionState, SpotifySyncStatus};
pub use startup::Background;

use crate::{
    artwork::LocalArtworkCache,
    lastfm::{self, connection},
    local_files::ImportSummary,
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
    Application, InitialMusic,
};
use retune_spotify::{
    catalog::SpotifyCatalog,
    tokens::{CachedTokenStore, EncryptedFsTokenStore, TokenStore},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64},
        Arc, Mutex,
    },
};

pub type SharedTokenStore = Arc<CachedTokenStore<Box<dyn TokenStore>>>;

/// Something a frontend may want to show. State changes carry no data: read
/// the current state from `Services`.
#[derive(Clone, Debug)]
pub enum AppEvent {
    LibraryChanged,
    PlaylistsChanged,
    /// Carries the theme when that changed.
    SettingsChanged(Option<Theme>),
    ConnectionChanged(ConnectionState),
    SyncStatusChanged,
    /// An empty message means the sync finished.
    SyncProgress(String),
    SyncProgressCount(SyncProgressCount),
    /// Scheduled or automatic sync failed. The cached library is unchanged.
    SyncFailed,
    LastfmChanged,
    ImportChanged,
    ImportApplyFinished(lastfm::importer::model::ImportApplyFinished),
    Player(PlayerStateEvent),
    PlaybackAuthorizationRequired(PlaybackAuthorizationPrompt),
    LocalImportStarted,
    LocalImportFailed,
    LocalImportComplete(ImportSummary),
    Notice(String),
    OperationError(String),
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
    pub library: LibraryState,
    pub application: Application,
    pub spotify_membership: SpotifyMembership,
    pub settings: SettingsState,
    pub cooldown_store: FsCooldownStore,
    pub artist_genres_store: FsArtistGenresStore,
    pub playlists: PlaylistState,
    pub token_store: SharedTokenStore,
    pub spotify_catalog: Arc<Mutex<SpotifyCatalog>>,
    pub spotify_session: SpotifySession,
    pub local_artwork_cache: LocalArtworkCache,
    pub playback: Arc<Playback>,
    pub lastfm: Arc<connection::Service>,
    pub lastfm_import: Arc<lastfm::importer::Service>,
    pub sync_orchestrator: SyncOrchestrator,
    pub restore_mutations: Arc<RestoreMutationState>,
    sync_membership_store: FsSpotifyLibraryStore,
    spotify_catalog_store: FsSpotifyCatalogStore,
    spotify_catalog_saved_generation: Arc<AtomicU64>,
    spotify_catalog_flush_gate: Arc<Mutex<()>>,
    /// What would otherwise run, and keep the services alive, without end.
    background: Mutex<Vec<tokio::task::AbortHandle>>,
    /// Shared with every running apply worker, to tell when none is left.
    apply_workers: Arc<()>,
    playback_effects: PlaybackEffects,
    local_import_active: Arc<AtomicBool>,
    boot: Mutex<Option<startup::Boot>>,
    hydrated: tokio::sync::watch::Sender<u8>,
    initial_music: Mutex<Option<InitialMusic>>,
    app_data_dir: PathBuf,
    development_credentials: bool,
    events: EventSink,
    open_url: UrlOpener,
    _data_folder: Option<DataFolderLock>,
}

impl Services {
    /// Connects the services. Does no network work and emits nothing.
    pub fn open(
        app_data_dir: &Path,
        files: StartupFiles,
        host: Host,
    ) -> Result<Arc<Self>, Box<dyn std::error::Error + Send + Sync>> {
        let StartupFiles {
            lock,
            library,
            fingerprints,
            recovery_notice,
            spotify_library,
            spotify_library_store,
            playlists,
            settings,
            startup_cooldown,
        } = files;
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
        let lastfm_events = Arc::clone(&host.events);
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
            apply_workers: Default::default(),
            local_import_active: Arc::new(AtomicBool::new(false)),
            restore_mutations,
            boot: Mutex::new(Some(boot)),
            hydrated: tokio::sync::watch::channel(0).0,
            initial_music: Mutex::new(Some(initial_music)),
            app_data_dir: app_data_dir.to_owned(),
            development_credentials: host.development_credentials,
            events: host.events,
            open_url: host.open_url,
            _data_folder: Some(lock),
        }))
    }

    /// The unfiltered music view reserved at open, for a frontend that wants
    /// to prepare its first screen early. Returned once.
    pub fn take_initial_music(&self) -> Option<InitialMusic> {
        self.initial_music
            .lock()
            .expect("initial music mutex poisoned")
            .take()
    }

    pub fn emit(&self, event: AppEvent) -> Result<(), String> {
        (self.events)(event)
    }

    pub fn notify_error(&self, error: String) {
        log::error!("{error}");
        let _ = self.emit(AppEvent::OperationError(error));
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Services {
    /// Services over a scratch directory that contact nothing.
    pub fn for_test(
        app_data_dir: impl AsRef<Path>,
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
            apply_workers: Default::default(),
            local_import_active: Default::default(),
            restore_mutations,
            boot: Mutex::new(None),
            hydrated: tokio::sync::watch::channel(0).0,
            initial_music: Mutex::new(None),
            app_data_dir: app_data_dir.to_owned(),
            development_credentials: true,
            events: Arc::new(|_| Ok(())),
            open_url: Arc::new(|_| Err("Tests do not open a browser.".into())),
            _data_folder: None,
        }
    }
}
