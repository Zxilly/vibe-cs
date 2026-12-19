use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRunEventCode, AnalysisRunStage, AnalysisRunStatus, DemoStatus,
};

use super::{analysis, demo};
use crate::Storage;

#[tokio::test]
async fn cancelling_an_analysis_run_persists_a_non_failure_terminal_state() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;

    let run = storage
        .cancel_analysis_run(run_id)
        .await
        .expect("cancel run");

    assert_eq!(run.status, AnalysisRunStatus::Cancelled);
    assert_eq!(run.stage, AnalysisRunStage::Cancelled);
    assert_eq!(run.error, None);
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Discovered
    );
    let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
    assert_eq!(detail.events.len(), 2);
    assert_eq!(
        detail.events[1].message_code,
        AnalysisRunEventCode::Cancelled
    );
    assert_eq!(
        detail.events[1].detail.as_deref(),
        Some("analysis_cancelled_by_user")
    );
    assert!(!detail.result_available);
    assert!(
        storage
            .get_analysis_for_run(run_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn cancelling_an_already_cancelled_exact_run_is_idempotent() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    let first = storage.cancel_analysis_run(run_id).await.unwrap();

    let repeated = storage
        .cancel_analysis_run(run_id)
        .await
        .expect("repeat exact cancellation");

    assert_eq!(repeated, first);
    let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
    assert_eq!(detail.events.len(), 2);
    assert_eq!(
        detail.events.last().unwrap().message_code,
        AnalysisRunEventCode::Cancelled
    );
}

#[tokio::test]
async fn latest_cancelled_analysis_attempt_can_be_retried_without_mutating_history() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let cancelled = storage.start_analysis_run(demo_id).await.unwrap().run;
    storage.cancel_analysis_run(cancelled.id).await.unwrap();

    let retry = storage
        .start_analysis_run(demo_id)
        .await
        .expect("retry cancelled attempt");

    assert!(retry.created);
    assert_ne!(retry.run.id, cancelled.id);
    assert_eq!(retry.run.status, AnalysisRunStatus::Queued);
    let history = storage.list_analysis_runs(demo_id).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].id, cancelled.id);
    assert_eq!(history[0].status, AnalysisRunStatus::Cancelled);
    assert_eq!(history[1].id, retry.run.id);
}

#[tokio::test]
async fn cancelling_preserves_demo_lifecycle_and_fingerprint_changed_by_an_external_owner() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    for (index, external_status) in [DemoStatus::Missing, DemoStatus::Discovered]
        .into_iter()
        .enumerate()
    {
        let demo_id = Uuid::new_v4();
        let mut record = demo(demo_id);
        record.path = format!("C:/matches/external-{index}.dem");
        record.file_name = format!("external-{index}.dem");
        record.content_sha256 = Some(format!("{index:064x}"));
        storage.put_demo(record).await.expect("put demo");
        let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
        let mut external = storage.get_demo(demo_id).await.unwrap().unwrap();
        external.status = external_status;
        external.content_sha256 = Some(format!("{:064x}", index + 10));
        external.file_size += 1_024;
        storage
            .put_demo(external.clone())
            .await
            .expect("external update");

        storage
            .cancel_analysis_run(run_id)
            .await
            .expect("cancel exact run");

        let current = storage.get_demo(demo_id).await.unwrap().unwrap();
        assert_eq!(current.status, external_status);
        assert_eq!(current.content_sha256, external.content_sha256);
        assert_eq!(current.file_size, external.file_size);
    }
}

#[tokio::test]
async fn startup_recovery_is_a_noop_for_cancelled_attempts() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage.cancel_analysis_run(run_id).await.unwrap();
    let before = storage.get_analysis_run(run_id).await.unwrap().unwrap();

    assert_eq!(storage.recover_orphaned_analysis_runs().await.unwrap(), 0);

    let after = storage.get_analysis_run(run_id).await.unwrap().unwrap();
    assert_eq!(after, before);
    assert_eq!(after.run.status, AnalysisRunStatus::Cancelled);
    assert_eq!(
        after.events.last().unwrap().message_code,
        AnalysisRunEventCode::Cancelled
    );
}

