use crate::lastfm::review::{model::*, run_claimed_job, ReviewJobs};
use crate::message::UserMessage;
use std::future::ready;

fn claimed(rows: usize) -> ReviewApplyJob {
    let ids: Vec<_> = (0..rows).map(|i| format!("source-track-{i}")).collect();
    let plan = ApplyPlan {
        session_id: "session".into(),
        lastfm_username: "user".into(),
        spotify_account_id: "account".into(),
        batch_id: 1,
        artist: "Artist".into(),
        album: "Release".into(),
        batch_source_ids: ids.clone(),
        committed_ids: ids.clone(),
        archive_batch: false,
        archive_remainder: false,
        options: PageOptions::default(),
        membership: ApplyMembership::None,
        updates: vec![],
        metadata_uris: ids,
        mappings: vec![],
    };
    let mut queue = vec![];
    let mut jobs = ReviewJobs {
        apply_queue: &mut queue,
        accept_all: &mut None,
    };
    jobs.enqueue(plan, None).unwrap();
    jobs.claim("session:1").unwrap()
}

#[tokio::test]
#[ignore = "release stage dispatch comparison"]
async fn audit_plan_dispatch() {
    use std::{hint::black_box, time::Instant};
    use ApplyJobStage::*;
    for rows in [12, 1000] {
        let job = claimed(rows);
        for owned in [true, false] {
            let mut samples = vec![];
            for _ in 0..31 {
                let start = Instant::now();
                for _ in 0..100 {
                    if owned {
                        for stage in [Upstream, Local, Mappings, Decision] {
                            black_box((stage, black_box(&job).plan.clone()));
                        }
                    } else {
                        run_claimed_job(
                            black_box(&job),
                            |stage, plan| {
                                black_box((stage, plan));
                                ready(Ok::<_, UserMessage>(()))
                            },
                            |id, next| {
                                black_box((id, next));
                                ready(Ok(()))
                            },
                        )
                        .await
                        .unwrap();
                    }
                }
                samples.push(start.elapsed().as_nanos() / 100);
            }
            samples.sort_unstable();
            println!("DISPATCH rows={rows} owned={owned} ns={}", samples[15]);
        }
    }
}

#[tokio::test]
async fn restart_and_retry_keep_completed_effects_checkpointed() -> Result<(), UserMessage> {
    use crate::lastfm::review::{
        aggregate_scrobbles, build_review_batches, finish_decision_with_page, prepare_apply,
        retry_plan, PreparedApply,
    };
    use ApplyJobStage::*;
    let mut session = LastFmImportSessionV2::new("user".into(), "account".into(), 100);
    session.phase = ImportPhase::Review;
    aggregate_scrobbles(
        &mut session.rows,
        &[ParsedScrobble {
            artist: "Artist".into(),
            album: "Release".into(),
            track: "Song".into(),
            timestamp: 10,
        }],
    );
    session.batches = build_review_batches(&session.rows);
    let id = session.rows[0].stable_id.clone();
    session.matches.insert(
        id.clone(),
        MatchResult {
            source_id: id.clone(),
            search_term: "Song".into(),
            confidence: None,
            selected_uri: Some("spotify:track:test".into()),
            candidates: Default::default(),
            track_matches: Default::default(),
        },
    );
    let page = session.batches[0].page;
    let PreparedApply::Enqueue(plan) = prepare_apply(
        &session,
        &[],
        page,
        ("Artist", "Release"),
        &[id],
        false,
        false,
        PageOptions::default(),
    )?
    else {
        panic!("first acceptance should enqueue")
    };
    let mut queue = vec![];
    let mut jobs = ReviewJobs {
        apply_queue: &mut queue,
        accept_all: &mut None,
    };
    jobs.enqueue(plan, None)?;
    let job = jobs.claim(&format!("{}:{page}", session.cache_id)).unwrap();
    let mut seen = vec![];
    let failure = run_claimed_job(
        &job,
        |stage, plan| {
            assert!(std::ptr::eq(plan, &job.plan));
            seen.push(stage);
            ready(if stage == Mappings {
                Err("mapping failed".to_owned())
            } else {
                Ok(())
            })
        },
        |id, next| {
            ready(
                jobs.checkpoint(id, next.unwrap())
                    .map_err(|error| error.message),
            )
        },
    )
    .await
    .unwrap_err();
    jobs.fail(
        &job.id,
        failure.into(),
        ApplyFailureCode::ApplyFailed,
        None,
        0,
    );
    let saved = serde_json::to_vec(&queue).unwrap();
    drop(queue);
    let mut restored: Vec<ReviewApplyJob> = serde_json::from_slice(&saved).unwrap();
    let mut jobs = ReviewJobs {
        apply_queue: &mut restored,
        accept_all: &mut None,
    };
    assert!(jobs.claim(&job.id).is_none());
    let retry = retry_plan(
        &session,
        jobs.apply_queue,
        &session.cache_id,
        page,
        "user",
        "account",
    )?;
    jobs.resume_failed(&retry)?;
    let mut current = Some(session);
    let resumed = jobs.claim(&job.id).unwrap();
    assert_eq!(resumed.attempt, 2);
    run_claimed_job(
        &resumed,
        |stage, plan| {
            seen.push(stage);
            if stage == Decision {
                let (finished, finished_page) =
                    finish_decision_with_page(current.take(), plan).unwrap();
                assert_eq!(finished_page, page);
                assert_eq!(finished.phase, ImportPhase::Done);
            }
            ready(Ok::<_, UserMessage>(()))
        },
        |id, next| {
            ready(match next {
                Some(stage) => jobs.checkpoint(id, stage),
                None => {
                    assert_eq!(jobs.remove(id).unwrap().stage, Decision);
                    Ok(())
                }
            })
        },
    )
    .await?;
    assert!(restored.is_empty());
    assert_eq!(seen, [Upstream, Local, Mappings, Mappings, Decision]);
    Ok(())
}

