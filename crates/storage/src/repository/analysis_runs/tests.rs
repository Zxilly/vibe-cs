mod isolation;
mod recovery;

use chrono::Utc;
use rusqlite::params;
use uuid::Uuid;
use vibe_cs_domain::{
    AnalysisInputFingerprint, AnalysisRunEvent, AnalysisRunEventCode, AnalysisRunStage,
    AnalysisRunStatus, DemoRecord, DemoStatus, MAX_ANALYSIS_RUN_EVENTS, MatchAnalysis,
};

use super::helpers::put_analysis_run_event_row;
use crate::repository::{Storage, encode};

pub(super) fn demo(id: Uuid) -> DemoRecord {
    let now = Utc::now();
    DemoRecord {
        id,
        path: "C:/matches/current.dem".to_owned(),
        file_name: "current.dem".to_owned(),
        display_name: "Current match".to_owned(),
        source: "local".to_owned(),
        status: DemoStatus::Discovered,
        map_name: None,
        match_date: None,
        duration_seconds: None,
        total_rounds: None,
        team_a_name: None,
        team_b_name: None,
        team_a_score: None,
        team_b_score: None,
        player_names: Vec::new(),
        remark: String::new(),
        content_sha256: Some("a".repeat(64)),
        file_size: 512,
        created_at: now,
        updated_at: now,
    }
}

pub(super) fn analysis(demo_id: Uuid) -> MatchAnalysis {
    MatchAnalysis {
        demo_id,
        map_name: "de_ancient".to_owned(),
        tick_rate: 64.0,
        duration_seconds: 90.0,
        verified_total_ticks: Some(5_760),
        timeline_events: std::collections::BTreeMap::new(),
        teams: Vec::new(),
        players: Vec::new(),
        rounds: Vec::new(),
        highlights: Vec::new(),
    }
}

