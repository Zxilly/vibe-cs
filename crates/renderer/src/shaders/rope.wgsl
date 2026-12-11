// Dedicated official Valve `cables` shader port (split out of sky.wgsl in Wave 9B-3).
// Compiled with `shadow_sample.wgsl` appended (CSM at @group(3)), exactly like map_full.wgsl.
// Groups: @group(1) = map lighting group, @group(2) = rope uniforms, @group(3) = shadow/SAO group.

// Same height-band fog amount as sky.wgsl / map_full.wgsl `eval_map_fog`.
fn sky_fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

// ── Ambient Ropes / Cables (`GpuAmbientRopes`) ───────────────────────────────────────────

struct RopeUniforms {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    eye_time: vec4<f32>,     // xyz = eye, w = time_sec
    wind_dir_spd: vec4<f32>, // xyz = wind dir (Y-up), w = wind_speed
    sun_dir_vp_w: vec4<f32>, // xyz = sun dir, w = viewport_width
    sun_col_vp_h: vec4<f32>, // rgb = sun color, w = viewport_height
    ambient_col: vec4<f32>,  // rgb = skybox-cable ambient, w = 1 main-map cable (probe-lit), 0 = 3D skybox
};

@group(2) @binding(0) var<uniform> rope: RopeUniforms;

// Leading fields of `map_full.wgsl::LightingUniforms` (`@group(2)` there, `@group(1)` on the rope
// pipeline): the rope pass binds the same map lighting group so fog matches `eval_map_fog` exactly.
struct RopeLightingFog {
    ibl_origin_cell: vec4<f32>,
    ibl_grid_meta: vec4<f32>,
    ibl_flags: vec4<f32>,
    grad_fog: vec4<f32>,
    grad_fog_height: vec4<f32>,  // w = world_scale
    grad_fog_color: vec4<f32>,   // w = world_origin_y
    cube_fog: vec4<f32>,
    cube_fog_height: vec4<f32>,
    cube_fog_intensity: vec4<f32>,
    fog_cube_r0: vec4<f32>,
    fog_cube_r1: vec4<f32>,
    fog_cube_r2: vec4<f32>,
    wet_weather: vec4<f32>,
    wet_extra: vec4<f32>,        // y = has_fog_cube
    cluster_view_proj: mat4x4<f32>, // main-camera view-projection for the local-light froxel cluster
    cluster_params: vec4<f32>,      // x = cluster near w, y = log-depth slice scale
};

@group(1) @binding(0) var<uniform> rope_lighting: RopeLightingFog;
@group(1) @binding(8) var rope_fog_cube: texture_cube<f32>;
@group(1) @binding(14) var rope_fog_sampler: sampler;
// Map split-sum `brdf_lut` (map_full.wgsl `@group(2) @binding(5)`), i.e. official cables `g_tBRDFLookup`.
@group(1) @binding(5) var rope_brdf_lut: texture_2d<f32>;

// ── Wave 9B-4: official cables env-map IBL (w9a_cables_vrf.vfx:1302-1434) + clustered barn lights
// (vfx:1013-1300). Same `@group(1)` map lighting bindings as map_full.wgsl `@group(2)` (lighting_layout.rs):
// Valve's g_tEnvironmentMap cube array / env-map cull bits map onto the engine's `ibl_atlas` + `ibl_grid`
// lists, and g_BarnLights / g_CullBits onto `local_lights` + the `light_clusters` froxel grid.
struct GpuReflectionProbe {
    // OBB world->local rows (in Source space) with translation in w;
    // when mins_slice.w < 0, probe is axis-aligned and row0.xyz = capture_origin, row1.xyz = inv_fade.
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    mins_slice: vec4<f32>,      // xyz = mins, w = slice (or -(slice+1) when axis-aligned)
    maxs_fade0: vec4<f32>,      // xyz = maxs, w = inv_fade.x
    proj_mins_fade1: vec4<f32>, // xyz = proj_mins, w = inv_fade.y
    proj_maxs_fade2: vec4<f32>, // xyz = proj_maxs, w = inv_fade.z
    normalization: vec4<f32>,   // band 0+1 SH diffuse luminance normalization (Source space)
};

struct GpuLocalLight {
    pos_range: vec4<f32>,        // xyz = world pos (Y-up), w = range
    color_shadow: vec4<f32>,     // rgb = linear intensity, w = baked_shadow_channel (-1 if none)
    dir_kind: vec4<f32>,         // xyz = world dir (Y-up), w = kind (0=Barn,1=Omni,2=Rect,3=Spot)
    right_half_w: vec4<f32>,     // xyz = world right, w = half_width
    up_half_h: vec4<f32>,        // xyz = world up, w = half_height
    proj_seg: vec4<f32>,         // x = near, y = shear_x, z = shear_y, w = segment_half_len
    soft_skirts: vec4<f32>,      // x = 1-soft_x, y = 1-soft_y, z = far_skirt, w = near_skirt
    cone_rough: vec4<f32>,       // x = angle_bias, y = angle_scale, z = roundness, w = min_roughness
    illum_p0: vec4<f32>,         // illumination clip box plane 0 (world Y-up)
    illum_p1: vec4<f32>,         // illumination clip box plane 1
    illum_p2: vec4<f32>,         // illumination clip box plane 2
    falloff_gates: vec4<f32>,    // xyz = falloff, w = packed gates (bit0=diff, bit1=spec, bits2..=cookie_layer)
    weight_pad: vec4<f32>,       // x = active blend weight, y = has_illum_box (0/1), z = 0, w = 0
};

@group(1) @binding(1) var ibl_atlas: texture_2d<f32>;
@group(1) @binding(2) var ibl_grid: texture_3d<u32>;
@group(1) @binding(3) var<storage, read> ibl_probe_indices: array<u32>;
@group(1) @binding(4) var<storage, read> ibl_probes: array<GpuReflectionProbe>;
@group(1) @binding(6) var<storage, read> local_lights: array<GpuLocalLight>;
@group(1) @binding(7) var light_cookies: texture_2d_array<f32>;
@group(1) @binding(15) var<uniform> light_clusters: array<vec4<u32>, 2304>;

