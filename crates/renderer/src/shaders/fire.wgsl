// Authentic CS2 Molotov & Incendiary Ground Fire Shader (`fire.wgsl`).
//
// Faithful native Vulkan WGSL port of CS2's decompiled `particle_spritecard.frag.slang`,
// `inferno_pc_50_ps`, and smoke-occluded effects bloom (`968dc392:groundFireShader.ts`,
// `utilityEffectShaders.ts`, `fireBloomSmoke.ts`):
// - Pass 1 (`vs_field` / `fs_field`): Depth-reconstructed projected ground inferno field
//   evaluating up to 64 burning flame sites modulated by CS2's 128^3 Worley-Perlin 3D noise.
// - Pass 2 (`vs_fire` / `fs_fire`): Exact CS2 `fire_gradient` & `outline_gradient` blackbody /
//   Molotov blackbody perimeter / Incendiary cyan color ramps with sRGB luminance lookup, per-kind
//   soft depth fade, additive core emission, and premultiplied alpha-blended perimeter trails.
// - Pass 3 (`vs_fire` / `fs_fire_bloom`): Dedicated CS2 fire bloom pass using `molotov_radiance.y`
//   (warm bloom) and `.w` (gas bloom), CT ignition bloom gain `16.0`, and `fireBloomSmoke.ts`
//   volumetric smoke raymarch transmission so fire blooms vibrantly without leaking through smoke.

const INFERNO_MAX_SITES: u32 = 64u;
const MAX_BLOOM_SMOKE_SLOTS: u32 = 8u;
const SMOKE_SPAN: f32 = 640.0;
const SMOKE_SLOT_EDGE: f32 = 34.0;
const SMOKE_OPTICAL_GAIN: f32 = 6.25; // 50.0 / 8.0 (`smokeField.ts::SMOKE_OPTICAL_GAIN`)
const BLOOM_SMOKE_STEP_SIZE: f32 = 10.0; // SMOKE_CELL / 2
const BLOOM_SMOKE_MAX_STEPS: u32 = 113u; // ceil(sqrt(3) * 640 / 10) + 2
// Same core/fringe extinction as the visible smoke raymarch (`smoke_ray.wgsl` fs_main):
// `ext = 0.98 * op^2 * (fringe * 0.15 + core * 0.22)`.
const SMOKE_CORE_EXTINCTION: f32 = 0.22;
const SMOKE_FRINGE_EXTINCTION: f32 = 0.15;
const SMOKE_EXTINCTION_SCALE: f32 = 0.98;
const BLOOM_SMOKE_OPAQUE_DEPTH: f32 = 8.0;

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

struct FireFrameUniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,          // xyz = eye world pos, w = time_sec
    depth_params: vec4<f32>,     // x = z_near, y = z_far, z = soft_depth_enabled, w = has_native_sheets
    viewport_rect: vec4<f32>,    // x = vp_x, y = vp_y, z = vp_w, w = vp_h
    clip_plane: vec4<f32>,       // cutaway clip plane
    molotov_radiance: vec4<f32>, // x = warm_direct, y = warm_bloom, z = gas_direct, w = gas_bloom
    sprite_sun: vec4<f32>,       // xyz = spritecard per-vertex sun (no N.L)
    sprite_ambient: vec4<f32>,   // xyz = spritecard isotropic ambient, w = m_flDiffuseAmount
};

struct BloomSmokeSlotGpu {
    origin_opacity: vec4<f32>,   // xyz = world origin, w = opacity (< 0 => opaque box sentinel)
    aabb_min_slot: vec4<f32>,    // xyz = world AABB min, w = atlas_slot (0..7)
    aabb_max_mix: vec4<f32>,     // xyz = world AABB max, w = field_mix (0..1)
};

struct FireBloomSmokeUniforms {
    counts: vec4<u32>,           // x = smoke_slot_count (0..8), yzw = pad
    slots: array<BloomSmokeSlotGpu, 8>,
};

struct InfernoFieldUniforms {
    sites: array<vec4<f32>, 64>, // xyz = world Y-up site pos, w = birth offset sec
    params: vec4<f32>,           // x = site_count, y = fire_age, z = strength, w = is_incendiary
    tint: vec4<f32>,             // rgb = molten/scorch tint, w = pad
    box_min: vec4<f32>,          // xyz = world AABB min
    box_max: vec4<f32>,          // xyz = world AABB max
};

