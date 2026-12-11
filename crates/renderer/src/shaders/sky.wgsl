// 2D BC6H Cubemap Sky Backdrop shader.

struct SkyUniforms {
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    intensity: vec4<f32>, // rgb = linear intensity, w = yaw_rad
    sky_fallback: vec4<f32>,
    ground_fallback: vec4<f32>,
    params: vec4<f32>,    // x = has_cube, y = horizon_offset, z = gain, w = shader_rot_rad
    grad_fog: vec4<f32>,           // x=-start/span, y=1/span, z=max_opacity, w=exponent
    grad_fog_height: vec4<f32>,    // xyz=[end/span, -1/span, exponent], w=horizon_fog_dist
    grad_fog_color: vec4<f32>,     // rgb=linear color, w=has_fog_cube
    cube_fog: vec4<f32>,           // x=-start/span, y=1/span, z=exponent, w=max_opacity
    cube_fog_height: vec4<f32>,    // xyz=[end/span, -1/span, exponent], w=lod
    cube_fog_intensity: vec4<f32>, // rgb=intensity, w=max_lod
    fog_cube_r0: vec4<f32>,
    fog_cube_r1: vec4<f32>,
    fog_cube_r2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: SkyUniforms;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var sky_sampler: sampler;
@group(0) @binding(3) var fog_cube: texture_cube<f32>;

fn sky_fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

// CS2 backdrop atmospheric fog transfer (`968dc392:tslBuildBackdropMaterialNodes` + `tslMapFogTransfer`):
// evaluates world gradient + cubemap fog at `eye + dir * max(grad.end, cube.end)` so height attenuation
// keeps the upper sky crisp while smoothly blending the true horizon into distant fog.
fn apply_horizon_fog(col: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    let horizon_dist = sky.grad_fog_height.w;
    if (horizon_dist <= 0.0) {
        return col;
    }
    let ray = dir * horizon_dist;
    let dist = horizon_dist;
    let altitude = sky.eye_pos.y + ray.y;

    var gradient: f32 = 0.0;
    if (sky.grad_fog.z > 0.0) {
        let t = clamp(sky.grad_fog.x + sky.grad_fog.y * dist, 0.0, 1.0);
        gradient = pow(t, max(sky.grad_fog.w, 1e-6))
            * sky_fog_height_amount(sky.grad_fog_height.xyz, altitude)
            * sky.grad_fog.z;
    }

    var scatter = sky.grad_fog_color.rgb * gradient;
    var trans = 1.0 - gradient;

    let dist_in = sky.cube_fog.x + sky.cube_fog.y * dist;
    if (sky.cube_fog.w > 0.0 && dist_in > 0.0 && sky.grad_fog_color.w > 0.5) {
        let h_amt = sky_fog_height_amount(sky.cube_fog_height.xyz, altitude);
        if (h_amt > 0.0) {
            let raw_amt = clamp(pow(dist_in, max(sky.cube_fog.z, 1e-6)), 0.0, 1.0) * h_amt;
            let opac = raw_amt * sky.cube_fog.w;
            let lod = sky.cube_fog_intensity.w * clamp(1.0 - raw_amt * sky.cube_fog_height.w, 0.0, 1.0);
            let cube_dir = normalize(vec3<f32>(
                dot(sky.fog_cube_r0.xyz, ray),
                dot(sky.fog_cube_r1.xyz, ray),
                dot(sky.fog_cube_r2.xyz, ray),
            ));
            let cube_col = textureSampleLevel(fog_cube, sky_sampler, cube_dir, lod).rgb * sky.cube_fog_intensity.rgb;
            scatter = mix(scatter, cube_col, opac);
            trans = trans * (1.0 - opac);
        }
    }

    return col * trans + scatter;
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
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
    out.pos = vec4<f32>(p, 0.99999, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let world_far = sky.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let dir = normalize(world_far.xyz / world_far.w - sky.eye_pos.xyz);

    if (sky.params.x < 0.5) {
        let t = clamp(dir.y * 0.5 + 0.5, 0.0, 1.0);
        let col = mix(sky.ground_fallback.rgb, sky.sky_fallback.rgb, t);
        return vec4<f32>(apply_horizon_fog(col, dir), 1.0);
    }

    // Convert Y-up direction to Source Z-up (x, -z, y), apply backdrop yaw around Z-up,
    // then apply shader material rotation and horizon offset on Z.
    let src = vec3<f32>(dir.x, -dir.z, dir.y);
    let yaw = sky.intensity.w;
    let c = cos(yaw);
    let s = sin(yaw);
    let rot = normalize(vec3<f32>(c * src.x + s * src.y, -s * src.x + c * src.y, src.z));
    let sa = sky.params.w;
    let cs = cos(sa);
    let ss = sin(sa);
    let lookup = normalize(vec3<f32>(
        cs * rot.x - ss * rot.y,
        ss * rot.x + cs * rot.y,
        rot.z + sky.params.y,
    ));
    let sampled = textureSampleLevel(sky_cube, sky_sampler, lookup, 0.0).rgb;
    // VRF `core/sky.frag.slang:70-76` (csgo/sky.frag.slang:5 includes it): texel * exp2(brightness + render-only
    // exposure bias) * tint, then ClampToPositive; the sky fog transfer follows like `core/sky.frag.slang:78-93`.
    let lit = max(sampled * sky.intensity.rgb * sky.params.z, vec3<f32>(0.0));
    return vec4<f32>(apply_horizon_fog(lit, dir), 1.0);
}

// ── 3D Skybox Cloud & Beam Effect Layers (`GpuSkyEffects`) ───────────────────────────────

struct SkyEffectUniforms {
    view_proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    eye_time: vec4<f32>,        // xyz = sky camera eye, w = time_sec
    color_tint: vec4<f32>,      // rgb = linear tint, w = color_boost
    scroll_opacity: vec4<f32>,  // xy = color_scroll, z = opacity_scale, w = flags (bit0=additive,1=fog,2=flip_back,3=mask1,4=mask2,5=mask3,6=tint_mask,7=dist_fade,8=depth_feather)
    fresnel_params: vec4<f32>,  // x = min, y = max, z = falloff, w = exponent
    fade_params: vec4<f32>,     // x = min, y = max, z = falloff, w = fade_distance
    mask0_params: vec4<f32>,    // xy = scale, zw = pan_speed
    mask1_params: vec4<f32>,    // xy = scale, zw = pan_speed
    mask2_params: vec4<f32>,    // xy = scale, zw = pan_speed
    feather_vp: vec4<f32>,      // x = feather_dist, y = feather_falloff, z = vp_w, w = vp_h
    fog_grad: vec4<f32>,        // x = -start/span, y = 1/span, z = max_opacity, w = exponent
    fog_color: vec4<f32>,       // rgb = linear fog color, w = world_scale
};

@group(1) @binding(0) var<uniform> fx: SkyEffectUniforms;
@group(1) @binding(1) var fx_color_tex: texture_2d<f32>;
@group(1) @binding(2) var fx_mask0_tex: texture_2d<f32>;
@group(1) @binding(3) var fx_mask1_tex: texture_2d<f32>;
@group(1) @binding(4) var fx_mask2_tex: texture_2d<f32>;
@group(1) @binding(5) var fx_tint_mask_tex: texture_2d<f32>;
@group(1) @binding(6) var fx_depth_tex: texture_2d<f32>;
@group(1) @binding(7) var fx_sampler: sampler;

struct SkyEffectVertIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
};

struct SkyEffectVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tint: vec4<f32>,
    @location(4) clip_zw: vec2<f32>,
};