const MAX_ACTIVE_LOCAL_LIGHTS: u32 = 128u;
const LIGHT_CLUSTER_X: u32 = 16u;
const LIGHT_CLUSTER_Y: u32 = 9u;
const LIGHT_CLUSTER_Z: u32 = 16u;
const LIGHT_CLUSTER_MAX: u32 = 16u;

// Cluster cell of `world_pos` in the main camera's grid, or -1 when outside it (evaluate all).
// Slice 0 spans (0, near]: view-model / near-camera fragments stay on the clustered path.
fn local_light_cluster(world_pos: vec3<f32>) -> i32 {
    let clip = rope_lighting.cluster_view_proj * vec4<f32>(world_pos, 1.0);
    if (clip.w <= 1e-4) { return -1; }
    let ndc = clip.xy / clip.w;
    if (abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0) { return -1; }
    let tx = min(u32((ndc.x * 0.5 + 0.5) * f32(LIGHT_CLUSTER_X)), LIGHT_CLUSTER_X - 1u);
    let ty = min(u32((ndc.y * 0.5 + 0.5) * f32(LIGHT_CLUSTER_Y)), LIGHT_CLUSTER_Y - 1u);
    let tz = min(
        u32(max(log(clip.w / rope_lighting.cluster_params.x) * rope_lighting.cluster_params.y, 0.0)),
        LIGHT_CLUSTER_Z - 1u,
    );
    return i32((tz * LIGHT_CLUSTER_Y + ty) * LIGHT_CLUSTER_X + tx);
}

// k-th light slot of `cluster` (identity when the fragment falls outside the grid).
fn local_light_slot(cluster: i32, k: u32) -> u32 {
    if (cluster < 0) { return k; }
    let cell = light_clusters[u32(cluster)];
    return (cell[k >> 2u] >> ((k & 3u) * 8u)) & 0xFFu;
}

fn octahedron_uv(dir: vec3<f32>) -> vec2<f32> {
    let p = dir / max(dot(abs(dir), vec3<f32>(1.0)), 1e-5);
    let signs = vec2<f32>(select(-1.0, 1.0, p.x >= 0.0), select(-1.0, 1.0, p.y >= 0.0));
    let folded = (vec2<f32>(1.0) - abs(vec2<f32>(p.y, p.x))) * signs;
    let oct = select(p.xy, folded, p.z < 0.0);
    return oct * 0.375 + vec2<f32>(0.5);
}

fn soft_edge(p: vec2<f32>, core: vec2<f32>, roundness: f32) -> f32 {
    if (roundness == 0.0) {
        let t = vec2<f32>(1.0) - smoothstep(core, max(vec2<f32>(1.0), core + vec2<f32>(1e-5)), p);
        return t.x * t.y;
    }
    let power = 2.0 / max(roundness, 1e-5);
    let safe_p = max(p, vec2<f32>(1e-6));
    let outer = pow(safe_p, vec2<f32>(power));
    let outer_dist = pow(max(outer.x + outer.y, 1e-30), -1.0 / power);
    let inner = pow(max(vec2<f32>(core.y, core.x) * safe_p, vec2<f32>(1e-6)), vec2<f32>(power));
    let inner_dist = core.x * core.y * pow(max(inner.x + inner.y, 1e-30), -1.0 / power);
    let sm = 1.0 - smoothstep(inner_dist, outer_dist, 1.0);
    let hd = select(0.0, 1.0, outer_dist > 1.0);
    return select(hd, sm, inner_dist < outer_dist);
}

fn project_cookie(layer: i32, ndc: vec2<f32>) -> vec3<f32> {
    let uv = vec2<f32>(-ndc.x, ndc.y) * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return textureSampleLevel(light_cookies, rope_fog_sampler, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), layer - 1, 0.0).rgb;
}

struct RopeEnvIbl {
    color: vec3<f32>,  // vfx `_17114`: sum of weighted env-map samples
    norm: vec4<f32>,   // vfx `_13139`: sum of weighted per-probe SH luminance normalization (`_m6`)
    weight: f32,       // vfx `_16305`: blend accumulator, seeded with 0.01 (vfx:1321)
};

