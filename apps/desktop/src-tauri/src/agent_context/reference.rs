use serde_json::{Value, json};
use uuid::Uuid;
use vibe_cs_domain::{
    CaptureIntent, EditorEffect, EditorKeyframe, EditorKeyframeInterpolation,
    EditorKeyframeProperty, EditorSpeedSegment, EditorTransition, EditorTransitionKind,
    FreeCameraInterpolation, FreeCameraKey, HlaeCameraStyle, Project, ProjectEditOperation,
    TextStyle, TimelineClip, TimelineClipMaterial, TimelineClipTransitions, TimelinePlacement,
    TimelineTrack, TrackKind, Transform,
};

#[expect(
    clippy::too_many_lines,
    reason = "co-located typed editing reference examples for every EditingDocument domain shape"
)]
pub(super) fn editing_reference(project: &Project, input: &Value) -> Result<Value, String> {
    match input.get("topic").and_then(Value::as_str) {
        Some("transitions") => Ok(transition_reference(project)),
        Some("text") => Ok(text_or_caption_reference(project, TrackKind::Text, false)),
        Some("caption") => Ok(text_or_caption_reference(project, TrackKind::Caption, true)),
        Some("asset_clip") => Ok(asset_clip_reference(project)),
        Some("demo_clip") => Ok(demo_clip_reference(project)),
        Some("effects") => Ok(effects_reference(project)),
        Some("transform_keyframes") => Ok(transform_keyframes_reference(project)),
        Some("speed_remap") => Ok(speed_remap_reference(project)),
        Some("track_audio") => Ok(track_audio_reference(project)),
        Some("free_camera") => Ok(free_camera_reference(project)),
        _ => Err(
            "editing_reference requires topic in ['text','caption','transitions','asset_clip','demo_clip','effects','transform_keyframes','speed_remap','track_audio','free_camera']"
                .to_owned(),
        ),
    }
}

fn text_or_caption_reference(project: &Project, kind: TrackKind, caption: bool) -> Value {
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
    json!({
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
    })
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

fn asset_clip_reference(project: &Project) -> Value {
    let asset_id = Uuid::new_v4();
    let clip = TimelineClip {
        id: Uuid::new_v4(),
        name: "Background Music".to_owned(),
        capture_intent: None,
        material: TimelineClipMaterial::Asset {
            asset_id,
            media_duration_seconds: 30.0,
        },
        placement: TimelinePlacement {
            start: 0.0,
            duration: 15.0,
            source_in: 0.0,
            source_out: 15.0,
            speed: 1.0,
            reverse: false,
            frame_hold_source_time: None,
            volume: 0.65,
            pan: 0.0,
            enabled: true,
        },
        transform: Transform::default(),
        effects: Vec::new(),
        transitions: TimelineClipTransitions::default(),
        text: None,
        metadata: json!({}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"asset_clip"},
        "reference":{
            "topic":"asset_clip",
            "exampleClip":clip,
            "instructions":[
                "Prefer edit_project(action='place_media_asset') for quick placement. When passing atomic operations, replace asset_id and media_duration_seconds from read_workspace(detail='assets').",
                "Ensure source_out <= media_duration_seconds and (source_out - source_in) == duration * speed (unless speed_segments are set)."
            ]
        }
    })
}

fn demo_clip_reference(project: &Project) -> Value {
    let demo_id = project
        .document
        .settings
        .source_demo_ids
        .first()
        .copied()
        .unwrap_or_else(Uuid::new_v4);
    let clip = TimelineClip {
        id: Uuid::new_v4(),
        name: "Mirage Clutch".to_owned(),
        capture_intent: Some(CaptureIntent {
            demo_id,
            highlight_id: None,
            player_id: "76561198000000000".to_owned(),
            start_tick: 10_000,
            end_tick: 10_640,
            pre_roll_seconds: 1.5,
            post_roll_seconds: 1.0,
            victim_pov: false,
            camera_style: HlaeCameraStyle::Pov,
            camera_keys: Vec::new(),
            presentation: None,
        }),
        material: TimelineClipMaterial::Planned,
        placement: TimelinePlacement {
            start: 0.0,
            duration: 10.0,
            source_in: 0.0,
            source_out: 10.0,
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
        text: None,
        metadata: json!({}),
        group_id: None,
        link_group_id: None,
        keyframes: Vec::new(),
        speed_segments: Vec::new(),
    };
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"demo_clip"},
        "reference":{
            "topic":"demo_clip",
            "exampleClip":clip,
            "instructions":[
                "Prefer edit_project(action='append_or_insert_demo_clip') for single-clip Story insertions with automatic ripple and Take reuse.",
                "Ensure demo_id is included in document.settings.source_demo_ids when patching directly."
            ]
        }
    })
}