@group(0) @binding(0) var<uniform> frame: FireFrameUniforms;
@group(0) @binding(1) var scene_depth: texture_depth_2d;
@group(0) @binding(2) var smoke_noise_3d: texture_3d<f32>;
@group(0) @binding(3) var linear_clamp: sampler;
@group(0) @binding(4) var linear_repeat: sampler;
@group(0) @binding(5) var<uniform> bloom_smoke: FireBloomSmokeUniforms;
@group(0) @binding(6) var smoke_voxel_atlas_3d: texture_3d<f32>;

// Group 1 binding 0 for field pass:
@group(1) @binding(0) var<uniform> field_u: InfernoFieldUniforms;

// Group 1 binding 1 for sprite pass (separate pipeline layout):
@group(1) @binding(1) var sprite_tex: texture_2d<f32>;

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

fn incendiary_center_gradient(x: f32) -> vec3<f32> {
    var ramp = mix(vec3<f32>(0.0), vec3<f32>(32.0, 203.0, 183.0), clamp(x / 0.400517, 0.0, 1.0));
    ramp = mix(ramp, vec3<f32>(222.0, 199.0, 109.0), clamp((x - 0.400517) / (0.751938 - 0.400517), 0.0, 1.0));
    ramp = mix(ramp, vec3<f32>(255.0, 255.0, 189.0), clamp((x - 0.751938) / (1.0 - 0.751938), 0.0, 1.0));
    return srgb_to_linear(ramp / 255.0);
}

// ── Smoke-Occluded Fire Bloom Transmission (`968dc392:fireBloomSmoke.ts::tslFireBloomTransmission`) ──