// Official cables env-map loop, w9a_cables_vrf.vfx:1302-1415 (engine probe list from `ibl_grid`).
fn rope_env_ibl(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>, r: f32) -> RopeEnvIbl {
    // vfx:1303-1313: R = normalize(mix(N, reflect(I, N), s * (sqrt(s) + r^2))), s = saturate(1 - r^2).
    let r2 = r * r;
    let s = clamp(1.0 - r2, 0.0, 1.0);
    let refl = normalize(mix(n, reflect(-v, n), vec3<f32>(s * (sqrt(s) + r2))));
    var acc_col = vec3<f32>(0.0);
    var acc_norm = vec4<f32>(0.0);
    var acc_w: f32 = 0.00999999977648258209228515625;
    if (rope_lighting.ibl_flags.x > 0.5) {
        let p = vec3<f32>(world_pos.x, -world_pos.z, world_pos.y);
        let d = vec3<f32>(refl.x, -refl.z, refl.y);
        let cell_f = floor((p - rope_lighting.ibl_origin_cell.xyz) / max(rope_lighting.ibl_origin_cell.w, 1e-3));
        if (all(cell_f >= vec3<f32>(0.0)) && all(cell_f < rope_lighting.ibl_grid_meta.xyz)) {
            let entry = textureLoad(ibl_grid, vec3<i32>(cell_f), 0);
            let count = min(entry.y, 16u);
            let cols = max(rope_lighting.ibl_grid_meta.w, 1.0);
            // vfx:1310: lod = PerViewLighting._m14.y * sqrt(r) (engine max mip = ibl_flags.y).
            let lod = rope_lighting.ibl_flags.y * sqrt(r);
            for (var i: u32 = 0u; i < count; i = i + 1u) {
                let pr = ibl_probes[ibl_probe_indices[entry.x + i]];
                let aa = pr.mins_slice.w < 0.0;
                // vfx:1369: local = _m0 * vec4(pos, 1) (OBB rows; axis-aligned probes are identity).
                var q = p;
                var rx = vec3<f32>(1.0, 0.0, 0.0);
                var ry = vec3<f32>(0.0, 1.0, 0.0);
                var rz = vec3<f32>(0.0, 0.0, 1.0);
                if (!aa) {
                    rx = pr.row0.xyz;
                    ry = pr.row1.xyz;
                    rz = pr.row2.xyz;
                    q = vec3<f32>(dot(rx, p) + pr.row0.w, dot(ry, p) + pr.row1.w, dot(rz, p) + pr.row2.w);
                }
                let capture = select(vec3<f32>(0.0), pr.row0.xyz, aa);
                let inv_fade = select(vec3<f32>(pr.maxs_fade0.w, pr.proj_mins_fade1.w, pr.proj_maxs_fade2.w), pr.row1.xyz, aa);
                // vfx:1371-1374: edge = min(saturate((local - mins) * invFade), saturate((maxs - local) * invFade)).
                let lo = clamp((q - pr.mins_slice.xyz) * inv_fade, vec3<f32>(0.0), vec3<f32>(1.0));
                let hi = clamp((pr.maxs_fade0.xyz - q) * inv_fade, vec3<f32>(0.0), vec3<f32>(1.0));
                let edge = min(min(lo.x, min(lo.y, lo.z)), min(hi.x, min(hi.y, hi.z)));
                if (edge == 0.0) { continue; }
                // vfx:1386-1387, 1390: box-projected lookup = mix(local + dir * |min(max((maxs-local)/dir,
                // (mins-local)/dir))|, dir, r), in the capture-centred frame of the same `_m1`/`_m3` box.
                let ld = select(vec3<f32>(dot(rx, d), dot(ry, d), dot(rz, d)), d, aa);
                let pl = q - capture;
                let t3 = max((pr.maxs_fade0.xyz - capture - pl) / ld, (pr.mins_slice.xyz - capture - pl) / ld);
                let lookup = mix(pl + ld * abs(min(t3.x, min(t3.y, t3.z))), ld, vec3<f32>(r));
                let src_dir = select(rx * lookup.x + ry * lookup.y + rz * lookup.z, lookup, aa);
                // vfx:1388-1391: w = smoothstep(edge) * (1 - acc); acc += w; col += env * w; norm += _m6 * w.
                let w = ((edge * edge) * (((-2.0) * edge) + 3.0)) * (1.0 - acc_w);
                let slice = select(pr.mins_slice.w, -pr.mins_slice.w - 1.0, aa);
                let uv = (vec2<f32>(slice % cols, floor(slice / cols)) + octahedron_uv(src_dir)) / cols;
                acc_col = acc_col + textureSampleLevel(ibl_atlas, rope_fog_sampler, uv, lod).rgb * w;
                acc_norm = acc_norm + pr.normalization * w;
                acc_w = acc_w + w;
                // vfx:1392: stop once the accumulated blend weight exceeds 0.99.
                if (acc_w > 0.9900000095367431640625) { break; }
            }
        }
    }
    return RopeEnvIbl(acc_col, acc_norm, acc_w);
}

// Official cables barn-light specular lobe (vfx:1276-1287): GGX D (alpha = r^2), Schlick-Smith visibility
// with k = (r + 1)^2 / 8, Schlick Fresnel on L.H; returned without NdotL / radiance.
fn cables_light_spec(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, rough: f32, f0: vec3<f32>) -> vec3<f32> {
    let h = normalize(l + v);
    let ndoth = dot(h, n);
    let a = rough * rough;
    let d = a / max(((ndoth * ndoth) * ((a * a) - 1.0)) + 1.0, 1e-6);
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let one_minus_k = 1.0 - k;
    let ndotl = max(0.0, dot(n, l));
    let ndotv = max(0.0, dot(n, v));
    let f = f0 + (vec3<f32>(1.0) - f0) * pow(max(9.9999999747524270787835121154785e-07, 1.0 - max(0.0, dot(l, h))), 5.0);
    return f * ((d * d) / ((4.0 * ((ndotl * one_minus_k) + k)) * ((ndotv * one_minus_k) + k)));
}

struct RopeLocalLights {
    diffuse: vec3<f32>,   // vfx `_15670` (added to the diffuse accumulator `_13137`)
    specular: vec3<f32>,  // vfx `_13212` (added to the specular accumulator `_16324`)
};

