//! Serializes membership writes and publishes only durable or reconciled snapshots.
use super::{
    Membership, MembershipEdit, MembershipGuard, PublishedMembership, SpotifyLibraryState,
};
use crate::{persistence::WritePolicy, spotify_actions::ActionGuard};
use std::sync::{Arc, Mutex};
use tokio::sync::OwnedMutexGuard;

pub trait MembershipStore: Send + Sync + 'static {
    type Error: From<std::io::Error> + Send + 'static;
    type ActionError: From<String> + From<crate::message::UserMessage> + From<Self::Error> + Send;
    fn exists(&self) -> Result<bool, Self::Error>;
    fn load(&self) -> Result<SpotifyLibraryState, Self::Error>;
    fn save(&self, state: &SpotifyLibraryState) -> Result<(), Self::Error>;
    fn save_edit(
        &self,
        before: &SpotifyLibraryState,
        edit: &MembershipEdit,
    ) -> Result<(), Self::Error> {
        self.save(&edit.candidate(before))
    }
}

enum Update {
    Replace(SpotifyLibraryState),
    Edit(MembershipEdit),
}

impl Update {
    fn publish(self, current: &Mutex<Arc<PublishedMembership>>) {
        let mut live = current.lock().expect("Spotify library mutex poisoned");
        match self {
            Self::Replace(next) => *live = PublishedMembership::new(next),
            Self::Edit(edit) => {
                if let Some(unique) = Arc::get_mut(&mut live) {
                    unique.apply(edit);
                } else {
                    // Keep the old revision readable while preparing a detached copy.
                    let pinned = live.clone();
                    drop(live);
                    let mut next = (*pinned).clone();
                    next.apply(edit);
                    *current.lock().expect("Spotify library mutex poisoned") = Arc::new(next);
                }
            }
        }
    }
}

fn save_membership_candidate<S: MembershipStore>(
    store: &S,
    current: &Mutex<Arc<PublishedMembership>>,
    update: Update,
    restore_mutations: &impl WritePolicy,
) -> Result<(), S::Error> {
    let existed_before = match store.exists() {
        Ok(existed) => existed,
        Err(error) => {
            restore_mutations.mark_recovery_required();
            return Err(error);
        }
    };
    let before = current
        .lock()
        .expect("Spotify library mutex poisoned")
        .clone();
    let result = match &update {
        Update::Replace(next) => store.save(next),
        Update::Edit(edit) => {
            if !before.state().is_exact() {
                return Err(
                    std::io::Error::other("Membership edits require an exact snapshot").into(),
                );
            }
            store.save_edit(before.state(), edit)
        }
    };
    match result {
        Ok(()) => {
            drop(before);
            update.publish(current);
            Ok(())
        }
        Err(error) => {
            let disk = match store.exists() {
                Ok(false) if !existed_before => Ok(None),
                Ok(true) => store.load().map(Some),
                Ok(false) => {
                    Err(std::io::Error::other("Spotify library file disappeared after save").into())
                }
                Err(error) => Err(error),
            };
            let next = match update {
                Update::Replace(next) => next,
                Update::Edit(edit) => edit.candidate(before.state()),
            };
            match disk {
                Ok(Some(actual)) if actual == next => {
                    *current.lock().expect("Spotify library mutex poisoned") =
                        PublishedMembership::new(actual);
                }
                Ok(Some(actual)) if &actual == before.state() => {}
                Ok(None) if !existed_before => {}
                _ => restore_mutations.mark_recovery_required(),
            }
            Err(error)
        }
    }
}

struct Inner<S, P> {
    gate: Arc<tokio::sync::Mutex<()>>,
    current: Mutex<Arc<PublishedMembership>>,
    store: S,
    policy: Arc<P>,
}

pub struct MembershipSession<S, P>(Arc<Inner<S, P>>);
impl<S, P> Clone for MembershipSession<S, P> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

pub struct MembershipWriter<S, P> {
    session: MembershipSession<S, P>,
    gate: Option<OwnedMutexGuard<()>>,
}

impl<S: MembershipStore, P: WritePolicy> MembershipSession<S, P> {
    #[cfg(test)]
    pub fn new(current: SpotifyLibraryState, store: S) -> Self
    where
        P: Default,
    {
        Self::new_with_restore_state(current, store, Arc::new(P::default()))
    }
    pub fn new_with_restore_state(current: SpotifyLibraryState, store: S, policy: Arc<P>) -> Self {
        Self(Arc::new(Inner {
            gate: Default::default(),
            current: Mutex::new(PublishedMembership::new(current)),
            store,
            policy,
        }))
    }
    pub fn published(&self) -> Arc<PublishedMembership> {
        self.0
            .current
            .lock()
            .expect("Spotify library mutex poisoned")
            .clone()
    }
    pub fn inspect<R>(&self, read: impl FnOnce(&SpotifyLibraryState) -> R) -> R {
        read(self.published().state())
    }
    pub fn snapshot(&self) -> SpotifyLibraryState {
        self.inspect(Clone::clone)
    }
    pub async fn lock(&self) -> MembershipWriter<S, P> {
        MembershipWriter {
            session: self.clone(),
            gate: Some(self.0.gate.clone().lock_owned().await),
        }
    }
    #[cfg(test)]
    pub fn set_for_test(&self, next: SpotifyLibraryState) {
        *self
            .0
            .current
            .lock()
            .expect("Spotify library mutex poisoned") = PublishedMembership::new(next);
    }
}

