//! State transitions for the durable FIFO. The host commits each successful mutation.
use super::*;
use crate::message::{MessageCode, UserMessage};

pub struct ReviewJobs<'a> {
    pub apply_queue: &'a mut Vec<ReviewApplyJob>,
    pub accept_all: &'a mut Option<AcceptAllCursor>,
}
fn affected_sources(plan: &ApplyPlan) -> impl Iterator<Item = &str> {
    plan.batch_source_ids
        .iter()
        .chain(&plan.committed_ids)
        .map(String::as_str)
}

/// Even a split, currently unresolvable job still owns each of its frozen rows.
pub fn check_unfrozen_batches(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    pages: &[u32],
) -> Result<(), UserMessage> {
    if jobs.is_empty() {
        return Ok(());
    }
    let selected = pages.iter().copied().collect::<BTreeSet<_>>();
    let batches = review_batches_for_read(session);
    let sources = batches
        .iter()
        .filter(|batch| selected.contains(&batch.page))
        .flat_map(|batch| batch.source_ids.iter().map(String::as_str))
        .collect::<HashSet<_>>();
    if jobs.iter().any(|job| {
        job.plan.session_id == session.cache_id
            && affected_sources(&job.plan).any(|id| sources.contains(id))
    }) {
        return Err(MessageCode::ImportBatchBusy
            .saying("A selected Last.fm batch has pending or failed apply work."));
    }
    Ok(())
}

/// Only clone a cursor when the worker can actually plan the next batch.
#[derive(Debug, PartialEq, Eq)]
pub enum BulkStep {
    Stop,
    DrainQueue,
    Plan(AcceptAllCursor),
}

pub fn next_bulk_step(jobs: &[ReviewApplyJob], cursor: Option<&AcceptAllCursor>) -> BulkStep {
    let Some(cursor) = cursor else {
        return BulkStep::Stop;
    };
    if next_job(jobs).is_some() {
        BulkStep::DrainQueue
    } else {
        BulkStep::Plan(cursor.clone())
    }
}

/// A failed job waits for its own retry and never holds up the others.
pub fn next_job(jobs: &[ReviewApplyJob]) -> Option<&ReviewApplyJob> {
    jobs.iter().find(|job| job.status != ApplyJobStatus::Failed)
}

/// A worker needs only the identifier until it claims a frozen plan.
pub struct ApplyWork {
    pub job_id: Option<String>,
    pub bulk: bool,
}
impl ApplyWork {
    pub fn read(jobs: &[ReviewApplyJob], bulk: bool) -> Self {
        Self {
            job_id: next_job(jobs).map(|j| j.id.clone()),
            bulk,
        }
    }
}

pub fn work_pending(jobs: &[ReviewApplyJob], bulk: bool) -> bool {
    bulk || next_job(jobs).is_some()
}

#[derive(Clone)]
pub struct RetryPlan {
    pub original: ApplyPlan,
    updates: Vec<HistoryUpdate>,
    selected_only: bool,
    automatic: bool,
}
impl RetryPlan {
    pub(super) fn new(
        session: &LastFmImportSessionV2,
        jobs: &[ReviewApplyJob],
        job: &ReviewApplyJob,
        selected_only: bool,
    ) -> Self {
        Self {
            original: job.plan.clone(),
            updates: plans::retry_updates(session, jobs, job),
            selected_only,
            automatic: false,
        }
    }
}

/// Accepted batches finish on their own once whatever stopped them clears.
pub fn due_retries(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    now: u64,
) -> Vec<RetryPlan> {
    jobs.iter()
        .filter(|job| retry_due(job, now))
        .filter_map(|job| {
            let (_, selected_only) = plans::failed_scope(session, job)?;
            Some(RetryPlan {
                automatic: true,
                ..RetryPlan::new(session, jobs, job, selected_only)
            })
        })
        .collect()
}

pub fn retry_due(job: &ReviewApplyJob, now: u64) -> bool {
    job.status == ApplyJobStatus::Failed && job.retry_at.is_none_or(|retry_at| retry_at <= now)
}

/// 5, 10, 20, 40, then every 60 minutes.
fn retry_delay(attempt: u32) -> u64 {
    (300 << attempt.saturating_sub(1).min(4)).min(3_600)
}

