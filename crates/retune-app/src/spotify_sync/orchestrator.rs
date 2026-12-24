use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct SyncOrchestrator {
    gate: Arc<Mutex<Gate>>,
}

#[derive(Default)]
struct Gate {
    running: bool,
    rerun_pending: bool,
    retry: Option<tokio::task::JoinHandle<()>>,
    /// The retry whose sync is running.
    awake: Option<tokio::task::AbortHandle>,
    closed: bool,
}

pub struct SyncRun {
    gate: Arc<Mutex<Gate>>,
    finished: bool,
}

impl SyncRun {
    pub async fn until_idle<T, F: std::future::Future<Output = T>>(
        mut self,
        mut execute: impl FnMut() -> F,
    ) -> T {
        loop {
            let result = execute().await;
            if !self.finish() {
                return result;
            }
        }
    }
    fn finish(&mut self) -> bool {
        let mut gate = self.gate.lock().expect("sync gate mutex poisoned");
        if gate.rerun_pending {
            gate.rerun_pending = false;
            true
        } else {
            gate.running = false;
            self.finished = true;
            false
        }
    }
}

impl Drop for SyncRun {
    fn drop(&mut self) {
        if !self.finished {
            let mut gate = self.gate.lock().expect("sync gate mutex poisoned");
            gate.running = false;
            gate.rerun_pending = false;
        }
    }
}

impl SyncOrchestrator {
    pub fn running(&self) -> bool {
        self.gate.lock().expect("sync gate mutex poisoned").running
    }

    pub fn begin(&self) -> Option<SyncRun> {
        let mut gate = self.gate.lock().expect("sync gate mutex poisoned");
        if let Some(retry) = gate.retry.take() {
            retry.abort();
        }
        Self::admit(&self.gate, &mut gate)
    }
    fn admit(owner: &Arc<Mutex<Gate>>, gate: &mut Gate) -> Option<SyncRun> {
        if gate.closed {
            None
        } else if gate.running {
            gate.rerun_pending = true;
            None
        } else {
            gate.running = true;
            Some(SyncRun {
                gate: Arc::clone(owner),
                finished: false,
            })
        }
    }
    /// Stops retries for good, including one that is running.
    pub fn close(&self) {
        let mut gate = self.gate.lock().expect("sync gate mutex poisoned");
        gate.closed = true;
        let retries = [
            gate.awake.take(),
            gate.retry.take().map(|task| task.abort_handle()),
        ];
        // An aborted run can take the gate when it is dropped.
        drop(gate);
        for retry in retries.into_iter().flatten() {
            retry.abort();
        }
    }

    pub fn cancel_retry(&self) {
        if let Some(retry) = self
            .gate
            .lock()
            .expect("sync gate mutex poisoned")
            .retry
            .take()
        {
            retry.abort();
        }
    }