// Official cables clustered barn-light loop (vfx:1013-1300) over the engine's froxel-clustered
// `local_lights`; light shape / attenuation / cookie use map_full.wgsl's encoding of the same lights.
fn rope_local_lights(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>, r: f32, f0: vec3<f32>) -> RopeLocalLights {
    let count = min(u32(rope_lighting.ibl_flags.w + 0.5), MAX_ACTIVE_LOCAL_LIGHTS);
    let cluster = local_light_cluster(world_pos);
    let iter_count = select(count, min(count, LIGHT_CLUSTER_MAX), cluster >= 0);
    var diffuse_acc = vec3<f32>(0.0);
    var specular_acc = vec3<f32>(0.0);
    for (var k: u32 = 0u; k < iter_count; k = k + 1u) {
        let i = local_light_slot(cluster, k);
        if (i >= count) { break; }
        let lt = local_lights[i];
        let weight = lt.weight_pad.x;
        if (weight <= 0.0) { continue; }
        // vfx:1072: illumination clip box `_m15`.
        if (lt.weight_pad.y > 0.5) {
            let p4 = vec4<f32>(world_pos, 1.0);
            if (abs(dot(lt.illum_p0, p4)) > 1.0 || abs(dot(lt.illum_p1, p4)) > 1.0 || abs(dot(lt.illum_p2, p4)) > 1.0) {
                continue;
            }
        }
        // vfx:1048-1214 (projection bounds, skirts, distance falloff, soft edge / cookie) as encoded by map_full.wgsl.
        let delta = world_pos - lt.pos_range.xyz;
        let range = lt.pos_range.w;
        let kind = i32(round(lt.dir_kind.w));
        let gates = i32(round(lt.falloff_gates.w));
        let cookie_layer = gates >> 2u;

        var light_dir = vec3<f32>(0.0);
        var cookie = vec3<f32>(1.0);
        var atten: f32 = 0.0;

        if (kind == 0) {
            // Barn light
            let depth = dot(delta, lt.dir_kind.xyz);
            if (depth > 0.0 && depth < range) {
                let near_p = lt.proj_seg.x;
                let inv_proj = select(1.0, near_p / (near_p + depth), near_p > 0.0);
                let ndc = (vec2<f32>(dot(delta, lt.right_half_w.xyz), dot(delta, lt.up_half_h.xyz)) - lt.proj_seg.yz * depth)
                    * inv_proj / max(vec2<f32>(lt.right_half_w.w, lt.up_half_h.w), vec2<f32>(1e-5));
                let xy = abs(ndc);
                if (max(xy.x, xy.y) < 1.0) {
                    let z = select(depth / range, (depth * (near_p + range)) / (range * (near_p + depth)), near_p > 0.0);
                    let far_fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - z) * lt.soft_skirts.z), lt.soft_skirts.z > 0.0);
                    let near_fade = select(1.0, smoothstep(0.0, 1.0, z * lt.soft_skirts.w), lt.soft_skirts.w > 0.0);
                    let fade = far_fade * near_fade;
                    if (cookie_layer > 0) {
                        cookie = project_cookie(cookie_layer, ndc);
                    } else {
                        cookie = vec3<f32>(soft_edge(xy, lt.soft_skirts.xy, lt.cone_rough.z));
                    }
                    let beam = lt.dir_kind.xyz + lt.right_half_w.xyz * lt.proj_seg.y + lt.up_half_h.xyz * lt.proj_seg.z;
                    if (near_p == 0.0) {
                        light_dir = normalize(-beam);
                        atten = fade;
                    } else {
                        let off = beam * near_p;
                        let ray = -delta - off;
                        let d2 = dot(ray, ray);
                        light_dir = ray * inverseSqrt(max(d2, 1e-8));
                        atten = fade / max(d2, dot(off, off));
                    }
                }
            }
        } else {
            // Omni (1) / Rect (2) / Spot (3)
            let d2 = dot(delta, delta);
            if (d2 < range * range && d2 >= 1e-8) {
                let dist = sqrt(d2);
                light_dir = -delta / dist;
                var angle: f32 = 1.0;
                if (lt.cone_rough.y > 0.0) {
                    var cone_delta = delta;
                    if (lt.proj_seg.w > 0.0) {
                        let axis_t = clamp(dot(delta, lt.right_half_w.xyz), -lt.proj_seg.w, lt.proj_seg.w);
                        cone_delta = delta - lt.right_half_w.xyz * axis_t;
                    }
                    let cos_a = dot(normalize(cone_delta), lt.dir_kind.xyz);
                    angle = clamp(cos_a * lt.cone_rough.y + lt.cone_rough.x, 0.0, 1.0);
                }
                if (kind == 2 && dot(delta, lt.dir_kind.xyz) <= 0.0) {
                    angle = 0.0;
                }
                if (lt.falloff_gates.x + lt.falloff_gates.y + lt.falloff_gates.z > 0.0) {
                    let cd = max(dist, 1.0);
                    atten = angle / max(dot(lt.falloff_gates.xyz, vec3<f32>(1.0, cd, cd * cd)), 1.0);
                } else {
                    let skirt = lt.soft_skirts.z;
                    let fade = select(1.0, smoothstep(0.0, 1.0, (1.0 - dist / range) * skirt), skirt > 0.0);
                    atten = (angle * fade) / max(d2, 1.0);
                }
                if (kind == 2 && cookie_layer > 0 && lt.right_half_w.w > 0.0 && lt.up_half_h.w > 0.0) {
                    let ndc = vec2<f32>(dot(delta, lt.right_half_w.xyz), dot(delta, lt.up_half_h.xyz))
                        / vec2<f32>(lt.right_half_w.w, lt.up_half_h.w);
                    if (dot(delta, lt.dir_kind.xyz) <= 0.0 || any(abs(ndc) >= vec2<f32>(1.0))) {
                        atten = 0.0;
                    } else {
                        cookie = project_cookie(cookie_layer, ndc);
                    }
                }
            }
        }
        // vfx:1216: lights with zero colour after cookie / falloff are skipped.
        if (atten <= 0.0 || all(cookie == vec3<f32>(0.0))) { continue; }
        // vfx:1223-1261: dynamic shadow-depth lookup for shadowed barn lights (engine local shadow atlas).
        var vis: f32 = 1.0;
        let orig_light_idx = i32(round(lt.weight_pad.z));
        if (orig_light_idx >= 0) {
            vis = sample_local_shadow_atlas(orig_light_idx, world_pos, n);
        }
        let rad = lt.color_shadow.rgb * cookie * (atten * vis * weight);
        if (all(rad == vec3<f32>(0.0))) { continue; }
        // vfx:1274-1288: diffuse += NdotL * rad; specular += F * D * Vis * NdotL * rad, r = max(r, _m11).
        let ndotl = max(0.0, dot(n, light_dir));
        if ((gates & 1) != 0) {
            diffuse_acc = diffuse_acc + vec3<f32>(ndotl) * rad;
        }
        if ((gates & 2) != 0) {
            specular_acc = specular_acc + cables_light_spec(n, v, light_dir, max(r, lt.cone_rough.w), f0) * ndotl * rad;
        }
    }
    return RopeLocalLights(diffuse_acc, specular_acc);
}