#[tokio::test]
async fn failed_checkpoint_stops_before_the_next_effect() {
    let job = claimed(1);
    let mut seen = vec![];
    let result = run_claimed_job(
        &job,
        |stage, _| {
            seen.push(stage);
            ready(Ok(()))
        },
        |_, _| ready(Err(String::from("disk full"))),
    )
    .await;
    assert_eq!(result.unwrap_err(), "disk full");
    assert_eq!(seen, [ApplyJobStage::Upstream]);
}

mod lifecycle {
    use super::*;
    use crate::lastfm::{
        review::{work_pending, ApplyWork},
        worker::*,
    };
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    };

    #[derive(Default)]
    struct Host {
        activity: crate::lastfm::work::ImportWork,
        slot: Arc<AtomicBool>,
        queue: Mutex<Vec<ReviewApplyJob>>,
        enqueue_on_release: AtomicBool,
        bulk: AtomicBool,
    }

    impl RunnerOwner for Host {
        fn import_work(&self) -> &crate::lastfm::work::ImportWork {
            &self.activity
        }
        fn runner_released(&self) {
            assert!(!self.slot.load(Ordering::Acquire));
            if self.enqueue_on_release.swap(false, Ordering::AcqRel) {
                self.queue.lock().unwrap().push(claimed(1));
            }
        }
    }
    impl ApplyHost for Host {
        async fn work(&self) -> Option<ApplyWork> {
            let q = self.queue.lock().unwrap();
            let bulk = self.bulk.load(Ordering::Acquire);
            work_pending(&q, bulk).then(|| ApplyWork::read(&q, bulk))
        }
        async fn plan_bulk(&self) -> Result<bool, UserMessage> {
            assert!(self.bulk.swap(false, Ordering::AcqRel));
            self.queue.lock().unwrap().push(claimed(2));
            Ok(true)
        }
        async fn claim(&self, id: &str) -> Result<Option<ReviewApplyJob>, UserMessage> {
            Ok(ReviewJobs {
                apply_queue: &mut self.queue.lock().unwrap(),
                accept_all: &mut None,
            }
            .claim(id))
        }
        async fn fail(&self, id: &str, error: ApplyFailure) -> Result<(), UserMessage> {
            ReviewJobs {
                apply_queue: &mut self.queue.lock().unwrap(),
                accept_all: &mut None,
            }
            .fail(id, *error.message, error.code, error.retry_at, 0);
            Ok(())
        }
        async fn page(&self, _: &ApplyPlan) -> u32 {
            7
        }
        async fn pending(&self) -> bool {
            self.work().await.is_some()
        }
    }

    #[tokio::test]
    async fn work_arriving_during_release_restarts_then_failure_parks_before_notification() {
        let host = Arc::new(Host::default());
        let claim = || RunnerGuard::claim(&host.slot, &Arc::downgrade(&host)).unwrap();
        host.enqueue_on_release.store(true, Ordering::Release);
        let result = drain_apply(
            &*host,
            claim(),
            |_| async { panic!("empty") },
            |_| panic!("empty"),
        )
        .await
        .unwrap();
        assert_eq!(result, Handoff::Restart);
        let mut events = 0;
        let result = drain_apply(
            &*host,
            claim(),
            |job| async move { (job, Err("failed".into())) },
            |event| {
                assert!(matches!(
                    event,
                    ImportApplyFinished::Failed { batch_id: 7, .. }
                ));
                assert_eq!(host.queue.lock().unwrap()[0].status, ApplyJobStatus::Failed);
                events += 1;
            },
        )
        .await
        .unwrap();
        assert_eq!(events, 1);
        assert_eq!(result, Handoff::Idle);
    }

    #[tokio::test]
    async fn a_failed_automatic_retry_stays_quiet() {
        let host = Arc::new(Host::default());
        let mut job = claimed(1);
        job.automatic = true;
        host.queue.lock().unwrap().push(job);
        let run = RunnerGuard::claim(&host.slot, &Arc::downgrade(&host)).unwrap();
        drain_apply(
            &*host,
            run,
            |job| ready((job, Err("offline".into()))),
            |_| panic!("nobody asked for this attempt"),
        )
        .await
        .unwrap();
        let queue = host.queue.lock().unwrap();
        assert_eq!(queue[0].status, ApplyJobStatus::Failed);
        assert_eq!(
            queue[0]
                .error
                .as_ref()
                .map(|problem| problem.message.as_str()),
            Some("offline")
        );
    }

    #[tokio::test]
    async fn retry_during_failure_notification_restarts_after_release() {
        let host = Arc::new(Host::default());
        let job = claimed(1);
        let plan = job.plan.clone();
        host.queue.lock().unwrap().push(job);
        let run = RunnerGuard::claim(&host.slot, &Arc::downgrade(&host)).unwrap();
        let result = drain_apply(
            &*host,
            run,
            |job| ready((job, Err("failed".into()))),
            |event| {
                assert!(matches!(event, ImportApplyFinished::Failed { .. }));
                assert!(host.slot.load(Ordering::Acquire));
                ReviewJobs {
                    apply_queue: &mut host.queue.lock().unwrap(),
                    accept_all: &mut None,
                }
                .enqueue(plan.clone(), None)
                .unwrap();
            },
        )
        .await
        .unwrap();
        assert_eq!(result, Handoff::Restart);
        assert!(!host.slot.load(Ordering::Acquire));
        assert_eq!(host.queue.lock().unwrap()[0].status, ApplyJobStatus::Queued);
    }

    #[tokio::test]
    async fn bulk_cursor_drains_and_reports_current_page() {
        let host = Arc::new(Host::default());
        host.bulk.store(true, Ordering::Release);
        let run = RunnerGuard::claim(&host.slot, &Arc::downgrade(&host)).unwrap();
        let mut pages = vec![];
        let result = drain_apply(
            &*host,
            run,
            |job| {
                host.queue.lock().unwrap().clear();
                ready((job, Ok(())))
            },
            |event| match event {
                ImportApplyFinished::Succeeded { batch_id } => pages.push(batch_id),
                _ => panic!("unexpected failure"),
            },
        )
        .await
        .unwrap();
        assert_eq!(result, Handoff::Idle);
        assert_eq!(pages, [7]);
    }
}
