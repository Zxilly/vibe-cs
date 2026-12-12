struct Frame {
    view: mat4x4<f32>,
    projection: mat4x4<f32>,
}

struct SpritecardVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) light_feather: vec3<f32>,
    @location(3) view_pos: vec3<f32>,
}

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var base_texture: texture_2d<f32>;
@group(0) @binding(2) var sprite_sampler: sampler;
@group(0) @binding(3) var sprite_clamp_v: sampler;
@group(0) @binding(4) var sprite_repeat: sampler;
@group(1) @binding(0) var<uniform> bloom_to_scene_pixels: vec4<f32>;
@group(1) @binding(1) var scene_depth: texture_depth_2d;
@group(1) @binding(2) var scene_depth_msaa: texture_depth_multisampled_2d;

const CORNERS = array(
    vec2(-1.0, -1.0), vec2(1.0, -1.0), vec2(-1.0, 1.0),
    vec2(-1.0, 1.0), vec2(1.0, -1.0), vec2(1.0, 1.0),
);

// spritecard VS128 orientation 0. In view space the camera basis is XY.
@vertex
fn vs_glow(
    @builtin(vertex_index) vertex: u32,
    @location(0) center_radius: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) light_feather: vec3<f32>,
) -> SpritecardVertex {
    let corner = CORNERS[vertex];
    let radius = select(center_radius.w, 0.0, color.a < 0.0039215688593685626983642578125);
    let center = frame.view * vec4(center_radius.xyz, 1.0);
    var out: SpritecardVertex;
    out.view_pos = center.xyz + vec3(corner * radius, 0.0);
    out.position = frame.projection * vec4(out.view_pos, 1.0);
    out.uv = corner * vec2(0.5, -0.5) + vec2(0.5);
    let low = color.rgb * 0.077399380505084991455078125;
    let high = pow(
        color.rgb * 0.947867333889007568359375 + vec3(0.052132703363895416259765625),
        vec3(2.400000095367431640625),
    );
    out.color = vec4(select(high, low, color.rgb <= vec3(0.040449999272823333740234375)), color.a);
    out.light_feather = light_feather;
    return out;
}

// PS1024 D_DEPTH_FEATHERING. The particle constructor defaults the minimum
// and texture-dependent feather filter to zero (particles.dll 0x2be3b9–0x2be3ea).
// View space places the eye at the origin and preserves the world ray distance.
fn glow_depth_feather(view_pos: vec3<f32>, depth: f32, maximum: f32) -> f32 {
    if maximum <= 0.0 {
        return 1.0;
    }
    let scene_z = frame.projection[3].z / (depth + frame.projection[2].z);
    let scene_pos = view_pos * (scene_z / -view_pos.z);
    return clamp(distance(view_pos, scene_pos) / maximum, 0.0, 1.0);
}

// PS1024 additive, unsaturated, zero diffuse.
fn shade_glow(in: SpritecardVertex, depth: f32) -> vec4<f32> {
    let texel = textureSample(base_texture, sprite_sampler, in.uv);
    let alpha = texel.a * in.color.a * glow_depth_feather(in.view_pos, depth, in.light_feather.z);
    let rgb = texel.rgb * in.color.rgb;
    let lit = rgb * in.light_feather.x;
    return vec4((lit * in.light_feather.y) * alpha, 0.0);
}

@fragment
fn fs_glow(in: SpritecardVertex) -> @location(0) vec4<f32> {
    return shade_glow(in, textureLoad(scene_depth, scene_pixel(in.position.xy), 0));
}

@fragment
fn fs_glow_msaa(in: SpritecardVertex) -> @location(0) vec4<f32> {
    return shade_glow(in, textureLoad(scene_depth_msaa, scene_pixel(in.position.xy), 0));
}

fn scene_pixel(pixel: vec2<f32>) -> vec2<i32> {
    return vec2<i32>(pixel * bloom_to_scene_pixels.xy + bloom_to_scene_pixels.zw);
}

// The effects target uses its own viewport; compare against the corresponding scene pixel.
@fragment
fn fs_glow_bloom(in: SpritecardVertex) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_depth, scene_pixel(in.position.xy), 0);
    let rgba = shade_glow(in, depth);
    if in.position.z > depth {
        discard;
    }
    return rgba;
}

