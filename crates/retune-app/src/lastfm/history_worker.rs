//! History worker policy. The host supplies session leases and account-bound I/O.
use super::{
    reconciliation::ImportOwnerPhase,
    review::model::{ImportPhase, LastFmImportSessionV2},
};
use crate::message::{MessageCode, UserMessage};
use std::{future::Future, ops::Deref};

pub enum HistoryResume {
    Idle,
    Suspend,
    Run(String),
}

pub async fn resume_history(
    owner: Option<ImportOwnerPhase>,
    identity: impl Future<Output = Result<String, UserMessage>>,
) -> HistoryResume {
    let Some(owner) = owner else {
        return HistoryResume::Idle;
    };
    match owner.phase {
        ImportPhase::Downloading => HistoryResume::Run(owner.lastfm_username),
        ImportPhase::Aggregating => {
            // An unavailable identity is not a different one.
            match identity.await {
                Ok(connected) if connected != owner.lastfm_username => HistoryResume::Suspend,
                _ => HistoryResume::Run(owner.lastfm_username),
            }
        }
        _ => HistoryResume::Idle,
    }
}

use super::{
    download::PageSource,
    history::{HistoryCheckpoint, ParsedRecentTracksPage},
    page_window::{fetch_window, FetchFailure, SourcePageFetchResult, WindowFailure},
    review::model::RetryableError,
};
use std::sync::Arc;