fn fx_srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

@vertex
fn vs_sky_effect(in: SkyEffectVertIn) -> SkyEffectVertOut {
    var out: SkyEffectVertOut;
    let clip = fx.view_proj * vec4<f32>(in.pos, 1.0);
    out.clip_pos = clip;
    out.world_pos = in.pos;
    out.world_normal = in.normal;
    out.uv = in.uv;
    out.tint = vec4<f32>(fx_srgb_to_linear(in.tint.rgb), in.tint.a);
    out.clip_zw = vec2<f32>(clip.z, clip.w);
    return out;
}

@fragment
fn fs_sky_effect(in: SkyEffectVertOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let flags = u32(fx.scroll_opacity.w + 0.5);
    let t = fx.eye_time.w;

    let color_uv = in.uv + fx.scroll_opacity.xy * t;
    let base_col = textureSample(fx_color_tex, fx_sampler, color_uv);

    var cov: f32 = 1.0;
    if ((flags & 8u) != 0u) {
        cov = cov * textureSample(fx_mask0_tex, fx_sampler, in.uv * fx.mask0_params.xy + fx.mask0_params.zw * t).r;
    }
    if ((flags & 16u) != 0u) {
        cov = cov * textureSample(fx_mask1_tex, fx_sampler, in.uv * fx.mask1_params.xy + fx.mask1_params.zw * t).r;
    }
    if ((flags & 32u) != 0u) {
        cov = cov * textureSample(fx_mask2_tex, fx_sampler, in.uv * fx.mask2_params.xy + fx.mask2_params.zw * t).r;
    }

    let view_ray = fx.eye_time.xyz - in.world_pos;
    let view_dist = length(view_ray);
    let view_dir = view_ray / max(view_dist, 1e-5);
    var n = normalize(in.world_normal + vec3<f32>(0.0, 1e-6, 0.0));
    if ((flags & 4u) != 0u && !front_facing) {
        n = -n;
    }
    let ndotv = clamp(dot(view_dir, n), 0.0, 1.0);
    let angle = clamp(pow(ndotv, max(fx.fresnel_params.w, 1e-4)) * fx.fresnel_params.z, 0.0, 1.0);

    var fade = max(0.0, fx.fade_params.y);
    if ((flags & 128u) != 0u) {
        let fd = clamp(view_dist / max(abs(fx.fade_params.w), 1e-4), 0.0, 1.0);
        fade = max(0.0, mix(fx.fade_params.x, fx.fade_params.y, fd));
    }
    if (fx.fade_params.z > 0.0 && fx.fade_params.z != 1.0) {
        fade = pow(fade, fx.fade_params.z);
    }

    var alpha = base_col.a * in.tint.a * fx.scroll_opacity.z * cov * mix(fx.fresnel_params.x, fx.fresnel_params.y, angle) * fade;

    // Optional soft depth feathering against opaque skybox depth
    if ((flags & 256u) != 0u && fx.feather_vp.x > 0.0) {
        let px = vec2<i32>(in.clip_pos.xy);
        let d_dims = vec2<i32>(textureDimensions(fx_depth_tex, 0));
        let clamped_px = clamp(px, vec2<i32>(0), max(d_dims - vec2<i32>(1), vec2<i32>(0)));
        let scene_d = textureLoad(fx_depth_tex, clamped_px, 0).r;
        if (scene_d < 0.9999) {
            let ndc = vec2<f32>(
                (in.clip_pos.x / max(fx.feather_vp.z, 1.0)) * 2.0 - 1.0,
                1.0 - (in.clip_pos.y / max(fx.feather_vp.w, 1.0)) * 2.0,
            );
            let p_scene = fx.inv_proj * vec4<f32>(ndc, scene_d, 1.0);
            let frag_d = in.clip_zw.x / max(in.clip_zw.y, 1e-6);
            let p_frag = fx.inv_proj * vec4<f32>(ndc, frag_d, 1.0);
            let sep = distance(p_scene.xyz / max(abs(p_scene.w), 1e-6), p_frag.xyz / max(abs(p_frag.w), 1e-6));
            let f_fac = clamp(sep / max(fx.feather_vp.x, 1e-4), 0.0, 1.0);
            alpha = alpha * pow(f_fac, max(fx.feather_vp.y, 1e-4));
        }
    }

    let base_tint = in.tint.rgb * fx.color_tint.rgb;
    var tint = base_tint;
    if ((flags & 64u) != 0u) {
        tint = mix(vec3<f32>(1.0), base_tint, textureSample(fx_tint_mask_tex, fx_sampler, in.uv).r);
    }
    var rad = base_col.rgb * tint * fx.color_tint.w;

    if ((flags & 2u) != 0u && fx.fog_grad.z > 0.0) {
        let fog_t = clamp(fx.fog_grad.x + fx.fog_grad.y * (view_dist * fx.fog_color.w), 0.0, 1.0);
        let fog_amt = pow(fog_t, max(fx.fog_grad.w, 1e-4)) * fx.fog_grad.z;
        if ((flags & 1u) != 0u) {
            alpha = alpha * (1.0 - fog_amt);
        } else {
            rad = rad * (1.0 - fog_amt) + fx.fog_color.rgb * fog_amt;
        }
    }

    return vec4<f32>(max(rad, vec3<f32>(0.0)), clamp(alpha, 0.0, 1.0));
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
    ambient_col: vec4<f32>,  // rgb = hemisphere ambient, w = 0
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
};

