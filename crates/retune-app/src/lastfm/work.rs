//! A review turn spans the write and any optional read-ahead. Overlap
//! invalidates speculative replies, never the writes themselves.
use std::sync::{Arc, Mutex};

/// All importer runners and detached decisions share this lifecycle.
pub(crate) struct ImportWork {
    review: Arc<Mutex<State>>,
    active: tokio::sync::watch::Sender<usize>,
}

impl Default for ImportWork {
    fn default() -> Self {
        Self {
            review: Default::default(),
            active: tokio::sync::watch::channel(0).0,
        }
    }
}

pub(crate) struct Lease(tokio::sync::watch::Sender<usize>);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl ImportWork {
    pub(crate) fn lease(&self) -> Lease {
        self.active.send_modify(|count| *count += 1);
        Lease(self.active.clone())
    }

    pub(crate) fn busy(&self) -> bool {
        *self.active.borrow() != 0
    }

    /// Preserve the handoff grace period. An entire short job between
    /// wakeups still changes the version and restarts the quiet interval.
    pub(crate) async fn finished(&self) {
        let mut count = self.active.subscribe();
        loop {
            count
                .wait_for(|n| *n == 0)
                .await
                .expect("sender held by caller");
            if tokio::time::timeout(std::time::Duration::from_millis(150), count.changed())
                .await
                .is_err()
            {
                return;
            }
        }
    }
}

#[derive(Default)]
struct State {
    started: u64,
    pending: usize,
    committed: u64,
}

pub(crate) struct Turn {
    session: Arc<Mutex<State>>,
    isolated: Option<u64>,
    _lease: Lease,
}

impl ImportWork {
    /// Dispatch the complete enqueue, worker wake and notification together.
    /// Dropping a request drops only its join handle.
    pub(crate) fn dispatch<F, T>(&self, run: impl FnOnce(Turn) -> F) -> tokio::task::JoinHandle<T>
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        crate::tasks::spawn(run(self.begin()))
    }

    pub(crate) fn begin(&self) -> Turn {
        let mut state = self.review.lock().expect("review activity poisoned");
        state.started += 1;
        state.pending += 1;
        Turn {
            session: Arc::clone(&self.review),
            _lease: self.lease(),
            isolated: (state.pending == 1).then_some(state.started),
        }
    }
}

impl Turn {
    pub(crate) fn current(&self) -> bool {
        self.isolated.is_some_and(|id| {
            self.session
                .lock()
                .expect("review activity poisoned")
                .started
                == id
        })
    }

    pub(crate) fn committed(&self) -> u64 {
        let mut state = self.session.lock().expect("review activity poisoned");
        state.committed += 1;
        state.committed
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.session
            .lock()
            .expect("review activity poisoned")
            .pending -= 1;
    }
}

#[test]
fn neither_completion_order_reuses_an_overlapped_read() {
    for reverse in [false, true] {
        let session = ImportWork::default();
        let first = session.begin();
        assert!(first.current());
        let second = session.begin();
        let (early, late) = if reverse {
            (second, first)
        } else {
            (first, second)
        };
        assert!(!early.current());
        assert_eq!(early.committed(), 1);
        drop(early);
        assert!(!late.current());
        assert_eq!(late.committed(), 2);
        drop(late);
        let cancelled = session.begin();
        assert!(cancelled.current());
        drop(cancelled);
        let final_turn = session.begin();
        assert!(final_turn.current());
        assert_eq!(final_turn.committed(), 3);
    }
}

#[tokio::test]
async fn detached_accept_keeps_its_turn_until_worker_and_notification() {
    let session = ImportWork::default();
    let (finish, wait) = tokio::sync::oneshot::channel();
    let (notify, mut events) = tokio::sync::mpsc::unbounded_channel();
    let request = session.dispatch(|turn| async move {
        wait.await.unwrap();
        notify.send("start").unwrap();
        notify.send("changed").unwrap();
        drop(turn);
    });
    drop(request);
    let next = session.begin();
    assert!(!next.current());
    finish.send(()).unwrap();
    assert_eq!(events.recv().await, Some("start"));
    assert_eq!(events.recv().await, Some("changed"));
    assert_eq!(events.recv().await, None);
    assert!(!next.current());
    drop(next);
    assert!(session.begin().current());
}

#[tokio::test(start_paused = true)]
async fn a_short_job_during_grace_restarts_the_quiet_period() {
    let work = ImportWork::default();
    let wait = work.finished();
    tokio::pin!(wait);
    let ms = std::time::Duration::from_millis;
    assert!(tokio::time::timeout(ms(100), &mut wait).await.is_err());
    drop(work.lease());
    assert!(tokio::time::timeout(ms(100), &mut wait).await.is_err());
    let first = work.begin();
    let next = work.lease();
    drop(first);
    assert!(tokio::time::timeout(ms(5000), &mut wait).await.is_err());
    drop(next);
    tokio::time::timeout(ms(151), wait).await.unwrap();
}
