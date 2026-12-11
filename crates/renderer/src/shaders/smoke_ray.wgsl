// Half-resolution CS2 32^3 voxel volumetric smoke raymarch pass.
//
// Wave 9B-5/9B-6: per-sample body is a direct transcription of the official CS2 `smoke_volume`
// pixel shader (scratch/w9a_smoke_volume_vrf.vfx, mapped in official_cs2_shader_truth.md):
// - march bounds: entry +6.0 (vfx:289), depth -2.0 (vfx:314), 4-unit steps (vfx:372).
// - bullet tunnels + cached ray state (vfx:407-559), TexA density/opacity (vfx:560-588).
// - HE carve (vfx:594-692), 2-octave Worley 2.3/6.0 (vfx:694-817), dissolve (vfx:818-840).
// - sun/LPV term (vfx:842-853), tint + HE tone + alpha (vfx:854-857), front-to-back over
//   compositing (vfx:858), 0.991 opaque stop (vfx:864) and 1e-5 discard (vfx:923).
// Remaining non-official structure: multi-cloud interval skipping + blue-noise start jitter (9B-5).

const MAX_CLOUDS: u32 = 8u;
const MAX_BLAST_HOLES: u32 = 5u;
const MAX_BULLET_TUNNELS: u32 = 16u;
const BULLET_RADIUS: f32 = 20.0;
// Wave 9B-5 exact (w9a_smoke_volume_vrf.vfx:289): t_start = max(t_near, 0.0) + 6.0.
const SMOKE_ENTRY_OFFSET: f32 = 6.0;
// Wave 9B-5 exact (vfx:314,321): march end = min(t_far, scene_depth - 2.0).
const SMOKE_DEPTH_BIAS: f32 = 2.0;
const SMOKE_SPAN: f32 = 640.0; // 32 cells * 20 units
const SLOT_EDGE: f32 = 34.0;   // 32 inner voxels + 1 border on each side
// Wave 9B-5 exact (vfx:372): N = max(2, len * 0.25) is uncapped; the bound below is the
// longest chord of one 640^3 volume: ceil(640 * sqrt(3) * 0.25 = 277.1) = 278, so it never truncates.
const MAX_STEPS: u32 = 278u;
// Wave 9B-5 exact (vfx:372-373): step = len / (N - 1) with N = len * 0.25 -> 4 world units.
const BASE_STEP_SIZE: f32 = 4.0;
// Early ray termination once transmittance < 0.005 (dense CS2 core reads 100% opaque).
// Wave 9B-5 exact (vfx:864-867): `if (acc.w > 0.991) { acc.w = 1.0; break; }`.
const OPAQUE_STOP_ALPHA: f32 = 0.991;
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
    let clamped = uvw; // vfx:586 samples LPV at the TexA coordinate
    return textureSampleLevel(
        smoke_light_atlas_3d,
        linear_clamp,
        cloud_atlas_uvw(cloud.origin_slot.w, clamped),
        0.0,
    );
}

// GLSL.std.450 SmoothStep formula written out so the reversed-edge dissolve (vfx:823-834,
// smoothstep(lo, hi, x) with lo > hi) evaluates exactly like the official SPIR-V on every backend.
fn smoothstep_glsl(lo: f32, hi: f32, x: f32) -> f32 {
    let k = saturate((x - lo) / (hi - lo));
    return k * k * (3.0 - 2.0 * k);
}

