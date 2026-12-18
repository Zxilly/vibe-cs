use chrono::Utc;
use vibe_cs_domain::{AnalysisRun, AnalysisRunStatus, JobStatus, RecordingJob};

use super::{
    projection::{analysis_activity, recording_activity},
    types::{ActivityAction, ActivityStatus},
    *,
};

#[tokio::test]
async fn startup_materializes_terminal_recording_while_activity_remains_read_only() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let now = Utc::now();
    let project_id = Uuid::new_v4();
    let track_id = Uuid::new_v4();
    let clip_id = Uuid::new_v4();
    let demo_id = Uuid::new_v4();
    let job_id = Uuid::new_v4();
    let output_id = Uuid::new_v4();
    let output_path = directory.path().join("recorded.mp4");
    tokio::fs::write(&output_path, b"verified recording")
        .await
        .expect("recorded media");
    let intent = vibe_cs_domain::CaptureIntent {
        demo_id,
        highlight_id: None,
        player_id: "76561198041683378".to_owned(),
        start_tick: 100,
        end_tick: 164,
        pre_roll_seconds: 0.0,
        post_roll_seconds: 0.0,
        victim_pov: false,
        camera_style: vibe_cs_domain::HlaeCameraStyle::Pov,
        camera_keys: Vec::new(),
        presentation: None,
    };
    storage
        .create_project(vibe_cs_domain::Project {
            id: project_id,
            name: "Recording owner".to_owned(),
            revision: 1,
            document: vibe_cs_domain::EditingDocument {
                width: 1920,
                height: 1080,
                fps: 60,
                duration_seconds: 1.0,
                story_track_id: track_id,
                tracks: vec![vibe_cs_domain::TimelineTrack {
                    id: track_id,
                    name: "Story".to_owned(),
                    kind: vibe_cs_domain::TrackKind::Video,
                    order: 0,
                    muted: false,
                    solo: false,
                    volume: 1.0,
                    pan: 0.0,
                    keyframes: Vec::new(),
                    locked: false,
                    hidden: false,
                    clips: vec![vibe_cs_domain::TimelineClip {
                        id: clip_id,
                        name: "NiKo".to_owned(),
                        capture_intent: Some(intent.clone()),
                        material: vibe_cs_domain::TimelineClipMaterial::Planned,
                        placement: vibe_cs_domain::TimelinePlacement {
                            start: 0.0,
                            duration: 1.0,
                            source_in: 0.0,
                            source_out: 1.0,
                            speed: 1.0,
                            reverse: false,
                            frame_hold_source_time: None,
                            volume: 1.0,
                            pan: 0.0,
                            enabled: true,
                        },
                        transform: vibe_cs_domain::Transform::default(),
                        effects: Vec::new(),
                        transitions: vibe_cs_domain::TimelineClipTransitions::default(),
                        text: None,
                        metadata: serde_json::json!({}),
                        group_id: None,
                        link_group_id: None,
                        keyframes: Vec::new(),
                        speed_segments: Vec::new(),
                    }],
                }],
                markers: Vec::new(),
                settings: vibe_cs_domain::EditingDocumentSettings::default(),
            },
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("Project");
    let request = intent.into_recording_request(clip_id, "NiKo");
    storage
        .put_recording_job(RecordingJob {
            id: job_id,
            retry_of: None,
            status: JobStatus::Completed,
            items: vec![request],
            current_index: 1,
            progress: 1.0,
            message: "Completed".to_owned(),
            outputs: vec![vibe_cs_domain::RecordedClip {
                id: output_id,
                path: output_path.to_string_lossy().into_owned(),
                title: "NiKo".to_owned(),
                duration_seconds: 1.0,
                demo_id: Some(demo_id),
                player_name: Some("NiKo".to_owned()),
                category: "highlight".to_owned(),
                tags: Vec::new(),
                metadata: serde_json::json!({"request_id": clip_id}),
                created_at: now,
            }],
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("recording job");
    storage
        .bind_project_recording_run(job_id, project_id)
        .await
        .expect("Project recording binding");
    let state = AppState::new(storage.clone(), directory.path().to_path_buf());

    // The worker can publish completion between two attachment polls.
    state.recording_materializations.lock().await.insert(job_id);
    let read = || {
        get_activity(
            State(state.clone()),
            Path(("recording".to_owned(), job_id.to_string())),
        )
    };
    let activity = read().await.expect("terminal recording activity").0;
    assert_eq!(activity.attaching_takes, Some(true));
    state
        .recording_materializations
        .lock()
        .await
        .remove(&job_id);
    assert_eq!(
        storage
            .get_project(project_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        1,
        "Activity reads do not mutate the Project Head"
    );
    state.recover_recording_materializations().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while read().await.unwrap().0.attaching_takes != Some(false) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("recording settled");

    let project = storage
        .get_project(project_id)
        .await
        .expect("Project read")
        .expect("Project exists");
    assert_eq!(project.revision, 2);
    assert!(matches!(
        project.document.tracks[0].clips[0].material,
        vibe_cs_domain::TimelineClipMaterial::Take { take_id, .. } if take_id == output_id
    ));
}

fn analysis_run(status: AnalysisRunStatus, stage: vibe_cs_domain::AnalysisRunStage) -> AnalysisRun {
    let now = Utc::now();
    AnalysisRun {
        id: Uuid::new_v4(),
        demo_id: Uuid::new_v4(),
        input_sha256: Some("a".repeat(64)),
        input_size: Some(512),
        status,
        stage,
        error: matches!(
            status,
            AnalysisRunStatus::Failed | AnalysisRunStatus::Interrupted
        )
        .then(|| "analysis stopped".to_owned()),
        error_code: None,
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn recording_activity_names_its_project_owner_beside_its_demo_context() {
    let now = Utc::now();
    let demo_id = Uuid::new_v4();
    let project_id = Uuid::new_v4();
    let job = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Failed,
        items: vec![vibe_cs_domain::RecordingRequest {
            id: Some(Uuid::new_v4()),
            demo_id,
            highlight_id: None,
            player_id: "76561198000000000".to_owned(),
            title: "Owned capture".to_owned(),
            start_tick: 100,
            end_tick: 200,
            pre_roll_seconds: 0.0,
            post_roll_seconds: 0.0,
            victim_pov: false,
            camera_style: vibe_cs_domain::HlaeCameraStyle::default(),
            camera_keys: Vec::new(),
            presentation: None,
        }],
        current_index: 0,
        progress: 0.0,
        message: "capture interrupted".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };

    let owned = recording_activity(&job, true, Some(project_id));
    let unbound = recording_activity(&job, true, None);

    assert_eq!(owned.context_id, Some(demo_id.to_string()));
    assert_eq!(owned.project_id, Some(project_id.to_string()));
    assert_eq!(unbound.context_id, Some(demo_id.to_string()));
    assert_eq!(unbound.project_id, None);
}

#[test]
fn recording_retry_action_is_exposed_only_for_a_proven_latest_attempt() {
    let now = Utc::now();
    let job = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Failed,
        items: vec![vibe_cs_domain::RecordingRequest {
            id: Some(Uuid::new_v4()),
            demo_id: Uuid::new_v4(),
            highlight_id: None,
            player_id: "76561198000000000".to_owned(),
            title: "Retryable capture".to_owned(),
            start_tick: 100,
            end_tick: 200,
            pre_roll_seconds: 0.0,
            post_roll_seconds: 0.0,
            victim_pov: false,
            camera_style: vibe_cs_domain::HlaeCameraStyle::default(),
            camera_keys: Vec::new(),
            presentation: None,
        }],
        current_index: 0,
        progress: 0.0,
        message: "capture interrupted".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };

    let retryable = recording_activity(&job, true, None);
    let superseded = recording_activity(&job, false, None);

    assert_eq!(
        retryable.available_actions,
        vec![ActivityAction::RetryRecording, ActivityAction::OpenOutputs]
    );
    assert_eq!(
        superseded.available_actions,
        vec![ActivityAction::OpenOutputs]
    );
}

#[test]
fn analysis_actions_and_public_status_follow_exact_attempt_truth() {
    let completed = analysis_run(
        AnalysisRunStatus::Completed,
        vibe_cs_domain::AnalysisRunStage::Completed,
    );
    let with_result = analysis_activity(completed.clone(), "Demo".to_owned(), false, true);
    let without_result = analysis_activity(completed, "Demo".to_owned(), false, false);
    assert_eq!(
        with_result.available_actions,
        [ActivityAction::OpenAnalysis, ActivityAction::OpenLibrary]
    );
    assert_eq!(
        without_result.available_actions,
        [ActivityAction::OpenLibrary]
    );

    let interrupted = analysis_activity(
        analysis_run(
            AnalysisRunStatus::Interrupted,
            vibe_cs_domain::AnalysisRunStage::Interrupted,
        ),
        "Demo".to_owned(),
        true,
        false,
    );
    assert_eq!(interrupted.status, ActivityStatus::Failed);
    assert_eq!(interrupted.stage.as_deref(), Some("interrupted"));
    assert_eq!(
        interrupted.available_actions,
        [ActivityAction::RetryAnalysis, ActivityAction::OpenLibrary]
    );
}

#[test]
fn cancelled_analysis_activity_is_not_presented_as_a_failure() {
    let cancelled = analysis_activity(
        analysis_run(
            AnalysisRunStatus::Cancelled,
            vibe_cs_domain::AnalysisRunStage::Cancelled,
        ),
        "Demo".to_owned(),
        true,
        false,
    );

    assert_eq!(cancelled.status, ActivityStatus::Cancelled);
    assert_eq!(cancelled.stage.as_deref(), Some("cancelled"));
    assert_eq!(cancelled.error, None);
    assert_eq!(
        cancelled.available_actions,
        [ActivityAction::RetryAnalysis, ActivityAction::OpenLibrary]
    );
}

#[test]
fn active_analysis_activity_exposes_exact_run_cancellation() {
    let active = analysis_activity(
        analysis_run(
            AnalysisRunStatus::Running,
            vibe_cs_domain::AnalysisRunStage::ParserRunning,
        ),
        "Demo".to_owned(),
        false,
        false,
    );

    assert_eq!(
        active.available_actions,
        [ActivityAction::Cancel, ActivityAction::OpenLibrary]
    );
}
