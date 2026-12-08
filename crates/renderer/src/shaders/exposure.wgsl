// 256-bin log-luminance histogram auto-exposure with 50th-percentile (median) metering, bounded
// shadow/highlight tail weighting and exponential EV-space temporal adaptation.
// Matches CS2 1.42.0.1 `histogram_cs_pc_50_cs` and `SourceExposure`.

const BIN_COUNT: u32 = 256u;
const LOG_MIN: f32 = -8.0;
const LOG_RANGE: f32 = 13.0;
// Fixed-point scale for fractional tail weights accumulated into integer bins.
const WEIGHT_ONE: f32 = 64.0;
const PERCENTILE: f32 = 0.5;
const LUMA = vec3<f32>(0.2125, 0.7154, 0.0721);

struct ExposureUniforms {
    // [max_shadow_lum, inv_shadow_span, min_highlight_lum, inv_highlight_span]
    metering_bounds: vec4<f32>,
    // [exposure_bias_shadows, exposure_bias_highlights, bounded_metering (0/1), reset (0/1)]
    metering_flags: vec4<f32>,
    // [min_exposure, max_exposure, speed_up, speed_down]
    adapt_params: vec4<f32>,
    // [compensation, dt_seconds, 0.0, 0.0]
    frame_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> expo: ExposureUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var<storage, read_write> hist: array<atomic<u32>, 256>;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> hist_bins: array<u32, 256>;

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
        let rgb = max(textureLoad(hdr_tex, vec2<i32>(gid.xy), 0).rgb, vec3<f32>(0.0));
        let luma = dot(rgb, LUMA);
        let norm = clamp((log2(max(luma, 0.005)) - LOG_MIN) / LOG_RANGE, 0.0, 1.0);
        var bin = floor(norm * 255.0);
        var weight = 1.0;
        if (expo.metering_flags.z > 0.5) {
            let raw_tail = clamp(
                vec2<f32>(expo.metering_bounds.x - luma, luma - expo.metering_bounds.z) * expo.metering_bounds.yw,
                vec2<f32>(0.0),
                vec2<f32>(1.0),
            );
            let tail = raw_tail * raw_tail * (vec2<f32>(3.0) - raw_tail * 2.0);
            weight = (1.0 - tail.x) * (1.0 - tail.y);
            bin = bin - dot(tail, expo.metering_flags.xy) * (255.0 / LOG_RANGE);
        }
        let w = u32(weight * WEIGHT_ONE + 0.5);
        if (w > 0u) {
            atomicAdd(&local_hist[u32(clamp(round(bin), 0.0, 255.0))], w);
        }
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

// Pass 2: 50th-percentile bin -> target exposure -> exponential EV adaptation (1x1 R32Float).
@fragment
fn fs_adapt(in: VsOut) -> @location(0) vec4<f32> {
    var total = 0u;
    for (var i = 0u; i < BIN_COUNT; i = i + 1u) {
        total = total + hist_bins[i];
    }

    let reset = expo.metering_flags.w > 0.5;
    let min_exp = expo.adapt_params.x;
    let max_exp = expo.adapt_params.y;
    let comp = expo.frame_params.x;
    let prev = textureLoad(prev_tex, vec2<i32>(0, 0), 0).r;

    // Every pixel was rejected by the metering tails: hold the previous exposure.
    if (total == 0u) {
        return vec4<f32>(select(prev, clamp(1.0, min_exp, max_exp) * comp, reset), 0.0, 0.0, 1.0);
    }

    let target_count = f32(total) * PERCENTILE;
    var cumulative = 0.0;
    var median_bin = f32(BIN_COUNT - 1u);
    for (var i = 0u; i < BIN_COUNT; i = i + 1u) {
        cumulative = cumulative + f32(hist_bins[i]);
        if (cumulative >= target_count) {
            median_bin = f32(i);
            break;
        }
    }
    let luminance = exp2(median_bin * (LOG_RANGE / 255.0) + LOG_MIN);

    var out_exposure = clamp(0.18 / max(luminance, 1e-6), min_exp, max_exp) * comp;
    if (!reset && expo.adapt_params.z > 0.0) {
        let current_ev = log2(max(prev, 1e-6));
        let delta = log2(max(out_exposure, 1e-6)) - current_ev;
        let rate = select(expo.adapt_params.w, expo.adapt_params.z, delta > 0.0);
        let alpha = 1.0 - exp(-expo.frame_params.y * rate);
        out_exposure = exp2(current_ev + delta * alpha);
    }
    return vec4<f32>(out_exposure, 0.0, 0.0, 1.0);
}
