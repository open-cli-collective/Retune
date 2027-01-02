//! Only overlapping reads share provider data. Each caller still checks its
//! authorization revision and projects membership against its own snapshot.
use crate::message::UserMessage;
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex},
};
use tokio::sync::OnceCell;

#[derive(Clone, Hash, PartialEq, Eq)]
pub(crate) struct Key(pub u64, pub String, pub u32);

type Cell<T> = Arc<OnceCell<Arc<Result<T, UserMessage>>>>;

struct Pending<T> {
    cell: Cell<T>,
    waiters: usize,
}

pub(crate) struct Reads<T>(Mutex<HashMap<Key, Pending<T>>>);

impl<T> Default for Reads<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

struct Waiting<'a, T> {
    reads: &'a Reads<T>,
    key: Key,
    cell: Cell<T>,
}

impl<T> Drop for Waiting<'_, T> {
    fn drop(&mut self) {
        let mut entries = self.reads.0.lock().unwrap();
        // Remove completed work immediately. If an initializer was cancelled,
        // OnceCell lets another waiter take over. The last cancellation
        // removes the unfinished entry too.
        let Some(entry) = entries.get_mut(&self.key) else {
            return;
        };
        if !Arc::ptr_eq(&entry.cell, &self.cell) {
            return;
        }
        entry.waiters -= 1;
        if self.cell.initialized() || entry.waiters == 0 {
            entries.remove(&self.key);
        }
    }
}

impl<T: Clone> Reads<T> {
    pub(crate) async fn run(
        &self,
        key: Key,
        load: impl Future<Output = Result<T, UserMessage>>,
    ) -> Result<T, UserMessage> {
        let cell = {
            let mut entries = self.0.lock().unwrap();
            let entry = entries.entry(key.clone()).or_insert_with(|| Pending {
                cell: Cell::default(),
                waiters: 0,
            });
            if entry.cell.initialized() {
                entry.cell = Cell::default();
                entry.waiters = 0;
            }
            entry.waiters += 1;
            entry.cell.clone()
        };
        let waiting = Waiting {
            reads: self,
            key,
            cell,
        };
        let result = waiting
            .cell
            .get_or_init(|| async { Arc::new(load.await) })
            .await
            .clone();
        drop(waiting);
        Arc::unwrap_or_clone(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn matching_reads_share_only_while_pending() {
        let reads = Reads::default();
        let calls = AtomicUsize::new(0);
        let read = |revision, query: &str, offset| {
            reads.run(Key(revision, query.into(), offset), async {
                calls.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
                Ok(42)
            })
        };
        let results = futures_util::future::join_all((0..32).map(|_| read(1, "a", 0))).await;
        assert_eq!(results, vec![Ok(42); 32]);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(reads.0.lock().unwrap().is_empty());
        tokio::try_join!(
            read(1, "a", 0),
            read(2, "a", 0),
            read(1, "b", 0),
            read(1, "a", 10)
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[tokio::test]
    async fn cancellations_hand_off_or_remove_the_read_and_failures_can_retry() {
        let reads = Reads::default();
        let key = Key(1, "a".into(), 0);
        let mut first = Box::pin(reads.run(key.clone(), std::future::pending()));
        assert!(futures_util::poll!(&mut first).is_pending());
        let mut next = Box::pin(reads.run(key.clone(), async { Ok(7) }));
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(first);
        assert_eq!(next.await, Ok(7));
        let mut only = Box::pin(reads.run(key.clone(), std::future::pending()));
        assert!(futures_util::poll!(&mut only).is_pending());
        drop(only);
        assert!(reads.0.lock().unwrap().is_empty());
        assert!(reads
            .run(key.clone(), async { Err("offline".to_string().into()) })
            .await
            .is_err());
        assert_eq!(reads.run(key, async { Ok(8) }).await, Ok(8));
    }
}
