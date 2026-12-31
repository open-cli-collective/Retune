//! Opens an app-data directory. Every host starts here, before it creates
//! sessions, so interrupted writes are recovered once and in the same order.
use crate::{
    handover::{self, Handover},
    message::{MessageCode, UserMessage},
    playlists::PlaylistCache,
    restore,
    settings::SettingsView,
    spotify_sync_commit,
    store::{
        Cooldown, FsCooldownStore, FsOverlayStore, FsPlaylistStore, FsSettingsStore,
        FsSpotifyLibraryStore, OverlayStore, Settings, SpotifyLibraryState, StoreError,
    },
};
use retune_core::model::{Library, LibraryFingerprint};
use std::{
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    time::Duration,
};

/// Held for as long as a program uses a data folder. Each program keeps the
/// library in memory and writes whole files, so a second one would undo the
/// first one's changes. The system releases it when the process ends.
pub struct DataFolderLock {
    _file: Option<File>,
}

impl DataFolderLock {
    /// Waits for a frontend that is quitting to leave the folder to this one.
    fn acquire(app_data_dir: &Path, successor: bool) -> Result<Self, UserMessage> {
        std::fs::create_dir_all(app_data_dir).map_err(not_loaded)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(app_data_dir.join("retune.lock"))
            .map_err(not_loaded)?;
        let lock = loop {
            match file.try_lock() {
                Err(TryLockError::WouldBlock) if successor && handover::is_coming(app_data_dir) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                lock => break lock,
            }
        };
        match lock {
            Ok(()) => Ok(Self { _file: Some(file) }),
            Err(TryLockError::WouldBlock) => Err(MessageCode::FolderInUse {
                folder: app_data_dir.display().to_string(),
            }
            .into()),
            // Some network folders cannot lock. That must not stop Retune.
            Err(TryLockError::Error(error)) => {
                log::warn!("Could not lock the data folder: {error}");
                Ok(Self { _file: None })
            }
        }
    }
}

fn not_loaded(error: impl std::fmt::Display) -> UserMessage {
    MessageCode::DataNotLoaded.saying(error.to_string())
}

/// The library of a new install.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirstLibrary {
    #[default]
    Empty,
    /// A few made-up tracks, for development.
    Demo,
}

pub struct StartupFiles {
    pub(crate) missing_after_restore: bool,
    pub(crate) app_data_dir: PathBuf,
    pub(crate) lock: DataFolderLock,
    pub(crate) library: Library,
    pub(crate) fingerprints: LibraryFingerprint,
    /// Tell the user when their library was set aside as unreadable.
    pub(crate) recovery_notice: Option<UserMessage>,
    pub(crate) spotify_library: SpotifyLibraryState,
    pub(crate) spotify_library_store: FsSpotifyLibraryStore,
    pub(crate) playlists: PlaylistCache,
    pub(crate) settings: Settings,
    pub(crate) startup_cooldown: Option<Cooldown>,
    /// If another frontend had this folder a moment ago.
    pub(crate) handover: Option<Handover>,
}

impl StartupFiles {
    /// For a frontend that shows itself before the services are open.
    pub fn settings(&self) -> SettingsView {
        SettingsView::new(&self.settings)
    }
}

/// Blocks on file I/O and may write: it finishes interrupted transactions and
/// creates missing files. Fails while another process has the folder open.
pub fn load(app_data_dir: &Path, first_library: FirstLibrary) -> Result<StartupFiles, UserMessage> {
    load_as(app_data_dir, first_library, handover::is_successor())
}

/// A successor waits for the last frontend, and takes what that left.
pub(crate) fn load_as(
    app_data_dir: &Path,
    first_library: FirstLibrary,
    successor: bool,
) -> Result<StartupFiles, UserMessage> {
    let lock = DataFolderLock::acquire(app_data_dir, successor)?;
    spotify_sync_commit::Store::new(app_data_dir)
        .recover()
        .map_err(not_loaded)?;
    restore::RestoreStore::new(app_data_dir)
        .recover()
        .map_err(not_loaded)?;
    let restored = crate::archive::recover(app_data_dir).map_err(not_loaded)?;
    let store = FsOverlayStore::new(app_data_dir);
    let mut fingerprints = Default::default();
    let (library, recovery_notice, needs_save) = match store
        .load_with_fingerprints(Some(&mut fingerprints))
    {
        Ok(Some(library)) => (library, None, false),
        Ok(None) => {
            let library = match first_library {
                FirstLibrary::Empty => Library::new(),
                FirstLibrary::Demo => crate::fixture::library(),
            };
            (library, None, true)
        }
        Err(StoreError::Import(error)) => {
            let corrupt = store.quarantine_corrupt().map_err(not_loaded)?;
            let moved_to = corrupt.display().to_string();
            let library = Library::new();
            (
            library,
            Some(MessageCode::LibraryDamaged { moved_to: moved_to.clone() }.saying(format!(
                "Retune could not load your library ({error}). The corrupt file was moved to {moved_to} and an empty library was started."
            ))),
            true,
        )
        }
        Err(error) => return Err(not_loaded(error)),
    };
    if needs_save {
        store.save(&library).map_err(not_loaded)?;
    }
    let spotify_library_store = FsSpotifyLibraryStore::new(app_data_dir);
    let spotify_library = spotify_library_store.load().map_err(not_loaded)?;
    let playlists = FsPlaylistStore::new(app_data_dir)
        .load()
        .map_err(not_loaded)?;
    let settings = FsSettingsStore::new(app_data_dir)
        .load_for_startup()
        .map_err(not_loaded)?;
    let startup_cooldown = FsCooldownStore::new(app_data_dir)
        .effective_cooldown(crate::unix_now())
        .map_err(not_loaded)?;
    let missing_after_restore = restored
        && library.tracks().iter().any(|track| {
            track.uri.starts_with("file:")
                && retune_audio::path_from_file_uri(&track.uri).is_ok_and(|path| !path.is_file())
        });
    Ok(StartupFiles {
        missing_after_restore,
        app_data_dir: app_data_dir.to_owned(),
        lock,
        library,
        fingerprints,
        recovery_notice,
        spotify_library,
        spotify_library_store,
        playlists,
        settings,
        startup_cooldown,
        handover: successor.then(|| handover::take(app_data_dir)).flatten(),
    })
}