@group(1) @binding(0) var<uniform> rope_lighting: RopeLightingFog;
@group(1) @binding(8) var rope_fog_cube: texture_cube<f32>;
@group(1) @binding(14) var rope_fog_sampler: sampler;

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

    // Filter the GGX lobe with the view-facing basis change along the ribbon.
    let dx = dpdx(front);
    let dy = dpdy(front);
    let variance = clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0);
    let roughness = max(max(in.surface.x, pow(variance, 1.0 / 3.0)), 0.045);
    if (coverage < 0.002) { discard; }

    let metalness = in.surface.z;
    let ao = in.normal_ao.z;
    let f0 = mix(vec3<f32>(in.surface.y), in.albedo, metalness);
    let diffuse = in.albedo * (1.0 - metalness);
    let l = rope.sun_dir_vp_w.xyz;
    let ndotl = clamp(dot(n, l), 0.0, 1.0);
    let ndotv = clamp(dot(n, v), 0.0, 1.0);
    var direct = vec3<f32>(0.0);
    if (ndotl > 0.0) {
        let half_sum = l + v;
        let h = half_sum * inverseSqrt(max(dot(half_sum, half_sum), 1e-6));
        let ndoth = clamp(dot(n, h), 0.0, 1.0);
        let alpha = roughness * roughness;
        let a = ndoth * alpha;
        let d = alpha / max(1.0 - ndoth * ndoth + a * a, 1e-6);
        let k = (roughness + 1.0) * (roughness + 1.0) * 0.125;
        let visibility = 0.25 / (mix(ndotl, 1.0, k) * mix(ndotv, 1.0, k));
        let fresnel = mix(f0, vec3<f32>(1.0), pow(1.0 - clamp(dot(v, h), 0.0, 1.0), 5.0));
        direct = rope.sun_col_vp_h.rgb * ndotl * (diffuse + fresnel * (d * d * visibility));
    }

    // The rope pass receives the map's mean sky/ground irradiance.
    let reflected = reflect(-v, n);
    let diffuse_irradiance = rope.ambient_col.rgb * (1.0 + 0.5 * n.y);
    let specular_irradiance = rope.ambient_col.rgb * (1.0 + 0.5 * reflected.y * (1.0 - roughness));
    let env_fresnel = mix(f0, max(f0, vec3<f32>(1.0 - roughness)), pow(1.0 - ndotv, 5.0));
    let specular_ao = clamp(pow(max(ndotv + ao, 1e-4), exp2(-16.0 * roughness - 1.0)) - 1.0 + ao, 0.0, 1.0);
    let lit = direct + diffuse * diffuse_irradiance * ao + env_fresnel * specular_irradiance * specular_ao;

    let fog = eval_rope_fog(in.world_center, rope.eye_time.xyz);
    return vec4<f32>(max(lit * fog.a + fog.rgb, vec3<f32>(0.0)), coverage);
}

