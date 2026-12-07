// Unified CS2 Combat FX, Ground Fire, Ribbon Trails, and Instanced 3D Projectile/Debris shader.
//
// Entry points:
// - `vs_sprite` / `fs_sprite`: soft-depth animated sprite-sheet billboards, additive/alpha fire
//   & combat particles, procedural flares/rings, and grenade ribbon trails.
// - `vs_mesh` / `fs_mesh`: shaded 3D instanced brass shell casings, dropped magazines,
//   spinning flying grenades, and 90Hz breakable prop debris shards.

struct FxFrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,      // xyz = eye world pos, w = time_sec
    sun_dir: vec4<f32>,      // xyz = normalized sun dir, w = z_near
    sun_color: vec4<f32>,    // rgb = linear sun color, w = z_far
    sky_color: vec4<f32>,    // rgb = linear sky ambient, w = viewport_width
    ground_color: vec4<f32>, // rgb = linear ground ambient, w = viewport_height
    clip_plane: vec4<f32>,   // cutaway clip plane
    flags: vec4<f32>,        // x = soft_depth_enabled (0 or 1), yzw = reserved
};

@group(0) @binding(0) var<uniform> frame: FxFrameUniforms;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var fx_sampler: sampler;

// Per-sheet sprite texture bound in group 1 for `fs_sprite`.
@group(1) @binding(0) var sprite_tex: texture_2d<f32>;

struct SpriteVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    // x = soft_depth_range (0 disables soft fade)
    // y = mode (0 = textured sprite, 1 = procedural radial glow, 2 = ribbon trail, 3 = shockwave ring)
    // z = lit_factor (0 = emissive/unlit, 1 = hemisphere+sun lit smoke/dust/blood)
    // w = radial_feather / extra
    @location(3) params: vec4<f32>,
};

struct SpriteOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>,
    @location(4) view_depth: f32,
};

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

@vertex
fn vs_sprite(in: SpriteVertex) -> SpriteOut {
    var out: SpriteOut;
    let clip = frame.view_proj * vec4<f32>(in.pos, 1.0);
    out.clip_pos = clip;
    out.world_pos = in.pos;
    out.uv = in.uv;
    out.color = in.color;
    out.params = in.params;
    out.view_depth = clip.w;
    return out;
}

@fragment
fn fs_sprite(in: SpriteOut) -> @location(0) vec4<f32> {
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let mode = u32(in.params.y + 0.5);
    var tex_rgba: vec4<f32>;

    if (mode == 1u) {
        // Procedural radial hot core + soft halo (flares, C4 LED, sparks, muzzle core).
        let d = length(in.uv - vec2<f32>(0.5)) * 2.0;
        let core = exp(-d * d * 7.5);
        let halo = exp(-d * d * 2.2) * 0.45;
        let intensity = clamp(core + halo, 0.0, 1.0) * (1.0 - smoothstep(0.75, 1.0, d));
        tex_rgba = vec4<f32>(vec3<f32>(1.0), intensity);
    } else if (mode == 2u) {
        // Tapered grenade/tracer ribbon trail (u = along trail, v = across ribbon).
        let across = abs(in.uv.y - 0.5) * 2.0;
        let edge = 1.0 - smoothstep(0.25, 1.0, across);
        let core = exp(-across * across * 5.0);
        tex_rgba = vec4<f32>(vec3<f32>(0.75 + 0.25 * core), edge);
    } else if (mode == 3u) {
        // Expanding thin shockwave / water ripple ring.
        let d = length(in.uv - vec2<f32>(0.5)) * 2.0;
        let ring_r = clamp(in.params.w, 0.1, 0.92);
        let ring = exp(-pow((d - ring_r) * 10.0, 2.0)) * (1.0 - smoothstep(0.92, 1.0, d));
        tex_rgba = vec4<f32>(vec3<f32>(1.0), ring);
    } else {
        tex_rgba = textureSample(sprite_tex, fx_sampler, in.uv);
    }

    // Soft depth intersection fade against scene Depth32Float.
    var depth_fade: f32 = 1.0;
    if (frame.flags.x > 0.5 && in.params.x > 0.05) {
        let dims = vec2<i32>(textureDimensions(scene_depth, 0));
        let pix = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));
        let raw_d = textureLoad(scene_depth, pix, 0);
        if (raw_d < 0.9999) {
            let z_near = max(frame.sun_dir.w, 0.5);
            let z_far = max(frame.sun_color.w, z_near + 10.0);
            let scene_z = linearize_depth(raw_d, z_near, z_far);
            let delta = scene_z - max(in.view_depth, z_near);
            depth_fade = clamp(delta / in.params.x, 0.0, 1.0);
        }
    }

    let lit_factor = clamp(in.params.z, 0.0, 1.0);
    let ambient = mix(frame.ground_color.rgb, frame.sky_color.rgb, 0.6) * 0.72 + frame.sun_color.rgb * 0.35;
    let shade = mix(vec3<f32>(1.0), ambient, lit_factor);

    let final_rgb = tex_rgba.rgb * in.color.rgb * shade;
    let final_a = tex_rgba.a * in.color.a * depth_fade;
    if (final_a <= 0.002) {
        discard;
    }
    return vec4<f32>(final_rgb, final_a);
}

// ── Instanced 3D Rigid-Body Meshes (Shell Casings, Magazines, Grenades, Breakable Debris) ──

struct MeshVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

struct MeshInstance {
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,
    // x = metalness, y = roughness, z = emissive, w = pad
    @location(7) material: vec4<f32>,
};

struct MeshOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) material: vec4<f32>,
};

@vertex
fn vs_mesh(v: MeshVertex, inst: MeshInstance) -> MeshOut {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    let world_p = (model * vec4<f32>(v.pos, 1.0)).xyz;
    let world_n = normalize((model * vec4<f32>(v.normal, 0.0)).xyz + vec3<f32>(0.0, 1e-5, 0.0));

    var out: MeshOut;
    out.clip_pos = frame.view_proj * vec4<f32>(world_p, 1.0);
    out.world_pos = world_p;
    out.normal = world_n;
    out.color = inst.color;
    out.material = inst.material;
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let n = normalize(in.normal + vec3<f32>(0.0, 1e-5, 0.0));
    let sun = normalize(frame.sun_dir.xyz);
    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let ndotl = max(dot(n, sun), 0.0);
    let hemi = mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5);

    let metalness = clamp(in.material.x, 0.0, 1.0);
    let roughness = clamp(in.material.y, 0.08, 1.0);
    let emissive = max(in.material.z, 0.0);

    let half_v = normalize(sun + view_dir);
    let spec_pow = mix(96.0, 10.0, roughness);
    let spec_term = pow(max(dot(n, half_v), 0.0), spec_pow);
    let fresnel = pow(1.0 - max(dot(n, view_dir), 0.0), 4.0);

    let diff_color = in.color.rgb * (1.0 - metalness * 0.72);
    let spec_color = mix(vec3<f32>(0.06), in.color.rgb, metalness);

    let diffuse = diff_color * (hemi * 0.65 + frame.sun_color.rgb * (ndotl * 0.85));
    let specular = spec_color * (frame.sun_color.rgb * spec_term * 1.4 + hemi * fresnel * 0.6);
    let lit = diffuse + specular + in.color.rgb * emissive;
    return vec4<f32>(lit, in.color.a);
}
