// Ground inferno material, mixed-resolution fire sprites and isolated bloom.
// Both sprite passes sample the current volumetric smoke ray at the card depth.

const LUMA: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);
const RGB_ALPHA_LUMA: vec3<f32> = vec3<f32>(0.299, 0.587, 0.114);

const KIND_MOLOTOV_MAIN: u32 = 0u;
const KIND_MOLOTOV_CENTER: u32 = 1u;
const KIND_MOLOTOV_WARM: u32 = 2u;
const KIND_MOLOTOV_GAS: u32 = 3u;
const KIND_MOLOTOV_OUTLINE: u32 = 4u;
const KIND_INCENDIARY_OUTLINE: u32 = 5u;
const KIND_INCENDIARY_CENTER: u32 = 6u;
const KIND_INCENDIARY_FLAME: u32 = 7u;
const KIND_INCENDIARY_GAS: u32 = 8u;
const KIND_CT_IGNITION_BURST: u32 = 9u;
const KIND_CT_IGNITION_SPRAY: u32 = 10u;
const KIND_SOOT: u32 = 11u;
const KIND_INCENDIARY_SPARKS: u32 = 12u;
const KIND_INCENDIARY_SURFACE: u32 = 13u;
const KIND_CT_IGNITION_SPARKS: u32 = 14u;
const KIND_INCENDIARY_FLAME_SPARKS: u32 = 15u;
const KIND_IMPACT_DEBRIS: u32 = 16u;

@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(3) var linear_clamp: sampler;
@group(0) @binding(4) var linear_repeat: sampler;
@group(0) @binding(5) var smoke_moments: texture_2d<f32>;

// Each motion atlas has a frame table independent of the color atlas.
@group(1) @binding(0) var sprite_tex: texture_2d<f32>;
@group(1) @binding(1) var sprite_flow: texture_2d<f32>;

