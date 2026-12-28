//! Cross-file redo transactions. The caller holds all component gates throughout
//! recovery. Hosts provide durable writes and the component-specific adapters.
use crate::message::{MessageCode, UserMessage};
use serde::{Deserialize, Serialize};
use std::fmt::Display;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change<T> {
    pub before: T,
    pub after: T,
}

impl<T: PartialEq> Change<T> {
    pub fn contains(&self, value: &T) -> bool {
        value == &self.before || value == &self.after
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Applying,
    Complete,
}

pub trait JournalStore {
    type Record: PartialEq;
    type Error: Display;
    const NAME: &'static str;

    fn phase(record: &mut Self::Record) -> &mut Phase;
    fn conflict() -> Self::Error;
    fn load(&self) -> Result<Option<Self::Record>, Self::Error>;
    fn save(&self, record: &Self::Record) -> Result<(), Self::Error>;
    /// Check every affected component against both snapshots before any writes.
    fn validate(&self, record: &Self::Record) -> Result<(), Self::Error>;
    fn replay(&self, record: &Self::Record) -> Result<(), Self::Error>;
    fn cleanup(&self) -> Result<(), Self::Error>;
}

fn cleanup<S: JournalStore>(store: &S) {
    if let Err(error) = store.cleanup() {
        log::warn!("Could not remove completed {} journal: {error}", S::NAME);
    }
}

fn finish<S: JournalStore>(store: &S, mut record: S::Record) -> Result<(), S::Error> {
    if *S::phase(&mut record) == Phase::Applying {
        store.validate(&record)?;
        store.replay(&record)?;
        *S::phase(&mut record) = Phase::Complete;
    }
    // A rename can succeed before its directory sync fails. Reflush even a
    // visible Complete marker, without replaying over newer component values.
    store.save(&record)?;
    cleanup(store);
    Ok(())
}

pub fn recover<S: JournalStore>(store: &S) -> Result<(), S::Error> {
    if let Some(record) = store.load()? {
        finish(store, record)?;
    }
    Ok(())
}

/// Match the intended Applying record and recover that same decoded snapshot.
pub fn recover_exact<S: JournalStore>(
    store: &S,
    expected: &S::Record,
    accept_complete: bool,
) -> Result<bool, S::Error> {
    let Some(mut actual) = store.load()? else {
        return Ok(false);
    };
    let phase = std::mem::replace(S::phase(&mut actual), Phase::Applying);
    if phase == Phase::Complete {
        // Even an identical Complete record can predate a failed begin.
        // Only a transaction that began can have reached its own completion.
        if !accept_complete || actual != *expected {
            return Ok(false);
        }
    } else if actual != *expected {
        return Err(S::conflict());
    }
    *S::phase(&mut actual) = phase;
    finish(store, actual)?;
    Ok(true)
}

/// The caller owns the component gates and publishes the returned snapshots
/// before releasing them. Only an exact match can resolve an uncertain write.
pub fn commit<S: JournalStore>(
    store: &S,
    policy: &impl crate::persistence::WritePolicy,
    mut record: S::Record,
    apply: impl FnOnce(&S::Record) -> Result<(), UserMessage>,
) -> Result<S::Record, UserMessage> {
    policy.ensure_allowed()?;
    *S::phase(&mut record) = Phase::Applying;
    let (began, primary) = match store.save(&record) {
        Err(error) => (false, MessageCode::ChangeNotSaved.saying(error.to_string())),
        Ok(()) => {
            let result = apply(&record).and_then(|()| {
                *S::phase(&mut record) = Phase::Complete;
                store
                    .save(&record)
                    .map_err(|error| MessageCode::ChangeNotSaved.saying(error.to_string()))
            });
            match result {
                Ok(()) => {
                    cleanup(store);
                    return Ok(record);
                }
                Err(error) => (true, error),
            }
        }
    };

    *S::phase(&mut record) = Phase::Applying;
    let reason = match recover_exact(store, &record, began) {
        Ok(true) => {
            log::warn!("{} recovered after a write failure: {primary}", S::NAME);
            *S::phase(&mut record) = Phase::Complete;
            return Ok(record);
        }
        Ok(false) if !began => return Err(primary),
        Ok(false) => "journal missing or unrelated".to_owned(),
        Err(error) => error.to_string(),
    };
    policy.mark_recovery_required();
    Err(MessageCode::RecoveryRequired.saying(format!("{} failed ({primary}) and immediate recovery failed ({reason}). Restart Retune to recover before making more changes.", S::NAME)))
}