// ── Ambient Map Particle Emitters (`GpuAmbientParticles`) ────────────────────────────────
// Exact 1:1 port of `968dc392:mapAmbientEffects.ts` (rain streaks, waterfall foam/spray,
// rising steam/smoke, blowing dust/sand, leaves, sparks, insects, ripples).

const AP_RAIN: i32 = 0;
const AP_RIPPLE: i32 = 1;
const AP_FOAM: i32 = 2;
const AP_SPRAY: i32 = 3;
const AP_STEAM: i32 = 4;
const AP_SMOKE: i32 = 5;
const AP_DUST: i32 = 6;
const AP_SAND: i32 = 7;
const AP_LEAF: i32 = 8;
const AP_SPARK: i32 = 9;
const AP_INSECT: i32 = 10;

struct AmbientParticleUniforms {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    wind_dir_spd: vec4<f32>, // xyz = wind dir (Y-up world), w = wind_speed
    time_pad: vec4<f32>,     // x = seconds
};

struct AmbientParticleInstance {
    source_mode: vec4<f32>,    // xyz = world spawn position (Y-up), w = particle mode (0..10)
    speed_life: vec4<f32>,     // xyz = world initial velocity (Y-up), w = lifetime
    gravity_bounds: vec4<f32>, // xyz = world gravity (Y-up), w = frustum cull envelope
    shape_seed: vec4<f32>,     // x = radius, y = trail_scale, z = trail_max, w = variation
    appearance: vec4<f32>,     // x = growth_start, y = growth_end, z = drag, w = distance_limit
    tint: vec4<f32>,           // rgb = linear color, a = base opacity
    timing_mask: vec4<f32>,    // x = active_fraction, y = mask_layer, z = vis_rad_start, w = vis_rad_end
    control_point: vec4<f32>,  // xyz = visibility control point (Y-up), w = blend_alpha (0=add, 1=alpha)
    visibility: vec4<f32>,     // x = dist_start, y = dist_end, z = alpha_start, w = alpha_end
    emission_noise: vec4<f32>, // x = rate_min, y = rate_max, z = scale, w = offset
};

