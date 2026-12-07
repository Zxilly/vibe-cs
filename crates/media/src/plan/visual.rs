use std::fmt::Write as _;

use vibe_cs_domain::{EditorEffect, EditorKeyframeProperty, EditorTransitionKind};

use crate::{MediaError, MediaResult};

use super::{
    keyframes::{clip_has_keyframes, keyframe_expression},
    model::{EditorMediaKind, PreparedEditorClip, RenderClip, RenderProject},
    validation::{effect_number, validated_transition_duration},
};

pub(super) fn build_visual_filter(
    project: &RenderProject,
    item: &PreparedEditorClip<'_>,
    input: usize,
    label: &str,
) -> MediaResult<String> {
    let source = item.source.expect("visual filters have a source");
    let clip = item.clip;
    let mut filters = Vec::new();
    let timing_label = format!("{label}timing");
    if clip.frame_hold_source_time.is_some() {
        let section = item.speed_sections[0];
        filters.push(format!(
            "[{input}:v:0]trim=start={:.6}:end={:.6},select='eq(n,0)',setpts=PTS-STARTPTS,tpad=stop_mode=clone:stop_duration={:.6},trim=duration={:.6},setpts=PTS-STARTPTS[{timing_label}]",
            section.source_start,
            section.source_end,
            item.duration,
            item.duration
        ));
    } else if item.speed_sections.len() == 1 {
        let section = item.speed_sections[0];
        let (trim_start, trim_end) = if source.kind == EditorMediaKind::Image {
            (0.0, section.source_end - section.source_start)
        } else {
            (section.source_start, section.source_end)
        };
        let reverse = if clip.reverse && source.kind != EditorMediaKind::Image {
            ",reverse"
        } else {
            ""
        };
        filters.push(format!(
            "[{input}:v:0]trim=start={trim_start:.6}:end={trim_end:.6}{reverse},setpts=(PTS-STARTPTS)/{:.6}[{timing_label}]",
            section.speed
        ));
    } else {
        let split_labels = (0..item.speed_sections.len())
            .map(|section| format!("{label}vin{section}"))
            .collect::<Vec<_>>();
        let outputs = split_labels.iter().fold(String::new(), |mut value, label| {
            let _ = write!(value, "[{label}]");
            value
        });
        filters.push(format!(
            "[{input}:v:0]split={}{outputs}",
            split_labels.len()
        ));
        let mut segment_outputs = String::new();
        for (index, (input_label, section)) in
            split_labels.iter().zip(&item.speed_sections).enumerate()
        {
            let output_label = format!("{label}vsegment{index}");
            filters.push(format!(
                "[{input_label}]trim=start={:.6}:end={:.6},setpts=(PTS-STARTPTS)/{:.6}[{output_label}]",
                section.source_start, section.source_end, section.speed
            ));
            let _ = write!(segment_outputs, "[{output_label}]");
        }
        filters.push(format!(
            "{segment_outputs}concat=n={}:v=1:a=0[{timing_label}]",
            item.speed_sections.len()
        ));
    }

    let transform = &clip.transform;
    let local_time = format!("t+{:.6}", item.local_start);
    let scale_x = keyframe_expression(
        clip,
        EditorKeyframeProperty::ScaleX,
        &local_time,
        transform.scale_x,
    );
    let scale_y = keyframe_expression(
        clip,
        EditorKeyframeProperty::ScaleY,
        &local_time,
        transform.scale_y,
    );
    let animated_scale = clip_has_keyframes(
        clip,
        &[
            EditorKeyframeProperty::ScaleX,
            EditorKeyframeProperty::ScaleY,
        ],
    );
    let mut filter = format!(
        "[{timing_label}]scale={}:{}:force_original_aspect_ratio=decrease",
        project.width, project.height
    );
    if animated_scale {
        let _ = write!(
            filter,
            ",scale=w='max(2,trunc(iw*({scale_x})/2)*2)':h='max(2,trunc(ih*({scale_y})/2)*2)':eval=frame"
        );
    } else {
        let _ = write!(
            filter,
            ",scale='max(2,trunc(iw*{:.6}/2)*2)':'max(2,trunc(ih*{:.6}/2)*2)'",
            transform.scale_x, transform.scale_y
        );
    }
    for effect in clip.effects.iter().filter(|effect| effect.enabled) {
        let _ = write!(filter, ",{}", effect_filter(effect)?);
    }
    let rotation = keyframe_expression(
        clip,
        EditorKeyframeProperty::Rotation,
        &local_time,
        transform.rotation,
    );
    if clip_has_keyframes(clip, &[EditorKeyframeProperty::Rotation]) {
        let _ = write!(
            filter,
            ",format=rgba,rotate='({rotation})*PI/180':ow='hypot(iw,ih)':oh='hypot(iw,ih)':c=none"
        );
    } else if transform.rotation.abs() > 0.000_001 {
        let _ = write!(
            filter,
            ",format=rgba,rotate={:.6}*PI/180:ow=rotw({:.6}*PI/180):oh=roth({:.6}*PI/180):c=none",
            transform.rotation, transform.rotation, transform.rotation
        );
    } else {
        filter.push_str(",format=rgba");
    }
    let opacity = keyframe_expression(
        clip,
        EditorKeyframeProperty::Opacity,
        &format!("T+{:.6}", item.local_start),
        transform.opacity,
    );
    if clip_has_keyframes(clip, &[EditorKeyframeProperty::Opacity]) {
        let _ = write!(
            filter,
            ",geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*({opacity})'"
        );
    } else {
        let _ = write!(filter, ",colorchannelmixer=aa={:.6}", transform.opacity);
    }
    append_visual_fades(&mut filter, clip, item.duration)?;
    let _ = write!(filter, ",setpts=PTS+{:.6}/TB[{label}]", item.timeline_start);
    filters.push(filter);
    Ok(filters.join(";"))
}

