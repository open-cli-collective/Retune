//! Spotify saves waiting for a limit to end. They live outside the sync
//! state, so neither a new one nor an unrelated sync checkpoint rewrites the
//! rest. Each line is one record. An unterminated last line was never
//! acknowledged and is dropped on load.
use super::*;
use crate::{lastfm::review::model::ApplyPlan, persistence::WritePolicy};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::sync::Mutex;

const VERSION: u8 = 1;
const NAME: &str = "the waiting Spotify saves";
/// Sent saves leave two dead records each. Rewrite once those outnumber the
/// waiting ones by this many, so the cost stays spread over the sends.
const COMPACT_AFTER: usize = 64;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Record<S> {
    Version(u8),
    Add { id: u64, save: S },
    Sent { id: u64 },
}

fn write_record(out: &mut impl Write, record: &Record<&ApplyPlan>) -> io::Result<()> {
    serde_json::to_writer(&mut *out, record)?;
    out.write_all(b"\n")
}

/// The saves in sending order and the file that holds them.
pub struct DeferredQueue {
    path: PathBuf,
    saves: VecDeque<(u64, Arc<ApplyPlan>)>,
    next_id: u64,
    /// Add and sent records on disk. Zero means there is no file.
    records: usize,
}

impl DeferredQueue {
    /// Load the journal and take over saves an older version left in the sync
    /// state. The caller clears those only after this returns.
    pub(in crate::lastfm::storage) fn load(
        app_data_dir: &Path,
        legacy: &[ApplyPlan],
        problems: &mut Vec<String>,
    ) -> Result<Self, String> {
        let mut queue = Self {
            path: app_data_dir.join("lastfm-deferred-saves.jsonl"),
            saves: VecDeque::new(),
            next_id: 0,
            records: 0,
        };
        let mut rewrite = false;
        match fs::read(&queue.path) {
            Ok(bytes) => {
                // The last replacement may be visible before it is durable.
                sync_parent(&queue.path)
                    .map_err(|error| format!("Could not read {NAME}: {error}"))?;
                rewrite = queue.replay(&bytes, problems)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("Could not read {NAME}: {error}")),
        }
        // Only saves from an interrupted takeover can be here already. Comparing
        // the older saves with each other is quadratic in a long backlog.
        let taken_over = queue.saves.len();
        for save in legacy {
            let mut before = queue.saves.iter().take(taken_over);
            if !before.any(|(_, waiting)| **waiting == *save) {
                queue.push(Arc::new(save.clone()));
                rewrite = true;
            }
        }
        if rewrite {
            queue.replace_file(None)?;
        }
        Ok(queue)
    }

    /// Returns whether the file needs a rewrite before the next append.
    fn replay(&mut self, bytes: &[u8], problems: &mut Vec<String>) -> Result<bool, String> {
        let mut lines = bytes.split_inclusive(|byte| *byte == b'\n');
        let version = lines
            .next()
            .map(serde_json::from_slice::<Record<ApplyPlan>>);
        if !matches!(version, Some(Ok(Record::Version(VERSION)))) {
            problems.push(set_aside(&self.path, NAME, "its version is not supported")?);
            return Ok(false);
        }
        let mut lost = repair::Lost::default();
        let mut torn = false;
        for (index, line) in lines.enumerate() {
            if !line.ends_with(b"\n") {
                torn = true;
                break;
            }
            self.records += 1;
            match serde_json::from_slice::<Record<ApplyPlan>>(line) {
                Ok(Record::Add { id, save }) => {
                    self.next_id = self.next_id.max(id.saturating_add(1));
                    self.saves.push_back((id, Arc::new(save)));
                }
                // Sends go in order, so the entry is almost always at the front.
                Ok(Record::Sent { id }) => {
                    if let Some(index) = self.position(id) {
                        self.saves.remove(index);
                    }
                }
                Ok(Record::Version(_)) => {}
                Err(reason) => {
                    lost.note("waiting Spotify saves", &format!("#{}", index + 1), reason)
                }
            }
        }
        let damaged = repaired(&self.path, NAME, &lost)?;
        let rewrite = torn || damaged.is_some();
        problems.extend(damaged);
        Ok(rewrite)
    }

    fn position(&self, id: u64) -> Option<usize> {
        self.saves.iter().position(|(saved, _)| *saved == id)
    }

    fn contains(&self, save: &ApplyPlan) -> bool {
        self.saves.iter().any(|(_, waiting)| **waiting == *save)
    }

