//! The portable backup file, and replacing current data with one.
use std::{fs, io::Read, path::Path};

use flate2::read::GzDecoder;
use retune_core::{io::SCHEMA_VERSION, model::Library};
use serde::{Deserialize, Serialize};

use crate::message::{MessageCode, UserMessage};
use crate::{
    lastfm::{
        importer::{self, normalize_restored_mappings, PersistedLastFmMappings},
        review::LASTFM_MAPPINGS_VERSION,
    },
    playlists::PlaylistCache,
    restore,
    restore_latch::RestoreMutationState,
    settings::{BrowserPanes, LastFmScrobblingProfile, Settings, Theme},
    store::{LibraryState, PlaylistState, SettingsState},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSettings {
    theme: Theme,
    zoom: f64,
    zebra: bool,
    #[serde(default)]
    pl_collapsed: bool,
    #[serde(default = "default_browser_visible")]
    browser_visible: bool,
    #[serde(default)]
    pub browser_panes: BrowserPanes,
    column_order: Vec<String>,
    #[serde(default)]
    column_widths: std::collections::BTreeMap<String, u32>,
    hidden_columns: Vec<String>,
    #[serde(default)]
    playlist_hidden_columns: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    playlist_column_orders: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    playlist_column_widths:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, u32>>,
    #[serde(default)]
    sort_column: Option<String>,
    #[serde(default)]
    sort_desc: bool,
    #[serde(default)]
    shuffle: bool,
    #[serde(default)]
    pub lastfm_scrobbling_profile: Option<LastFmScrobblingProfile>,
}

impl ExportSettings {
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            theme: settings.theme,
            zoom: settings.zoom,
            zebra: settings.zebra,
            pl_collapsed: settings.pl_collapsed,
            browser_visible: settings.browser_visible,
            browser_panes: settings.browser_panes,
            column_order: settings.column_order.clone(),
            column_widths: settings.column_widths.clone(),
            hidden_columns: settings.hidden_columns.clone(),
            playlist_hidden_columns: settings.playlist_hidden_columns.clone(),
            playlist_column_orders: settings.playlist_column_orders.clone(),
            playlist_column_widths: settings.playlist_column_widths.clone(),
            sort_column: settings.sort_column.clone(),
            sort_desc: settings.sort_desc,
            shuffle: settings.shuffle,
            lastfm_scrobbling_profile: settings.lastfm_scrobbling_profile.clone(),
        }
    }

    pub fn apply_to(self, settings: &mut Settings) -> Result<(), String> {
        settings.theme = self.theme;
        settings.zoom = self.zoom;
        settings.zebra = self.zebra;
        settings.pl_collapsed = self.pl_collapsed;
        settings.browser_visible = self.browser_visible;
        settings.browser_panes = self.browser_panes;
        settings.column_order = self.column_order;
        settings.column_widths = self.column_widths;
        settings.hidden_columns = self.hidden_columns;
        settings.playlist_hidden_columns = self.playlist_hidden_columns;
        settings.playlist_column_orders = self.playlist_column_orders;
        settings.playlist_column_widths = self.playlist_column_widths;
        settings.sort_column = self.sort_column;
        settings.sort_desc = self.sort_desc;
        settings.shuffle = self.shuffle;
        if self.lastfm_scrobbling_profile.is_some() {
            settings.lastfm_scrobbling_profile = self.lastfm_scrobbling_profile;
        }
        settings.normalize();
        settings.validate().map_err(|error| error.to_string())
    }
}