pub fn retry_plan(
    session: &LastFmImportSessionV2,
    jobs: &[ReviewApplyJob],
    session_id: &str,
    batch_id: u32,
    lastfm_username: &str,
    spotify_account_id: &str,
) -> Result<RetryPlan, UserMessage> {
    let (job, selected_only) = jobs
        .iter()
        .find_map(|job| {
            let (page, selected_only) = plans::failed_scope(session, job)?;
            (page == batch_id && session.cache_id == session_id).then_some((job, selected_only))
        })
        .ok_or_else(|| {
            MessageCode::ImportBatchBusy
                .saying("This Last.fm apply batch is not failed and retryable.")
        })?;
    let plan = &job.plan;
    if plan.lastfm_username != lastfm_username
        || plan.spotify_account_id != spotify_account_id
        || session.lastfm_username != lastfm_username
        || session
            .spotify_account_id
            .as_deref()
            .is_some_and(|id| id != spotify_account_id)
    {
        return Err(MessageCode::ImportAccountMismatch
            .saying("The failed Last.fm apply batch belongs to another account."));
    }
    Ok(RetryPlan::new(session, jobs, job, selected_only))
}

impl ReviewJobs<'_> {
    /// A concurrent worker can finish while the host waits for the writer.
    /// Never recreate a vanished retry at the upstream stage.
    pub fn resume_failed(&mut self, retry: &RetryPlan) -> Result<(), UserMessage> {
        self.resume(
            &retry.original,
            None,
            retry.selected_only,
            Some(&retry.updates),
        )?;
        if let Some(job) = self.apply_queue.last_mut() {
            job.automatic = retry.automatic;
        }
        Ok(())
    }

    fn resume(
        &mut self,
        plan: &ApplyPlan,
        bulk_index: Option<usize>,
        selected_only: bool,
        updates: Option<&[HistoryUpdate]>,
    ) -> Result<(), UserMessage> {
        let Some(index) = self
            .apply_queue
            .iter()
            .position(|job| job.status == ApplyJobStatus::Failed && job.plan == *plan)
        else {
            return Err(MessageCode::ImportBatchBusy
                .saying("This Last.fm apply batch is not failed and retryable."));
        };
        // Play counts are totals. Batches queued since the failure left this
        // one out of theirs, so its own total has to be written after them.
        let mut job = self.apply_queue.remove(index);
        if let Some(updates) = updates {
            job.plan.updates = updates.to_vec();
        }
        if let Some(index) = job.bulk_index {
            self.accept_all.get_or_insert_with(|| AcceptAllCursor {
                session_id: plan.session_id.clone(),
                lastfm_username: plan.lastfm_username.clone(),
                spotify_account_id: plan.spotify_account_id.clone(),
                next_batch_index: index,
            });
        }
        if selected_only {
            job.plan.archive_batch = false;
            job.plan.archive_remainder = false;
        }
        job.bulk_index = job.bulk_index.or(bulk_index);
        job.status = ApplyJobStatus::Queued;
        job.error = None;
        job.error_code = None;
        job.retry_at = None;
        job.automatic = false;
        self.apply_queue.push(job);
        Ok(())
    }

    /// Publish a bulk step atomically with its cursor. A skipped target
    /// advances the cursor without a job. End of input clears the cursor.
    pub fn publish_bulk_step(
        &mut self,
        cursor: &AcceptAllCursor,
        step: Option<(usize, Option<ApplyPlan>)>,
    ) -> Result<bool, UserMessage> {
        if self.accept_all.as_ref() != Some(cursor) {
            return Err(MessageCode::ImportReviewChanged
                .saying("Accept All changed before its next batch was queued."));
        }
        if next_job(self.apply_queue).is_some() {
            return Ok(true);
        }
        let Some((index, plan)) = step else {
            *self.accept_all = None;
            return Ok(false);
        };
        if index < cursor.next_batch_index {
            return Err("Accept All cannot move backwards.".into());
        }
        let queued = plan.is_some();
        if let Some(plan) = plan {
            if plan.session_id != cursor.session_id
                || plan.spotify_account_id != cursor.spotify_account_id
                || plan.lastfm_username != cursor.lastfm_username
            {
                return Err(MessageCode::ImportReviewChanged
                    .saying("The Last.fm review changed while Accept All was queued."));
            }
            self.enqueue(plan, Some(index))?;
        }
        self.accept_all
            .as_mut()
            .expect("cursor was verified")
            .next_batch_index = index.saturating_add(1);
        Ok(queued)
    }

    pub fn enqueue(
        &mut self,
        plan: ApplyPlan,
        bulk_index: Option<usize>,
    ) -> Result<(), UserMessage> {
        // The persisted worker ID is an opaque checkpoint handle. Rows identify the work.
        let sources = std::cell::OnceCell::new();
        if let Some(existing) = self.apply_queue.iter().find(|job| {
            job.plan.session_id == plan.session_id
                && (job.plan == plan
                    || affected_sources(&job.plan).any(|id| {
                        sources
                            .get_or_init(|| affected_sources(&plan).collect::<HashSet<_>>())
                            .contains(id)
                    }))
        }) {
            if existing.status != ApplyJobStatus::Failed {
                return Err(MessageCode::ImportBatchBusy.into());
            }
            if existing.plan != plan {
                return Err(MessageCode::ImportChoicesFrozen.into());
            }
            return self.resume(&plan, bulk_index, false, None);
        }
        if self.accept_all.is_some() && bulk_index.is_none() {
            return Err(MessageCode::ImportAcceptAllRunning.into());
        }
        let base = format!("{}:{}", plan.session_id, plan.batch_id);
        let mut job_id = base.clone();
        let mut suffix = 1;
        while self.apply_queue.iter().any(|job| job.id == job_id) {
            job_id = format!("{base}:{suffix}");
            suffix += 1;
        }
        self.apply_queue.push(ReviewApplyJob {
            id: job_id,
            plan,
            status: ApplyJobStatus::Queued,
            stage: ApplyJobStage::Upstream,
            attempt: 0,
            error: None,
            error_code: None,
            retry_at: None,
            bulk_index,
            automatic: false,
        });
        Ok(())
    }
    pub fn claim(&mut self, id: &str) -> Option<ReviewApplyJob> {
        let job = self.apply_queue.iter_mut().find(|job| job.id == id)?;
        if !matches!(job.status, ApplyJobStatus::Queued | ApplyJobStatus::Running) {
            return None;
        }
        job.status = ApplyJobStatus::Running;
        job.attempt = job.attempt.saturating_add(1);
        job.error = None;
        job.error_code = None;
        job.retry_at = None;
        Some(job.clone())
    }
    pub fn checkpoint(&mut self, id: &str, stage: ApplyJobStage) -> Result<(), UserMessage> {
        let Some(job) = self.apply_queue.iter_mut().find(|job| job.id == id) else {
            return Err("Last.fm apply job disappeared before its stage checkpoint.".into());
        };
        if job.status != ApplyJobStatus::Running {
            return Err("Last.fm apply job is no longer running.".into());
        }
        job.stage = stage;
        Ok(())
    }
    pub fn fail(
        &mut self,
        id: &str,
        message: UserMessage,
        code: ApplyFailureCode,
        retry_at: Option<u64>,
        now: u64,
    ) {
        let bulk_job = self
            .apply_queue
            .iter()
            .find(|job| job.id == id)
            .filter(|job| job.bulk_index.is_some())
            .map(|job| job.plan.session_id.clone());
        if let Some(job) = self.apply_queue.iter_mut().find(|job| job.id == id) {
            job.status = ApplyJobStatus::Failed;
            job.error = Some(message);
            job.error_code = Some(code);
            job.retry_at = retry_at.or(Some(now + retry_delay(job.attempt)));
        }
        if self
            .accept_all
            .as_ref()
            .is_some_and(|cursor| bulk_job.as_deref() == Some(cursor.session_id.as_str()))
        {
            // Park the bulk cursor with the frozen failed job. This makes the
            // failed batch visible and retryable after a restart; a successful
            // retry restores the cursor from its persisted bulk index.
            *self.accept_all = None;
        }
    }
    pub fn remove(&mut self, id: &str) -> Option<ReviewApplyJob> {
        let index = self.apply_queue.iter().position(|job| job.id == id);
        let index = index?;
        let job = self.apply_queue.remove(index);
        if let Some(bulk_index) = job.bulk_index {
            if let Some(cursor) = self.accept_all.as_mut() {
                if cursor.session_id == job.plan.session_id && cursor.next_batch_index <= bulk_index
                {
                    cursor.next_batch_index = bulk_index.saturating_add(1);
                }
            }
        }
        Some(job)
    }
}
/// A failed final checkpoint can outlive a successful decision. Only retire
/// displaced, fully accounted-for jobs. Earlier effects must never be replayed.
pub fn retire_displaced_decisions(
    session: &LastFmImportSessionV2,
    jobs: &mut Vec<ReviewApplyJob>,
    bulk: bool,
    username: Option<&str>,
    account: Option<&str>,
) -> bool {
    if !review_phase_allowed(session.phase) || bulk {
        return false;
    }
    let before = jobs.len();
    jobs.retain(|job| {
        let plan = &job.plan;
        if job.status != ApplyJobStatus::Failed
            || job.stage != ApplyJobStage::Decision
            || job.bulk_index.is_some()
            || plan.session_id != session.cache_id
            || session.lastfm_username != plan.lastfm_username
            || session.spotify_account_id.as_deref() != Some(plan.spotify_account_id.as_str())
            || username.is_some_and(|name| name != plan.lastfm_username)
            || account.is_some_and(|id| id != plan.spotify_account_id)
            || !plan.committed_ids.iter().all(|id| {
                session
                    .decisions
                    .get(id)
                    .is_some_and(|d| d.status == RowStatus::Done)
            })
        {
            return true;
        }
        let Some(batch) = decision_batch(session, plan) else {
            return true;
        };
        batch.page == plan.batch_id
            || batch.source_ids.len() != plan.committed_ids.len()
            || (plan.archive_remainder
                && !batch
                    .source_ids
                    .iter()
                    .all(|id| session.archived_source_ids.contains(id)))
    });
    jobs.len() != before
}

