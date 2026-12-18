use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{ProjectEditOperation, RecordingDefaults, TimelineClipMaterial};

use super::project;
use crate::agent_context::{
    reference::editing_reference, turn_context, workspace::MAXIMUM_SUMMARY_CLIPS_PER_TRACK,
    workspace_assets, workspace_context,
};

#[tokio::test]
async fn asset_discovery_reads_unreferenced_owned_media_and_excludes_other_projects() {
    let storage = vibe_cs_storage::Storage::open_in_memory()
        .await
        .expect("storage");
    let mut current = project();
    current.document.duration_seconds = 0.0;
    current.revision = 1;
    let mut other = current.clone();
    other.id = Uuid::new_v4();
    storage
        .create_project(current.clone())
        .await
        .expect("project");
    storage
        .create_project(other.clone())
        .await
        .expect("other project");
    let audio_id = Uuid::new_v4();
    let video_id = Uuid::new_v4();
    let foreign_id = Uuid::new_v4();
    for (id, project_id, name, kind) in [
        (audio_id, current.id, "Late Night Music", "audio"),
        (video_id, current.id, "Recorded video", "video"),
        (foreign_id, other.id, "Other project music", "audio"),
    ] {
        storage
            .put_asset(vibe_cs_domain::MediaAsset {
                id,
                project_id: Some(project_id),
                path: "unused-local-fixture".to_owned(),
                name: name.to_owned(),
                kind: kind.to_owned(),
                duration_seconds: Some(20.0),
                width: None,
                height: None,
                file_size: 100,
                has_audio: true,
                proxy_path: None,
                proxy_status: vibe_cs_domain::MediaProxyStatus::NotRequested,
                waveform: Some(vec![0.5; 10_000]),
                metadata_status: vibe_cs_domain::MediaMetadataStatus::Ready,
                markers: Vec::new(),
                created_at: Utc::now(),
            })
            .await
            .expect("import asset");
    }
    assert!(
        current
            .document
            .tracks
            .iter()
            .all(|track| track.clips.is_empty())
    );
    let found = workspace_assets(
        &storage,
        &current,
        &json!({
            "detail":"assets", "kind":"audio", "name":"NIGHT"
        }),
    )
    .await
    .expect("discover imported music");
    assert_eq!(found["assets"][0]["id"], audio_id.to_string());
    assert_eq!(found["assets"][0]["durationSeconds"], 20.0);
    assert_eq!(found["matchedCount"], 1);
    for field in ["waveform", "markers", "path", "proxy_path"] {
        assert!(found["assets"][0].get(field).is_none());
    }
    let exact = workspace_assets(
        &storage,
        &current,
        &json!({
            "detail":"assets", "assetIds":[audio_id, foreign_id]
        }),
    )
    .await
    .expect("exact owned ids");
    assert_eq!(exact["assets"].as_array().unwrap().len(), 1);
    assert_eq!(exact["assets"][0]["id"], audio_id.to_string());
    let page = workspace_assets(
        &storage,
        &current,
        &json!({
            "detail":"assets", "maximumAssets":1
        }),
    )
    .await
    .expect("first page");
    assert_eq!(page["matchedCount"], 2);
    assert_eq!(page["assets"].as_array().unwrap().len(), 1);
    assert_eq!(page["nextOffset"], 1);
    let next = workspace_assets(
        &storage,
        &current,
        &json!({
            "detail":"assets", "maximumAssets":1, "offset":1
        }),
    )
    .await
    .expect("second page");
    assert!(next["nextOffset"].is_null());
    assert_ne!(page["assets"][0]["id"], next["assets"][0]["id"]);
}

