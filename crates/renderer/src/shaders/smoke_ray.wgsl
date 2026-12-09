// Half-resolution CS2 32^3 Voxel Volumetric Smoke Raymarch pass.
//
// 1:1 port of `08e0becc:apps/web/src/domain/scene3d/smokeRayShader.ts` + `smokeBulletChannels.ts`:
// - CS2 HE cavity law (5 slots, 179/239/250u, 0% residual) and 16 bullet channels (r=20u, 1s).
// - Up to 8 concurrent 32^3 voxel smoke clouds packed in a padded 3D atlas (34x34x(34*8)).
// - Per-cloud 6-face light probe irradiance + sun visibility field (`smoke_light_atlas_3d`,
//   RGBA16F 34x34x(34*8)) sampled at domain-warped `light_uv`.
// - CS2 `smokeNoiseHeight` (`dot(rg, vec2(1.0, 0.95)) * (4.6 * 1.05)`) over the 128^3
//   Worley-Perlin 3D volume + 256^2 blue-noise spatiotemporal ray jitter.
// - Camera-basis-aligned 2-octave domain-warped `turbulence_at` with finite-difference
//   coarse & fine slopes (`light_normal`, `light_uv`) and voxel-density `surface_normal`.
// - Opaque CS2 core/fringe extinction (`0.98 * opacity^2 * (fringe * 0.15 + core * 0.22)`)
//   integrated via `exp2(-total_ext * step_len)` with early opaque cutoff (`alpha > 0.991`).
// - HE blast cavities, bullet ray channels, maturity edge calibration, and luminance-preserving CT/T dye transfer.

const MAX_CLOUDS: u32 = 8u;
const MAX_BLAST_HOLES: u32 = 5u;
const HE_CORE_RADIUS: f32 = 179.0;
const HE_FEATHER_RADIUS: f32 = 239.0;
const HE_INFLUENCE_RADIUS: f32 = 250.0;
const HE_RESIDUAL_DENSITY: f32 = 0.0;
const MAX_BULLET_TUNNELS: u32 = 16u;
const BULLET_RADIUS: f32 = 20.0;
const BULLET_RADIUS_SQ: f32 = 400.0;
const BULLET_IMPACT_TAPER: f32 = 0.01;
const BULLET_SHIFT_DIST: f32 = 20.0;
const MIN_ENTRY_DISTANCE: f32 = 4.0;
const SMOKE_SPAN: f32 = 640.0; // 32 cells * 20 units
const SLOT_EDGE: f32 = 34.0;   // 32 inner voxels + 1 border on each side
const MAX_STEPS: u32 = 128u;
const BASE_STEP_SIZE: f32 = 6.0;
// Early ray termination once transmittance < 0.005 (dense CS2 core reads 100% opaque).
const OPAQUE_STOP_ALPHA: f32 = 0.995;
// Dual-lobe Henyey-Greenstein sun phase (forward silver lining + weak back-scatter).
const PHASE_FORWARD_G: f32 = 0.45;
const PHASE_BACK_G: f32 = -0.2;
const PHASE_FORWARD_WEIGHT: f32 = 0.7;
const PHASE_BLEND: f32 = 0.5;
const PHASE_MAX: f32 = 3.0;
// Dynamic combat point lights (muzzle flash / molotov fire) in-scattered inside the smoke.
const MAX_POINT_LIGHTS: u32 = 4u;
const POINT_SCATTER: f32 = 0.35;
const MIN_CELL_DENSITY: f32 = 0.01;
const RAY_EPSILON: f32 = 1e-8;
const LUMA: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

