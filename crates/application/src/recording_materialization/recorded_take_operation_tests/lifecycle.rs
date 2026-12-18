use super::*;

#[tokio::test]
async fn completion_after_capture_edit_does_not_claim_the_new_intent() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let project = recording_fixture(&storage).await;
    let old = completed_recording(&state, directory.path(), &project).await;
    let edited = hide_capture_hud(&state, project).await;

    reconcile_project_recording(&state, old.id).await.unwrap();
    assert_eq!(
        storage.get_project(edited.id).await.unwrap().unwrap(),
        edited
    );
}

#[tokio::test]
async fn running_and_failed_recordings_attach_each_successful_clip_once() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let mut project = recording_fixture(&storage).await;
    let mut second = project.document.tracks[0].clips[0].clone();
    second.placement.start = 6.0;
    project = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project.id,
                base_revision: project.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Add second shot".to_owned(),
                operations: vec![ProjectEditOperation::InsertClip {
                    track_id: project.document.story_track_id,
                    index: 1,
                    clip: Box::new(second),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap()
        .0;
    let second = &project.document.tracks[0].clips[1];
    let mut job = completed_recording(&state, directory.path(), &project).await;
    job.items.push(
        second
            .capture_intent
            .clone()
            .unwrap()
            .into_recording_request(second.id, &second.name),
    );
    job.status = JobStatus::Running;
    job.progress = 0.5;
    storage.put_recording_job(job.clone()).await.unwrap();
    reconcile_project_recording(&state, job.id).await.unwrap();
    let partial = storage.get_project(project.id).await.unwrap().unwrap();
    assert_eq!(partial.revision, project.revision + 1);
    assert!(matches!(
        partial.document.tracks[0].clips[0].material,
        TimelineClipMaterial::Take { .. }
    ));
    assert!(matches!(
        partial.document.tracks[0].clips[1].material,
        TimelineClipMaterial::Planned
    ));

    // The first output is still in the snapshot when a later output arrives,
    // and a subsequent recorder failure must not discard either success.
    let mut output = job.outputs[0].clone();
    output.id = Uuid::new_v4();
    output.metadata = json!({"request_id":second.id});
    job.outputs.push(output);
    job.status = JobStatus::Failed;
    job.message = "Recorder failed after publishing its outputs".to_owned();
    storage.put_recording_job(job.clone()).await.unwrap();
    reconcile_project_recording(&state, job.id).await.unwrap();
    let failed = storage.get_project(project.id).await.unwrap().unwrap();
    assert_eq!(failed.revision, partial.revision + 1);
    assert_eq!(
        failed.document.tracks[0].clips[0],
        partial.document.tracks[0].clips[0]
    );
    assert!(matches!(failed.document.tracks[0].clips[1].material,
        TimelineClipMaterial::Take {take_id, ..} if take_id == job.outputs[1].id));
    reconcile_project_recording(&state, job.id).await.unwrap();
    assert_eq!(
        storage.get_project(project.id).await.unwrap().unwrap(),
        failed
    );
}

#[tokio::test]
async fn short_take_reconciliation_keeps_the_twenty_second_edit_and_blocks_delivery() {
    let directory = tempfile::tempdir().expect("recording fixture");
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let state = AppState::new(storage.clone(), directory.path().to_owned());
    let story_id = Uuid::new_v4();
    let demo_id = Uuid::new_v4();
    let clips: Vec<TimelineClip> = [(0.0, 6.0, 171_405_u64, 171_789_u64), (6.0, 14.0, 173_326, 174_222)]
        .into_iter().map(|(start, duration, start_tick, end_tick)| {
            serde_json::from_value(json!({
                "id":Uuid::new_v4(),"name":"NiKo","capture_intent":{
                    "demo_id":demo_id,"highlight_id":null,"player_id":"76561198041683378",
                    "start_tick":start_tick,"end_tick":end_tick,"pre_roll_seconds":0.0,
                    "post_roll_seconds":0.0,"victim_pov":false,"camera_style":"pov","presentation":null},
                "material":{"kind":"planned"},
                "placement":{"start":start,"duration":duration,"source_in":0.0,"source_out":duration,
                    "speed":1.0,"reverse":false,"frame_hold_source_time":null,"volume":1.0,"pan":0.0,"enabled":true},
                "transform":{"x":0.0,"y":0.0,"scale_x":1.0,"scale_y":1.0,"rotation":0.0,"opacity":1.0},
                "effects":[],"transitions":{"video_in":null,"video_out":null,"audio_in":null,"audio_out":null},
                "text":null,"metadata":{},"group_id":null,"link_group_id":null,"keyframes":[],"speed_segments":[]
            })).expect("Timeline Clip")
        }).collect();
    let original_placements = clips
        .iter()
        .map(|clip| clip.placement.clone())
        .collect::<Vec<_>>();
    let requests = clips
        .iter()
        .map(|clip| {
            clip.capture_intent
                .clone()
                .unwrap()
                .into_recording_request(clip.id, &clip.name)
        })
        .collect::<Vec<_>>();
    let project: Project = serde_json::from_value(json!({
        "id":Uuid::new_v4(),"name":"Twenty second intent","revision":1,
        "document":{"width":1920,"height":1080,"fps":60,"duration_seconds":20.0,
            "story_track_id":story_id,"tracks":[{"id":story_id,"name":"Story","kind":"video","order":0,
                "muted":false,"solo":false,"volume":1.0,"pan":0.0,"keyframes":[],"locked":false,"hidden":false,"clips":clips}],
            "markers":[],"settings":{"source_demo_ids":[demo_id],"ripple_sequence_markers":false,"use_media_proxies":false}},
        "created_at":Utc::now(),"updated_at":Utc::now()
    })).expect("Project");
    let project_id = project.id;
    storage
        .create_project(project)
        .await
        .expect("store project");
    let job_id = Uuid::new_v4();
    let mut outputs = Vec::new();
    for (index, duration) in [5.955_946, 9.740_746_3].into_iter().enumerate() {
        let path = directory.path().join(format!("published-{index}.mp4"));
        // Reconciliation consumes already verified recorder results; no encoder or
        // game is involved in this fixture.
        std::fs::write(&path, b"published recorder output").expect("published output");
        outputs.push(RecordedClip {
            id: Uuid::new_v4(),
            path: path.to_string_lossy().into_owned(),
            title: "NiKo".to_owned(),
            duration_seconds: duration,
            demo_id: Some(demo_id),
            player_name: Some("NiKo".to_owned()),
            category: "pov".to_owned(),
            tags: Vec::new(),
            metadata: json!({"request_id":requests[index].id}),
            created_at: Utc::now(),
        });
    }
    storage
        .put_recording_job(RecordingJob {
            id: job_id,
            retry_of: None,
            status: JobStatus::Completed,
            items: requests,
            current_index: 2,
            progress: 1.0,
            message: "Capture complete".to_owned(),
            outputs: outputs.clone(),
            error_code: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .expect("recording job");
    storage
        .bind_project_recording_run(job_id, project_id)
        .await
        .expect("bind project");

    reconcile_project_recording(&state, job_id)
        .await
        .expect("attach media evidence");
    let updated = storage.get_project(project_id).await.unwrap().unwrap();
    assert!((updated.document.duration_seconds - 20.0).abs() < f64::EPSILON);
    assert_eq!(
        updated.document.tracks[0]
            .clips
            .iter()
            .map(|clip| clip.placement.clone())
            .collect::<Vec<_>>(),
        original_placements
    );
    let defaults = vibe_cs_domain::RecordingDefaults::default();
    assert_eq!(
        updated.unresolved_delivery_clips(&defaults).unwrap().len(),
        2
    );
    for (clip, output) in updated.document.tracks[0].clips.iter().zip(&outputs) {
        assert_eq!(
            clip.materialization_state(&defaults).unwrap(),
            TimelineClipMaterializationState::Stale
        );
        assert!(
            matches!(clip.material, TimelineClipMaterial::Take{take_id,media_duration_seconds,..}
            if take_id == output.id && (media_duration_seconds - output.duration_seconds).abs() < f64::EPSILON)
        );
        assert!(std::path::Path::new(&output.path).is_file());
    }
    reconcile_project_recording(&state, job_id)
        .await
        .expect("repeat reconciliation");
    assert_eq!(
        storage
            .get_project(project_id)
            .await
            .unwrap()
            .unwrap()
            .revision,
        updated.revision
    );
}

#[tokio::test]
async fn cross_project_cached_take_reuse_isolates_media_assets_and_preserves_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let storage = vibe_cs_storage::Storage::open_in_memory().await.unwrap();
    let state = AppState::new(storage.clone(), directory.path().to_owned());

    // Project A records and attaches take T.
    let project_a = recording_fixture(&storage).await;
    let job_a = completed_recording(&state, directory.path(), &project_a).await;
    let shared_take = job_a.outputs[0].clone();
    reconcile_project_recording(&state, job_a.id).await.unwrap();

    // Enrich Project A's MediaAsset with proxy/waveform/marker metadata.
    let mut asset_a = storage
        .get_asset(shared_take.id)
        .await
        .unwrap()
        .expect("project A asset");
    assert_eq!(asset_a.project_id, Some(project_a.id));
    asset_a.proxy_path = Some("proxies/take-a.mp4".to_owned());
    asset_a.waveform = Some(vec![0.1, 0.5, 0.9]);
    asset_a.markers.push(vibe_cs_domain::EditorMarker {
        id: Uuid::new_v4(),
        time: 1.5,
        duration: 0.0,
        label: "Kill".to_owned(),
        color: "#2F6FED".to_owned(),
        kind: vibe_cs_domain::EditorMarkerKind::Comment,
        comment: "Entry".to_owned(),
    });
    storage.put_asset(asset_a.clone()).await.unwrap();

    // Same-project reuse (e.g., duplicated clip in Project A attaching the same take)
    // must keep Project A's existing asset_id and preserve proxy/waveform/markers.
    let mut dup_clip = project_a.document.tracks[0].clips[0].clone();
    dup_clip.id = Uuid::new_v4();
    dup_clip.placement.start = 6.0;
    let project_a_after = storage.get_project(project_a.id).await.unwrap().unwrap();
    let (project_a_with_dup, _) = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project_a.id,
                base_revision: project_a_after.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Add duplicate clip".to_owned(),
                operations: vec![ProjectEditOperation::InsertClip {
                    track_id: project_a.document.story_track_id,
                    index: 1,
                    clip: Box::new(dup_clip),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap();
    let dup_clip = &project_a_with_dup.document.tracks[0].clips[1];
    let mut same_project_output = shared_take.clone();
    same_project_output.metadata = json!({"request_id": dup_clip.id});
    let same_project_job_id = Uuid::new_v4();
    storage
        .put_recording_job(RecordingJob {
            id: same_project_job_id,
            retry_of: None,
            status: JobStatus::Completed,
            items: vec![
                dup_clip
                    .capture_intent
                    .clone()
                    .unwrap()
                    .into_recording_request(dup_clip.id, &dup_clip.name),
            ],
            current_index: 1,
            progress: 1.0,
            message: "Reused".to_owned(),
            outputs: vec![same_project_output],
            error_code: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .unwrap();
    storage
        .bind_project_recording_run(same_project_job_id, project_a.id)
        .await
        .unwrap();
    reconcile_project_recording(&state, same_project_job_id)
        .await
        .unwrap();
    let preserved_a = storage
        .get_asset(shared_take.id)
        .await
        .unwrap()
        .expect("project A asset preserved");
    assert_eq!(preserved_a.proxy_path, asset_a.proxy_path);
    assert_eq!(preserved_a.waveform, asset_a.waveform);
    assert_eq!(preserved_a.markers, asset_a.markers);

    // Project B reuses the exact same cached RecordedClip (same take_id = shared_take.id).
    let mut project_b = recording_fixture(&storage).await;
    project_b.document.tracks[0].clips[0].capture_intent =
        project_a.document.tracks[0].clips[0].capture_intent.clone();
    let clip_b = project_b.document.tracks[0].clips[0].clone();
    let (project_b, _) = storage
        .apply_project_patch(
            ProjectPatch {
                project_id: project_b.id,
                base_revision: project_b.revision,
                scope: ProjectPatchScope::Project,
                author: ProjectChangeAuthor::Human,
                reverts_change_group_id: None,
                summary: "Match project A capture intent".to_owned(),
                operations: vec![ProjectEditOperation::ReplaceClip {
                    clip_id: clip_b.id,
                    clip: Box::new(clip_b.clone()),
                }],
            },
            Uuid::new_v4(),
            Utc::now(),
        )
        .await
        .unwrap();
    let mut other_project_output = shared_take.clone();
    other_project_output.metadata = json!({"request_id": clip_b.id});
    let other_project_job_id = Uuid::new_v4();
    storage
        .put_recording_job(RecordingJob {
            id: other_project_job_id,
            retry_of: None,
            status: JobStatus::Completed,
            items: vec![
                clip_b
                    .capture_intent
                    .clone()
                    .unwrap()
                    .into_recording_request(clip_b.id, &clip_b.name),
            ],
            current_index: 1,
            progress: 1.0,
            message: "Reused".to_owned(),
            outputs: vec![other_project_output],
            error_code: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        })
        .await
        .unwrap();
    storage
        .bind_project_recording_run(other_project_job_id, project_b.id)
        .await
        .unwrap();
    reconcile_project_recording(&state, other_project_job_id)
        .await
        .unwrap();

    // Project B gets its own project-scoped asset_id while keeping take_id == shared_take.id.
    let updated_b = storage.get_project(project_b.id).await.unwrap().unwrap();
    let TimelineClipMaterial::Take {
        take_id: b_take_id,
        asset_id: b_asset_id,
        ..
    } = updated_b.document.tracks[0].clips[0].material
    else {
        panic!("expected Project B clip to attach Take");
    };
    assert_eq!(b_take_id, shared_take.id);
    assert_ne!(b_asset_id, shared_take.id);
    assert_eq!(
        storage
            .get_asset(b_asset_id)
            .await
            .unwrap()
            .expect("project B asset")
            .project_id,
        Some(project_b.id)
    );

    // Project A's asset row is completely untouched and survives deleting Project B.
    assert!(storage.delete_project(project_b.id).await.unwrap());
    let surviving_a = storage
        .get_asset(shared_take.id)
        .await
        .unwrap()
        .expect("project A asset must survive deleting project B");
    assert_eq!(surviving_a.project_id, Some(project_a.id));
    assert_eq!(surviving_a.proxy_path, asset_a.proxy_path);
    assert_eq!(surviving_a.waveform, asset_a.waveform);
    assert_eq!(surviving_a.markers, asset_a.markers);

    let project_a_latest = storage.get_project(project_a.id).await.unwrap().unwrap();
    assert!(
        ProjectDelivery::resolve(&storage, project_a_latest)
            .await
            .unwrap()
            .is_ready()
    );
}