/// Execute a claimed job from its durable stage. The host must commit each
/// checkpoint before returning success. None retires the completed decision.
pub async fn run_claimed_job<'a, E, Effect, Commit>(
    job: &'a ReviewApplyJob,
    mut effect: impl FnMut(ApplyJobStage, &'a ApplyPlan) -> Effect,
    mut commit: impl FnMut(&'a str, Option<ApplyJobStage>) -> Commit,
) -> Result<(), E>
where
    Effect: std::future::Future<Output = Result<(), E>>,
    Commit: std::future::Future<Output = Result<(), E>>,
    E: From<String>,
{
    if job.status != ApplyJobStatus::Running || job.plan.session_id.is_empty() {
        return Err(
            String::from("Last.fm apply requires a claimed job with a session identity.").into(),
        );
    }
    use ApplyJobStage::*;
    for (stage, next) in [
        (Upstream, Some(Local)),
        (Local, Some(Mappings)),
        (Mappings, Some(Decision)),
        (Decision, None),
    ] {
        if stage >= job.stage {
            effect(stage, &job.plan).await?;
            commit(&job.id, next).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skipped_bulk_step_advances_once_and_rejects_an_old_finish() {
        let start = AcceptAllCursor {
            session_id: "session".into(),
            lastfm_username: "user".into(),
            spotify_account_id: "account".into(),
            next_batch_index: 3,
        };
        assert_eq!(next_bulk_step(&[], None), BulkStep::Stop);
        assert_eq!(
            next_bulk_step(&[], Some(&start)),
            BulkStep::Plan(start.clone())
        );
        let mut cursor = Some(start.clone());
        let mut queue = Vec::new();
        let mut jobs = ReviewJobs {
            apply_queue: &mut queue,
            accept_all: &mut cursor,
        };
        assert!(jobs.publish_bulk_step(&start, Some((2, None))).is_err());
        assert!(!jobs.publish_bulk_step(&start, Some((8, None))).unwrap());
        assert!(jobs.publish_bulk_step(&start, None).is_err());
        let current = jobs.accept_all.clone().unwrap();
        assert_eq!(current.next_batch_index, 9);
        assert!(!jobs.publish_bulk_step(&current, None).unwrap());
        assert!(cursor.is_none() && queue.is_empty());
    }
}