pub(super) async fn fill_analysis_event_capacity(storage: &Storage, run_id: Uuid, count: u32) {
    assert!((1..=MAX_ANALYSIS_RUN_EVENTS).contains(&count));
    storage
        .run(move |connection| {
            let transaction = connection.transaction()?;
            for sequence in 1..count {
                put_analysis_run_event_row(
                    &transaction,
                    &AnalysisRunEvent {
                        run_id,
                        sequence,
                        stage: AnalysisRunStage::ValidatingInput,
                        message_code: AnalysisRunEventCode::InputValidationStarted,
                        detail: Some(format!("capacity fixture {sequence}")),
                        created_at: Utc::now(),
                    },
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
        .await
        .expect("fill analysis event capacity");
}

#[tokio::test]
async fn concurrent_starts_claim_one_active_run_and_one_initial_event() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demos(vec![demo(demo_id)])
        .await
        .expect("put demo");

    let (first, second) = tokio::join!(
        storage.start_analysis_run(demo_id),
        storage.start_analysis_run(demo_id)
    );
    let first = first.expect("first start");
    let second = second.expect("second start");

    assert_eq!(first.run.id, second.run.id);
    assert_ne!(first.created, second.created);
    assert_eq!(first.run.status, AnalysisRunStatus::Queued);
    assert_eq!(first.run.stage, AnalysisRunStage::ValidatingInput);
    assert_eq!(first.run.input_sha256, None);
    assert_eq!(first.run.input_size, None);
    assert_eq!(first.demo.status, DemoStatus::Analyzing);

    let detail = storage
        .get_analysis_run(first.run.id)
        .await
        .expect("get run")
        .expect("stored run");
    assert_eq!(detail.events.len(), 1);
    assert_eq!(detail.events[0].sequence, 0);
    assert_eq!(
        detail.events[0].message_code,
        AnalysisRunEventCode::InputValidationStarted
    );
    assert!(!detail.result_available);
}

#[tokio::test]
async fn active_lookup_returns_the_exact_active_snapshot_and_none_after_terminalization() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(
            run_id,
            AnalysisInputFingerprint {
                sha256: "a".repeat(64),
                size: 512,
            },
        )
        .await
        .unwrap();

    let active = storage
        .get_active_analysis_run(demo_id)
        .await
        .unwrap()
        .expect("active run");
    assert_eq!(active.run.id, run_id);
    assert_eq!(active.run.stage, AnalysisRunStage::ParserQueued);
    assert_eq!(active.events.len(), 2);
    assert_eq!(
        active.events[1].message_code,
        AnalysisRunEventCode::InputVerified
    );
    assert!(!active.result_available);

    storage
        .fail_analysis_run(
            run_id,
            "fixture failure".to_owned(),
            vibe_cs_domain::JobFailureCode::Unknown,
        )
        .await
        .unwrap();
    assert!(
        storage
            .get_active_analysis_run(demo_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn verified_input_is_bound_only_at_the_parser_queue_transition() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demos(vec![demo(demo_id)])
        .await
        .expect("put demo");
    let claim = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start run");

    let run = storage
        .bind_analysis_run_input(
            claim.run.id,
            AnalysisInputFingerprint {
                sha256: "a".repeat(64),
                size: 512,
            },
        )
        .await
        .expect("bind verified input");

    assert_eq!(run.input_sha256.as_deref(), Some("a".repeat(64).as_str()));
    assert_eq!(run.input_size, Some(512));
    assert_eq!(run.status, AnalysisRunStatus::Queued);
    assert_eq!(run.stage, AnalysisRunStage::ParserQueued);
    let detail = storage
        .get_analysis_run(run.id)
        .await
        .expect("get run")
        .expect("stored run");
    assert_eq!(
        detail
            .events
            .iter()
            .map(|event| (event.sequence, event.message_code))
            .collect::<Vec<_>>(),
        vec![
            (0, AnalysisRunEventCode::InputValidationStarted),
            (1, AnalysisRunEventCode::InputVerified),
        ]
    );
}

#[tokio::test]
async fn start_fails_closed_for_indexing_or_orphaned_analyzing_demo() {
    for status in [DemoStatus::Indexing, DemoStatus::Analyzing] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let demo_id = Uuid::new_v4();
        let mut record = demo(demo_id);
        record.status = status;
        storage.put_demos(vec![record]).await.expect("put demo");

        let error = storage
            .start_analysis_run(demo_id)
            .await
            .expect_err("inconsistent lifecycle must not create a run");
        assert!(error.to_string().contains("cannot start"));
        assert_eq!(storage.list_analysis_runs(demo_id).await.unwrap().len(), 0);
    }
}

#[tokio::test]
async fn parser_started_is_an_atomic_monotonic_event_transition() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demos(vec![demo(demo_id)])
        .await
        .expect("put demo");
    let run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start")
        .run
        .id;
    storage
        .bind_analysis_run_input(
            run_id,
            AnalysisInputFingerprint {
                sha256: "a".repeat(64),
                size: 512,
            },
        )
        .await
        .expect("bind");

    let run = storage
        .mark_analysis_parser_started(run_id)
        .await
        .expect("parser started");
    assert_eq!(run.status, AnalysisRunStatus::Running);
    assert_eq!(run.stage, AnalysisRunStage::ParserRunning);
    assert!(storage.mark_analysis_parser_started(run_id).await.is_err());

    let detail = storage
        .get_analysis_run(run_id)
        .await
        .expect("get")
        .expect("run");
    assert_eq!(detail.events.len(), 3);
    assert_eq!(detail.events[2].sequence, 2);
    assert_eq!(
        detail.events[2].message_code,
        AnalysisRunEventCode::ParserStarted
    );
}

#[tokio::test]
async fn completion_atomically_publishes_result_demo_and_attempt_events() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demos(vec![demo(demo_id)])
        .await
        .expect("put demo");
    let run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start")
        .run
        .id;
    let fingerprint = AnalysisInputFingerprint {
        sha256: "a".repeat(64),
        size: 512,
    };
    storage
        .bind_analysis_run_input(run_id, fingerprint.clone())
        .await
        .expect("bind");
    storage
        .mark_analysis_parser_started(run_id)
        .await
        .expect("parser started");
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .expect("input revalidation started");
    let projecting = storage
        .mark_analysis_projection_started(run_id)
        .await
        .expect("projection started");
    assert_eq!(projecting.stage, AnalysisRunStage::Projecting);
    assert_eq!(
        storage
            .get_analysis_run(run_id)
            .await
            .unwrap()
            .unwrap()
            .run
            .stage,
        AnalysisRunStage::Projecting
    );

    let run = storage
        .complete_analysis_run(run_id, analysis(demo_id), fingerprint)
        .await
        .expect("complete run");

    assert_eq!(run.status, AnalysisRunStatus::Completed);
    assert_eq!(run.stage, AnalysisRunStage::Completed);
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Ready
    );
    assert!(storage.get_analysis(demo_id).await.unwrap().is_some());
    let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
    assert!(detail.result_available);
    assert_eq!(
        detail
            .events
            .iter()
            .map(|event| event.message_code)
            .collect::<Vec<_>>(),
        vec![
            AnalysisRunEventCode::InputValidationStarted,
            AnalysisRunEventCode::InputVerified,
            AnalysisRunEventCode::ParserStarted,
            AnalysisRunEventCode::InputRevalidationStarted,
            AnalysisRunEventCode::ProjectionStarted,
            AnalysisRunEventCode::Completed,
        ]
    );
}