// CS2 `SMOKE_RAY_CONFIG.turbulence` constants.
const TB_NOISE_GAIN: f32 = 4.83; // 4.6 * 1.05
const TB_CLOCK_RATE: f32 = 1.5;
const TB_PHASE_WOBBLE_FREQ: f32 = 0.5;
const TB_PHASE_WOBBLE_AMP: f32 = 0.02;
const TB_ANGLE_DRIFT_RATE: f32 = 0.04;
const TB_ANGLE_MOD_FREQ_B: f32 = 0.187;
const TB_ANGLE_MOD_Z_FREQ: f32 = 35.0;
const TB_ANGLE_MOD_Z_BASE: f32 = 0.2;
const TB_ANGLE_MOD_Z_AMP: f32 = 0.15;
const TB_ANGLE_MOD_SCALE: f32 = 0.2;
const TB_DOMAIN_SCALE: f32 = 7.0;
const TB_WARP_AMP: f32 = 0.05;
const TB_WARP_X_FREQ_Z: f32 = 18.9;
const TB_WARP_Z_FREQ_COS_X: f32 = 2.7;
const TB_WARP_Z_FREQ_SIN_X: f32 = 3.0;
const TB_WARP_Z_TIME_RATE_X: f32 = 0.35;
const TB_WARP_Z_FREQ_SIN_Y: f32 = 2.84;
const TB_WARP_Z_TIME_RATE_Y: f32 = 0.235;
const TB_COARSE_FREQ: f32 = 3.0;
const TB_NOISE_UV_SCALE: f32 = 0.07;
const TB_FINITE_DIFF_OFFSET: f32 = 0.2;
const TB_SLOPE_Z: f32 = 0.26666668; // 0.8 / 3.0
const TB_FINE_NORMAL_WARP: f32 = 0.06;
const TB_FINE_COARSE_EXP: f32 = 0.1;
const TB_FINE_COARSE_EPS: f32 = 1e-6;
const TB_FINE_VERTICAL_SCALE: f32 = 0.3;
const TB_FINE_TIME_RATE: f32 = 0.25;
const TB_VIEW_DIST_SCALE: f32 = 0.005;
const TB_VIEW_WEIGHT_SCALE: f32 = 0.35;
const TB_RADIAL_SLOPE_SCALE: f32 = 3.2; // 640 / 200
const TB_LIGHT_UV_SURFACE_OFFSET: f32 = 0.025;
const TB_LIGHT_UV_SLOPE_OFFSET: f32 = 0.05;
const TB_HEIGHT_BASELINE: f32 = 0.95;

struct SmokeFrameUniforms {
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,        // xyz = world eye, w = time_sec
    sun_dir: vec4<f32>,        // xyz = normalized world dir to sun, w = z_near
    sun_color: vec4<f32>,      // rgb = linear sun radiance, w = z_far
    sky_color: vec4<f32>,      // rgb = linear sky ambient, w = half_width
    ground_color: vec4<f32>,   // rgb = linear ground ambient, w = half_height
    counts: vec4<u32>,         // x = cloud_count, y = blast_count, z = bullet_count, w = frame_index
    full_dims: vec4<f32>,      // x = full_w, y = full_h, z = inv_full_w, w = inv_full_h
    point_pos_radius: array<vec4<f32>, 4>,      // xyz = world pos, w = cutoff radius
    point_color_intensity: array<vec4<f32>, 4>, // rgb = linear color, w = intensity
    point_counts: vec4<u32>,                    // x = active combat point light count
};

struct SmokeCloudGpu {
    origin_slot: vec4<f32>,    // xyz = world origin, w = atlas_slot (0..7)
    aabb_min: vec4<f32>,       // xyz = world occupied min, w = field_mix (0..1)
    aabb_max: vec4<f32>,       // xyz = world occupied max, w = opacity (0..1)
    state: vec4<f32>,          // x = age_sec, y = radius, z = extinction_scale, w = clock_sec
    dye_color: vec4<f32>,      // rgb = CT/T team dye tint, w = dye_strength
    light_flags: vec4<f32>,    // x = has_light_probe, y = has_networked_field (0 or 1), zw = pad
};

struct SmokeBlastHoleGpu {
    pos_radius: vec4<f32>,     // xyz = world pos, w = radius
    params: vec4<f32>,         // x = carve_strength (0..1), y = glow_strength (0..1), zw = pad
};

struct SmokeBulletTunnelGpu {
    start_radius: vec4<f32>,   // xyz = world start, w = age_fraction (0..1)
    end_strength: vec4<f32>,   // xyz = world delta (end - start), w = 1 / length_sq(delta)
    params: vec4<f32>,         // x = fresh (1 = not yet in networked occupancy), y = radius
};

struct SmokeSceneBuffer {
    clouds: array<SmokeCloudGpu, 8>,
    blasts: array<SmokeBlastHoleGpu, 5>,
    bullets: array<SmokeBulletTunnelGpu, 16>,
};

@group(0) @binding(0) var<uniform> frame: SmokeFrameUniforms;
@group(0) @binding(1) var<uniform> scene: SmokeSceneBuffer;
@group(0) @binding(2) var smoke_atlas_3d: texture_3d<f32>;
@group(0) @binding(3) var smoke_noise_3d: texture_3d<f32>;
@group(0) @binding(4) var blue_noise_2d: texture_2d<f32>;
@group(0) @binding(5) var scene_depth: texture_depth_2d;
@group(0) @binding(6) var linear_clamp: sampler;
@group(0) @binding(7) var linear_repeat: sampler;
@group(0) @binding(8) var smoke_light_atlas_3d: texture_3d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

