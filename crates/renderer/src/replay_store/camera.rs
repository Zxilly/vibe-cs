use glam::{Quat, Vec3};

use crate::RenderCameraSample;

use super::{
    Result, lerp, lerp_angle, lerp_vec,
    supplements::{ReplayCameraDiagnostic, finite},
    wire::require,
};

pub(super) fn prepare(
    samples: &mut [RenderCameraSample],
    diagnostics: &[ReplayCameraDiagnostic],
) -> Result<()> {
    for (index, sample) in samples.iter_mut().enumerate() {
        require(
            sample.tick.is_finite()
                && finite(&sample.position)
                && finite(&[sample.yaw, sample.pitch, sample.fov]),
            "camera sample",
        )?;
        if let Some(quaternion) = sample.quaternion {
            let orientation = Quat::from_array(quaternion);
            require(
                orientation.is_finite()
                    && orientation.length_squared().is_finite()
                    && orientation.length_squared() > f32::MIN_POSITIVE,
                "camera quaternion",
            )?;
            let orientation = orientation.normalize();
            sample.quaternion = Some(orientation.to_array());
            (sample.yaw, sample.pitch) = angles(orientation);
        }
        sample.has_issue |= diagnostics
            .get(index)
            .is_some_and(ReplayCameraDiagnostic::has_issue);
    }
    samples.sort_by(|a, b| a.tick.total_cmp(&b.tick));
    Ok(())
}

pub(super) fn sample(samples: &[RenderCameraSample], tick: f64) -> Option<RenderCameraSample> {
    let first = samples.first()?;
    if tick <= first.tick {
        return Some(first.clone());
    }
    let after = samples.partition_point(|sample| sample.tick <= tick);
    let a = &samples[after - 1];
    let Some(b) = samples.get(after) else {
        return Some(a.clone());
    };
    let alpha = ((tick - a.tick) / (b.tick - a.tick).max(1e-6)).clamp(0.0, 1.0);
    let orientation = a.quaternion.zip(b.quaternion).map(|(a, b)| {
        Quat::from_array(a)
            .slerp(Quat::from_array(b), alpha as f32)
            .normalize()
    });
    let (yaw, pitch) = orientation.map_or_else(
        || {
            (
                lerp_angle(a.yaw, b.yaw, alpha),
                lerp(a.pitch, b.pitch, alpha),
            )
        },
        angles,
    );
    Some(RenderCameraSample {
        tick,
        position: lerp_vec(a.position, b.position, alpha),
        yaw,
        pitch,
        quaternion: orientation.map(|orientation| orientation.to_array()),
        fov: lerp(a.fov, b.fov, alpha),
        has_issue: if alpha < 0.5 {
            a.has_issue
        } else {
            b.has_issue
        },
    })
}

fn angles(orientation: Quat) -> (f32, f32) {
    let forward = orientation * Vec3::X;
    (
        forward.y.atan2(forward.x).to_degrees(),
        -forward.z.clamp(-1.0, 1.0).asin().to_degrees(),
    )
}
