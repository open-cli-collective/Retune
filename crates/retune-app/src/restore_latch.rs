use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(test, feature = "test-support"))]
use std::sync::{Arc, Barrier, Mutex};

const RECOVERY_REQUIRED: &str =
    "Restore recovery is required before changes can be saved. Restart Retune to recover.";

#[derive(Default)]
pub struct RestoreMutationState {
    recovery_required: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    after_wait: Mutex<Option<Arc<AfterWaitHook>>>,
}

#[cfg(any(test, feature = "test-support"))]
pub struct AfterWaitHook {
    reached: Barrier,
    release: Barrier,
}

impl RestoreMutationState {
    pub fn ensure_allowed(&self) -> Result<(), String> {
        if self.recovery_required.load(Ordering::Acquire) {
            Err(RECOVERY_REQUIRED.into())
        } else {
            Ok(())
        }
    }

    pub fn mark_recovery_required(&self) {
        self.recovery_required.store(true, Ordering::Release);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn arm_after_wait(&self) -> Arc<AfterWaitHook> {
        let hook = Arc::new(AfterWaitHook {
            reached: Barrier::new(2),
            release: Barrier::new(2),
        });
        *self.after_wait.lock().unwrap() = Some(Arc::clone(&hook));
        hook
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn after_wait(&self) {
        if let Some(hook) = self.after_wait.lock().unwrap().take() {
            hook.reached.wait();
            hook.release.wait();
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl AfterWaitHook {
    pub fn wait_until_reached(&self) {
        self.reached.wait();
    }

    pub fn release(&self) {
        self.release.wait();
    }
}

impl crate::persistence::WritePolicy for RestoreMutationState {
    fn ensure_allowed(&self) -> Result<(), String> {
        #[cfg(any(test, feature = "test-support"))]
        self.after_wait();
        self.ensure_allowed()
    }

    fn mark_recovery_required(&self) {
        self.mark_recovery_required();
    }
}
