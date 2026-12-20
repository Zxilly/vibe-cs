// Field layout shared by the view ray and directional-light depth passes.
const MAX_CLOUDS: u32 = 8u;
const MAX_BLAST_HOLES: u32 = 5u;
const SMOKE_SPAN: f32 = 640.0; // 32 cells * 20 units
const SLOT_EDGE: f32 = 34.0;   // 32 inner voxels + 1 border on each side

struct SmokeCloudGpu {
    origin_slot: vec4<f32>,    // xyz = world origin, w = atlas_slot (0..7)
    aabb_min: vec4<f32>,       // xyz = world occupied min, w = field_mix (0..1)
    aabb_max: vec4<f32>,       // xyz = world occupied max, w = opacity (0..1)
    state: vec4<f32>,          // x = age_sec, yz = inner/outer reveal radii, w = clock_sec
    dye_color: vec4<f32>,      // rgb = CT/T team dye tint, w = dye_strength
    light_flags: vec4<f32>,    // x = has_light_probe, y = has_networked_field (0 or 1), z = dissolve, w = dye fade
};

struct SmokeBlastHoleGpu {
    pos_radius: vec4<f32>,     // xyz = world pos, w = radius
    params: vec4<f32>,         // x = carve_strength (0..1), y = age in seconds, zw = pad
};

struct SmokeBulletTunnelGpu {
    start_radius: vec4<f32>,   // xyz = world start, w = age_fraction (0..1)
    end_strength: vec4<f32>,   // xyz = world delta (end - start), w = 1 / length_sq(delta)
    params: vec4<f32>,         // y = radius, z = radiance enabled
};

struct SmokeSceneBuffer {
    clouds: array<SmokeCloudGpu, 8>,
    blasts: array<SmokeBlastHoleGpu, 5>,
    bullets: array<SmokeBulletTunnelGpu, 16>,
};

@group(0) @binding(1) var<uniform> scene: SmokeSceneBuffer;
@group(0) @binding(2) var smoke_atlas_3d: texture_3d<f32>;
@group(0) @binding(3) var smoke_noise_3d: texture_3d<f32>;
@group(0) @binding(4) var blue_noise: texture_2d<f32>;
@group(0) @binding(6) var linear_clamp: sampler;
@group(0) @binding(7) var linear_repeat: sampler;

fn world_to_source(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(v.x, -v.z, v.y);
}

fn intersect_aabb(ro: vec3<f32>, inv_rd: vec3<f32>, bmin: vec3<f32>, bmax: vec3<f32>) -> vec2<f32> {
    let t0 = (bmin - ro) * inv_rd;
    let t1 = (bmax - ro) * inv_rd;
    let tmin = min(t0, t1);
    let tmax = max(t0, t1);
    let enter = max(max(tmin.x, tmin.y), tmin.z);
    let exit_t = min(min(tmax.x, tmax.y), tmax.z);
    return vec2<f32>(enter, exit_t);
}

fn cloud_atlas_uvw(slot: f32, uvw: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0));
    let inner_xy = (clamped.xy * 32.0 + 1.0) / SLOT_EDGE;
    let total_z = SLOT_EDGE * f32(MAX_CLOUDS);
    let inner_z = (slot * SLOT_EDGE + clamped.z * 32.0 + 1.0) / total_z;
    return vec3<f32>(inner_xy, inner_z);
}

fn low_noise_position(q: vec3<f32>, t: f32) -> vec3<f32> {
    let phase = t + sin(t * 0.5) * 0.02;
    let angle = t * 0.04 + (0.2 + (sin(q.z * 5.0) + 0.5) * 0.15)
        * sin(t * 0.5 + 0.5) * sin(t * 0.187 + 0.5) * 0.2;
    let cs = cos(angle);
    let sn = sin(angle);
    let rotated = mat2x2<f32>(vec2<f32>(cs, sn), vec2<f32>(-sn, cs)) * q.xy;
    let x = rotated.x + 0.05 * sin(phase + q.z * 2.7);
    let z = q.z + 0.05 * (cos(phase + rotated.x * 2.7)
        + sin(x * 3.0 + t * 0.35) + sin(rotated.y * 2.84 + t * 0.235));
    return vec3<f32>(x, rotated.y, z);
}

fn smoke_noise_drift(t: f32) -> vec3<f32> {
    return vec3<f32>(2.0, 2.0, 4.5) * (t * 0.1);
}
