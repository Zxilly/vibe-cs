// Half-resolution CS2 32^3 Voxel Volumetric Smoke Raymarch pass.
//
// Features:
// - Up to 8 concurrent 32^3 voxel smoke clouds packed in a padded 3D atlas (34x34x(34*8)).
// - Per-cloud 6-face light probe irradiance + sun visibility field (`smoke_light_atlas_3d`,
//   RGBA16F 34x34x(34*8)) matching `968dc392:smokeLightProbe.ts` & `smokeRayShader.ts`.
// - Tileable 128^3 Worley-Perlin 3D turbulence + 256^2 blue-noise ray jitter.
// - HE blast cavities (roof-clearance-aware open-air vs covered cavities) and bullet ray tunnels.
// - Beer-Lambert transmittance, Henyey-Greenstein sun forward scattering, self-shadow march,
//   LPV 6-face probe ambient + sun visibility, luminance-preserving CT/T dye transfer, and soft depth fade.

const MAX_CLOUDS: u32 = 8u;
const MAX_BLAST_HOLES: u32 = 8u;
const MAX_BULLET_TUNNELS: u32 = 32u;
const SMOKE_SPAN: f32 = 640.0; // 32 cells * 20 units
const SLOT_EDGE: f32 = 34.0;   // 32 inner voxels + 1 border on each side
const MAX_STEPS: u32 = 72u;
const LUMA: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

struct SmokeFrameUniforms {
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,        // xyz = world eye, w = time_sec
    sun_dir: vec4<f32>,        // xyz = normalized world dir to sun, w = z_near
    sun_color: vec4<f32>,      // rgb = linear sun radiance, w = z_far
    sky_color: vec4<f32>,      // rgb = linear sky ambient, w = half_width
    ground_color: vec4<f32>,   // rgb = linear ground ambient, w = half_height
    counts: vec4<u32>,         // x = cloud_count, y = blast_count, z = bullet_count, w = frame_index
    full_dims: vec4<f32>,      // x = full_w, y = full_h, z = inv_full_w, w = inv_full_h
};

struct SmokeCloudGpu {
    origin_slot: vec4<f32>,    // xyz = world origin, w = atlas_slot (0..7)
    aabb_min: vec4<f32>,       // xyz = world occupied min, w = field_mix (0..1)
    aabb_max: vec4<f32>,       // xyz = world occupied max, w = opacity (0..1)
    state: vec4<f32>,          // x = age_sec, y = radius, z = extinction_scale, w = clock_sec
    dye_color: vec4<f32>,      // rgb = CT/T team dye tint, w = dye_strength
    light_flags: vec4<f32>,    // x = has_light_probe (0 or 1), yzw = pad
};

struct SmokeBlastHoleGpu {
    pos_radius: vec4<f32>,     // xyz = world pos, w = radius
    params: vec4<f32>,         // x = carve_strength (0..1), y = glow_strength (0..1), z = vertical_scale, w = roof_cover (0..1)
};

struct SmokeBulletTunnelGpu {
    start_radius: vec4<f32>,   // xyz = world start, w = radius
    end_strength: vec4<f32>,   // xyz = world end, w = carve_strength (0..1)
};

struct SmokeSceneBuffer {
    clouds: array<SmokeCloudGpu, 8>,
    blasts: array<SmokeBlastHoleGpu, 8>,
    bullets: array<SmokeBulletTunnelGpu, 32>,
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
    @location(1) depth_moments: vec4<f32>, // x = linear scene depth, y = mean smoke depth, z = tau, w = coverage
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

fn hg_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 0.001);
    return (1.0 - g2) / (4.0 * 3.14159265 * pow(denom, 1.5));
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
    let inner_xy = (uvw.xy * 32.0 + 1.0) / SLOT_EDGE;
    let total_z = SLOT_EDGE * f32(MAX_CLOUDS);
    let inner_z = (slot * SLOT_EDGE + uvw.z * 32.0 + 1.0) / total_z;
    return vec3<f32>(inner_xy, inner_z);
}

