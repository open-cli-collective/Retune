use std::path::{Path, PathBuf};

use retune_core::model::Library;
use serde::{Deserialize, Serialize};

use crate::{
    durable_file::{atomic_write, durable_remove},
    store::{
        FsOverlayStore, FsSettingsStore, FsSpotifyLibraryStore, OverlayStore, Settings,
        SpotifyLibraryState,
    },
};

const VERSION: u8 = 1;
const FILE: &str = "spotify-sync-journal.json";

pub use crate::transaction::Change;
use crate::transaction::{self, JournalStore, Phase};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    version: u8,
    phase: Phase,
    pub membership: Change<SpotifyLibraryState>,
    pub library: Change<Library>,
    pub settings: Change<Settings>,
}

impl Journal {
    pub fn applying(
        membership: Change<SpotifyLibraryState>,
        library: Change<Library>,
        settings: Change<Settings>,
    ) -> Self {
        Self {
            version: VERSION,
            phase: Phase::Applying,
            membership,
            library,
            settings,
        }
    }
}

pub struct Store {
    membership: FsSpotifyLibraryStore,
    app_data_dir: PathBuf,
    path: PathBuf,
    #[cfg(any(test, feature = "test-support"))]
    fail_after: Option<usize>,
    #[cfg(any(test, feature = "test-support"))]
    pause_before: Option<(usize, std::sync::Arc<crate::store::SaveHook>)>,
}

impl Store {
    pub fn new(app_data_dir: &Path) -> Self {
        Self {
            membership: FsSpotifyLibraryStore::new(app_data_dir),
            app_data_dir: app_data_dir.to_owned(),
            path: app_data_dir.join(FILE),
            #[cfg(any(test, feature = "test-support"))]
            fail_after: None,
            #[cfg(any(test, feature = "test-support"))]
            pause_before: None,
        }
    }

    #[cfg(test)]
    fn failing_after(app_data_dir: &Path, writes: usize) -> Self {
        let mut store = Self::new(app_data_dir);
        store.fail_after = Some(writes);
        store
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn pausing_before(
        app_data_dir: &Path,
        writes: usize,
        hook: std::sync::Arc<crate::store::SaveHook>,
    ) -> Self {
        let mut store = Self::new(app_data_dir);
        store.pause_before = Some((writes, hook));
        store
    }

    pub fn with_membership(mut self, store: FsSpotifyLibraryStore) -> Self {
        self.membership = store;
        self
    }

    pub fn commit(
        &self,
        journal: Journal,
        policy: &crate::restore_latch::RestoreMutationState,
    ) -> Result<Journal, String> {
        transaction::commit(self, policy, journal, |record| self.roll_forward(record))
    }

    pub fn recover(&self) -> Result<(), String> {
        transaction::recover(self)
    }

    fn roll_forward(&self, journal: &Journal) -> Result<(), String> {
        self.write_component(0, || {
            self.membership
                .save(&journal.membership.after)
                .map_err(|e| e.to_string())
        })?;
        self.write_component(1, || {
            FsOverlayStore::new(&self.app_data_dir)
                .save(&journal.library.after)
                .map_err(|e| e.to_string())
        })?;
        self.write_component(2, || {
            FsSettingsStore::new(&self.app_data_dir)
                .save(&journal.settings.after)
                .map_err(|e| e.to_string())
        })?;
        Ok(())
    }

    fn write_component(
        &self,
        _index: usize,
        write: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(any(test, feature = "test-support"))]
        if self.fail_after == Some(_index) {
            return Err(format!("injected failure before component {_index}"));
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some((pause_index, hook)) = &self.pause_before {
            if *pause_index == _index {
                hook.pause().map_err(|error| error.to_string())?;
            }
        }
        write()
    }
}

impl JournalStore for Store {
    type Record = Journal;
    type Error = String;
    const NAME: &'static str = "Spotify sync";
    fn phase(record: &mut Journal) -> &mut Phase {
        &mut record.phase
    }
    fn conflict() -> String {
        "Spotify sync journal conflicts with the intended transaction.".into()
    }
    fn replay(&self, journal: &Journal) -> Result<(), String> {
        self.membership
            .save(&journal.membership.after)
            .map_err(|e| e.to_string())?;
        FsOverlayStore::new(&self.app_data_dir)
            .save(&journal.library.after)
            .map_err(|e| e.to_string())?;
        FsSettingsStore::new(&self.app_data_dir)
            .save(&journal.settings.after)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn validate(&self, journal: &Journal) -> Result<(), String> {
        let membership = self.membership.load().map_err(|e| e.to_string())?;
        require_known(&membership, &journal.membership, "Spotify membership")?;
        let library = FsOverlayStore::new(&self.app_data_dir)
            .load()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Spotify sync journal conflicts with missing library".to_string())?;
        require_known(&library, &journal.library, "library")?;
        let settings = FsSettingsStore::new(&self.app_data_dir)
            .load()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        require_known(&settings, &journal.settings, "settings")
    }

    fn save(&self, journal: &Journal) -> Result<(), String> {
        let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
        atomic_write(&self.path, &bytes, Some(0o600)).map_err(|e| e.to_string())
    }

    fn load(&self) -> Result<Option<Journal>, String> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("Could not read Spotify sync journal: {error}")),
        };
        let journal: Journal = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Spotify sync journal is unreadable: {e}"))?;
        if journal.version != VERSION {
            return Err(format!(
                "Unsupported Spotify sync journal version {}",
                journal.version
            ));
        }
        Ok(Some(journal))
    }

    fn cleanup(&self) -> Result<(), String> {
        durable_remove(&self.path).map_err(|error| error.to_string())
    }
}

