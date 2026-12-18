mod keyframes;

#[cfg(test)]
mod tests;

use vibe_cs_application::{CameraPlan, CameraPoseDiagnostic};
use vibe_cs_domain::{DomainError, HlaeCameraStyle, ReplayFrame};
use vibe_cs_hlae::{
    CAMERA_PREVIEW_FPS, CameraKeyframe, CameraShot, PositionInterpolation, RotationInterpolation,
    sample_camera_shot,
};

use keyframes::{build_shot, camera_position, look_at};
#[allow(unused_imports)]
pub(crate) use keyframes::{camera_keyframe_for_scene, engagement_focus, sample_four_frames};

#[derive(Debug)]
pub(crate) struct CameraScene {
    pub id: String,
    pub map_name: String,
    pub frames: Vec<ReplayFrame>,
    pub player_id: String,
    pub start_tick: u64,
    pub end_tick: u64,
    pub tick_rate: f64,
    pub style: HlaeCameraStyle,
    pub camera_keys: Vec<vibe_cs_domain::FreeCameraKey>,
    pub aspect_ratio: f64,
}

fn free_shot(scene: &CameraScene) -> Result<CameraShot, DomainError> {
    use vibe_cs_domain::FreeCameraInterpolation;
    use vibe_cs_hlae::{CameraPosition, CameraRotation, cubic_key_at, linear_key_at};

    let use_cubic = scene
        .camera_keys
        .iter()
        .any(|key| key.interpolation == Some(FreeCameraInterpolation::Cubic));
    let keys = scene
        .camera_keys
        .iter()
        .map(|key| CameraKeyframe {
            tick: key.tick,
            position: CameraPosition {
                x: key.x,
                y: key.y,
                z: key.z,
            },
            rotation: CameraRotation {
                pitch: key.pitch,
                yaw: key.yaw,
                roll: key.roll,
            },
            fov: key.fov,
        })
        .collect::<Vec<_>>();
    let boundary = |tick| {
        if use_cubic {
            cubic_key_at(&keys, tick, scene.tick_rate)
        } else {
            linear_key_at(&keys, tick)
        }
        .ok_or_else(|| DomainError::InvalidInput("invalid free camera path".to_owned()))
    };
    let mut keyframes = vec![boundary(scene.start_tick)?];
    if keys.len() > 1 {
        keyframes.extend(
            keys.iter()
                .filter(|key| key.tick > scene.start_tick && key.tick < scene.end_tick)
                .cloned(),
        );
    }
    keyframes.push(boundary(scene.end_tick)?);

    // HLAE cubic / sCubic campaths require at least 4 strictly increasing
    // keyframes. When a smooth free-camera path has 2 or 3 keyframes spanning
    // at least 3 ticks, insert exact clamped-cubic knots on the longest
    // intervals so HLAE reproduces the same C2 smooth curve.
    if use_cubic && keyframes.len() < 4 && scene.end_tick.saturating_sub(scene.start_tick) >= 3 {
        let authored = keyframes.clone();
        let mut insert_ticks = Vec::new();
        while keyframes.len() + insert_ticks.len() < 4 {
            let mut combined = keyframes
                .iter()
                .map(|key| key.tick)
                .chain(insert_ticks.iter().copied())
                .collect::<Vec<_>>();
            combined.sort_unstable();
            let Some((left_tick, right_tick)) = combined
                .windows(2)
                .map(|pair| (pair[0], pair[1]))
                .filter(|(left, right)| right.saturating_sub(*left) >= 2)
                .max_by_key(|(left, right)| right.saturating_sub(*left))
            else {
                break;
            };
            let mid_tick = left_tick + (right_tick - left_tick) / 2;
            insert_ticks.push(mid_tick);
        }
        for tick in insert_ticks {
            let sampled = cubic_key_at(&authored, tick, scene.tick_rate)
                .ok_or_else(|| DomainError::InvalidInput("invalid free camera path".to_owned()))?;
            keyframes.push(sampled);
        }
        keyframes.sort_by_key(|key| key.tick);
    }

    let (position_interpolation, rotation_interpolation) = if use_cubic && keyframes.len() >= 4 {
        (
            PositionInterpolation::Cubic,
            RotationInterpolation::SphericalCubic,
        )
    } else {
        (
            PositionInterpolation::LinearWithFov,
            RotationInterpolation::SphericalLinear,
        )
    };
    Ok(CameraShot {
        id: scene.id.clone(),
        start_tick: scene.start_tick,
        end_tick: scene.end_tick,
        position_interpolation,
        rotation_interpolation,
        keyframes,
    })
}