impl<S: MembershipStore, P: WritePolicy> Membership for MembershipSession<S, P> {
    type Guard = MembershipWriter<S, P>;
    fn published(&self) -> Arc<PublishedMembership> {
        self.published()
    }
    async fn lock(&self) -> Self::Guard {
        self.lock().await
    }
}
impl<S: MembershipStore, P: WritePolicy> MembershipGuard for MembershipWriter<S, P> {
    fn published(&self) -> Arc<PublishedMembership> {
        self.session.published()
    }
    fn install(&self, next: Arc<PublishedMembership>) {
        assert!(self.gate.is_some(), "membership guard is active");
        *self
            .session
            .0
            .current
            .lock()
            .expect("Spotify library mutex poisoned") = next;
    }
}
impl<S: MembershipStore, P: WritePolicy> MembershipWriter<S, P> {
    pub fn inspect<R>(&self, read: impl FnOnce(&SpotifyLibraryState) -> R) -> R {
        self.session.inspect(read)
    }
    pub fn snapshot(&self) -> SpotifyLibraryState {
        self.session.snapshot()
    }
    pub async fn edit(&mut self, edit: MembershipEdit) -> Result<(), S::Error> {
        self.commit(Update::Edit(edit), ()).await
    }
    pub async fn replace(&mut self, next: SpotifyLibraryState) -> Result<(), S::Error> {
        self.replace_owned(next, ()).await
    }
    pub async fn replace_owned<T: Send + 'static>(
        &mut self,
        next: SpotifyLibraryState,
        owner: T,
    ) -> Result<T, S::Error> {
        self.commit(Update::Replace(next), owner).await
    }
    async fn commit<T: Send + 'static>(&mut self, update: Update, owner: T) -> Result<T, S::Error> {
        let inner = self.session.0.clone();
        inner
            .policy
            .ensure_allowed()
            .map_err(std::io::Error::other)?;
        let gate = self.take_gate();
        // Cancellation of the awaiting host cannot release either owner during I/O.
        let (gate, owner, result) = tokio::task::spawn_blocking(move || {
            let result = save_membership_candidate(
                &inner.store,
                &inner.current,
                update,
                inner.policy.as_ref(),
            );
            (gate, owner, result)
        })
        .await
        .map_err(|e| std::io::Error::other(e.to_string()))?;
        self.restore_gate(gate);
        result.map(|()| owner)
    }
}

impl<S: MembershipStore, P: WritePolicy> ActionGuard for MembershipWriter<S, P> {
    type Error = S::ActionError;
    type Gate = OwnedMutexGuard<()>;
    async fn edit(&mut self, edit: MembershipEdit) -> Result<(), Self::Error> {
        self.edit(edit).await.map_err(Into::into)
    }
    fn take_gate(&mut self) -> Self::Gate {
        self.gate.take().expect("membership guard is active")
    }
    fn restore_gate(&mut self, gate: Self::Gate) {
        debug_assert!(self.gate.is_none());
        self.gate = Some(gate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[derive(Default)]
    struct Policy(AtomicBool);
    impl WritePolicy for Policy {
        fn ensure_allowed(&self) -> Result<(), crate::message::UserMessage> {
            if self.0.load(Ordering::SeqCst) {
                Err("recovery required".into())
            } else {
                Ok(())
            }
        }
        fn mark_recovery_required(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    struct ConflictingStore;
    impl MembershipStore for ConflictingStore {
        type Error = std::io::Error;
        type ActionError = Box<dyn std::error::Error + Send + Sync>;
        fn exists(&self) -> Result<bool, Self::Error> {
            Ok(true)
        }
        fn load(&self) -> Result<SpotifyLibraryState, Self::Error> {
            Ok(SpotifyLibraryState::default())
        }
        fn save(&self, _: &SpotifyLibraryState) -> Result<(), Self::Error> {
            Err(std::io::Error::other("ambiguous write"))
        }
    }
    #[tokio::test]
    async fn unknown_disk_image_fences_further_writes_in_a_headless_host() {
        let initial = SpotifyLibraryState {
            account_id: "alice".into(),
            complete: true,
            ..Default::default()
        };
        let owner = MembershipSession::<_, Policy>::new(initial.clone(), ConflictingStore);
        let mut writer = owner.lock().await;
        let edit = MembershipEdit::SaveTracks {
            uris: vec!["one".into()],
            added_at: 1,
        };
        assert_eq!(
            writer.edit(edit.clone()).await.unwrap_err().to_string(),
            "ambiguous write"
        );
        assert_eq!(
            writer.edit(edit).await.unwrap_err().to_string(),
            "recovery required"
        );
        assert_eq!(owner.snapshot(), initial);
    }
}
