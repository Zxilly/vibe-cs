// Native Source 2 map Uber-Shader for Vibe CS (wgpu / Vulkan + DX12).
// Handles opaque, cutout, blended, additive, multiply, mod2x, height-blend (1/2/3 layers),
// mask-blend, decal overlay, directional lightmaps, baked sun shadows, normal/roughness,
// sky cubemap IBL, dynamic prop transforms, and cutaway clip plane in one unified layout.

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,       // xyz = eye, w = time_sec
    sun_dir: vec4<f32>,       // xyz = toward sun (Y-up), w = has_lightmap
    sun_color: vec4<f32>,     // rgb = linear sun color, w = has_dir_lightmap
    sky_color: vec4<f32>,     // rgb = hemisphere sky, w = has_lm_shadows
    ground_color: vec4<f32>,  // rgb = hemisphere ground, w = has_sky_cube
    clip_plane: vec4<f32>,    // xyz = plane normal, w = plane constant (dot(n,p)+w < 0 => discard)
    exposure: vec4<f32>,      // x = exposure, y = fog_density, z = pom_strength, w = is_sky_pass
};

struct BatchUniforms {
    model: mat4x4<f32>,
    // x: flags bitmask
    //    bit 0 (1): unlit
    //    bit 1 (2): batch_has_lightmap
    //    bit 2 (4): has_normal0
    //    bit 3 (8): has_normal1
    //    bit 4 (16): has_tint_mask
    //    bit 5 (32): has_vertex_light
    //    bit 6 (64): is_water
    //    bit 7 (128): is_decal_multiply
    //    bit 8 (256): height_new_blending
    //    bit 9 (512): is_cutout
    //    bit 10 (1024): is_mod2x_or_mul
    //    bit 11 (2048): is_sky
    // y: blend_kind (0=none, 1=height1, 2=height2, 3=height3, 4=mask, 5=decal)
    // z: alpha_cutoff
    // w: opacity
    params0: vec4<f32>,
    // x: metalness, y: reflectance, z: model_tint_amount, w: mask_channel (0=r,1=g,3=a)
    params1: vec4<f32>,
    // Base UV transform (scale_x, scale_y, offset_x, offset_y)
    uv_xform: vec4<f32>,
    // Affine UV rows for blend layers: u' = dot(row_u.xyz, vec3(uv, 1)), row_u.w = uv_set (1 or 2)
    l0_u: vec4<f32>,
    l0_v: vec4<f32>,
    l1_u: vec4<f32>,
    l1_v: vec4<f32>,
    l2_u: vec4<f32>,
    l2_v: vec4<f32>,
    // Height blend bands: (height_scale, height_zero, softness, mask_with_height)
    hband0: vec4<f32>,
    hband1: vec4<f32>,
    hband2: vec4<f32>,
    // Normal affine rows for layer 0
    n0_u: vec4<f32>,
    n0_v: vec4<f32>,
    // Blend color tint (rgb) + depth lift (w)
    color_tint: vec4<f32>,
    tint1: vec4<f32>,
    tint2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var lm_irradiance: texture_2d<f32>;
@group(0) @binding(2) var lm_directional: texture_2d<f32>;
@group(0) @binding(3) var lm_shadows: texture_2d<f32>;
@group(0) @binding(4) var sky_cube: texture_cube<f32>;
@group(0) @binding(5) var samp_repeat: sampler;
@group(0) @binding(6) var samp_clamp: sampler;

@group(1) @binding(0) var<uniform> batch: BatchUniforms;
@group(1) @binding(1) var tex_base: texture_2d<f32>;
@group(1) @binding(2) var tex_layer1: texture_2d<f32>;
@group(1) @binding(3) var tex_layer2: texture_2d<f32>;
@group(1) @binding(4) var tex_height0: texture_2d<f32>;
@group(1) @binding(5) var tex_height1: texture_2d<f32>;
@group(1) @binding(6) var tex_normal0: texture_2d<f32>;
@group(1) @binding(7) var tex_normal1: texture_2d<f32>;
@group(1) @binding(8) var tex_tint_mask: texture_2d<f32>;

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) lm_uv: vec2<f32>,
    @location(5) tint: vec4<f32>,
    @location(6) vlight: vec4<f32>,
    @location(7) paint: vec4<f32>,
    @location(8) vcolor: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) @interpolate(perspective, centroid) lm_uv: vec2<f32>,
    @location(5) tint: vec4<f32>,
    @location(6) vlight: vec4<f32>,
    @location(7) paint: vec4<f32>,
    @location(8) vcolor: vec4<f32>,
};

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn eval_affine(row_u: vec4<f32>, row_v: vec4<f32>, uv1: vec2<f32>, uv2: vec2<f32>) -> vec2<f32> {
    let src = select(uv1, uv2, row_u.w > 1.5);
    return vec2<f32>(
        dot(row_u.xyz, vec3<f32>(src, 1.0)),
        dot(row_v.xyz, vec3<f32>(src, 1.0)),
    );
}