@group(3) @binding(0) var<uniform> ap_u: AmbientParticleUniforms;
@group(3) @binding(1) var<storage, read> ap_instances: array<AmbientParticleInstance>;
@group(3) @binding(2) var ap_masks: texture_2d_array<f32>;
@group(3) @binding(3) var ap_sampler: sampler;

struct AmbientParticleVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) corner: vec2<f32>,
    @location(1) rgba: vec4<f32>,
    @location(2) phase: f32,
    @location(3) variation: f32,
    @location(4) mask_layer: f32,
    @location(5) blend_alpha: f32,
    @location(6) @interpolate(flat) mode: i32,
};

fn ap_hash(n: f32) -> f32 {
    return fract(sin(n * 127.1) * 43758.5453);
}

fn ap_emission_sample(time: f32) -> f32 {
    let x = floor(time);
    let t = fract(time);
    let smooth_t = t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    return mix(ap_hash(x), ap_hash(x + 1.0), smooth_t);
}

fn ap_triangle_wave(x: f32) -> f32 {
    return 1.0 - abs(fract(x) * 2.0 - 1.0);
}

@vertex
fn vs_ambient_particle(
    @builtin(vertex_index) vert_idx: u32,
    @builtin(instance_index) inst_idx: u32,
) -> AmbientParticleVertOut {
    var quad = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let corner = quad[vert_idx % 6u];
    let inst = ap_instances[inst_idx];
    let mode = i32(round(inst.source_mode.w));

    var out: AmbientParticleVertOut;
    out.clip_pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    out.corner = corner;
    out.rgba = vec4<f32>(0.0);
    out.phase = 0.0;
    out.variation = inst.shape_seed.w;
    out.mask_layer = inst.timing_mask.y;
    out.blend_alpha = inst.control_point.w;
    out.mode = mode;

    var view = ap_u.view * vec4<f32>(inst.source_mode.xyz, 1.0);
    let distance_limit = inst.appearance.w;
    let envelope = inst.gravity_bounds.w;
    let anchor = ap_u.proj * view;
    let proj_diag = abs(vec2<f32>(ap_u.proj[0][0], ap_u.proj[1][1]));
    let proj_shift = abs(ap_u.proj[2].xy);
    let clip_padding = (vec2<f32>(1.0) + proj_diag + proj_shift) * envelope;

    let culled_frustum = (view.z < -distance_limit - envelope)
        || (view.z > envelope)
        || any(abs(anchor.xy) > clip_padding + vec2<f32>(anchor.w));

    if (!culled_frustum) {
        let variation = inst.shape_seed.w;
        let active_fraction = inst.timing_mask.x;
        let life = inst.speed_life.w;
        let clock = ap_u.time_pad.x * active_fraction / life + variation;
        let phase = fract(clock) / active_fraction;
        out.phase = phase;

        var alive = phase < 1.0;
        if (alive && inst.emission_noise.y > 0.0) {
            let birth = (floor(clock) - variation) * life / active_fraction;
            let noise = ap_emission_sample((birth + inst.emission_noise.w) * inst.emission_noise.z);
            let rate = clamp(mix(inst.emission_noise.x, inst.emission_noise.y, noise), 0.0, 1.0);
            if (ap_hash(floor(clock) + variation * 993.0) >= rate) {
                alive = false;
            }
        }

        if (alive) {
            let age = phase * life;
            var angle = variation * 6.2831853;
            let swing = age * (variation * 3.0 + 2.0) + angle;
            let inertia = 1.0 / (1.0 + inst.appearance.z * age);
            let velocity = (inst.speed_life.xyz + inst.gravity_bounds.xyz * age) * inertia;
            var travel = (inst.speed_life.xyz + inst.gravity_bounds.xyz * (age * 0.5)) * (age * inertia);
            var radius = inst.shape_seed.x * mix(inst.appearance.x, inst.appearance.y, phase);
            var distance_fade: f32 = 1.0;

            if (inst.visibility.y > inst.visibility.x) {
                let cp_dist = length((ap_u.view * vec4<f32>(inst.control_point.xyz, 1.0)).xyz);
                let factor = clamp(
                    (cp_dist - inst.visibility.x) / max(inst.visibility.y - inst.visibility.x, 1e-5),
                    0.0,
                    1.0,
                );
                distance_fade = mix(inst.visibility.z, inst.visibility.w, factor);
                radius = radius * mix(inst.timing_mask.z, inst.timing_mask.w, factor);
            }

            var size = vec2<f32>(radius);
            var brightness: f32 = 1.0;
            let streak = (mode == AP_RAIN) || (mode == AP_SPARK && inst.shape_seed.y > 0.0);
            let cloud = (mode == AP_STEAM) || (mode == AP_SMOKE) || (mode == AP_SAND);
            let wind = ap_u.wind_dir_spd.xyz * ap_u.wind_dir_spd.w;

            if (cloud || mode == AP_DUST || mode == AP_LEAF || mode == AP_INSECT) {
                let amplitude = select(select(2.5, 9.0, mode == AP_LEAF), 6.0, cloud);
                let drift = (vec2<f32>(sin(swing), cos(swing * 0.83)) - vec2<f32>(sin(angle), cos(angle * 0.83)))
                    * (amplitude * phase);
                travel.x = travel.x + drift.x;
                travel.z = travel.z + drift.y;
                travel = travel + wind * (age * select(0.10, 0.40, mode == AP_SAND));
                angle = angle + phase * 0.65;
            }
            if (mode == AP_SAND) {
                size = size * vec2<f32>(1.25, 0.50);
            }
            if (mode == AP_LEAF) {
                let flip = cos(swing * 2.4);
                angle = angle + sin(swing) * 1.25;
                size = size * vec2<f32>(0.18 + abs(flip) * 0.82, 1.5);
                brightness = 0.60 + max(0.0, flip) * 0.40;
            } else if (mode == AP_INSECT) {
                travel.y = travel.y + sin(swing * 1.5) * 4.0;
                size.x = size.x * (0.40 + abs(sin(age * 52.0 + angle)) * 0.60);
            } else if (mode == AP_SPRAY) {
                size = size * vec2<f32>(0.72, 1.0);
            }

            let mv_travel = (ap_u.view * vec4<f32>(travel, 0.0)).xyz;
            view.x = view.x + mv_travel.x;
            view.y = view.y + mv_travel.y;
            view.z = view.z + mv_travel.z;

            let fade_in = smoothstep(0.0, select(0.17, 0.04, streak), phase);
            let fade_out = 1.0 - smoothstep(select(0.64, 0.32, cloud), 1.0, phase);
            let dist_out = 1.0 - smoothstep(distance_limit * 0.72, distance_limit, -view.z);
            let opacity = inst.tint.a * distance_fade * fade_in * fade_out * dist_out;

            if (opacity >= 0.0002 && view.z <= -0.02) {
                if (cloud || (mode >= AP_RIPPLE && mode <= AP_SPRAY)) {
                    let screen_radius = select(
                        select(0.24, 0.18, mode == AP_FOAM || mode == AP_SAND),
                        0.16,
                        mode == AP_SPRAY,
                    );
                    let projected_limit = screen_radius * (-view.z) / max(ap_u.proj[1][1], 1e-5);
                    size = size * min(1.0, projected_limit / max(0.001, max(size.x, size.y)));
                }

                if (streak) {
                    let along_raw = (ap_u.view * vec4<f32>(velocity, 0.0)).xy;
                    let speed = length(along_raw);
                    let along = select(vec2<f32>(0.0, -1.0), along_raw / max(speed, 0.001), speed > 0.001);
                    let trail = min(speed * inst.shape_seed.y, inst.shape_seed.z) * 0.5;
                    let offset = along * (corner.y * max(radius, trail))
                        + vec2<f32>(along.y, -along.x) * (corner.x * radius);
                    view.x = view.x + offset.x;
                    view.y = view.y + offset.y;
                } else if (mode == AP_RIPPLE || mode == AP_FOAM) {
                    let flat_off = (ap_u.view * vec4<f32>(corner.x * size.x, 0.0, corner.y * size.y, 0.0)).xyz;
                    view.x = view.x + flat_off.x;
                    view.y = view.y + flat_off.y;
                    view.z = view.z + flat_off.z;
                } else {
                    let c = cos(angle);
                    let s = sin(angle);
                    let scaled = corner * size;
                    view.x = view.x + (c * scaled.x - s * scaled.y);
                    view.y = view.y + (s * scaled.x + c * scaled.y);
                }

                out.rgba = vec4<f32>(inst.tint.rgb * brightness, opacity);
                out.clip_pos = ap_u.proj * view;
            }
        }
    }

    return out;
}

