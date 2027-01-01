//! A review turn spans the write and any optional read-ahead. Overlap
//! invalidates speculative replies, never the writes themselves.
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(crate) struct ReviewActivity(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    started: u64,
    pending: usize,
    committed: u64,
}

pub(in crate::services) struct Turn {
    session: Arc<Mutex<State>>,
    isolated: Option<u64>,
}

impl ReviewActivity {
    /// Dispatch the complete enqueue, worker wake and notification together.
    /// Dropping a request drops only its join handle.
    pub(in crate::services) fn dispatch<F, T>(
        &self,
        run: impl FnOnce(Turn) -> F,
    ) -> tokio::task::JoinHandle<T>
    where
        F: std::future::Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        crate::tasks::spawn(run(self.begin()))
    }

    pub(in crate::services) fn begin(&self) -> Turn {
        let mut state = self.0.lock().expect("review activity poisoned");
        state.started += 1;
        state.pending += 1;
        Turn {
            session: Arc::clone(&self.0),
            isolated: (state.pending == 1).then_some(state.started),
        }
    }
}

impl Turn {
    pub(in crate::services) fn current(&self) -> bool {
        self.isolated.is_some_and(|id| {
            self.session
                .lock()
                .expect("review activity poisoned")
                .started
                == id
        })
    }

    pub(super) fn committed(&self) -> u64 {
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
        let session = ReviewActivity::default();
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
    let session = ReviewActivity::default();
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
