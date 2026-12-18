//! Incremental capture reuse: repeated deliveries only record what changed.

use super::*;
use chrono::Utc;
use serde_json::json;
use vibe_cs_domain::{
    AppConfig, HlaeCameraStyle, MediaProxyStatus, RecordedClip, RecordingDefaults,
    RecordingPresentation, TimelineClip,
};

fn clip_json(id: Uuid, start: f64, start_tick: u64) -> serde_json::Value {
    json!({"id":id,"name":format!("Shot {start_tick}"),"capture_intent":{
            "demo_id":Uuid::nil(),"highlight_id":null,"player_id":"76561198041683378",
            "start_tick":start_tick,"end_tick":start_tick + 384,"pre_roll_seconds":0.0,
            "post_roll_seconds":0.0,"victim_pov":false,"camera_style":"pov","presentation":null},
        "material":{"kind":"planned"},
        "placement":{"start":start,"duration":6.0,"source_in":0.0,"source_out":6.0,
            "speed":1.0,"reverse":false,"frame_hold_source_time":null,"volume":1.0,"pan":0.0,"enabled":true},
        "transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation":0.0,"opacity":1.0},
        "effects":[],"transitions":{"video_in":null,"video_out":null,"audio_in":null,"audio_out":null},
        "text":null,"metadata":{},"group_id":null,"link_group_id":null,"keyframes":[],"speed_segments":[]})
}

/// Two recorded shots whose Takes point at real media files.
async fn recorded_project(storage: &Storage, directory: &std::path::Path) -> Project {
    let story_id = Uuid::new_v4();
    let mut project: Project = serde_json::from_value(json!({
        "id":Uuid::new_v4(),"name":"Incremental capture","revision":1,
        "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":12.0,
            "story_track_id":story_id,"tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,
                "muted":false,"solo":false,"volume":1.0,"pan":0.0,"keyframes":[],"locked":false,"hidden":false,
                "clips":[clip_json(Uuid::new_v4(), 0.0, 171_405), clip_json(Uuid::new_v4(), 6.0, 180_000)]}],
            "markers":[],"settings":{"source_demo_ids":[],"ripple_sequence_markers":false,"use_media_proxies":false}},
        "created_at":Utc::now(),"updated_at":Utc::now()
    }))
    .expect("Project");
    for clip in &mut project.document.tracks[0].clips {
        let take_id = Uuid::new_v4();
        let path = directory.join(format!("{take_id}.mp4"));
        std::fs::write(&path, b"recorded take").unwrap();
        storage
            .put_asset(MediaAsset {
                id: take_id,
                project_id: None,
                path: path.to_string_lossy().into_owned(),
                name: clip.name.clone(),
                kind: "video".to_owned(),
                duration_seconds: Some(6.0),
                width: None,
                height: None,
                file_size: 13,
                has_audio: true,
                proxy_path: None,
                proxy_status: MediaProxyStatus::NotRequested,
                waveform: None,
                metadata_status: MediaMetadataStatus::Ready,
                markers: Vec::new(),
                created_at: Utc::now(),
            })
            .await
            .unwrap();
        *clip = clip
            .with_recorded_take(take_id, take_id, 6.0, &RecordingDefaults::default())
            .unwrap();
    }
    project
}

fn clip_mut(project: &mut Project, index: usize) -> &mut TimelineClip {
    &mut project.document.tracks[0].clips[index]
}

async fn take_path(storage: &Storage, project: &Project, index: usize) -> std::path::PathBuf {
    let TimelineClipMaterial::Take { asset_id, .. } =
        project.document.tracks[0].clips[index].material
    else {
        panic!("recorded Take");
    };
    storage
        .get_asset(asset_id)
        .await
        .unwrap()
        .unwrap()
        .path
        .into()
}

async fn requested_clips(storage: &Storage, project: Project, selected: &[Uuid]) -> Vec<Uuid> {
    let delivery = ProjectDelivery::resolve(storage, project).await.unwrap();
    delivery
        .recording_requests(&selected.iter().copied().collect())
        .unwrap()
        .into_iter()
        .map(|request| request.id.expect("clip identity"))
        .collect()
}

async fn fixture() -> (tempfile::TempDir, Storage, Project) {
    let directory = tempfile::tempdir().unwrap();
    let storage = Storage::open_in_memory().await.unwrap();
    let project = recorded_project(&storage, directory.path()).await;
    (directory, storage, project)
}

#[tokio::test]
async fn repeated_delivery_reuses_every_current_take() {
    let (_directory, storage, project) = fixture().await;
    let delivery = ProjectDelivery::resolve(&storage, project.clone())
        .await
        .unwrap();
    assert!(delivery.is_ready());
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await.len(),
        0
    );
    // A second export reads the same evidence and still records nothing.
    assert_eq!(requested_clips(&storage, project, &[]).await.len(), 0);
}