struct RayOut {
    @location(0) color_alpha: vec4<f32>,   // rgb = premultiplied HDR radiance, a = opacity (1 - T)
    @location(1) depth_moments: vec4<f32>, // x = max 2x2 scene linear_z, y = smoke exit_z, z = smoke enter_z, w = alpha
};

struct TurbulenceSample {
    height: f32,
    shading: f32,
    light_uv: vec3<f32>,
    light_normal: vec3<f32>,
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
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn world_to_source(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(v.x, -v.z, v.y);
}

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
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

fn dist_sq_point_segment(p: vec3<f32>, a: vec3<f32>, b: vec3<f32>) -> f32 {
    let ab = b - a;
    let ap = p - a;
    let len_sq = max(dot(ab, ab), 1e-6);
    let t = clamp(dot(ap, ab) / len_sq, 0.0, 1.0);
    let diff = ap - ab * t;
    return dot(diff, diff);
}

fn cloud_atlas_uvw(slot: f32, uvw: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0));
    let inner_xy = (clamped.xy * 32.0 + 1.0) / SLOT_EDGE;
    let total_z = SLOT_EDGE * f32(MAX_CLOUDS);
    let inner_z = (slot * SLOT_EDGE + clamped.z * 32.0 + 1.0) / total_z;
    return vec3<f32>(inner_xy, inner_z);
}

fn field_density(cloud: SmokeCloudGpu, uvw: vec3<f32>, edge_weight: f32) -> f32 {
    if (any(uvw < vec3<f32>(0.0)) || any(uvw > vec3<f32>(1.0))) {
        return 0.0;
    }
    let texel = textureSampleLevel(
        smoke_atlas_3d,
        linear_clamp,
        cloud_atlas_uvw(cloud.origin_slot.w, uvw),
        0.0,
    );
    let mix_t = clamp(cloud.aabb_min.w, 0.0, 1.0);
    let expanded = mix(texel.r, texel.g, mix_t);
    let core = mix(texel.b, texel.a, mix_t);
    return mix(core, max(expanded, core), edge_weight);
}

fn sample_cloud_light(cloud: SmokeCloudGpu, uvw: vec3<f32>) -> vec4<f32> {
    let clamped = clamp(uvw, vec3<f32>(0.03), vec3<f32>(0.97));
    return textureSampleLevel(
        smoke_light_atlas_3d,
        linear_clamp,
        cloud_atlas_uvw(cloud.origin_slot.w, clamped),
        0.0,
    );
}

fn smoke_noise_height(uv3: vec3<f32>) -> f32 {
    let rg = textureSampleLevel(smoke_noise_3d, linear_repeat, uv3, 0.0).rg;
    return dot(rg, vec2<f32>(1.0, 0.95)) * TB_NOISE_GAIN;
}