// vfx:732-741 / 792-801: tiled cell hash + Worley F1 (min squared distance, seeded 1.0).
fn worley_f1(p: vec3<f32>, period: f32) -> f32 {
    let cell = floor(p);
    let frac_p = fract(p);
    var f1: f32 = 1.0;
    for (var x: f32 = -1.0; x <= 1.0; x = x + 1.0) {
        for (var y: f32 = -1.0; y <= 1.0; y = y + 1.0) {
            for (var z: f32 = -1.0; z <= 1.0; z = z + 1.0) {
                let o = vec3<f32>(x, y, z);
                let c = cell + o;
                let pv = vec3<f32>(period);
                var h = fract((c - pv * trunc(c / pv)) * vec3<f32>(0.1031, 0.11369, 0.13787));
                h = h + vec3<f32>(dot(h, h.yxz + vec3<f32>(19.19)));
                let r = fract(vec3<f32>((h.x + h.y) * h.z, (h.x + h.z) * h.y, (h.y + h.z) * h.x));
                let d = (o + ((vec3<f32>(-1.0) + r * 2.0) * 0.5 + vec3<f32>(0.5))) - frac_p;
                let d2 = dot(d, d);
                f1 = select(f1, d2, d2 < f1);
            }
        }
    }
    return f1;
}

// vfx:694-817: official 2-octave Worley (2.3 then 6.0) noise in source (Z-up) world space.
fn worley_noise(world_pos: vec3<f32>, time: f32) -> f32 {
    var p = world_to_source(world_pos) * 0.015; // vfx:694
    p.z = p.z - time * 0.05; // vfx:695
    let n_low = worley_f1(p * 2.3, 2.3); // vfx:698-755
    p.z = p.z - time * 0.03; // vfx:757
    let n_high = worley_f1(p * 6.0, 6.0); // vfx:758-815
    return saturate(((1.0 - n_low) * 0.6 + (1.0 - n_high) * 0.28) + 0.12); // vfx:817
}

struct BulletState {
    glow: f32,
    axis: vec3<f32>,
    hole: f32,
};

// vfx:509-554: official bullet tunnel loop (SmokeConstantBuffer m9 = start.xyz/age.w,
// m10 = end.xyz/flag.w, m11.x = radius scale). Accumulates into the carried ray state.
fn eval_bullets(pos: vec3<f32>, networked: bool, state_in: BulletState) -> BulletState {
    var st = state_in;
    let n = min(frame.counts.z, MAX_BULLET_TUNNELS); // vfx:511
    for (var k: u32 = 0u; k < n; k = k + 1u) {
        let tun = scene.bullets[k];
        if (networked && tun.params.x < 0.5) {
            continue;
        }
        let start = tun.start_radius.xyz;
        let seg = tun.end_strength.xyz; // vfx:515 m10 - m9
        let end_p = start + seg;
        let ap = pos - start; // vfx:516
        let radius_scale = BULLET_RADIUS / select(BULLET_RADIUS, tun.params.y, tun.params.y > 0.0);
        let r = saturate((length(ap - (seg * saturate(dot(ap, seg) / dot(seg, seg)))) * 0.05) * radius_scale); // vfx:517
        let w = tun.start_radius.w;
        let env = smoothstep(0.0, 0.01, w) * (1.0 - smoothstep(0.01, 0.2, w)); // vfx:518
        var tracer: f32 = 0.0;
        if (r < 1.0) {
            let h = max(st.hole, smoothstep(0.0, 1.0, 1.0 - saturate(w + saturate(r + (1.0 - saturate(length(pos - end_p) * 0.01)))))); // vfx:523
            st.axis = mix(st.axis, normalize(start - end_p), vec3<f32>(h)); // vfx:524
            st.hole = h; // vfx:525
            tracer = (pow(1.0 - r, 64.0) * env) * 10.0; // vfx:526
        }
        if (tun.params.z > 0.0) { // vfx:534
            let m = (1.0 - saturate(length(ap) * 0.015)) * env; // vfx:536
            st.glow = max(st.glow, max(m * m, tracer)); // vfx:537
        }
    }
    return st;
}

struct HeState {
    pos: vec3<f32>,
    keep: f32,
    time: f32,
};

