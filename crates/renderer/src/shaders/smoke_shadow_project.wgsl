// GPU smoke sun-shadow tile projection (one 48x48 Rg8Unorm atlas layer per draw).
//
// Port of the `968dc392:smokeSunShadows.ts::projectVoxels` voxel DDA: walk each tile texel's sun
// ray from the sun toward the first core voxel hit (`coreHitDensity = 0.025`), then accumulate 4
// expanded-field blocker taps. HE blast cavities (decompiled CS2 200/240/250u law, 2% residual)
// and bullet tunnels are carved per voxel center before trilinear filtering, exactly like the
// CPU reference. Output: r = blocker weight, g = weight * normalized blocker depth.

const EDGE: i32 = 32;
const HALF: f32 = 16.0;
const CELL: f32 = 20.0;
const CORE_HIT_DENSITY: f32 = 0.025;
const BLOCKER_TAPS: i32 = 4;
const BLOCKER_STEP: f32 = 1.5;
const BLOCKER_DEPTH_BIAS: f32 = 0.25; // 5 / 20
const DENSITY_GAIN: f32 = 6.0;
const TILE_EDGE: i32 = 48;
// Wave 10C-2a official HE carve (w9a_smoke_volume_vrf.vfx:634,647,683): smoothstep(200, 240, d), d < 250,
// residual mix(density * 0.02, density, keep). Mirrors smoke_gpu/types.rs SMOKE_HE_*.
const HE_CORE_RADIUS: f32 = 200.0;
const HE_FEATHER_RADIUS: f32 = 240.0;
const HE_INFLUENCE_RADIUS: f32 = 250.0;
const HE_RESIDUAL_DENSITY: f32 = 0.02;
const INF: f32 = 1e30;

struct LayerUniforms {
    u: vec4<f32>,        // xyz = source-space u axis
    v: vec4<f32>,        // xyz = source-space v axis
    sun: vec4<f32>,      // xyz = source-space sun direction
    origin: vec4<f32>,   // xyz = cloud origin (source units), w = atlas layer
    bmin: vec4<f32>,     // xyz = occupied voxel min, w = start_depth
    bmax: vec4<f32>,     // xyz = occupied voxel max, w = depth_span
    tile: vec4<f32>,     // x = s_min, y = t_min, z = du, w = dv
    flags: vec4<f32>,    // x = carve cavities
};

struct Cavities {
    blasts: array<vec4<f32>, 5>,      // xyz = world pos, w = carve strength
    tunnel_a: array<vec4<f32>, 32>,   // xyz = world start, w = radius
    tunnel_b: array<vec4<f32>, 32>,   // xyz = world end, w = carve strength
    counts: vec4<u32>,                // x = blasts, y = tunnels
};

@group(0) @binding(0) var<uniform> layer_u: LayerUniforms;
@group(0) @binding(1) var<uniform> cav: Cavities;
@group(0) @binding(2) var density_tex: texture_3d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -1.0), vec2<f32>(3.0, -1.0), vec2<f32>(-1.0, 3.0));
    return vec4<f32>(p[idx], 0.0, 1.0);
}