fn smooth_range(lo: f32, hi: f32, x: f32) -> f32 {
    let denom = hi - lo;
    if (abs(denom) < 1e-6) {
        return select(0.0, 1.0, x >= hi);
    }
    let t = clamp((x - lo) / denom, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

fn srgb_to_linear_ch(c: f32) -> f32 {
    let x = max(c, 0.0);
    if (x <= 0.04045) {
        return x / 12.92;
    }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_ch(c.r),
        srgb_to_linear_ch(c.g),
        srgb_to_linear_ch(c.b),
    );
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let x = max(c, 0.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_ch(c.r),
        linear_to_srgb_ch(c.g),
        linear_to_srgb_ch(c.b),
    );
}

fn linearize_depth(raw_d: f32, z_near: f32, z_far: f32) -> f32 {
    let denom = max(z_far - raw_d * (z_far - z_near), 1e-4);
    return (z_near * z_far) / denom;
}

// ── Exact CS2 Decompiled Color Gradients (`968dc392:groundFireShader.ts`) ──

fn fire_gradient(x: f32, incendiary_flame: bool) -> vec3<f32> {
    let s0 = select(0.064599, 0.330749, incendiary_flame);
    let s1 = select(0.170543, 0.509044, incendiary_flame);
    let s2 = select(0.258398, 0.669251, incendiary_flame);
    let white = select(1.0, 0.97416, incendiary_flame);

    var color = mix(vec3<f32>(0.0), vec3<f32>(128.0, 10.0, 10.0), clamp(x / s0, 0.0, 1.0));
    color = mix(color, vec3<f32>(167.0, 55.0, 46.0), clamp((x - s0) / (s1 - s0), 0.0, 1.0));
    color = mix(color, vec3<f32>(210.0, 92.0, 29.0), clamp((x - s1) / (s2 - s1), 0.0, 1.0));
    color = mix(color, vec3<f32>(210.0, 146.0, 97.0), clamp((x - s2) / (0.839793 - s2), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0, 235.0, 201.0), clamp((x - 0.839793) / (0.945736 - 0.839793), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0, 241.0, 218.0), clamp((x - 0.945736) / (0.953488 - 0.945736), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0), clamp((x - 0.953488) / (white - 0.953488), 0.0, 1.0));
    if (incendiary_flame) {
        color = mix(color, vec3<f32>(9.0, 0.0, 0.0), clamp((x - 0.97416) / (1.0 - 0.97416), 0.0, 1.0));
    }
    return srgb_to_linear(color / 255.0);
}

fn outline_gradient(x: f32, incendiary: bool) -> vec3<f32> {
    if (incendiary) {
        var color = mix(vec3<f32>(0.0), vec3<f32>(0.0, 255.0, 255.0), clamp(x / 0.400517, 0.0, 1.0));
        color = mix(color, vec3<f32>(222.0, 199.0, 109.0), clamp((x - 0.400517) / (0.751938 - 0.400517), 0.0, 1.0));
        color = mix(color, vec3<f32>(255.0, 255.0, 189.0), clamp((x - 0.751938) / (1.0 - 0.751938), 0.0, 1.0));
        return srgb_to_linear(color / 255.0);
    }
    // Molotov perimeter: blackbody only (black -> deep red -> crimson -> orange -> gold -> cream -> white).
    // The authored blue/violet low stops cast isolated violet specks onto the ground in POV (P2-4); the
    // low end now reuses `fire_gradient`'s first blackbody stop (128, 10, 10). Stop positions are unchanged.
    var color = mix(vec3<f32>(0.0), vec3<f32>(128.0, 10.0, 10.0), clamp((x - 0.038760) / (0.395349 - 0.038760), 0.0, 1.0));
    color = mix(color, vec3<f32>(128.0, 10.0, 10.0), clamp((x - 0.395349) / (0.496124 - 0.395349), 0.0, 1.0));
    color = mix(color, vec3<f32>(167.0, 55.0, 46.0), clamp((x - 0.496124) / (0.635659 - 0.496124), 0.0, 1.0));
    color = mix(color, vec3<f32>(210.0, 92.0, 29.0), clamp((x - 0.635659) / (0.702842 - 0.635659), 0.0, 1.0));
    color = mix(color, vec3<f32>(210.0, 146.0, 97.0), clamp((x - 0.702842) / (0.803618 - 0.702842), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0, 235.0, 201.0), clamp((x - 0.803618) / (0.927649 - 0.803618), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0, 241.0, 218.0), clamp((x - 0.927649) / (0.950904 - 0.927649), 0.0, 1.0));
    color = mix(color, vec3<f32>(255.0), clamp((x - 0.950904) / (1.0 - 0.950904), 0.0, 1.0));
    return srgb_to_linear(color / 255.0);
}

fn incendiary_center_gradient(x: f32, low: vec3<f32>) -> vec3<f32> {
    var ramp = mix(vec3<f32>(0.0), low, clamp(x / 0.400517, 0.0, 1.0));
    ramp = mix(ramp, vec3<f32>(222.0, 199.0, 109.0), clamp((x - 0.400517) / (0.751938 - 0.400517), 0.0, 1.0));
    ramp = mix(ramp, vec3<f32>(255.0, 255.0, 189.0), clamp((x - 0.751938) / (1.0 - 0.751938), 0.0, 1.0));
    return srgb_to_linear(ramp / 255.0);
}

// Evaluate each half-resolution ray separately before interpolating. The
// raymarch records entry/exit view depth and actual opacity after holes,
// turbulence and fading. Inside the interval we approximate optical depth
// as linear, as for translucent tracers. Outside, use the exact endpoints.
fn fire_smoke_transmission(full_pixel: vec2f, depth: f32) -> f32 {
    if (frame.depth_params.w < 0.5) {
        return 1.;
    }
    let pixel = full_pixel * 0.5 - 0.5;
    let base = vec2i(floor(pixel));
    let limit = vec2i(textureDimensions(smoke_moments)) - 1;
    let f = fract(pixel);
    var visibility = 0.;
    for (var i = 0; i < 4; i++) {
        let offset = vec2i(i & 1, i >> 1);
        let m = textureLoad(smoke_moments, clamp(base + offset, vec2i(0), limit), 0);
        let fraction = saturate((depth - m.z) / max(m.y - m.z, 0.001));
        let w = select(1. - f, f, offset == vec2i(1));
        let partial = pow(max(1. - m.w, 1e-4), fraction);
        visibility += w.x * w.y * select(partial, 1. - m.w, fraction >= 1.);
    }
    return saturate(visibility);
}

// ── Pass 1: Projected Ground Inferno Field (`inferno_pc_50_ps`) ──

struct FieldOut {
    @builtin(position) clip_pos: vec4<f32>,
};

@vertex
fn vs_field(@builtin(vertex_index) idx: u32) -> FieldOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: FieldOut;
    out.clip_pos = vec4<f32>(positions[idx], 0.0, 1.0);
    return out;
}