fn default_browser_visible() -> bool {
    true
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupV1 {
    version: u32,
    library: Library,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<ExportSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    playlists: Option<PlaylistCache>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lastfm_mappings: Option<PersistedLastFmMappings>,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

fn check_version(version: u32) -> Result<(), UserMessage> {
    if (1..=SCHEMA_VERSION).contains(&version) {
        return Ok(());
    }
    let text = format!("The backup version {version} is unsupported.");
    Err(MessageCode::BackupUnsupported.saying(text))
}

pub(crate) fn write_export_with(
    serialized: Result<Vec<u8>, UserMessage>,
    write: impl FnOnce(&[u8]) -> std::io::Result<()>,
) -> Result<(), UserMessage> {
    write(&serialized?).map_err(|error| MessageCode::BackupNotWritten.saying(error.to_string()))
}

pub(crate) fn snapshot_export_aggregates(
    library: &LibraryState,
    settings: &SettingsState,
    playlists: &PlaylistState,
) -> Result<(Library, Settings, PlaylistCache), UserMessage> {
    let library = library.lock().expect("library mutex poisoned").clone();
    let settings = settings.snapshot();
    let playlists = playlists.snapshot()?;
    Ok((library, settings, playlists))
}

#[cfg(test)]
pub fn export_with_settings(
    library: &Library,
    settings: &Settings,
    playlists: &PlaylistCache,
) -> Result<Vec<u8>, UserMessage> {
    export_with_settings_and_mappings(library, settings, playlists, None)
}

pub fn export_with_settings_and_mappings(
    library: &Library,
    settings: &Settings,
    playlists: &PlaylistCache,
    lastfm_mappings: Option<&PersistedLastFmMappings>,
) -> Result<Vec<u8>, UserMessage> {
    serde_json::to_vec(&BackupV1 {
        version: SCHEMA_VERSION,
        library: library.clone(),
        settings: Some(ExportSettings::from_settings(settings)),
        playlists: Some(playlists.clone()),
        lastfm_mappings: lastfm_mappings.cloned(),
    })
    .map_err(|error| error.to_string().into())
}

#[cfg(test)]
pub fn import_with_settings(
    bytes: &[u8],
    restore: bool,
) -> Result<(Library, Option<ExportSettings>, Option<PlaylistCache>), UserMessage> {
    import_with_settings_and_mappings(bytes, restore)
        .map(|(library, settings, playlists, _)| (library, settings, playlists))
}

pub type ImportedBackup = (
    Library,
    Option<ExportSettings>,
    Option<PlaylistCache>,
    Option<PersistedLastFmMappings>,
);

pub fn import_with_settings_and_mappings(
    bytes: &[u8],
    restore: bool,
) -> Result<ImportedBackup, UserMessage> {
    let json = decode_backup(bytes)?;
    let invalid = |error: String| MessageCode::BackupInvalid.saying(error);
    let envelope: BackupV1 = serde_json::from_slice(&json).map_err(|error| {
        // Another version can also have other contents.
        let version = serde_json::from_slice(&json).map(|Version { version }| version);
        version
            .ok()
            .and_then(|version| check_version(version).err())
            .unwrap_or_else(|| invalid(error.to_string()))
    })?;
    check_version(envelope.version)?;
    let settings = envelope.settings.filter(|_| restore);
    if let Some(settings) = &settings {
        settings
            .clone()
            .apply_to(&mut Settings::default())
            .map_err(invalid)?;
    }
    let playlists = envelope.playlists.filter(|_| restore);
    let lastfm_mappings = envelope.lastfm_mappings.filter(|_| restore);
    if lastfm_mappings
        .as_ref()
        .is_some_and(|mappings: &PersistedLastFmMappings| {
            mappings.version != LASTFM_MAPPINGS_VERSION
        })
    {
        return Err(
            MessageCode::BackupUnsupported.saying("The Last.fm mappings version is unsupported.")
        );
    }
    Ok((envelope.library, settings, playlists, lastfm_mappings))
}

pub(crate) fn read_backup(path: &Path) -> Result<Vec<u8>, UserMessage> {
    fs::read(path).map_err(|error| MessageCode::BackupNotRead.saying(error.to_string()))
}

fn decode_backup(bytes: &[u8]) -> Result<Vec<u8>, UserMessage> {
    if !bytes.starts_with(&[0x1f, 0x8b]) {
        return Ok(bytes.to_vec());
    }
    let mut decoded = Vec::new();
    GzDecoder::new(bytes)
        .read_to_end(&mut decoded)
        .map_err(|error| MessageCode::BackupInvalid.saying(error.to_string()))?;
    Ok(decoded)
}

pub struct RestoreRefresh {
    pub(crate) settings: Option<(Settings, Settings)>,
    pub(crate) playlists: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn commit_restore(
    library: &LibraryState,
    settings: &SettingsState,
    playlists: &PlaylistState,
    lastfm_import: &importer::Service,
    restore_mutations: &RestoreMutationState,
    app_data_dir: &Path,
    imported: Library,
    export_settings: Option<ExportSettings>,
    imported_playlists: Option<PlaylistCache>,
    imported_lastfm_mappings: Option<PersistedLastFmMappings>,
    after_complete: impl FnOnce(RestoreRefresh),
) -> Result<(), UserMessage> {
    let library_restore = library.begin_restore()?;
    let settings_restore = crate::tasks::block_on(settings.begin_transaction())?;
    let playlist_restore = crate::tasks::block_on(playlists.begin_restore())?;
    let mut mappings_restore = crate::tasks::block_on(lastfm_import.begin_mappings_restore())?;

    let before_library = library_restore.snapshot();
    let before_settings = settings_restore.snapshot();
    let after_settings = export_settings
        .map(|settings| {
            let mut next = before_settings.clone();
            settings.apply_to(&mut next)?;
            Ok::<_, UserMessage>(next)
        })
        .transpose()?;
    let after_mappings = imported_lastfm_mappings
        .map(normalize_restored_mappings)
        .transpose()?;
    let journal = restore::RestoreJournal::applying(
        restore::Change {
            before: before_library,
            after: imported,
        },
        after_settings.map(|after| restore::Change {
            before: before_settings,
            after,
        }),
        imported_playlists.map(|after| restore::Change {
            before: playlist_restore.snapshot(),
            after,
        }),
        after_mappings.map(|after| restore::Change {
            before: mappings_restore.snapshot(),
            after,
        }),
    );
    let store = restore::RestoreStore::new(app_data_dir);
    let journal = crate::transaction::commit(&store, restore_mutations, journal, |record| {
        use crate::transaction::JournalStore;
        store
            .replay(record)
            .map_err(|error| MessageCode::ChangeNotSaved.saying(error.to_string()))
    })?;

    // Publish once, from the same durable snapshots on both success paths.
    library_restore.install_recovered(journal.library.after);
    let refresh = RestoreRefresh {
        settings: journal.settings.map(|change| {
            settings_restore.install(change.after.clone());
            (change.before, change.after)
        }),
        playlists: journal.playlists.is_some(),
    };
    if let Some(change) = journal.playlists {
        playlist_restore.install_recovered(change.after);
    }
    if let Some(change) = journal.lastfm_mappings {
        mappings_restore.install_recovered(change.after);
    }
    drop(mappings_restore);
    drop(playlist_restore);
    drop(settings_restore);
    drop(library_restore);
    after_complete(refresh);
    Ok(())
}

pub fn refresh_completed_restore_with(
    refresh: RestoreRefresh,
    settings_refresh: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
    playlist_refresh: impl FnOnce() -> Result<(), String>,
    library_refresh: impl FnOnce() -> Result<(), String>,
) {
    if let Some((previous, settings)) = refresh.settings {
        if let Err(error) = settings_refresh(&previous, &settings) {
            log::warn!("Could not refresh restored settings: {error}");
        }
    }
    if refresh.playlists {
        if let Err(error) = playlist_refresh() {
            log::warn!("Could not refresh restored playlists: {error}");
        }
    }
    if let Err(error) = library_refresh() {
        log::warn!("Could not refresh restored library: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        sync::{mpsc, Arc, Barrier},
        time::Duration,
    };

    use flate2::{write::GzEncoder, Compression};

    use super::*;
    use crate::{
        durable_file::{atomic_write, atomic_write_with_failure, FailureStage},
        fixture,
        lastfm::connection,
        playlists,
        services::Services,
        store::SpotifyLibraryState,
    };
    use crate::{
        playback::{PlaybackBackend, RepeatMode},
        store::{FsOverlayStore, FsPlaylistStore, FsSettingsStore, OverlayStore},
    };
    use retune_core::model::NewTrack;
    use std::{
        collections::BTreeMap,
        sync::atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn backup_snapshot_and_playlist_projection_complete_without_lock_inversion() {
        let directory = tempfile::tempdir().unwrap();
        let library = Arc::new(LibraryState::new(
            Library::new(),
            crate::store::FsOverlayStore::new(directory.path()),
        ));
        let settings = Arc::new(SettingsState::new(
            Settings::default(),
            crate::store::FsSettingsStore::new(directory.path()),
        ));
        let playlists = Arc::new(PlaylistState::new(
            playlists::PlaylistCache {
                playlists: vec![playlists::CachedPlaylist {
                    id: "playlist".into(),
                    name: "Playlist".into(),
                    snapshot_id: "snapshot".into(),
                    owned: true,
                    owner: None,
                    track_count: 0,
                    tracks: Default::default(),
                    shadow: None,
                    track_metadata_version: playlists::TRACK_METADATA_VERSION,
                    spotify_tracks: Default::default(),
                }],
            },
            crate::store::FsPlaylistStore::new(directory.path()),
        ));
        let barrier = Arc::new(Barrier::new(3));
        let (done_tx, done_rx) = mpsc::channel();

        let export = {
            let library = Arc::clone(&library);
            let settings = Arc::clone(&settings);
            let playlists = Arc::clone(&playlists);
            let barrier = Arc::clone(&barrier);
            let done = done_tx.clone();
            std::thread::spawn(move || {
                barrier.wait();
                snapshot_export_aggregates(&library, &settings, &playlists).unwrap();
                done.send(()).unwrap();
            })
        };
        let projection = {
            let library = Arc::clone(&library);
            let playlists = Arc::clone(&playlists);
            let barrier = Arc::clone(&barrier);
            let done = done_tx;
            std::thread::spawn(move || {
                barrier.wait();
                let empty = crate::playlist_view::playlist_track_views(
                    &playlists.read_snapshot().unwrap(),
                    &library.browse_snapshot(None),
                    "playlist",
                    None,
                    |_| {},
                )
                .unwrap()
                .is_empty();
                done.send(()).unwrap();
                empty
            })
        };

        barrier.wait();
        for _ in 0..2 {
            done_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        export.join().unwrap();
        assert!(projection.join().unwrap());
    }

    #[test]
    fn every_backup_export_failure_preserves_the_previous_backup() {
        let library = Library::new();
        let settings = Settings::default();
        let playlists = playlists::PlaylistCache::default();

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("backup.json");
        std::fs::write(&path, b"previous valid backup").unwrap();
        assert!(
            write_export_with(Err("injected serialization failure".into()), |bytes| {
                atomic_write(&path, bytes, None)
            },)
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"previous valid backup");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);

        for stage in [
            FailureStage::Create,
            FailureStage::Write,
            FailureStage::Sync,
            FailureStage::Rename,
        ] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("backup.json");
            std::fs::write(&path, b"previous valid backup").unwrap();

            assert!(write_export_with(
                export_with_settings(&library, &settings, &playlists),
                |bytes| atomic_write_with_failure(&path, bytes, None, stage),
            )
            .is_err());
            assert_eq!(std::fs::read(&path).unwrap(), b"previous valid backup");
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        }
    }

    const CORE_ONLY_V1: &[u8] = br#"{
        "version": 1,
        "library": {"tracks": [], "album_ratings": [], "next_id": 0}
    }"#;

    const FULL_V1: &[u8] = br#"{
        "version": 1,
        "library": {"tracks": [], "album_ratings": [], "next_id": 0},
        "settings": {
            "theme": "dark",
            "zoom": 1.25,
            "zebra": false,
            "columnOrder": [],
            "hiddenColumns": []
        },
        "playlists": {"playlists": []}
    }"#;

    #[test]
    fn v1_core_only_and_full_backups_keep_their_meaning() {
        let (library, settings, playlists, mappings) =
            import_with_settings_and_mappings(CORE_ONLY_V1, true).unwrap();
        assert_eq!(library, Library::new());
        assert!(settings.is_none());
        assert!(playlists.is_none());
        assert!(mappings.is_none());

        let (library, settings, playlists, mappings) =
            import_with_settings_and_mappings(FULL_V1, true).unwrap();
        assert_eq!(library, Library::new());
        let settings = settings.unwrap();
        assert_eq!(settings.theme, Theme::Dark);
        assert_eq!(settings.zoom, 1.25);
        assert_eq!(playlists, Some(playlists::PlaylistCache::default()));
        assert!(mappings.is_none());

        let bytes = export_with_settings(
            &library,
            &Settings::default(),
            &playlists::PlaylistCache::default(),
        )
        .unwrap();
        assert_eq!(import_with_settings(&bytes, true).unwrap().0, library);
    }

    #[test]
    fn a_backup_of_another_version_is_told_from_a_damaged_one() {
        for (json, reason) in [
            (
                r#"{"version":999,"library":{"tracks":[],"album_ratings":[],"next_id":0}}"#,
                MessageCode::BackupUnsupported,
            ),
            (
                r#"{"version":999,"library":"elsewhere"}"#,
                MessageCode::BackupUnsupported,
            ),
            (
                r#"{"version":1,"library":"elsewhere"}"#,
                MessageCode::BackupInvalid,
            ),
            ("not a backup", MessageCode::BackupInvalid),
        ] {
            let refused = import_with_settings_and_mappings(json.as_bytes(), true);
            assert_eq!(refused.err().unwrap().reason, reason, "{json}");
        }
    }

    #[test]
    fn compressed_backups_open_and_cut_off_ones_are_refused() {
        let plain = vec![b'x'; 1024];
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&plain).unwrap();
        let compressed = encoder.finish().unwrap();

        assert_eq!(decode_backup(&compressed).unwrap(), plain);
        assert_eq!(decode_backup(&plain).unwrap(), plain);
        let cut_off = decode_backup(&compressed[..compressed.len() - 1]);
        assert_eq!(cut_off.unwrap_err().reason, MessageCode::BackupInvalid);
    }

    #[test]
    fn export_restore_round_trips_visual_settings_and_playlist_order() {
        let library = fixture::library();
        let playlists = playlists::PlaylistCache {
            playlists: ["second", "first"]
                .map(|id| playlists::CachedPlaylist {
                    id: id.into(),
                    name: id.into(),
                    snapshot_id: "snapshot".into(),
                    owned: true,
                    owner: None,
                    track_count: 0,
                    tracks: Default::default(),
                    shadow: None,
                    track_metadata_version: playlists::TRACK_METADATA_VERSION,
                    spotify_tracks: Default::default(),
                })
                .to_vec(),
        };
        let exported = Settings {
            frontend: "retune-desktop".into(),
            language: Some("de".into()),
            theme: Theme::Dark,
            zoom: 1.4,
            zebra: false,
            pl_collapsed: true,
            browser_visible: false,
            browser_panes: BrowserPanes {
                cat: false,
                art: true,
                alb: false,
            },
            column_order: [
                "name",
                "plays",
                "track",
                "rating",
                "artist",
                "album",
                "disc",
                "genre",
                "time",
                "kind",
                "bitrate",
                "lastPlayed",
                "added",
                "releaseDate",
            ]
            .map(String::from)
            .to_vec(),
            column_widths: BTreeMap::from([("name".into(), 260), ("artist".into(), 140)]),
            hidden_columns: vec![
                "genre".into(),
                "disc".into(),
                "kind".into(),
                "bitrate".into(),
                "added".into(),
                "releaseDate".into(),
            ],
            playlist_hidden_columns: BTreeMap::from([(
                "first".into(),
                vec!["plays".into(), "genre".into()],
            )]),
            playlist_column_orders: BTreeMap::from([(
                "first".into(),
                [
                    "genre",
                    "name",
                    "artist",
                    "album",
                    "time",
                    "rating",
                    "plays",
                    "disc",
                    "kind",
                    "bitrate",
                    "lastPlayed",
                    "added",
                    "releaseDate",
                    "track",
                ]
                .map(String::from)
                .to_vec(),
            )]),
            playlist_column_widths: BTreeMap::from([(
                "first".into(),
                BTreeMap::from([("name".into(), 220), ("genre".into(), 120)]),
            )]),
            sort_column: Some("plays".into()),
            sort_desc: true,
            ignore_leading_the: true,
            auto_add_spotify_library: false,
            auto_connect: false,
            spotify_client_id: "exported-machine".into(),
            spotify_sync_completed: true,
            last_full_sync: Some(42),
            next_spotify_sync: Some(86_442),
            playback_backend: PlaybackBackend::Local,
            repeat: RepeatMode::All,
            shuffle: true,
            volume: 40,
            streaming_bitrate: 160,
            normalize_volume: true,
            gapless: false,
            audio_cache_gb: 10,
            play_threshold_percent: 100,
            lastfm_scrobbling: true,
            lastfm_scrobbling_profile: Some(LastFmScrobblingProfile {
                username: "exported-user".into(),
                started_at: 1786804381,
            }),
        };
        let plain = export_with_settings(&library, &exported, &playlists).unwrap();
        // Gzip the export ourselves so import's GzDecoder path stays covered
        // (the import file filter still accepts .gz).
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &plain).unwrap();
        let bytes = encoder.finish().unwrap();
        let (restored_library, visual, restored_playlists) =
            import_with_settings(&bytes, true).unwrap();
        let mut restored = Settings {
            spotify_client_id: "local-machine".into(),
            auto_add_spotify_library: true,
            auto_connect: true,
            spotify_sync_completed: false,
            ..Settings::default()
        };
        visual.unwrap().apply_to(&mut restored).unwrap();

        assert_eq!(restored_library, library);
        assert_eq!(restored_playlists, Some(playlists));
        assert_eq!(restored.theme, Theme::Dark);
        assert!(restored.pl_collapsed);
        assert!(!restored.browser_visible);
        assert_eq!(restored.browser_panes, exported.browser_panes);
        assert_eq!(restored.column_order, exported.column_order);
        assert_eq!(restored.column_widths, exported.column_widths);
        assert_eq!(restored.hidden_columns, exported.hidden_columns);
        assert_eq!(
            restored.playlist_hidden_columns,
            exported.playlist_hidden_columns
        );
        assert_eq!(
            restored.playlist_column_orders,
            exported.playlist_column_orders
        );
        assert_eq!(
            restored.playlist_column_widths,
            exported.playlist_column_widths
        );
        assert_eq!(restored.sort_column.as_deref(), Some("plays"));
        assert!(restored.sort_desc);
        assert!(restored.shuffle);
        assert_eq!(restored.language, None, "belongs to who uses this machine");
        assert_eq!(restored.spotify_client_id, "local-machine");
        assert!(restored.auto_add_spotify_library);
        assert!(restored.auto_connect);
        assert!(!restored.spotify_sync_completed);
        assert_eq!(
            restored.lastfm_scrobbling_profile,
            exported.lastfm_scrobbling_profile
        );
    }

    #[test]
    fn visual_settings_apply_restored_browser_visibility() {
        let mut settings = Settings::default();
        let mut visual = ExportSettings::from_settings(&settings);
        visual.browser_panes = BrowserPanes {
            cat: true,
            art: false,
            alb: true,
        };

        visual.apply_to(&mut settings).unwrap();

        assert_eq!(
            settings.browser_panes,
            BrowserPanes {
                cat: true,
                art: false,
                alb: true,
            }
        );
    }

    #[test]
    fn backup_round_trip_exports_mappings_but_not_machine_sync_state() {
        let mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some("lastfm-user".into()),
            spotify_account_id: Some("spotify-user".into()),
            dormant: false,
            mappings: crate::lastfm::importer::LastFmMappings {
                track_mappings: BTreeMap::from([(
                    "artist\u{1f}album\u{1f}song".into(),
                    "spotify:track:song".into(),
                )]),
                ..crate::lastfm::importer::LastFmMappings::default()
            },
        };
        let bytes = export_with_settings_and_mappings(
            &fixture::library(),
            &Settings::default(),
            &playlists::PlaylistCache::default(),
            Some(&mappings),
        )
        .unwrap();
        let exported: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(exported.get("lastfmMappings").is_some());
        assert!(exported.get("lastfm-sync").is_none());
        assert!(exported.get("spotifyCatalog").is_none());

        let (_, _, _, restored) = import_with_settings_and_mappings(&bytes, true).unwrap();
        assert_eq!(restored, Some(mappings.clone()));
        let (_, _, _, merged) = import_with_settings_and_mappings(&bytes, false).unwrap();
        assert!(merged.is_none());
    }

    #[test]
    fn successful_runtime_restore_agrees_in_memory_and_on_disk_before_refresh() {
        use std::sync::atomic::AtomicUsize;

        let directory = tempfile::tempdir().unwrap();
        let state = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            importer::Service::new(directory.path()),
        );
        let before_generation = state.playlists.versioned_snapshot().unwrap().generation();
        let library_events = Arc::new(AtomicUsize::new(0));
        let playlist_events = Arc::new(AtomicUsize::new(0));
        let settings_events = Arc::new(AtomicUsize::new(0));

        let imported = fixture::library();
        let restored_settings = Settings {
            zebra: false,
            ..Settings::default()
        };
        let export_settings = ExportSettings::from_settings(&restored_settings);
        let restored_playlists = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "restored".into(),
                name: "Restored".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 1,
                tracks: vec!["spotify:track:restored".into()].into(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };
        let restored_mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some("listener".into()),
            ..PersistedLastFmMappings::default()
        };

        commit_restore(
            &state.library,
            &state.settings,
            &state.playlists,
            state.lastfm_import.as_ref(),
            state.restore_mutations.as_ref(),
            directory.path(),
            imported.clone(),
            Some(export_settings),
            Some(restored_playlists.clone()),
            Some(restored_mappings.clone()),
            |refresh| {
                assert_eq!(
                    state.playlists.versioned_snapshot().unwrap().generation() - before_generation,
                    1
                );
                // Cleanup must finish under the gates before a callback can begin another restore.
                assert!(!directory.path().join("restore-journal.json").exists());
                assert_eq!(library_events.load(Ordering::SeqCst), 0);
                assert_eq!(playlist_events.load(Ordering::SeqCst), 0);
                assert_eq!(settings_events.load(Ordering::SeqCst), 0);
                refresh_completed_restore_with(
                    refresh,
                    |_, _| {
                        settings_events.fetch_add(1, Ordering::SeqCst);
                        Err("settings refresh rejected".into())
                    },
                    || {
                        playlist_events.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                    || {
                        library_events.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    },
                );
            },
        )
        .unwrap();

        assert_eq!(*state.library.lock().unwrap(), imported);
        assert_eq!(state.settings.snapshot(), restored_settings);
        assert_eq!(state.playlists.snapshot().unwrap(), restored_playlists);
        let expected_mappings = normalize_restored_mappings(restored_mappings).unwrap();
        assert_eq!(
            crate::tasks::block_on(state.lastfm_import.export_mappings()),
            expected_mappings
        );
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(imported)
        );
        assert_eq!(
            FsSettingsStore::new(directory.path()).load().unwrap(),
            Some(restored_settings)
        );
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            restored_playlists
        );
        assert_eq!(
            crate::lastfm::storage::load_mappings_for_recovery(directory.path()).unwrap(),
            expected_mappings
        );
        assert_eq!(library_events.load(Ordering::SeqCst), 1);
        assert_eq!(playlist_events.load(Ordering::SeqCst), 1);
        assert_eq!(settings_events.load(Ordering::SeqCst), 1);
        assert!(!directory.path().join("restore-journal.json").exists());
    }

    #[test]
    fn runtime_restore_rolls_forward_after_transient_completion_failure() {
        let directory = tempfile::tempdir().unwrap();
        let service = importer::Service::new(directory.path());
        let state = Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            Arc::clone(&service),
        );
        let mut imported = Library::new();
        imported.add(NewTrack {
            uri: "file:///restored.mp3".into(),
            name: "Restored".into(),
            ..NewTrack::default()
        });
        let restored_settings = Settings {
            zebra: false,
            ..Settings::default()
        };
        let restored_playlists = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "restored".into(),
                name: "Restored".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 0,
                tracks: Default::default(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };
        let restored_mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some("listener".into()),
            ..PersistedLastFmMappings::default()
        };
        restore::RestoreStore::new(directory.path()).fail_next_complete();

        commit_restore(
            &state.library,
            &state.settings,
            &state.playlists,
            state.lastfm_import.as_ref(),
            state.restore_mutations.as_ref(),
            directory.path(),
            imported.clone(),
            Some(ExportSettings::from_settings(&restored_settings)),
            Some(restored_playlists.clone()),
            Some(restored_mappings.clone()),
            |_| {},
        )
        .unwrap();

        let expected_mappings = normalize_restored_mappings(restored_mappings).unwrap();
        assert_eq!(*state.library.lock().unwrap(), imported);
        assert_eq!(state.settings.snapshot(), restored_settings);
        assert_eq!(state.playlists.snapshot().unwrap(), restored_playlists);
        assert_eq!(
            crate::tasks::block_on(service.export_mappings()),
            expected_mappings
        );
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(imported)
        );
        assert_eq!(
            FsSettingsStore::new(directory.path()).load().unwrap(),
            Some(restored_settings)
        );
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            restored_playlists
        );
        assert_eq!(
            crate::lastfm::storage::load_mappings_for_recovery(directory.path()).unwrap(),
            expected_mappings
        );
        assert!(!directory.path().join("restore-journal.json").exists());

        state.library.mutate(|_| Ok(())).unwrap();
        crate::tasks::block_on(state.settings.mutate(
            |settings| {
                settings.zebra = !settings.zebra;
                Ok(())
            },
            |_, _| Ok(()),
        ))
        .unwrap();
        drop(crate::tasks::block_on(state.playlists.begin_mutation()).unwrap());
        let mut guard = crate::tasks::block_on(service.begin_mappings_restore()).unwrap();
        let mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..PersistedLastFmMappings::default()
        };
        crate::lastfm::storage::save_mappings_for_recovery(directory.path(), &mappings).unwrap();
        guard.install_recovered(mappings);
    }

    #[test]
    fn failed_runtime_recovery_latches_all_restore_owners_until_restart() {
        let directory = tempfile::tempdir().unwrap();
        let service = importer::Service::new(directory.path());
        let state = Arc::new(Services::for_test(
            directory.path(),
            Library::new(),
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            Arc::clone(&service),
        ));
        let mut imported = Library::new();
        imported.add(NewTrack {
            uri: "file:///restored.mp3".into(),
            ..NewTrack::default()
        });
        let baseline_playlists = playlists::PlaylistCache::default();
        FsPlaylistStore::new(directory.path())
            .save(&baseline_playlists)
            .unwrap();
        let restored_playlists = playlists::PlaylistCache {
            playlists: vec![playlists::CachedPlaylist {
                id: "restored".into(),
                name: "Restored".into(),
                snapshot_id: "snapshot".into(),
                owned: true,
                owner: None,
                track_count: 0,
                tracks: Default::default(),
                shadow: None,
                track_metadata_version: playlists::TRACK_METADATA_VERSION,
                spotify_tracks: Default::default(),
            }],
        };
        let baseline_mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            ..PersistedLastFmMappings::default()
        };
        crate::lastfm::storage::save_mappings_for_recovery(directory.path(), &baseline_mappings)
            .unwrap();
        let restored_mappings = PersistedLastFmMappings {
            version: LASTFM_MAPPINGS_VERSION,
            lastfm_username: Some("restored".into()),
            ..PersistedLastFmMappings::default()
        };
        let settings_path = directory.path().join("settings.json");
        fs::create_dir(&settings_path).unwrap();

        let mut third_library = imported.clone();
        third_library.add(NewTrack {
            uri: "file:///third.mp3".into(),
            ..NewTrack::default()
        });
        let third_settings = Settings {
            zebra: false,
            ..Settings::default()
        };
        let library_mutated = AtomicBool::new(false);
        let settings_mutated = AtomicBool::new(false);

        let error = commit_restore(
            &state.library,
            &state.settings,
            &state.playlists,
            state.lastfm_import.as_ref(),
            state.restore_mutations.as_ref(),
            directory.path(),
            imported.clone(),
            Some(ExportSettings::from_settings(&Settings::default())),
            Some(restored_playlists.clone()),
            Some(restored_mappings.clone()),
            |_| panic!("failed recovery must not refresh"),
        )
        .unwrap_err();
        // The first component reached disk, but the incomplete restore must
        // never be published to concurrent readers.
        assert_eq!(state.library.snapshot(), Library::new());
        assert!(error.message.contains("Restore failed"));
        assert!(error.message.contains("immediate recovery failed"));
        assert!(error.message.contains("Restart Retune"));

        assert!(state
            .library
            .mutate(|library| {
                library_mutated.store(true, Ordering::SeqCst);
                *library = third_library.clone();
                Ok(())
            })
            .is_err());
        assert!(crate::tasks::block_on(state.settings.mutate(
            |settings| {
                settings_mutated.store(true, Ordering::SeqCst);
                *settings = third_settings;
                Ok(())
            },
            |_, _| Ok(()),
        ))
        .is_err());
        assert!(crate::tasks::block_on(state.playlists.begin_mutation()).is_err());
        assert!(crate::tasks::block_on(service.begin_mappings_restore()).is_err());
        assert!(!library_mutated.load(Ordering::SeqCst));
        assert!(!settings_mutated.load(Ordering::SeqCst));
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(imported.clone())
        );
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            baseline_playlists
        );
        assert_eq!(
            crate::lastfm::storage::load_mappings_for_recovery(directory.path()).unwrap(),
            baseline_mappings
        );
        assert!(settings_path.is_dir());
        let journal: serde_json::Value = serde_json::from_slice(
            &fs::read(directory.path().join("restore-journal.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(journal["phase"], "applying");

        fs::remove_dir(&settings_path).unwrap();
        restore::RestoreStore::new(directory.path())
            .recover()
            .unwrap();
        assert!(!directory.path().join("restore-journal.json").exists());
        assert_eq!(
            FsPlaylistStore::new(directory.path()).load().unwrap(),
            restored_playlists
        );
        assert_eq!(
            crate::lastfm::storage::load_mappings_for_recovery(directory.path()).unwrap(),
            normalize_restored_mappings(restored_mappings).unwrap()
        );
        let restarted_service = importer::Service::new(directory.path());
        let restarted = Services::for_test(
            directory.path(),
            imported,
            SpotifyLibraryState::default(),
            connection::Service::new_for_test(directory.path(), true, false),
            restarted_service,
        );
        restarted
            .library
            .mutate(|library| {
                *library = third_library.clone();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            FsOverlayStore::new(directory.path()).load().unwrap(),
            Some(third_library)
        );
    }

    #[test]
    fn export_restore_rejects_invalid_lastfm_profile() {
        for profile in [
            LastFmScrobblingProfile {
                username: " ".into(),
                started_at: 1,
            },
            LastFmScrobblingProfile {
                username: "user".into(),
                started_at: 0,
            },
        ] {
            let mut settings = Settings::default();
            let mut export = ExportSettings::from_settings(&settings);
            export.lastfm_scrobbling_profile = Some(profile);
            assert!(export.apply_to(&mut settings).is_err());
        }

        let invalid = Settings {
            lastfm_scrobbling_profile: Some(LastFmScrobblingProfile {
                username: " ".into(),
                started_at: 1,
            }),
            ..Settings::default()
        };
        let bytes = export_with_settings(
            &fixture::library(),
            &invalid,
            &playlists::PlaylistCache { playlists: vec![] },
        )
        .unwrap();
        assert!(import_with_settings(&bytes, true).is_err());
    }

    #[test]
    fn visual_settings_apply_normalizes_legacy_columns() {
        let mut json =
            serde_json::to_value(ExportSettings::from_settings(&Settings::default())).unwrap();
        let object = json.as_object_mut().unwrap();
        object.insert(
            "columnOrder".into(),
            serde_json::json!(["track", "name", "time", "artist", "album", "genre", "rating"]),
        );
        object.insert("hiddenColumns".into(), serde_json::json!(["name", "genre"]));
        object.remove("playlistColumnOrders");
        object.remove("playlistColumnWidths");
        object.remove("sortColumn");
        object.remove("sortDesc");
        let visual: ExportSettings = serde_json::from_value(json).unwrap();
        let mut settings = Settings::default();

        visual.apply_to(&mut settings).unwrap();

        assert_eq!(
            settings.column_order,
            [
                "track",
                "name",
                "time",
                "artist",
                "album",
                "genre",
                "rating",
                "plays",
                "disc",
                "kind",
                "bitrate",
                "lastPlayed",
                "added",
                "releaseDate",
            ]
        );
        assert_eq!(
            settings.hidden_columns,
            [
                "genre",
                "disc",
                "kind",
                "bitrate",
                "lastPlayed",
                "added",
                "releaseDate"
            ]
        );
        assert_eq!(settings.sort_column, None);
        assert!(!settings.sort_desc);
        assert!(settings.playlist_column_orders.is_empty());
        assert!(settings.playlist_column_widths.is_empty());
    }

    #[test]
    fn merge_ignores_exported_visual_settings() {
        let library = fixture::library();
        let bytes = export_with_settings(
            &library,
            &Settings::default(),
            &playlists::PlaylistCache::default(),
        )
        .unwrap();
        let (merged, visual, playlists) = import_with_settings(&bytes, false).unwrap();
        assert_eq!(merged, library);
        assert_eq!(visual, None);
        assert_eq!(playlists, None);
    }
}