/// Hosts supply durable mutations and page storage. A page write must finish
/// before its cursor is acknowledged, even when a worker is cancelled.
pub trait HistoryHost: Sync {
    type Snapshot: Deref<Target = LastFmImportSessionV2> + Send;
    fn snapshot(&self) -> impl Future<Output = Result<Option<Self::Snapshot>, UserMessage>> + Send;
    fn update(
        &self,
        edit: impl FnOnce(&mut LastFmImportSessionV2) -> Result<(), UserMessage> + Send,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
    fn cache(
        &self,
        before: Self::Snapshot,
        total: u32,
        parsed: ParsedRecentTracksPage,
    ) -> impl Future<Output = Result<(), UserMessage>> + Send;
}

/// Bind page responses and errors to the snapshot that issued the request.
pub struct HistoryDownload<'a, H> {
    host: &'a H,
    user: Arc<str>,
    spotify_account_id: Option<String>,
    cache_id: String,
    cutoff: u64,
}
impl<'a, H: HistoryHost> HistoryDownload<'a, H> {
    pub fn new(host: &'a H, session: &LastFmImportSessionV2) -> Self {
        Self {
            host,
            user: session.lastfm_username.as_str().into(),
            spotify_account_id: session.spotify_account_id.clone(),
            cache_id: session.cache_id.clone(),
            cutoff: session.history_to,
        }
    }
    fn check(&self, s: &LastFmImportSessionV2) -> Result<(), UserMessage> {
        if s.cache_id != self.cache_id
            || s.lastfm_username != self.user.as_ref()
            || s.spotify_account_id != self.spotify_account_id
            || s.history_to != self.cutoff
        {
            return Err("Last.fm history snapshot changed during download.".into());
        }
        Ok(())
    }
    async fn edit(
        &self,
        phase: ImportPhase,
        change: impl FnOnce(&mut LastFmImportSessionV2) -> Result<(), UserMessage> + Send,
    ) -> Result<(), UserMessage> {
        self.host
            .update(|s| {
                self.check(s)?;
                if s.phase != phase {
                    return Err(MessageCode::ImportNotActive
                        .saying("Last.fm history download is no longer active."));
                }
                change(s)
            })
            .await
    }
    pub async fn checkpoint(
        &self,
        page: u32,
        mut parsed: ParsedRecentTracksPage,
    ) -> Result<(), UserMessage> {
        let before = self
            .host
            .snapshot()
            .await?
            .ok_or(MessageCode::ImportNotActive)?;
        self.check(&before)?;
        let Some(checkpoint) = HistoryCheckpoint::prepare(&before, page, &mut parsed)? else {
            return Ok(());
        };
        self.host
            .cache(before, checkpoint.total_pages(), parsed)
            .await?;
        self.edit(ImportPhase::Downloading, |s| checkpoint.acknowledge(s))
            .await
    }
    async fn suspend(&self) -> Result<(), UserMessage> {
        self.edit(ImportPhase::Downloading, |s| {
            s.suspend_for_account_change();
            Ok(())
        })
        .await
    }
    async fn failure(&self, failure: FetchFailure) -> Result<SourceWindowOutcome, UserMessage> {
        match failure {
            FetchFailure::Permanent(message) => Err(message),
            FetchFailure::AccountMismatch(_) => {
                self.suspend().await?;
                Ok(SourceWindowOutcome::Suspended)
            }
            FetchFailure::Retryable(message) => {
                self.edit(ImportPhase::Downloading, |s| {
                    let attempt = s
                        .retryable_error
                        .as_ref()
                        .filter(|e| e.retryable)
                        .map_or(1, |e| e.attempt.saturating_add(1));
                    s.retryable_error = Some(RetryableError {
                        message: message.message,
                        attempt,
                        retryable: true,
                    });
                    Ok(())
                })
                .await?;
                Ok(SourceWindowOutcome::Retryable)
            }
        }
    }
    pub async fn window<F, Fut>(
        &self,
        page: u32,
        total: u32,
        fetch: F,
    ) -> Result<SourceWindowOutcome, UserMessage>
    where
        F: Fn(u32) -> Fut + Clone + Send + 'static,
        Fut: Future<Output = SourcePageFetchResult> + Send + 'static,
    {
        match fetch_window(page, total, fetch, |n, parsed| self.checkpoint(n, parsed)).await {
            Ok(pages) => Ok(SourceWindowOutcome::Complete(pages)),
            Err(WindowFailure::Checkpoint(error)) => Err(error),
            Err(WindowFailure::Fetch(failure)) => self.failure(failure).await,
        }
    }
    async fn probe(&self, source: &impl PageSource) -> Result<SourceWindowOutcome, UserMessage> {
        let parsed = match source.fetch(&self.user, 1, 0, self.cutoff).await {
            Ok(parsed) => parsed,
            Err(error) => return self.failure(error).await,
        };
        let total = parsed
            .total_pages
            .ok_or("Last.fm metadata did not include a total page count.")?;
        if (total > 0 && parsed.page != 1) || (total == 0 && !parsed.tracks.is_empty()) {
            return Err("Last.fm history probe has inconsistent page metadata.".into());
        }
        self.edit(ImportPhase::Downloading, |s| {
            s.record_history_metadata(total, parsed.total.unwrap_or_default())
        })
        .await?;
        // Persist metadata first so a crash during the cache write leaves a
        // valid cursor. With one page the probe is already the whole window.
        if total == 1 {
            self.checkpoint(1, parsed).await?;
            return Ok(SourceWindowOutcome::Complete(vec![1]));
        }
        Ok(SourceWindowOutcome::Complete(Vec::new()))
    }
    // Return the exact leased snapshot once. A completed or failed
    // aggregation must never loop into a replacement download.
    async fn download<F: Future<Output = ()>>(
        &self,
        first: H::Snapshot,
        source: &impl PageSource,
        changed: &mut impl FnMut() -> F,
    ) -> Result<Option<H::Snapshot>, UserMessage> {
        let mut first = Some(first);
        loop {
            let session = match first.take() {
                Some(s) => s,
                None => match self.host.snapshot().await? {
                    Some(s) => s,
                    None => break,
                },
            };
            self.check(&session)?;
            let outcome = match session.phase {
                ImportPhase::Downloading => match source_runner_step(&session) {
                    SourceRunnerStep::Probe => self.probe(source).await?,
                    SourceRunnerStep::Page(page) => {
                        let total = session.total_pages.ok_or("Missing history metadata.")?;
                        let user = self.user.clone();
                        let source = source.clone();
                        let cutoff = self.cutoff;
                        self.window(page, total, move |page| {
                            let user = user.clone();
                            let source = source.clone();
                            async move { source.fetch(&user, page, 0, cutoff).await }
                        })
                        .await?
                    }
                    SourceRunnerStep::Aggregate => {
                        return Err(
                            "Last.fm download has no remaining page but is not aggregating.".into(),
                        )
                    }
                },
                ImportPhase::Aggregating => return Ok(Some(session)),
                _ => break,
            };
            if outcome == SourceWindowOutcome::Suspended {
                break;
            }
            changed().await;
            if outcome == SourceWindowOutcome::Retryable {
                source.wait(&self.user).await?;
            }
        }
        Ok(None)
    }
}

pub async fn drive_history<
    H: HistoryHost,
    F: Future<Output = ()>,
    A: Future<Output = Result<(), UserMessage>>,
>(
    host: &H,
    source: &impl PageSource,
    username: &str,
    aggregate: impl FnOnce(H::Snapshot) -> A,
    mut changed: impl FnMut() -> F,
) -> Result<(), UserMessage> {
    let result = async {
        let Some(session) = host.snapshot().await? else {
            return Ok(());
        };
        let job = HistoryDownload::new(host, &session);
        if username != job.user.as_ref() {
            return Err(MessageCode::ImportAccountMismatch
                .saying("Last.fm history runner belongs to another account."));
        }
        let (phase, result) = match job.download(session, source, &mut changed).await {
            Ok(Some(ready)) => (ImportPhase::Aggregating, aggregate(ready).await),
            Ok(None) => return Ok(()),
            Err(error) => (ImportPhase::Downloading, Err(error)),
        };
        if let Err(message) = result {
            job.edit(phase, |s| {
                s.retryable_error = Some(RetryableError {
                    message: message.message,
                    attempt: 0,
                    retryable: false,
                });
                Ok(())
            })
            .await?;
        }
        Ok(())
    }
    .await;
    changed().await;
    result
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
