use chrono::Utc;
use serde_json::json;
use uuid::Uuid;
use vibe_cs_domain::{JobStatus, RecordedClip};

use super::fixtures::fixture;

#[tokio::test]
async fn restart_recovery_terminalizes_orphaned_recording_jobs() {
    let (_root, storage, port, mut running) = fixture(false).await;
    running.status = JobStatus::Running;
    storage
        .put_recording_job(running.clone())
        .await
        .expect("persist running job");
    let mut cancelling = running.clone();
    cancelling.id = Uuid::new_v4();
    cancelling.status = JobStatus::Cancelling;
    storage
        .put_recording_job(cancelling.clone())
        .await
        .expect("persist cancelling job");

    port.recover_orphaned_jobs().await;

    let failed = storage
        .get_recording_job(running.id)
        .await
        .expect("read running job")
        .expect("running job exists");
    let cancelled = storage
        .get_recording_job(cancelling.id)
        .await
        .expect("read cancelling job")
        .expect("cancelling job exists");
    assert_eq!(failed.status, JobStatus::Failed);
    assert!(failed.message.contains("interrupted"));
    assert_eq!(cancelled.status, JobStatus::Cancelled);
}

#[tokio::test]
async fn restart_completes_a_fully_committed_job() {
    let (root, storage, port, mut running) = fixture(false).await;
    let output = root.path().join("already-committed.mp4");
    tokio::fs::write(&output, b"already-committed-video")
        .await
        .expect("committed output");
    let clip = RecordedClip {
        id: Uuid::new_v4(),
        path: output.to_string_lossy().into_owned(),
        title: running.items[0].title.clone(),
        duration_seconds: 1.0,
        demo_id: Some(running.items[0].demo_id),
        player_name: Some(running.items[0].player_id.clone()),
        category: "highlight".to_owned(),
        tags: Vec::new(),
        metadata: json!({ "request_id": running.items[0].id }),
        created_at: Utc::now(),
    };
    running.status = JobStatus::Running;
    running.outputs.push(clip.clone());
    storage
        .put_recorded_clip(clip.clone())
        .await
        .expect("durable clip");
    storage
        .put_recording_job(running.clone())
        .await
        .expect("durable job output");

    port.recover_orphaned_jobs().await;

    let recovered = storage
        .get_recording_job(running.id)
        .await
        .expect("read recovered job")
        .expect("recovered job");
    assert_eq!(recovered.status, JobStatus::Completed);
    assert_eq!(recovered.current_index, recovered.items.len());
    assert!((recovered.progress - 1.0).abs() <= f64::EPSILON);
    assert_eq!(recovered.outputs, vec![clip]);
}
