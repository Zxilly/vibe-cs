use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    EditorTransition, EditorTransitionKind, Project, ProjectEditOperation, TextStyle, TimelineClip,
    TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement, TimelineTrack, TrackKind,
    Transform,
};

pub(super) fn editing_reference(project: &Project, input: &Value) -> Result<Value, String> {
    if input.get("topic").and_then(Value::as_str) == Some("transitions") {
        return Ok(transition_reference(project));
    }
    let (kind, caption) = match input.get("topic").and_then(Value::as_str) {
        Some("text") => (TrackKind::Text, false),
        Some("caption") => (TrackKind::Caption, true),
        _ => {
            return Err(
                "editing_reference requires topic='text', 'caption', or 'transitions'".to_owned(),
            );
        }
    };
    let duration = project
        .document
        .duration_seconds
        .clamp(1.0 / f64::from(project.document.fps), 3.0);
    let clip = TimelineClip {
        id: Uuid::new_v4(),
        name: if caption { "Caption" } else { "Title" }.to_owned(),
        capture_intent: None,
        material: TimelineClipMaterial::Planned,
        placement: TimelinePlacement {
            start: 0.0,
            duration,
            source_in: 0.0,
            source_out: duration,
            speed: 1.0,
            reverse: false,
            frame_hold_source_time: None,
            volume: 1.0,
            pan: 0.0,
            enabled: true,
        },
        transform: Transform::default(),
        effects: Vec::new(),
        transitions: TimelineClipTransitions::default(),
        text: Some(TextStyle {
            content: if caption {
                "Your caption"
            } else {
                "Your title"
            }
            .to_owned(),
            font_family: "Arial".to_owned(),
            font_asset_id: None,
            font_size: if caption { 48.0 } else { 72.0 },
            color: "#FFFFFF".to_owned(),
            background: None,
            align: "center".to_owned(),
        }),
        metadata: json!({}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    let track = TimelineTrack {
        id: Uuid::new_v4(),
        name: if caption { "Captions" } else { "Titles" }.to_owned(),
        kind,
        order: 0,
        muted: false,
        solo: false,
        volume: 1.0,
        pan: 0.0,
        keyframes: Vec::new(),
        locked: false,
        hidden: false,
        clips: vec![clip],
    };
    let operation = ProjectEditOperation::InsertTrack {
        index: project.document.tracks.len(),
        track: Box::new(track),
    };
    Ok(json!({
        "context":{"detail":"editing_reference","topic":kind},
        "reference":{
            "topic":kind,
            "instructions":[
                "Copy the complete typed example, then change only the requested content, style, and placement. Do not invent top-level clip fields: enabled, start, duration, and source ranges belong inside placement.",
                "Generated text/caption clips use material={kind:'planned'}, capture_intent=null, and text containing TextStyle. They need no video asset or recording and do not block delivery.",
                "Use insert_track to add a new layer without replacing or moving existing video. For an existing text track, read that track then insert_clip at a valid index with the same complete clip shape.",
                "The example contains fresh track/clip UUIDs. Reuse each identity only once; additional clips need distinct valid UUIDs. Example generation does not edit the Project.",
                "Set placement.start on the sequence, keep source_in=0 and source_out=duration at speed=1. For opening/closing overlays, keep them inside the existing sequence duration unless an extension was requested.",
                "Edit text.content, font_family/font_asset_id, font_size, color, background, and align. font_asset_id=null uses a system font; background=null is transparent. transform.x/y offset the centered text in pixels.",
                "This is a current-revision example. If the Project changes before submission, re-read its revision and insertion index. Preserve the nullable fields and empty arrays shown here."
            ],
            "examplePatch":{
                "projectId":project.id, "baseRevision":project.revision,
                "scope":{"kind":"project"}, "summary":if caption {"Add caption layer"} else {"Add title layer"},
                "operations":[operation]
            }
        }
    }))
}

fn transition_reference(project: &Project) -> Value {
    let video = EditorTransition {
        kind: EditorTransitionKind::Fade,
        duration_seconds: 0.25,
    };
    let audio = EditorTransition {
        kind: EditorTransitionKind::ConstantPower,
        duration_seconds: 0.25,
    };
    let example = TimelineClipTransitions {
        video_in: Some(video.clone()),
        video_out: Some(video),
        audio_in: Some(audio.clone()),
        audio_out: Some(audio),
    };
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"transitions"},
        "reference":{
            "topic":"transitions", "exampleTransitions":example,
            "allowedVideoKinds":[EditorTransitionKind::Fade, EditorTransitionKind::Dip,
                EditorTransitionKind::Flash, EditorTransitionKind::Zoom, EditorTransitionKind::Wipe,
                EditorTransitionKind::Slide, EditorTransitionKind::Blur, EditorTransitionKind::Glitch,
                EditorTransitionKind::Spin],
            "allowedAudioKinds":[EditorTransitionKind::Fade, EditorTransitionKind::ConstantPower],
            "minimumSeconds":0.05, "maximumSeconds":5.0,
            "instructions":[
                "Read the exact existing clip with detail='timeline' and clipIds, copy the full clip, then change only clip.transitions and submit replace_clip. Preserve its material, capture_intent, placement, and all other fields.",
                "Each transition uses kind and duration_seconds, never type or duration. The four slots are video_in, video_out, audio_in, audio_out; use null for slots not requested. The example enables all four only to show their types.",
                "Each duration must be between minimumSeconds and maximumSeconds and strictly shorter than placement.duration. Video in+out durations together must not exceed the clip duration; the same rule applies separately to audio in+out.",
                "Video uses allowedVideoKinds; audio uses only fade or constant_power. Transitions do not change the clip source range or sequence timing."
            ]
        }
    })
}