fn decode_hemi_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let f = rg * 2.0 - 1.0;
    let n_z = 1.0 - abs(f.x) - abs(f.y);
    let xy = f - sign(f) * max(-n_z, 0.0);
    return normalize(vec3<f32>(xy.x, -xy.y, max(n_z, 0.001)));
}

fn perturb_normal(world_pos: vec3<f32>, base_n: vec3<f32>, uv: vec2<f32>, ts_n: vec3<f32>) -> vec3<f32> {
    let dp1 = dpdx(world_pos);
    let dp2 = dpdy(world_pos);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let dp2perp = cross(dp2, base_n);
    let dp1perp = cross(base_n, dp1);
    let t = dp2perp * duv1.x + dp1perp * duv2.x;
    let b = dp2perp * duv1.y + dp1perp * duv2.y;
    let invmax = inverseSqrt(max(dot(t, t), dot(b, b)) + 1e-8);
    let tbn = mat3x3<f32>(t * invmax, b * invmax, base_n);
    return normalize(tbn * ts_n);
}

fn height_blend_weight(h0: f32, h1: f32, paint: f32, band1: vec4<f32>) -> f32 {
    if (paint <= 0.001) {
        return 0.0;
    }
    if (paint >= 0.999) {
        return 1.0;
    }
    let softness = max(band1.z, 0.02);
    let height_bias = (h1 - h0) * band1.x * 0.5;
    let t = clamp((paint + height_bias - 0.5) / softness + 0.5, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    let wp = (batch.model * vec4<f32>(in.pos, 1.0)).xyz;
    var clip = frame.view_proj * vec4<f32>(wp, 1.0);
    if (batch.color_tint.w > 0.0) {
        clip.z = clip.z - batch.color_tint.w * 1e-4 * clip.w;
    }
    out.clip_pos = clip;
    out.world_pos = wp;
    let wn = (batch.model * vec4<f32>(in.normal, 0.0)).xyz;
    out.world_normal = wn;
    out.uv = in.uv * batch.uv_xform.xy + batch.uv_xform.zw;
    out.uv2 = in.uv2;
    out.lm_uv = in.lm_uv;
    out.tint = vec4<f32>(srgb_to_linear(in.tint.rgb), in.tint.a);
    // Vertex probe irradiance is stored as sqrt(irradiance / 4) in RGB, sun visibility in A.
    out.vlight = vec4<f32>(in.vlight.rgb * in.vlight.rgb * 4.0, in.vlight.a);
    out.paint = in.paint;
    out.vcolor = vec4<f32>(srgb_to_linear(in.vcolor.rgb), in.vcolor.a);
    return out;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let flags = u32(batch.params0.x + 0.5);
    let is_sky = (flags & 2048u) != 0u;

    // Cutaway clip plane (only applied to main world, never skybox).
    if (!is_sky && dot(frame.clip_plane.xyz, in.world_pos) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let blend_kind = u32(batch.params0.y + 0.5);
    let unlit = (flags & 1u) != 0u;
    let use_lm = (flags & 2u) != 0u && frame.sun_dir.w > 0.5;
    let has_normal0 = (flags & 4u) != 0u;
    let has_normal1 = (flags & 8u) != 0u;
    let has_tint_mask = (flags & 16u) != 0u;
    let has_vlight = (flags & 32u) != 0u;
    let is_water = (flags & 64u) != 0u;
    let is_decal_mul = (flags & 128u) != 0u;
    let is_cutout = (flags & 512u) != 0u;
    let is_mod2x_or_mul = (flags & 1024u) != 0u;

    // Geometric normal fallback if vertex normal was missing.
    let face_n = normalize(cross(dpdx(in.world_pos), dpdy(in.world_pos)) + vec3<f32>(0.0, 1e-6, 0.0));
    var base_n = select(face_n, normalize(in.world_normal), dot(in.world_normal, in.world_normal) > 0.01);
    if (!front_facing) {
        base_n = -base_n;
    }

    // 1. Sample albedo & blend layers.
    var albedo: vec3<f32>;
    var alpha: f32;
    var roughness: f32 = 0.72;
    var ao: f32 = 1.0;
    var shade_n: vec3<f32> = base_n;

    if (blend_kind == 1u || blend_kind == 2u || blend_kind == 3u) {
        let uv0 = eval_affine(batch.l0_u, batch.l0_v, in.uv, in.uv2);
        let c0 = textureSample(tex_base, samp_repeat, uv0);
        albedo = c0.rgb;
        alpha = c0.a;
        var w1: f32 = 0.0;
        var w2: f32 = 0.0;

        if (blend_kind >= 2u) {
            let uv1 = eval_affine(batch.l1_u, batch.l1_v, in.uv, in.uv2);
            let c1 = textureSample(tex_layer1, samp_repeat, uv1);
            let h0 = textureSample(tex_height0, samp_repeat, uv0).r;
            let h1 = textureSample(tex_height1, samp_repeat, uv1).r;
            w1 = height_blend_weight(h0, h1, in.paint.r, batch.hband1);
            albedo = mix(albedo, c1.rgb, w1);
        }
        if (blend_kind >= 3u) {
            let uv2 = eval_affine(batch.l2_u, batch.l2_v, in.uv, in.uv2);
            let c2 = textureSample(tex_layer2, samp_repeat, uv2);
            w2 = clamp(in.paint.g, 0.0, 1.0);
            albedo = mix(albedo, c2.rgb, w2);
        }

        // Apply vertex color tint on height-blended surfaces.
        let vpaint = batch.color_tint.rgb * mix(vec3<f32>(1.0), in.vcolor.rgb, in.vcolor.a);
        albedo = albedo * mix(vec3<f32>(1.0), vpaint, clamp(batch.params1.z, 0.0, 1.0));

        if (has_normal0) {
            let n0_uv = eval_affine(batch.n0_u, batch.n0_v, in.uv, in.uv2);
            let nr0 = textureSample(tex_normal0, samp_repeat, n0_uv);
            var nr = nr0;
            if (has_normal1 && w1 > 0.01) {
                let uv1 = eval_affine(batch.l1_u, batch.l1_v, in.uv, in.uv2);
                let nr1 = textureSample(tex_normal1, samp_repeat, uv1);
                nr = mix(nr0, nr1, w1);
            }
            let ts_n = decode_hemi_oct_normal(nr.rg);
            shade_n = perturb_normal(in.world_pos, base_n, n0_uv, ts_n);
            roughness = clamp(nr.b, 0.06, 0.98);
        }
    } else if (blend_kind == 4u) {
        let uv0 = eval_affine(batch.l0_u, batch.l0_v, in.uv, in.uv2);
        let uv1 = eval_affine(batch.l1_u, batch.l1_v, in.uv, in.uv2);
        let c0 = textureSample(tex_base, samp_repeat, uv0) * vec4<f32>(batch.tint1.rgb, 1.0);
        let c1 = textureSample(tex_layer1, samp_repeat, uv1) * vec4<f32>(batch.tint2.rgb, 1.0);
        let w = clamp(in.paint.r, 0.0, 1.0);
        albedo = mix(c0.rgb, c1.rgb, w);
        alpha = mix(c0.a, c1.a, w);
    } else if (blend_kind == 5u) {
        let c0 = textureSample(tex_base, samp_repeat, in.uv);
        let cd = textureSample(tex_layer1, samp_repeat, in.uv2);
        if (is_decal_mul) {
            albedo = c0.rgb * mix(vec3<f32>(1.0), cd.rgb, cd.a);
        } else {
            albedo = mix(c0.rgb, cd.rgb, cd.a);
        }
        alpha = c0.a;
    } else {
        let c0 = textureSample(tex_base, samp_repeat, in.uv);
        albedo = c0.rgb;
        alpha = c0.a;
        if (has_normal0) {
            let n0_uv = eval_affine(batch.n0_u, batch.n0_v, in.uv, in.uv2);
            let nr0 = textureSample(tex_normal0, samp_repeat, n0_uv);
            let ts_n = decode_hemi_oct_normal(nr0.rg);
            shade_n = perturb_normal(in.world_pos, base_n, n0_uv, ts_n);
            roughness = clamp(nr0.b, 0.06, 0.98);
        }
    }

    // Apply tint mask & vertex tint (except height-blend which handles tint per-layer).
    if (blend_kind == 0u || blend_kind == 4u || blend_kind == 5u) {
        var mask_factor: f32 = 1.0;
        if (has_tint_mask) {
            mask_factor = textureSample(tex_tint_mask, samp_repeat, in.uv).r;
        }
        albedo = albedo * mix(vec3<f32>(1.0), in.tint.rgb, mask_factor);
    }

    alpha = alpha * in.tint.a * batch.params0.w;
    if (is_cutout && alpha < batch.params0.z) {
        discard;
    }

    // Multiply / mod2x / unlit early out.
    if (is_mod2x_or_mul) {
        return vec4<f32>(albedo, alpha);
    }
    if (unlit) {
        return vec4<f32>(albedo, alpha);
    }

    // Simple water tint & specular sheen.
    if (is_water) {
        let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
        let fresnel = pow(1.0 - max(dot(shade_n, view_dir), 0.0), 4.0);
        let refl_dir = reflect(-view_dir, shade_n);
        var env_col = mix(frame.ground_color.rgb, frame.sky_color.rgb, clamp(refl_dir.y * 0.5 + 0.5, 0.0, 1.0));
        if (frame.ground_color.w > 0.5) {
            env_col = textureSampleLevel(sky_cube, samp_clamp, refl_dir, 1.0).rgb;
        }
        let water_col = mix(albedo * vec3<f32>(0.18, 0.30, 0.35), env_col, clamp(0.25 + 0.7 * fresnel, 0.0, 0.95));
        return vec4<f32>(water_col, max(alpha, 0.78));
    }

    // 2. Source 2 lighting: baked lightmap + directional basis + sun + subtle IBL specular.
    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let sun_dir = normalize(frame.sun_dir.xyz);
    let ndotl = max(dot(shade_n, sun_dir), 0.0);
    let ndotv = max(dot(shade_n, view_dir), 0.001);

    var diffuse_light: vec3<f32>;
    var sun_vis: f32 = 1.0;

    if (use_lm) {
        let lm_irr = textureSample(lm_irradiance, samp_clamp, in.lm_uv).rgb;
        var irr = lm_irr;
        if (frame.sun_color.w > 0.5) {
            let lm_dir = textureSample(lm_directional, samp_clamp, in.lm_uv);
            let dir_vec = normalize(lm_dir.xyz * 2.0 - 1.0 + vec3<f32>(0.0, 0.0, 1e-4));
            let dir_factor = clamp(dot(shade_n, dir_vec) * 0.5 + 0.65, 0.45, 1.25);
            irr = irr * mix(1.0, dir_factor, lm_dir.a);
        }
        // Fallback to vertex probe irradiance where baked lightmap is black/unmapped.
        let lm_luma = dot(lm_irr, vec3<f32>(0.299, 0.587, 0.114));
        if (lm_luma < 0.002 && has_vlight) {
            irr = max(irr, in.vlight.rgb);
        }
        if (frame.sky_color.w > 0.5) {
            // Source 2 baked shadow map stores 1.0 where shadowed.
            sun_vis = 1.0 - textureSample(lm_shadows, samp_clamp, in.lm_uv).r;
        }
        diffuse_light = irr + frame.sun_color.rgb * (ndotl * sun_vis * 0.45);
    } else if (has_vlight) {
        sun_vis = in.vlight.a;
        diffuse_light = in.vlight.rgb + frame.sun_color.rgb * (ndotl * sun_vis * 0.55);
    } else {
        let hemi = mix(frame.ground_color.rgb, frame.sky_color.rgb, shade_n.y * 0.5 + 0.5);
        diffuse_light = hemi * 0.7 + frame.sun_color.rgb * (ndotl * 0.65);
    }

    // GGX-like sun & sky specular response.
    let metalness = clamp(batch.params1.x, 0.0, 1.0);
    let f0 = mix(vec3<f32>(batch.params1.y), albedo, metalness);
    let half_vec = normalize(sun_dir + view_dir);
    let ndoth = max(dot(shade_n, half_vec), 0.0);
    let a = roughness * roughness;
    let a2 = max(a * a, 1e-4);
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let spec_d = a2 / (3.14159265 * denom * denom);
    let fresnel = f0 + (vec3<f32>(1.0) - f0) * pow(1.0 - ndotv, 5.0);
    let sun_spec = frame.sun_color.rgb * (spec_d * 0.22 * ndotl * sun_vis) * fresnel;

    let refl_dir = reflect(-view_dir, shade_n);
    var env_spec = mix(frame.ground_color.rgb, frame.sky_color.rgb, clamp(refl_dir.y * 0.5 + 0.5, 0.0, 1.0));
    if (frame.ground_color.w > 0.5) {
        env_spec = textureSampleLevel(sky_cube, samp_clamp, refl_dir, roughness * 5.0).rgb;
    }
    let ibl_spec = env_spec * fresnel * (1.0 - roughness * 0.85) * 0.35;

    let kd = (1.0 - metalness) * ao;
    let color = albedo * kd * diffuse_light + sun_spec + ibl_spec;
    return vec4<f32>(max(color, vec3<f32>(0.0)), alpha);
}
