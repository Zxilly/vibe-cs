// Shaded dynamic actors, weapons, grenades, C4, tracers, and soft volumetric smoke/fire puffs.

struct PrimitiveFrame {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    sky_color: vec4<f32>,
    ground_color: vec4<f32>,
    clip_plane: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: PrimitiveFrame;

struct PrimVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    // x = mode (0=shaded solid, 1=unlit emissive/ring/tracer, 2=soft spherical puff)
    // y = puff edge softness
    @location(3) extra: vec2<f32>,
};

struct PrimOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) extra: vec2<f32>,
};

@vertex
fn vs_main(in: PrimVertex) -> PrimOut {
    var out: PrimOut;
    out.clip_pos = frame.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.normal = in.normal;
    out.color = in.color;
    out.extra = in.extra;
    return out;
}

@fragment
fn fs_main(in: PrimOut) -> @location(0) vec4<f32> {
    if (dot(frame.clip_plane.xyz, in.world_pos) + frame.clip_plane.w < 0.0) {
        discard;
    }
    let mode = u32(in.extra.x + 0.5);
    if (mode == 1u) {
        return in.color;
    }

    let n = normalize(in.normal + vec3<f32>(0.0, 1e-5, 0.0));
    let sun = normalize(frame.sun_dir.xyz);
    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let ndotl = max(dot(n, sun), 0.0);
    let hemi = mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5);

    if (mode == 2u) {
        // Volumetric-feel soft sphere puff (smoke / fire glow): soft Fresnel edge fade.
        let rim = pow(clamp(abs(dot(n, view_dir)), 0.0, 1.0), max(in.extra.y, 0.8));
        let wrap_sun = clamp(dot(n, sun) * 0.5 + 0.5, 0.0, 1.0);
        let lit = in.color.rgb * (hemi * 0.72 + frame.sun_color.rgb * (wrap_sun * 0.48));
        return vec4<f32>(lit, in.color.a * rim);
    }

    let half_v = normalize(sun + view_dir);
    let spec = pow(max(dot(n, half_v), 0.0), 24.0) * 0.18;
    let lit = in.color.rgb * (hemi * 0.65 + frame.sun_color.rgb * (ndotl * 0.75)) + frame.sun_color.rgb * spec;
    return vec4<f32>(lit, in.color.a);
}