fn require_known<T: PartialEq>(current: &T, change: &Change<T>, name: &str) -> Result<(), String> {
    if change.contains(current) {
        Ok(())
    } else {
        Err(format!(
            "Spotify sync journal conflicts with current {name}; no recovery writes were made."
        ))
    }
}

/// The library, membership and settings files one Spotify sync replaces.
#[derive(Clone)]
pub struct SyncFiles {
    membership: crate::store::FsSpotifyLibraryStore,
    dir: PathBuf,
    #[cfg(any(test, feature = "test-support"))]
    pub hook: Option<(usize, std::sync::Arc<crate::store::SaveHook>)>,
}

impl SyncFiles {
    pub fn new(dir: &Path, membership: crate::store::FsSpotifyLibraryStore) -> Self {
        Self {
            membership,
            dir: dir.to_owned(),
            #[cfg(any(test, feature = "test-support"))]
            hook: None,
        }
    }
}

impl crate::spotify_sync::SyncStore<crate::restore_latch::RestoreMutationState> for SyncFiles {
    fn files_present(&self) -> bool {
        crate::store::FsOverlayStore::new(&self.dir)
            .exists()
            .unwrap_or(false)
            && self.membership.exists().unwrap_or(false)
    }
    fn commit(
        self,
        changes: crate::spotify_sync::Changes,
        policy: &crate::restore_latch::RestoreMutationState,
    ) -> Result<(SpotifyLibraryState, Library, Settings), String> {
        #[cfg(any(test, feature = "test-support"))]
        let store = if let Some((boundary, hook)) = self.hook {
            Store::pausing_before(&self.dir, boundary, hook)
        } else {
            Store::new(&self.dir)
        };
        #[cfg(not(any(test, feature = "test-support")))]
        let store = Store::new(&self.dir);
        store
            .with_membership(self.membership)
            .commit(
                Journal::applying(changes.membership, changes.library, changes.settings),
                policy,
            )
            .map(|c| (c.membership.after, c.library.after, c.settings.after))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "release-mode disk benchmark"]
    fn audit_journal() {
        let dir = tempdir().unwrap();
        let mut before = Library::new();
        before.add_all((0..10_000).map(|i| NewTrack {
            uri: format!("spotify:track:{i:022}"),
            name: format!("Song {i}"),
            ..NewTrack::default()
        }));
        let mut after = before.clone();
        after.add(NewTrack {
            uri: "spotify:track:extra".into(),
            ..NewTrack::default()
        });
        let library = Change { before, after };
        let mut journal = fixture();
        journal.library = library;
        journal.membership.after.saved_tracks = (0..10_000)
            .map(|i| (format!("spotify:track:{i:022}"), Some(i)))
            .collect();
        let store = Store::new(dir.path());
        let mut times = Vec::new();
        for _ in 0..9 {
            seed(dir.path(), &journal);
            store.save(&journal).unwrap();
            let start = std::time::Instant::now();
            assert!(transaction::recover_exact(&store, &journal, false).unwrap());
            times.push(start.elapsed());
            assert!(!store.path.exists());
        }
        times.sort();
        eprintln!(
            "{} bytes, median {:?}, samples {:?}",
            serde_json::to_vec(&journal).unwrap().len(),
            times[4],
            times
        );
    }

