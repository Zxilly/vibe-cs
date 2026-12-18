// Vulkan histogram_cs dynamic 1 (binning) and 2 (weighted reduction).
// The following exposure adaptation consumes the reduced luminance.
const BIN_COUNT: u32 = 256u;
const LOG_MIN: f32 = -8.0;
const LOG_RANGE: f32 = 13.0;
const TARGET_COUNT: u32 = 10u;
const ADAPTATION_ACCELERATION_THRESHOLD: f32 = 100.0;
const LUMA = vec3<f32>(0.2125, 0.7154, 0.0721);
// Trim dark shadow outliers (e.g. foreground viewmodel/recesses) and extreme specular blowouts.
const HIST_LOW_PERCENTILE: f32 = 0.15;
const HIST_HIGH_PERCENTILE: f32 = 0.95;

struct ExposureUniforms {
    reset_history: vec4<f32>,
    // [min_exposure, max_exposure, speed_up, speed_down]
    adapt_params: vec4<f32>,
    // [compensation, dt_seconds, pre_roll_frames, 0.0]
    frame_params: vec4<f32>,
    // [min_shadow_lum, max_shadow_lum, min_highlight_lum, max_highlight_lum]
    metering_lums: vec4<f32>,
    // [exposure_bias_shadows, exposure_bias_highlights, has_metering, 0.0]
    metering_bias: vec4<f32>,
};

@group(0) @binding(0) var<uniform> expo: ExposureUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> hist: array<atomic<u32>, 256>;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> hist_bins: array<u32, 256>;

struct ExposureTargetHistory {
    samples: array<f32, 10>,
    count: u32,
};

@group(0) @binding(5) var<storage, read_write> targets: ExposureTargetHistory;

var<workgroup> local_hist: array<atomic<u32>, 256>;