@fragment
fn fs_ambient_particle(in: AmbientParticleVertOut) -> @location(0) vec4<f32> {
    let mode = in.mode;
    let r2 = dot(in.corner, in.corner);
    let oval = max(0.0, 1.0 - r2);
    var falloff = oval * oval;
    var light: f32 = 1.0;

    // Evaluate derivative unconditionally in uniform control flow for WGSL validation.
    let y_abs = abs(in.corner.y);
    let leaf_sdf = abs(in.corner.x - in.corner.y * in.corner.y * 0.27)
        + y_abs * (0.66 + y_abs * 0.32)
        + ap_triangle_wave(in.corner.y * 5.0) * 0.09;
    let leaf_edge = clamp(fwidth(leaf_sdf), 0.02, 0.24);

    if (mode == AP_RAIN) {
        let x = abs(in.corner.x);
        let taper = 1.0 - y_abs;
        falloff = (1.0 - smoothstep(0.29, 1.0, x)) * taper;
        light = light + taper * (1.0 - smoothstep(0.0, 0.37, x)) * 0.46;
    } else if (mode == AP_LEAF) {
        falloff = 1.0 - smoothstep(0.76 - leaf_edge, 0.76 + leaf_edge, leaf_sdf);
        light = light + (1.0 - smoothstep(0.0, 0.13, abs(in.corner.x))) * 0.23;
    } else if (mode == AP_RIPPLE) {
        let wave = abs(r2 - 0.48 - in.phase * 0.15);
        falloff = (1.0 - smoothstep(0.03, 0.23, wave)) * 0.55;
    } else if (mode == AP_STEAM || mode == AP_SMOKE || mode == AP_SAND || mode == AP_FOAM) {
        let p_uv = in.corner + vec2<f32>(in.variation, in.phase * -0.46);
        let low = ap_triangle_wave(p_uv.x * 1.7 + p_uv.y * 1.2 + ap_triangle_wave(p_uv.y * 2.2) * 0.42);
        let high = ap_triangle_wave(p_uv.y * 3.6 - p_uv.x * 3.0 + low * 0.48);
        let density = 0.28 + low * 0.49 + high * 0.23;
        falloff = falloff * (density * density);
        light = light + low * 0.14;
    } else if (mode == AP_SPARK) {
        let core = max(0.0, 1.0 - r2 * 4.0);
        falloff = falloff * 0.30 + core * core * 0.70;
        light = 1.25 + core * 1.45;
    } else if (mode == AP_INSECT) {
        let wing = vec2<f32>((abs(in.corner.x) - 0.44) * 1.75, in.corner.y * 1.55 + abs(in.corner.x) * 0.3);
        falloff = max(falloff * 0.62, max(0.0, 1.0 - dot(wing, wing)) * 0.69);
    } else if (mode == AP_DUST) {
        light = light + ap_triangle_wave(in.phase * 2.0 + in.variation) * 0.34;
    }

    if (in.mask_layer > 0.0) {
        let mask_uv = vec2<f32>(in.corner.x, -in.corner.y) * 0.5 + vec2<f32>(0.5);
        let layer = i32(round(in.mask_layer));
        falloff = falloff * textureSampleLevel(ap_masks, ap_sampler, mask_uv, layer, 0.0).r;
    }

    let alpha = in.rgba.a * falloff;
    return vec4<f32>(in.rgba.rgb * (light * alpha), alpha * in.blend_alpha);
}