fn effects_reference(project: &Project) -> Value {
    let effects = vec![
        EditorEffect {
            id: "fx-color-1".to_owned(),
            kind: "color_adjust".to_owned(),
            enabled: true,
            parameters: json!({"brightness": 0.05, "contrast": 1.15, "saturation": 1.2}),
        },
        EditorEffect {
            id: "fx-blur-1".to_owned(),
            kind: "blur".to_owned(),
            enabled: false,
            parameters: json!({"radius": 6.0}),
        },
        EditorEffect {
            id: "fx-gray-1".to_owned(),
            kind: "grayscale".to_owned(),
            enabled: false,
            parameters: json!({}),
        },
    ];
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"effects"},
        "reference":{
            "topic":"effects",
            "supportedKinds":["color_adjust","grayscale","blur"],
            "exampleEffects":effects,
            "instructions":[
                "Read the target clip with detail='timeline' and clipIds, update clip.effects, and submit replace_clip.",
                "color_adjust parameters: brightness (-1.0..1.0, default 0), contrast (0.0..3.0, default 1), saturation (0.0..3.0, default 1). blur parameter: radius (0.0..64.0)."
            ]
        }
    })
}

fn transform_keyframes_reference(project: &Project) -> Value {
    let keyframes = vec![
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 0.0,
            property: EditorKeyframeProperty::ScaleX,
            value: 1.0,
            interpolation: EditorKeyframeInterpolation::EaseInOut,
            in_tangent: 0.0,
            out_tangent: 0.0,
        },
        EditorKeyframe {
            id: Uuid::new_v4(),
            time: 2.0,
            property: EditorKeyframeProperty::ScaleX,
            value: 1.15,
            interpolation: EditorKeyframeInterpolation::Linear,
            in_tangent: 0.0,
            out_tangent: 0.0,
        },
    ];
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"transform_keyframes"},
        "reference":{
            "topic":"transform_keyframes",
            "exampleTransform":Transform::default(),
            "exampleKeyframes":keyframes,
            "allowedProperties":["x","y","scale_x","scale_y","rotation","opacity","volume","pan"],
            "allowedInterpolations":["hold","linear","bezier","ease_in","ease_out","ease_in_out"],
            "instructions":[
                "Keyframe time is clip-local seconds within [0, clip.placement.duration].",
                "Keep ScaleX and ScaleY paired when doing uniform zoom animations."
            ]
        }
    })
}

fn speed_remap_reference(project: &Project) -> Value {
    let segments = vec![
        EditorSpeedSegment {
            id: Uuid::new_v4(),
            start: 0.0,
            end: 2.0,
            speed: 1.0,
        },
        EditorSpeedSegment {
            id: Uuid::new_v4(),
            start: 2.0,
            end: 4.0,
            speed: 0.5,
        },
    ];
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"speed_remap"},
        "reference":{
            "topic":"speed_remap",
            "exampleSpeedSegments":segments,
            "instructions":[
                "Segments partition [0, clip.placement.duration] contiguously. The sum of (end - start) * speed across all segments must equal (source_out - source_in) within 0.02s.",
                "For constant speed without ramps, keep speed_segments=[] and set placement.speed (0.0625..=16.0) with source_out = source_in + duration * speed. For freeze-frame, set placement.frame_hold_source_time to a source timestamp."
            ]
        }
    })
}

fn track_audio_reference(project: &Project) -> Value {
    let keyframe = EditorKeyframe {
        id: Uuid::new_v4(),
        time: 0.0,
        property: EditorKeyframeProperty::Volume,
        value: 0.8,
        interpolation: EditorKeyframeInterpolation::Linear,
        in_tangent: 0.0,
        out_tangent: 0.0,
    };
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"track_audio"},
        "reference":{
            "topic":"track_audio",
            "exampleTrackKeyframe":keyframe,
            "instructions":[
                "Track-level keyframes allow only property='volume' (0.0..=4.0) or 'pan' (-1.0..=1.0). Track fields also include muted, solo, locked, hidden, volume, and pan."
            ]
        }
    })
}

fn free_camera_reference(project: &Project) -> Value {
    let keys = vec![
        FreeCameraKey {
            tick: 10_000,
            x: 120.0,
            y: -450.0,
            z: 140.0,
            yaw: 45.0,
            pitch: -10.0,
            roll: 0.0,
            fov: 90.0,
            interpolation: Some(FreeCameraInterpolation::Cubic),
        },
        FreeCameraKey {
            tick: 10_320,
            x: 260.0,
            y: -300.0,
            z: 180.0,
            yaw: 90.0,
            pitch: -15.0,
            roll: 0.0,
            fov: 85.0,
            interpolation: Some(FreeCameraInterpolation::Cubic),
        },
    ];
    json!({
        "projectId":project.id, "projectRevision":project.revision,
        "context":{"detail":"editing_reference","topic":"free_camera"},
        "reference":{
            "topic":"free_camera",
            "exampleCameraKeys":keys,
            "instructions":[
                "When capture_intent.camera_style='free', supply at least 2 ascending FreeCameraKey items within the round tick range. Use read_demo_evidence(section='round_spatial') first to anchor world coordinates to real player positions."
            ]
        }
    })
}
