//! Opens an app-data directory. Every host starts here, before it creates
//! sessions, so interrupted writes are recovered once and in the same order.
use crate::{
    playlists::PlaylistCache,
    restore, spotify_sync_commit,
    store::{
        Cooldown, FsCooldownStore, FsOverlayStore, FsPlaylistStore, FsSettingsStore,
        FsSpotifyLibraryStore, OverlayStore, Settings, SpotifyLibraryState, StoreError,
    },
};
use retune_core::model::{Library, LibraryFingerprint};
use std::path::Path;

pub struct StartupFiles {
    pub library: Library,
    pub fingerprints: LibraryFingerprint,
    /// Tell the user when their library was set aside as unreadable.
    pub recovery_notice: Option<String>,
    pub spotify_library: SpotifyLibraryState,
    pub spotify_library_store: FsSpotifyLibraryStore,
    pub playlists: PlaylistCache,
    pub settings: Settings,
    pub startup_cooldown: Option<Cooldown>,
}

/// Blocks on file I/O and may write: it finishes interrupted transactions and
/// creates missing files. `first_library` supplies the library of a new install.
pub fn load(
    app_data_dir: &Path,
    first_library: impl FnOnce() -> Library,
) -> Result<StartupFiles, Box<dyn std::error::Error + Send + Sync>> {
    spotify_sync_commit::Store::new(app_data_dir)
        .recover()
        .map_err(std::io::Error::other)?;
    restore::RestoreStore::new(app_data_dir)
        .recover()
        .map_err(std::io::Error::other)?;
    let store = FsOverlayStore::new(app_data_dir);
    let mut fingerprints = Default::default();
    let (library, recovery_notice, needs_save) = match store
        .load_with_fingerprints(Some(&mut fingerprints))
    {
        Ok(Some(library)) => (library, None, false),
        Ok(None) => {
            let library = first_library();
            (library, None, true)
        }
        Err(StoreError::Import(error)) => {
            let corrupt = store.quarantine_corrupt()?;
            let library = Library::new();
            (
            library,
            Some(format!(
                "Retune could not load your library ({error}). The corrupt file was moved to {} and an empty library was started.",
                corrupt.display()
            )),
            true,
        )
        }
        Err(error) => return Err(error.into()),
    };
    if needs_save {
        store.save(&library)?;
    }
    let spotify_library_store = FsSpotifyLibraryStore::new(app_data_dir);
    let spotify_library = spotify_library_store.load()?;
    let playlists = FsPlaylistStore::new(app_data_dir).load()?;
    let settings = FsSettingsStore::new(app_data_dir).load_for_startup()?;
    let startup_cooldown = FsCooldownStore::new(app_data_dir)
        .effective_cooldown(crate::unix_now())
        .map_err(std::io::Error::other)?;
    Ok(StartupFiles {
        library,
        fingerprints,
        recovery_notice,
        spotify_library,
        spotify_library_store,
        playlists,
        settings,
        startup_cooldown,
    })
}
