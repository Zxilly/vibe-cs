// 2D BC6H Cubemap Sky Backdrop shader.

struct SkyUniforms {
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    intensity: vec4<f32>, // rgb = linear intensity, w = yaw_rad
    sky_fallback: vec4<f32>,
    ground_fallback: vec4<f32>,
    params: vec4<f32>,    // x = has_cube, y = horizon_offset, z = gain, w = shader_rot_rad
};

@group(0) @binding(0) var<uniform> sky: SkyUniforms;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var sky_sampler: sampler;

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
        let col = mix(sky.ground_fallback.rgb, sky.sky_fallback.rgb, pow(t, 0.65));
        return vec4<f32>(col, 1.0);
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
    return vec4<f32>(max(sampled * sky.intensity.rgb * sky.params.z, vec3<f32>(0.0)), 1.0);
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

struct RopeVertIn {
    @location(0) pos: vec3<f32>,     // chord point along segment
    @location(1) span: vec3<f32>,    // end - start
    @location(2) curve: vec4<f32>,   // x = t (0..1), y = catenary q, z = offset, w = scale
    @location(3) cable: vec4<f32>,   // x = radius_side, y = radius_up, z = sway_amp, w = phase_seed
    @location(4) color: vec4<f32>,   // rgb = linear color, a = ribbon_side (-1 or +1)
};

struct RopeVertOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) ribbon_u: f32,
    @location(2) world_tangent: vec3<f32>,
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
    let gust = dot(across, rope.wind_dir_spd.xyz) * in.cable.z * clamp(rope.wind_dir_spd.w * 0.025, 0.0, 2.0);
    let sway = gust * (0.60 + sin(rope.eye_time.w * 1.52 + in.cable.w) * 0.40);
    p = p + across * (sway * 4.0 * t * (1.0 - t));
    tangent = tangent + across * (sway * 4.0 * (1.0 - t * 2.0));

    let along = normalize(tangent + vec3<f32>(1e-5, 0.0, 0.0));
    let view_pos = rope.view * vec4<f32>(p, 1.0);
    var centre = rope.proj * view_pos;
    let mv_along = (rope.view * vec4<f32>(along, 0.0)).xyz;
    let axis = rope.proj * vec4<f32>(mv_along, 0.0);
    let vp_size = max(vec2<f32>(rope.sun_dir_vp_w.w, rope.sun_col_vp_h.w), vec2<f32>(1.0));
    let dir_px = (axis.xy * centre.w - centre.xy * axis.w) * vp_size;
    let perp = vec2<f32>(-dir_px.y, dir_px.x) * inverseSqrt(max(dot(dir_px, dir_px), 1e-10));

    let half_w = max(in.cable.x, in.cable.y);
    let raw_r_px = half_w * rope.proj[1][1] * 0.5 * vp_size.y / max(centre.w, 0.01);
    let radius_px = max(raw_r_px, 0.65);
    let ndc_off = (perp * (radius_px * in.color.a) / vp_size) * 2.0;
    centre.x = centre.x + ndc_off.x * centre.w;
    centre.y = centre.y + ndc_off.y * centre.w;

    var out: RopeVertOut;
    out.clip_pos = centre;
    out.color = in.color.rgb;
    out.ribbon_u = in.color.a;
    out.world_tangent = along;
    return out;
}

@fragment
fn fs_rope(in: RopeVertOut) -> @location(0) vec4<f32> {
    let cyl_x = clamp(in.ribbon_u, -1.0, 1.0);
    let cyl_z = sqrt(max(1.0 - cyl_x * cyl_x, 0.01));
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let side = normalize(cross(in.world_tangent, up) + vec3<f32>(1e-5, 0.0, 0.0));
    let n = normalize(side * cyl_x + up * cyl_z);
    let ndotl = max(dot(n, normalize(rope.sun_dir_vp_w.xyz)), 0.0);
    let lit = in.color * (rope.ambient_col.rgb + rope.sun_col_vp_h.rgb * ndotl * 0.75);
    let edge_aa = clamp(1.0 - smoothstep(0.72, 1.0, abs(in.ribbon_u)), 0.0, 1.0);
    if (edge_aa < 0.002) { discard; }
    return vec4<f32>(max(lit, vec3<f32>(0.0)), edge_aa);
}
