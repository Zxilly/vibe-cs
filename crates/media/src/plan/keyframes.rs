use vibe_cs_domain::{EditorKeyframe, EditorKeyframeInterpolation, EditorKeyframeProperty};

use super::model::{PreparedEditorClip, RenderClip};

pub(super) fn clip_has_keyframes(clip: &RenderClip, properties: &[EditorKeyframeProperty]) -> bool {
    clip.keyframes
        .iter()
        .any(|keyframe| properties.contains(&keyframe.property))
}

pub(super) fn keyframe_expression(
    clip: &RenderClip,
    property: EditorKeyframeProperty,
    time_variable: &str,
    fallback: f64,
) -> String {
    keyframe_expression_from(&clip.keyframes, property, time_variable, fallback)
}

pub(super) fn keyframe_expression_from(
    keyframes: &[EditorKeyframe],
    property: EditorKeyframeProperty,
    time_variable: &str,
    fallback: f64,
) -> String {
    let points = keyframes
        .iter()
        .filter(|keyframe| keyframe.property == property)
        .collect::<Vec<_>>();
    let mut points = points;
    points.sort_by(|left, right| left.time.total_cmp(&right.time));
    let Some(first) = points.first() else {
        return format!("{fallback:.6}");
    };
    let (first_time, first_value) = (first.time, first.value);
    if points.len() == 1 {
        return format!("{first_value:.6}");
    }
    let mut expression = format!("{:.6}", points.last().expect("points are non-empty").value);
    for pair in points.windows(2).rev() {
        let left = pair[0];
        let right = pair[1];
        let (left_time, left_value) = (left.time, left.value);
        let (right_time, right_value) = (right.time, right.value);
        let slope = (right_value - left_value) / (right_time - left_time);
        let u = format!(
            "((({time_variable})-{left_time:.6})/{:.6})",
            right_time - left_time
        );
        let segment = match left.interpolation {
            EditorKeyframeInterpolation::Hold => format!("{left_value:.6}"),
            EditorKeyframeInterpolation::Linear => {
                format!("{left_value:.6}+({slope:.9})*(({time_variable})-{left_time:.6})")
            }
            interpolation => {
                let (out_tangent, in_tangent) = match interpolation {
                    EditorKeyframeInterpolation::Bezier => (left.out_tangent, right.in_tangent),
                    EditorKeyframeInterpolation::EaseIn => (0.0, slope),
                    EditorKeyframeInterpolation::EaseOut => (slope, 0.0),
                    EditorKeyframeInterpolation::EaseInOut => (0.0, 0.0),
                    EditorKeyframeInterpolation::Hold | EditorKeyframeInterpolation::Linear => {
                        unreachable!()
                    }
                };
                let duration = right_time - left_time;
                format!(
                    "(2*pow({u},3)-3*pow({u},2)+1)*{left_value:.6}+(pow({u},3)-2*pow({u},2)+{u})*{duration:.6}*{out_tangent:.9}+(-2*pow({u},3)+3*pow({u},2))*{right_value:.6}+(pow({u},3)-pow({u},2))*{duration:.6}*{in_tangent:.9}"
                )
            }
        };
        expression = format!("if(lt(({time_variable}),{right_time:.6}),{segment},{expression})");
    }
    format!("if(lt(({time_variable}),{first_time:.6}),{first_value:.6},{expression})")
}

pub(super) fn track_has_keyframes(
    item: &PreparedEditorClip<'_>,
    property: EditorKeyframeProperty,
) -> bool {
    item.track_keyframes
        .iter()
        .any(|keyframe| keyframe.property == property)
}
