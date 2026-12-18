//! Official `smoke_volume_lpv` probe-volume pick, transcribed from
//! `w10c_smoke_volume_lpv_vrf.vfx:166-280` (per-voxel, per smoke slot).
use vibe_cs_source_assets::NativeProbeVolume;

/// lpv.vfx:168-171 `_8285 = length(((p - 10) + (p + 10)) * 0.5 - (p - 10))`: half-diagonal of the
/// 20u cell AABB around the voxel centre, `length(vec3(10))`.
#[must_use]
pub(super) fn lpv_cell_half_diagonal() -> f32 {
    (10.0f32 * 10.0 + 10.0 * 10.0 + 10.0 * 10.0).sqrt()
}

/// lpv.vfx:186 `LightProbeVolumeData._m2 * vec4(p, 1)`: the voxel centre in the volume's box space
/// (world-to-volume rotation rows, Source units; the box is `mins * scales .. maxs * scales`).
#[must_use]
pub(super) fn probe_local(volume: &NativeProbeVolume, p: [f32; 3]) -> [f32; 3] {
    let d = [
        p[0] - volume.origin[0],
        p[1] - volume.origin[1],
        p[2] - volume.origin[2],
    ];
    volume.rows.map(|r| r[0] * d[0] + r[1] * d[1] + r[2] * d[2])
}

/// lpv.vfx:187-190 `sqrt(dot(e, e))`, `e = max(mins - l, 0) + max(l - maxs, 0)`.
#[must_use]
pub(super) fn probe_box_distance(volume: &NativeProbeVolume, l: [f32; 3]) -> f32 {
    let mut sum = 0.0f32;
    for (axis, &value) in l.iter().enumerate() {
        let lo = volume.mins[axis] * volume.scales[axis];
        let hi = volume.maxs[axis] * volume.scales[axis];
        let e = (lo - value).max(0.0) + (value - hi).max(0.0);
        sum += e * e;
    }
    sum.sqrt()
}

/// lpv.vfx:176-280 verbatim. State starts at `metric = 9999999, priority = -1, inside = false,
/// index = -1`. A candidate with `inside == best_inside`: when both inside and the priorities differ,
/// the lower priority is skipped and the higher one wins regardless of metric; otherwise a larger
/// metric (`length(M*p)` inside, box distance outside) is skipped (an equal metric is accepted, so the
/// later volume wins); an outside candidate is also skipped when the cell half-diagonal is smaller than
/// its box distance (lpv:236-246; `_23211` is the cell centre itself, so that distance equals `d`).
/// With `inside != best_inside`, an outside candidate is skipped and an inside one always wins.
/// lpv:282 `uint(max(0, index))`: no accepted volume falls back to volume 0 (sampled clamped).
#[must_use]
pub(super) fn pick_probe_volume(
    volumes: &[NativeProbeVolume],
    p: [f32; 3],
    candidates: &[usize],
) -> usize {
    let half_diagonal = lpv_cell_half_diagonal();
    let mut best_metric = 9_999_999.0f32;
    let mut best_priority = -1i32;
    let mut best_inside = false;
    let mut best_index: Option<usize> = None;
    for &index in candidates {
        let volume = &volumes[index];
        let l = probe_local(volume, p);
        let d = probe_box_distance(volume, l);
        let inside = d == 0.0;
        let metric = if inside {
            (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt()
        } else {
            d
        };
        if inside == best_inside {
            if inside && volume.priority != best_priority {
                if volume.priority < best_priority {
                    continue;
                }
            } else if metric > best_metric {
                continue;
            }
            if !inside && half_diagonal < d {
                continue;
            }
        } else if !inside {
            continue;
        }
        best_metric = metric;
        best_priority = volume.priority;
        best_inside = inside;
        best_index = Some(index);
    }
    best_index.unwrap_or(0)
}

/// Volumes that can be accepted by [`pick_probe_volume`] for any voxel of the 640u smoke cube around
/// `centre`: a volume whose box lies farther than the cell half-diagonal from the cube's box-space
/// bounds can never be inside nor pass the lpv:236-246 distance test, so dropping it (keeping the
/// original order and indices) leaves every pick unchanged. Mirrors the per-slot candidate list
/// `LightProbeVolumeData_t._m0[slot]` the engine uploads.
#[must_use]
pub(super) fn probe_volume_candidates(
    volumes: &[NativeProbeVolume],
    centre: [f32; 3],
    half_extent: f32,
) -> Vec<usize> {
    let half_diagonal = lpv_cell_half_diagonal();
    let mut out = Vec::new();
    for (index, volume) in volumes.iter().enumerate() {
        let c = probe_local(volume, centre);
        let mut gap_sq = 0.0f32;
        for (axis, &centre_l) in c.iter().enumerate() {
            let row = volume.rows[axis];
            let r = half_extent * (row[0].abs() + row[1].abs() + row[2].abs());
            let lo = volume.mins[axis] * volume.scales[axis];
            let hi = volume.maxs[axis] * volume.scales[axis];
            let gap =
                (lo.min(hi) - (centre_l + r)).max(0.0) + ((centre_l - r) - lo.max(hi)).max(0.0);
            gap_sq += gap * gap;
        }
        if gap_sq.sqrt() <= half_diagonal {
            out.push(index);
        }
    }
    out
}