#[tokio::test]
async fn post_only_edits_reuse_recorded_takes() {
    let (_directory, storage, mut project) = fixture().await;
    let clip = clip_mut(&mut project, 0);
    clip.name = "Renamed in post".to_owned();
    clip.transform.x = 120.0;
    clip.transform.opacity = 0.5;
    clip.placement.source_in = 1.0;
    clip.placement.duration = 4.0;
    clip.placement.volume = 0.25;
    let clip = clip_mut(&mut project, 1);
    clip.placement.start = 4.0;
    let delivery = ProjectDelivery::resolve(&storage, project.clone())
        .await
        .unwrap();
    assert_eq!(delivery.blockers.len(), 0);
    assert_eq!(requested_clips(&storage, project, &[]).await.len(), 0);
}

#[tokio::test]
async fn camera_edit_records_only_the_edited_clip() {
    let (_directory, storage, mut project) = fixture().await;
    let edited = project.document.tracks[0].clips[1].id;
    clip_mut(&mut project, 1)
        .capture_intent
        .as_mut()
        .unwrap()
        .camera_style = HlaeCameraStyle::Orbit;
    assert_eq!(requested_clips(&storage, project, &[]).await, vec![edited]);
}

#[tokio::test]
async fn presentation_edit_records_only_the_edited_clip() {
    let (_directory, storage, mut project) = fixture().await;
    let edited = project.document.tracks[0].clips[0].id;
    clip_mut(&mut project, 0)
        .capture_intent
        .as_mut()
        .unwrap()
        .presentation = Some(RecordingPresentation {
        show_hud: false,
        ..Default::default()
    });
    assert_eq!(requested_clips(&storage, project, &[]).await, vec![edited]);
}

#[tokio::test]
async fn source_edits_record_only_the_edited_clip() {
    let (_directory, storage, mut project) = fixture().await;
    let edited = project.document.tracks[0].clips[0].id;
    let intent = clip_mut(&mut project, 0).capture_intent.as_mut().unwrap();
    intent.start_tick -= 64;
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await,
        vec![edited]
    );
    let mut other_demo = project.clone();
    clip_mut(&mut other_demo, 0).capture_intent = project.document.tracks[0].clips[1]
        .capture_intent
        .clone()
        .map(|mut intent| {
            intent.demo_id = Uuid::new_v4();
            intent
        });
    let edited = other_demo.document.tracks[0].clips[0].id;
    assert_eq!(
        requested_clips(&storage, other_demo, &[]).await,
        vec![edited]
    );
}

#[tokio::test]
async fn missing_take_file_is_a_blocker_the_plan_records() {
    let (_directory, storage, project) = fixture().await;
    let missing = project.document.tracks[0].clips[0].id;
    std::fs::remove_file(take_path(&storage, &project, 0).await).unwrap();
    let delivery = ProjectDelivery::resolve(&storage, project.clone())
        .await
        .unwrap();
    assert!(!delivery.is_ready());
    assert_eq!(
        delivery.blockers,
        vec![(missing, TimelineClipMaterializationState::Stale)]
    );
    assert_eq!(requested_clips(&storage, project, &[]).await, vec![missing]);
}

#[tokio::test]
async fn explicit_selection_intersects_recordable_blockers() {
    let (_directory, storage, mut project) = fixture().await;
    let first = project.document.tracks[0].clips[0].id;
    let second = project.document.tracks[0].clips[1].id;
    std::fs::remove_file(take_path(&storage, &project, 0).await).unwrap();
    clip_mut(&mut project, 1).material = TimelineClipMaterial::Planned;
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await,
        vec![first, second]
    );
    assert_eq!(
        requested_clips(&storage, project, &[second]).await,
        vec![second]
    );
    // Selecting a reusable clip never schedules a capture for it.
    let (_other_directory, other_storage, current) = fixture().await;
    let current_first = current.document.tracks[0].clips[0].id;
    assert_eq!(
        requested_clips(&other_storage, current, &[current_first])
            .await
            .len(),
        0
    );
}

#[tokio::test]
async fn range_ending_at_next_clip_skips_its_missing_take() {
    let (_directory, storage, project) = fixture().await;
    std::fs::remove_file(take_path(&storage, &project, 1).await).unwrap();
    let delivery = ProjectDelivery::resolve(&storage, project).await.unwrap();
    assert!(!delivery.is_ready());
    assert!(delivery.for_range(Some(0.0), Some(6.0)).is_ready());
}