// Pass 1: one 16x16 workgroup bins its pixels into shared memory, then flushes into `hist`.
@compute @workgroup_size(16, 16)
fn cs_histogram(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    atomicStore(&local_hist[lid], 0u);
    workgroupBarrier();

    let size = textureDimensions(hdr_tex, 0);
    if (gid.x < size.x && gid.y < size.y) {
        let rgb = textureLoad(hdr_tex, vec2<i32>(gid.xy), 0).rgb;
        let luminance = dot(rgb, LUMA);
        let bin = u32(saturate((log2(max(luminance, 0.005)) - LOG_MIN) * (1.0 / LOG_RANGE)) * 255.0);
        atomicAdd(&local_hist[bin], 1u);
    }
    workgroupBarrier();

    let count = atomicLoad(&local_hist[lid]);
    if (count > 0u) {
        atomicAdd(&hist[lid], count);
    }
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

// scenesystem.dll RVA 0x18d50a. History stores unclamped reciprocal
// luminance, ordered from oldest to newest.
fn record_target(sample: f32) -> f32 {
    if (targets.count < TARGET_COUNT) {
        targets.samples[targets.count] = sample;
        targets.count += 1u;
        if (targets.count < TARGET_COUNT) {
            return sample;
        }
    } else {
        for (var i = 1u; i < TARGET_COUNT; i += 1u) {
            targets.samples[i - 1u] = targets.samples[i];
        }
        targets.samples[TARGET_COUNT - 1u] = sample;
    }

    var sum = 0.0;
    var weight_sum = 0.0;
    for (var i = 0u; i < TARGET_COUNT; i += 1u) {
        let weight = f32(abs(i32(i) - 5)) * 0.2;
        sum += targets.samples[i] * weight;
        weight_sum += weight;
    }
    return (1.0 / weight_sum) * sum;
}

// scenesystem.dll RVA 0x18d629. The configured speeds are EV per second.
fn adapt_exposure(previous: f32, desired: f32, dt: f32) -> f32 {
    if (expo.adapt_params.z == 0.0) {
        return desired;
    }
    let previous_ev = log2(previous);
    let target_ev = log2(desired);
    let delta = abs(target_ev - previous_ev);
    let brightening = previous <= desired;
    var speed = select(expo.adapt_params.w, expo.adapt_params.z, brightening);
    if (delta < ADAPTATION_ACCELERATION_THRESHOLD) {
        speed = min(speed, delta * 0.5);
    }
    let rate = select(-speed, speed, brightening);
    let exposure = exp2(previous_ev + rate * dt);
    return select(max(exposure, desired), min(exposure, desired), rate >= 0.0);
}

@fragment
fn fs_adapt() -> @location(0) vec4<f32> {
    let reset = expo.reset_history.x != 0.0;
    let previous = select(
        textureLoad(prev_tex, vec2<i32>(0, 0), 0).r,
        (expo.adapt_params.x + expo.adapt_params.y) * 0.5,
        reset,
    );
    if (reset) {
        targets.count = 0u;
    } else if (expo.frame_params.y == 0.0 && expo.adapt_params.z != 0.0) {
        return vec4<f32>(previous, 0.0, 0.0, 1.0);
    }
    var total_count = 0u;
    for (var i = 0u; i < BIN_COUNT; i += 1u) {
        total_count += hist_bins[i];
    }
    if (total_count == 0u) {
        return vec4<f32>(previous, 0.0, 0.0, 1.0);
    }
    let total_f = f32(total_count);
    let low_cut = total_f * HIST_LOW_PERCENTILE;
    let high_cut = total_f * HIST_HIGH_PERCENTILE;
    var accum = 0.0;
    var trimmed_count = 0.0;
    var bin_sum = 0.0;
    for (var i = 0u; i < BIN_COUNT; i += 1u) {
        let c = f32(hist_bins[i]);
        if (c <= 0.0) {
            continue;
        }
        let next = accum + c;
        let lo = max(accum, low_cut);
        let hi = min(next, high_cut);
        if (hi > lo) {
            let kept = hi - lo;
            trimmed_count += kept;
            bin_sum += kept * f32(i);
        }
        accum = next;
    }
    if (trimmed_count <= 0.0) {
        return vec4<f32>(previous, 0.0, 0.0, 1.0);
    }
    let mean_bin = bin_sum / trimmed_count;
    let luminance = exp2((mean_bin * 0.003921569) * LOG_RANGE + LOG_MIN);
    var metering_scale = 1.0;
    if (expo.metering_bias.z > 0.5) {
        let shadow_t = select(
            0.0,
            1.0 - smoothstep(expo.metering_lums.x, expo.metering_lums.y, luminance),
            expo.metering_lums.y > expo.metering_lums.x,
        );
        let highlight_t = select(
            0.0,
            smoothstep(expo.metering_lums.z, expo.metering_lums.w, luminance),
            expo.metering_lums.w > expo.metering_lums.z,
        );
        metering_scale = exp2(shadow_t * expo.metering_bias.x + highlight_t * expo.metering_bias.y);
    }
    let sample = (0.18 / luminance) * metering_scale;
    let desired = clamp(record_target(sample), expo.adapt_params.x, expo.adapt_params.y)
        * expo.frame_params.x;
    // On a cold cut with no recording lead-in (`pre_roll == 0`), snap directly to `desired`
    // instead of leaving exposure pinned at `(min + max) * 0.5` with `dt == 0`.
    if (reset && expo.frame_params.z <= 0.0) {
        return vec4<f32>(desired, 0.0, 0.0, 1.0);
    }
    var current = previous;
    // The camera holds its first pose during the recording lead-in. Reuse
    // the first histogram in this 1x1 pass instead of replaying the scene.
    if (expo.frame_params.z > 0.0) {
        let frames = u32(expo.frame_params.z);
        targets.count = min(TARGET_COUNT, frames + 1u);
        for (var i = 1u; i < targets.count; i += 1u) {
            targets.samples[i] = sample;
        }
        for (var i = 0u; i < frames; i += 1u) {
            current = adapt_exposure(current, desired, 1.0 / 64.0);
        }
    }
    return vec4<f32>(adapt_exposure(current, desired, expo.frame_params.y), 0.0, 0.0, 1.0);
}
