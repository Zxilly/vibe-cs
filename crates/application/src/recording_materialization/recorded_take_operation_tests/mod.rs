mod lifecycle;
mod recovery;

use super::*;
use serde_json::json;
use vibe_cs_domain::{
    JobStatus, Project, ProjectEditLease, RecordedClip, RecordingJob, TimelineClip,
    TimelineClipMaterializationState,
};

pub(super) async fn recording_fixture(storage: &vibe_cs_storage::Storage) -> Project {
    let story_id = Uuid::new_v4();
    let project = serde_json::from_value(json!({
        "id":Uuid::new_v4(),"name":"Recording reconciliation","revision":1,
        "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":6.0,
            "story_track_id":story_id,"tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,
                "muted":false,"solo":false,"volume":1.0,"pan":0.0,"keyframes":[],"locked":false,"hidden":false,
                "clips":[{"id":Uuid::new_v4(),"name":"NiKo","capture_intent":{
                    "demo_id":Uuid::new_v4(),"highlight_id":null,"player_id":"76561198041683378",
                    "start_tick":171_405,"end_tick":171_789,"pre_roll_seconds":0.0,
                    "post_roll_seconds":0.0,"victim_pov":false,"camera_style":"pov","presentation":null},
                "material":{"kind":"planned"},
                "placement":{"start":0.0,"duration":6.0,"source_in":0.0,"source_out":6.0,
                    "speed":1.0,"reverse":false,"frame_hold_source_time":null,"volume":1.0,"pan":0.0,"enabled":true},
                "transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation":0.0,"opacity":1.0},
                "effects":[],"transitions":{"video_in":null,"video_out":null,"audio_in":null,"audio_out":null},
                "text":null,"metadata":{},"group_id":null,"link_group_id":null,"keyframes":[],"speed_segments":[]}]}],
            "markers":[],"settings":{"source_demo_ids":[],"ripple_sequence_markers":false,"use_media_proxies":false}},
        "created_at":Utc::now(),"updated_at":Utc::now()
    })).expect("Project");
    storage.create_project(project).await.unwrap()
}

pub(super) async fn completed_recording(
    state: &AppState,
    directory: &std::path::Path,
    project: &Project,
) -> RecordingJob {
    let clip = &project.document.tracks[0].clips[0];
    let id = Uuid::new_v4();
    let path = directory.join(format!("{id}.mp4"));
    std::fs::write(&path, b"published recorder output").unwrap();
    let job = RecordingJob {
        id,
        retry_of: None,
        status: JobStatus::Completed,
        items: vec![
            clip.capture_intent
                .clone()
                .unwrap()
                .into_recording_request(clip.id, &clip.name),
        ],
        current_index: 1,
        progress: 1.0,
        message: "Complete".to_owned(),
        outputs: vec![RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_string_lossy().into_owned(),
            title: clip.name.clone(),
            duration_seconds: 6.0,
            demo_id: Some(clip.capture_intent.as_ref().unwrap().demo_id),
            player_name: None,
            category: "pov".to_owned(),
            tags: Vec::new(),
            metadata: json!({"request_id":clip.id}),
            created_at: Utc::now(),
        }],
        error_code: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    state.storage.put_recording_job(job.clone()).await.unwrap();
    state
        .storage
        .bind_project_recording_run(id, project.id)
        .await
        .unwrap();
    job
}

pub(super) async fn hide_capture_hud(state: &AppState, project: Project) -> Project {
    let mut clip = project.document.tracks[0].clips[0].clone();
    clip.capture_intent.as_mut().unwrap().presentation =
        Some(vibe_cs_domain::RecordingPresentation {
            show_hud: false,
            ..Default::default()
        });
    state
        .storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project.id,
                base_revision: project.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Hide capture HUD".to_owned(),
                operations: vec![ProjectEditOperation::ReplaceClip {
                    clip_id: clip.id,
                    clip: Box::new(clip),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap()
        .0
}

pub(super) async fn wait_for_owner(state: &AppState, id: Uuid) {
    tokio::time::timeout(Duration::from_secs(4), async {
        while state.recording_materializations.lock().await.contains(&id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("materialization owner completes");
}
