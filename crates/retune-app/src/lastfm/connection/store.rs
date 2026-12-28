use crate::message::{MessageCode, UserMessage};
use std::sync::Arc;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AcceptedScrobbleReceipt, Scrobble, CREDENTIAL_SERVICE, SESSION_ACCOUNT};

pub(super) const SCROBBLE_LEDGER_VERSION: u8 = 2;

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LastFmSession {
    pub(super) username: String,
    pub(super) key: String,
}

pub(super) trait SessionStore: Send + Sync {
    fn load(&self) -> Result<Option<LastFmSession>, UserMessage>;
    fn save(&self, session: &LastFmSession) -> Result<(), UserMessage>;
    fn clear(&self) -> Result<(), UserMessage>;
}

pub(super) struct FileSessionStore {
    path: PathBuf,
}
impl FileSessionStore {
    pub(super) fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            path: dir.as_ref().join("dev-lastfm-session.json"),
        }
    }
}
impl SessionStore for FileSessionStore {
    fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
        read_json(&self.path)
    }
    fn save(&self, session: &LastFmSession) -> Result<(), UserMessage> {
        write_secret_json(&self.path, session)
    }
    fn clear(&self) -> Result<(), UserMessage> {
        remove_file(&self.path)
    }
}

/// The desktop's own folder keeps the original name. Any other folder has its
/// own account, because its scrobbles belong to whoever is connected there.
pub(super) fn session_account(app_data_dir: &Path, desktop: Option<&Path>) -> String {
    let resolved = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let folder = resolved(app_data_dir);
    if desktop.is_some_and(|desktop| resolved(desktop) == folder) {
        return SESSION_ACCOUNT.into();
    }
    let path = folder.as_os_str().as_encoded_bytes();
    let digest = ring::digest::digest(&ring::digest::SHA256, path);
    let id: String = digest.as_ref()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{SESSION_ACCOUNT}-{id}")
}

pub(super) struct KeyringSessionStore {
    entry: keyring::Entry,
}
impl KeyringSessionStore {
    pub(super) fn new(app_data_dir: &Path) -> Result<Self, UserMessage> {
        // The desktop shell keeps its data here on every platform.
        let desktop = dirs::data_dir().map(|dir| dir.join(CREDENTIAL_SERVICE));
        let account = session_account(app_data_dir, desktop.as_deref());
        keyring::Entry::new(CREDENTIAL_SERVICE, &account)
            .map(|entry| Self { entry })
            .map_err(|_| {
                MessageCode::ChangeNotSaved.saying("Last.fm credential storage is unavailable.")
            })
    }
}
impl SessionStore for KeyringSessionStore {
    fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
        match self.entry.get_password() {
            Ok(value) => serde_json::from_str(&value)
                .map(Some)
                .map_err(|_| "Stored Last.fm session is invalid.".into()),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => {
                Err(MessageCode::ChangeNotSaved
                    .saying("Last.fm credential storage is unavailable."))
            }
        }
    }
    fn save(&self, session: &LastFmSession) -> Result<(), UserMessage> {
        let value = serde_json::to_string(session)
            .map_err(|_| "Could not save the Last.fm session.".to_string())?;
        self.entry
            .set_password(&value)
            .map_err(|_| "Could not save the Last.fm session.".into())
    }
    fn clear(&self) -> Result<(), UserMessage> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => {
                Err(MessageCode::ChangeNotSaved.saying("Could not remove the Last.fm session."))
            }
        }
    }
}

pub(super) struct FailedSessionStore;
impl SessionStore for FailedSessionStore {
    fn load(&self) -> Result<Option<LastFmSession>, UserMessage> {
        Err(MessageCode::ChangeNotSaved.saying("Last.fm credential storage is unavailable."))
    }
    fn save(&self, _: &LastFmSession) -> Result<(), UserMessage> {
        Err(MessageCode::ChangeNotSaved.saying("Last.fm credential storage is unavailable."))
    }
    fn clear(&self) -> Result<(), UserMessage> {
        Err(MessageCode::ChangeNotSaved.saying("Last.fm credential storage is unavailable."))
    }
}

#[derive(Clone)]
pub(super) struct PendingTokenStore {
    pub(super) path: PathBuf,
    #[cfg(test)]
    pub(super) clear_blocker: Option<Arc<SaveBlocker>>,
}
impl PendingTokenStore {
    pub(super) fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            path: dir.as_ref().join("lastfm-pending-token.json"),
            #[cfg(test)]
            clear_blocker: None,
        }
    }
    pub(super) fn load(&self) -> Result<Option<String>, UserMessage> {
        read_json(&self.path)
    }
    pub(super) fn save(&self, token: &str) -> Result<(), UserMessage> {
        write_secret_json(&self.path, &token)
    }
    pub(super) fn clear(&self) -> Result<(), UserMessage> {
        #[cfg(test)]
        if let Some(blocker) = &self.clear_blocker {
            blocker.pause();
        }
        remove_file(&self.path)
    }
}