fn turbulence_at(
    uvw: vec3<f32>,
    dist_along_ray: f32,
    view_cos: f32,
    normal: vec3<f32>,
    src_sun: vec3<f32>,
    smoke_clock: f32,
    src_right: vec3<f32>,
    src_up: vec3<f32>,
    src_back: vec3<f32>,
) -> TurbulenceSample {
    let p = clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0)) - vec3<f32>(0.5);
    let t = smoke_clock * TB_CLOCK_RATE;
    let phase = t + sin(t * TB_PHASE_WOBBLE_FREQ) * TB_PHASE_WOBBLE_AMP;
    let angle = t * TB_ANGLE_DRIFT_RATE
        + sin(t * TB_PHASE_WOBBLE_FREQ + 0.5)
        * sin(t * TB_ANGLE_MOD_FREQ_B + 0.5)
        * (TB_ANGLE_MOD_Z_BASE + (sin(p.z * TB_ANGLE_MOD_Z_FREQ) + 0.5) * TB_ANGLE_MOD_Z_AMP)
        * TB_ANGLE_MOD_SCALE;

    let q = p * TB_DOMAIN_SCALE;
    let cs = cos(angle);
    let sn = sin(angle);
    let rotated = mat2x2<f32>(vec2<f32>(cs, sn), vec2<f32>(-sn, cs)) * q.xy;
    let warp_x = rotated.x + sin(p.z * TB_WARP_X_FREQ_Z + phase) * TB_WARP_AMP;
    let warp_z = q.z
        + (cos(rotated.x * TB_WARP_Z_FREQ_COS_X + phase)
            + sin(warp_x * TB_WARP_Z_FREQ_SIN_X + t * TB_WARP_Z_TIME_RATE_X)
            + sin(rotated.y * TB_WARP_Z_FREQ_SIN_Y + t * TB_WARP_Z_TIME_RATE_Y))
            * TB_WARP_AMP;
    let warp = vec3<f32>(warp_x, rotated.y, warp_z);
    let drift = vec3<f32>(0.2, 0.2, 0.45) * t;
    let coarse_coord = warp * TB_COARSE_FREQ;

    let coarse = smoke_noise_height((abs(coarse_coord) - drift) * TB_NOISE_UV_SCALE);
    let coarse_up = smoke_noise_height((abs(coarse_coord + src_up * TB_FINITE_DIFF_OFFSET) - drift) * TB_NOISE_UV_SCALE);
    let coarse_right = smoke_noise_height((abs(coarse_coord + src_right * TB_FINITE_DIFF_OFFSET) - drift) * TB_NOISE_UV_SCALE);
    let slope = normalize(vec3<f32>(coarse - coarse_right, coarse - coarse_up, TB_SLOPE_Z));

    let perturbed = slope + normal;
    let source_normal = src_right * perturbed.x + src_up * perturbed.y + src_back * perturbed.z;
    let fine_base = q
        - source_normal * (pow(max(coarse, TB_FINE_COARSE_EPS), TB_FINE_COARSE_EXP) * TB_FINE_NORMAL_WARP)
        - vec3<f32>(0.4, 0.4, 0.9) * (p.z * (coarse - 1.0) * TB_FINE_VERTICAL_SCALE);
    let fine_coord = vec3<f32>(
        fine_base.x + sin(t * TB_FINE_TIME_RATE + warp_z) * TB_WARP_AMP,
        fine_base.y,
        fine_base.z,
    ) * TB_DOMAIN_SCALE;

    let fine = smoke_noise_height(fine_coord * TB_NOISE_UV_SCALE);
    let fine_up = smoke_noise_height((fine_coord + src_up * TB_FINITE_DIFF_OFFSET) * TB_NOISE_UV_SCALE);
    let fine_right = smoke_noise_height((fine_coord + src_right * TB_FINITE_DIFF_OFFSET) * TB_NOISE_UV_SCALE);
    let fine_slope = normalize(vec3<f32>(fine - fine_right, fine - fine_up, TB_SLOPE_Z)).xy
        * (0.5 + clamp(coarse - 0.5, 0.0, 1.0) * 0.5);

    let view_weight = view_cos * min(dist_along_ray * TB_VIEW_DIST_SCALE, 1.0) * TB_VIEW_WEIGHT_SCALE;
    let light_slope = (slope.xy * 0.5 + fine_slope * view_weight)
        * (max(1.0, length(p) * TB_RADIAL_SLOPE_SCALE) * 0.5);
    let surface_normal = src_right * normal.x + src_up * normal.y + src_back * normal.z;
    let raw_radial = uvw - vec3<f32>(0.5);
    let radial = raw_radial / max(length(raw_radial), RAY_EPSILON);
    let light_slope_world = src_right * light_slope.x + src_up * light_slope.y;

    let light_normal = (surface_normal + radial) * 0.5 + light_slope_world;
    let light_uv = clamp(
        uvw + surface_normal * TB_LIGHT_UV_SURFACE_OFFSET + light_slope_world * TB_LIGHT_UV_SLOPE_OFFSET,
        vec3<f32>(0.03),
        vec3<f32>(0.97),
    );
    let height = TB_HEIGHT_BASELINE
        + (min(coarse, 1.0) - TB_HEIGHT_BASELINE) * 0.5
        + view_weight * (min(fine, 1.0) - TB_HEIGHT_BASELINE);
    let shading = dot(
        src_right * (slope.x + fine_slope.x) + src_up * (slope.y + fine_slope.y),
        src_sun,
    );
    return TurbulenceSample(height, shading, light_uv, light_normal);
}

