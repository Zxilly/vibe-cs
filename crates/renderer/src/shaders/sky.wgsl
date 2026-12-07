// 2D BC6H Cubemap Sky Backdrop shader.

struct SkyUniforms {
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    intensity: vec4<f32>, // rgb = linear intensity, w = yaw_rad
    sky_fallback: vec4<f32>,
    ground_fallback: vec4<f32>,
    params: vec4<f32>,    // x = has_cube, y = horizon_offset, z = gain, w = unused
};

@group(0) @binding(0) var<uniform> sky: SkyUniforms;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var sky_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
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
    out.pos = vec4<f32>(p, 0.99999, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let world_far = sky.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let dir = normalize(world_far.xyz / world_far.w - sky.eye_pos.xyz);

    if (sky.params.x < 0.5) {
        let t = clamp(dir.y * 0.5 + 0.5, 0.0, 1.0);
        let col = mix(sky.ground_fallback.rgb, sky.sky_fallback.rgb, pow(t, 0.65));
        return vec4<f32>(col, 1.0);
    }

    let yaw = sky.intensity.w;
    let c = cos(yaw);
    let s = sin(yaw);
    let rot_dir = vec3<f32>(dir.x * c - dir.z * s, dir.y + sky.params.y, dir.x * s + dir.z * c);
    let sampled = textureSampleLevel(sky_cube, sky_sampler, normalize(rot_dir), 0.0).rgb;
    return vec4<f32>(sampled * sky.intensity.rgb * sky.params.z, 1.0);
}