@fragment
fn fs_field(in: FieldOut) -> @location(0) vec4<f32> {
    if (frame.depth_params.z < 0.5) {
        discard;
    }
    let dims = vec2<i32>(textureDimensions(scene_depth, 0));
    let pix = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));
    let depth = textureLoad(scene_depth, pix, 0);
    let vp_origin = frame.viewport_rect.xy;
    let vp_size = max(frame.viewport_rect.zw, vec2<f32>(1.0));
    let uv = clamp((in.clip_pos.xy - vp_origin) / vp_size, vec2<f32>(0.0), vec2<f32>(1.0));
    return eval_inferno_at_depth(uv, depth);
}

// ── Pass 2 & 3: CS2 Fire Sprites, Rising Perimeter Outline Trails & Smoke-Occluded Bloom ──

struct FireSpriteVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,  // rgb = linear particle tint, a = particle opacity/intensity
    // x = FireShaderKind
    // y = extra (IncendiaryGas alpha ref)
    // z = cover (0.0 additive core, 0.45 premultiplied alpha-blended outline trails)
    // w = depth_fade_width
    @location(3) params: vec4<f32>,
    @location(4) flow_uv: vec4<f32>,
    @location(5) animation: vec3<f32>,
};

struct FireSpriteOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>,
    @location(4) view_depth: f32,
    @location(5) flow_uv: vec4<f32>,
    @location(6) @interpolate(flat) animation: vec3<f32>,
};

@vertex
fn vs_fire(in: FireSpriteVertex) -> FireSpriteOut {
    var out: FireSpriteOut;
    let clip = frame.view_proj * vec4<f32>(in.pos, 1.0);
    out.clip_pos = clip;
    out.world_pos = in.pos;
    out.uv = in.uv;
    out.color = in.color;
    out.params = in.params;
    out.flow_uv = in.flow_uv;
    out.animation = in.animation;
    out.view_depth = clip.w;
    return out;
}