fn eval_fire_bloom_smoke_transmission(world_pos: vec3<f32>) -> f32 {
    let count = min(bloom_smoke.counts.x, MAX_BLOOM_SMOKE_SLOTS);
    if (count == 0u) {
        return 1.0;
    }

    var pass_t: f32 = 1.0;
    let offset = world_pos - frame.eye_pos.xyz;
    let reach = length(offset);
    let ray = offset / max(reach, 1e-6);
    let inv_ray = mix(vec3<f32>(-1.0), vec3<f32>(1.0), step(vec3<f32>(0.0), ray))
        / max(abs(ray), vec3<f32>(1e-8));
    let total_z = SMOKE_SLOT_EDGE * f32(MAX_BLOOM_SMOKE_SLOTS);

    for (var slot: u32 = 0u; slot < MAX_BLOOM_SMOKE_SLOTS; slot = slot + 1u) {
        if (slot >= count || pass_t <= 0.0) {
            break;
        }
        let s = bloom_smoke.slots[slot];
        let a = (s.aabb_min_slot.xyz - frame.eye_pos.xyz) * inv_ray;
        let b = (s.aabb_max_mix.xyz - frame.eye_pos.xyz) * inv_ray;
        let enter = min(a, b);
        let leave = max(a, b);
        let first = max(0.0, max(enter.x, max(enter.y, enter.z)));
        let last = min(reach, min(leave.x, min(leave.y, leave.z)));
        if (last > first) {
            let opacity = s.origin_opacity.w;
            if (opacity < 0.0) {
                pass_t = 0.0;
            } else {
                let span = last - first;
                let steps = ceil(span / BLOOM_SMOKE_STEP_SIZE);
                let step_len = span / max(steps, 1.0);
                var optical_depth: f32 = 0.0;
                var blocked: bool = false;
                let phase = clamp(s.aabb_max_mix.w, 0.0, 1.0);
                let atlas_slot = s.aabb_min_slot.w;

                for (var i: u32 = 0u; i < BLOOM_SMOKE_MAX_STEPS; i = i + 1u) {
                    let fi = f32(i);
                    if (fi >= steps) {
                        break;
                    }
                    let dist = first + (fi + 0.5) * step_len;
                    let p = frame.eye_pos.xyz - s.origin_opacity.xyz + ray * dist;
                    let uvw = vec3<f32>(p.x, -p.z, p.y) / SMOKE_SPAN + vec3<f32>(0.5);
                    let inner_xy = (clamp(uvw.xy, vec2<f32>(0.0), vec2<f32>(1.0)) * 32.0 + 1.0) / SMOKE_SLOT_EDGE;
                    let inner_z = (atlas_slot * SMOKE_SLOT_EDGE + clamp(uvw.z, 0.0, 1.0) * 32.0 + 1.0) / total_z;
                    let history = textureSampleLevel(
                        smoke_voxel_atlas_3d,
                        linear_clamp,
                        vec3<f32>(inner_xy, inner_z),
                        0.0,
                    );
                    let core = mix(history.z, history.w, phase);
                    let expanded = mix(history.x, history.y, phase);
                    let contact = smoothstep(10.0, 40.0, span - (fi + 0.5) * step_len);
                    let density = min(1.0, mix(core, max(core, expanded), contact) * SMOKE_OPTICAL_GAIN);
                    optical_depth = optical_depth + density * step_len * 0.22 * opacity * opacity;
                    if (optical_depth >= BLOOM_SMOKE_OPAQUE_DEPTH) {
                        blocked = true;
                        break;
                    }
                }
                if (blocked) {
                    pass_t = 0.0;
                } else {
                    pass_t = pass_t * exp2(-optical_depth);
                }
            }
        }
    }

    return pass_t;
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
    if (depth >= 0.9999) {
        discard;
    }

    let vp_origin = frame.viewport_rect.xy;
    let vp_size = max(frame.viewport_rect.zw, vec2<f32>(1.0));
    let uv = clamp((in.clip_pos.xy - vp_origin) / vp_size, vec2<f32>(0.0), vec2<f32>(1.0));
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let world_h = frame.inv_view_proj * vec4<f32>(ndc.x, ndc.y, depth, 1.0);
    let receiver = world_h.xyz / world_h.w;

    if (dot(receiver, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }
    if (
        receiver.x < field_u.box_min.x || receiver.y < field_u.box_min.y || receiver.z < field_u.box_min.z ||
        receiver.x > field_u.box_max.x || receiver.y > field_u.box_max.y || receiver.z > field_u.box_max.z
    ) {
        discard;
    }

    let site_count = min(u32(field_u.params.x + 0.5), INFERNO_MAX_SITES);
    let fire_age = field_u.params.y;
    let strength = field_u.params.z;

    var field_alpha: f32 = 0.0;
    for (var i: u32 = 0u; i < site_count; i = i + 1u) {
        let site = field_u.sites[i];
        let raw_delta = receiver - site.xyz;
        let delta = vec3<f32>(raw_delta.x, raw_delta.y * 2.0, raw_delta.z);
        let site_age = fire_age - site.w;
        let dist_to_field = length(delta) - site_age;
        if (dist_to_field >= 100.0) {
            continue;
        }
        let weight = smooth_range(100.0, 50.0, dist_to_field)
            * smooth_range(0.0, 1.0, site_age)
            * smooth_range(6.5, 5.5, site.w);
        field_alpha = max(field_alpha, weight);
    }

    field_alpha = field_alpha * smooth_range(0.0, 0.5, fire_age);
    if (field_alpha > 0.0) {
        let noise_z = receiver.y + smooth_range(7.0, 0.0, fire_age) * 100.0;
        let noise_pos = vec3<f32>(receiver.x, -receiver.z, noise_z);
        let noise = textureSampleLevel(smoke_noise_3d, linear_repeat, noise_pos * 0.007, 0.0).rg;
        field_alpha = clamp((noise.y + field_alpha) * field_alpha, 0.0, 1.0)
            * (0.85 + noise.x * 0.1);
    }
    field_alpha = field_alpha * smooth_range(20.0, 6.0, fire_age);
    if (field_alpha < 0.0001) {
        discard;
    }

    return vec4<f32>(field_u.tint.rgb, field_alpha) * strength;
}

// ── Pass 2 & 3: CS2 Fire Sprites, Rising Perimeter Outline Trails & Smoke-Occluded Bloom ──

struct FireSpriteVertex {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,  // rgb = linear particle tint, a = particle opacity/intensity
    // x = kind code (0..10)
    // y = extra (IncendiaryGas alpha ref)
    // z = cover (0.0 additive core, 0.45 premultiplied alpha-blended outline trails)
    // w = depth_fade_width
    @location(3) params: vec4<f32>,
};

struct FireSpriteOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) params: vec4<f32>,
    @location(4) view_depth: f32,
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
    out.view_depth = clip.w;
    return out;
}

fn sprite_depth_fade(clip_xy: vec2<f32>, view_depth: f32, fade_width: f32) -> f32 {
    if (frame.depth_params.z < 0.5 || fade_width <= 0.05) {
        return 1.0;
    }
    let dims = vec2<i32>(textureDimensions(scene_depth, 0));
    let pix = clamp(vec2<i32>(clip_xy), vec2<i32>(0), dims - vec2<i32>(1));
    let raw_d = textureLoad(scene_depth, pix, 0);
    if (raw_d >= 0.9999) {
        return 1.0;
    }
    let z_near = max(frame.depth_params.x, 0.5);
    let z_far = max(frame.depth_params.y, z_near + 10.0);
    let surface_z = linearize_depth(raw_d, z_near, z_far);
    let gap = surface_z - max(view_depth, z_near);
    return smooth_range(0.0, fade_width, gap);
}

