use std::fmt::Write as _;

use vibe_cs_domain::{EditorKeyframeProperty, EditorTransitionKind, TrackKind};

use crate::MediaResult;

use super::{
    keyframes::{
        clip_has_keyframes, keyframe_expression, keyframe_expression_from, track_has_keyframes,
    },
    model::{EditorMediaKind, EditorMediaSource, PreparedEditorClip},
    validation::validated_transition_duration,
};

pub(super) fn build_audio_filter(
    item: &PreparedEditorClip<'_>,
    input: usize,
    label: &str,
) -> MediaResult<String> {
    let clip = item.clip;
    let mut filters = Vec::new();
    let timing_label = format!("{label}timing");
    if item.speed_sections.len() == 1 {
        let section = item.speed_sections[0];
        let mut timing = format!(
            "[{input}:a:0]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS",
            section.source_start, section.source_end
        );
        if clip.reverse {
            timing.push_str(",areverse");
        }
        for tempo in atempo_chain(section.speed) {
            let _ = write!(timing, ",atempo={tempo:.6}");
        }
        let _ = write!(timing, "[{timing_label}]");
        filters.push(timing);
    } else {
        let split_labels = (0..item.speed_sections.len())
            .map(|section| format!("{label}ain{section}"))
            .collect::<Vec<_>>();
        let outputs = split_labels.iter().fold(String::new(), |mut value, label| {
            let _ = write!(value, "[{label}]");
            value
        });
        filters.push(format!(
            "[{input}:a:0]asplit={}{outputs}",
            split_labels.len()
        ));
        let mut segment_outputs = String::new();
        for (index, (input_label, section)) in
            split_labels.iter().zip(&item.speed_sections).enumerate()
        {
            let output_label = format!("{label}asegment{index}");
            let mut timing = format!(
                "[{input_label}]atrim=start={:.6}:end={:.6},asetpts=PTS-STARTPTS",
                section.source_start, section.source_end
            );
            for tempo in atempo_chain(section.speed) {
                let _ = write!(timing, ",atempo={tempo:.6}");
            }
            let _ = write!(timing, "[{output_label}]");
            filters.push(timing);
            let _ = write!(segment_outputs, "[{output_label}]");
        }
        filters.push(format!(
            "{segment_outputs}concat=n={}:v=0:a=1[{timing_label}]",
            item.speed_sections.len()
        ));
    }
    let volume = keyframe_expression(
        clip,
        EditorKeyframeProperty::Volume,
        &format!("t+{:.6}", item.local_start),
        clip.volume,
    );
    let mut filter = format!("[{timing_label}]");
    if clip_has_keyframes(clip, &[EditorKeyframeProperty::Volume]) {
        let _ = write!(filter, "volume='{volume}':eval=frame");
    } else {
        let _ = write!(filter, "volume={:.6}", clip.volume);
    }
    let clip_pan = keyframe_expression(
        clip,
        EditorKeyframeProperty::Pan,
        &format!("t+{:.6}", item.local_start),
        clip.pan,
    );
    if clip_has_keyframes(clip, &[EditorKeyframeProperty::Pan]) || clip.pan.abs() > f64::EPSILON {
        append_pan_filter(&mut filter, &clip_pan);
    }
    let track_time = format!("t+{:.6}", item.sequence_start);
    let track_volume = keyframe_expression_from(
        item.track_keyframes,
        EditorKeyframeProperty::Volume,
        &track_time,
        item.track_volume,
    );
    if track_has_keyframes(item, EditorKeyframeProperty::Volume) {
        let _ = write!(filter, ",volume='{track_volume}':eval=frame");
    } else if (item.track_volume - 1.0).abs() > f64::EPSILON {
        let _ = write!(filter, ",volume={:.6}", item.track_volume);
    }
    let track_pan = keyframe_expression_from(
        item.track_keyframes,
        EditorKeyframeProperty::Pan,
        &track_time,
        item.track_pan,
    );
    if track_has_keyframes(item, EditorKeyframeProperty::Pan) || item.track_pan.abs() > f64::EPSILON
    {
        append_pan_filter(&mut filter, &track_pan);
    }
    if let Some(transition) = clip.audio_transition_in.as_ref() {
        let transition_duration = validated_transition_duration(transition, item.duration)?;
        let curve = if transition.kind == EditorTransitionKind::ConstantPower {
            ":curve=qsin"
        } else {
            ""
        };
        let _ = write!(filter, ",afade=t=in:st=0:d={transition_duration:.6}{curve}");
    }
    if let Some(transition) = clip.audio_transition_out.as_ref() {
        let transition_duration = validated_transition_duration(transition, item.duration)?;
        let start = item.duration - transition_duration;
        let curve = if transition.kind == EditorTransitionKind::ConstantPower {
            ":curve=qsin"
        } else {
            ""
        };
        let _ = write!(
            filter,
            ",afade=t=out:st={start:.6}:d={transition_duration:.6}{curve}"
        );
    }
    // `amix` consumes each input from sample zero; a positive PTS alone does not
    // materialize the Timeline gap. Insert sample-exact silence before mixing.
    let delay_samples = item.timeline_start * 48_000.0;
    let _ = write!(
        filter,
        ",aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,asetpts=PTS-STARTPTS,adelay=delays={delay_samples:.0}S:all=1[{label}]"
    );
    filters.push(filter);
    Ok(filters.join(";"))
}

fn append_pan_filter(filter: &mut String, pan: &str) {
    let left_gain = format!("if(gt(({pan}),0),1-({pan}),1)");
    let right_gain = format!("if(lt(({pan}),0),1+({pan}),1)");
    let _ = write!(
        filter,
        ",aeval='val(0)*({left_gain})|val(1)*({right_gain})':c=stereo"
    );
}

pub(super) fn source_has_audio(source: &EditorMediaSource, track_kind: TrackKind) -> bool {
    match source.kind {
        EditorMediaKind::Audio => track_kind == TrackKind::Audio,
        EditorMediaKind::Video => source.has_audio,
        EditorMediaKind::Image | EditorMediaKind::Font => false,
    }
}

fn atempo_chain(mut speed: f64) -> Vec<f64> {
    let mut filters = Vec::new();
    while speed > 2.0 {
        filters.push(2.0);
        speed /= 2.0;
    }
    while speed < 0.5 {
        filters.push(0.5);
        speed /= 0.5;
    }
    if (speed - 1.0).abs() > 0.000_001 || filters.is_empty() {
        filters.push(speed);
    }
    filters
}