fn ss(e0: f32, e1: f32, x: f32) -> f32 {
    let d = e1 - e0;
    if (abs(d) <= 1e-6) {
        return select(0.0, 1.0, x >= e1);
    }
    let t = clamp((x - e0) / d, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn carve_keep(c: vec3<i32>) -> f32 {
    if (layer_u.flags.x < 0.5) {
        return 1.0;
    }
    let lo = vec3<i32>(floor(layer_u.bmin.xyz));
    let hi = vec3<i32>(ceil(layer_u.bmax.xyz));
    if (any(c < lo) || any(c >= hi)) {
        return 1.0;
    }
    let src = layer_u.origin.xyz + (vec3<f32>(c) + vec3<f32>(0.5 - HALF)) * CELL;
    let wp = vec3<f32>(src.x, src.z, -src.y);
    var keep = 1.0;
    for (var i: u32 = 0u; i < min(cav.counts.x, 5u); i = i + 1u) {
        let b = cav.blasts[i];
        let dist = distance(wp, b.xyz);
        if (b.w > 0.0 && dist < HE_INFLUENCE_RADIUS) {
            let cavity = 1.0 - ss(HE_CORE_RADIUS, HE_FEATHER_RADIUS, dist);
            keep = keep * (1.0 + (HE_RESIDUAL_DENSITY - 1.0) * cavity * clamp(b.w, 0.0, 1.0));
        }
    }
    for (var i: u32 = 0u; i < min(cav.counts.y, 32u); i = i + 1u) {
        let a = cav.tunnel_a[i];
        let e = cav.tunnel_b[i];
        if (e.w <= 0.001 || a.w <= 0.5) {
            continue;
        }
        let ab = e.xyz - a.xyz;
        let t = clamp(dot(wp - a.xyz, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
        let dist = distance(wp, a.xyz + ab * t);
        if (dist < a.w) {
            keep = keep * max(1.0 - ss(a.w, a.w * 0.25, dist) * e.w, 0.0);
        }
    }
    return keep;
}

fn voxel(c_in: vec3<i32>) -> vec2<f32> {
    let c = clamp(c_in, vec3<i32>(0), vec3<i32>(EDGE - 1));
    let layer = i32(layer_u.origin.w + 0.5);
    let raw = textureLoad(density_tex, vec3<i32>(c.x, c.y, c.z + layer * EDGE), 0).rg;
    return raw * carve_keep(c);
}

// Trilinear (core, expanded) density at voxel-space point `p` (matches CPU clamp-to-edge filter).
fn sample_density(p: vec3<f32>) -> vec2<f32> {
    let s = p - vec3<f32>(0.5);
    let i = vec3<i32>(floor(s));
    let f = s - vec3<f32>(i);
    let c000 = voxel(i);
    let c100 = voxel(i + vec3<i32>(1, 0, 0));
    let c010 = voxel(i + vec3<i32>(0, 1, 0));
    let c110 = voxel(i + vec3<i32>(1, 1, 0));
    let c001 = voxel(i + vec3<i32>(0, 0, 1));
    let c101 = voxel(i + vec3<i32>(1, 0, 1));
    let c011 = voxel(i + vec3<i32>(0, 1, 1));
    let c111 = voxel(i + vec3<i32>(1, 1, 1));
    let front = mix(mix(c000, c100, f.x), mix(c010, c110, f.x), f.y);
    let back = mix(mix(c001, c101, f.x), mix(c011, c111, f.x), f.y);
    return mix(front, back, f.z);
}

fn face_dist(at: f32, dir: f32, inv: f32) -> f32 {
    if (dir == 0.0) {
        return INF;
    }
    let next = select(floor(at) + 1.0, ceil(at) - 1.0, dir > 0.0); // dir>0: ceil-1, else floor+1
    return (at - next) * inv;
}

fn axis_enter(step: f32, lo: f32, hi: f32, o: f32, inv: f32) -> f32 {
    if (step == 0.0) {
        return -INF;
    }
    return (select(hi, lo, step > 0.0) - o) * inv;
}

fn axis_exit(step: f32, lo: f32, hi: f32, o: f32, inv: f32) -> f32 {
    if (step == 0.0) {
        return INF;
    }
    return (select(lo, hi, step > 0.0) - o) * inv;
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let x = i32(frag.x);
    let y = i32(frag.y);
    if (x < 1 || y < 1 || x > TILE_EDGE - 2 || y > TILE_EDGE - 2) {
        discard;
    }
    let sun = layer_u.sun.xyz;
    let s = layer_u.tile.x + (f32(x) + 0.5) * layer_u.tile.z;
    let t = layer_u.tile.y + (f32(y) + 0.5) * layer_u.tile.w;
    let o = layer_u.u.xyz * s + layer_u.v.xyz * t + vec3<f32>(HALF);
    let lo = layer_u.bmin.xyz;
    let hi = layer_u.bmax.xyz;
    let step = sign(sun);
    let inv = select(vec3<f32>(0.0), vec3<f32>(1.0) / sun, step != vec3<f32>(0.0));
    for (var a: i32 = 0; a < 3; a = a + 1) {
        if (step[a] == 0.0 && (o[a] < lo[a] || o[a] > hi[a])) {
            discard;
        }
    }
    let start_depth = layer_u.bmin.w;
    let depth_span = layer_u.bmax.w;
    let entry = max(start_depth, max(axis_enter(step.x, lo.x, hi.x, o.x, inv.x),
        max(axis_enter(step.y, lo.y, hi.y, o.y, inv.y), axis_enter(step.z, lo.z, hi.z, o.z, inv.z))));
    let exit = min(start_depth + depth_span, min(axis_exit(step.x, lo.x, hi.x, o.x, inv.x),
        min(axis_exit(step.y, lo.y, hi.y, o.y, inv.y), axis_exit(step.z, lo.z, hi.z, o.z, inv.z))));
    if (exit <= entry) {
        discard;
    }
    let cell = abs(inv);
    let at_exit = o + sun * exit;
    var nx = face_dist(at_exit.x, sun.x, inv.x);
    var ny = face_dist(at_exit.y, sun.y, inv.y);
    var nz = face_dist(at_exit.z, sun.z, inv.z);
    var depth = exit;
    for (var guard: i32 = 0; guard < 512 && depth > entry; guard = guard + 1) {
        if (sample_density(o + sun * depth).x > CORE_HIT_DENSITY) {
            break;
        }
        if (nx <= ny && nx <= nz) {
            depth = exit - nx;
            nx = nx + cell.x;
        } else if (ny <= nz) {
            depth = exit - ny;
            ny = ny + cell.y;
        } else {
            depth = exit - nz;
            nz = nz + cell.z;
        }
    }
    if (depth <= entry) {
        discard;
    }
    var density = 0.0;
    for (var tap: i32 = 0; tap < BLOCKER_TAPS; tap = tap + 1) {
        let at = depth - f32(tap) * BLOCKER_STEP;
        if (at < entry) {
            break;
        }
        density = density + sample_density(o + sun * at).y;
    }
    let weight = min(DENSITY_GAIN * density, 1.0);
    let norm_depth = min((depth + BLOCKER_DEPTH_BIAS - start_depth) / depth_span, 1.0);
    return vec4<f32>(weight, weight * norm_depth, 0.0, 1.0);
}