fn append_visual_fades(filter: &mut String, clip: &RenderClip, duration: f64) -> MediaResult<()> {
    if let Some(transition) = clip.video_transition_in.as_ref() {
        let transition_duration = validated_transition_duration(transition, duration)?;
        append_editor_visual_transition(
            filter,
            transition.kind,
            true,
            transition_duration,
            duration,
        );
    }
    if let Some(transition) = clip.video_transition_out.as_ref() {
        let transition_duration = validated_transition_duration(transition, duration)?;
        append_editor_visual_transition(
            filter,
            transition.kind,
            false,
            transition_duration,
            duration,
        );
    }
    Ok(())
}

fn append_editor_visual_transition(
    filter: &mut String,
    transition: EditorTransitionKind,
    entering: bool,
    transition_duration: f64,
    clip_duration: f64,
) {
    let start = if entering {
        0.0
    } else {
        clip_duration - transition_duration
    };
    let fade_kind = if entering { "in" } else { "out" };
    match transition {
        EditorTransitionKind::Fade => {
            let _ = write!(
                filter,
                ",fade=t={fade_kind}:st={start:.6}:d={transition_duration:.6}:alpha=1"
            );
        }
        EditorTransitionKind::Flash | EditorTransitionKind::Dip => {
            let color = if transition == EditorTransitionKind::Flash {
                "white"
            } else {
                "black"
            };
            let _ = write!(
                filter,
                ",fade=t={fade_kind}:st={start:.6}:d={transition_duration:.6}:color={color}"
            );
        }
        EditorTransitionKind::Zoom => {
            let expression = if entering {
                format!("1+0.18*max(0\\,({transition_duration:.6}-t)/{transition_duration:.6})")
            } else {
                format!("1+0.18*max(0\\,(t-{start:.6})/{transition_duration:.6})")
            };
            let _ = write!(
                filter,
                ",scale=w='trunc(iw*({expression})/2)*2':h='trunc(ih*({expression})/2)*2':eval=frame"
            );
        }
        EditorTransitionKind::Wipe | EditorTransitionKind::Slide => {
            let progress = if entering {
                format!("min(1\\,T/{transition_duration:.6})")
            } else {
                format!("max(0\\,1-(T-{start:.6})/{transition_duration:.6})")
            };
            let feather = if transition == EditorTransitionKind::Wipe {
                2
            } else {
                48
            };
            let _ = write!(
                filter,
                ",geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*clip((({progress})*W-X)/{feather}\\,0\\,1)'"
            );
        }
        EditorTransitionKind::Blur => {
            let end = start + transition_duration;
            let _ = write!(
                filter,
                ",gblur=sigma=8:enable='between(t,{start:.6},{end:.6})'"
            );
        }
        EditorTransitionKind::Glitch => {
            let end = start + transition_duration;
            let _ = write!(
                filter,
                ",chromashift=cbh=8:crh=-8:edge=smear:enable='between(t,{start:.6},{end:.6})'"
            );
        }
        EditorTransitionKind::Spin => {
            let angle = if entering {
                format!("0.35*max(0\\,1-t/{transition_duration:.6})")
            } else {
                format!("0.35*max(0\\,(t-{start:.6})/{transition_duration:.6})")
            };
            let _ = write!(filter, ",rotate='{angle}':c=none:ow=iw:oh=ih");
        }
        EditorTransitionKind::ConstantPower => {}
    }
}

fn effect_filter(effect: &EditorEffect) -> MediaResult<String> {
    match effect.kind.as_str() {
        "color_adjust" => {
            let brightness = effect_number(&effect.parameters, "brightness", -1.0, 1.0, 0.0)?;
            let contrast = effect_number(&effect.parameters, "contrast", 0.0, 3.0, 1.0)?;
            let saturation = effect_number(&effect.parameters, "saturation", 0.0, 3.0, 1.0)?;
            let channel = format!("clip((val-128)*{contrast:.6}+128+{brightness:.6}*255,0,255)");
            Ok(format!(
                "lutrgb=r='{channel}':g='{channel}':b='{channel}',hue=s={saturation:.6}"
            ))
        }
        "grayscale" => Ok("hue=s=0".to_owned()),
        "blur" => {
            let radius = effect_number(&effect.parameters, "radius", 0.0, 20.0, 0.0)?;
            Ok(format!("gblur=sigma={radius:.6}"))
        }
        kind => Err(MediaError::InvalidInput(format!(
            "unsupported enabled editor effect: {kind}"
        ))),
    }
}
