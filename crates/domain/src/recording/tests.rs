use std::fmt::Debug;

use chrono::Utc;
use serde::{Serialize, de::DeserializeOwned};
use uuid::Uuid;

use super::*;

fn assert_exact_current_document<T>(document: &T)
where
    T: Clone + Debug + DeserializeOwned + PartialEq + Serialize,
{
    let current = serde_json::to_value(document).expect("serialize current document");
    let decoded = serde_json::from_value::<T>(current.clone()).expect("current document shape");
    assert_eq!(&decoded, document);

    let fields = current
        .as_object()
        .expect("root document object")
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    for field in fields {
        let mut missing = current.clone();
        missing
            .as_object_mut()
            .expect("root document object")
            .remove(&field);
        assert!(
            serde_json::from_value::<T>(missing).is_err(),
            "missing current field {field} must be rejected"
        );
    }

    let mut unknown = current;
    unknown["retired_field"] = serde_json::json!(true);
    assert!(
        serde_json::from_value::<T>(unknown).is_err(),
        "unknown root fields must be rejected"
    );
}

#[test]
fn recording_job_accepts_only_the_complete_current_document() {
    let now = Utc::now();
    let job = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Queued,
        items: Vec::new(),
        current_index: 0,
        progress: 0.0,
        message: "queued".to_owned(),
        outputs: Vec::new(),
        error_code: None,
        created_at: now,
        updated_at: now,
    };

    assert_exact_current_document(&job);
}

#[test]
fn failed_recording_retry_uses_only_the_proven_unpublished_suffix() {
    let now = Utc::now();
    let demo_id = Uuid::new_v4();
    let first_id = Uuid::new_v4();
    let second_id = Uuid::new_v4();
    let request = |id| RecordingRequest {
        id: Some(id),
        demo_id,
        highlight_id: None,
        player_id: "76561198000000000".to_owned(),
        title: format!("Capture {id}"),
        start_tick: 100,
        end_tick: 200,
        pre_roll_seconds: 1.0,
        post_roll_seconds: 2.0,
        victim_pov: false,
        camera_style: crate::HlaeCameraStyle::default(),
        camera_keys: Vec::new(),
        presentation: None,
    };
    let job = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Failed,
        items: vec![request(first_id), request(second_id)],
        current_index: 1,
        progress: 0.5,
        error_code: None,
        message: "capture interrupted".to_owned(),
        outputs: vec![RecordedClip {
            id: Uuid::new_v4(),
            path: "recordings/first.mp4".to_owned(),
            title: "First".to_owned(),
            duration_seconds: 2.0,
            demo_id: Some(demo_id),
            player_name: Some("Player".to_owned()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: serde_json::json!({ "request_id": first_id }),
            created_at: now,
        }],
        created_at: now,
        updated_at: now,
    };

    assert_eq!(
        job.retryable_suffix().expect("retryable suffix"),
        &job.items[1..]
    );
}

#[test]
fn recording_retry_fails_closed_for_unproven_prefixes_and_invalid_cursors() {
    let now = Utc::now();
    let demo_id = Uuid::new_v4();
    let first_id = Uuid::new_v4();
    let request = |id| RecordingRequest {
        id: Some(id),
        demo_id,
        highlight_id: None,
        player_id: "76561198000000000".to_owned(),
        title: format!("Capture {id}"),
        start_tick: 100,
        end_tick: 200,
        pre_roll_seconds: 0.0,
        post_roll_seconds: 0.0,
        victim_pov: false,
        camera_style: crate::HlaeCameraStyle::default(),
        camera_keys: Vec::new(),
        presentation: None,
    };
    let valid = RecordingJob {
        id: Uuid::new_v4(),
        retry_of: None,
        status: JobStatus::Failed,
        items: vec![request(first_id), request(Uuid::new_v4())],
        current_index: 1,
        progress: 0.5,
        error_code: None,
        message: "capture interrupted".to_owned(),
        outputs: vec![RecordedClip {
            id: Uuid::new_v4(),
            path: "recordings/first.mp4".to_owned(),
            title: "First".to_owned(),
            duration_seconds: 2.0,
            demo_id: Some(demo_id),
            player_name: Some("Player".to_owned()),
            category: "highlight".to_owned(),
            tags: Vec::new(),
            metadata: serde_json::json!({ "request_id": first_id }),
            created_at: now,
        }],
        created_at: now,
        updated_at: now,
    };

    let mut active = valid.clone();
    active.status = JobStatus::Running;
    let mut completed = valid.clone();
    completed.status = JobStatus::Completed;
    let mut output_ahead_of_cursor = valid.clone();
    output_ahead_of_cursor.current_index = 0;
    let mut cursor_after_items = valid.clone();
    cursor_after_items.current_index = cursor_after_items.items.len();
    let mut missing_request_id = valid.clone();
    missing_request_id.outputs[0].metadata = serde_json::json!({});
    let mut changed_request_id = valid.clone();
    changed_request_id.outputs[0].metadata = serde_json::json!({ "request_id": Uuid::new_v4() });
    let mut anonymous_prefix = valid;
    anonymous_prefix.items[0].id = None;

    for ambiguous in [
        active,
        completed,
        output_ahead_of_cursor,
        cursor_after_items,
        missing_request_id,
        changed_request_id,
        anonymous_prefix,
    ] {
        assert!(ambiguous.retryable_suffix().is_err());
    }
}