// vfx:594-692: official HE carve (m12 = detonation pos.xyz/time.w; params.y = time - m12.w).
fn eval_he(pos: vec3<f32>, smoke_age: f32, dist_to_end: f32, time: f32) -> HeState {
    var st = HeState(pos, 1.0, time); // vfx:599-601
    let n = min(frame.counts.y, MAX_BLAST_HOLES);
    for (var b: u32 = 0u; b < n; b = b + 1u) {
        let blast = scene.blasts[b];
        let dt = blast.params.y; // vfx:624
        if (dt < smoke_age - 0.4) { // vfx:628
            let d = distance(st.pos, blast.pos_radius.xyz); // vfx:630
            if (d < 250.0) { // vfx:634
                let flash = pow(1.0 - smoothstep(0.0, 2.0, dt), 128.0); // vfx:636
                // vfx:638-640: no DepthNoCharacters target, so the `!_12666` branch is taken.
                let near_end = step(dist_to_end, 16.0) * (1.0 - smoothstep(0.0, 7.0, dt));
                let pull = ((1.0 - smoothstep(100.0, 250.0, d)) * step(dt * 1250.0, d)) * (1.0 - flash);
                let next_pos = mix(st.pos, blast.pos_radius.xyz, vec3<f32>(pull)); // vfx:646
                st.keep = min(st.keep, max(smoothstep(200.0, 240.0, d + (flash * 250.0)) + pow(smoothstep(0.5, 5.0, dt), 1.8), near_end)); // vfx:647
                st.time = min(st.time, time - (dt * (1.0 - smoothstep(0.0, 5.0, dt)))); // vfx:648
                st.pos = next_pos;
            }
        }
    }
    return st;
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
    // vfx:293 ray-length depth = linear_z / dot(view_fwd, dir); vfx:314 minus 2.0.
    let opaque_t = select(max(linear_z / along_z - SMOKE_DEPTH_BIAS, z_near), z_far, raw_d >= 0.9999);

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
        let c_first = max(hit.x, 0.0) + SMOKE_ENTRY_OFFSET; // vfx:289
        let c_last = min(hit.y, opaque_t); // vfx:321 min(t_far, depth - 2.0)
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

    let time = frame.eye_pos.w; // SmokeConstantBuffer m15
    // PerViewLightingConstantBufferGpu m0 (sun dir in volume axes) / m1 (sun color, vfx:853 saturate).
    let src_sun = world_to_source(normalize(frame.sun_dir.xyz));
    let sun_rgb = saturate(frame.sun_color.rgb);
    let ray_end = ro + rd * t_end; // vfx:321 _4987
    let bullet_count = min(frame.counts.z, MAX_BULLET_TUNNELS);
    let has_blasts = frame.counts.y > 0u;

    var acc: vec4<f32> = vec4<f32>(0.0);
    var bullet = BulletState(0.0, vec3<f32>(0.0, 0.0, 0.01), 0.0);
    var bullet_cached: bool = false;
    var opaque: bool = false;
    var first_hit_t: f32 = 1e9;
    var last_hit_t: f32 = 0.0;

    for (var s: u32 = 0u; s < MAX_STEPS; s = s + 1u) {
        if (t >= t_end || opaque) {
            break;
        }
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
        let pos = ro + rd * t;
        // vfx:407-429: bullet state is re-evaluated every step for the first 16 steps, then every 16th.
        if (bullet_count > 0u && (((s & 15u) == 0u) || s < 16u)) {
            bullet = BulletState(0.0, vec3<f32>(0.0, 0.0, 0.01), 0.0);
            bullet_cached = false;
        }

        for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
            if (t < cloud_enter[i] || t >= cloud_exit[i]) {
                continue;
            }
            let c = scene.clouds[i];
            if (bullet_count > 0u && !bullet_cached) { // vfx:482-554
                bullet = eval_bullets(pos, c.light_flags.y > 0.5, bullet);
                bullet_cached = true;
            }
            let sample_pos = pos + ((normalize(bullet.axis) * pow(bullet.hole, 3.0)) * 20.0); // vfx:559
            let uvw = saturate(world_to_source(sample_pos - c.origin_slot.xyz) / SMOKE_SPAN + vec3<f32>(0.5)); // vfx:560-561
            let dist_to_end = distance(sample_pos, ray_end); // vfx:570
            let tex_a = field_density(c, uvw, smoothstep(10.0, 40.0, dist_to_end)); // vfx:564-580
            let density = saturate(mix(tex_a, -0.05, bullet.hole)); // vfx:582
            if (density <= 0.015) { // vfx:584
                continue;
            }
            let lpv = sample_cloud_light(c, uvw); // vfx:586
            let opacity = saturate(saturate((density - 0.015) * 1.0101009607) * max(0.5, saturate((abs(sin((uvw.x * 18.84) + (time * 0.7))) + abs(cos((uvw.y * 31.4) + (time * 0.5)))) * 0.5))) * saturate((c.aabb_max.w * 2.0) - 0.5); // vfx:587
            let near_cam = saturate(opacity + ((1.0 - saturate(distance(ro, sample_pos) * 0.1)) * opacity)); // vfx:588
            var he = HeState(sample_pos, 1.0, time); // vfx:689-692
            var dens = near_cam;
            if (has_blasts) {
                he = eval_he(sample_pos, c.state.x, dist_to_end, time);
                dens = mix(near_cam * 0.02, near_cam, he.keep); // vfx:683
            }
            let noise = worley_noise(he.pos, he.time); // vfx:694-817
            var d = dens; // vfx:818-840 dissolve (m5.w = light_flags.z)
            let dissolve = c.light_flags.z;
            if (dissolve < 1.0) {
                let k = clamp(dissolve, 9.9999997e-05, 0.9999);
                let lo = smoothstep(0.0, 0.8, k);
                let hi = smoothstep(0.2, 1.0, k);
                if (lo == hi) {
                    d = dens * k;
                } else {
                    var q = uvw - vec3<f32>(0.5);
                    q.z = q.z * 1.2;
                    d = dens * saturate(smoothstep_glsl(lo, hi, saturate(length(q))));
                }
            }
            let sun = pow(saturate((dot(normalize(uvw - vec3<f32>(0.5)), src_sun) * 0.8) + 0.2), 2.0); // vfx:842
            let sun_vis = select(sun, sun * lpv.w, sun > 0.0); // vfx:845-851
            let lit = (((lpv.xyz * (1.0 - d)) * 0.5) + (sun_rgb * (sun_vis * (1.0 - bullet.hole)))) * noise; // vfx:853
            let tinted = lit * c.dye_color.rgb; // vfx:854
            let toned = mix(lit, tinted * (dot(lit, LUMA) / dot(tinted + vec3<f32>(0.001), LUMA)), vec3<f32>(0.5 * (1.0 - c.light_flags.w))); // vfx:855
            let he_toned = mix(toned, toned * he.keep, vec3<f32>(0.6)); // vfx:856
            let a = smoothstep(0.0, 0.2, saturate(mix(d - (1.0 - noise), d + noise, d))); // vfx:857
            acc = acc + (vec4<f32>(saturate((he_toned + ((he_toned * vec3<f32>(8.0, 4.0, 0.0)) * bullet.glow)) * a), a) * (1.0 - acc.w)); // vfx:858
            first_hit_t = min(first_hit_t, t);
            last_hit_t = max(last_hit_t, t);
            if (acc.w > OPAQUE_STOP_ALPHA) { // vfx:864-867
                acc.w = 1.0;
                opaque = true;
                break;
            }
        }
        t = max(next_t, t + 0.25);
    }

    if (acc.w < 9.9999997e-06) { // vfx:923
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, linear_z, 0.0));
    }
    let enter_z = select(linear_z, first_hit_t * along_z, first_hit_t < 1e8);
    let exit_z = select(linear_z, last_hit_t * along_z, last_hit_t > 0.0);
    return RayOut(acc, vec4<f32>(linear_z, exit_z, enter_z, acc.w));
}
