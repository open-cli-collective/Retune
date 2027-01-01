//! Exclusive importer runners and durable review queue dispatch.
use super::review::{model::*, ApplyWork};
use crate::message::UserMessage;
use std::{
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Weak,
    },
};

pub trait RunnerOwner {
    fn runner_released(&self);
    fn import_work(&self) -> &super::work::ImportWork;
}

/// Dropping the task (including cancellation or unwind) releases the slot
/// before the host checks whether it can park the session.
pub struct RunnerGuard<H: RunnerOwner> {
    running: Arc<AtomicBool>,
    owner: Weak<H>,
    _lease: Option<super::work::Lease>,
}

impl<H: RunnerOwner> RunnerGuard<H> {
    pub fn claim(running: &Arc<AtomicBool>, owner: &Weak<H>) -> Option<Self> {
        let lease = owner.upgrade().map(|host| host.import_work().lease());
        (!running.swap(true, Ordering::AcqRel)).then(|| Self {
            running: running.clone(),
            owner: owner.clone(),
            _lease: lease,
        })
    }
}

impl<H: RunnerOwner> Drop for RunnerGuard<H> {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        if let Some(owner) = self.owner.upgrade() {
            owner.runner_released();
        }
    }
}

pub trait ApplyHost: RunnerOwner + Sync {
    fn work(&self) -> impl Future<Output = Option<ApplyWork>> + Send;
    fn plan_bulk(&self) -> impl Future<Output = Result<bool, UserMessage>> + Send;
    fn claim(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<ReviewApplyJob>, UserMessage>> + Send;
    fn fail(
        &self,
        id: &str,
        error: ApplyFailure,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
    fn page(&self, plan: &ApplyPlan) -> impl Future<Output = u32> + Send;
    fn pending(&self) -> impl Future<Output = bool> + Send;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Handoff {
    Idle,
    Restart,
}

/// An enqueue racing the final empty observation must see either an open
/// slot or a worker that will recheck its queue. Never spin on storage errors.
pub async fn drain_apply<
    H: ApplyHost,
    F: Future<Output = (ReviewApplyJob, Result<(), ApplyFailure>)>,
>(
    host: &H,
    run: RunnerGuard<H>,
    mut execute: impl FnMut(ReviewApplyJob) -> F,
    mut notify: impl FnMut(ImportApplyFinished),
) -> Result<Handoff, UserMessage> {
    while let Some(work) = host.work().await {
        let Some(id) = work.job_id else {
            if work.bulk && host.plan_bulk().await? {
                continue;
            }
            break;
        };
        let Some(job) = host.claim(&id).await? else {
            continue;
        };
        let (job, result) = execute(job).await;
        match result {
            Ok(()) => notify(ImportApplyFinished::Succeeded {
                batch_id: host.page(&job.plan).await,
            }),
            Err(failure) => {
                let saved = host.fail(&job.id, failure.clone()).await;
                if !job.automatic {
                    notify(apply_failure_event(host.page(&job.plan).await, &failure));
                }
                saved?;
                break;
            }
        }
    }
    drop(run);
    Ok(if host.pending().await {
        Handoff::Restart
    } else {
        Handoff::Idle
    })
}
pub fn apply_failure_event(batch_id: u32, failure: &ApplyFailure) -> ImportApplyFinished {
    ImportApplyFinished::Failed {
        batch_id,
        problem: (*failure.message).clone(),
    }
}
