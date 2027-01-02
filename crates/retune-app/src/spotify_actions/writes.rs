//! Join only consecutive identical interactive edits. The membership gate
//! still orders distinct writes. A waiter never retries an uncertain write.
use crate::message::UserMessage;
use std::{
    future::Future,
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::watch;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    SaveTrack(String),
    RemoveTrack(String),
    SaveAlbum {
        uri: String,
        name: String,
        artist: String,
    },
    RemoveAlbum(String),
}

impl Edit {
    pub fn uri(&self) -> &str {
        match self {
            Self::SaveTrack(uri)
            | Self::RemoveTrack(uri)
            | Self::SaveAlbum { uri, .. }
            | Self::RemoveAlbum(uri) => uri,
        }
    }

    pub fn saved(&self) -> bool {
        matches!(self, Self::SaveAlbum { .. } | Self::SaveTrack(_))
    }

    pub fn is_album(&self) -> bool {
        matches!(self, Self::SaveAlbum { .. } | Self::RemoveAlbum(_))
    }
}

type Outcome = Result<Vec<u64>, UserMessage>;

#[derive(PartialEq, Eq)]
enum Key {
    Membership(Edit),
    Artist(String, bool),
}

struct Active {
    revision: u64,
    edit: Key,
    result: watch::Sender<Option<Outcome>>,
}

#[derive(Default)]
pub(crate) struct Writes {
    membership: Mutex<Weak<Active>>,
    artists: Mutex<Weak<Active>>,
}

enum Admission {
    Lead(Arc<Active>),
    Join(watch::Receiver<Option<Outcome>>),
}

impl Writes {
    fn admit(slot: &Mutex<Weak<Active>>, revision: u64, edit: Key) -> Admission {
        let mut tail = slot.lock().unwrap();
        if let Some(active) = tail.upgrade() {
            if active.revision == revision && active.edit == edit {
                return Admission::Join(active.result.subscribe());
            }
        }
        let active = Arc::new(Active {
            revision,
            edit,
            result: watch::channel(None).0,
        });
        *tail = Arc::downgrade(&active);
        Admission::Lead(active)
    }

    pub(crate) async fn run(
        &self,
        revision: u64,
        edit: Option<Edit>,
        work: impl Future<Output = Outcome>,
    ) -> Outcome {
        self.run_key(revision, edit.map(Key::Membership), work)
            .await
    }

    pub(crate) async fn follow(
        &self,
        revision: u64,
        id: &str,
        following: bool,
        work: impl Future<Output = Result<(), UserMessage>>,
    ) -> Result<(), UserMessage> {
        self.run_key(
            revision,
            Some(Key::Artist(id.to_owned(), following)),
            async {
                work.await?;
                Ok(vec![])
            },
        )
        .await
        .map(drop)
    }