fn sprite_depth_fade(clip_xy: vec2<f32>, view_depth: f32, fade_width: f32) -> f32 {
    if (frame.depth_params.z < 0.5) {
        return 1.0;
    }
    let dims = vec2<i32>(textureDimensions(scene_depth, 0));
    let pix = clamp(vec2<i32>(clip_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let raw_d = textureLoad(scene_depth, pix, 0);
    if (raw_d >= 1.0) {
        return 1.0;
    }
    let z_near = max(frame.depth_params.x, 0.5);
    let z_far = max(frame.depth_params.y, z_near + 10.0);
    let surface_z = linearize_depth(raw_d, z_near, z_far);
    let gap = surface_z - max(view_depth, z_near);
    // The half-size pass has no depth attachment. Solid debris still
    // needs an opaque depth test when soft intersections are disabled.
    if (fade_width <= 0.05) {
        return select(0., 1., gap >= 0.);
    }
    return smooth_range(0.0, fade_width, gap);
}

fn sample_fire_card(in: FireSpriteOut, kind: u32, bloom: bool) -> vec4<f32> {
    let flow_dx = dpdx(in.flow_uv);
    let flow_dy = dpdy(in.flow_uv);
    let t = in.animation.z;
    var a = in.uv.xy;
    var b = in.uv.zw;
    // spritecard S_MOTION_VECTORS reads signed displacements from G and A.
    // The ground filler sparks have no motion input. The center fire disables
    // it on the effects bloom renderer only.
    let has_motion = kind != KIND_INCENDIARY_SPARKS && !(bloom && kind == KIND_INCENDIARY_CENTER);
    if (has_motion && t > 0.0 && any(in.animation.xy != vec2<f32>(0.0))) {
        let flow_a = textureSampleGrad(sprite_flow, linear_clamp, in.flow_uv.xy, flow_dx.xy, flow_dy.xy).ga;
        let flow_b = textureSampleGrad(sprite_flow, linear_clamp, in.flow_uv.zw, flow_dx.zw, flow_dy.zw).ga;
        a -= (flow_a * 2.0 - 1.0) * in.animation.xy * t;
        b += (flow_b * 2.0 - 1.0) * in.animation.xy * (1.0 - t);
    }
    // spritecard samples the authored mip chain after displacing the UVs.
    let first = textureSample(sprite_tex, linear_clamp, a);
    let dx = dpdx(b);
    let dy = dpdy(b);
    if (t <= 0.0) {
        return first;
    }
    let second = textureSampleGrad(sprite_tex, linear_clamp, b, dx, dy);
    // Even the spark VPCFs with MaxLuminanceBlendingSequence0 run a lerp.
    // The compiled shader tests (flags & 65536) == 1, folded away on D3D11.
    return mix(first, second, t);
}

fn shade_fire_sprite(in: FireSpriteOut, bloom: bool) -> vec4<f32> {
    let kind = u32(in.params.x + 0.5);
    let texel = sample_fire_card(in, kind, bloom);
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let extra = in.params.y;
    // Bloom keeps soot at full cover so it writes `(0, a)` and occludes flame bloom behind it.
    let bloom_cover = select(select(0.0, 0.5, kind == KIND_INCENDIARY_OUTLINE), 1.0, kind == KIND_SOOT);
    let cover = select(in.params.z, bloom_cover, bloom);
    let fade_width = in.params.w;
    let particle_tint = in.color.rgb;
    let particle_alpha = in.color.a;

    // BC6H stores coverage in RGB and samples alpha as 1. A replacement
    // sprite stores its radial mask in alpha, with white RGB even at the edge.
    let rgb_mask = clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0) * texel.a;
    // The color and bloom passes have different footprints. Reproject the
    // fragment to the full-resolution depth image in both passes.
    let clip = frame.view_proj * vec4<f32>(in.world_pos, 1.0);
    let uv = clip.xy / max(clip.w, 1e-5) * vec2<f32>(0.5, -0.5) + 0.5;
    let depth_xy = frame.viewport_rect.xy + uv * frame.viewport_rect.zw;
    let bias = select(0.0, 10.0, kind == KIND_CT_IGNITION_BURST);
    let dfade = sprite_depth_fade(depth_xy, in.view_depth - bias, fade_width);

    var out_col: vec3<f32> = vec3<f32>(0.0);
    var out_str: f32 = 0.0;
    var clamp_weighted: bool = false;

    if (kind == KIND_CT_IGNITION_BURST) {
        let burst_alpha = select(texel.a, dot(texel.rgb, RGB_ALPHA_LUMA) * texel.a, bloom);
        if (burst_alpha <= 0.0) {
            discard;
        }
        if (bloom) {
            let bloom_tint = srgb_to_linear(vec3<f32>(248.0, 135.0, 109.0) / 255.0);
            out_col = texel.rgb * bloom_tint * particle_tint * 3.0;
        } else {
            out_col = texel.rgb * particle_tint * 2.0;
        }
        out_str = burst_alpha * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_CT_IGNITION_SPRAY) {
        // spritecard's RGBA lookups use the sRGB luminance of the preceding
        // layer times its alpha. The second lookup replaces the first in linear light.
        let ramp = dot(linear_to_srgb(texel.rgb * texel.a), LUMA);
        let cold = incendiary_center_gradient(ramp, vec3<f32>(32.0, 203.0, 183.0));
        let warm_ramp = dot(linear_to_srgb(cold * texel.a), LUMA);
        let warm = incendiary_center_gradient(warm_ramp, vec3<f32>(255.0, select(140.0, 76.0, bloom), 0.0));
        let scale = srgb_to_linear(vec3<f32>(163.0 / 255.0));
        out_col = (cold * particle_tint.b + warm * particle_tint.r) * scale * 2.0;
        out_str = select(texel.a, 0.0, bloom && texel.a < extra) * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_IMPACT_DEBRIS) {
        out_col = texel.rgb * particle_tint;
        out_str = select(texel.a, 0.0, bloom) * dfade;
    } else if (kind == KIND_CT_IGNITION_SPARKS) {
        out_col = mix(particle_tint, vec3<f32>(dot(particle_tint, LUMA)), 0.2) * 8.0;
        out_str = texel.r * texel.a * dfade;
    } else if (kind == KIND_MOLOTOV_GAS) {
        let hot = texel.rgb * particle_tint;
        if (bloom) {
            out_col = hot * frame.molotov_radiance.w;
        } else {
            out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), 0.15) * frame.molotov_radiance.z;
        }
        out_str = texel.a * dfade;
    } else if (kind == KIND_MOLOTOV_WARM) {
        let gain = select(frame.molotov_radiance.x, frame.molotov_radiance.y, bloom);
        out_col = texel.rgb * particle_tint * gain;
        out_str = texel.a * dfade;
    } else if (kind == KIND_MOLOTOV_OUTLINE) {
        let tex_alpha = texel.a;
        let ramp = dot(linear_to_srgb(max(texel.rgb * tex_alpha, vec3<f32>(0.0))), LUMA);
        let mapped = texel.rgb * outline_gradient(ramp, false) * particle_tint;
        if (bloom) {
            out_col = mapped * 4.0;
            out_str = tex_alpha * dfade;
        } else {
            out_col = mapped * 6.0;
            out_str = min(1.0, tex_alpha * tex_alpha * 2.0) * dfade;
        }
    } else if (kind == KIND_INCENDIARY_OUTLINE) {
        // The first layer derives alpha from RGB. The RGBA lookup then
        // measures sRGB luminance after applying that layer's alpha.
        let ramp = dot(linear_to_srgb(texel.rgb * rgb_mask), LUMA);
        let tint = outline_gradient(ramp, true) * particle_tint;
        out_col = mix(tint, vec3<f32>(dot(tint, LUMA)), 0.15);
        out_str = rgb_mask * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_FLAME_SPARKS) {
        let cold = srgb_to_linear(vec3<f32>(80.0,143.0,220.0) / 255.0);
        out_col = particle_tint * select(vec3<f32>(12.0), cold * 6.0, bloom);
        let spark = texel.r * texel.a;
        out_str = select(0.0, spark, spark > extra) * dfade;
    } else if (kind == KIND_INCENDIARY_SPARKS) {
        // RALPHA broadcasts the BC4 red channel to both the color and alpha.
        let tint = mix(particle_tint, vec3<f32>(dot(particle_tint, LUMA)), select(0.3, 0.0, bloom));
        out_col = tint * texel.r * 12.0;
        let spark = texel.r * texel.a;
        out_str = select(0.0, spark, spark > extra) * dfade;
    } else if (kind == KIND_INCENDIARY_SURFACE) {
        // The surface gradient layer is disabled. The authored texture
        // carries its own color, with self illumination 3 and overbright 2.
        let hot = texel.rgb * particle_tint;
        out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), 0.15) * 6.0;
        out_str = texel.a * dfade;
    } else if (kind == KIND_INCENDIARY_GAS) {
        let hot = texel.rgb * particle_tint;
        let gain = select(3.0, 4.0, bloom);
        out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), 0.15) * gain;
        out_str = select(0.0, texel.a, texel.a > extra) * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_FLAME) {
        let ramp = dot(linear_to_srgb(max(texel.rgb * rgb_mask, vec3<f32>(0.0))), LUMA);
        let hot = texel.rgb * particle_tint * mix(vec3<f32>(1.0), fire_gradient(ramp, true), 0.5);
        let desat = select(0.3, 0.2, bloom);
        let gain = select(3.0, 2.0, bloom);
        out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), desat) * gain;
        out_str = rgb_mask * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_CENTER) {
        let lum = dot(linear_to_srgb(max(texel.rgb * texel.a, vec3<f32>(0.0))), LUMA);
        let tint = incendiary_center_gradient(lum, vec3<f32>(32.0, 203.0, 183.0));
        let fire = particle_tint * mix(texel.rgb, tint, 0.5);
        let desat = select(0.25, 0.15, bloom);
        out_col = mix(fire, vec3<f32>(dot(fire, LUMA)), desat) * 3.0;
        out_str = rgb_mask * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_SOOT) {
        // Dark carbon soot (`molotov_groundfire_endcap_groundsmoke`): `particle_tint` = profile color
        // x color_fade x m_vecColorScale. Lit exactly like `spritecard_vulkan_50_ps.vcs` vfx:1218:
        // rgb = c * (light * _m0.y + _m0.x + light.w) with light.w = 0 (VS vfx:6453) and light =
        // sun (VS vfx:5884) + ambient (VS vfx:6153). `_m0.y` = m_flDiffuseAmount, `_m0.x` = 1 - it
        // (inferred cbuffer mapping). Premultiplied by alpha via the weighted output below.
        let diffuse = frame.sprite_ambient.w;
        let sprite_light = frame.sprite_sun.xyz + frame.sprite_ambient.xyz;
        let lit = particle_tint * (sprite_light * diffuse + vec3<f32>(1.0 - diffuse));
        out_col = select(lit, vec3<f32>(0.0), bloom);
        out_str = texel.a * dfade;
        clamp_weighted = true;
    } else {
        // KIND_MOLOTOV_MAIN or KIND_MOLOTOV_CENTER
        let is_center = kind == KIND_MOLOTOV_CENTER;
        let lum = dot(linear_to_srgb(max(texel.rgb * texel.a, vec3<f32>(0.0))), LUMA);
        let tint = fire_gradient(lum, false);
        let fire = particle_tint * texel.rgb * mix(vec3<f32>(1.0), tint, 0.5);
        let center_emission = select(3.4, 4.25, bloom);
        let emission = select(0.6, center_emission, is_center);
        out_col = mix(fire, vec3<f32>(dot(fire, LUMA)), 0.1) * emission;
        out_str = texel.a * mix(1.0, texel.a, 0.5) * dfade;
    }

    var weighted = out_str * particle_alpha;
    if (clamp_weighted) {
        weighted = clamp(weighted, 0.0, 1.0);
    }
    weighted *= fire_smoke_transmission(depth_xy, in.view_depth);
    if (weighted <= 0.001) {
        discard;
    }

    return vec4<f32>(out_col * weighted, clamp(weighted * cover, 0.0, 1.0));
}