/// CS2 finite-segment bullet channel displacement + carve (`08e0becc:smokeBulletChannels.ts`).
/// Returns `vec4(world_shift, hole)` where `world_shift` pushes the density sample along the shot
/// direction (`20 * hole^3`) and `hole` mixes density toward `-0.05` and scales direct sun by `1 - hole`.
fn eval_bullet_channel(world_pos: vec3<f32>, networked: bool) -> vec4<f32> {
    let bullet_count = min(frame.counts.z, MAX_BULLET_TUNNELS);
    var hole: f32 = 0.0;
    var axis: vec3<f32> = vec3<f32>(0.0);
    for (var k: u32 = 0u; k < bullet_count; k = k + 1u) {
        let tun = scene.bullets[k];
        let age_frac = tun.start_radius.w;
        if (age_frac >= 1.0 || (networked && tun.params.x < 0.5)) {
            continue;
        }
        let dir = tun.end_strength;
        let from_start = world_pos - tun.start_radius.xyz;
        let radial = from_start - dir.xyz * clamp(dot(from_start, dir.xyz) * dir.w, 0.0, 1.0);
        let r2 = dot(radial, radial);
        let radius = select(BULLET_RADIUS, tun.params.y, tun.params.y > 0.0);
        let radius_sq = radius * radius;
        if (r2 < radius_sq) {
            let at_impact = 1.0 - clamp(length(from_start - dir.xyz) * BULLET_IMPACT_TAPER, 0.0, 1.0);
            let fill = age_frac + sqrt(r2) / radius + at_impact;
            let h = 1.0 - smoothstep(0.0, 1.0, fill);
            hole = max(hole, h);
            axis = mix(axis, -dir.xyz * sqrt(dir.w), hole);
        }
    }
    let axis_len_sq = dot(axis, axis);
    let shift = select(
        vec3<f32>(0.0),
        normalize(axis) * (BULLET_SHIFT_DIST * hole * hole * hole),
        axis_len_sq > 1e-8,
    );
    return vec4<f32>(shift, hole);
}

fn eval_he_keep(world_pos: vec3<f32>, turb_hint: f32) -> f32 {
    var he_keep: f32 = 1.0;
    let blast_count = min(frame.counts.y, MAX_BLAST_HOLES);
    for (var b: u32 = 0u; b < blast_count; b = b + 1u) {
        let hole = scene.blasts[b];
        let strength = hole.params.x;
        let dist = length(world_pos - hole.pos_radius.xyz);
        if (strength <= 0.001 || dist >= HE_INFLUENCE_RADIUS) {
            continue;
        }
        let eff_dist = dist + (turb_hint - 0.5) * HE_CORE_RADIUS * 0.16;
        let cavity = 1.0 - smoothstep(HE_CORE_RADIUS, HE_FEATHER_RADIUS, eff_dist);
        he_keep = he_keep * mix(1.0, HE_RESIDUAL_DENSITY, cavity * strength);
    }
    return he_keep;
}

// Energy-normalised Henyey-Greenstein lobe (sphere average == 1).
fn hg_lobe(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1e-4);
    return (1.0 - g2) / (denom * sqrt(denom));
}

// Dual-lobe sun phase blended half-way toward isotropic so its sphere average stays ~1 and the
// calibrated `0.175` direct term keeps its mean brightness while back-lit rims gain a silver lining.
fn smoke_sun_phase(cos_theta: f32) -> f32 {
    let dual = mix(hg_lobe(cos_theta, PHASE_BACK_G), hg_lobe(cos_theta, PHASE_FORWARD_G), PHASE_FORWARD_WEIGHT);
    return min(mix(1.0, dual, PHASE_BLEND), PHASE_MAX);
}

// Isotropic in-scatter of transient combat point lights, same radial falloff as
// `shadow_sample.wgsl::evaluate_dynamic_point_lights_pbr` so smoke glows like lit surfaces.
fn eval_point_glow(world_pos: vec3<f32>, count: u32) -> vec3<f32> {
    var glow = vec3<f32>(0.0);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let pr = frame.point_pos_radius[i];
        let to_light = pr.xyz - world_pos;
        let d2 = dot(to_light, to_light);
        let r2 = pr.w * pr.w;
        if (d2 >= r2 || r2 <= 1e-6) {
            continue;
        }
        let ci = frame.point_color_intensity[i];
        let radial = 1.0 - d2 / r2;
        glow = glow + ci.rgb * (ci.w * radial * radial / (1.0 + d2 * 0.002));
    }
    return glow * POINT_SCATTER;
}

