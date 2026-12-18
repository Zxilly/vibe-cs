use super::{
    ActivityKind, ActivityQuery, ActivitySource, ActivityState, Storage, analysis_demo,
    create_export_project,
};

#[tokio::test]
async fn exact_recording_activity_reads_retryability_from_the_same_durable_lineage() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let parent_id = uuid::Uuid::new_v4();
    let request = vibe_cs_domain::RecordingRequest {
        id: Some(uuid::Uuid::new_v4()),
        demo_id: uuid::Uuid::new_v4(),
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
    };
    let attempt = |id, retry_of| vibe_cs_domain::RecordingJob {
        id,
        retry_of,
        status: vibe_cs_domain::JobStatus::Failed,
        items: vec![request.clone()],
        current_index: 0,
        progress: 0.0,
        message: "capture interrupted".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };
    storage
        .put_recording_job(attempt(parent_id, None))
        .await
        .expect("parent job");

    assert!(matches!(
        storage
            .get_activity(ActivityKind::Recording, parent_id)
            .await
            .expect("retryable parent"),
        Some(ActivitySource::Recording { job, retryable: true, .. }) if job.id == parent_id
    ));

    storage
        .put_recording_job(attempt(uuid::Uuid::new_v4(), Some(parent_id)))
        .await
        .expect("retry child");
    assert!(matches!(
        storage
            .get_activity(ActivityKind::Recording, parent_id)
            .await
            .expect("claimed parent"),
        Some(ActivitySource::Recording { job, retryable: false, .. }) if job.id == parent_id
    ));
}

#[tokio::test]
async fn recording_activity_names_its_owning_project_on_feed_and_exact_reads() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let project_id = create_export_project(&storage).await;
    let now = chrono::Utc::now();
    let recording = |id| vibe_cs_domain::RecordingJob {
        id,
        retry_of: None,
        status: vibe_cs_domain::JobStatus::Failed,
        items: vec![vibe_cs_domain::RecordingRequest {
            id: Some(uuid::Uuid::new_v4()),
            demo_id: uuid::Uuid::new_v4(),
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
    let owned_id = uuid::Uuid::new_v4();
    let unbound_id = uuid::Uuid::new_v4();
    storage
        .put_recording_job(recording(owned_id))
        .await
        .expect("owned job");
    storage
        .bind_project_recording_run(owned_id, project_id)
        .await
        .expect("bind owned job");
    storage
        .put_recording_job(recording(unbound_id))
        .await
        .expect("unbound job");

    let owner_of = |source: &ActivitySource| match source {
        ActivitySource::Recording {
            job, project_id, ..
        } => Some((job.id, *project_id)),
        _ => None,
    };
    let page = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: None,
            kind: Some(ActivityKind::Recording),
            state: None,
            page: 1,
            page_size: 10,
        })
        .await
        .expect("recording feed");
    let mut owners = page.items.iter().filter_map(owner_of).collect::<Vec<_>>();
    owners.sort_by_key(|(id, _)| *id);
    let mut expected = vec![(owned_id, Some(project_id)), (unbound_id, None)];
    expected.sort_by_key(|(id, _)| *id);
    assert_eq!(owners, expected);

    // The cross-kind page plan reads the same owner as the single-kind one.
    let all = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: None,
            kind: None,
            state: None,
            page: 1,
            page_size: 10,
        })
        .await
        .expect("cross-kind feed");
    assert!(
        all.items
            .iter()
            .filter_map(owner_of)
            .any(|owner| owner == (owned_id, Some(project_id)))
    );

    let owned = storage
        .get_activity(ActivityKind::Recording, owned_id)
        .await
        .expect("owned read")
        .expect("owned row");
    assert_eq!(owner_of(&owned), Some((owned_id, Some(project_id))));
    let unbound = storage
        .get_activity(ActivityKind::Recording, unbound_id)
        .await
        .expect("unbound read")
        .expect("unbound row");
    assert_eq!(owner_of(&unbound), Some((unbound_id, None)));
}

#[tokio::test]
async fn exact_download_activity_keeps_owner_and_retryability_bound_to_one_snapshot() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let job_id = uuid::Uuid::new_v4();
    let match_record_id = "76561198000000000:exact-download";
    storage
        .put_steam_matches(vec![vibe_cs_domain::SteamMatchRecord {
            id: match_record_id.to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "exact-download".to_owned(),
            outcome_id: "exact-download-outcome".to_owned(),
            token: 7,
            map_name: Some("de_mirage".to_owned()),
            played_at: Some(now),
            score: None,
            result: vibe_cs_domain::MatchHistoryResult::Unknown,
            demo_status: vibe_cs_domain::MatchDemoStatus::Failed,
            demo_id: None,
            last_error: Some("network".to_owned()),
            synced_at: now,
            updated_at: now,
        }])
        .await
        .expect("put match activity owner");
    storage
        .put_match_download_job(vibe_cs_domain::MatchDownloadJob {
            id: job_id,
            match_record_id: match_record_id.to_owned(),
            status: vibe_cs_domain::MatchDownloadStatus::Failed,
            downloaded_bytes: 0,
            total_bytes: None,
            progress: 0.0,
            demo_id: None,
            error: Some("network".to_owned()),
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("put failed download");

    assert!(matches!(
        storage
            .get_activity(ActivityKind::Download, job_id)
            .await
            .expect("exact download"),
        Some(ActivitySource::Download {
            job,
            retryable: true,
            owner_steam_id: Some(owner),
        }) if job.id == job_id && owner == "76561198000000000"
    ));
}

#[tokio::test]
async fn exact_analysis_activity_preserves_interrupted_stage_and_retry_truth() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = uuid::Uuid::new_v4();
    storage
        .put_demo(analysis_demo(
            demo_id,
            vibe_cs_domain::DemoStatus::Discovered,
        ))
        .await
        .expect("put analysis demo");
    let run_id = storage
        .start_analysis_run(demo_id)
        .await
        .expect("start run")
        .run
        .id;
    storage
        .recover_orphaned_analysis_runs()
        .await
        .expect("interrupt run");

    assert!(matches!(
        storage
            .get_activity(ActivityKind::Analysis, run_id)
            .await
            .expect("exact analysis"),
        Some(ActivitySource::Analysis {
            run,
            demo,
            retryable: true,
            result_available: false,
        }) if run.id == run_id
            && run.status == vibe_cs_domain::AnalysisRunStatus::Interrupted
            && demo.id == demo_id
    ));
}