fn sample_cloud_voxel(cloud: SmokeCloudGpu, world_pos: vec3<f32>) -> vec2<f32> {
    // Convert world Y-up offset (dx, dy, dz) back to Source Z-up (dx, -dz, dy)
    let rel = world_pos - cloud.origin_slot.xyz;
    let src = vec3<f32>(rel.x, -rel.z, rel.y);
    let uvw = src / SMOKE_SPAN + vec3<f32>(0.5);
    if (any(uvw < vec3<f32>(0.0)) || any(uvw > vec3<f32>(1.0))) {
        return vec2<f32>(0.0);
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
    return vec2<f32>(expanded, core);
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

fn eval_holes(world_pos: vec3<f32>, turb: f32) -> vec2<f32> {
    // Returns (carve_factor 0..1 where 1 = untouched, 0 = carved away; blast_glow 0..1).
    var keep: f32 = 1.0;
    var blast_glow: f32 = 0.0;

    let blast_count = min(frame.counts.y, MAX_BLAST_HOLES);
    for (var b: u32 = 0u; b < blast_count; b = b + 1u) {
        let hole = scene.blasts[b];
        let strength = hole.params.x;
        if (strength <= 0.001) {
            continue;
        }
        var d = world_pos - hole.pos_radius.xyz;
        d.y = d.y * max(hole.params.z, 0.5);
        let dist = length(d);
        let r = max(hole.pos_radius.w, 1.0);
        // Perturb blast rim with turbulence so cavity walls look shredded and volumetric.
        let eff_dist = dist + (turb - 0.5) * r * 0.24;
        let cavity = 1.0 - smoothstep(r * 0.45, r * 1.05, eff_dist);
        keep = keep * (1.0 - cavity * strength);

        let rim = smoothstep(r * 0.55, r * 0.92, eff_dist) * (1.0 - smoothstep(r * 0.92, r * 1.32, eff_dist));
        blast_glow = max(blast_glow, rim * hole.params.y);
    }

    let bullet_count = min(frame.counts.z, MAX_BULLET_TUNNELS);
    for (var k: u32 = 0u; k < bullet_count; k = k + 1u) {
        let tun = scene.bullets[k];
        let strength = tun.end_strength.w;
        if (strength <= 0.001) {
            continue;
        }
        let r = max(tun.start_radius.w, 1.0);
        let d_sq = dist_sq_point_segment(world_pos, tun.start_radius.xyz, tun.end_strength.xyz);
        let r_max = r * 1.35;
        if (d_sq < r_max * r_max) {
            let d = sqrt(d_sq) + (turb - 0.5) * r * 0.35;
            let cavity = 1.0 - smoothstep(r * 0.35, r * 1.15, d);
            keep = keep * (1.0 - cavity * strength);
        }
    }

    return vec2<f32>(clamp(keep, 0.0, 1.0), blast_glow);
}

fn eval_smoke_density(cloud: SmokeCloudGpu, world_pos: vec3<f32>, clock: f32) -> vec3<f32> {
    let vox = sample_cloud_voxel(cloud, world_pos);
    let expanded = vox.x;
    let core = vox.y;
    if (expanded <= 0.004 && core <= 0.004) {
        return vec3<f32>(0.0);
    }

    // Dual-octave 3D Worley-Perlin advection matching Source 2 smoke billows.
    let drift = vec3<f32>(0.015, 0.038, 0.015) * clock;
    let p_coarse = world_pos * 0.0038 - drift;
    let n0 = textureSampleLevel(smoke_noise_3d, linear_repeat, p_coarse, 0.0).rg;
    let warp = vec3<f32>(n0.r - 0.5, n0.g - 0.5, (n0.r + n0.g) * 0.5 - 0.5) * 0.065;
    let p_detail = world_pos * 0.0095 - drift * 1.65 + warp;
    let n1 = textureSampleLevel(smoke_noise_3d, linear_repeat, p_detail, 0.0).rg;

    let turb = clamp(n0.r * 0.58 + n1.g * 0.42, 0.0, 1.0);
    let hole = eval_holes(world_pos, turb);

    // Core stays thick; fringe erodes smoothly with Worley-Perlin turbulence.
    let fringe_mask = smoothstep(0.02, 0.56, expanded);
    let eroded_fringe = max(fringe_mask - (1.0 - turb) * 0.46, 0.0);
    let core_mask = smoothstep(0.02, 0.22, core);
    let base_density = max(eroded_fringe * 0.72, core_mask) * cloud.aabb_max.w;
    let final_density = base_density * hole.x * cloud.state.z;

    return vec3<f32>(max(final_density, 0.0), hole.y, turb);
}

@fragment
fn fs_main(in: VsOut) -> RayOut {
    let half_dims = vec2<i32>(i32(max(frame.sky_color.w, 1.0)), i32(max(frame.ground_color.w, 1.0)));
    let half_pix = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), half_dims - vec2<i32>(1));

    // Read matching 2x2 center depth from full-resolution scene depth buffer.
    let full_dims_i = vec2<i32>(i32(max(frame.full_dims.x, 1.0)), i32(max(frame.full_dims.y, 1.0)));
    let full_pix = clamp(half_pix * 2, vec2<i32>(0), full_dims_i - vec2<i32>(1));
    let raw_d = textureLoad(scene_depth, full_pix, 0);
    let z_near = max(frame.sun_dir.w, 0.5);
    let z_far = max(frame.sun_color.w, z_near + 10.0);
    let linear_z = linearize_depth(raw_d, z_near, z_far);

    let cloud_count = min(frame.counts.x, MAX_CLOUDS);
    if (cloud_count == 0u) {
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, 0.0, 0.0));
    }

    // Reconstruct world-space view ray for this pixel.
    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let far_clip = frame.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let far_world = far_clip.xyz / max(abs(far_clip.w), 1e-6) * sign(far_clip.w);
    let ro = frame.eye_pos.xyz;
    let rd = normalize(far_world - ro);

    // Compute world ray distance to opaque scene surface (approx using forward cosine).
    let center_clip = frame.inv_view_proj * vec4<f32>(0.0, 0.0, 1.0, 1.0);
    let center_world = center_clip.xyz / max(abs(center_clip.w), 1e-6) * sign(center_clip.w);
    let cam_fwd = normalize(center_world - ro);
    let along_z = max(dot(rd, cam_fwd), 0.05);
    let opaque_t = select(linear_z / along_z, z_far, raw_d >= 0.9999);

    let inv_rd = vec3<f32>(
        select(1e6, 1.0 / rd.x, abs(rd.x) > 1e-6),
        select(1e6, 1.0 / rd.y, abs(rd.y) > 1e-6),
        select(1e6, 1.0 / rd.z, abs(rd.z) > 1e-6),
    );

    // Find union ray span [t_start, t_end] across all active clouds.
    var t_start: f32 = 1e9;
    var t_end: f32 = 0.0;
    for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
        let c = scene.clouds[i];
        if (c.aabb_max.w <= 0.001) {
            continue;
        }
        let hit = intersect_aabb(ro, inv_rd, c.aabb_min.xyz, c.aabb_max.xyz);
        if (hit.y > max(hit.x, z_near) && hit.x < opaque_t) {
            t_start = min(t_start, max(hit.x, z_near));
            t_end = max(t_end, min(hit.y, opaque_t));
        }
    }

    if (t_end <= t_start + 0.5) {
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, 0.0, 0.0));
    }

    // Blue-noise spatiotemporal jitter to eliminate banding at half-res.
    let bn_dims = vec2<i32>(textureDimensions(blue_noise_2d, 0));
    let bn_pix = vec2<i32>(
        (half_pix.x + i32(frame.counts.w * 7u)) % max(bn_dims.x, 1),
        (half_pix.y + i32(frame.counts.w * 13u)) % max(bn_dims.y, 1),
    );
    let jitter = textureLoad(blue_noise_2d, bn_pix, 0).r;

    let span = t_end - t_start;
    let step_len = max(6.0, span / f32(MAX_STEPS));
    var t: f32 = t_start + jitter * step_len;

    let sun_dir = normalize(frame.sun_dir.xyz);
    let src_sun = vec3<f32>(sun_dir.x, -sun_dir.z, sun_dir.y);
    let cos_theta = dot(rd, sun_dir);
    let phase = mix(hg_phase(cos_theta, 0.42), hg_phase(cos_theta, -0.18), 0.30) * 4.0 * 3.14159265;

    var transmittance: f32 = 1.0;
    var accum_rad: vec3<f32> = vec3<f32>(0.0);
    var weighted_depth: f32 = 0.0;
    var depth_weight: f32 = 0.0;
    var total_tau: f32 = 0.0;

    for (var s: u32 = 0u; s < MAX_STEPS; s = s + 1u) {
        if (t >= t_end || transmittance < 0.008) {
            break;
        }
        let pos = ro + rd * t;
        // Soft depth fade right against scene surfaces to avoid harsh intersections.
        let depth_fade = clamp((opaque_t - t) / 18.0, 0.0, 1.0);

        var step_sigma: f32 = 0.0;
        var step_scatter: vec3<f32> = vec3<f32>(0.0);

        for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
            let c = scene.clouds[i];
            if (c.aabb_max.w <= 0.001) {
                continue;
            }
            if (any(pos < c.aabb_min.xyz) || any(pos > c.aabb_max.xyz)) {
                continue;
            }
            let d_glow_turb = eval_smoke_density(c, pos, c.state.w);
            let dens = d_glow_turb.x * depth_fade;
            if (dens <= 0.001) {
                continue;
            }
            let turb = d_glow_turb.z;

            // Two-tap self-shadow march toward the sun inside the voxel volume.
            let sh1 = sample_cloud_voxel(c, pos + sun_dir * 26.0);
            let sh2 = sample_cloud_voxel(c, pos + sun_dir * 68.0);
            let sun_occ = (max(sh1.x, sh1.y) * 0.6 + max(sh2.x, sh2.y) * 0.9) * c.aabb_max.w;
            let sun_trans = exp(-sun_occ * 1.45);
            let multi_scatter = exp(-sun_occ * 0.38) * 0.55;
            let rel_y = clamp((pos.y - c.aabb_min.y) / max(c.aabb_max.y - c.aabb_min.y, 1.0), 0.0, 1.0);

            var base_light: vec3<f32>;
            if (c.light_flags.x > 0.5) {
                // Authentic 6-face light probe field (`968dc392:smokeLightProbe.ts` & `smokeRayShader.ts`).
                let rel = pos - c.origin_slot.xyz;
                let src = vec3<f32>(rel.x, -rel.z, rel.y);
                let uvw = src / SMOKE_SPAN + vec3<f32>(0.5);
                let lpv = sample_cloud_light(c, uvw);
                let radial = normalize(uvw - vec3<f32>(0.5) + vec3<f32>(1e-8));
                let incidence = dot(radial, src_sun);
                let broad = pow(clamp(incidence * 0.8 + 0.2, 0.0, 1.0), 1.5);
                let narrow = clamp(incidence * 1.4 - 0.5, 0.0, 1.0);
                let facing = lpv.w * (broad + narrow * narrow * narrow);

                let peak = max(max(lpv.x, lpv.y), lpv.z);
                let saturated = max(
                    vec3<f32>(0.0),
                    vec3<f32>(peak) + (lpv.xyz - vec3<f32>(peak)) * 1.1,
                );
                let amb_base = normalize(saturated + vec3<f32>(0.001)) * min(length(saturated), 4.0);
                let step_density = max(dens * 2.0 + turb - 1.0, 0.0);
                let amb_atten = (1.0 - min(step_density, 0.25))
                    * clamp(1.0 - (dens * 2.4 - step_density) * 0.5, 0.0, 1.0);
                let ambient = amb_base
                    * amb_atten
                    * (0.55 + 0.45 * turb)
                    * (0.75 + facing * 0.25)
                    * (0.75 + 0.5 * rel_y)
                    * 0.6;
                let direct = frame.sun_color.rgb
                    * (facing * (0.175 + sun_trans * phase * 0.28) + lpv.w * multi_scatter * 0.22);
                base_light = ambient + direct;
            } else {
                // Fallback hemisphere + sun scattering when no map probe volumes are loaded.
                let hemi = mix(frame.ground_color.rgb * 0.72, frame.sky_color.rgb * 1.08, rel_y);
                let direct = frame.sun_color.rgb * (sun_trans * phase * 0.55 + multi_scatter * 0.35);
                let ambient = hemi * (0.68 + 0.32 * rel_y);
                base_light = direct + ambient;
            }

            let blast_emit = vec3<f32>(1.45, 0.52, 0.14) * d_glow_turb.y * 1.8;

            // Luminance-preserving CT/T dye transfer (`smokeRayShader.ts:962-966`).
            let dye_mix = clamp(c.dye_color.w, 0.0, 1.0)
                * (1.0 - smoothstep(4.0, 18.0, c.state.x));
            let dyed = base_light * c.dye_color.rgb;
            let luma_scale = dot(base_light, LUMA) / max(dot(dyed, LUMA), 0.001);
            let dye_transfer = mix(vec3<f32>(1.0), c.dye_color.rgb * luma_scale, dye_mix);
            let lit = base_light * dye_transfer + blast_emit;

            let sigma = dens * 0.052;
            step_sigma = step_sigma + sigma;
            step_scatter = step_scatter + lit * sigma;
        }

        if (step_sigma > 0.0001) {
            let dt_tau = step_sigma * step_len;
            let step_trans = exp(-dt_tau);
            let scatter_int = (1.0 - step_trans) / step_sigma;
            let weight = transmittance * (1.0 - step_trans);

            accum_rad = accum_rad + transmittance * step_scatter * scatter_int;
            transmittance = transmittance * step_trans;
            total_tau = total_tau + dt_tau;
            weighted_depth = weighted_depth + weight * (t * along_z);
            depth_weight = depth_weight + weight;
        }

        t = t + step_len;
    }

    let alpha = clamp(1.0 - transmittance, 0.0, 1.0);
    let mean_z = select(linear_z, weighted_depth / max(depth_weight, 1e-5), depth_weight > 1e-4);
    return RayOut(
        vec4<f32>(accum_rad, alpha),
        vec4<f32>(linear_z, mean_z, total_tau, alpha),
    );
}