// Verbatim copy of map_full.wgsl 3D OBB probe ambient cube (`probe_cube` + `probe_sun`,
// `edge_fade_dists` blend) = official cables D_BAKED_LIGHTING_FROM_PROBE; rope @group(1) = map lighting group.
// 6-direction actor light probes (shared with actor_pbr.wgsl `evaluate_actor_probe`).
struct ProbeBoxGpu {
    axis_row0: vec4<f32>,
    axis_row1: vec4<f32>,
    axis_row2: vec4<f32>,
    extents: vec4<f32>,
    atlas_offset: vec4<f32>,
    dimensions: vec4<f32>,
};

struct ActorProbeUniforms {
    face_size_and_count: vec4<f32>,
    grid_origin_has_grid: vec4<f32>,
    grid_inv_size: vec4<f32>,
    grid_half_texel: vec4<f32>,
};

@group(1) @binding(9) var<uniform> probe_params: ActorProbeUniforms;
@group(1) @binding(10) var<storage, read> probe_boxes: array<ProbeBoxGpu>;
@group(1) @binding(11) var probe_cube: texture_3d<f32>;
@group(1) @binding(12) var probe_sun: texture_3d<f32>;
@group(1) @binding(13) var probe_grid: texture_3d<f32>;
// map_full `probe_sampler` (@binding(14)) is the same slot as `rope_fog_sampler` above.

// One oriented probe box at box-local `q`: RGB irradiance + sun visibility in `.a`.
fn sample_map_probe_box(b: ProbeBoxGpu, box_uv: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
    let size = b.dimensions.xyz;
    let texel = b.atlas_offset.xyz + clamp(box_uv * size, vec3<f32>(0.5), max(size - vec3<f32>(0.5), vec3<f32>(0.5)));
    let n = normalize(vec3<f32>(world_normal.x, -world_normal.z, world_normal.y));
    let face_size = max(probe_params.face_size_and_count.xyz, vec3<f32>(1.0));
    let neg_x = select(0.0, face_size.y, n.x < 0.0);
    let neg_y = select(0.0, face_size.y, n.y < 0.0);
    let neg_z = select(0.0, face_size.y, n.z < 0.0);
    let inv_cube = vec3<f32>(1.0) / (face_size * vec3<f32>(3.0, 2.0, 1.0));
    let cx = textureSampleLevel(probe_cube, rope_fog_sampler, (texel + vec3<f32>(0.0, neg_x, 0.0)) * inv_cube, 0.0).rgb;
    let cy = textureSampleLevel(probe_cube, rope_fog_sampler, (texel + vec3<f32>(face_size.x, neg_y, 0.0)) * inv_cube, 0.0).rgb;
    let cz = textureSampleLevel(probe_cube, rope_fog_sampler, (texel + vec3<f32>(face_size.x * 2.0, neg_z, 0.0)) * inv_cube, 0.0).rgb;
    let sun = textureSampleLevel(probe_sun, rope_fog_sampler, texel / face_size, 0.0).r;
    let irradiance = cx * (n.x * n.x) + cy * (n.y * n.y) + cz * (n.z * n.z);
    return vec4<f32>(max(irradiance, vec3<f32>(0.0)), sun);
}

// `edge_fade_dists` weight at box-local `q` (packed in `extents.w`, `atlas_offset.w`, `dimensions.w`),
// identical to actor_pbr.wgsl `actor_probe_box_fade` and map_render `Volume::fade`.
fn map_probe_box_fade(b: ProbeBoxGpu, q: vec3<f32>) -> f32 {
    let fade = vec3<f32>(b.extents.w, b.atlas_offset.w, b.dimensions.w);
    let inside = max(min(q, vec3<f32>(1.0) - q), vec3<f32>(0.0)) * b.extents.xyz;
    let w = select(min(inside / max(fade, vec3<f32>(1e-6)), vec3<f32>(1.0)), vec3<f32>(1.0), fade <= vec3<f32>(0.0));
    return w.x * w.y * w.z;
}

const MAP_PROBE_MAX_BLEND: u32 = 4u;

// Same volume blend as actor_pbr.wgsl `evaluate_actor_probe`: RGB irradiance + sun visibility in `.a`.
// Overlapping volumes blend in priority order across their `edge_fade_dists`.
fn evaluate_map_actor_probe(world_pos: vec3<f32>, world_normal: vec3<f32>) -> vec4<f32> {
    let box_count = u32(probe_params.face_size_and_count.w + 0.5);
    if (box_count > 0u) {
        let p = vec4<f32>(world_pos.x, -world_pos.z, world_pos.y, 1.0);
        var acc = vec4<f32>(0.0);
        var left: f32 = 1.0;
        var last = vec4<f32>(0.0);
        var holders: u32 = 0u;
        var selected: u32 = 0u;
        var box_uv: vec3<f32> = vec3<f32>(0.5);
        var nearest: f32 = 1e30;
        let max_iter = min(box_count, 512u);
        for (var i: u32 = 0u; i < max_iter; i = i + 1u) {
            let b = probe_boxes[i];
            let q = vec3<f32>(dot(p, b.axis_row0), dot(p, b.axis_row1), dot(p, b.axis_row2));
            let outside_uv = q - clamp(q, vec3<f32>(0.0), vec3<f32>(1.0));
            if (all(outside_uv == vec3<f32>(0.0))) {
                let s = sample_map_probe_box(b, q, world_normal);
                let share = left * map_probe_box_fade(b, q);
                acc = acc + s * share;
                left = left - share;
                last = s;
                holders = holders + 1u;
                if (left <= 0.0 || holders >= MAP_PROBE_MAX_BLEND) {
                    break;
                }
                continue;
            }
            let outside = outside_uv * b.extents.xyz;
            let dist_sq = dot(outside, outside);
            if (holders == 0u && dist_sq < nearest) {
                nearest = dist_sq;
                selected = i;
                box_uv = q;
            }
        }
        if (holders > 0u) {
            return acc + last * left;
        }
        return sample_map_probe_box(probe_boxes[selected], box_uv, world_normal);
    }

    if (probe_params.grid_origin_has_grid.w > 0.5) {
        let src = vec3<f32>(world_pos.x, -world_pos.z, world_pos.y);
        let uvw = (src - probe_params.grid_origin_has_grid.xyz) * probe_params.grid_inv_size.xyz
            + probe_params.grid_half_texel.xyz;
        let g = textureSampleLevel(probe_grid, rope_fog_sampler, clamp(uvw, vec3<f32>(0.0), vec3<f32>(1.0)), 0.0);
        return vec4<f32>(g.rgb * g.rgb * 4.0, g.a);
    }

    return vec4<f32>(0.5, 0.5, 0.5, 1.0);
}