@fragment
fn fs_main(in: VsOut) -> RayOut {
    let half_dims = vec2<i32>(i32(max(frame.sky_color.w, 1.0)), i32(max(frame.ground_color.w, 1.0)));
    let half_pix = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), half_dims - vec2<i32>(1));

    let full_dims_i = vec2<i32>(i32(max(frame.full_dims.x, 1.0)), i32(max(frame.full_dims.y, 1.0)));
    let max_full = full_dims_i - vec2<i32>(1);
    let p00 = clamp(half_pix * 2, vec2<i32>(0), max_full);
    let p11 = clamp(half_pix * 2 + vec2<i32>(1, 1), vec2<i32>(0), max_full);
    // 2x2 max depth reduction (farthest depth in the quad) matching `smokeResolveShader.ts` so a
    // foreground silhouette on one sub-pixel never truncates smoke for the other 3 background pixels.
    let d00 = textureLoad(scene_depth, p00, 0);
    let d10 = textureLoad(scene_depth, vec2<i32>(p11.x, p00.y), 0);
    let d01 = textureLoad(scene_depth, vec2<i32>(p00.x, p11.y), 0);
    let d11 = textureLoad(scene_depth, p11, 0);
    let raw_d = max(max(d00, d10), max(d01, d11));
    let z_near = max(frame.sun_dir.w, 0.5);
    let z_far = max(frame.sun_color.w, z_near + 10.0);
    let linear_z = linearize_depth(raw_d, z_near, z_far);

    let cloud_count = min(frame.counts.x, MAX_CLOUDS);
    if (cloud_count == 0u) {
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, linear_z, 0.0));
    }

    // Reconstruct world ray and camera orthonormal basis from inv_view_proj.
    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let far_clip = frame.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let far_world = far_clip.xyz / max(abs(far_clip.w), 1e-6) * sign(far_clip.w);
    let ro = frame.eye_pos.xyz;
    let rd = normalize(far_world - ro);

    let center_clip = frame.inv_view_proj * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let center_world = center_clip.xyz / max(abs(center_clip.w), 1e-6) * sign(center_clip.w);
    let right_clip = frame.inv_view_proj * vec4<f32>(1.0, 0.0, 1.0, 1.0);
    let right_world = right_clip.xyz / max(abs(right_clip.w), 1e-6) * sign(right_clip.w);
    let cam_fwd = normalize(center_world - ro);
    let cam_back = -cam_fwd;
    let raw_right = right_world - center_world;
    let cam_right = normalize(raw_right - cam_fwd * dot(raw_right, cam_fwd));
    let cam_up = normalize(cross(cam_right, cam_fwd));

    let src_right = world_to_source(cam_right);
    let src_up = world_to_source(cam_up);
    let src_back = world_to_source(cam_back);

    let along_z = max(dot(rd, cam_fwd), 0.05);
    let opaque_t = select(max(linear_z / along_z - 2.0, z_near), z_far, raw_d >= 0.9999);

    let inv_rd = vec3<f32>(
        select(1e6, 1.0 / rd.x, abs(rd.x) > 1e-6),
        select(1e6, 1.0 / rd.y, abs(rd.y) > 1e-6),
        select(1e6, 1.0 / rd.z, abs(rd.z) > 1e-6),
    );

    // Intersect every active cloud once and compute union ray span [t_start, t_end].
    var cloud_enter: array<f32, 8>;
    var cloud_exit: array<f32, 8>;
    var t_start: f32 = 1e9;
    var t_end: f32 = 0.0;
    for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
        let c = scene.clouds[i];
        cloud_enter[i] = 1e9;
        cloud_exit[i] = 0.0;
        if (c.aabb_max.w <= 0.001) {
            continue;
        }
        let hit = intersect_aabb(ro, inv_rd, c.aabb_min.xyz, c.aabb_max.xyz);
        let c_first = max(hit.x, max(z_near, MIN_ENTRY_DISTANCE));
        let c_last = min(hit.y, opaque_t);
        if (c_last > c_first + 0.25) {
            cloud_enter[i] = c_first;
            cloud_exit[i] = c_last;
            t_start = min(t_start, c_first);
            t_end = max(t_end, c_last);
        }
    }

    if (t_end <= t_start + 0.25) {
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, linear_z, 0.0));
    }

    // CS2 blue-noise spatiotemporal ray jitter (`SMOKE_RAY_CONFIG.jitter`).
    let bn_dims = vec2<i32>(textureDimensions(blue_noise_2d, 0));
    let bn_mask = max(bn_dims - vec2<i32>(1), vec2<i32>(0));
    let bn_pix = vec2<i32>(half_pix.x & bn_mask.x, half_pix.y & bn_mask.y);
    let blue_raw = textureLoad(blue_noise_2d, bn_pix, 0).r;
    let blue = fract(blue_raw + f32(frame.counts.w) * 0.618034);
    let jitter_offset = blue * 4.8 * (0.1 + clamp((t_start + 150.0) * 0.05, 0.0, 1.0) * 0.7);

    var t: f32 = t_start + min(jitter_offset, BASE_STEP_SIZE);

    let sun_dir = normalize(frame.sun_dir.xyz);
    let src_sun = world_to_source(sun_dir);
    let has_blasts = frame.counts.y > 0u;
    let has_bullets = frame.counts.z > 0u;
    let point_count = min(frame.point_counts.x, MAX_POINT_LIGHTS);
    let sun_phase = smoke_sun_phase(dot(rd, sun_dir));

    var accum_alpha: f32 = 0.0;
    var accum_rad: vec3<f32> = vec3<f32>(0.0);
    var accum_maturity: f32 = 0.0;
    var first_hit_t: f32 = 1e9;
    var last_hit_t: f32 = 0.0;

    for (var s: u32 = 0u; s < MAX_STEPS; s = s + 1u) {
        if (t >= t_end || accum_alpha > OPAQUE_STOP_ALPHA) {
            break;
        }

        // Fixed-step interval marching across active clouds: jump directly over empty air gaps
        // between distant clouds so step size never balloons when multiple smokes line up.
        var next_t: f32 = t_end;
        var any_inside: bool = false;
        for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
            if (cloud_enter[i] > t) {
                next_t = min(next_t, cloud_enter[i]);
            } else if (cloud_exit[i] > t) {
                any_inside = true;
                next_t = min(next_t, min(cloud_exit[i], t + BASE_STEP_SIZE));
            }
        }
        if (!any_inside) {
            if (next_t <= t + 0.05) {
                break;
            }
            t = next_t + min(jitter_offset, BASE_STEP_SIZE * 0.5);
            continue;
        }
        let step_len = max(next_t - t, 0.25);
        let pos = ro + rd * t;
        let point_glow = eval_point_glow(pos, point_count);

        var total_ext: f32 = 0.0;
        var step_rad_weighted: vec3<f32> = vec3<f32>(0.0);
        var step_maturity_weighted: f32 = 0.0;

        for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
            if (t < cloud_enter[i] || t >= cloud_exit[i]) {
                continue;
            }
            let c = scene.clouds[i];
            let rel = pos - c.origin_slot.xyz;
            let base_uvw = world_to_source(rel) / SMOKE_SPAN + vec3<f32>(0.5);
            var channel = vec4<f32>(0.0);
            if (has_bullets) {
                channel = eval_bullet_channel(pos, c.light_flags.y > 0.5);
            }
            let uvw = base_uvw + world_to_source(channel.xyz) / SMOKE_SPAN;
            let edge_weight = smoothstep(
                10.0,
                40.0,
                length(rd * max(cloud_exit[i] - t, 0.0) - channel.xyz),
            );
            let cell = clamp(
                mix(field_density(c, uvw, edge_weight), -0.05, channel.w),
                0.0,
                1.0,
            );
            if (cell <= MIN_CELL_DENSITY) {
                continue;
            }

            // Voxel density surface normal in camera plane (`smokeRayShader.ts:887-889`).
            let up_d = field_density(c, uvw - src_up * 0.03, edge_weight);
            let right_d = field_density(c, uvw + src_right * 0.03, edge_weight);
            let normal = normalize(vec3<f32>(cell - right_d, up_d - cell, 0.06));

            let sample_turb = turbulence_at(
                uvw,
                t,
                along_z,
                normal,
                src_sun,
                c.state.w,
                src_right,
                src_up,
                src_back,
            );
            let turb = sample_turb.height;

            var he_keep: f32 = 1.0;
            if (has_blasts) {
                he_keep = eval_he_keep(pos, turb);
            }

            // CS2 core + fringe extinction (`smokeRayShader.ts:892-907`).
            let density = clamp(
                ((cell - MIN_CELL_DENSITY) / (1.0 - MIN_CELL_DENSITY)) * (2.0 - clamp(t * 0.1, 0.0, 1.0)),
                0.0,
                1.0,
            );
            let core = smoothstep(0.0, 0.2, density * 2.0 - 1.0 + turb);
            let fringe = smoothstep(0.0, 0.56, cell) * mix(0.45, 1.35, turb);
            let c_op = c.aabb_max.w;
            let ext = 0.98 * c_op * c_op * (fringe * 0.15 + core * 0.22) * c.state.z * he_keep;
            if (ext <= 1e-5) {
                continue;
            }

            var base_light: vec3<f32>;
            if (c.light_flags.x > 0.5) {
                // Authentic 6-face light probe field sampled at turbulence-warped `light_uv`
                // and lit by sculptural cauliflower `light_normal` (`smokeRayShader.ts:930-965`).
                let lpv = sample_cloud_light(c, sample_turb.light_uv);
                let radial = normalize(uvw - vec3<f32>(0.5) + vec3<f32>(RAY_EPSILON));
                let incidence = dot(mix(radial, sample_turb.light_normal, 0.5), src_sun);
                let broad = pow(clamp(incidence * 0.8 + 0.2, 0.0, 1.0), 1.5);
                let narrow = clamp(incidence * 1.4 - 0.5, 0.0, 1.0);
                let facing = lpv.w * (broad + narrow * narrow * narrow);

                let peak = max(max(lpv.x, lpv.y), lpv.z);
                let saturated = max(
                    vec3<f32>(0.0),
                    vec3<f32>(peak) + (lpv.xyz - vec3<f32>(peak)) * 1.1,
                );
                let amb_base = normalize(saturated + vec3<f32>(0.001)) * min(length(saturated), 4.0);
                let step_density = max(density * 2.0 + turb - 1.0, 0.0);
                let amb_atten = (1.0 - min(step_density, 0.25))
                    * clamp(1.0 - (density * 2.4 - step_density) * 0.5, 0.0, 1.0);
                let ambient = amb_base
                    * amb_atten
                    * turb
                    * (0.75 + facing * 0.25)
                    * (1.0 + sample_turb.light_normal.z * 0.5);
                let direct = frame.sun_color.rgb * (facing * (1.0 - channel.w) * 0.175 * sun_phase);
                base_light = ambient * 0.6 + direct;

                // Luminance-preserving CT/T dye transfer (`smokeRayShader.ts:961-965`).
                let dye_mix = 0.5 * (1.0 - smoothstep(4.0, 18.0, c.state.x));
                let dyed = base_light * c.dye_color.rgb;
                let luma_scale = dot(base_light, LUMA) / max(dot(dyed, LUMA), 0.001);
                let dye_transfer = mix(vec3<f32>(1.0), c.dye_color.rgb * luma_scale, dye_mix);
                base_light = base_light * dye_transfer;
            } else {
                // Reference no-probe fallback (`08e0becc:smokeRayShader.ts:909-914`).
                let brightness = (0.34 + turb * 0.94) * clamp(1.0 + sample_turb.shading, 0.42, 1.30);
                base_light = c.dye_color.rgb * brightness;
            }

            base_light = base_light + point_glow;

            let cloud_maturity = smoothstep(0.6, 2.0, c.state.x) * smoothstep(0.25, 0.75, c_op);
            total_ext = total_ext + ext;
            step_rad_weighted = step_rad_weighted + base_light * ext;
            step_maturity_weighted = step_maturity_weighted + cloud_maturity * ext;
        }

        if (total_ext > 0.0) {
            first_hit_t = min(first_hit_t, t);
            last_hit_t = max(last_hit_t, next_t);
            let da = (1.0 - accum_alpha) * (1.0 - exp2(-total_ext * step_len));
            accum_alpha = accum_alpha + da;
            accum_rad = accum_rad + (step_rad_weighted / total_ext) * da;
            accum_maturity = accum_maturity + (step_maturity_weighted / total_ext) * da;
            if (accum_alpha > OPAQUE_STOP_ALPHA) {
                // Snap to fully opaque and renormalise so radiance/maturity stay consistent.
                accum_rad = accum_rad / accum_alpha;
                accum_maturity = accum_maturity / accum_alpha;
                accum_alpha = 1.0;
                break;
            }
        }

        t = max(next_t, t + 0.25);
    }

    let raw_alpha = clamp(accum_alpha, 0.0, 1.0);
    let mat_ratio = select(0.0, clamp(accum_maturity / raw_alpha, 0.0, 1.0), raw_alpha > 1e-5);
    let alpha = mix(raw_alpha, raw_alpha * raw_alpha, mat_ratio);
    let rad_scale = select(0.0, alpha / raw_alpha, raw_alpha > 1e-5);
    let enter_z = select(linear_z, first_hit_t * along_z, first_hit_t < 1e8);
    let exit_z = select(linear_z, last_hit_t * along_z, last_hit_t > 0.0);
    return RayOut(
        vec4<f32>(accum_rad * rad_scale, alpha),
        vec4<f32>(linear_z, exit_z, enter_z, alpha),
    );
}
