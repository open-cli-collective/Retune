//! Service-level import coordination shared by interactive and background hosts.
use super::{
    reconciliation::ImportOwnerPhase,
    review::model::{ImportDefaults, ImportPhase},
};
use crate::message::{MessageCode, UserMessage};
use std::future::Future;

pub fn should_poll(syncing: bool, subscription_blocked: bool) -> bool {
    !syncing && !subscription_blocked
}

pub trait ImportHost {
    type Guard;
    type View;
    fn user(&self) -> impl Future<Output = Result<String, UserMessage>>;
    fn view(&self) -> impl Future<Output = Self::View>;
    fn history_cutoff(&self, user: &str) -> impl Future<Output = Result<u64, UserMessage>>;
    fn owner(&self) -> impl Future<Output = Option<ImportOwnerPhase>>;
    fn verify_owner(&self) -> impl Future<Output = Result<bool, UserMessage>>;
    fn open_history(
        &self,
        user: &str,
        cutoff: u64,
        defaults: Option<ImportDefaults>,
    ) -> impl Future<Output = Result<Self::View, UserMessage>>;
    fn claim_history(&self) -> Option<Self::Guard>;
    fn claim_sync(&self) -> Option<Self::Guard>;
    fn set_problem(
        &self,
        problem: Option<UserMessage>,
    ) -> impl Future<Output = Result<(), UserMessage>>;
    fn apply_pending(&self) -> impl Future<Output = bool>;
    fn settle(&self) -> impl Future<Output = ()>;
    fn identity_missing(&self) -> impl Future<Output = bool>;
    fn connected(&self) -> Result<bool, UserMessage>;
    fn recover_identity(&self) -> impl Future<Output = Result<(), UserMessage>>;
    fn reconcile(&self, user: &str) -> impl Future<Output = Result<(), UserMessage>>;
}

pub async fn start_history<H: ImportHost>(
    host: &H,
    defaults: Option<ImportDefaults>,
    spawn: impl FnOnce(H::Guard, String),
    mut changed: impl FnMut(),
) -> Result<H::View, UserMessage> {
    let user = host.user().await?;
    let cutoff = host.history_cutoff(&user).await?;
    if let Some(owner) = host.owner().await {
        if owner.phase == ImportPhase::Suspended
            && owner.requires_spotify_ownership()
            && !host.verify_owner().await?
        {
            let view = host.view().await;
            changed();
            return Ok(view);
        }
    }
    let view = host.open_history(&user, cutoff, defaults).await?;
    changed();
    if let Some(run) = host.claim_history() {
        spawn(run, user);
    }
    Ok(view)
}

pub async fn sync<H: ImportHost>(
    host: &H,
    mut start_apply: impl FnMut(),
    mut changed: impl FnMut(),
) -> Result<H::View, UserMessage> {
    let Some(run) = host.claim_sync() else {
        return Ok(host.view().await);
    };
    changed();
    let result = async {
        host.set_problem(None).await?;
        let user = host.user().await?;
        if host.apply_pending().await {
            start_apply();
        }
        host.settle().await;
        if host.identity_missing().await {
            if !host.connected()? {
                return Err(MessageCode::SpotifyNotConnected.saying(
                    "Connect Spotify, then retry Last.fm sync. Your saved progress is preserved.",
                ));
            }
            host.recover_identity().await?;
        }
        host.reconcile(&user).await?;
        host.set_problem(None).await
    }
    .await;
    if let Err(error) = &result {
        let _ = host.set_problem(Some(error.clone())).await;
    }
    // Keep error publication under the claim and read the final view after release.
    drop(run);
    let view = host.view().await;
    changed();
    result.map(|()| view)
}
