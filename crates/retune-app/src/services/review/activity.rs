//! A review turn spans the write and any optional read-ahead. Overlap
//! invalidates speculative replies, never the writes themselves.
use std::sync::Mutex;

#[derive(Default)]
pub(crate) struct ReviewActivity(Mutex<State>);

#[derive(Default)]
struct State {
    started: u64,
    pending: usize,
    committed: u64,
}

pub(in crate::services) struct Turn<'a> {
    session: &'a ReviewActivity,
    isolated: Option<u64>,
}

impl ReviewActivity {
    pub(in crate::services) fn begin(&self) -> Turn<'_> {
        let mut state = self.0.lock().expect("review activity poisoned");
        state.started += 1;
        state.pending += 1;
        Turn {
            session: self,
            isolated: (state.pending == 1).then_some(state.started),
        }
    }
}

impl Turn<'_> {
    pub(in crate::services) fn current(&self) -> bool {
        self.isolated.is_some_and(|id| {
            self.session
                .0
                .lock()
                .expect("review activity poisoned")
                .started
                == id
        })
    }

    pub(super) fn committed(&self) -> u64 {
        let mut state = self.session.0.lock().expect("review activity poisoned");
        state.committed += 1;
        state.committed
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.session
            .0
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