#[tokio::test]
async fn activity_recording_retryability_tracks_the_latest_durable_attempt() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let parent_id = uuid::Uuid::new_v4();
    let request = vibe_cs_domain::RecordingRequest {
        id: Some(uuid::Uuid::new_v4()),
        demo_id: uuid::Uuid::new_v4(),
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
    };
    let attempt = |id, retry_of| vibe_cs_domain::RecordingJob {
        id,
        retry_of,
        status: vibe_cs_domain::JobStatus::Failed,
        items: vec![request.clone()],
        current_index: 0,
        progress: 0.0,
        message: "capture interrupted".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };
    storage
        .put_recording_job(attempt(parent_id, None))
        .await
        .expect("parent job");
    let query = ActivityQuery {
        project_id: None,
        search: Some(format!("recording:{parent_id}")),
        kind: Some(ActivityKind::Recording),
        state: None,
        page: 1,
        page_size: 10,
    };

    let initial = storage
        .query_activities(query.clone())
        .await
        .expect("initial activity");
    assert!(matches!(
        initial.items.as_slice(),
        [ActivitySource::Recording { job, retryable: true, .. }] if job.id == parent_id
    ));

    storage
        .put_recording_job(attempt(uuid::Uuid::new_v4(), Some(parent_id)))
        .await
        .expect("retry child");
    let superseded = storage
        .query_activities(query)
        .await
        .expect("superseded activity");
    assert!(matches!(
        superseded.items.as_slice(),
        [ActivitySource::Recording { job, retryable: false, .. }] if job.id == parent_id
    ));
}

#[tokio::test]
async fn interrupted_analysis_is_failed_in_summary_and_state_filters() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = uuid::Uuid::new_v4();
    storage
        .put_demo(vibe_cs_domain::DemoRecord {
            id: demo_id,
            path: "C:/demos/interrupted.dem".to_owned(),
            file_name: "interrupted.dem".to_owned(),
            display_name: "Interrupted analysis".to_owned(),
            source: "local".to_owned(),
            status: vibe_cs_domain::DemoStatus::Discovered,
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
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        })
        .await
        .expect("put demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage.recover_orphaned_analysis_runs().await.unwrap();

    let failed = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: Some(format!("analysis:{run_id}")),
            kind: Some(ActivityKind::Analysis),
            state: Some(ActivityState::Failed),
            page: 1,
            page_size: 10,
        })
        .await
        .unwrap();
    assert_eq!(failed.summary.failed, 1);
    assert_eq!(failed.total, 1);
    assert!(matches!(
        failed.items.as_slice(),
        [ActivitySource::Analysis { run, .. }]
            if run.status == vibe_cs_domain::AnalysisRunStatus::Interrupted
    ));

    let active = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: Some(format!("analysis:{run_id}")),
            kind: Some(ActivityKind::Analysis),
            state: Some(ActivityState::Active),
            page: 1,
            page_size: 10,
        })
        .await
        .unwrap();
    assert_eq!(active.total, 0);
}

#[tokio::test]
async fn cancelled_analysis_is_a_retryable_first_class_activity_state() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let demo_id = uuid::Uuid::new_v4();
    storage
        .put_demo(analysis_demo(
            demo_id,
            vibe_cs_domain::DemoStatus::Discovered,
        ))
        .await
        .expect("put analysis demo");
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
    storage.cancel_analysis_run(run_id).await.unwrap();

    let cancelled = storage
        .query_activities(ActivityQuery {
            project_id: None,
            search: Some(format!("analysis:{run_id}")),
            kind: Some(ActivityKind::Analysis),
            state: Some(ActivityState::Cancelled),
            page: 1,
            page_size: 10,
        })
        .await
        .expect("cancelled activity");

    assert_eq!(cancelled.total, 1);
    assert_eq!(cancelled.summary.cancelled, 1);
    assert_eq!(
        cancelled.summary.total,
        cancelled.summary.active
            + cancelled.summary.failed
            + cancelled.summary.completed
            + cancelled.summary.cancelled
    );
    assert!(matches!(
        cancelled.items.as_slice(),
        [ActivitySource::Analysis {
            run,
            retryable: true,
            result_available: false,
            ..
        }] if run.id == run_id
            && run.status == vibe_cs_domain::AnalysisRunStatus::Cancelled
    ));
}