#[test]
fn recording_request_accepts_only_the_complete_current_document() {
    let request = RecordingRequest {
        id: None,
        demo_id: Uuid::new_v4(),
        highlight_id: None,
        player_id: "76561198000000000".to_owned(),
        title: "Round 12".to_owned(),
        start_tick: 100,
        end_tick: 200,
        pre_roll_seconds: 1.0,
        post_roll_seconds: 2.0,
        victim_pov: false,
        camera_style: crate::HlaeCameraStyle::default(),
        camera_keys: Vec::new(),
        presentation: None,
    };

    let wire = serde_json::to_value(&request).expect("recording request wire");
    for retired in ["playback_speed", "show_keyboard", "show_kill_fx", "fade"] {
        assert!(
            wire.get(retired).is_none(),
            "retired recording field remained public: {retired}"
        );

        let mut retired_wire = wire.clone();
        retired_wire[retired] = serde_json::json!(false);
        assert!(
            serde_json::from_value::<RecordingRequest>(retired_wire).is_err(),
            "retired recording field remained accepted: {retired}"
        );
    }

    let decoded = serde_json::from_value::<RecordingRequest>(wire.clone())
        .expect("current recording request shape");
    assert_eq!(decoded, request);
    for field in wire
        .as_object()
        .expect("recording request object")
        .keys()
        .filter(|field| {
            !matches!(
                field.as_str(),
                "camera_style" | "camera_keys" | "presentation"
            )
        })
    {
        let mut missing = wire.clone();
        missing
            .as_object_mut()
            .expect("recording request object")
            .remove(field);
        assert!(
            serde_json::from_value::<RecordingRequest>(missing).is_err(),
            "missing current field {field} must be rejected"
        );
    }
    let mut without_presentation = wire.clone();
    without_presentation
        .as_object_mut()
        .expect("recording request object")
        .remove("presentation");
    assert_eq!(
        serde_json::from_value::<RecordingRequest>(without_presentation)
            .expect("a document written before per-shot presentation existed")
            .presentation,
        None
    );
    let mut legacy = wire.clone();
    legacy
        .as_object_mut()
        .expect("recording request object")
        .remove("camera_style");
    assert_eq!(
        serde_json::from_value::<RecordingRequest>(legacy)
            .expect("legacy recording request")
            .camera_style,
        crate::HlaeCameraStyle::Pov
    );
    let mut unknown = wire;
    unknown["retired_field"] = serde_json::json!(true);
    assert!(serde_json::from_value::<RecordingRequest>(unknown).is_err());
}

#[test]
fn recorded_clip_accepts_only_the_complete_current_document() {
    let clip = RecordedClip {
        id: Uuid::new_v4(),
        path: "recordings/round-12.mp4".to_owned(),
        title: "Round 12".to_owned(),
        duration_seconds: 4.5,
        demo_id: None,
        player_name: None,
        category: "highlight".to_owned(),
        tags: vec!["round-12".to_owned()],
        metadata: serde_json::json!({"backend": "windows_media_foundation"}),
        created_at: Utc::now(),
    };

    assert_exact_current_document(&clip);
}

#[test]
fn terminal_jobs_do_not_transition() {
    for state in [
        JobStatus::Completed,
        JobStatus::Failed,
        JobStatus::Cancelled,
    ] {
        assert!(state.is_terminal());
        for next in [
            JobStatus::Queued,
            JobStatus::Preparing,
            JobStatus::Running,
            JobStatus::Cancelling,
            JobStatus::Completed,
            JobStatus::Failed,
            JobStatus::Cancelled,
        ] {
            assert!(!state.can_transition_to(next));
        }
    }
}

#[test]
fn active_job_transitions_follow_the_state_machine() {
    assert!(JobStatus::Queued.can_transition_to(JobStatus::Preparing));
    assert!(JobStatus::Preparing.can_transition_to(JobStatus::Running));
    assert!(JobStatus::Running.can_transition_to(JobStatus::Completed));
    assert!(JobStatus::Running.can_transition_to(JobStatus::Cancelling));
    assert!(JobStatus::Cancelling.can_transition_to(JobStatus::Cancelled));
    assert!(!JobStatus::Queued.can_transition_to(JobStatus::Completed));
}