    pub fn schedule_retry<F: std::future::Future<Output = ()> + Send + 'static>(
        &self,
        delay: std::time::Duration,
        execute: impl FnOnce(SyncRun) -> F + Send + 'static,
    ) {
        let mut gate = self.gate.lock().expect("sync gate mutex poisoned");
        if gate.closed {
            return;
        }
        let owner = Arc::downgrade(&self.gate);
        let task = tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let Some(owner) = owner.upgrade() else {
                return;
            };
            // A replaced timer may already be awake. Only its current owner can claim admission.
            let run = {
                let mut gate = owner.lock().expect("sync gate mutex poisoned");
                if gate.retry.as_ref().map(|task| task.id()) != Some(tokio::task::id()) {
                    return;
                }
                gate.awake = gate.retry.take().map(|task| task.abort_handle());
                Self::admit(&owner, &mut gate)
            };
            if let Some(run) = run {
                execute(run).await;
            }
        });
        if let Some(previous) = gate.retry.replace(task) {
            previous.abort();
        }
    }
}
impl Drop for SyncOrchestrator {
    fn drop(&mut self) {
        self.cancel_retry();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use retune_spotify::client::{fake_client, Response};

    use super::*;

    #[tokio::test]
    async fn concurrent_requests_coalesce_into_one_rerun() {
        let orchestrator = Arc::new(SyncOrchestrator::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let client = Arc::new(fake_client(
            [
                Response::json(200, serde_json::json!({"items": [], "next": null})),
                Response::json(200, serde_json::json!({"items": [], "next": null})),
            ],
            "",
        ));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let runner = {
            let orchestrator = Arc::clone(&orchestrator);
            let runs = Arc::clone(&runs);
            let client = Arc::clone(&client);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                let mut run = orchestrator.begin().unwrap();
                loop {
                    client.saved_tracks(0, 50).await.unwrap();
                    runs.fetch_add(1, Ordering::Relaxed);
                    started.notify_one();
                    if runs.load(Ordering::Relaxed) == 1 {
                        release.notified().await;
                    }
                    if !run.finish() {
                        break;
                    }
                }
            })
        };

        started.notified().await;
        assert!(orchestrator.begin().is_none());
        assert!(orchestrator.begin().is_none());
        release.notify_one();
        runner.await.unwrap();

        assert_eq!(runs.load(Ordering::Relaxed), 2);
        assert_eq!(client.transport().requests().len(), 2);
    }

    #[tokio::test]
    async fn aborted_or_panicked_runs_release_the_gate() {
        let orchestrator = Arc::new(SyncOrchestrator::default());
        for panic in [false, true] {
            let task_orchestrator = Arc::clone(&orchestrator);
            let started = Arc::new(tokio::sync::Notify::new());
            let task_started = Arc::clone(&started);
            let task = tokio::spawn(async move {
                let _run = task_orchestrator.begin().unwrap();
                task_started.notify_one();
                if panic {
                    panic!("runner panic");
                }
                std::future::pending::<()>().await;
            });
            started.notified().await;
            if panic {
                assert!(task.await.unwrap_err().is_panic());
            } else {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            }
            assert!(orchestrator.begin().is_some());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_latest_retry_can_run() {
        let owner = SyncOrchestrator::default();
        let calls = Arc::new(AtomicUsize::new(0));
        for n in 1..=2 {
            let calls = calls.clone();
            owner.schedule_retry(std::time::Duration::ZERO, move |run| async move {
                run.until_idle(|| async {
                    calls.fetch_add(n, Ordering::Relaxed);
                })
                .await;
            });
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert!(!owner.running());
    }

    #[tokio::test]
    async fn cancelling_a_retry_aborts_the_owned_task() {
        struct Dropped(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let orchestrator = SyncOrchestrator::default();
        let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let task_dropped = Arc::clone(&dropped);
        let guard = Dropped(task_dropped);
        orchestrator.schedule_retry(std::time::Duration::from_secs(60), move |_| async move {
            drop(guard);
        });
        tokio::task::yield_now().await;

        orchestrator.cancel_retry();
        tokio::time::timeout(std::time::Duration::from_millis(100), async {
            while !dropped.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelling a retry must stop its owned task promptly");
    }

    #[tokio::test]
    async fn closing_stops_a_running_retry_and_admits_no_other() {
        let owner = SyncOrchestrator::default();
        let held = Arc::new(());
        let (started, running) = tokio::sync::oneshot::channel();
        let hold = Arc::clone(&held);
        owner.schedule_retry(std::time::Duration::ZERO, move |_run| async move {
            let _hold = hold;
            started.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        running.await.unwrap();

        owner.close();
        let hold = Arc::clone(&held);
        owner.schedule_retry(std::time::Duration::ZERO, move |_| async move {
            let _hold = hold;
            std::future::pending::<()>().await;
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while Arc::strong_count(&held) > 1 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("both retries are gone");
        assert!(owner.begin().is_none());
    }
}
