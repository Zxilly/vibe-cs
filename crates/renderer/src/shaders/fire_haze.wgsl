// Inferno heat-haze: scene-color refraction of the rising hot-air column above active flames.
// Samples the opaque scene copy (`opaque_color`) with an animated procedural heat-wave UV
// offset, masked to a camera-facing cylinder billboard per inferno column.

const MAX_HAZE_COLUMNS: u32 = 8u;
const HAZE_UV_AMPLITUDE: f32 = 0.0035;

struct HazeColumn {
    center_radius: vec4<f32>, // xyz = flame centroid (world), w = column radius
    params: vec4<f32>,        // x = column height, y = strength 0..1
};

struct HazeUniforms {
    view_proj: mat4x4<f32>,
    eye_time: vec4<f32>, // xyz = eye (world), w = time (s)
    counts: vec4<u32>,   // x = active columns
    columns: array<HazeColumn, MAX_HAZE_COLUMNS>,
};

@group(0) @binding(0) var<uniform> u: HazeUniforms;
@group(0) @binding(1) var scene_color: texture_2d<f32>;
@group(0) @binding(2) var haze_sampler: sampler;

struct HazeOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) @interpolate(flat) column: u32,
};

@vertex
fn vs_haze(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> HazeOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let q = corners[vi];
    let c = u.columns[min(ii, MAX_HAZE_COLUMNS - 1u)];
    let base = c.center_radius.xyz + vec3<f32>(0.0, 18.0, 0.0);
    let to_eye = u.eye_time.xyz - base;
    var right = cross(vec3<f32>(0.0, 1.0, 0.0), to_eye);
    if (length(right) < 1e-3) {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    right = normalize(right);
    let world = base + right * (q.x * c.center_radius.w) + vec3<f32>(0.0, q.y * c.params.x, 0.0);
    var out: HazeOut;
    out.clip_pos = u.view_proj * vec4<f32>(world, 1.0);
    out.local = q;
    out.column = ii;
    return out;
}

@fragment
fn fs_haze(in: HazeOut) -> @location(0) vec4<f32> {
    let c = u.columns[min(in.column, MAX_HAZE_COLUMNS - 1u)];
    let t = u.eye_time.w;
    let edge = 1.0 - smoothstep(0.45, 1.0, abs(in.local.x));
    let rise = smoothstep(0.0, 0.15, in.local.y) * (1.0 - smoothstep(0.4, 1.0, in.local.y));
    let mask = edge * rise * clamp(c.params.y, 0.0, 1.0);
    if (mask <= 0.002) {
        discard;
    }
    // Heat waves travel upward and shimmer sideways.
    let y = in.local.y * 6.0;
    let wave = vec2<f32>(
        sin(y * 4.1 - t * 7.3 + in.local.x * 3.0) + 0.5 * sin(y * 7.7 - t * 11.9),
        0.6 * cos(in.local.x * 9.0 + y * 3.3 - t * 9.1),
    );
    let dims = vec2<f32>(textureDimensions(scene_color));
    let uv = in.clip_pos.xy / dims + wave * (HAZE_UV_AMPLITUDE * mask);
    let refracted = textureSampleLevel(scene_color, haze_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
    let base = textureSampleLevel(scene_color, haze_sampler, in.clip_pos.xy / dims, 0.0).rgb;
    // Additive delta (HDR target is float): shifts the opaque scene without erasing
    // translucent layers drawn on top of the copy.
    return vec4<f32>((refracted - base) * mask, 0.0);
}
