mod plans;
mod retryability;

use super::*;
use crate::ExportJobRecord;

pub(super) fn analysis_demo(
    id: uuid::Uuid,
    status: vibe_cs_domain::DemoStatus,
) -> vibe_cs_domain::DemoRecord {
    let now = chrono::Utc::now();
    vibe_cs_domain::DemoRecord {
        id,
        path: format!("C:/demos/{id}.dem"),
        file_name: format!("{id}.dem"),
        display_name: "Analysis activity".to_owned(),
        source: "local".to_owned(),
        status,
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

pub(super) async fn complete_analysis(storage: &Storage, demo_id: uuid::Uuid) -> uuid::Uuid {
    let fingerprint = vibe_cs_domain::AnalysisInputFingerprint {
        sha256: "a".repeat(64),
        size: 512,
    };
    let run_id = storage.start_analysis_run(demo_id).await.unwrap().run.id;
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
    storage
        .complete_analysis_run(
            run_id,
            vibe_cs_domain::MatchAnalysis {
                demo_id,
                map_name: "de_mirage".to_owned(),
                tick_rate: 64.0,
                duration_seconds: 1.0,
                verified_total_ticks: None,
                timeline_events: std::collections::BTreeMap::new(),
                teams: Vec::new(),
                players: Vec::new(),
                rounds: Vec::new(),
                highlights: Vec::new(),
            },
            fingerprint,
        )
        .await
        .unwrap();
    run_id
}

pub(super) async fn create_export_project(storage: &Storage) -> uuid::Uuid {
    let now = chrono::Utc::now();
    let project_id = uuid::Uuid::new_v4();
    let story_track_id = uuid::Uuid::new_v4();
    storage
        .create_project(vibe_cs_domain::Project {
            id: project_id,
            name: "Export owner".to_owned(),
            revision: 1,
            document: vibe_cs_domain::EditingDocument {
                width: 1920,
                height: 1080,
                fps: 60,
                duration_seconds: 0.0,
                story_track_id,
                tracks: vec![vibe_cs_domain::TimelineTrack {
                    id: story_track_id,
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
                    clips: Vec::new(),
                }],
                markers: Vec::new(),
                settings: vibe_cs_domain::EditingDocumentSettings::default(),
            },
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("create export Project");
    project_id
}

#[tokio::test]
async fn project_activity_filter_scopes_rows_counts_and_summary_before_paging() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let project_a = create_export_project(&storage).await;
    let project_b = create_export_project(&storage).await;
    let now = chrono::Utc::now();
    let recording_id = uuid::Uuid::new_v4();
    storage
        .put_recording_job(vibe_cs_domain::RecordingJob {
            id: recording_id,
            retry_of: None,
            status: vibe_cs_domain::JobStatus::Running,
            items: vec![],
            current_index: 0,
            progress: 0.0,
            message: String::new(),
            outputs: vec![],
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("put recording");
    storage
        .bind_project_recording_run(recording_id, project_a)
        .await
        .expect("bind recording");
    for (project_id, status) in [
        (project_a, vibe_cs_domain::JobStatus::Completed),
        (project_b, vibe_cs_domain::JobStatus::Failed),
    ] {
        storage
            .put_export_job(ExportJobRecord {
                kind: "project".to_owned(),
                job: vibe_cs_domain::ExportJob {
                    id: uuid::Uuid::new_v4(),
                    project_id,
                    project_revision: 1,
                    range_start_seconds: 0.0,
                    range_end_seconds: 1.0,
                    status,
                    progress: 0.0,
                    output_path: "C:/exports/scoped.mp4".to_owned(),
                    error: None,
                    error_code: None,
                    created_at: now,
                    updated_at: now,
                },
            })
            .await
            .expect("put export");
    }
    let query = ActivityQuery {
        project_id: Some(project_a),
        search: None,
        kind: None,
        state: None,
        page: 1,
        page_size: 1,
    };
    let first = storage
        .query_activities(query.clone())
        .await
        .expect("first project page");
    assert_eq!(first.total, 2);
    assert_eq!(first.items.len(), 1);
    assert_eq!(
        first.summary,
        ActivitySummary {
            total: 2,
            active: 1,
            completed: 1,
            failed: 0,
            cancelled: 0
        }
    );
    let second = storage
        .query_activities(ActivityQuery {
            page: 2,
            ..query.clone()
        })
        .await
        .expect("second project page");
    assert_eq!(second.total, 2);
    assert_eq!(second.items.len(), 1);
    assert_ne!(first.items, second.items);
    let only_recording = storage
        .query_activities(ActivityQuery {
            kind: Some(ActivityKind::Recording),
            ..query.clone()
        })
        .await
        .expect("recording filter");
    assert_eq!(only_recording.total, 1);
    assert_eq!(only_recording.summary, first.summary);
    assert!(
        matches!(only_recording.items.as_slice(), [ActivitySource::Recording { job, .. }] if job.id == recording_id)
    );
    let other = storage
        .query_activities(ActivityQuery {
            project_id: Some(project_b),
            ..query
        })
        .await
        .expect("other project");
    assert_eq!(other.total, 1);
    assert_eq!(
        other.summary,
        ActivitySummary {
            total: 1,
            active: 0,
            completed: 0,
            failed: 1,
            cancelled: 0
        }
    );
}

#[tokio::test]
async fn activity_search_accepts_each_copyable_exact_activity_id() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let recording_id = uuid::Uuid::new_v4();
    let export_id = uuid::Uuid::new_v4();
    let export_project_id = create_export_project(&storage).await;
    let download_id = uuid::Uuid::new_v4();
    let analysis_demo_id = uuid::Uuid::new_v4();
    let match_record_id = "76561198000000000:copied-id";

    storage
        .put_recording_job(vibe_cs_domain::RecordingJob {
            id: recording_id,
            retry_of: None,
            status: vibe_cs_domain::JobStatus::Running,
            items: vec![],
            current_index: 0,
            progress: 0.0,
            message: "recording.stage.capturing".to_owned(),
            outputs: vec![],
            error_code: None,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("put recording activity");
    storage
        .put_export_job(ExportJobRecord {
            kind: "editor".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: export_id,
                project_id: export_project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: vibe_cs_domain::JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/copied-id.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put export activity");
    storage
        .put_steam_matches(vec![vibe_cs_domain::SteamMatchRecord {
            id: match_record_id.to_owned(),
            steam_id: "76561198000000000".to_owned(),
            match_id: "copied-id".to_owned(),
            outcome_id: "copied-id-outcome".to_owned(),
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
            id: download_id,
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
        .expect("put download activity");
    storage
        .put_demo(vibe_cs_domain::DemoRecord {
            id: analysis_demo_id,
            path: "C:/demos/copied-id.dem".to_owned(),
            file_name: "copied-id.dem".to_owned(),
            display_name: "Copied ID analysis".to_owned(),
            source: "local".to_owned(),
            status: vibe_cs_domain::DemoStatus::Failed,
            map_name: None,
            match_date: None,
            duration_seconds: None,
            total_rounds: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            player_names: vec![],
            remark: String::new(),
            content_sha256: Some("a".repeat(64)),
            file_size: 512,
            created_at: now,
            updated_at: now,
        })
        .await
        .expect("put analysis activity");
    let analysis_id = storage
        .start_analysis_run(analysis_demo_id)
        .await
        .expect("start analysis activity")
        .run
        .id;

    for (exact_id, expected_kind) in [
        (format!("recording:{recording_id}"), ActivityKind::Recording),
        (format!("export:{export_id}"), ActivityKind::Export),
        (format!("download:{download_id}"), ActivityKind::Download),
        (format!("analysis:{analysis_id}"), ActivityKind::Analysis),
    ] {
        let page = storage
            .query_activities(ActivityQuery {
                project_id: None,
                search: Some(exact_id.clone()),
                kind: None,
                state: None,
                page: 1,
                page_size: 10,
            })
            .await
            .expect("search exact activity id");

        assert_eq!(page.total, 1, "copied activity id {exact_id} must resolve");
        assert!(
            matches!(
                (expected_kind, page.items.as_slice()),
                (ActivityKind::Recording, [ActivitySource::Recording { job, .. }])
                    if job.id == recording_id
            ) || matches!(
                (expected_kind, page.items.as_slice()),
                (ActivityKind::Export, [ActivitySource::Export { record, .. }])
                    if record.job.id == export_id
            ) || matches!(
                (expected_kind, page.items.as_slice()),
                (ActivityKind::Download, [ActivitySource::Download { job, .. }])
                    if job.id == download_id
            ) || matches!(
                (expected_kind, page.items.as_slice()),
                (ActivityKind::Analysis, [ActivitySource::Analysis { run, demo, retryable: false, result_available: false }])
                    if run.id == analysis_id && demo.id == analysis_demo_id
            ),
            "copied activity id {exact_id} resolved to the wrong activity: {page:#?}"
        );
    }
}

#[tokio::test]
async fn exact_activity_read_resolves_only_the_requested_kind_and_job_id() {
    let storage = Storage::open_in_memory().await.expect("open storage");
    let now = chrono::Utc::now();
    let export_id = uuid::Uuid::new_v4();
    let export_project_id = create_export_project(&storage).await;
    storage
        .put_export_job(ExportJobRecord {
            kind: "editor".to_owned(),
            job: vibe_cs_domain::ExportJob {
                id: export_id,
                project_id: export_project_id,
                project_revision: 1,
                range_start_seconds: 0.0,
                range_end_seconds: 1.0,
                status: vibe_cs_domain::JobStatus::Completed,
                progress: 1.0,
                output_path: "C:/exports/exact.mp4".to_owned(),
                error: None,
                error_code: None,
                created_at: now,
                updated_at: now,
            },
        })
        .await
        .expect("put export activity");

    assert!(matches!(
        storage
            .get_activity(ActivityKind::Export, export_id)
            .await
            .expect("exact export activity"),
        Some(ActivitySource::Export { record, project_name })
            if record.job.id == export_id && project_name == "Export owner"
    ));
    assert!(
        storage
            .get_activity(ActivityKind::Recording, export_id)
            .await
            .expect("wrong-kind lookup")
            .is_none(),
        "an exact lookup must not search another activity source"
    );
}