/// One planning authority for preview and recording. Geometry is advisory:
/// unavailable data leaves the requested shot intact and reports why.
pub(crate) fn plan_camera_scene(
    scene: &CameraScene,
    geometry: Result<&crate::CameraGeometry, String>,
) -> Result<CameraPlan, DomainError> {
    let shot = if scene.style == HlaeCameraStyle::Free {
        free_shot(scene)?
    } else {
        build_shot(scene, scene.style, 1.0, false)?
    };
    let samples = sample_camera_shot(&shot, scene.tick_rate, CAMERA_PREVIEW_FPS)
        .map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    let mut result = CameraPlan {
        requested_style: scene.style,
        effective_style: scene.style,
        adjusted: false,
        shot,
        samples,
        original_diagnostics: Vec::new(),
        diagnostics: Vec::new(),
        geometry_unavailable: None,
    };
    if scene.style == HlaeCameraStyle::Free {
        return Ok(result);
    }
    let geometry = match geometry {
        Ok(geometry) => geometry,
        Err(reason) => {
            result.geometry_unavailable = Some(reason);
            return Ok(result);
        }
    };
    result.diagnostics = geometry.diagnose(
        &result.samples,
        &scene.frames,
        &scene.player_id,
        scene.aspect_ratio,
    )?;
    result.original_diagnostics.clone_from(&result.diagnostics);
    // Retain the requested style when it already has no known issues. Otherwise
    // test a bounded, deterministic set, preferring the first equal-score plan.
    for (style, contraction) in [
        (scene.style, 0.6),
        (scene.style, 0.3),
        (scene.style, 0.1),
        (HlaeCameraStyle::Tracking, 0.6),
        (HlaeCameraStyle::Static, 0.3),
        (HlaeCameraStyle::Dolly, 0.3),
    ] {
        if diagnostic_score(&result.diagnostics) == (0, 0, 0, 0, 0) {
            break;
        }
        consider_candidate(
            scene,
            geometry,
            &mut result,
            build_shot(scene, style, contraction, true)?,
            style,
        )?;
    }
    // Four dramatic control points can cut a corner traversed by the player.
    // A tracking alternative follows all observed waypoints instead of merely
    // shrinking that same unsafe spline. Every alternative is still sampled
    // and checked using the actual HLAE spline before it can be selected.
    for offset in [
        [-96.0, 0.0, 32.0],
        [0.0, -64.0, 32.0],
        [0.0, 64.0, 32.0],
        [64.0, 0.0, 32.0],
        [-32.0, 0.0, 16.0],
        [32.0, 0.0, 16.0],
        [0.0, -32.0, 16.0],
        [0.0, 32.0, 16.0],
        [-32.0, -32.0, 16.0],
        [-32.0, 32.0, 16.0],
        [32.0, -32.0, 16.0],
        [32.0, 32.0, 16.0],
    ] {
        if diagnostic_score(&result.diagnostics) == (0, 0, 0, 0, 0) {
            break;
        }
        consider_candidate(
            scene,
            geometry,
            &mut result,
            tracking_shot(scene, offset),
            HlaeCameraStyle::Tracking,
        )?;
    }
    Ok(result)
}

fn consider_candidate(
    scene: &CameraScene,
    geometry: &crate::CameraGeometry,
    result: &mut CameraPlan,
    candidate: CameraShot,
    style: HlaeCameraStyle,
) -> Result<(), DomainError> {
    let samples = sample_camera_shot(&candidate, scene.tick_rate, CAMERA_PREVIEW_FPS)
        .map_err(|error| DomainError::InvalidInput(error.to_string()))?;
    let diagnostics = geometry.diagnose(
        &samples,
        &scene.frames,
        &scene.player_id,
        scene.aspect_ratio,
    )?;
    let candidate_score = diagnostic_score(&diagnostics);
    let current_score = diagnostic_score(&result.diagnostics);
    // Do not "fix" clearance by making visibility worse, or vice versa.
    if candidate_score != current_score
        && candidate_score.0 <= current_score.0
        && candidate_score.1 <= current_score.1
        && candidate_score.2 <= current_score.2
        && candidate_score.3 <= current_score.3
    {
        result.shot = candidate;
        result.samples = samples;
        result.diagnostics = diagnostics;
        result.effective_style = style;
        result.adjusted = true;
    }
    Ok(())
}

fn tracking_shot(scene: &CameraScene, offset: [f64; 3]) -> CameraShot {
    let mut keys = scene
        .frames
        .iter()
        .filter(|frame| (scene.start_tick..=scene.end_tick).contains(&frame.tick))
        .filter_map(|frame| {
            frame
                .players
                .iter()
                .find(|player| player.id == scene.player_id)
                .map(|player| (frame.tick, player))
        })
        .map(|(tick, player)| {
            let head = [
                player.position[0],
                player.position[1],
                player.position[2] + 64.0,
            ];
            let camera = [
                head[0] + offset[0],
                head[1] + offset[1],
                head[2] + offset[2],
            ];
            CameraKeyframe {
                tick,
                position: camera_position(camera),
                rotation: look_at(camera, head),
                fov: 80.0,
            }
        })
        .collect::<Vec<_>>();
    // The initial four-point planner already established at least four ordered observations.
    keys.first_mut()
        .expect("validated spatial observations")
        .tick = scene.start_tick;
    keys.last_mut()
        .expect("validated spatial observations")
        .tick = scene.end_tick;
    CameraShot {
        id: scene.id.clone(),
        start_tick: scene.start_tick,
        end_tick: scene.end_tick,
        position_interpolation: PositionInterpolation::Cubic,
        rotation_interpolation: RotationInterpolation::SphericalCubic,
        keyframes: keys,
    }
}

fn diagnostic_score(samples: &[CameraPoseDiagnostic]) -> (usize, usize, usize, usize, usize) {
    // Being inside a solid takes precedence over crossings, clearance, visibility.
    // These are counts on the same fixed-rate time samples, not probabilities.
    (
        samples.iter().filter(|item| item.inside_solid).count(),
        samples.iter().filter(|item| item.crossed_surface).count(),
        samples.iter().filter(|item| item.near_wall).count(),
        samples
            .iter()
            .filter(|item| item.head_occluded == Some(true) && item.chest_occluded == Some(true))
            .count(),
        samples
            .iter()
            .filter(|item| item.target_in_view != Some(true))
            .count(),
    )
}