    use super::*;
    use retune_core::model::NewTrack;
    use tempfile::tempdir;

    fn fixture() -> Journal {
        let membership_before = SpotifyLibraryState::default();
        let membership_after = SpotifyLibraryState {
            account_id: "account".into(),
            complete: true,
            ..SpotifyLibraryState::default()
        };
        let library_before = Library::new();
        let mut library_after = Library::new();
        library_after.add(NewTrack {
            uri: "spotify:track:new".into(),
            ..NewTrack::default()
        });
        let settings_before = Settings::default();
        let mut settings_after = settings_before.clone();
        settings_after.spotify_sync_completed = true;
        Journal::applying(
            Change {
                before: membership_before,
                after: membership_after,
            },
            Change {
                before: library_before,
                after: library_after,
            },
            Change {
                before: settings_before,
                after: settings_after,
            },
        )
    }

    fn seed(dir: &Path, journal: &Journal) {
        FsSpotifyLibraryStore::new(dir)
            .save(&journal.membership.before)
            .unwrap();
        FsOverlayStore::new(dir)
            .save(&journal.library.before)
            .unwrap();
        FsSettingsStore::new(dir)
            .save(&journal.settings.before)
            .unwrap();
    }

    fn assert_after(dir: &Path, journal: &Journal) {
        assert_eq!(
            FsSpotifyLibraryStore::new(dir).load().unwrap(),
            journal.membership.after
        );
        assert_eq!(
            FsOverlayStore::new(dir).load().unwrap(),
            Some(journal.library.after.clone())
        );
        assert_eq!(
            FsSettingsStore::new(dir).load().unwrap(),
            Some(journal.settings.after.clone())
        );
    }

    #[test]
    fn first_edit_after_sync_or_recovery_appends_to_the_new_generation() {
        for fail in [false, true] {
            let dir = tempdir().unwrap();
            let journal = fixture();
            seed(dir.path(), &journal);
            let adapter = FsSpotifyLibraryStore::new(dir.path());
            let store = if fail {
                Store::failing_after(dir.path(), 1)
            } else {
                Store::new(dir.path())
            };
            store
                .with_membership(adapter.clone())
                .commit(journal.clone(), &Default::default())
                .unwrap();
            let path = dir.path().join("spotify-library.json");
            let checkpoint = std::fs::read(&path).unwrap();
            let edit = crate::spotify_sync::MembershipEdit::SaveTracks {
                uris: vec!["new".into()],
                added_at: 1,
            };
            adapter
                .persist_edit(&journal.membership.after, &edit)
                .unwrap();
            assert!(std::fs::read(&path).unwrap().starts_with(&checkpoint));
            assert_eq!(
                adapter.load().unwrap(),
                edit.candidate(&journal.membership.after)
            );
        }
    }