// Line-for-line port of `map_full.wgsl::eval_map_fog`: returns `(scatter, transmittance)`.
fn eval_rope_fog(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec4<f32> {
    let ray = world_pos - eye_pos;
    let world_scale = rope_lighting.grad_fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + rope_lighting.grad_fog_color.w;

    var gradient: f32 = 0.0;
    if (rope_lighting.grad_fog.z > 0.0) {
        let t = clamp(rope_lighting.grad_fog.x + rope_lighting.grad_fog.y * dist, 0.0, 1.0);
        gradient = pow(t, max(rope_lighting.grad_fog.w, 1e-6))
            * sky_fog_height_amount(rope_lighting.grad_fog_height.xyz, altitude)
            * rope_lighting.grad_fog.z;
    }
    var scatter = rope_lighting.grad_fog_color.rgb * gradient;
    var trans = 1.0 - gradient;

    let dist_in = rope_lighting.cube_fog.x + rope_lighting.cube_fog.y * dist;
    if (rope_lighting.cube_fog.w > 0.0 && dist_in > 0.0 && dist > 0.0 && rope_lighting.wet_extra.y > 0.5) {
        let h_amt = sky_fog_height_amount(rope_lighting.cube_fog_height.xyz, altitude);
        if (h_amt > 0.0) {
            let raw_amt = clamp(pow(dist_in, max(rope_lighting.cube_fog.z, 1e-6)), 0.0, 1.0) * h_amt;
            let opac = raw_amt * rope_lighting.cube_fog.w;
            let lod = rope_lighting.cube_fog_intensity.w * clamp(1.0 - raw_amt * rope_lighting.cube_fog_height.w, 0.0, 1.0);
            let cube_dir = normalize(vec3<f32>(
                dot(rope_lighting.fog_cube_r0.xyz, ray),
                dot(rope_lighting.fog_cube_r1.xyz, ray),
                dot(rope_lighting.fog_cube_r2.xyz, ray),
            ));
            let cube_col = textureSampleLevel(rope_fog_cube, rope_fog_sampler, cube_dir, lod).rgb
                * rope_lighting.cube_fog_intensity.rgb;
            scatter = mix(scatter, cube_col, opac);
            trans = trans * (1.0 - opac);
        }
    }
    return vec4<f32>(scatter, trans);
}

struct RopeVertIn {
    @location(0) pos: vec3<f32>,     // chord point along segment
    @location(1) span: vec3<f32>,    // end - start
    @location(2) curve: vec4<f32>,   // x = t (0..1), y = catenary q, z = offset, w = scale
    @location(3) cable: vec4<f32>,   // x = radius_side, y = radius_up, z = sway_amp, w = phase_seed
    @location(4) packed_material: vec4<f32>, // XYZ: 12-bit albedo + 12-bit PBR. W: signed normal/AO word + 1.
};

struct RopeVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) albedo: vec3<f32>,
    @location(1) @interpolate(linear) ribbon: vec2<f32>, // pixel offset and radius
    @location(2) world_tangent: vec3<f32>,
    @location(3) world_center: vec3<f32>,
    @location(4) @interpolate(flat) surface: vec3<f32>, // roughness, reflectance, metalness
    @location(5) @interpolate(flat) normal_ao: vec3<f32>,
};