#[cfg(test)]
pub(super) struct SaveBlocker {
    pub(super) entered: std::sync::mpsc::Sender<()>,
    pub(super) release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}
#[cfg(test)]
impl SaveBlocker {
    pub(super) fn pause(&self) {
        let _ = self.entered.send(());
        self.release
            .lock()
            .expect("persistence blocker mutex is not poisoned")
            .recv()
            .expect("persistence blocker release is sent");
    }
}

#[derive(Clone)]
pub(super) struct QueueStore {
    pub(super) path: PathBuf,
    #[cfg(test)]
    pub(super) blocker: Option<Arc<SaveBlocker>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScrobbleLedgerV2 {
    #[serde(default = "scrobble_ledger_version")]
    pub(super) version: u8,
    pub(super) pending: VecDeque<Scrobble>,
    #[serde(default)]
    pub(super) accepted: Arc<Vec<AcceptedScrobbleReceipt>>,
    #[serde(default)]
    pub(super) owner: Option<String>,
}
fn scrobble_ledger_version() -> u8 {
    SCROBBLE_LEDGER_VERSION
}
impl ScrobbleLedgerV2 {
    pub(super) fn empty() -> Self {
        Self {
            version: SCROBBLE_LEDGER_VERSION,
            pending: VecDeque::new(),
            accepted: Arc::default(),
            owner: None,
        }
    }
}

impl QueueStore {
    pub(super) fn new(dir: impl AsRef<Path>) -> Self {
        Self {
            path: dir.as_ref().join("lastfm-scrobbles.json"),
            #[cfg(test)]
            blocker: None,
        }
    }
    pub(super) fn load_ledger_with_migration(
        &self,
    ) -> Result<(ScrobbleLedgerV2, bool), UserMessage> {
        let Some(value) = read_json::<Value>(&self.path)? else {
            return Ok((ScrobbleLedgerV2::empty(), false));
        };
        let (ledger, migrated) = if value.is_array() {
            (
                ScrobbleLedgerV2 {
                    pending: serde_json::from_value(value)
                        .map_err(|_| "Could not read the Last.fm scrobble queue.".to_string())?,
                    ..ScrobbleLedgerV2::empty()
                },
                true,
            )
        } else if value.is_object() {
            (
                serde_json::from_value(value)
                    .map_err(|_| "Could not read the Last.fm scrobble ledger.".to_string())?,
                false,
            )
        } else {
            return Err("Could not read the Last.fm scrobble ledger.".into());
        };
        if ledger.version != SCROBBLE_LEDGER_VERSION {
            return Err("The Last.fm scrobble ledger version is unsupported.".into());
        }
        Ok((ledger, migrated))
    }
    #[cfg(test)]
    pub(super) fn load(&self) -> Result<VecDeque<Scrobble>, UserMessage> {
        Ok(self.load_ledger_with_migration()?.0.pending)
    }
    #[cfg(test)]
    pub(super) fn save(&self, queue: &VecDeque<Scrobble>) -> Result<(), UserMessage> {
        let mut ledger = ScrobbleLedgerV2::empty();
        ledger.pending = queue.clone();
        self.save_ledger(&ledger)
    }
    pub(super) fn save_ledger(&self, ledger: &ScrobbleLedgerV2) -> Result<(), UserMessage> {
        let bytes = serde_json::to_vec(ledger)
            .map_err(|_| "Could not serialize the Last.fm scrobble ledger.".to_string())?;
        crate::durable_file::atomic_write(&self.path, &bytes, None)
            .map_err(|_| "Could not save the Last.fm scrobble ledger.".to_string())?;
        #[cfg(test)]
        if let Some(blocker) = &self.blocker {
            blocker.pause();
        }
        Ok(())
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, UserMessage> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| format!("Could not read {}.", path.display()).into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(format!("Could not read {}.", path.display()).into()),
    }
}
fn write_secret_json<T: Serialize>(path: &Path, value: &T) -> Result<(), UserMessage> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| "Could not serialize a Last.fm credential.".to_string())?;
    crate::durable_file::atomic_write(path, &bytes, Some(0o600))
        .map_err(|_| "Could not save the Last.fm credential.".into())
}
fn remove_file(path: &Path) -> Result<(), UserMessage> {
    crate::durable_file::durable_remove(path)
        .map_err(|_| "Could not remove a Last.fm local store.".into())
}