#[test]
fn transition_reference_deserializes_and_applies_to_a_recorded_clip() {
    let mut project = project();
    let text_reference = editing_reference(&project, &json!({"topic":"text"})).unwrap();
    let operation: ProjectEditOperation = serde_json::from_value(
        text_reference["reference"]["examplePatch"]["operations"][0].clone(),
    )
    .unwrap();
    let ProjectEditOperation::InsertTrack { mut track, .. } = operation else {
        panic!("text template");
    };
    let mut clip = track.clips.remove(0);
    clip.text = None;
    clip.material = TimelineClipMaterial::Asset {
        asset_id: Uuid::new_v4(),
        media_duration_seconds: 3.0,
    };
    project.document.tracks[0].clips.push(clip.clone());
    project.document.duration_seconds = 3.0;
    project.validate().expect("recorded source");
    let reference = workspace_context(
        &json!({}),
        &project,
        &json!({
            "detail":"editing_reference", "topic":"transitions"
        }),
    )
    .expect("transition reference");
    clip.transitions = serde_json::from_value(reference["reference"]["exampleTransitions"].clone())
        .expect("real transition fields");
    let patch = vibe_cs_domain::ProjectPatch {
        project_id: project.id,
        base_revision: project.revision,
        scope: vibe_cs_domain::ProjectPatchScope::Project,
        author: vibe_cs_domain::ProjectChangeAuthor::Human,
        reverts_change_group_id: None,
        summary: "Add transitions".to_owned(),
        operations: vec![ProjectEditOperation::ReplaceClip {
            clip_id: clip.id,
            clip: Box::new(clip.clone()),
        }],
    };
    project
        .apply_patch(patch, Uuid::new_v4(), Utc::now())
        .expect("valid transition patch");
    assert_eq!(project.document.tracks[0].clips[0], clip);
    assert_eq!(
        project
            .unresolved_delivery_clips(&RecordingDefaults::default())
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn generated_text_references_apply_as_real_patches_without_changing_existing_tracks() {
    for topic in ["text", "caption"] {
        let mut project = project();
        let reference = workspace_context(
            &json!({"projectId":project.id}),
            &project,
            &json!({"detail":"editing_reference","topic":topic}),
        )
        .expect("text creation reference");
        let example = &reference["reference"]["examplePatch"];
        let operations: Vec<vibe_cs_domain::ProjectEditOperation> =
            serde_json::from_value(example["operations"].clone()).expect("canonical operations");
        // Seed a real footage clip from the fully typed shape, then ensure
        // inserting generated text leaves that existing material untouched.
        let vibe_cs_domain::ProjectEditOperation::InsertTrack { track, .. } = &operations[0] else {
            panic!("reference must insert its own text track");
        };
        let mut footage = track.clips[0].clone();
        footage.id = Uuid::new_v4();
        footage.name = "Existing video".to_owned();
        footage.text = None;
        footage.material = TimelineClipMaterial::Asset {
            asset_id: Uuid::new_v4(),
            media_duration_seconds: 20.0,
        };
        footage.placement.duration = 20.0;
        footage.placement.source_out = 20.0;
        project.document.tracks[0].clips.push(footage);
        project.document.duration_seconds = 20.0;
        project.validate().expect("existing footage project");
        let original_tracks = project.document.tracks.clone();
        let patch: vibe_cs_domain::ProjectPatch = serde_json::from_value(json!({
            "project_id":example["projectId"], "base_revision":example["baseRevision"],
            "scope":example["scope"], "author":{"kind":"agent","session_id":Uuid::new_v4(),"turn_id":Uuid::new_v4()},
            "reverts_change_group_id":null, "summary":example["summary"], "operations":example["operations"]
        })).expect("canonical Project Patch");
        project
            .apply_patch(patch, Uuid::new_v4(), Utc::now())
            .expect("valid text insertion");
        assert_eq!(
            &project.document.tracks[..original_tracks.len()],
            original_tracks.as_slice()
        );
        assert!((project.document.duration_seconds - 20.0).abs() < f64::EPSILON);
        let inserted = project.document.tracks.last().unwrap();
        assert_eq!(serde_json::to_value(inserted.kind).unwrap(), topic);
        assert!(inserted.clips[0].text.is_some());
        assert_eq!(
            project
                .unresolved_delivery_clips(&RecordingDefaults::default())
                .expect("delivery gate")
                .len(),
            0
        );
    }
}

#[test]
fn turn_and_tool_context_share_bounded_inventory_and_preserve_focused_selection() {
    let mut project = project();
    let template = editing_reference(&project, &json!({"topic":"text"})).unwrap();
    let operation: ProjectEditOperation =
        serde_json::from_value(template["reference"]["examplePatch"]["operations"][0].clone())
            .unwrap();
    let ProjectEditOperation::InsertTrack { mut track, .. } = operation else {
        panic!("clip fixture");
    };
    let mut clip = track.clips.remove(0);
    clip.material = TimelineClipMaterial::Sequence {
        project_id: Uuid::new_v4(),
        project_revision: 3,
        media_duration_seconds: 8.0,
    };
    // Expensive editable fields belong to a targeted read, never to the model checkpoint.
    clip.text.as_mut().unwrap().content = "x".repeat(4096);
    project.document.tracks[0].clips = (0..600)
        .map(|index| {
            let mut next = clip.clone();
            next.id = Uuid::new_v4();
            next.placement.start = f64::from(index) * next.placement.duration;
            next
        })
        .collect();
    project.document.duration_seconds = project.document.tracks[0]
        .clips
        .iter()
        .map(|clip| clip.placement.start + clip.placement.duration)
        .fold(0.0, f64::max);
    project
        .document
        .validate()
        .expect("large fixture remains a valid Editing Document");
    assert!(serde_json::to_vec(&project).unwrap().len() > 2 * 1024 * 1024);
    let selected = project.document.tracks[0].clips.last().unwrap().id;
    let workspace =
        json!({"projectId":project.id,"selectedClipId":selected,"selectedClipIds":[selected]});
    let turn = turn_context(&workspace, &project);
    let summary = workspace_context(&workspace, &project, &json!({"detail":"summary"})).unwrap();
    assert!(
        turn.project.get("document").is_none(),
        "turn context must not contain the full Editing Document"
    );
    assert_eq!(turn.project, summary["project"]);
    assert_eq!(turn.project["material"]["sequences"], 600);
    assert_eq!(turn.project["timeline"]["tracks"][0]["clipCount"], 600);
    assert_eq!(
        turn.project["timeline"]["tracks"][0]["clipsTruncated"],
        true
    );
    let clips = turn.project["timeline"]["tracks"][0]["clips"]
        .as_array()
        .unwrap();
    assert_eq!(clips.len(), MAXIMUM_SUMMARY_CLIPS_PER_TRACK);
    assert!(clips.iter().any(|clip| clip["id"] == selected.to_string()));
    assert!(serde_json::to_vec(&turn.project).unwrap().len() < 32 * 1024);
    let targeted = workspace_context(
        &workspace,
        &project,
        &json!({"detail":"timeline","clipIds":[selected]}),
    )
    .unwrap();
    assert_eq!(
        targeted["project"]["document"]["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        targeted["project"]["document"]["tracks"][0]["clips"][0]["text"]["content"],
        "x".repeat(4096)
    );
}

#[test]
fn truncated_marker_inventory_has_revision_bound_pages_without_tracks() {
    let mut project = project();
    project.document.markers = (0..40)
        .map(|index| vibe_cs_domain::EditorMarker {
            id: Uuid::new_v4(),
            time: f64::from(index),
            duration: 0.0,
            label: format!("Marker {index}"),
            color: "#ffffff".to_owned(),
            kind: vibe_cs_domain::EditorMarkerKind::Comment,
            comment: String::new(),
        })
        .collect();
    let context = turn_context(&json!({}), &project);
    assert_eq!(context.project["timeline"]["markerCount"], 40);
    assert_eq!(context.project["timeline"]["markersTruncated"], true);
    let first = workspace_context(&json!({}), &project, &json!({"detail":"markers"})).unwrap();
    let second = workspace_context(
        &json!({}),
        &project,
        &json!({"detail":"markers","offset":first["nextOffset"]}),
    )
    .unwrap();
    assert_eq!(first["project"]["revision"], second["project"]["revision"]);
    assert_eq!(first["project"]["markers"].as_array().unwrap().len(), 32);
    assert_eq!(second["project"]["markers"].as_array().unwrap().len(), 8);
    assert!(second["nextOffset"].is_null());
    assert!(first["project"].get("tracks").is_none());
    assert!(
        workspace_context(
            &json!({}),
            &project,
            &json!({"detail":"markers","maximumMarkers":65})
        )
        .is_err()
    );
}

#[test]
fn workspace_summary_discloses_inventory_without_the_editing_document() {
    let project = project();
    let context =
        workspace_context(&json!({"projectId":project.id}), &project, &json!({})).expect("summary");

    assert_eq!(context.pointer("/project/revision"), Some(&json!(7)));
    assert_eq!(context.pointer("/context/detail"), Some(&json!("summary")));
    assert!(context.pointer("/project/document").is_none());
    assert_eq!(
        context
            .pointer("/project/timeline/tracks")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );
}

#[test]
fn workspace_timeline_expands_only_requested_tracks() {
    let project = project();
    let music_track_id = project.document.tracks[1].id;
    let context = workspace_context(
        &json!({"projectId":project.id}),
        &project,
        &json!({"detail":"timeline","trackIds":[music_track_id]}),
    )
    .expect("timeline detail");

    let tracks = context
        .pointer("/project/document/tracks")
        .and_then(Value::as_array)
        .expect("tracks");
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].get("id"), Some(&json!(music_track_id)));
    assert_eq!(context.pointer("/context/filtered"), Some(&json!(true)));
}
