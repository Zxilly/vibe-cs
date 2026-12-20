// Dedicated official Valve `cables` shader port (split out of sky.wgsl in Wave 9B-3).
// Compiled with `prop_lighting.wgsl` and `shadow_sample.wgsl` appended (CSM at @group(3)), exactly like map_full.wgsl.
// Groups: @group(1) = map lighting group, @group(2) = rope uniforms, @group(3) = shadow/SAO group.

// ── Ambient Ropes / Cables (`GpuAmbientRopes`) ───────────────────────────────────────────

struct RopeUniforms {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun_dir_vp_w: vec4<f32>, // xyz = sun dir, w = viewport_width
    sun_col_vp_h: vec4<f32>, // rgb = sun color, w = viewport_height
    ambient_col: vec4<f32>,  // rgb = skybox-cable ambient, w = 1 main-map cable (probe-lit), 0 = 3D skybox
};

@group(2) @binding(0) var<uniform> rope: RopeUniforms;

struct RopeVertIn {
    @location(0) pos: vec3<f32>,     // settled particle centre
    @location(1) tangent: vec3<f32>, // next centre - previous centre
    @location(2) cable: vec2<f32>,   // x = radius_side, y = radius_up
    @location(3) packed_material: vec4<f32>, // XYZ: 12-bit albedo + 12-bit PBR. W: signed normal/AO word + 1.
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
    let p = in.pos;
    let tangent = in.tangent;
    let horiz = length(tangent.xz);

    let across = select(
        vec3<f32>(1.0, 0.0, 0.0),
        vec3<f32>(-tangent.z, 0.0, tangent.x) / max(horiz, 0.001),
        horiz > 0.001,
    );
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
    let silhouette_axis = cross(along, p - rope.eye.xyz);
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
    // Integrate the projected ribbon interval over one pixel. The Source 2
    // shader gets fragment coverage from its submitted cable geometry.
    let coverage = clamp(radius - x + 0.5, 0.0, 1.0) - clamp(-radius - x + 0.5, 0.0, 1.0);

    let to_eye = rope.eye.xyz - in.world_center;
    let v = normalize(to_eye);
    let tangent = normalize(in.world_tangent);
    let side = normalize(cross(v, tangent));
    let front = cross(tangent, side);
    let u = clamp(x / max(radius, 1e-6), -1.0, 1.0);
    let cylinder = side * u + front * sqrt(max(1.0 - u * u, 0.0));
    let normal_rg = in.normal_ao.xy;
    let normal_xy = vec2<f32>(normal_rg.x + normal_rg.y - 256.0 / 255.0, normal_rg.x - normal_rg.y);
    let normal_z = 1.0 - abs(normal_xy.x) - abs(normal_xy.y);
    let n = normalize(tangent * normal_xy.x + cross(tangent, cylinder) * normal_xy.y + cylinder * normal_z);

    // Official cables spec-AA (w9a_cables_vrf.vfx:752): r = max(r, pow(saturate(max(|ddx|^2, |ddy|^2)), 0.333)).
    // The per-view floor `max(r, PerViewLighting._m16.w)` (vfx:974) is a CPU constant with no
    // extracted value; it is NOT substituted with an invented literal.
    let dx = dpdx(cylinder);
    let dy = dpdy(cylinder);
    let variance = clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0);
    let roughness = max(in.surface.x, pow(variance, 0.333));

    let metalness = in.surface.z;
    let ao = in.normal_ao.z;
    let f0 = mix(vec3<f32>(in.surface.y), in.albedo, metalness);
    let diffuse = in.albedo * (1.0 - metalness);
    let l = rope.sun_dir_vp_w.xyz;
    let ndotl = max(0.0, dot(n, l));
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
    // cables PS :946-955: apply distance fade and the particle minimum before baked visibility.
    if (rope.ambient_col.w > 0.5) {
        let csm = sample_sun_shadow_csm(in.world_center, n, in.clip_pos.xy);
        shadow = min(shadow, particle_sun_visibility(csm, length(to_eye), in.clip_pos.xy));
    }
    // Official sun gate (vfx:805 `_8634 = dot(L, Ngeom)`, vfx:971 `if (_8634 * shadow > 0.0)`); the sun colour
    // is pre-multiplied by shadow (vfx:985 `_m17 * shadow`) so diffuse and specular both carry it.
    if (dot(l, cylinder) * shadow > 0.0) {
        sun_diffuse = rope.sun_col_vp_h.rgb * (ndotl * shadow);
        sun_specular = prop_light_spec(n, v, l, roughness, f0) * sun_diffuse;
    }

    // Official cables composition (w9a_cables_vrf.vfx:1416-1434):
    //   lut = g_tBRDFLookup((r, sqrt(1 - max(0, dot(N, V)))) * 0.984375 + 0.0078125)            (vfx:1417)
    //   E = mix(lut.x, lut.y, F0); miss = 1 - lut.y; Favg = F0 + (1 - F0) * 0.0476190485
    //   Ems = (E * Favg / (1 - Favg * miss)) * miss                                            (vfx:1418-1421)
    //   color = (diffuseAcc + ambient * (1 - (E + Ems)) * occ) * albedo * (1 - metalness)      (vfx:1423)
    //         + specularAcc * (1 + F0 * (0.125 * ((r + r)^2)^2) * saturate(dot(N, V))) * occ   (vfx:1429)
    //         + env / W * min(lum(ambient) / dot(vec4(N, 1), normSH / W), max(r * _m4.x + _m4.y, 1)) * (E + Ems) * occ (vfx:1434)
    // occ = AO * SSAO (vfx:1422). Main-map cables use the baked probe irradiance as `ambient`; 3D-skybox cables
    // use `rope.ambient_col` (renderer sky ambient). The per-view cap, probe tint, and barn-light
    // shadow-strength inputs are external to the shader binary.
    let brdf = prop_env_brdf(n, v, roughness, f0);
    // Clustered local lights (vfx:1013-1300) and the local env-map lobe (vfx:1302-1415, 1434) for main-map
    // cables only: 3D-skybox cables live in skybox space, outside the main map's light / probe volumes.
    var local_diffuse = vec3<f32>(0.0);
    var local_specular = vec3<f32>(0.0);
    var env_specular = vec3<f32>(0.0);
    if (rope.ambient_col.w > 0.5) {
        let local_out = prop_local_lights(in.world_center, n, v, roughness, f0);
        local_diffuse = local_out.diffuse;
        local_specular = local_out.specular;
        env_specular = prop_reflection(in.world_center, n, v, roughness, ambient_irr, brdf);
    }
    let occlusion = ao * (sample_dynamic_ao(in.clip_pos, n) * sample_screen_sao(in.clip_pos.xy));
    let ambient = ambient_irr * (vec3<f32>(1.0) - brdf) * occlusion;
    let r_sum = roughness + roughness;
    let r_sum_sq = r_sum * r_sum;
    let spec_scale = vec3<f32>(1.0) + f0 * ((0.125 * (r_sum_sq * r_sum_sq)) * clamp(dot(n, v), 0.0, 1.0));
    let lit = (sun_diffuse + local_diffuse + ambient) * diffuse
        + ((sun_specular + local_specular) * spec_scale + env_specular) * occlusion;

    let fog = eval_prop_fog(in.world_center, rope.eye.xyz);
    return vec4<f32>(lit * fog.a + fog.rgb, coverage);
}
