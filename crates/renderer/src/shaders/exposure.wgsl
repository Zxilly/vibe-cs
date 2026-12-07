// 16x16 Log-Luminance Auto-Exposure Histogram + Bounded Metering + Temporal Adaptation.
// Matches CS2 1.42.0.1 `histogram_cs_pc_50_cs` and `SourceExposure`.

struct ExposureUniforms {
    // [max_shadow_lum, inv_shadow_span, min_highlight_lum, inv_highlight_span]
    metering_bounds: vec4<f32>,
    // [exposure_bias_shadows, exposure_bias_highlights, bounded_metering (0/1), reset (0/1)]
    metering_flags: vec4<f32>,
    // [min_exposure, max_exposure, speed_up, speed_down]
    adapt_params: vec4<f32>,
    // [compensation, dt_seconds, pixel_count, 0.0]
    frame_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> expo: ExposureUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var tile_tex: texture_2d<u32>;
@group(0) @binding(3) var prev_tex: texture_2d<f32>;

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

fn sum_tiles(base: vec2<i32>, count: vec2<i32>) -> vec3<u32> {
    var sum: u32 = 0u;
    var metered = vec2<f32>(0.0);
    for (var y: i32 = 0; y < count.y; y = y + 1) {
        for (var x: i32 = 0; x < count.x; x = x + 1) {
            let t = textureLoad(tile_tex, base + vec2<i32>(x, y), 0);
            sum = sum + t.r;
            metered = metered + vec2<f32>(bitcast<f32>(t.g), bitcast<f32>(t.b));
        }
    }
    return vec3<u32>(sum, bitcast<u32>(metered.x), bitcast<u32>(metered.y));
}

// Pass 1: Reduce 16x16 HDR pixels into one Rgba32Uint tile texel.
@fragment
fn fs_meter(in: VsOut) -> @location(0) vec4<u32> {
    let base = vec2<i32>(in.pos.xy) * 16i;
    let src_size = vec2<i32>(textureDimensions(hdr_tex, 0));
    let remaining = clamp(src_size - base, vec2<i32>(0), vec2<i32>(16));
    let bounded = expo.metering_flags.z > 0.5;

    var sum: u32 = 0u;
    var metered = vec2<f32>(0.0);

    for (var y: i32 = 0; y < remaining.y; y = y + 1) {
        for (var x: i32 = 0; x < remaining.x; x = x + 1) {
            let rgb = max(textureLoad(hdr_tex, base + vec2<i32>(x, y), 0).rgb, vec3<f32>(0.0));
            let luma = dot(rgb, vec3<f32>(0.2125, 0.7154, 0.0721));
            let norm = clamp((log2(max(luma, 0.005)) - (-8.0)) / 13.0, 0.0, 1.0);
            let bin = u32(norm * 255.0);
            sum = sum + bin;

            if (bounded) {
                let raw_tail = clamp(
                    vec2<f32>(expo.metering_bounds.x - luma, luma - expo.metering_bounds.z) * expo.metering_bounds.yw,
                    vec2<f32>(0.0),
                    vec2<f32>(1.0),
                );
                let tail = raw_tail * raw_tail * (vec2<f32>(3.0) - raw_tail * 2.0);
                let weight = (1.0 - tail.x) * (1.0 - tail.y);
                let biased = f32(bin) - dot(tail, expo.metering_flags.xy) * (255.0 / 13.0);
                metered = metered + vec2<f32>(biased * weight, weight);
            }
        }
    }

    return vec4<u32>(sum, bitcast<u32>(metered.x), bitcast<u32>(metered.y), 1u);
}

// Pass 2: Reduce 16x16 tiles into groups (Rgba32Uint).
@fragment
fn fs_reduce(in: VsOut) -> @location(0) vec4<u32> {
    let base = vec2<i32>(in.pos.xy) * 16i;
    let tile_dims = vec2<i32>(textureDimensions(tile_tex, 0));
    let count = clamp(tile_dims - base, vec2<i32>(0), vec2<i32>(16));
    let totals = sum_tiles(base, count);
    return vec4<u32>(totals, 1u);
}

// Pass 3: Reduce all groups into 1x1 R32Float adapted exposure.
@fragment
fn fs_adapt(in: VsOut) -> @location(0) vec4<f32> {
    let group_dims = vec2<i32>(textureDimensions(tile_tex, 0));
    let sum = sum_tiles(vec2<i32>(0, 0), group_dims);
    let pixel_count = max(expo.frame_params.z, 1.0);
    let mean_bin = f32(sum.r) / pixel_count;
    var luminance = exp2(mean_bin * (13.0 / 255.0) - 8.0);

    let bounded = expo.metering_flags.z > 0.5;
    let reset = expo.metering_flags.w > 0.5;
    let min_exp = expo.adapt_params.x;
    let max_exp = expo.adapt_params.y;
    let comp = expo.frame_params.x;

    var use_held = false;
    var held_val: f32 = 1.0;

    if (bounded) {
        let metered = vec2<f32>(bitcast<f32>(sum.g), bitcast<f32>(sum.b));
        if (metered.y < 1e-4) {
            held_val = select(
                textureLoad(prev_tex, vec2<i32>(0, 0), 0).r,
                clamp(1.0, min_exp, max_exp) * comp,
                reset,
            );
            use_held = true;
        } else {
            luminance = luminance * exp2((metered.x / metered.y - mean_bin) * (13.0 / 255.0));
        }
    }

    var out_exposure = held_val;
    if (!use_held) {
        var tgt = clamp(0.18 / max(luminance, 1e-6), min_exp, max_exp) * comp;
        if (!reset && expo.adapt_params.z > 0.0) {
            let current = max(textureLoad(prev_tex, vec2<i32>(0, 0), 0).r, 1e-6);
            let current_ev = log2(current);
            let delta = log2(max(tgt, 1e-6)) - current_ev;
            let rate = select(expo.adapt_params.w, expo.adapt_params.z, delta > 0.0);
            let step_size = rate * expo.frame_params.y;
            if (abs(delta) > step_size) {
                tgt = exp2(current_ev + sign(delta) * step_size);
            }
        }
        out_exposure = tgt;
    }

    return vec4<f32>(out_exposure, 0.0, 0.0, 1.0);
}