    fn push(&mut self, save: Arc<ApplyPlan>) {
        self.saves.push_back((self.next_id, save));
        self.next_id += 1;
    }

    /// Replace the file with the waiting saves, leaving out `sent`.
    fn replace_file(&mut self, sent: Option<u64>) -> Result<(), String> {
        let waiting = || self.saves.iter().filter(|(id, _)| Some(*id) != sent);
        let records = waiting().count();
        if records == 0 {
            crate::durable_file::durable_remove(&self.path)
        } else {
            crate::durable_file::atomic_write_stream(&self.path, Some(0o600), |file| {
                let mut out = BufWriter::new(file);
                write_record(&mut out, &Record::Version(VERSION))?;
                for (id, save) in waiting() {
                    write_record(&mut out, &Record::Add { id: *id, save })?;
                }
                out.flush()
            })
        }
        .map_err(|error| format!("Could not save {NAME}: {error}"))?;
        self.records = records;
        Ok(())
    }

    fn append(&mut self, record: &Record<&ApplyPlan>) -> Result<(), String> {
        let write = || {
            let mut line = Vec::new();
            write_record(&mut line, record)?;
            let mut file = fs::OpenOptions::new().append(true).open(&self.path)?;
            #[cfg(any(test, feature = "test-support"))]
            crate::durable_file::check_append_failure(
                &self.path,
                crate::durable_file::FailureStage::Write,
            )?;
            file.write_all(&line)?;
            #[cfg(any(test, feature = "test-support"))]
            crate::durable_file::check_append_failure(
                &self.path,
                crate::durable_file::FailureStage::Sync,
            )?;
            file.sync_all()
        };
        write().map_err(|error: io::Error| format!("Could not save {NAME}: {error}"))?;
        self.records += 1;
        Ok(())
    }

    fn add(&mut self, save: ApplyPlan) -> Result<(), String> {
        // A crash before the job's next checkpoint postpones it again.
        if self.contains(&save) {
            return Ok(());
        }
        let save = Arc::new(save);
        if self.records == 0 {
            self.push(save);
            return self.replace_file(None).inspect_err(|_| {
                self.saves.pop_back();
            });
        }
        self.append(&Record::Add {
            id: self.next_id,
            save: &save,
        })?;
        self.push(save);
        Ok(())
    }

    fn remove(&mut self, id: u64) -> Result<(), String> {
        let Some(index) = self.position(id) else {
            return Ok(());
        };
        let left = self.saves.len() - 1;
        if left == 0 || self.records >= 2 * left + COMPACT_AFTER {
            self.replace_file(Some(id))?;
        } else {
            self.append(&Record::Sent { id })?;
        }
        self.saves.remove(index);
        Ok(())
    }

    fn rename_account(&mut self, from: &str, to: &str) -> Result<(), String> {
        let mut renamed = false;
        let before = self.saves.clone();
        for (_, save) in &mut self.saves {
            if save.spotify_account_id == from {
                Arc::make_mut(save).spotify_account_id = to.to_owned();
                renamed = true;
            }
        }
        if renamed {
            self.replace_file(None)
                .inspect_err(|_| self.saves = before)?;
        }
        Ok(())
    }
}

/// Owns the waiting saves of one data directory. A change is durable before
/// it is visible, and finishes even if its caller is cancelled.
pub struct DeferredSaves<P> {
    queue: Arc<Mutex<Option<DeferredQueue>>>,
    waiting: Arc<AtomicUsize>,
    policy: Arc<P>,
}

impl<P: WritePolicy> DeferredSaves<P> {
    /// Holds nothing and refuses changes until a loaded queue is installed.
    pub fn new(policy: Arc<P>) -> Self {
        Self {
            queue: Arc::default(),
            waiting: Arc::default(),
            policy,
        }
    }

    pub async fn install(&self, queue: DeferredQueue) {
        self.publish(&mut *self.queue.lock().await, queue);
    }

    /// For hosts that load before anything else can hold the queue.
    #[cfg(any(test, feature = "test-support"))]
    pub fn try_install(&self, queue: DeferredQueue) -> Result<(), tokio::sync::TryLockError> {
        self.publish(&mut *self.queue.try_lock()?, queue);
        Ok(())
    }

    fn publish(&self, slot: &mut Option<DeferredQueue>, queue: DeferredQueue) {
        self.waiting.store(queue.saves.len(), Ordering::Release);
        *slot = Some(queue);
    }

    /// Never waits for a write in progress.
    pub fn waiting(&self) -> usize {
        self.waiting.load(Ordering::Acquire)
    }

