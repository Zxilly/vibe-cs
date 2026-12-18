// Unified CS2 Combat FX, Ground Fire, and Instanced 3D Casing/Debris shader.
//
// Entry points:
// - `vs_sprite` / `fs_sprite`: soft-depth animated VPK sprite-sheet billboards & additive tracers.
// - `vs_mesh` / `fs_mesh`: shaded opaque 3D instanced brass shell casings, dropped magazines,
//   and 90Hz breakable prop debris shards.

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
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var fx_sampler: sampler;

// Per-sheet sprite texture bound in group 1 for `fs_sprite`.
@group(1) @binding(0) var sprite_tex: texture_2d<f32>;

struct SpriteVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    // x = soft_depth_range (0 disables soft fade)
    // y = mode (0 = VPK sprite texture, 1 = procedural fallback radial glow when VPK absent)
    // z = lit_factor (0 = emissive/unlit, 1 = hemisphere+sun lit smoke/dust/blood)
    // w = isolated bloom overbright relative to the regular flash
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

// Map gradient (distance + height) fog: the gradient branch of `map_full.wgsl::eval_map_fog`
// verbatim, fed from the active map's `LightingUniforms.grad_fog*` (CS2 `buildFogUniforms` packing:
// x/y = -start/span, 1/span; z = max_opacity; w = exponent; height band = end/span, -1/span, exp;
// fog_height.w = world scale, fog_color.w = world origin altitude). Returns (in-scatter, transmittance).
// Cubemap fog is not applied here (needs the map's fog cube binding).
fn fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

fn eval_map_gradient_fog(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec4<f32> {
    let ray = world_pos - eye_pos;
    let world_scale = frame.fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + frame.fog_color.w;
    var gradient: f32 = 0.0;
    if (frame.fog_grad.z > 0.0) {
        let t = clamp(frame.fog_grad.x + frame.fog_grad.y * dist, 0.0, 1.0);
        gradient = pow(t, max(frame.fog_grad.w, 1e-6))
            * fog_height_amount(frame.fog_height.xyz, altitude)
            * frame.fog_grad.z;
    }
    return vec4<f32>(frame.fog_color.rgb * gradient, 1.0 - gradient);
}

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

// Screen particles live in clip space after the viewmodel, with no world depth fade.
struct ScreenVertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) atlas: vec4f,
}

@vertex
fn vs_screen(in: SpriteVertex) -> ScreenVertex {
    return ScreenVertex(vec4f(in.pos, 1.), in.uv, in.color, in.params);
}

@fragment
fn fs_screen(in: ScreenVertex) -> @location(0) vec4f {
    let p = in.uv * 2. - 1.;
    let uv = p * 0.75 + 0.5;
    let sheet = textureSample(sprite_tex, fx_sampler, mix(in.atlas.xy, in.atlas.zw, clamp(uv, vec2f(0.), vec2f(1.))));
    let flecks = sheet.a * (1. - smoothstep(0.88, 1., max(abs(p.x), abs(p.y)) * 1.5));
    let glow = exp(-dot(p, p) * 5.) * (1. - smoothstep(0.75, 1., length(p)));
    let strength = in.color.a * (0.14 * glow + 0.65 * flecks);
    return vec4f(in.color.rgb * strength * 3., strength * 0.35);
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
    return shade_sprite(in, in.clip_pos.xy);
}

@fragment
fn fs_world_bloom(in: SpriteOut) -> @location(0) vec4<f32> {
    let full = textureDimensions(scene_depth, 0);
    let quarter = max(full / 4u, vec2<u32>(1u));
    let pixel = in.clip_pos.xy * vec2<f32>(full) / vec2<f32>(quarter);
    let color = shade_sprite(in, pixel);
    return vec4<f32>(color.rgb * in.params.w, color.a);
}

fn shade_sprite(in: SpriteOut, pixel: vec2<f32>) -> vec4<f32> {
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let mode = u32(in.params.y + 0.5);
    var tex_rgba: vec4<f32>;

    if (mode == 1u) {
        // Fallback radial glow when VPK sprite sheets are absent in headless tests.
        let d = length(in.uv - vec2<f32>(0.5)) * 2.0;
        let core = exp(-d * d * 7.5);
        let halo = exp(-d * d * 2.2) * 0.45;
        let intensity = clamp(core + halo, 0.0, 1.0) * (1.0 - smoothstep(0.75, 1.0, d));
        tex_rgba = vec4<f32>(vec3<f32>(1.0), intensity);
    } else {
        tex_rgba = textureSample(sprite_tex, fx_sampler, in.uv);
    }

    // Soft depth intersection fade against scene Depth32Float.
    var depth_fade: f32 = 1.0;
    if (frame.flags.x > 0.5 && in.params.x > 0.05) {
        let dims = vec2<i32>(textureDimensions(scene_depth, 0));
        let pix = clamp(vec2<i32>(pixel), vec2<i32>(0), dims - vec2<i32>(1));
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
    // Lit media (dust/smoke/debris puffs/blood mist): the map's linear HDR hemisphere ambient plus sun
    // with Valve's squared half-Lambert wrap; the billboard normal faces the eye. Emissive sprites
    // (lit_factor = 0: sparks, muzzle flash, fire glow, tracers) stay self-lit.
    let bb_n = normalize(frame.eye_pos.xyz - in.world_pos + vec3<f32>(0.0, 1e-5, 0.0));
    let half_lambert = dot(bb_n, frame.sun_dir.xyz) * 0.5 + 0.5;
    let ambient = mix(frame.ground_color.rgb, frame.sky_color.rgb, bb_n.y * 0.5 + 0.5)
        + frame.sun_color.rgb * (half_lambert * half_lambert);
    let shade = mix(vec3<f32>(1.0), ambient, lit_factor);

    let final_rgb = tex_rgba.rgb * in.color.rgb * shade;
    let final_a = tex_rgba.a * in.color.a * depth_fade;
    if (final_a <= 0.002) {
        discard;
    }
    // Alpha-blended lit media receive full map fog in-scatter; additive/emissive sprites are only
    // attenuated by fog transmittance so distant flashes fade naturally in dense fog.
    let fog = eval_map_gradient_fog(in.world_pos, frame.eye_pos.xyz);
    return vec4<f32>(final_rgb * fog.a + fog.rgb * lit_factor, final_a);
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
    let fog = eval_map_gradient_fog(in.world_pos, frame.eye_pos.xyz);
    return vec4<f32>(lit * fog.a + fog.rgb, 1.0);
}
