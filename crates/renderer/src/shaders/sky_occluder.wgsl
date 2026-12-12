// sky_occluder:49f5d195, S0 D0..2 have no pixel program. Emulate the
// stencil selection separately because the renderer uses stencil-less D32F.
@group(0) @binding(0) var<uniform> clip_from_local: mat4x4<f32>;
@group(0) @binding(1) var marks: texture_2d<f32>;
@group(0) @binding(2) var marks_ms: texture_multisampled_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var depth_ms: texture_depth_multisampled_2d;

@vertex
fn geometry(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return clip_from_local * vec4(position, 1.0);
}

@fragment
fn mark() -> @location(0) f32 {
    // R8Unorm stores only StencilRef (bit 7) or clear.
    return 128.0 / 255.0;
}

@vertex
fn fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let xy = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    // client 11f1682/11f168f: both viewport depth endpoints are 1.0.
    return vec4(xy[i], 1.0, 1.0);
}

@fragment
fn slam(@builtin(position) p: vec4<f32>) {
    if textureLoad(marks, vec2<i32>(p.xy), 0).r == 0.0 { discard; }
}

@fragment
fn slam_ms(@builtin(position) p: vec4<f32>, @builtin(sample_index) s: u32) {
    if textureLoad(marks_ms, vec2<i32>(p.xy), i32(s)).r == 0.0 { discard; }
}

@fragment
fn copy_depth(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(depth, vec2<i32>(p.xy), 0);
}

@fragment
fn copy_depth_ms(@builtin(position) p: vec4<f32>, @builtin(sample_index) s: u32) -> @builtin(frag_depth) f32 {
    return textureLoad(depth_ms, vec2<i32>(p.xy), i32(s));
}
