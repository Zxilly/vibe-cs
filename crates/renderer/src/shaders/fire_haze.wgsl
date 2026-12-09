// FireFrameUniforms prefix shared with the fire sprites.
struct HazeFrame {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    depth_params: vec4<f32>,
    viewport_rect: vec4<f32>,
    clip_plane: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: HazeFrame;
@group(0) @binding(1) var opaque_color_tex: texture_2d<f32>;

// Rust appends the depth binding and load_scene_depth for the attachment's sample count.
struct HazeVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) @interpolate(flat) source: vec4<f32>,
};

@vertex
fn vs_haze(
    @builtin(vertex_index) vertex: u32,
    @location(0) origin_strength: vec4<f32>,
    @location(1) size: vec2<f32>,
) -> HazeVertex {
    let uv = vec2<f32>(f32(vertex & 1u), f32(vertex >> 1u));
    let right = vec3<f32>(frame.view_proj[0].x, 0.0, frame.view_proj[2].x);
    let horizontal = select(vec3<f32>(1.0, 0.0, 0.0), normalize(right), dot(right, right) > 1e-6);
    let world_pos = origin_strength.xyz
        + horizontal * ((2.0 * uv.x - 1.0) * size.x)
        + vec3<f32>(0.0, uv.y * size.y, 0.0);
    var out: HazeVertex;
    out.position = frame.view_proj * vec4<f32>(world_pos, 1.0);
    out.uv = uv;
    out.world_pos = world_pos;
    out.source = origin_strength;
    return out;
}

fn haze_hash(cell: vec2<f32>) -> vec2<f32> {
    var p = fract(vec3<f32>(cell.x, cell.y, cell.x) * vec3<f32>(0.1031, 0.1030, 0.0973));
    p = p + dot(p, p.yzx + vec3<f32>(33.33));
    return fract((p.xx + p.yz) * p.zy);
}

fn haze_noise(uv: vec2<f32>) -> vec2<f32> {
    let cell = floor(uv);
    let f = fract(uv);
    let t = f * f * (vec2<f32>(3.0) - 2.0 * f);
    let a = mix(haze_hash(cell), haze_hash(cell + vec2<f32>(1.0, 0.0)), t.x);
    let b = mix(haze_hash(cell + vec2<f32>(0.0, 1.0)), haze_hash(cell + vec2<f32>(1.0)), t.x);
    return mix(a, b, t.y) * 2.0 - 1.0;
}

fn haze_linear_depth(raw: f32) -> f32 {
    let near = frame.depth_params.x;
    let far = frame.depth_params.y;
    return near * far / (far - raw * (far - near));
}

fn haze_depth_fade(pixel: vec2<i32>, plume_depth: f32) -> f32 {
    let surface = load_scene_depth(pixel);
    let gap = haze_linear_depth(surface) - haze_linear_depth(plume_depth);
    return smoothstep(0.0, 14.0, gap);
}

fn haze_background_tap(
    pixel: vec2<i32>,
    bounds_min: vec2<i32>,
    bounds_max: vec2<i32>,
    position: vec3<f32>,
    depth_slope: vec2<f32>,
    original: vec3<f32>,
) -> vec3<f32> {
    let coord = clamp(pixel, bounds_min, bounds_max);
    let delta = vec2<f32>(coord) + vec2<f32>(0.5) - position.xy;
    let plume_depth = clamp(position.z + dot(depth_slope, delta), 0.0, 1.0);
    return mix(original, textureLoad(opaque_color_tex, coord, 0).rgb, haze_depth_fade(coord, plume_depth));
}

@fragment
fn fs_haze(in: HazeVertex) -> @location(0) vec4<f32> {
    let depth_slope = vec2<f32>(dpdx(in.position.z), dpdy(in.position.z));
    let x = abs(2.0 * in.uv.x - 1.0);
    let y = in.uv.y;
    let envelope = (1.0 - smoothstep(0.25, 1.0, x))
        * smoothstep(0.0, 0.16, y) * (1.0 - smoothstep(0.42, 1.0, y));
    if (envelope <= 0.001 || dot(vec4<f32>(in.world_pos, 1.0), frame.clip_plane) < 0.0) {
        discard;
    }

    let center = vec2<i32>(in.position.xy);
    let depth_fade = haze_depth_fade(center, in.position.z);
    let opacity = envelope * depth_fade * in.source.w;
    if (opacity <= 0.001) {
        discard;
    }

    // Scroll in world-up UVs. The finer octave rises faster and shears across the plume.
    let phase = in.source.xz * 0.017 + vec2<f32>(in.source.y * 0.013);
    let time = frame.eye_pos.w;
    let coarse = haze_noise(in.uv * vec2<f32>(2.3, 3.0) + phase - vec2<f32>(0.0, time * 1.1));
    let fine = haze_noise(in.uv * vec2<f32>(5.1, 7.0) + phase * 2.1 - vec2<f32>(time * 0.23, time * 3.1));
    let shift = (coarse * 0.72 + fine * 0.28) * vec2<f32>(1.0, 0.48);
    let pixel_scale = 6.0 * frame.viewport_rect.w / 1080.0;
    let shifted = in.position.xy + shift * (pixel_scale * envelope * depth_fade);

    // Depth-gate all four bilinear taps. Filtering color before checking depth would
    // pull foreground silhouettes into the plume even if the nearest tap were safe.
    let sample_pos = shifted - vec2<f32>(0.5);
    let base = vec2<i32>(floor(sample_pos));
    let fraction = fract(sample_pos);
    let bounds_min = vec2<i32>(frame.viewport_rect.xy);
    let bounds_max = min(vec2<i32>(frame.viewport_rect.xy + frame.viewport_rect.zw),
        vec2<i32>(textureDimensions(opaque_color_tex))) - vec2<i32>(1);
    let original = textureLoad(opaque_color_tex, center, 0).rgb;
    let nw = haze_background_tap(base, bounds_min, bounds_max, in.position.xyz, depth_slope, original);
    let ne = haze_background_tap(base + vec2<i32>(1, 0), bounds_min, bounds_max, in.position.xyz, depth_slope, original);
    let sw = haze_background_tap(base + vec2<i32>(0, 1), bounds_min, bounds_max, in.position.xyz, depth_slope, original);
    let se = haze_background_tap(base + vec2<i32>(1, 1), bounds_min, bounds_max, in.position.xyz, depth_slope, original);
    let color = mix(mix(nw, ne, fraction.x), mix(sw, se, fraction.x), fraction.y);
    return vec4<f32>(color, opacity);
}
