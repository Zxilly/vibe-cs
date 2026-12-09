// FSR 3 render-res input pre-pass: motion vectors (Rg16Float, UV delta to previous frame)
// + reactive mask (R8Unorm) from isolated fire / HE bloom radiance.

struct Fsr3Uniforms {
    inv_vp: mat4x4<f32>,
    prev_vp: mat4x4<f32>,
    eye: vec4<f32>,
    sizes: vec4<f32>,         // render_w, render_h, out_w, out_h
    jitter: vec4<f32>,        // jx, jy (render px), reset, reactive_scale
    aperture: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Fsr3Uniforms;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var reactive_src: texture_2d<f32>;
@group(0) @binding(3) var lin_samp: sampler;
@group(0) @binding(4) var smoke_src: texture_2d<f32>;
@group(0) @binding(5) var vm_depth_tex: texture_depth_2d;

struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn uv_to_ndc(uv: vec2<f32>) -> vec2<f32> {
    let local = (uv - u.aperture.xy) / max(u.aperture.zw - u.aperture.xy, vec2<f32>(1e-5));
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}
fn ndc_to_uv(ndc: vec2<f32>) -> vec2<f32> {
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return u.aperture.xy + local * (u.aperture.zw - u.aperture.xy);
}

struct FsOut { @location(0) motion: vec2<f32>, @location(1) reactive: f32 };

@fragment
fn fs_main(in: VsOut) -> FsOut {
    let rsize = u.sizes.xy;
    let px = vec2<i32>(floor(in.pos.xy));
    let z = textureLoad(depth_tex, px, 0);
    // Unjittered UV of this render pixel's sample.
    let cuv = (vec2<f32>(px) + 0.5 - u.jitter.xy) / rsize;
    let ndc = uv_to_ndc(cuv);
    var prev_uv: vec2<f32>;
    if (z >= 0.9999) {
        // Sky: direction-only reprojection (no eye-translation parallax).
        let wp = u.inv_vp * vec4<f32>(ndc, 1.0, 1.0);
        let dir = wp.xyz / wp.w - u.eye.xyz;
        let pc = u.prev_vp * vec4<f32>(dir, 0.0);
        prev_uv = ndc_to_uv(pc.xy / max(abs(pc.w), 1e-6) * sign(pc.w));
    } else {
        let wp = u.inv_vp * vec4<f32>(ndc, z, 1.0);
        let pc = u.prev_vp * vec4<f32>(wp.xyz / wp.w, 1.0);
        prev_uv = ndc_to_uv(pc.xy / pc.w);
    }
    var mv = prev_uv - cuv;
    if (!all(mv == mv) || any(abs(mv) > vec2<f32>(4.0))) { mv = vec2<f32>(0.0); }
    // Reactive: fire / HE radiance + volumetric smoke coverage -> history reactivity.
    let fire = textureSampleLevel(reactive_src, lin_samp, in.uv, 0.0).rgb;
    let e = max(dot(fire, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0) * u.jitter.w;
    let fire_reactive = clamp(1.0 - exp(-2.0 * e), 0.0, 1.0);
    let smoke_alpha = clamp(textureSampleLevel(smoke_src, lin_samp, in.uv, 0.0).a, 0.0, 1.0);
    // POV viewmodel uses its own depth buffer (not world `depth_tex`), so mark viewmodel pixels
    // reactive to prevent FSR 3 / DLSS from blending background wall history through the weapon.
    let vm_dims = max(vec2<i32>(textureDimensions(vm_depth_tex, 0)), vec2<i32>(1));
    let vm_px = clamp(vec2<i32>(in.uv * vec2<f32>(vm_dims)), vec2<i32>(0), vm_dims - vec2<i32>(1));
    let vm_reactive = select(0.0, 0.9, textureLoad(vm_depth_tex, vm_px, 0) < 0.9999);
    var out: FsOut;
    out.motion = mv;
    out.reactive = clamp(max(max(fire_reactive, smoke_alpha * 0.9), vm_reactive), 0.0, 1.0);
    return out;
}
