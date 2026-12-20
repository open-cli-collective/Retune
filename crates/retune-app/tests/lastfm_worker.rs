use retune_app::lastfm::review::{model::*, run_claimed_job, ReviewJobs};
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
                                ready(Ok::<_, String>(()))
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
async fn restart_and_retry_keep_completed_effects_checkpointed() -> Result<(), String> {
    use retune_app::lastfm::review::{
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
            candidates: vec![],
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
        |id, next| ready(jobs.checkpoint(id, next.unwrap())),
    )
    .await
    .unwrap_err();
    jobs.fail(&job.id, failure, ApplyFailureCode::ApplyFailed, None);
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
            ready(Ok::<_, String>(()))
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