    pub async fn next(&self, account: &str) -> Option<(u64, Arc<ApplyPlan>)> {
        let queue = self.queue.lock().await;
        let saves = &queue.as_ref()?.saves;
        saves
            .iter()
            .find(|(_, save)| save.spotify_account_id == account)
            .cloned()
    }

    pub async fn add(&self, save: ApplyPlan) -> Result<(), String> {
        self.change(|queue| queue.add(save)).await
    }

    pub async fn remove(&self, id: u64) -> Result<(), String> {
        self.change(move |queue| queue.remove(id)).await
    }

    /// Let the others go first. After a restart it simply gets another try.
    pub async fn move_last(&self, id: u64) {
        if let Some(queue) = self.queue.lock().await.as_mut() {
            if let Some(index) = queue.position(id) {
                let save = queue.saves.remove(index).expect("found above");
                queue.saves.push_back(save);
            }
        }
    }

    pub async fn rename_account(&self, from: &str, to: &str) -> Result<(), String> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.change(move |queue| queue.rename_account(&from, &to))
            .await
    }

    async fn change(
        &self,
        change: impl FnOnce(&mut DeferredQueue) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        let mut slot = self.queue.clone().lock_owned().await;
        self.policy.ensure_allowed()?;
        let waiting = self.waiting.clone();
        let policy = self.policy.clone();
        let saved = tokio::task::spawn_blocking(move || {
            let Some(queue) = slot.as_mut() else {
                return Err("Retune is still loading Last.fm import state.".to_string());
            };
            // The file may hold a change that memory does not. Only a restart
            // can tell, so stop writing until then. The queue is still locked
            // here, so nobody who waits for it can write first, and this
            // happens even if the caller is gone.
            change(queue).inspect_err(|_| policy.mark_recovery_required())?;
            waiting.store(queue.saves.len(), Ordering::Release);
            Ok(())
        })
        .await;
        saved.unwrap_or_else(|error| {
            self.policy.mark_recovery_required();
            Err(format!("Saving {NAME} stopped: {error}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::durable_file::{fail_next_atomic_write, FailureStage};

    fn save(batch_id: u32) -> ApplyPlan {
        ApplyPlan {
            session_id: "session".into(),
            lastfm_username: "user".into(),
            spotify_account_id: "account".into(),
            batch_id,
            artist: "Artist".into(),
            album: "Album".into(),
            batch_source_ids: vec![],
            committed_ids: vec!["source".into()],
            archive_batch: false,
            archive_remainder: false,
            options: Default::default(),
            membership: crate::lastfm::review::model::ApplyMembership::None,
            updates: vec![],
            metadata_uris: vec![],
            mappings: vec![],
        }
    }

    fn open(dir: &Path) -> DeferredQueue {
        let mut problems = vec![];
        let queue = DeferredQueue::load(dir, &[], &mut problems).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        queue
    }

    fn batches(queue: &DeferredQueue) -> Vec<u32> {
        queue.saves.iter().map(|(_, save)| save.batch_id).collect()
    }

    #[test]
    fn a_torn_record_keeps_every_acknowledged_change_and_accepts_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = open(dir.path());
        queue.add(save(1)).unwrap();
        queue.add(save(2)).unwrap();
        let path = queue.path.clone();
        for (change, before) in [(true, vec![1, 2]), (false, vec![1, 2, 3])] {
            let start = fs::read(&path).unwrap().len();
            if change {
                queue.add(save(3)).unwrap();
            } else {
                queue.remove(0).unwrap();
            }
            let bytes = fs::read(&path).unwrap();
            for end in [start, start + 1, (start + bytes.len()) / 2, bytes.len() - 1] {
                fs::write(&path, &bytes[..end]).unwrap();
                let mut torn = open(dir.path());
                assert_eq!(batches(&torn), before);
                torn.add(save(9)).unwrap();
                assert_eq!(
                    batches(&open(dir.path())),
                    [before.clone(), vec![9]].concat()
                );
            }
            fs::write(&path, &bytes).unwrap();
            assert_eq!(batches(&open(dir.path())), batches(&queue));
        }
        assert_eq!(batches(&queue), [2, 3]);
    }

    #[test]
    fn an_unreadable_record_is_reported_and_the_rest_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = open(dir.path());
        for id in 1..=3 {
            queue.add(save(id)).unwrap();
        }
        let text = fs::read_to_string(&queue.path).unwrap();
        fs::write(&queue.path, text.replace("\"batchId\":2", "\"batchId\":{}")).unwrap();
        let mut problems = vec![];
        let kept = DeferredQueue::load(dir.path(), &[], &mut problems).unwrap();
        assert_eq!(batches(&kept), [1, 3]);
        assert!(problems[0].contains("1 waiting Spotify saves"));
        assert_eq!(batches(&open(dir.path())), [1, 3]);

        fs::write(&queue.path, b"{\"version\":9}\n").unwrap();
        let fresh = DeferredQueue::load(dir.path(), &[], &mut problems).unwrap();
        assert!(fresh.saves.is_empty() && !queue.path.exists());
        assert_eq!(problems.len(), 2);
    }

    #[test]
    fn sent_records_are_compacted_and_the_last_send_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = open(dir.path());
        for id in 0..200 {
            queue.add(save(id)).unwrap();
        }
        let mut most = 0;
        for id in 0..199 {
            queue.remove(id).unwrap();
            assert!(queue.records <= 2 * queue.saves.len() + COMPACT_AFTER);
            most = most.max(queue.records);
        }
        assert!(most < 300);
        assert_eq!(batches(&open(dir.path())), [199]);
        queue.remove(199).unwrap();
        assert!(!queue.path.exists());
        queue.add(save(7)).unwrap();
        assert_eq!(batches(&open(dir.path())), [7]);
    }

    struct Policy(std::sync::atomic::AtomicBool);
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), String> {
            if self.0.load(Ordering::Acquire) {
                return Err("restart first".into());
            }
            Ok(())
        }
        fn mark_recovery_required(&self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn a_failed_write_changes_nothing_visible_and_stops_later_writes() {
        for stage in [FailureStage::Write, FailureStage::Sync] {
            let dir = tempfile::tempdir().unwrap();
            let saves = DeferredSaves::new(Arc::new(Policy(false.into())));
            assert!(saves.add(save(1)).await.is_err());
            assert!(saves.policy.ensure_allowed().is_ok());
            saves.install(open(dir.path())).await;
            saves.add(save(1)).await.unwrap();
            fail_next_atomic_write(&dir.path().join("lastfm-deferred-saves.jsonl"), stage);
            assert!(saves.add(save(2)).await.is_err());
            assert_eq!(saves.waiting(), 1);
            assert_eq!(saves.add(save(3)).await, Err("restart first".into()));
            // The failed record may have reached the disk. Trying the job
            // again after a restart must not queue it twice.
            let mut reopened = open(dir.path());
            reopened.add(save(2)).unwrap();
            assert_eq!(batches(&open(dir.path())), [1, 2]);
        }
    }

    #[tokio::test]
    async fn a_failed_write_stops_later_writes_even_if_its_caller_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let saves = DeferredSaves::new(Arc::new(Policy(false.into())));
        saves.install(open(dir.path())).await;
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let mut failing = Box::pin(saves.change(move |_| {
            entered.send(()).unwrap();
            released
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Err("disk full".into())
        }));
        tokio::select! {
            _ = &mut failing => panic!("it waits to be released"),
            started = started => started.unwrap(),
        }
        drop(failing);
        release.send(()).unwrap();
        assert_eq!(saves.add(save(1)).await, Err("restart first".into()));
    }

    #[test]
    fn older_saves_are_taken_over_once() {
        let dir = tempfile::tempdir().unwrap();
        let older = [save(1), save(2), save(3)];
        for taken in [2, 3, 3] {
            let queue = DeferredQueue::load(dir.path(), &older[..taken], &mut vec![]).unwrap();
            assert_eq!(queue.saves.len(), taken);
        }
        assert_eq!(batches(&open(dir.path())), [1, 2, 3]);
    }

    #[tokio::test]
    async fn renaming_the_account_keeps_the_ids_of_saves_being_sent() {
        let dir = tempfile::tempdir().unwrap();
        let saves = DeferredSaves::new(Arc::new(Policy(false.into())));
        saves.install(open(dir.path())).await;
        saves.add(save(1)).await.unwrap();
        saves.add(save(2)).await.unwrap();
        let (sending, _) = saves.next("account").await.unwrap();
        saves.rename_account("account", "renamed").await.unwrap();
        saves.remove(sending).await.unwrap();
        assert!(saves.next("account").await.is_none());
        let (_, left) = saves.next("renamed").await.unwrap();
        assert_eq!((left.batch_id, saves.waiting()), (2, 1));
        assert_eq!(open(dir.path()).saves[0].1.spotify_account_id, "renamed");
    }
}