@vertex
fn vs_rope(in: RopeVertIn) -> RopeVertOut {
    let t = in.curve.x;
    let q = in.curve.y;
    let offset = in.curve.z;
    var p = in.pos;
    var tangent = in.span;
    let horiz = length(in.span.xz);

    if (q > 0.0) {
        let sag = (sinh(q * t) * sinh(offset + q * (t - 1.0)) - t * sinh(q) * sinh(offset)) * (in.curve.w * 2.0);
        p.y = p.y + sag;
        tangent.y = horiz * sinh(offset + q * (t * 2.0 - 1.0));
    }

    let across = select(
        vec3<f32>(1.0, 0.0, 0.0),
        vec3<f32>(-in.span.z, 0.0, in.span.x) / max(horiz, 0.001),
        horiz > 0.001,
    );
    // Horizontal lateral wind sway (`08e0becc:mapAmbientEffects.ts`): project wind onto horizontal `across`.
    let wind_push = across * dot(across, rope.wind_dir_spd.xyz);
    let gust = in.cable.z * clamp(rope.wind_dir_spd.w * 0.025, 0.0, 2.0);
    let sway = gust * (0.60 + sin(rope.eye_time.w * 1.52 + in.cable.w) * 0.40);
    p = p + wind_push * (sway * 4.0 * t * (1.0 - t));
    tangent = tangent + wind_push * (sway * 4.0 * (1.0 - t * 2.0));

    let along = normalize(tangent);
    let view_pos = rope.view * vec4<f32>(p, 1.0);
    var centre = rope.proj * view_pos;
    let mv_along = (rope.view * vec4<f32>(along, 0.0)).xyz;
    let axis = rope.proj * vec4<f32>(mv_along, 0.0);
    let vp_size = max(vec2<f32>(rope.sun_dir_vp_w.w, rope.sun_col_vp_h.w), vec2<f32>(1.0));
    let dir_px = (axis.xy * centre.w - centre.xy * axis.w) * vp_size;
    let perp = vec2<f32>(-dir_px.y, dir_px.x) * inverseSqrt(max(dot(dir_px, dir_px), 1e-10));

    // Elliptical section: support width of the (radius_side, radius_up) ellipse
    // across the silhouette direction, perpendicular to the cable and the view ray.
    let up_axis = normalize(cross(across, along));
    let section_side = cross(along, up_axis);
    let silhouette_axis = cross(along, p - rope.eye_time.xyz);
    let silhouette = silhouette_axis * inverseSqrt(max(dot(silhouette_axis, silhouette_axis), 1e-10));
    let half_w = length(vec2<f32>(in.cable.x * dot(section_side, silhouette), in.cable.y * dot(up_axis, silhouette)));
    let radius_px = half_w * rope.proj[1][1] * 0.5 * vp_size.y / max(centre.w, 0.01);
    let offset_px = (radius_px + 0.5) * sign(in.packed_material.w);
    let ndc_off = perp * (offset_px * 2.0) / vp_size;
    centre.x = centre.x + ndc_off.x * centre.w;
    centre.y = centre.y + ndc_off.y * centre.w;

    var out: RopeVertOut;
    out.clip_pos = centre;
    let packed = vec3<u32>(in.packed_material.xyz);
    let normal_ao = u32(abs(in.packed_material.w)) - 1u;
    out.albedo = vec3<f32>(packed & vec3<u32>(4095u)) / 4095.0;
    out.surface = vec3<f32>(packed >> vec3<u32>(12u)) / 4095.0;
    out.normal_ao = unpack4x8unorm(normal_ao).xyz;
    out.ribbon = vec2<f32>(offset_px, radius_px);
    out.world_tangent = along;
    out.world_center = p;
    return out;
}