@fragment
fn fs_glow_bloom_msaa(in: SpritecardVertex) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_depth_msaa, scene_pixel(in.position.xy), 0);
    let rgba = shade_glow(in, depth);
    if in.position.z > depth {
        discard;
    }
    return rgba;
}

struct TrailVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec4<f32>,
    @location(1) color: vec4<f32>,
    @location(2) view_pos: vec3<f32>,
    @location(3) @interpolate(flat) controls: vec4<f32>,
    @location(4) @interpolate(flat) address: u32,
}

fn trail_view_point(p: vec4<f32>) -> vec4<f32> {
    return vec4((frame.view * vec4(p.xyz, 1.0)).xyz, p.w);
}

@vertex
fn vs_trail(
    @builtin(vertex_index) vertex: u32,
    @location(0) p0: vec4<f32>, @location(1) p1: vec4<f32>,
    @location(2) p2: vec4<f32>, @location(3) p3: vec4<f32>,
    @location(4) color: vec4<f32>, @location(5) first: vec4<f32>,
    @location(6) second: vec4<f32>, @location(7) controls: vec4<f32>,
    @location(8) tex: vec4<f32>,
) -> TrailVertex {
    let corner = CORNERS[vertex];
    let points = array(trail_view_point(p0), trail_view_point(p1), trail_view_point(p2), trail_view_point(p3));
    var out: TrailVertex;
    out.view_pos = spritecard_trail_vertex(points, vec3(0.0), corner);
    out.position = frame.projection * vec4(out.view_pos, 1.0);
    let local = spritecard_trail_uv(corner, vec4(0.0, 0.0, 1.0, 1.0));
    let uv = vec2(local.x, local.y * tex.x + tex.y);
    // The instance rectangles already include the SHEET crop expansion.
    out.uv = spritecard_trail_sheet_uv(vec4(uv, uv), first, second, vec4(0.0, 0.0, 1.0, 1.0));
    out.color = vec4(color.rgb, color.a * mix(1.0, tex.z, local.y));
    out.controls = controls;
    out.address = u32(tex.w);
    return out;
}

fn shade_trail(in: TrailVertex, depth: f32) -> vec4<f32> {
    let flags = 32768u | 1024u | ((in.address & 1u) << 14u);
    let texel = spritecard_trail_frames(base_texture, sprite_repeat, sprite_clamp_v, sprite_sampler,
        in.uv, in.controls.x, 1.0, (in.address & 2u) != 0u, false, flags);
    var alpha = in.color.a * texel.a;
    if in.controls.w > in.controls.z {
        let inverse_depth = vec2(1.0, frame.projection[2].z) / frame.projection[3].z;
        alpha = spritecard_trail_feather(alpha, texel.a, depth, in.view_pos, vec3(0.0),
            vec3(0.0, 0.0, -1.0), vec2(0.0, 1.0), inverse_depth, in.controls.zw, 0.0);
    }
    return spritecard_trail_blend_output(texel.rgb * in.color.rgb, alpha, in.controls.y);
}

@fragment
fn fs_trail(in: TrailVertex) -> @location(0) vec4<f32> {
    return shade_trail(in, textureLoad(scene_depth, scene_pixel(in.position.xy), 0));
}

@fragment
fn fs_trail_msaa(in: TrailVertex) -> @location(0) vec4<f32> {
    return shade_trail(in, textureLoad(scene_depth_msaa, scene_pixel(in.position.xy), 0));
}

@fragment
fn fs_trail_bloom(in: TrailVertex) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_depth, scene_pixel(in.position.xy), 0);
    let rgba = shade_trail(in, depth);
    if in.position.z > depth { discard; }
    return rgba;
}

@fragment
fn fs_trail_bloom_msaa(in: TrailVertex) -> @location(0) vec4<f32> {
    let depth = textureLoad(scene_depth_msaa, scene_pixel(in.position.xy), 0);
    let rgba = shade_trail(in, depth);
    if in.position.z > depth { discard; }
    return rgba;
}