fn shade_fire_sprite(in: FireSpriteOut, bloom: bool) -> vec4<f32> {
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let kind = u32(in.params.x + 0.5);
    let extra = in.params.y;
    // Bloom keeps soot at full cover so it writes `(0, a)` and occludes flame bloom behind it.
    let bloom_cover = select(select(0.0, 0.5, kind == KIND_INCENDIARY_OUTLINE), 1.0, kind == KIND_SOOT);
    let cover = select(in.params.z, bloom_cover, bloom);
    let fade_width = in.params.w;
    let particle_tint = in.color.rgb;
    let particle_alpha = in.color.a;

    let texel = textureSample(sprite_tex, linear_clamp, in.uv);
    var depth_xy = in.clip_pos.xy;
    if (bloom) {
        let clip = frame.view_proj * vec4<f32>(in.world_pos, 1.0);
        if (abs(clip.w) > 1e-5) {
            let ndc = clip.xy / clip.w;
            let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            depth_xy = frame.viewport_rect.xy + uv * frame.viewport_rect.zw;
        }
    }
    let dfade = sprite_depth_fade(depth_xy, in.view_depth, fade_width);

    var out_col: vec3<f32> = vec3<f32>(0.0);
    var out_str: f32 = 0.0;
    var clamp_weighted: bool = false;

    if (kind == KIND_CT_IGNITION_BURST) {
        let burst_alpha = select(texel.a, dot(texel.rgb, RGB_ALPHA_LUMA), bloom);
        if (burst_alpha <= 0.0) {
            discard;
        }
        if (bloom) {
            let bloom_tint = srgb_to_linear(vec3<f32>(248.0, 135.0, 109.0) / 255.0);
            out_col = texel.rgb * bloom_tint * particle_tint * 16.0;
        } else {
            out_col = texel.rgb * particle_tint * 2.0;
        }
        out_str = burst_alpha * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_CT_IGNITION_SPRAY) {
        out_col = texel.rgb * particle_tint * 8.0;
        out_str = texel.a * dfade;
        clamp_weighted = true;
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
        let tex_alpha = clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0);
        let ramp = dot(linear_to_srgb(max(texel.rgb * tex_alpha, vec3<f32>(0.0))), LUMA);
        out_col = outline_gradient(ramp, true) * particle_tint;
        out_str = tex_alpha * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_GAS) {
        let hot = texel.rgb * particle_tint;
        let gain = select(3.0, 4.0, bloom);
        out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), 0.15) * gain;
        out_str = select(0.0, texel.a, texel.a > extra) * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_FLAME) {
        let alpha = clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0);
        let ramp = dot(linear_to_srgb(max(texel.rgb * alpha, vec3<f32>(0.0))), LUMA);
        let hot = texel.rgb * particle_tint * mix(vec3<f32>(1.0), fire_gradient(ramp, true), 0.5);
        let desat = select(0.3, 0.2, bloom);
        let gain = select(3.0, 2.0, bloom);
        out_col = mix(hot, vec3<f32>(dot(hot, LUMA)), desat) * gain;
        out_str = alpha * dfade;
        clamp_weighted = true;
    } else if (kind == KIND_INCENDIARY_CENTER) {
        let lum = dot(linear_to_srgb(max(texel.rgb * texel.a, vec3<f32>(0.0))), LUMA);
        let tint = incendiary_center_gradient(lum);
        let fire = particle_tint * texel.rgb * mix(vec3<f32>(1.0), tint, 0.5);
        let desat = select(0.1, 0.15, bloom);
        out_col = mix(fire, vec3<f32>(dot(fire, LUMA)), desat) * 3.0;
        out_str = clamp(dot(texel.rgb, RGB_ALPHA_LUMA), 0.0, 1.0) * dfade;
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
    if (bloom) {
        weighted = weighted * eval_fire_bloom_smoke_transmission(in.world_pos);
    }
    if (weighted <= 0.001) {
        discard;
    }

    return vec4<f32>(out_col * weighted, clamp(weighted * cover, 0.0, 1.0));
}

@fragment
fn fs_fire(in: FireSpriteOut) -> @location(0) vec4<f32> {
    return shade_fire_sprite(in, false);
}

@fragment
fn fs_fire_bloom(in: FireSpriteOut) -> @location(0) vec4<f32> {
    return shade_fire_sprite(in, true);
}
