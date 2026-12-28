use crate::lastfm::{
    reconciliation::ImportOwnerPhase,
    review::model::{ImportDefaults, ImportPhase, LastFmImportSessionV2},
    service::{start_history, sync, ImportHost},
};
use crate::message::UserMessage;
use std::cell::{Cell, RefCell};

#[derive(Default)]
struct Host {
    events: RefCell<Vec<&'static str>>,
    suspended: Cell<bool>,
    deny: Cell<bool>,
}
impl Host {
    fn record(&self, event: &'static str) {
        self.events.borrow_mut().push(event);
    }
}

struct Claim<'a>(&'a Host);
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.record("release");
    }
}

impl<'a> ImportHost for &'a Host {
    type Guard = Claim<'a>;
    type View = ();
    async fn user(&self) -> Result<String, UserMessage> {
        Ok("user".into())
    }
    async fn view(&self) {
        self.record("view");
    }
    async fn history_cutoff(&self, _: &str) -> Result<u64, UserMessage> {
        Ok(100)
    }
    async fn owner(&self) -> Option<ImportOwnerPhase> {
        self.suspended.get().then(|| {
            let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
            session.phase = ImportPhase::Suspended;
            ImportOwnerPhase::from(&session)
        })
    }
    async fn verify_owner(&self) -> Result<bool, UserMessage> {
        self.record("verify");
        Ok(!self.deny.get())
    }
    async fn open_history(
        &self,
        user: &str,
        cutoff: u64,
        _: Option<ImportDefaults>,
    ) -> Result<(), UserMessage> {
        assert_eq!((user, cutoff), ("user", 100));
        self.record("open");
        Ok(())
    }
    fn claim_history(&self) -> Option<Self::Guard> {
        self.record("claim");
        Some(Claim(self))
    }
    fn claim_sync(&self) -> Option<Self::Guard> {
        self.record("claim");
        Some(Claim(self))
    }
    async fn set_problem(&self, problem: Option<UserMessage>) -> Result<(), UserMessage> {
        self.record(if problem.is_some() {
            "problem"
        } else {
            "clear"
        });
        Ok(())
    }
    async fn apply_pending(&self) -> bool {
        true
    }
    async fn settle(&self) {
        self.record("settle");
    }
    async fn identity_missing(&self) -> bool {
        true
    }
    fn connected(&self) -> Result<bool, UserMessage> {
        Ok(!self.deny.get())
    }
    async fn recover_identity(&self) -> Result<(), UserMessage> {
        self.record("recover");
        Ok(())
    }
    async fn reconcile(&self, user: &str) -> Result<(), UserMessage> {
        assert_eq!(user, "user");
        self.record("sync");
        Ok(())
    }
}

#[tokio::test]
async fn preflight_and_errors_finish_before_releasing_the_sync_slot() {
    let host = &Host::default();
    for deny in [false, true] {
        host.deny.set(deny);
        let result = sync(&host, || host.record("apply"), || host.record("changed")).await;
        assert_eq!(result.is_err(), deny);
        let mut expected = vec!["claim", "changed", "clear", "apply", "settle"];
        if deny {
            expected.push("problem");
        } else {
            expected.extend(["recover", "sync", "clear"]);
        }
        expected.extend(["release", "view", "changed"]);
        assert_eq!(host.events.take(), expected);
    }
}

#[tokio::test]
async fn suspended_history_requires_owner_verification_before_spawn() {
    let host = &Host::default();
    host.suspended.set(true);
    for deny in [true, false] {
        host.deny.set(deny);
        start_history(
            &host,
            None,
            |_run, user| {
                assert_eq!(user, "user");
                host.record("spawn");
            },
            || host.record("changed"),
        )
        .await
        .unwrap();
        if deny {
            assert_eq!(host.events.take(), ["verify", "view", "changed"]);
        } else {
            assert_eq!(
                host.events.take(),
                ["verify", "open", "changed", "claim", "spawn", "release"]
            );
        }
    }
}

#[test]
fn background_poll_requires_idle_and_unblocked() {
    use crate::lastfm::service::should_poll;
    assert!(should_poll(false, false));
    assert!(!should_poll(true, false));
    assert!(!should_poll(false, true));
    assert!(!should_poll(true, true));
}
