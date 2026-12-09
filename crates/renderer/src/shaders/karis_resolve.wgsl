// Karis-weighted HDR MSAA color resolve.
//
// Each sample is weighted by `1 / (1 + luma)` so a single over-bright sub-sample (specular glint,
// fire, muzzle flash) cannot dominate the pixel the way an equal-weight hardware box resolve lets it.

const LUMA = vec3<f32>(0.2125, 0.7154, 0.0721);
const HALF_MAX: f32 = 65504.0;

@group(0) @binding(0) var msaa_tex: texture_multisampled_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((idx << 1u) & 2u), f32(idx & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let coord = vec2<i32>(frag.xy);
    let count = i32(textureNumSamples(msaa_tex));
    var sum = vec4<f32>(0.0);
    var weight_sum = 0.0;
    for (var i = 0; i < count; i = i + 1) {
        let c = textureLoad(msaa_tex, coord, i);
        // Rgba16Float overflow (+Inf) would give `w = 0` and `Inf * 0 = NaN`, and a NaN sample poisons
        // the whole pixel (then bloom + exposure). Clamp to the finite fp16 range and drop NaN lanes.
        let rgb = select(vec3<f32>(0.0), clamp(c.rgb, vec3<f32>(0.0), vec3<f32>(HALF_MAX)), c.rgb == c.rgb);
        let a = select(0.0, c.a, c.a == c.a);
        let w = 1.0 / (1.0 + dot(rgb, LUMA));
        sum = sum + vec4<f32>(rgb, a) * w;
        weight_sum = weight_sum + w;
    }
    return sum / max(weight_sum, 1e-6);
}