@fragment
fn fs_fire(in: FireSpriteOut) -> @location(0) vec4<f32> {
    return shade_fire_sprite(in, false);
}

// Reconstruct premultiplied light and coverage together. Drop taps behind
// a foreground edge so the fire in a doorway cannot spill onto its frame.
@fragment
fn fs_fire_upscale(in: FieldOut) -> @location(0) vec4<f32> {
    let full_size = max(frame.viewport_rect.zw, vec2<f32>(1.0));
    let size = ceil(full_size * 0.5);
    let uv = (in.clip_pos.xy - frame.viewport_rect.xy) / full_size;
    let texel = uv * size - 0.5;
    let base = floor(texel);
    let blend = fract(texel);
    let dims = vec2<i32>(textureDimensions(scene_depth, 0));
    let near = max(frame.depth_params.x, 0.5);
    let far = max(frame.depth_params.y, near + 10.0);
    let pixel = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - 1);
    let z = linearize_depth(textureLoad(scene_depth, pixel, 0), near, far);
    var color = vec4<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let d = vec2<f32>(f32(i & 1u), f32(i >> 1u));
        let tap = clamp(base + d, vec2<f32>(0.0), size - 1.0);
        let tap_xy = frame.viewport_rect.xy + (tap + 0.5) * full_size / size;
        let coord = clamp(vec2<i32>(tap_xy), vec2<i32>(0), dims - 1);
        let tap_z = linearize_depth(textureLoad(scene_depth, coord, 0), near, far);
        let spatial = mix(1.0 - blend, blend, d);
        let range = max(8.0, 0.03 * z);
        let visible = select(1.0, 1.0 - smoothstep(range, range * 2.0, tap_z - z), frame.depth_params.z > 0.5);
        let w = spatial.x * spatial.y * visible;
        weight += w;
        color += w * textureLoad(sprite_tex, vec2<i32>(tap), 0);
    }
    return color / max(weight, 1e-4);
}

@fragment
fn fs_fire_bloom(in: FireSpriteOut) -> @location(0) vec4<f32> {
    return shade_fire_sprite(in, true);
}
