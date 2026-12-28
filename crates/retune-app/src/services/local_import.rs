//! Adding local audio files and folders.
use super::{AppEvent, Services};
use crate::{
    local_files::{self, ImportSummary, PreparedImport},
    message::{MessageCode, UserMessage},
    store::LibraryState,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

impl Services {
    /// Adds files and everything inside folders. One import runs at a time.
    /// Problems with single files are in the summary, not an error.
    pub async fn import_local_files(
        self: &Arc<Self>,
        paths: Vec<PathBuf>,
    ) -> Result<ImportSummary, UserMessage> {
        let Some(claim) = LocalImportClaim::acquire(Arc::clone(&self.local_import_active)) else {
            let error = UserMessage::from(MessageCode::ImportRunning);
            self.notify_error(error.clone());
            return Err(error);
        };
        let _ = self.emit(AppEvent::LocalImportStarted);
        let services = Arc::clone(self);
        crate::tasks::spawn_blocking(move || {
            let _claim = claim;
            services.run_local_import(&paths).inspect_err(|error| {
                services.notify_error(error.clone());
                let _ = services.emit(AppEvent::LocalImportFailed);
            })
        })
        .await
        .map_err(|error| error.to_string())?
    }

    fn run_local_import(&self, paths: &[PathBuf]) -> Result<ImportSummary, UserMessage> {
        let summary =
            prepare_and_commit_import(&self.library, || local_files::prepare_paths(paths))?;
        for failure in &summary.failed {
            log::warn!(
                "local import failed for {}: {}",
                failure.path,
                failure.reason
            );
        }
        self.emit(AppEvent::LibraryChanged)?;
        if let Some(error) = format_import_failures(&summary) {
            self.emit(AppEvent::OperationError(error))?;
        }
        self.emit(AppEvent::LocalImportComplete(summary.clone()))?;
        Ok(summary)
    }
}

fn prepare_and_commit_import(
    library: &LibraryState,
    prepare: impl FnOnce() -> PreparedImport,
) -> Result<ImportSummary, UserMessage> {
    let prepared = prepare();
    library.mutate(move |library| Ok(local_files::commit_prepared(library, prepared)))
}

struct LocalImportClaim(Arc<AtomicBool>);

impl LocalImportClaim {
    fn acquire(active: Arc<AtomicBool>) -> Option<Self> {
        active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            // Built only on success, because dropping a claim releases it.
            .then(|| Self(active))
    }
}

impl Drop for LocalImportClaim {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn format_import_failures(summary: &ImportSummary) -> Option<UserMessage> {
    if summary.failure_count == 0 {
        return None;
    }
    let mut lines = summary
        .failed
        .iter()
        .take(5)
        .map(|failure| format!("{} — {}", failure.path, failure.reason))
        .collect::<Vec<_>>();
    if summary.failure_count > lines.len() {
        lines.push(format!("+ {} more", summary.failure_count - lines.len()));
    }
    let paths = summary.failed.iter().take(5);
    let code = MessageCode::FilesNotImported {
        count: summary.failure_count,
        paths: paths.map(|failure| failure.path.clone()).collect(),
    };
    Some(code.saying(format!(
        "Some files could not be imported:\n{}",
        lines.join("\n")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FsOverlayStore;
    use retune_core::model::{Library, NewTrack};
    use std::{sync::mpsc, time::Duration};

    fn metadata_track(uri: &str, cat: &str, art: &str, alb: &str) -> NewTrack {
        NewTrack {
            uri: uri.into(),
            cat: cat.into(),
            art: art.into(),
            alb: alb.into(),
            name: uri.into(),
            duration: Duration::from_secs(1),
            ..NewTrack::default()
        }
    }

    #[test]
    fn local_import_claim_is_single_flight_and_releases_on_drop() {
        let active = Arc::new(AtomicBool::new(false));
        let claim = LocalImportClaim::acquire(Arc::clone(&active)).unwrap();
        for _ in 0..2 {
            assert!(LocalImportClaim::acquire(Arc::clone(&active)).is_none());
        }
        drop(claim);
        assert!(LocalImportClaim::acquire(active).is_some());
    }

    #[test]
    fn slow_import_preparation_does_not_block_reads_or_lose_a_concurrent_write() {
        let directory = tempfile::tempdir().unwrap();
        let state = Arc::new(LibraryState::new(
            Library::new(),
            FsOverlayStore::new(directory.path()),
        ));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_state = Arc::clone(&state);
        let worker = std::thread::spawn(move || {
            prepare_and_commit_import(&worker_state, || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                local_files::prepare_paths(Vec::<PathBuf>::new())
            })
            .unwrap()
        });
        started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

        assert_eq!(state.lock().unwrap().tracks().len(), 0);
        state
            .mutate(|library| {
                library.add(metadata_track(
                    "spotify:track:concurrent",
                    "Rock",
                    "Artist",
                    "Album",
                ));
                Ok(())
            })
            .unwrap();
        release_tx.send(()).unwrap();
        assert_eq!(worker.join().unwrap().added.len(), 0);
        assert_eq!(state.lock().unwrap().tracks().len(), 1);
    }

    #[test]
    fn import_failure_message_is_bounded() {
        let failures = (1..=7)
            .map(|index| local_files::FailedImport {
                path: format!("file-{index}"),
                reason: "bad".into(),
            })
            .collect::<Vec<_>>();

        let summary = local_files::ImportSummary {
            failure_count: failures.len(),
            failed: failures,
            ..local_files::ImportSummary::default()
        };
        let message = format_import_failures(&summary).unwrap().message;
        assert!(message.contains("file-1 — bad"));
        assert!(message.contains("file-5 — bad"));
        assert!(!message.contains("file-6 — bad"));
        assert!(message.ends_with("+ 2 more"));
        assert_eq!(
            format_import_failures(&local_files::ImportSummary::default()),
            None
        );
    }
}