#[tokio::test]
async fn database_rejects_analysis_rows_from_noncompleted_producer_runs() {
    for terminal_failure in [false, true] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let demo_id = Uuid::new_v4();
        storage.put_demo(demo(demo_id)).await.expect("put demo");
        let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
        if terminal_failure {
            storage
                .fail_analysis_run(
                    run_id,
                    "fixture failure".to_owned(),
                    vibe_cs_domain::JobFailureCode::Unknown,
                )
                .await
                .unwrap();
        }
        let document = encode(&analysis(demo_id)).unwrap();
        let error = storage
            .run(move |connection| {
                connection.execute(
                    "INSERT INTO analyses(\
                         demo_id, producer_run_id, producer_status, document_json, updated_at\
                     ) VALUES (?1, ?2, 'completed', ?3, ?4)",
                    params![
                        demo_id.to_string(),
                        run_id.to_string(),
                        document,
                        Utc::now().to_rfc3339(),
                    ],
                )?;
                Ok(())
            })
            .await
            .expect_err("only a completed producer may publish an analysis row");
        assert!(
            error.to_string().contains("FOREIGN KEY constraint failed"),
            "unexpected invariant error: {error}"
        );
    }
}

#[tokio::test]
async fn validation_failure_is_persisted_without_inventing_an_input_binding() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage
        .put_demos(vec![demo(demo_id)])
        .await
        .expect("put demo");
    let run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start")
        .run
        .id;

    let run = storage
        .fail_analysis_run(
            run_id,
            "input fingerprint did not match".to_owned(),
            vibe_cs_domain::JobFailureCode::InvalidInput,
        )
        .await
        .expect("fail run");

    assert_eq!(run.status, AnalysisRunStatus::Failed);
    assert_eq!(run.stage, AnalysisRunStage::Failed);
    assert_eq!(run.input_sha256, None);
    assert_eq!(run.input_size, None);
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Failed
    );
    assert!(storage.get_analysis(demo_id).await.unwrap().is_none());
    let detail = storage.get_analysis_run(run_id).await.unwrap().unwrap();
    assert_eq!(detail.events.len(), 2);
    assert_eq!(detail.events[1].sequence, 1);
    assert_eq!(detail.events[1].message_code, AnalysisRunEventCode::Failed);
    assert_eq!(
        detail.events[1].detail.as_deref(),
        Some("input fingerprint did not match")
    );
    assert!(!detail.result_available);
}