    #[test]
    fn failure_at_each_component_boundary_rolls_forward() {
        for boundary in 0..=2 {
            let dir = tempdir().unwrap();
            let journal = fixture();
            seed(dir.path(), &journal);
            Store::failing_after(dir.path(), boundary)
                .commit(journal.clone(), &Default::default())
                .unwrap();
            assert_after(dir.path(), &journal);
            assert!(!dir.path().join(FILE).exists());
        }
    }

    #[test]
    fn startup_recovery_rolls_every_mixed_boundary_forward() {
        for durable in 0..8 {
            let dir = tempdir().unwrap();
            let journal = fixture();
            seed(dir.path(), &journal);
            let store = Store::new(dir.path());
            store.save(&journal).unwrap();
            if durable & 1 != 0 {
                FsSpotifyLibraryStore::new(dir.path())
                    .save(&journal.membership.after)
                    .unwrap();
            }
            if durable & 2 != 0 {
                FsOverlayStore::new(dir.path())
                    .save(&journal.library.after)
                    .unwrap();
            }
            if durable & 4 != 0 {
                FsSettingsStore::new(dir.path())
                    .save(&journal.settings.after)
                    .unwrap();
            }
            store.recover().unwrap();
            assert_after(dir.path(), &journal);
        }
    }

    #[test]
    fn complete_reflush_failure_keeps_recovery_required_until_retry() {
        let dir = tempdir().unwrap();
        let journal = fixture();
        let store = Store::new(dir.path());
        store.save(&journal).unwrap();
        store.roll_forward(&journal).unwrap();
        let mut complete = journal.clone();
        complete.phase = Phase::Complete;
        store.save(&complete).unwrap();

        crate::durable_file::fail_next_atomic_write(
            &dir.path().join(FILE),
            crate::durable_file::FailureStage::ParentSync,
        );
        assert!(store.recover().is_err());
        assert_eq!(store.load().unwrap(), Some(complete));

        store.recover().unwrap();
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn missing_or_replaced_journal_after_begin_blocks_further_writes() {
        for replacement in [None, Some(Phase::Applying), Some(Phase::Complete)] {
            let dir = tempdir().unwrap();
            let store = Store::new(dir.path());
            let policy = crate::restore_latch::RestoreMutationState::default();
            let journal = fixture();
            seed(dir.path(), &journal);
            let other = replacement.map(|phase| {
                let mut other = fixture();
                other.phase = phase;
                other.membership.after.account_id = "other".into();
                other
            });
            let result = transaction::commit(&store, &policy, journal, |_| {
                match &other {
                    Some(record) => store.save(record)?,
                    None => store.cleanup()?,
                }
                Err("component failure".into())
            });
            assert!(result.is_err());
            assert!(policy.ensure_allowed().is_err());
            assert_eq!(store.load().unwrap(), other);
            assert_eq!(
                FsSpotifyLibraryStore::new(dir.path()).load().unwrap(),
                SpotifyLibraryState::default()
            );
        }
    }

    #[test]
    fn failed_begin_does_not_accept_unrelated_complete_journal() {
        let dir = tempdir().unwrap();
        let expected = fixture();
        let mut unrelated = fixture();
        unrelated.membership.after.account_id = "other-account".into();
        unrelated.phase = Phase::Complete;
        let store = Store::new(dir.path());
        store.save(&unrelated).unwrap();

        crate::durable_file::fail_next_atomic_write(
            &dir.path().join(FILE),
            crate::durable_file::FailureStage::Rename,
        );
        let policy = crate::restore_latch::RestoreMutationState::default();
        let error = store.commit(expected, &policy).unwrap_err();
        policy.ensure_allowed().unwrap();
        assert!(error.contains("injected atomic-write failure"));
        assert_eq!(store.load().unwrap(), Some(unrelated));
    }
}