@fragment
fn fs_rope(in: RopeVertOut) -> @location(0) vec4<f32> {
    let x = in.ribbon.x;
    let radius = in.ribbon.y;
    let coverage = clamp(radius - x + 0.5, 0.0, 1.0) - clamp(-radius - x + 0.5, 0.0, 1.0);

    let to_eye = rope.eye_time.xyz - in.world_center;
    let v = normalize(to_eye);
    let tangent = normalize(in.world_tangent);
    let side = normalize(cross(v, tangent));
    let front = cross(tangent, side);
    let u = clamp(x / max(radius, 1e-6), -1.0, 1.0);
    let cylinder = side * u + front * sqrt(max(1.0 - u * u, 0.0));
    let normal_rg = in.normal_ao.xy;
    let normal_xy = vec2<f32>(normal_rg.x + normal_rg.y - 256.0 / 255.0, normal_rg.x - normal_rg.y);
    let normal_z = max(1.0 - abs(normal_xy.x) - abs(normal_xy.y), 0.001);
    let n = normalize(tangent * normal_xy.x + cross(tangent, cylinder) * normal_xy.y + cylinder * normal_z);

    // Official cables spec-AA (w9a_cables_vrf.vfx:752): r = max(r, pow(saturate(max(|ddx|^2, |ddy|^2)), 0.333)).
    // The per-view floor `max(r, PerViewLighting._m16.w)` (vfx:974) is a CPU constant with no
    // extracted value; it is NOT substituted with an invented literal.
    let dx = dpdx(front);
    let dy = dpdy(front);
    let variance = clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0);
    let roughness = max(in.surface.x, pow(variance, 0.333));
    if (coverage < 0.002) { discard; }

    let metalness = in.surface.z;
    let ao = in.normal_ao.z;
    let f0 = mix(vec3<f32>(in.surface.y), in.albedo, metalness);
    let diffuse = in.albedo * (1.0 - metalness);
    let l = rope.sun_dir_vp_w.xyz;
    let ndotl = clamp(dot(n, l), 0.0, 1.0);
    let ndotv = clamp(dot(n, v), 0.0, 1.0);
    // Official cables sun gate `if (dot(L, N) * shadow > 0)` (vfx:971); shadow = min(probe sun, CSM) on main-map cables.
    var sun_diffuse = vec3<f32>(0.0);
    var sun_specular = vec3<f32>(0.0);
    // Official cables D_BAKED_LIGHTING_FROM_PROBE (w9a_cables_vrf.vfx 812-990): main-map cables take
    // ambient irradiance + sun visibility from the same probe volume map_full.wgsl uses
    // (`rope.ambient_col.w == 1`). 3D-skybox cables (w == 0) lie outside the main probe volumes and keep
    // the skybox ambient with shadow = 1.
    var ambient_irr = rope.ambient_col.rgb;
    var shadow = 1.0;
    let rope_has_probes = probe_params.face_size_and_count.w > 0.5 || probe_params.grid_origin_has_grid.w > 0.5;
    if (rope.ambient_col.w > 0.5 && rope_has_probes) {
        let probe = evaluate_map_actor_probe(in.world_center, n);
        ambient_irr = probe.rgb;
        shadow = probe.a;
    }
    // Official cables CSM (w9a_cables_vrf.vfx:812-945: cascade loop over PerViewLighting._m18 cascades,
    // distance fade vfx:946 `mix(shadow, 1, saturate(dist * _m24 + _m23))`; vfx:950 particle-shadow min not ported) via shadow_sample.wgsl's
    // `sample_sun_shadow_csm`; combined with baked probe sun visibility exactly like map_full.wgsl
    // (`sun_vis = min(sun_vis, sample_sun_shadow_csm(...))`). 3D-skybox cables (w == 0) skip the CSM.
    if (rope.ambient_col.w > 0.5) {
        shadow = min(shadow, sample_sun_shadow_csm(in.world_center, n, in.clip_pos.xy));
    }
    // Official sun gate (vfx:805 `_8634 = dot(L, Ngeom)`, vfx:971 `if (_8634 * shadow > 0.0)`); the sun colour
    // is pre-multiplied by shadow (vfx:985 `_m17 * shadow`) so diffuse and specular both carry it.
    if (dot(l, cylinder) * shadow > 0.0) {
        let half_sum = l + v;
        let h = half_sum * inverseSqrt(max(dot(half_sum, half_sum), 1e-6));
        let ndoth = clamp(dot(n, h), 0.0, 1.0);
        let alpha = roughness * roughness;
        let a = ndoth * alpha;
        let d = alpha / max(1.0 - ndoth * ndoth + a * a, 1e-6);
        let k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
        let visibility = 0.25 / (mix(ndotl, 1.0, k) * mix(ndotv, 1.0, k));
        // vfx:989: F = F0 + (1 - F0) * pow(max(1e-6, 1 - max(0, dot(L, H))), 5).
        let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(max(1e-6, 1.0 - max(0.0, dot(l, h))), 5.0);
        // vfx:987-988: diffuseAcc += NdotL * sunCol; specularAcc = F * D * Vis * NdotL * sunCol.
        sun_diffuse = rope.sun_col_vp_h.rgb * (ndotl * shadow);
        sun_specular = fresnel * (d * d * visibility) * (ndotl * shadow) * rope.sun_col_vp_h.rgb;
    }

    // Official cables composition (w9a_cables_vrf.vfx:1416-1434):
    //   lut = g_tBRDFLookup((r, sqrt(1 - max(0, dot(N, V)))) * 0.984375 + 0.0078125)            (vfx:1417)
    //   E = mix(lut.x, lut.y, F0); miss = 1 - lut.y; Favg = F0 + (1 - F0) * 0.0476190485
    //   Ems = (E * Favg / (1 - Favg * miss)) * miss                                            (vfx:1418-1421)
    //   color = (diffuseAcc + ambient * (1 - (E + Ems)) * occ) * albedo * (1 - metalness)      (vfx:1423)
    //         + specularAcc * (1 + F0 * (0.125 * ((r + r)^2)^2) * saturate(dot(N, V))) * occ   (vfx:1429)
    //         + env / W * min(lum(ambient) / dot(vec4(N, 1), normSH / W), max(r * _m4.x + _m4.y, 1)) * (E + Ems) * occ (vfx:1434)
    // occ = AO * SSAO (vfx:1422). Main-map cables use the baked probe irradiance as `ambient`; 3D-skybox cables
    // use `rope.ambient_col` (CPU-side `_m5 * vec4(N, 1)`, vfx:756). Gaps (not faked): the per-view `_m4.x/_m4.y`
    // env-normalization cap terms are not extracted, so the cap is evaluated at its literal floor `1.0`;
    // the per-probe tint `_m5` (vfx:1390) and barn-light shadow strength `_m12` (vfx:1261) have no engine field.
    var e_single = vec3<f32>(0.0);
    var e_multi = vec3<f32>(0.0);
    if (rope_lighting.ibl_flags.z > 0.5) {
        let lut_uv = vec2<f32>(roughness, sqrt(1.0 - max(0.0, dot(n, v)))) * 0.984375 + vec2<f32>(0.0078125);
        let lut = textureSampleLevel(rope_brdf_lut, rope_fog_sampler, lut_uv, 0.0).rg;
        e_single = mix(vec3<f32>(lut.x), vec3<f32>(lut.y), f0);
        let miss = 1.0 - lut.y;
        let f_avg = f0 + (vec3<f32>(1.0) - f0) * 0.0476190485;
        e_multi = ((e_single * f_avg) / (vec3<f32>(1.0) - f_avg * miss)) * miss;
    }
    // Clustered local lights (vfx:1013-1300) and the local env-map lobe (vfx:1302-1415, 1434) for main-map
    // cables only: 3D-skybox cables live in skybox space, outside the main map's light / probe volumes.
    var local_diffuse = vec3<f32>(0.0);
    var local_specular = vec3<f32>(0.0);
    var env_specular = vec3<f32>(0.0);
    if (rope.ambient_col.w > 0.5) {
        let local_out = rope_local_lights(in.world_center, n, v, roughness, f0);
        local_diffuse = local_out.diffuse;
        local_specular = local_out.specular;
        let env_ibl = rope_env_ibl(in.world_center, n, v, roughness);
        if (env_ibl.weight > 0.00999999977648258209228515625) {
            let sh = dot(vec4<f32>(n.x, -n.z, n.y, 1.0), env_ibl.norm / vec4<f32>(env_ibl.weight));
            let lum = dot(ambient_irr, vec3<f32>(0.2125000059604644775390625, 0.7153999805450439453125, 0.07209999859333038330078125));
            let env_cap = 1.0;
            let env_scale = select(min(lum / sh, env_cap), env_cap, sh == 0.0);
            env_specular = ((env_ibl.color / vec3<f32>(env_ibl.weight)) * env_scale) * (e_single + e_multi) * ao;
        }
    }
    let ambient = ambient_irr * (vec3<f32>(1.0) - (e_single + e_multi)) * ao;
    let r_sum = roughness + roughness;
    let r_sum_sq = r_sum * r_sum;
    let spec_scale = vec3<f32>(1.0) + f0 * ((0.125 * (r_sum_sq * r_sum_sq)) * clamp(dot(n, v), 0.0, 1.0));
    let lit = (sun_diffuse + local_diffuse + ambient) * diffuse
        + (sun_specular + local_specular) * spec_scale * ao
        + env_specular;

    let fog = eval_rope_fog(in.world_center, rope.eye_time.xyz);
    return vec4<f32>(max(lit * fog.a + fog.rgb, vec3<f32>(0.0)), coverage);
}
