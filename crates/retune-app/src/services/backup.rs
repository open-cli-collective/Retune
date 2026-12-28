//! Exporting, restoring and merging backups.
use super::{AppEvent, Services};
use crate::{
    backup::{
        commit_restore, export_with_settings_and_mappings, import_with_settings_and_mappings,
        read_backup, refresh_completed_restore_with, snapshot_export_aggregates, write_export_with,
        ImportedBackup,
    },
    durable_file::atomic_write,
    message::UserMessage,
};
use std::{path::PathBuf, sync::Arc};

/// A backup that has been read and checked but not applied.
pub struct BackupImport {
    contents: ImportedBackup,
    replace: bool,
}

impl BackupImport {
    /// True when applying it replaces the library, which cannot be undone.
    /// Ask the user first.
    pub fn replaces_library(&self) -> bool {
        self.replace
    }

    pub fn track_count(&self) -> usize {
        self.contents.0.tracks().len()
    }
}

impl Services {
    pub async fn export_backup(&self, path: PathBuf) -> Result<(), UserMessage> {
        let lastfm_mappings = self.lastfm_import.export_mappings().await;
        let (library, settings, playlists) =
            snapshot_export_aggregates(&self.library, &self.settings, &self.playlists)?;
        crate::tasks::spawn_blocking(move || {
            write_export_with(
                export_with_settings_and_mappings(
                    &library,
                    &settings,
                    &playlists,
                    Some(&lastfm_mappings),
                ),
                |bytes| atomic_write(&path, bytes, None),
            )
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(Into::into)
    }

    /// Reads a backup without changing anything. With `replace` it will
    /// restore everything it holds; otherwise only its tracks are merged in.
    pub async fn read_backup(
        &self,
        path: PathBuf,
        replace: bool,
    ) -> Result<BackupImport, UserMessage> {
        crate::tasks::spawn_blocking(move || {
            import_with_settings_and_mappings(&read_backup(&path)?, replace)
        })
        .await
        .map_err(|error| error.to_string())?
        .map(|contents| BackupImport { contents, replace })
        .map_err(Into::into)
    }

    pub async fn apply_backup(self: &Arc<Self>, backup: BackupImport) -> Result<(), UserMessage> {
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || services.apply_backup_blocking(backup))
            .await
            .map_err(|error| error.to_string())?
            .map_err(Into::into)
    }

    fn apply_backup_blocking(self: &Arc<Self>, backup: BackupImport) -> Result<(), String> {
        let (library, settings, playlists, lastfm_mappings) = backup.contents;
        if !backup.replace {
            self.library.mutate(|current| {
                current.merge(library);
                Ok(())
            })?;
            let _ = self.emit(AppEvent::LibraryChanged);
            return Ok(());
        }
        commit_restore(
            &self.library,
            &self.settings,
            &self.playlists,
            &self.lastfm_import,
            &self.restore_mutations,
            &self.app_data_dir,
            library,
            settings,
            playlists,
            lastfm_mappings,
            |refresh| {
                refresh_completed_restore_with(
                    refresh,
                    |previous, current| {
                        self.settings_changed(previous, current)?;
                        let services = Arc::clone(self);
                        let shuffle = current.shuffle;
                        crate::tasks::spawn(async move {
                            let event = services.playback.set_shuffle(shuffle).await;
                            let _ = services.emit(AppEvent::Player(event));
                        });
                        Ok(())
                    },
                    || self.emit(AppEvent::PlaylistsChanged),
                    || self.emit(AppEvent::LibraryChanged),
                )
            },
        )
    }
}
