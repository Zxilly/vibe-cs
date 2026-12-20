// ── Instanced 3D Rigid-Body Meshes (Shell Casings, Magazines, Grenades, Breakable Debris) ──

@group(0) @binding(2) var mesh_sampler: sampler;
@group(2) @binding(0) var mesh_color: texture_2d<f32>;
@group(2) @binding(1) var mesh_normal_roughness: texture_2d<f32>;
@group(2) @binding(2) var mesh_occlusion: texture_2d<f32>;

struct MeshVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(8) uv: vec2<f32>,
    @location(9) tangent: vec4<f32>,
};

struct MeshInstance {
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) color: vec4<f32>,
    // x = metalness, y = roughness, z = emissive, w = textured
    @location(7) material: vec4<f32>,
};

struct MeshOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) material: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) tangent: vec4<f32>,
};

@vertex
fn vs_mesh(v: MeshVertex, inst: MeshInstance) -> MeshOut {
    let model = mat4x4<f32>(inst.m0, inst.m1, inst.m2, inst.m3);
    let world_p = (model * vec4<f32>(v.pos, 1.0)).xyz;
    // The bevel normals span axes of unequal scale. The instances are
    // rotation times diagonal scale, so divide each column by its squared length.
    let scale2 = vec3<f32>(dot(inst.m0.xyz, inst.m0.xyz), dot(inst.m1.xyz, inst.m1.xyz),
                           dot(inst.m2.xyz, inst.m2.xyz));
    let world_n = normalize((model * vec4<f32>(v.normal / scale2, 0.0)).xyz);

    var out: MeshOut;
    out.clip_pos = frame.view_proj * vec4<f32>(world_p, 1.0);
    out.world_pos = world_p;
    out.normal = world_n;
    out.color = inst.color;
    out.material = inst.material;
    out.uv = v.uv;
    out.tangent = vec4<f32>((model * vec4<f32>(v.tangent.xyz, 0.)).xyz, v.tangent.w);
    return out;
}

@fragment
fn fs_mesh(in: MeshOut) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let dx = dpdx(n);
    let dy = dpdy(n);
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    var color = in.color.rgb;
    var material_ao = 1.;
    var perceptual_roughness = in.material.y;
    if (in.material.w > 0.5) {
        color = textureSampleGrad(mesh_color, mesh_sampler, in.uv, uv_dx, uv_dy).rgb;
        let nr = textureSampleGrad(mesh_normal_roughness, mesh_sampler, in.uv, uv_dx, uv_dy);
        material_ao = textureSampleGrad(mesh_occlusion, mesh_sampler, in.uv, uv_dx, uv_dy).r;
        perceptual_roughness = nr.b;
        // Same front-face hemi-octahedral normal encoding as actor_pbr.wgsl.
        let t = normalize(in.tangent.xyz - n * dot(in.tangent.xyz, n));
        let b = cross(n, t) * sign(in.tangent.w);
        let xy = vec2<f32>(nr.x + nr.y - 256. / 255., nr.y - nr.x);
        n = normalize(t * xy.x + b * xy.y + n * (1. - abs(xy.x) - abs(xy.y)));
    }
    let to_eye = frame.eye_pos.xyz - in.world_pos;
    let v = normalize(to_eye);
    let l = normalize(frame.sun_dir.xyz);
    let metalness = saturate(in.material.x);
    let variance = saturate(max(dot(dx, dx), dot(dy, dy)));
    let roughness = max(clamp(perceptual_roughness, 0.08, 1.0), pow(variance, 0.333));
    let f0 = mix(vec3<f32>(0.04), color, metalness);
    let diffuse = color * (1.0 - metalness);

    // Ejected brass occupies the same lighting and reflection volumes as cables.
    var probe = vec4<f32>(mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5), 1.0);
    if (probe_params.face_size_and_count.w > 0.5 || probe_params.grid_origin_has_grid.w > 0.5) {
        probe = evaluate_map_actor_probe(in.world_pos, n);
    }
    let csm = sample_sun_shadow_csm(in.world_pos, n, in.clip_pos.xy);
    let visibility = min(probe.a, particle_sun_visibility(csm, length(to_eye), in.clip_pos.xy));
    let sun = frame.sun_color.rgb * (max(dot(n, l), 0.0) * visibility);
    let local_out = prop_local_lights(in.world_pos, n, v, roughness, f0);
    let point = evaluate_dynamic_point_lights_pbr(
        in.world_pos, n, v, roughness, f0, 1.0, 0.0, 0.0, n,
    );
    let brdf = prop_env_brdf(n, v, roughness, f0);
    let environment = prop_reflection(in.world_pos, n, v, roughness, probe.rgb, brdf);
    let indirect = probe.rgb * (vec3<f32>(1.0) - brdf);
    let specular = sun * prop_light_spec(n, v, l, roughness, f0) + local_out.specular + point.specular;
    let occlusion = material_ao * sample_dynamic_ao(in.clip_pos, n) * sample_screen_sao(in.clip_pos.xy);
    let lit = diffuse * (sun + local_out.diffuse + point.diffuse + indirect * occlusion)
        + (specular + environment) * occlusion + color * max(in.material.z, 0.0);
    let fog = eval_prop_fog(in.world_pos, frame.eye_pos.xyz);
    return vec4<f32>(lit * fog.a + fog.rgb, 1.0);
}