    async fn run_key(
        &self,
        revision: u64,
        edit: Option<Key>,
        work: impl Future<Output = Outcome>,
    ) -> Outcome {
        // Multi-track saves may overlap any individual URI and always keep
        // their own ordered return value.
        let Some(edit) = edit else {
            *self.membership.lock().unwrap() = Weak::new();
            return work.await;
        };
        let slot = match &edit {
            Key::Artist(..) => &self.artists,
            Key::Membership(_) => &self.membership,
        };
        match Self::admit(slot, revision, edit) {
            Admission::Lead(active) => {
                let result = work.await;
                // Remove before delivery so an explicit retry starts new work.
                {
                    let mut tail = slot.lock().unwrap();
                    if tail.ptr_eq(&Arc::downgrade(&active)) {
                        *tail = Weak::new();
                    }
                }
                if active.result.receiver_count() != 0 {
                    active.result.send_replace(Some(result.clone()));
                }
                result
            }
            Admission::Join(mut reply) => {
                drop(work);
                reply.changed().await.map_err(|_| {
                    UserMessage::from(
                        "Spotify update interrupted. Refresh the library before retrying."
                            .to_owned(),
                    )
                })?;
                let result = reply.borrow().clone();
                result.expect("the leader sends a completed result")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn save() -> Option<Edit> {
        Some(Edit::SaveTrack("a".into()))
    }

    #[tokio::test]
    async fn duplicate_clicks_share_ids_failures_and_one_publication() {
        let writes = Writes::default();
        let calls = AtomicUsize::new(0);
        let counter = &calls;
        let click = |fail| {
            writes.run(1, save(), async move {
                counter.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
                if fail {
                    Err("failed".into())
                } else {
                    Ok(vec![7])
                }
            })
        };
        for (n, fail) in [true, false].into_iter().enumerate() {
            let results = futures_util::future::join_all((0..32).map(|_| click(fail))).await;
            let expected = if fail {
                Err(UserMessage::from("failed".to_string()))
            } else {
                Ok(vec![7])
            };
            assert_eq!(results, vec![expected; 32]);
            assert_eq!(calls.load(Ordering::Relaxed), n + 1);
        }
    }

    #[tokio::test]
    async fn intervening_edits_and_authorization_changes_break_sharing() {
        let writes = Writes::default();
        let mut leader = Box::pin(writes.run(1, save(), std::future::pending()));
        assert!(futures_util::poll!(&mut leader).is_pending());
        let mut changed = Box::pin(writes.run(2, save(), async { Ok(vec![2]) }));
        assert!(futures_util::poll!(&mut changed).is_ready());
        for other in [
            Some(Edit::RemoveTrack("a".into())),
            None,
            Some(Edit::SaveTrack("b".into())),
        ] {
            let mut pending = Box::pin(writes.run(1, save(), std::future::pending()));
            assert!(futures_util::poll!(&mut pending).is_pending());
            let mut middle = Box::pin(writes.run(1, other, std::future::pending()));
            assert!(futures_util::poll!(&mut middle).is_pending());
            let mut last = Box::pin(writes.run(1, save(), async { Ok(vec![3]) }));
            assert!(futures_util::poll!(&mut last).is_ready());
        }
    }

    #[tokio::test]
    async fn intervening_follow_does_not_repeat_an_album_save() {
        let writes = Writes::default();
        let album = Some(Edit::SaveAlbum {
            uri: "a".into(),
            name: "n".into(),
            artist: "x".into(),
        });
        let mut first = Box::pin(writes.run(1, album.clone(), std::future::pending()));
        assert!(futures_util::poll!(&mut first).is_pending());
        writes
            .follow(1, "artist", true, async { Ok(()) })
            .await
            .unwrap();
        let mut second = Box::pin(writes.run(1, album, async { panic!("album saved twice") }));
        assert!(futures_util::poll!(&mut second).is_pending());
        drop(first);
        assert!(second.await.is_err());
    }

    #[tokio::test]
    async fn artist_clicks_join_until_direction_or_account_changes() {
        let writes = Writes::default();
        let mut first = Box::pin(writes.follow(1, "a", true, std::future::pending()));
        assert!(futures_util::poll!(&mut first).is_pending());
        let mut duplicate =
            Box::pin(writes.follow(1, "a", true, async { panic!("duplicate write") }));
        assert!(futures_util::poll!(&mut duplicate).is_pending());
        let mut other = Box::pin(writes.follow(2, "a", true, std::future::pending()));
        assert!(futures_util::poll!(&mut other).is_pending());
        writes
            .follow(2, "a", false, async { Ok(()) })
            .await
            .unwrap();
        drop(first);
        assert!(duplicate.await.is_err());
    }

    #[tokio::test]
    async fn cancellation_never_replays_an_uncertain_mutation() {
        let writes = Writes::default();
        let mut leader = Box::pin(writes.run(1, save(), std::future::pending()));
        assert!(futures_util::poll!(&mut leader).is_pending());
        let mut follower = Box::pin(writes.run(1, save(), async { panic!("unexpected retry") }));
        assert!(futures_util::poll!(&mut follower).is_pending());
        drop(leader);
        assert!(follower.await.is_err());
        assert_eq!(
            writes.run(1, save(), async { Ok(vec![8]) }).await,
            Ok(vec![8])
        );
    }
}
