struct FxFrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,      // xyz = eye world pos, w = time_sec
    sun_dir: vec4<f32>,      // xyz = normalized sun dir, w = z_near
    sun_color: vec4<f32>,    // rgb = linear sun color, w = z_far
    sky_color: vec4<f32>,    // rgb = linear sky ambient, w = viewport_width
    ground_color: vec4<f32>, // rgb = linear ground ambient, w = viewport_height
    clip_plane: vec4<f32>,   // cutaway clip plane
    flags: vec4<f32>,        // x = soft_depth_enabled (0 or 1), yzw = reserved
    fog_grad: vec4<f32>,     // map gradient fog: -start/span, 1/span, max_opacity, exponent
    fog_height: vec4<f32>,   // height band: end/span, -1/span, exponent, w = world scale
    fog_color: vec4<f32>,    // rgb = linear fog color, w = world origin altitude
};

@group(0) @binding(0) var<uniform> frame: FxFrameUniforms;
