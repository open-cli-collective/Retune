//! Settings writes serialize through durable publication. The host owns the
//! backing store, recovery policy and UI notifications.
use crate::message::{MessageCode, UserMessage};
use crate::settings::{reconcile_lastfm_scrobbling_profile, Settings, SettingsPatch};
use std::sync::{Arc, Mutex};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

pub trait SettingsStore: Send + Sync + 'static {
    fn exists(&self) -> Result<bool, String>;
    fn load(&self) -> Result<Option<Settings>, String>;
    /// The session has already normalized and validated the candidate.
    fn save(&self, candidate: &Settings) -> Result<(), String>;
}

use crate::persistence::WritePolicy;

pub struct SettingsSession<S, P>(Arc<Inner<S, P>>);

struct Inner<S, P> {
    current: Mutex<Arc<Settings>>,
    gate: Arc<AsyncMutex<()>>,
    store: S,
    policy: Arc<P>,
}

impl<S, P> Clone for SettingsSession<S, P> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

pub struct SettingsCommit {
    pub client_id_changed: bool,
    pub audio_changed: bool,
    pub backend_changed: bool,
    pub settings: Arc<Settings>,
}

/// Restore and multi-file sync hold this same gate while committing their journal.
pub struct SettingsTransaction<S, P> {
    session: SettingsSession<S, P>,
    _guard: OwnedMutexGuard<()>,
}

impl<S: SettingsStore, P: WritePolicy> SettingsSession<S, P> {
    #[cfg(test)]
    pub fn new(current: Settings, store: S) -> Self
    where
        P: Default,
    {
        Self::new_with_restore_state(current, store, Arc::default())
    }

    pub fn new_with_restore_state(current: Settings, store: S, policy: Arc<P>) -> Self {
        Self(Arc::new(Inner {
            current: Mutex::new(Arc::new(current)),
            gate: Arc::default(),
            store,
            policy,
        }))
    }

    pub fn shared(&self) -> Arc<Settings> {
        self.0
            .current
            .lock()
            .expect("settings mutex poisoned")
            .clone()
    }

    pub fn snapshot(&self) -> Settings {
        self.shared().as_ref().clone()
    }

    pub async fn begin_transaction(&self) -> Result<SettingsTransaction<S, P>, UserMessage> {
        let guard = Arc::clone(&self.0.gate).lock_owned().await;
        self.0.policy.ensure_allowed()?;
        Ok(SettingsTransaction {
            session: self.clone(),
            _guard: guard,
        })
    }

    pub async fn mutate_private<T>(
        &self,
        update: impl FnOnce(&mut Settings) -> Result<T, UserMessage>,
    ) -> Result<(T, Arc<Settings>), UserMessage> {
        self.mutate(update, |_, _| Ok(())).await
    }

    pub async fn mutate<T>(
        &self,
        update: impl FnOnce(&mut Settings) -> Result<T, UserMessage>,
        committed: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
    ) -> Result<(T, Arc<Settings>), UserMessage> {
        self.begin_transaction()
            .await?
            .mutate(update, committed)
            .await
    }

    pub async fn patch(
        &self,
        patch: SettingsPatch,
        lastfm_username: Option<&str>,
        now: impl FnOnce() -> u64,
        committed: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
    ) -> Result<SettingsCommit, UserMessage> {
        patch.validate()?;
        let ((client_id_changed, audio_changed, backend_changed), settings) = self
            .mutate(
                |settings| {
                    let client_id_changed = patch
                        .spotify_client_id
                        .as_ref()
                        .is_some_and(|id| *id != settings.spotify_client_id);
                    let previous_backend = settings.playback_backend;
                    let audio = |s: &Settings| {
                        (
                            s.streaming_bitrate,
                            s.normalize_volume,
                            s.gapless,
                            s.audio_cache_gb,
                        )
                    };
                    let previous_audio = audio(settings);
                    patch.apply(settings);
                    if settings.lastfm_scrobbling {
                        if let Some(username) = lastfm_username {
                            reconcile_lastfm_scrobbling_profile(settings, username, now());
                        }
                    }
                    Ok((
                        client_id_changed,
                        previous_audio != audio(settings),
                        previous_backend != settings.playback_backend,
                    ))
                },
                committed,
            )
            .await?;
        Ok(SettingsCommit {
            client_id_changed,
            audio_changed,
            backend_changed,
            settings,
        })
    }
}

impl<S: SettingsStore, P: WritePolicy> SettingsTransaction<S, P> {
    pub(crate) async fn mutate<T>(
        self,
        update: impl FnOnce(&mut Settings) -> Result<T, UserMessage>,
        committed: impl FnOnce(&Settings, &Settings) -> Result<(), String>,
    ) -> Result<(T, Arc<Settings>), UserMessage> {
        let previous = self.session.shared();
        let transaction = self;
        let mut next = previous.as_ref().clone();
        let value = update(&mut next)?;
        next.normalize();
        next.validate()?;
        if next == *previous {
            return Ok((value, previous));
        }
        // The job owns the gate through publication even if its caller is
        // cancelled. Return it to keep the follow-up in the same transaction.
        let (_transaction, previous, next) = tokio::task::spawn_blocking(move || {
            let next = Arc::new(next);
            transaction.save(&previous, &next)?;
            Ok::<_, UserMessage>((transaction, previous, next))
        })
        .await
        .map_err(|e| e.to_string())??;
        committed(&previous, &next).map_err(|error| {
            format!("Settings were saved, but a follow-up action failed: {error}")
        })?;
        Ok((value, next))
    }

    pub fn snapshot(&self) -> Settings {
        self.session.snapshot()
    }

    /// Install a value already persisted by a multi-file journal.
    pub fn install(&self, next: Settings) {
        self.publish(Arc::new(next));
    }

    pub fn replace(&mut self, mut next: Settings) -> Result<(), UserMessage> {
        next.normalize();
        next.validate()?;
        self.save(&self.session.shared(), &Arc::new(next))
    }

    fn publish(&self, next: Arc<Settings>) {
        *self
            .session
            .0
            .current
            .lock()
            .expect("settings mutex poisoned") = next;
    }

    fn save(&self, previous: &Settings, next: &Arc<Settings>) -> Result<(), UserMessage> {
        let inner = &self.session.0;
        let existed = inner
            .store
            .exists()
            .inspect_err(|_| inner.policy.mark_recovery_required())?;
        if let Err(error) = inner.store.save(next) {
            match inner.store.load() {
                Ok(Some(actual)) if actual == **next => self.publish(Arc::clone(next)),
                Ok(Some(actual)) if actual == *previous => {}
                Ok(None) if !existed => {}
                _ => inner.policy.mark_recovery_required(),
            }
            return Err(MessageCode::ChangeNotSaved.saying(error));
        }
        self.publish(Arc::clone(next));
        Ok(())
    }
}
