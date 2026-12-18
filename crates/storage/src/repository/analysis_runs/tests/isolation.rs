use uuid::Uuid;
use vibe_cs_domain::{AnalysisInputFingerprint, AnalysisRunStatus, DemoStatus};

use super::{analysis, demo};
use crate::Storage;

#[tokio::test]
async fn result_availability_is_bound_to_the_exact_producer_attempt() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let fingerprint = AnalysisInputFingerprint {
        sha256: "a".repeat(64),
        size: 512,
    };

    let first_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(first_id, fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(first_id)
        .await
        .unwrap();
    storage
        .mark_analysis_input_revalidation_started(first_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(first_id)
        .await
        .unwrap();
    let mut first = analysis(demo_id);
    first.timeline_events.insert(
        "pov".to_owned(),
        vibe_cs_domain::PlayerTimelineEvents {
            shots: vec![101, 120],
            kills: vec![120],
            deaths: vec![330],
        },
    );
    storage
        .complete_analysis_run(first_id, first.clone(), fingerprint.clone())
        .await
        .unwrap();
    assert!(
        storage
            .get_analysis_run(first_id)
            .await
            .unwrap()
            .unwrap()
            .result_available
    );

    let index = storage.get_timeline_events(demo_id).await.unwrap().unwrap();
    assert_eq!(index.tick_rate, first.tick_rate);
    assert_eq!(index.players, first.timeline_events);
    assert!(storage.delete_analysis(demo_id).await.unwrap());
    assert!(
        storage
            .get_timeline_events(demo_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        !storage
            .get_analysis_run(first_id)
            .await
            .unwrap()
            .unwrap()
            .result_available
    );
    let second_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(second_id, fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(second_id)
        .await
        .unwrap();
    storage
        .mark_analysis_input_revalidation_started(second_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(second_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(second_id, analysis(demo_id), fingerprint)
        .await
        .unwrap();

    assert!(
        !storage
            .get_analysis_run(first_id)
            .await
            .unwrap()
            .unwrap()
            .result_available
    );
    assert!(
        storage
            .get_analysis_run(second_id)
            .await
            .unwrap()
            .unwrap()
            .result_available
    );
    assert_eq!(
        storage
            .get_analysis_for_run(second_id)
            .await
            .unwrap()
            .unwrap()
            .demo_id,
        demo_id
    );
    assert!(
        storage
            .get_analysis_for_run(first_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn changed_input_cannot_publish_an_analysis_projection() {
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
    storage.mark_analysis_parser_started(run_id).await.unwrap();
    storage
        .mark_analysis_input_revalidation_started(run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(run_id)
        .await
        .unwrap();

    let error = storage
        .complete_analysis_run(
            run_id,
            analysis(demo_id),
            AnalysisInputFingerprint {
                sha256: "b".repeat(64),
                size: 512,
            },
        )
        .await
        .expect_err("changed input must fail closed");

    assert!(error.to_string().contains("changed"));
    assert!(storage.get_analysis(demo_id).await.unwrap().is_none());
    assert!(
        !storage
            .get_analysis_run(run_id)
            .await
            .unwrap()
            .unwrap()
            .result_available
    );
}

#[tokio::test]
async fn terminalizing_a_run_preserves_a_concurrent_missing_demo_truth() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let failed_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .set_demo_status(demo_id, DemoStatus::Missing)
        .await
        .unwrap();
    storage
        .fail_analysis_run(
            failed_id,
            "source disappeared".to_owned(),
            vibe_cs_domain::JobFailureCode::InputMissing,
        )
        .await
        .unwrap();
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Missing
    );

    storage
        .set_demo_status(demo_id, DemoStatus::Discovered)
        .await
        .unwrap();
    let interrupted_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .set_demo_status(demo_id, DemoStatus::Missing)
        .await
        .unwrap();
    storage.recover_orphaned_analysis_runs().await.unwrap();
    assert_eq!(
        storage.get_demo(demo_id).await.unwrap().unwrap().status,
        DemoStatus::Missing
    );
    assert_eq!(
        storage
            .get_analysis_run(interrupted_id)
            .await
            .unwrap()
            .unwrap()
            .run
            .status,
        AnalysisRunStatus::Interrupted
    );
}

#[tokio::test]
async fn terminalizing_an_old_attempt_preserves_a_new_discovered_input() {
    for interrupted in [false, true] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let demo_id = Uuid::new_v4();
        storage.put_demo(demo(demo_id)).await.expect("put demo");
        let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
        let mut changed = storage.get_demo(demo_id).await.unwrap().unwrap();
        changed.status = DemoStatus::Discovered;
        changed.content_sha256 = Some("b".repeat(64));
        changed.file_size = 1_024;
        storage.put_demo(changed).await.unwrap();

        if interrupted {
            storage.recover_orphaned_analysis_runs().await.unwrap();
        } else {
            storage
                .fail_analysis_run(
                    run_id,
                    "old attempt failed".to_owned(),
                    vibe_cs_domain::JobFailureCode::Unknown,
                )
                .await
                .unwrap();
        }

        let current = storage.get_demo(demo_id).await.unwrap().unwrap();
        assert_eq!(current.status, DemoStatus::Discovered);
        assert_eq!(
            current.content_sha256.as_deref(),
            Some("b".repeat(64).as_str())
        );
        assert_eq!(current.file_size, 1_024);
    }
}

#[tokio::test]
async fn completion_cannot_overwrite_an_external_demo_lifecycle_change() {
    for status in [DemoStatus::Missing, DemoStatus::Discovered] {
        let storage = Storage::open_in_memory().await.expect("open storage");
        let demo_id = Uuid::new_v4();
        storage.put_demo(demo(demo_id)).await.expect("put demo");
        let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
        let fingerprint = AnalysisInputFingerprint {
            sha256: "a".repeat(64),
            size: 512,
        };
        storage
            .bind_analysis_run_input(run_id, fingerprint.clone())
            .await
            .unwrap();
        storage.mark_analysis_parser_started(run_id).await.unwrap();
        storage
            .mark_analysis_input_revalidation_started(run_id)
            .await
            .unwrap();
        storage
            .mark_analysis_projection_started(run_id)
            .await
            .unwrap();
        storage.set_demo_status(demo_id, status).await.unwrap();

        let error = storage
            .complete_analysis_run(run_id, analysis(demo_id), fingerprint)
            .await
            .expect_err("external lifecycle must win");

        assert!(error.to_string().contains("no longer owns"));
        assert_eq!(
            storage.get_demo(demo_id).await.unwrap().unwrap().status,
            status
        );
        assert!(storage.get_analysis(demo_id).await.unwrap().is_none());
    }
}

#[tokio::test]
async fn unreadable_stored_analysis_allows_reanalysis_and_overwrites_document() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = Uuid::new_v4();
    storage.put_demo(demo(demo_id)).await.expect("put demo");
    let fingerprint = AnalysisInputFingerprint {
        sha256: "a".repeat(64),
        size: 512,
    };
    let first_run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage
        .bind_analysis_run_input(first_run_id, fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(first_run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_input_revalidation_started(first_run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(first_run_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(first_run_id, analysis(demo_id), fingerprint.clone())
        .await
        .unwrap();

    // A valid completed analysis still rejects duplicate analysis runs.
    let conflict = storage
        .start_analysis_run(demo_id)
        .await
        .expect_err("valid completed analysis must reject duplicate runs");
    assert!(
        conflict
            .to_string()
            .contains("demo analysis is already completed")
    );

    // Replace stored JSON with an unreadable/stale document.
    storage
        .run(move |connection| {
            connection.execute(
                "UPDATE analyses SET document_json = '{\"stale\":true}' WHERE demo_id = ?1",
                [demo_id.to_string()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(storage.get_analysis(demo_id).await.is_err());

    // Re-analysis must be allowed and cleanly overwrite the unreadable row.
    let second_run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    assert_ne!(second_run_id, first_run_id);
    storage
        .bind_analysis_run_input(second_run_id, fingerprint.clone())
        .await
        .unwrap();
    storage
        .mark_analysis_parser_started(second_run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_input_revalidation_started(second_run_id)
        .await
        .unwrap();
    storage
        .mark_analysis_projection_started(second_run_id)
        .await
        .unwrap();
    storage
        .complete_analysis_run(second_run_id, analysis(demo_id), fingerprint)
        .await
        .unwrap();

    let restored = storage
        .get_analysis(demo_id)
        .await
        .expect("read overwritten analysis")
        .expect("analysis row present");
    assert_eq!(restored.demo_id, demo_id);
}
