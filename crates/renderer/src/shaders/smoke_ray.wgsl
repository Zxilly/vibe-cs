// Half-resolution observer smoke using the textured, high-quality
// smoke_volume variant (D_SMOKE_NEW_VISUALS, D_SMOKE_USE_NOISE_TEXTURE).
// The half-size moments are also read by forward map translucency.
const MAX_CLOUDS: u32 = 8u;
const MAX_BLAST_HOLES: u32 = 5u;
const MAX_BULLET_TUNNELS: u32 = 16u;
const BULLET_RADIUS: f32 = 20.0;
const SMOKE_DEPTH_BIAS: f32 = 2.0;
const SMOKE_SPAN: f32 = 640.0; // 32 cells * 20 units
const SLOT_EDGE: f32 = 34.0;   // 32 inner voxels + 1 border on each side
const SMOKE_STEP: f32 = 6.0;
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
    light_flags: vec4<f32>,    // x = has_light_probe, y = has_networked_field (0 or 1), z = dissolve, w = dye fade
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
@group(0) @binding(4) var blue_noise: texture_2d<f32>;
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

// sm02a2.vfx:1335-1432: the LPV irradiance goes through RGB->HSV, S = saturate(S * 1.1), HSV->RGB
// before the ambient term (sm02a2.vfx:1434 normalize(_14327 + 0.001) * min(length(_14327), 4)).
fn smoke_lpv_ambient_rgb(c: vec3<f32>) -> vec3<f32> {
    let v = max(c.x, max(c.y, c.z));
    let chroma = v - min(c.x, min(c.y, c.z));
    var h: f32 = 0.0;
    var s: f32 = 0.0;
    if (chroma != 0.0) {
        s = chroma / v;
        let d = (vec3<f32>(v) - c) / chroma;
        let e = d - d.zxy;
        let f = e.xy + vec2<f32>(2.0, 4.0);
        var hue: f32 = f.y;
        if (c.x >= v) {
            hue = e.z;
        } else if (c.y >= v) {
            hue = f.x;
        }
        h = fract(hue * 0.16666667163372039794921875);
    }
    let sat = saturate(s * 1.10000002384185791015625);
    if (sat == 0.0) {
        return vec3<f32>(v);
    }
    let h6 = h * 6.0;
    let sector = floor(h6);
    let frac_h = h6 - sector;
    let p = v * (1.0 - sat);
    let q = v * (1.0 - sat * frac_h);
    let t = v * (1.0 - sat * (1.0 - frac_h));
    if (sector == 0.0) {
        return vec3<f32>(v, t, p);
    } else if (sector == 1.0) {
        return vec3<f32>(q, v, p);
    } else if (sector == 2.0) {
        return vec3<f32>(p, v, t);
    } else if (sector == 3.0) {
        return vec3<f32>(p, q, v);
    } else if (sector == 4.0) {
        return vec3<f32>(t, p, v);
    }
    return vec3<f32>(v, p, q);
}

// materials/dev/smoke_volume, high-quality textured volume. Sample the
// recorded server clock, so a paused observer sees exactly the same eddies.
struct SmokeShape {
    noise: f32,
    normal: vec3<f32>,
    fine: f32,
}

fn smoke_height(coord: vec3<f32>) -> f32 {
    let rg = textureSampleLevel(smoke_noise_3d, linear_repeat, coord * 0.07, 0.0).rg;
    return dot(rg, vec2<f32>(1.0, 0.95)) * (1.05 * 4.6);
}

