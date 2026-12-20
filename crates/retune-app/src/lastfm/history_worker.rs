//! History worker policy. The host supplies session leases and account-bound I/O.
use super::{
    reconciliation::ImportOwnerPhase,
    review::model::{ImportPhase, LastFmImportSessionV2},
};
use std::{future::Future, ops::Deref};

pub enum HistoryResume {
    Idle,
    Suspend,
    Run(String),
}

pub async fn resume_history(
    owner: Option<ImportOwnerPhase>,
    identity: impl Future<Output = Result<String, String>>,
) -> HistoryResume {
    let Some(owner) = owner else {
        return HistoryResume::Idle;
    };
    match owner.phase {
        ImportPhase::Downloading => HistoryResume::Run(owner.lastfm_username),
        ImportPhase::Aggregating => {
            if identity.await.ok().as_ref() == Some(&owner.lastfm_username) {
                HistoryResume::Run(owner.lastfm_username)
            } else {
                HistoryResume::Suspend
            }
        }
        _ => HistoryResume::Idle,
    }
}

pub trait HistoryHost {
    type Snapshot: Deref<Target = LastFmImportSessionV2> + Send;
    fn snapshot(&self) -> impl Future<Output = Result<Option<Self::Snapshot>, String>> + Send;
    fn probe(&self, cutoff: u64) -> impl Future<Output = Result<(), String>> + Send;
    fn download(
        &self,
        page: u32,
        total: u32,
        cutoff: u64,
    ) -> impl Future<Output = Result<SourceWindowOutcome, String>> + Send;
    fn wait_retry(&self) -> impl Future<Output = Result<(), String>> + Send;
    fn aggregate(&self) -> impl Future<Output = Result<(), String>> + Send;
    fn failed(&self, message: String) -> impl Future<Output = ()> + Send;
}

pub async fn drive_history<F: Future<Output = ()>>(
    host: &impl HistoryHost,
    mut changed: impl FnMut() -> F,
) {
    let result = async {
        while let Some(session) = host.snapshot().await? {
            match session.phase {
                ImportPhase::Downloading => match source_runner_step(&session) {
                    SourceRunnerStep::Probe => host.probe(session.history_to).await?,
                    SourceRunnerStep::Aggregate => host.aggregate().await?,
                    SourceRunnerStep::Page(page) => {
                        let total = session.total_pages.ok_or("Missing history metadata.")?;
                        match host.download(page, total, session.history_to).await? {
                            SourceWindowOutcome::Complete(_) => {}
                            SourceWindowOutcome::Retryable => {
                                changed().await;
                                host.wait_retry().await?;
                                continue;
                            }
                            SourceWindowOutcome::Suspended => break,
                        }
                    }
                },
                ImportPhase::Aggregating => {
                    host.aggregate().await?;
                    continue;
                }
                ImportPhase::Review | ImportPhase::Done | ImportPhase::Suspended => break,
            }
            changed().await;
        }
        Ok::<(), String>(())
    }
    .await;
    if let Err(error) = result {
        host.failed(error).await;
    }
    changed().await;
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceRunnerStep {
    Probe,
    Page(u32),
    Aggregate,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceWindowOutcome {
    Complete(Vec<u32>),
    Retryable,
    Suspended,
}

pub fn source_runner_step(session: &LastFmImportSessionV2) -> SourceRunnerStep {
    if session.total_pages.is_none() {
        SourceRunnerStep::Probe
    } else if session.next_page == 0 {
        SourceRunnerStep::Aggregate
    } else {
        SourceRunnerStep::Page(session.next_page)
    }
}