#[tokio::test]
async fn cancel_complete_and_fail_races_commit_one_exact_terminal_event() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let complete_demo_id = Uuid::new_v4();
    let fail_demo_id = Uuid::new_v4();
    let mut complete_demo = demo(complete_demo_id);
    complete_demo.path = "C:/matches/complete-race.dem".to_owned();
    complete_demo.file_name = "complete-race.dem".to_owned();
    complete_demo.content_sha256 = Some("c".repeat(64));
    let mut fail_demo = demo(fail_demo_id);
    fail_demo.path = "C:/matches/fail-race.dem".to_owned();
    fail_demo.file_name = "fail-race.dem".to_owned();
    fail_demo.content_sha256 = Some("f".repeat(64));
    storage
        .put_demos(vec![complete_demo, fail_demo])
        .await
        .unwrap();

    let complete_run = storage
        .start_analysis_run(complete_demo_id)
        .await
        .unwrap()
        .run;
    let complete_fingerprint = AnalysisInputFingerprint {
        sha256: "c".repeat(64),
        size: 512,
    };
    storage
        .bind_analysis_run_input(complete_run.id, complete_fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(complete_run.id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(complete_run.id)
        .await
        .unwrap();
    let (completed, cancelled) = tokio::join!(
        storage.complete_analysis_run(
            complete_run.id,
            analysis(complete_demo_id),
            complete_fingerprint,
        ),
        storage.cancel_analysis_run(complete_run.id),
    );
    assert_ne!(completed.is_ok(), cancelled.is_ok());
    let complete_detail = storage
        .get_analysis_run(complete_run.id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        complete_detail.run.status,
        AnalysisRunStatus::Completed | AnalysisRunStatus::Cancelled
    ));
    assert_eq!(
        complete_detail
            .events
            .iter()
            .filter(|event| event.stage.is_terminal())
            .count(),
        1
    );
    assert_eq!(
        complete_detail.result_available,
        complete_detail.run.status == AnalysisRunStatus::Completed
    );

    let fail_run = storage.start_analysis_run(fail_demo_id).await.unwrap().run;
    let (failed, cancelled) = tokio::join!(
        storage.fail_analysis_run(
            fail_run.id,
            "parser failed".to_owned(),
            vibe_cs_domain::JobFailureCode::DependencyFailed
        ),
        storage.cancel_analysis_run(fail_run.id),
    );
    assert_ne!(failed.is_ok(), cancelled.is_ok());
    let fail_detail = storage
        .get_analysis_run(fail_run.id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        fail_detail.run.status,
        AnalysisRunStatus::Failed | AnalysisRunStatus::Cancelled
    ));
    assert_eq!(
        fail_detail
            .events
            .iter()
            .filter(|event| event.stage.is_terminal())
            .count(),
        1
    );
    assert!(!fail_detail.result_available);
}

#[tokio::test]
async fn startup_recovery_interrupts_every_nonterminal_attempt_and_its_demo() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let validating_id = Uuid::new_v4();
    let parsing_id = Uuid::new_v4();
    let mut validating_demo = demo(validating_id);
    validating_demo.path = "C:/matches/validating.dem".to_owned();
    validating_demo.content_sha256 = Some("b".repeat(64));
    let mut parsing_demo = demo(parsing_id);
    parsing_demo.path = "C:/matches/parsing.dem".to_owned();
    storage
        .put_demos(vec![validating_demo, parsing_demo])
        .await
        .expect("put demos");
    let validating_run = storage.start_analysis_run(validating_id).await.unwrap().run;
    let parsing_run = storage.start_analysis_run(parsing_id).await.unwrap().run;
    storage
        .bind_analysis_run_input(
            parsing_run.id,
            AnalysisInputFingerprint {
                sha256: "a".repeat(64),
                size: 512,
            },
        )
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(parsing_run.id)
        .await
        .unwrap();

    assert_eq!(storage.recover_orphaned_analysis_runs().await.unwrap(), 2);

    for (demo_id, run_id) in [
        (validating_id, validating_run.id),
        (parsing_id, parsing_run.id),
    ] {
        let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
        assert_eq!(detail.run.status, AnalysisRunStatus::Interrupted);
        assert_eq!(detail.run.stage, AnalysisRunStage::Interrupted);
        assert_eq!(
            detail.events.last().unwrap().message_code,
            AnalysisRunEventCode::Interrupted
        );
        assert_eq!(
            storage.get_demo(demo_id).await.unwrap().unwrap().status,
            DemoStatus::Failed
        );
    }
    assert_eq!(storage.recover_orphaned_analysis_runs().await.unwrap(), 0);
}

#[tokio::test]
async fn startup_recovery_terminalizes_only_demo_processing_without_a_durable_owner() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let indexing_id = Uuid::new_v4();
    let orphaned_analyzing_id = Uuid::new_v4();
    let owned_analyzing_id = Uuid::new_v4();
    let ready_id = Uuid::new_v4();
    let records = [
        (indexing_id, DemoStatus::Indexing),
        (orphaned_analyzing_id, DemoStatus::Analyzing),
        (owned_analyzing_id, DemoStatus::Discovered),
        (ready_id, DemoStatus::Ready),
    ]
    .into_iter()
    .map(|(id, status)| {
        let mut record = demo(id);
        record.path = format!("C:/matches/{id}.dem");
        record.content_sha256 = Some(hex::encode(id.as_bytes()).repeat(2));
        record.status = status;
        record
    })
    .collect::<Vec<_>>();
    storage.put_demos(records).await.expect("put demos");
    storage
        .start_analysis_run(owned_analyzing_id)
        .await
        .expect("owned analysis run");

    assert_eq!(storage.recover_orphaned_demo_processing().await.unwrap(), 2);
    assert_eq!(
        storage.get_demo(indexing_id).await.unwrap().unwrap().status,
        DemoStatus::Failed
    );
    assert_eq!(
        storage
            .get_demo(orphaned_analyzing_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        DemoStatus::Failed
    );
    assert_eq!(
        storage
            .get_demo(owned_analyzing_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        DemoStatus::Analyzing
    );
    assert_eq!(
        storage.get_demo(ready_id).await.unwrap().unwrap().status,
        DemoStatus::Ready
    );
}