fn smoke_shape(uvw: vec3<f32>, camera: mat3x3<f32>, gradient: vec3<f32>, clock: f32, distance_weight: f32) -> SmokeShape {
    let p = uvw - vec3<f32>(0.5);
    let q = p * 7.0;
    let t = clock * 1.5;
    let phase = t + sin(t * 0.5) * 0.02;
    let angle = t * 0.04 + (0.2 + (sin(q.z * 5.0) + 0.5) * 0.15)
        * sin(t * 0.5 + 0.5) * sin(t * 0.187 + 0.5) * 0.2;
    let cs = cos(angle);
    let sn = sin(angle);
    let rotated = mat2x2<f32>(vec2<f32>(cs, sn), vec2<f32>(-sn, cs)) * q.xy;
    let x = rotated.x + 0.05 * sin(phase + q.z * 2.7);
    let z = q.z + 0.05 * (cos(phase + rotated.x * 2.7)
        + sin(x * 3.0 + t * 0.35) + sin(rotated.y * 2.84 + t * 0.235));
    let low_uv = vec3<f32>(x, rotated.y, z) * 3.0;
    let drift = vec3<f32>(2.0, 2.0, 4.5) * (t * 0.1);
    let right = 0.2 * camera[0];
    let up = 0.2 * camera[1];
    let low = smoke_height(abs(low_uv) - drift);
    let lo_slope = normalize(vec3<f32>(
        low - smoke_height(abs(low_uv + right) - drift),
        low - smoke_height(abs(low_uv + up) - drift), 0.8 / 3.0));

    let warp = (camera * (lo_slope + gradient)) * pow(low, 0.1)
        + vec3<f32>(2.0, 2.0, 4.5) * ((low - 1.0) * p.z);
    let high_uv = (q - 0.06 * warp + vec3<f32>(sin(z + 0.25 * t) * 0.05, 0.0, 0.0)) * 7.0;
    let high = smoke_height(high_uv);
    let hi_slope = normalize(vec3<f32>(
        high - smoke_height(high_uv + right), high - smoke_height(high_uv + up), 0.8 / 3.0)).xy
        * mix(0.5, 1.0, saturate(low - 0.5));
    let weight = 0.35 * distance_weight;
    let height = mix(0.95, saturate(low), 0.5) + mix(0.95, saturate(high), weight) - 0.95;
    let slope = (lo_slope.xy * 0.5 + hi_slope * weight)
        * (1.0 + saturate(1.0 - length(p) * 3.2)) * 0.5;
    let radial = p / max(length(p), 1e-6);
    let n = 0.5 * (radial + camera * gradient) + camera * vec3<f32>(slope, 0.0);
    return SmokeShape(height, n, high);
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
            let m = (1.0 - saturate(length(ap) * 0.01)) * env; // vfx:536 (PS) / cs:1192: `length(pos - m9.xyz) * 0.01`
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

// vfx:31447 `static const float2 _1470[4]` per-cascade 25-tap radius (verbatim, .xx).
const SMOKE_CSM_KERNEL_RADIUS: array<f32, 4> = array<f32, 4>(0.004999999888241291046142578125, 0.0024999999441206455230712890625, 0.0003124999930150806903839111328125, 0.00015624999650754034519195556640625);
// vfx:31448 `static const float2 _289[25]` 25-tap Poisson kernel (verbatim).
const SMOKE_CSM_POISSON_25: array<vec2<f32>, 25> = array<vec2<f32>, 25>(
    vec2<f32>(-0.9786980152130126953125, -0.088412098586559295654296875),
    vec2<f32>(-0.841121017932891845703125, 0.52116501331329345703125),
    vec2<f32>(-0.717459976673126220703125, -0.503220021724700927734375),
    vec2<f32>(-0.702933013439178466796875, 0.90313398838043212890625),
    vec2<f32>(-0.663197994232177734375, 0.1548199951648712158203125),
    vec2<f32>(-0.495101988315582275390625, -0.2328869998455047607421875),
    vec2<f32>(-0.3642379939556121826171875, -0.961790978908538818359375),
    vec2<f32>(-0.3458659946918487548828125, -0.5643789768218994140625),
    vec2<f32>(-0.3256630003452301025390625, 0.64037001132965087890625),
    vec2<f32>(-0.18271400034427642822265625, 0.32132899761199951171875),
    vec2<f32>(-0.142612993717193603515625, -0.0227362997829914093017578125),
    vec2<f32>(-0.0564287006855010986328125, -0.3672899901866912841796875),
    vec2<f32>(-0.01858579926192760467529296875, 0.91888201236724853515625),
    vec2<f32>(0.0381787009537220001220703125, -0.728995978832244873046875),
    vec2<f32>(0.16598999500274658203125, 0.093111999332904815673828125),
    vec2<f32>(0.2536390125751495361328125, 0.71953499317169189453125),
    vec2<f32>(0.3695490062236785888671875, -0.655018985271453857421875),
    vec2<f32>(0.4236269891262054443359375, 0.4299750030040740966796875),
    vec2<f32>(0.530746996402740478515625, -0.3649710118770599365234375),
    vec2<f32>(0.566026985645294189453125, -0.940488994121551513671875),
    vec2<f32>(0.639331996440887451171875, 0.02841269969940185546875),
    vec2<f32>(0.65208899974822998046875, 0.669668018817901611328125),
    vec2<f32>(0.773796975612640380859375, 0.345012009143829345703125),
    vec2<f32>(0.96887099742889404296875, 0.84044897556304931640625),
    vec2<f32>(0.991882026195526123046875, -0.65733802318572998046875),
);

// smoke_volume_cs (w10c_smoke_volume_cs_vrf.vfx:32205-32385). Bindings come from the appended
// shared `shadow_sample.wgsl` @group(3) module (forward-Z, LessEqual compare, so Valve's
// `saturate(z + bias)` becomes `saturate(z - bias)`; the bias is the ShadowSystem constant bias).
// Each tap = min(dynamic, static) cascade depth, exactly as `shadow_tap_sun_cascade`.
fn smoke_csm_tap(uv: vec2<f32>, layer: i32, scale: f32, ref_z: f32) -> f32 {
    let dyn_lit = textureSampleCompareLevel(shadow_sun_depth, shadow_cmp_sampler, uv * scale, layer, ref_z);
    let static_lit = textureSampleCompareLevel(shadow_sun_static_depth, shadow_cmp_sampler, uv * scale, layer, ref_z);
    return min(dyn_lit, static_lit);
}

fn smoke_csm_ref_z(uvz: vec3<f32>, c: i32) -> f32 {
    // vfx:32241 `_7473 = m7 + g_flCSMDepthBiasX10`; vfx:32249 `saturate(_11806.z + _7473)`.
    return saturate(uvz.z - SUN_CONSTANT_BIAS_TEXELS * max(shadow_u.sun_cascade_params[c].y, 1e-9));
}

// vfx:32246-32268 3x3 PCF: 4 corner taps (0/1 early-out), then corners*m0.w*4 + 4 axis taps*m1.x
// + centre*m1.y. Offsets m2/m3 = +/- one cascade texel. Native 3x3 Gaussian tent weights:
// corners m0.w = 1/16, axis m1.x = 2/16, center m1.y = 4/16 (4*1/16 + 4*2/16 + 4/16 = 1).
const SMOKE_CSM_PCF9_CORNER_WEIGHT: f32 = 0.0625;
const SMOKE_CSM_PCF9_AXIS_WEIGHT: f32 = 0.125;
const SMOKE_CSM_PCF9_CENTER_WEIGHT: f32 = 0.25;
fn smoke_csm_pcf9(uvz: vec3<f32>, c: i32) -> f32 {
    let params = shadow_u.sun_cascade_params[c];
    let t = 1.0 / params.w;
    let z = smoke_csm_ref_z(uvz, c);
    let uv = uvz.xy;
    let corners = dot(vec4<f32>(
        smoke_csm_tap(uv + vec2<f32>(-t, -t), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(t, -t), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(-t, t), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(t, t), c, params.z, z),
    ), vec4<f32>(0.25));
    if (corners == 0.0 || corners == 1.0) {
        return corners;
    }
    let axis = vec4<f32>(
        smoke_csm_tap(uv + vec2<f32>(-t, 0.0), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(t, 0.0), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(0.0, t), c, params.z, z),
        smoke_csm_tap(uv + vec2<f32>(0.0, -t), c, params.z, z),
    );
    return ((corners * (SMOKE_CSM_PCF9_CORNER_WEIGHT * 4.0))
        + dot(axis, vec4<f32>(SMOKE_CSM_PCF9_AXIS_WEIGHT)))
        + (smoke_csm_tap(uv, c, params.z, z) * SMOKE_CSM_PCF9_CENTER_WEIGHT);
}

// vfx:32273-32322 dense-smoke 25-tap: `_289[i] * _1470[cascade] + uv`, taps outside [0,1] skipped,
// sum * 0.04.
fn smoke_csm_pcf25(uvz: vec3<f32>, c: i32) -> f32 {
    let scale = shadow_u.sun_cascade_params[c].z;
    let z = smoke_csm_ref_z(uvz, c);
    var sum: f32 = 0.0;
    for (var i: i32 = 0; i < 25; i = i + 1) {
        let p = (SMOKE_CSM_POISSON_25[i] * SMOKE_CSM_KERNEL_RADIUS[c]) + uvz.xy;
        if (p.x >= 0.0 && p.y >= 0.0 && p.x <= 1.0 && p.y <= 1.0) {
            sum = sum + smoke_csm_tap(p, c, scale, z);
        }
    }
    return sum * 0.039999999105930328369140625;
}

// vfx:32205-32385 `_13517`: cascade loop selects the first cascade whose projection lies inside
// its extent (`max(abs(x), abs(y)) < m8[c]`, here the full [-1, 1] cascade extent of the
// ShadowSystem world-to-texture matrix), edge fade `_20532` (ShadowSystem `shadow_coverage_fade`),
// 9-tap when `m5.x < 0.6` else 25-tap, blend with the next cascade's 9-tap (or 1.0 on the last),
// and `1.0` when no cascade ran / none contains the point (vfx:32376, 32385).
fn smoke_csm_visibility(world_pos: vec3<f32>, opacity: f32) -> f32 {
    let count = i32(shadow_u.sun_crossfade_counts.y + 0.5);
    if (u32(shadow_u.sun_right_mode.w + 0.5) == 0u || count == 0) {
        return 1.0;
    }
    var cascade: i32 = -1;
    var uvz = vec3<f32>(0.0);
    for (var c: i32 = 0; c < count; c = c + 1) {
        let p = (shadow_u.sun_cascade_matrices[c] * vec4<f32>(world_pos, 1.0)).xyz;
        let centered = (p.xy * 2.0) - vec2<f32>(1.0);
        if (max(abs(centered.x), abs(centered.y)) < 1.0) {
            cascade = c;
            uvz = p;
            break;
        }
    }
    if (cascade < 0) {
        return 1.0;
    }
    let edge_fade = saturate(shadow_coverage_fade(uvz));
    var vis: f32;
    if (opacity < 0.60000002384185791015625) {
        vis = smoke_csm_pcf9(uvz, cascade);
    } else {
        vis = smoke_csm_pcf25(uvz, cascade);
    }
    if (edge_fade < 1.0) {
        var next_vis: f32 = 1.0;
        if (cascade < (count - 1)) {
            let n = cascade + 1;
            next_vis = smoke_csm_pcf9((shadow_u.sun_cascade_matrices[n] * vec4<f32>(world_pos, 1.0)).xyz, n);
        }
        vis = mix(next_vis, vis, edge_fade);
    }
    return vis;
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

    let basis = mat3x3<f32>(src_right, src_up, src_back);
    let along_z = max(dot(rd, cam_fwd), 0.05);
    // vfx:293 ray-length depth = linear_z / dot(view_fwd, dir); vfx:314 minus 2.0.
    let opaque_t = select(max(linear_z / along_z - SMOKE_DEPTH_BIAS, z_near), z_far, raw_d >= 0.9999);

    let inv_rd = vec3<f32>(
        select(1e6, 1.0 / rd.x, abs(rd.x) > 1e-6),
        select(1e6, 1.0 / rd.y, abs(rd.y) > 1e-6),
        select(1e6, 1.0 / rd.z, abs(rd.z) > 1e-6),
    );

    // vfx:270-289: one slab test against the union smoke AABB (SmokeConstantBuffer m6/m7).
    var u_min: vec3<f32> = vec3<f32>(1e9);
    var u_max: vec3<f32> = vec3<f32>(-1e9);
    for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
        let c = scene.clouds[i];
        if (c.aabb_max.w <= 0.001) {
            continue;
        }
        u_min = min(u_min, c.aabb_min.xyz);
        u_max = max(u_max, c.aabb_max.xyz);
    }
    let hit = intersect_aabb(ro, inv_rd, u_min, u_max);
    let noise_pixel = vec2<u32>(half_pix) % textureDimensions(blue_noise);
    let blue = textureLoad(blue_noise, vec2<i32>(noise_pixel), 0).x;
    // All networked clouds use the same server clock. UI redraws do not
    // advance it, unlike the renderer frame index.
    let clock = scene.clouds[0].state.w;
    let jitter = SMOKE_STEP * fract(blue + clock * 0.61803399) * 0.8;
    let t_start = max(hit.x, 4.0) + jitter * mix(0.1, 0.8, saturate((hit.x + 150.0) * 0.05));
    let t_end = min(hit.y, opaque_t); // vfx:314-321 min(t_far, depth - 2.0)
    if (hit.x > hit.y || t_start > t_end) { // vfx:286-288, vfx:316-318 discards
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, linear_z, 0.0));
    }
    // The final step lands on the clipped end of the ray.
    let step_count = u32(ceil((t_end - t_start) / SMOKE_STEP)) + 1u;
    var t: f32 = t_start;

    let time = frame.eye_pos.w; // SmokeConstantBuffer m15
    // PerViewLightingConstantBufferGpu m4 (sun dir in volume axes) / m5 (sun color, unclamped in sm02a2.vfx:1434).
    let src_sun = world_to_source(normalize(frame.sun_dir.xyz));
    let sun_rgb = frame.sun_color.rgb; // sm02a2.vfx:1434/2803 PVL.m5 unclamped (sm0122.vfx:840 clamps)
    let ray_end = ro + rd * t_end; // vfx:321 _4987
    // sm02a2.vfx:209 _7391: unbiased scene surface on this ray, for the AO contact distance (:647).
    let surface = ro + rd * (linear_z / along_z);
    let bullet_count = min(frame.counts.z, MAX_BULLET_TUNNELS);
    let has_blasts = frame.counts.y > 0u;

    var acc: vec4<f32> = vec4<f32>(0.0);
    var bullet = BulletState(0.0, vec3<f32>(0.0, 0.0, 0.01), 0.0);
    var bullet_cached: bool = false;
    var opaque: bool = false;
    var first_hit_t: f32 = 1e9;
    var last_hit_t: f32 = 0.0;
    var ao_sum: f32 = 0.0; // sm02a2.vfx:1470 _16312
    var sun_sum: f32 = 0.0; // sm02a2.vfx:1469 _13159

    for (var s: u32 = 0u; s < step_count; s = s + 1u) {
        if (opaque) {
            break;
        }
        let pos = ro + rd * t;
        // vfx:407-429: bullet state is re-evaluated every step for the first 16 steps, then every 16th.
        if (bullet_count > 0u && (((s & 15u) == 0u) || s < 16u)) {
            bullet = BulletState(0.0, vec3<f32>(0.0, 0.0, 0.01), 0.0);
            bullet_cached = false;
        }

        for (var i: u32 = 0u; i < cloud_count; i = i + 1u) {
            let c = scene.clouds[i];
            if (c.aabb_max.w <= 0.001 || any(pos < c.aabb_min.xyz) || any(pos > c.aabb_max.xyz)) {
                continue;
            }
            if (bullet_count > 0u && !bullet_cached) { // vfx:482-554
                bullet = eval_bullets(pos, c.light_flags.y > 0.5, bullet);
                bullet_cached = true;
            }
            let sample_pos = pos + ((normalize(bullet.axis) * pow(bullet.hole, 3.0)) * 20.0); // vfx:559
            let uvw = saturate(world_to_source(sample_pos - c.origin_slot.xyz) / SMOKE_SPAN + vec3<f32>(0.5)); // vfx:560-561
            let dist_to_end = distance(sample_pos, ray_end); // vfx:570
            let edge = smoothstep(10.0, 40.0, dist_to_end);
            let tex_a = field_density(c, uvw, edge);
            let density = saturate(mix(tex_a, -0.05, bullet.hole)); // vfx:582
            if (density <= 0.01) { continue; }
            let opacity = saturate((density - 0.01) * 1.010101) * c.aabb_max.w; // sm02a2.vfx:648
            let near_cam = saturate(opacity + ((1.0 - saturate(distance(ro, sample_pos) * 0.1)) * opacity)); // vfx:588
            var he = HeState(sample_pos, 1.0, time); // vfx:689-692
            var dens = near_cam;
            if (has_blasts) {
                he = eval_he(sample_pos, c.state.x, dist_to_end, time);
                dens = mix(near_cam * 0.02, near_cam, he.keep); // vfx:683
            }
            var d = dens; // vfx:818-840 dissolve (m5.w = light_flags.z)
            let dissolve = c.light_flags.z;
            if (dissolve <= 0.0001) { continue; }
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
            let right = field_density(c, uvw + src_right * 0.03, edge);
            let down = field_density(c, uvw - src_up * 0.03, edge);
            let gradient = normalize(vec3<f32>(density - right, down - density, 0.06));
            let shape = smoke_shape(uvw, basis, gradient, c.state.w, along_z * saturate(t * 0.005));
            let material = mix(d - (1.0 - shape.noise), d + shape.noise, d)
                * saturate(c.aabb_max.w * dissolve * 8.0);
            if (material < 1e-4) { continue; }
            let p = uvw - vec3<f32>(0.5);
            let radial = p / max(length(p), 1e-6);
            let light_uv = clamp(uvw + shape.normal * 0.05 - radial * 0.025, vec3<f32>(0.03), vec3<f32>(0.97));
            let lpv = sample_cloud_light(c, light_uv);
            let ndl = dot(mix(radial, shape.normal, 0.5), src_sun);
            let sun = pow(saturate(ndl * 0.8 + 0.2), 1.5) + pow(saturate(ndl * 1.4 - 0.5), 3.0);
            var sun_vis = sun; // _11659
            if (sun > 0.0) {
                let sun_lpv = sun * lpv.w; // _22438
                var csm_vis: f32 = 1.0; // _13517
                if (sun_lpv > 0.0) {
                    let displaced = he.pos + vec3<f32>(shape.normal.x, shape.normal.z, -shape.normal.y)
                        * ((shape.fine - 1.0) * 8.0);
                    csm_vis = smoke_csm_visibility(displaced, c.aabb_max.w);
                    // SID 0 dynamic 98/866: _11034.xy is integer dispatch XY, not the ray center.
                    csm_vis = particle_sun_visibility(csm_vis, distance(displaced, ro), vec2<f32>(half_pix));
                }
                sun_vis = sun_lpv * csm_vis; // _12506
            }
            let lpv_rgb = smoke_lpv_ambient_rgb(lpv.xyz);
            let ambient = normalize(lpv_rgb + vec3<f32>(0.001)) * min(length(lpv_rgb), 4.0); // sm02a2.vfx:1434
            let darkening = (1.0 - min(0.25, material)) * saturate(1.0 - ((d * 2.4 - material) * 0.5));
            let lit = ambient * darkening * shape.noise * (0.75 + sun_vis * 0.25)
                * (1.0 + shape.normal.z * 0.5) * 0.6
                + sun_rgb * sun_vis * (1.0 - bullet.hole) * 0.175;
            let tinted = lit * c.dye_color.rgb; // vfx:854
            let toned = mix(lit, tinted * (dot(lit, LUMA) / dot(tinted + vec3<f32>(0.001), LUMA)), vec3<f32>(0.5 * (1.0 - c.light_flags.w))); // vfx:855
            let he_toned = mix(toned, toned * he.keep, vec3<f32>(0.6)); // vfx:856
            let a = smoothstep(0.0, 0.2 / (0.85 * mix(0.5, 2.0, acc.w)), material);
            let layer = vec4<f32>(he_toned * (vec3<f32>(1.0) + vec3<f32>(8.0, 4.0, 0.0) * bullet.glow), 1.0) * a;
            // High quality integrates step_length * 0.25, i.e. one full
            // sample plus half a sample at the remaining transmittance.
            acc += layer * (1.0 - acc.w);
            acc += layer * ((1.0 - acc.w) * 0.5);
            // sm02a2.vfx:647 _17820 / :1438 _22660 (AOEffectDistance 16, AOEffectStrength 0.06),
            // integrated like colour: one full sample plus half (sm02a2.vfx:1459-1470).
            let ao_dist = max(0.0, dist_to_end - min(20.0, abs(world_to_source(surface - c.origin_slot.xyz).z) * 2.0));
            let ao = smoothstep(0.0, 0.2, material + 0.3) * (saturate((16.0 - ao_dist) / 16.0) * d * 6.0 * 0.06);
            ao_sum += ao * 1.5;
            sun_sum += sun_vis * 1.5;
            first_hit_t = min(first_hit_t, t);
            last_hit_t = max(last_hit_t, t);
            if (acc.w > OPAQUE_STOP_ALPHA) { // vfx:864-867
                acc.w = 1.0;
                opaque = true;
                break;
            }
        }
        t = min(t + SMOKE_STEP, t_end);
    }

    // sm02a2.vfx:2798-2803: contact AO folds into alpha, then the sun-facing rim light
    // (RimLightStrength 0.25) scaled by the integrated sun visibility.
    let ao_k = saturate(ao_sum - acc.w * 0.2);
    let rim = pow(saturate(dot(world_to_source(rd), src_sun)), 4.0) * 0.25;
    let rim_gain = (rim + pow(rim, 50.0) * 8.0) * (1.0 - sqrt(acc.w)) * acc.w;
    acc = vec4<f32>(
        acc.rgb * (1.0 - ao_k) * (vec3<f32>(1.0) + sun_rgb * sun_rgb * (rim_gain * sun_sum * 0.25)),
        min(acc.w + ao_k, 1.0), // native clamps the output alpha to <= 0.99989 (sm02a2.vfx:2948)
    );
    if (acc.w < 9.9999997e-06) { // sm02a2.vfx:2811
        return RayOut(vec4<f32>(0.0), vec4<f32>(linear_z, linear_z, linear_z, 0.0));
    }
    let enter_z = select(linear_z, first_hit_t * along_z, first_hit_t < 1e8);
    let exit_z = select(linear_z, last_hit_t * along_z, last_hit_t > 0.0);
    return RayOut(acc, vec4<f32>(linear_z, exit_z, enter_z, acc.w));
}