#[tokio::test]
async fn global_recording_spec_change_invalidates_stale_takes_in_delivery() {
    let (_directory, storage, project) = fixture().await;
    let first = project.document.tracks[0].clips[0].id;
    let second = project.document.tracks[0].clips[1].id;

    // Changing global resolution invalidates every recorded take.
    let mut config = AppConfig::default();
    config.recording.resolution = "1280x720".to_owned();
    storage.put_config(config.clone()).await.unwrap();
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await,
        vec![first, second]
    );

    // Changing back restores readiness; changing FPS or HUD invalidates again.
    config.recording.resolution = "1920x1080".to_owned();
    storage.put_config(config.clone()).await.unwrap();
    assert!(
        ProjectDelivery::resolve(&storage, project.clone())
            .await
            .unwrap()
            .is_ready()
    );

    config.recording.fps = 30;
    storage.put_config(config.clone()).await.unwrap();
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await,
        vec![first, second]
    );

    config.recording.fps = 60;
    config.recording.show_hud = false;
    storage.put_config(config).await.unwrap();
    assert_eq!(
        requested_clips(&storage, project, &[]).await,
        vec![first, second]
    );
}

#[tokio::test]
async fn storage_wide_take_cache_reuses_matching_takes_for_duplicated_and_reverted_clips() {
    let (directory, storage, mut project) = fixture().await;
    let defaults = RecordingDefaults::default();
    let original_clip = project.document.tracks[0].clips[0].clone();
    let original_intent = original_clip.capture_intent.clone().unwrap();
    let original_fp = original_intent.fingerprint(&defaults).unwrap();

    // Seed the referenced demo row so `recorded_clips.demo_id` FK holds.
    let now = Utc::now();
    storage
        .put_demo(vibe_cs_domain::DemoRecord {
            id: original_intent.demo_id,
            path: directory
                .path()
                .join("match.dem")
                .to_string_lossy()
                .into_owned(),
            file_name: "match.dem".to_owned(),
            display_name: "Match".to_owned(),
            source: "manual".to_owned(),
            status: vibe_cs_domain::DemoStatus::Ready,
            map_name: Some("de_inferno".to_owned()),
            match_date: None,
            team_a_name: None,
            team_b_name: None,
            team_a_score: None,
            team_b_score: None,
            duration_seconds: Some(60.0),
            total_rounds: Some(1),
            file_size: 128,
            content_sha256: Some("b".repeat(64)),
            player_names: Vec::new(),
            remark: String::new(),
            created_at: now,
            updated_at: now,
        })
        .await
        .unwrap();

    // Persist a verified on-disk RecordedClip matching original_intent.
    let cached_id = Uuid::new_v4();
    let cached_path = directory.path().join("cached-take.mp4");
    std::fs::write(&cached_path, b"verified cached take bytes").unwrap();
    storage
        .put_recorded_clip(RecordedClip {
            id: cached_id,
            path: cached_path.to_string_lossy().into_owned(),
            title: original_clip.name.clone(),
            duration_seconds: 6.0,
            demo_id: Some(original_intent.demo_id),
            player_name: Some("NiKo".to_owned()),
            category: "pov".to_owned(),
            tags: Vec::new(),
            metadata: json!({
                "spec_fingerprint": original_fp,
            }),
            created_at: Utc::now(),
        })
        .await
        .unwrap();

    // Scenario 1: Duplicated / re-created planned clip with identical CaptureIntent.
    let mut duplicated = original_clip.clone();
    duplicated.id = Uuid::new_v4();
    duplicated.material = TimelineClipMaterial::Planned;
    duplicated.placement.start = 12.0;
    project.document.tracks[0].clips.push(duplicated.clone());
    project.document.duration_seconds = 18.0;

    // Scenario 2: Reverted camera clip whose attached Take has a stale fingerprint
    // from an intermediate Orbit edit, while its CaptureIntent is back to POV.
    let mut orbit_intent = original_intent.clone();
    orbit_intent.camera_style = HlaeCameraStyle::Orbit;
    let orbit_fp = orbit_intent.fingerprint(&defaults).unwrap();
    clip_mut(&mut project, 0).material = TimelineClipMaterial::Take {
        take_id: Uuid::new_v4(),
        asset_id: Uuid::new_v4(),
        capture_fingerprint: orbit_fp,
        media_duration_seconds: 6.0,
    };

    let delivery = ProjectDelivery::resolve(&storage, project.clone())
        .await
        .unwrap();
    assert!(
        delivery.is_ready(),
        "duplicated and reverted clips must reuse storage-wide cached take"
    );
    assert_eq!(delivery.blockers.len(), 0);
    assert_eq!(
        requested_clips(&storage, project.clone(), &[]).await.len(),
        0
    );

    // Removing the cached file on disk invalidates the cache reuse immediately.
    std::fs::remove_file(&cached_path).unwrap();
    let after_delete = ProjectDelivery::resolve(&storage, project).await.unwrap();
    assert!(!after_delete.is_ready());
    assert_eq!(after_delete.blockers.len(), 2);
}
