// Persistent world decals based on `968dc392:worldDecals.ts`:
// - HE scorch (`slot 3`): normal alpha (`opacity = 0.65`)
// - Molotov burn (`slot 4`): 2x modulate (`Dst*Src + Src*Dst`), neutral gray 0.5, 34s burn fade
// - Concrete/Wood bullets (`slot 0, 1`): multiply (`Dst*Src`), 6-step crater POM
// - Metal/glass bullets (`slot 2, 6`): alpha-blended crater chips with material-specific rim lighting
// - Blood splatters (`slot 5`): coverage threshold, age-dependent spread and drying, and probe-lit GGX

const BLOOD_HALF_TEXEL: f32 = 0.5 / 256.0;
const BULLET_POM_HALF_TEXEL: f32 = 0.5 / 256.0;
const BULLET_POM_STEPS: i32 = 6;
const MODULATE_NEUTRAL_GRAY_SCALE: f32 = 255.0 / 128.0;
const ALPHA_DISCARD_THRESHOLD: f32 = 1.0 / 255.0;

struct DecalFrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,      // xyz = eye world pos, w = pom_strength (0..1)
    sun_dir: vec4<f32>,      // xyz = normalized sun dir, w = decal_time_sec
    sun_color: vec4<f32>,    // rgb = linear sun color, w = has_blood_normal (0 or 1)
    sky_color: vec4<f32>,    // rgb = linear sky ambient, w = 0
    ground_color: vec4<f32>, // rgb = linear ground ambient, w = 0
    clip_plane: vec4<f32>,   // cutaway clip plane (dot(pos, n) + d < 0 => discard)
    fog_grad: vec4<f32>,     // map gradient fog: -start/span, 1/span, max_opacity, exponent
    fog_height: vec4<f32>,   // height band: end/span, -1/span, exponent, w = world scale
    fog_color: vec4<f32>,    // rgb = linear fog color, w = world origin altitude
};

@group(0) @binding(0) var<uniform> frame: DecalFrameUniforms;
@group(0) @binding(1) var tex_concrete: texture_2d<f32>;
@group(0) @binding(2) var tex_wood: texture_2d<f32>;
@group(0) @binding(3) var tex_metal: texture_2d<f32>;
@group(0) @binding(4) var tex_he_scorch: texture_2d<f32>;
@group(0) @binding(5) var tex_molotov_scorch: texture_2d<f32>;
@group(0) @binding(6) var tex_blood_albedo: texture_2d<f32>;
@group(0) @binding(7) var tex_blood_normal: texture_2d<f32>;
@group(0) @binding(8) var decal_sampler: sampler;

struct DecalVertex {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    // x = slot (0=concrete,1=wood,2=metal,3=he_scorch,4=molo_burn,5=blood,6=glass)
    // y = opacity, z = blood birth_sec, w = blood density or impact/scorch variation
    @location(4) params: vec4<f32>,
    // Blood: (-tangent_up/w, bitangent_up/h, 0.5 + local_z/10, mirror_sign * (tile+1))
    // Burn:  (extinguished_sec, fade_sec, 0, 0) where extinguished_sec < 0 means active
    @location(5) proj_aux: vec4<f32>,
    // Baked 6-face actor probe lighting: rgb = linear irradiance, a = sun visibility (< 0 => hemi fallback)
    @location(6) probe_light: vec4<f32>,
};

struct DecalOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) params: vec4<f32>,
    @location(5) proj_aux: vec4<f32>,
    @location(6) probe_light: vec4<f32>,
};

@vertex
fn vs_main(in: DecalVertex) -> DecalOut {
    var out: DecalOut;
    out.clip_pos = frame.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.normal = in.normal;
    out.tangent = in.tangent;
    out.uv = in.uv;
    out.params = in.params;
    out.proj_aux = in.proj_aux;
    out.probe_light = in.probe_light;
    return out;
}

fn sample_bullet_tex(slot: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    if (slot == 1u) {
        return textureSampleGrad(tex_wood, decal_sampler, uv, dx, dy);
    }
    if (slot == 2u || slot == 6u) {
        return textureSampleGrad(tex_metal, decal_sampler, uv, dx, dy);
    }
    return textureSampleGrad(tex_concrete, decal_sampler, uv, dx, dy);
}

// Source 2 octahedral normal decode (`968dc392:tslCommon.ts::tslOctahedralNormal`).
fn oct_decode_normal(encoded: vec2<f32>) -> vec3<f32> {
    let xy = vec2<f32>(
        encoded.x + encoded.y - 1.00392163,
        encoded.x - encoded.y,
    );
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    return normalize(vec3<f32>(xy, z));
}

struct ImpactProfile {
    depth: f32,
    radius: f32,
    roughness: f32,
    rim: f32,
};

// Surface response for the authored chips. Glass shares the metal chip's alpha mask.
fn impact_profile(slot: u32) -> ImpactProfile {
    switch slot {
        case 1u: { return ImpactProfile(0.72, 0.64, 0.78, 0.08); }
        case 2u: { return ImpactProfile(0.54, 0.56, 0.30, 0.23); }
        case 6u: { return ImpactProfile(0.24, 0.46, 0.16, 0.35); }
        default: { return ImpactProfile(1.0, 0.72, 0.90, 0.14); }
    }
}

// 6-step radial crater POM matching `968dc392:worldDecals.ts::tslBulletCraterPom`.
fn eval_bullet_crater_pom(
    base_uv: vec2<f32>,
    world_pos: vec3<f32>,
    axis_t: vec3<f32>,
    axis_b: vec3<f32>,
    axis_n: vec3<f32>,
    pom_strength: f32,
    crater_radius: f32,
) -> vec3<f32> {
    var out_uv = base_uv;
    var self_shadow: f32 = 1.0;

    if (pom_strength > 0.001) {
        let view_vec = frame.eye_pos.xyz - world_pos;
        let view_dist = length(view_vec);
        let distance_fade = 1.0 - smoothstep(160.0, 420.0, view_dist);
        let strength = clamp(pom_strength, 0.0, 1.0) * distance_fade;

        if (strength > 0.001) {
            let view_dir = view_vec / max(view_dist, 1e-4);
            let view_z = max(abs(dot(view_dir, axis_n)), 0.25);
            // Match `worldDecals.ts:565` where `axisB = -normalize(projectorY)` aligns with UV v-down.
            let view_tangent = vec2<f32>(dot(view_dir, axis_t), dot(view_dir, -axis_b));
            let max_offset = (view_tangent / view_z) * (strength * 0.085);
            let step_uv = max_offset / f32(BULLET_POM_STEPS);
            let step_depth = 1.0 / f32(BULLET_POM_STEPS);

            var cur_uv = base_uv;
            var prev_uv = base_uv;
            var cur_layer: f32 = 0.0;
            var prev_diff: f32 = 0.0;
            var hit_depth: f32 = 0.0;

            for (var step: i32 = 0; step < BULLET_POM_STEPS; step = step + 1) {
                let radial = length((cur_uv - vec2<f32>(0.5)) * 2.0);
                let crater_depth = 1.0 - smoothstep(0.08, crater_radius, radial);
                let diff = cur_layer - crater_depth;
                if (diff >= 0.0) {
                    let denom = max(diff - prev_diff, 1e-5);
                    let weight = clamp(diff / denom, 0.0, 1.0);
                    out_uv = mix(cur_uv, prev_uv, weight);
                    hit_depth = clamp(crater_depth, 0.0, 1.0);
                    break;
                }
                prev_uv = cur_uv;
                prev_diff = diff;
                cur_uv = cur_uv - step_uv;
                cur_layer = cur_layer + step_depth;
                hit_depth = clamp(crater_depth, 0.0, 1.0);
            }

            out_uv = clamp(out_uv, vec2<f32>(BULLET_POM_HALF_TEXEL), vec2<f32>(1.0 - BULLET_POM_HALF_TEXEL));
            self_shadow = mix(1.0, 0.72, hit_depth * strength);
        }
    }

    return vec3<f32>(out_uv, self_shadow);
}

// Map gradient (distance + height) fog: the gradient branch of `map_full.wgsl::eval_map_fog`
// verbatim, fed from the active map's `LightingUniforms.grad_fog*` (CS2 `buildFogUniforms` packing:
// x/y = -start/span, 1/span; z = max_opacity; w = exponent; height band = end/span, -1/span, exp;
// fog_height.w = world scale, fog_color.w = world origin altitude). Returns (in-scatter, transmittance).
// Cubemap fog is not applied here (needs the map's fog cube binding).
fn fog_height_amount(h_band: vec3<f32>, altitude: f32) -> f32 {
    if (h_band.z <= 0.0) { return 1.0; }
    let base = max(h_band.x + h_band.y * altitude, 0.0);
    return clamp(pow(base, max(h_band.z, 1e-6)), 0.0, 1.0);
}

fn eval_map_gradient_fog(world_pos: vec3<f32>, eye_pos: vec3<f32>) -> vec4<f32> {
    let ray = world_pos - eye_pos;
    let world_scale = frame.fog_height.w;
    let dist = length(ray) * world_scale;
    let altitude = world_pos.y * world_scale + frame.fog_color.w;
    var gradient: f32 = 0.0;
    if (frame.fog_grad.z > 0.0) {
        let t = clamp(frame.fog_grad.x + frame.fog_grad.y * dist, 0.0, 1.0);
        gradient = pow(t, max(frame.fog_grad.w, 1e-6))
            * fog_height_amount(frame.fog_height.xyz, altitude)
            * frame.fog_grad.z;
    }
    return vec4<f32>(frame.fog_color.rgb * gradient, 1.0 - gradient);
}

@fragment
fn fs_main(in: DecalOut) -> @location(0) vec4<f32> {
    let fog = eval_map_gradient_fog(in.world_pos, frame.eye_pos.xyz);
    // Sample the chip at the parallax UV with the original footprint for anisotropic filtering.
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    // Respect cutaway clip plane.
    if (dot(in.world_pos, frame.clip_plane.xyz) + frame.clip_plane.w < 0.0) {
        discard;
    }

    let n = normalize(in.normal + vec3<f32>(0.0, 1e-5, 0.0));
    let t = normalize(in.tangent - n * dot(in.tangent, n) + vec3<f32>(1e-5, 0.0, 0.0));
    let b = normalize(cross(n, t));

    let sun_dir = normalize(frame.sun_dir.xyz);
    let slot = u32(in.params.x + 0.5);
    let opacity = clamp(in.params.y, 0.0, 1.0);

    // ── Blood splatter (`968dc392:worldDecals.ts::createBloodDecalMaterial`) ──
    if (slot == 5u) {
        let density = clamp(in.params.w, 0.0, 1.0);
        let base_uv = in.uv;
        let age = max(0.0, frame.sun_dir.w - in.params.z);
        let proj = in.proj_aux;
        let local_x = select(base_uv.x, 1.0 - base_uv.x, proj.w < 0.0);
        let local = vec3<f32>(local_x, base_uv.y, proj.z);
        let tile = u32(abs(proj.w) + 0.5) - 1u;
        let tile_xy = vec2<f32>(f32(tile % 2u), f32(tile / 2u));
        let color_uv = clamp(base_uv, vec2<f32>(BLOOD_HALF_TEXEL), vec2<f32>(1.0 - BLOOD_HALF_TEXEL));
        let ink = textureSample(tex_blood_albedo, decal_sampler, (tile_xy + color_uv) * 0.5);

        let facing = dot(n, frame.eye_pos.xyz - in.world_pos) / 10.0;
        if (facing < 0.0) {
            discard;
        }
        let alpha = ink.a * clamp(facing, 0.0, 1.0);
        if (alpha < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        let a = pow(alpha, mix(1.0, 0.80, density));

        let aging = (age < 10.0) || (opacity < 0.98);
        let weight = clamp(ink.r * alpha, 0.0, 1.0) * (1.0 - length(local - vec3<f32>(0.5)));
        let age_term = select(1.0, clamp(sqrt(age * 0.1), 0.0, 1.0) - 0.5, aging);
        let shift = weight * age_term * -60.0;
        let aged_local = (local + vec3<f32>(proj.x, proj.y, 0.0) * shift - vec3<f32>(0.5))
            * (1.0 + shift * 0.02)
            + vec3<f32>(0.5);
        let normal_uv_x = select(aged_local.x, 1.0 - aged_local.x, proj.w < 0.0);
        let normal_uv = clamp(
            vec2<f32>(normal_uv_x, aged_local.y),
            vec2<f32>(BLOOD_HALF_TEXEL),
            vec2<f32>(1.0 - BLOOD_HALF_TEXEL),
        );
        let sampled_normal = textureSample(tex_blood_normal, decal_sampler, (tile_xy + normal_uv) * 0.5).rgb;
        let has_blood_normal = frame.sun_color.w > 0.5;
        let authored_normal = select(
            vec3<f32>(128.0 / 255.0, 128.0 / 255.0, 0.15),
            sampled_normal,
            has_blood_normal,
        );

        var coverage = pow(clamp((a - 0.86) * 6.25, 0.0, 1.0), 2.0);
        var dried: f32 = 1.0;
        if (aging) {
            let spread = clamp(
                age * (25.0 / 3.0)
                    + (pow(a, 0.2) - 1.0) * 24.0
                    - length(vec2<f32>(0.5) - aged_local.xy) * 2.0,
                0.0,
                1.0,
            );
            let dry_val = smoothstep(0.0, 1.0, clamp((age - 2.0) * 0.125 - a + 1.0, 0.0, 1.0))
                * (1.0 + (1.0 - opacity) * 0.2);
            dried = dry_val;
            let wet = mix(clamp((a - 1.0 + spread) / (spread + 0.01), 0.0, 1.0), a, spread);
            let cov_base = clamp(
                (wet - clamp(dry_val * 0.86, 0.0, 1.0)) / (1.01 - clamp(dry_val * 0.85, 0.0, 1.0)),
                0.0,
                1.0,
            );
            coverage = pow(cov_base, 2.0);
        }
        if (coverage < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }

        let normal_ts = oct_decode_normal(authored_normal.rg);
        let mapped_normal = normalize(t * normal_ts.x + b * normal_ts.y + n * normal_ts.z);
        let shade_n = normalize(mix(n, mapped_normal, clamp((coverage - 0.75) * 4.0, 0.0, 1.0)));
        let wet_edge = density * (1.0 - clamp(dried, 0.0, 1.0))
            * smoothstep(0.05, 0.35, coverage) * (1.0 - smoothstep(0.55, 0.95, coverage));
        let roughness = mix(authored_normal.b * (1.0 - 0.35 * wet_edge), 0.6, dried);

        // Directional probe lighting (or neutral 0.5 fallback matching `08e0becc:worldDecals.ts`).
        let has_probe = in.probe_light.w >= 0.0;
        let probe_rgb = select(vec3<f32>(0.5), in.probe_light.rgb, has_probe);
        let probe_sun = select(1.0, clamp(in.probe_light.w, 0.0, 1.0), has_probe);

        let nl = max(dot(shade_n, sun_dir), 0.0);
        let direct = frame.sun_color.rgb * (nl * probe_sun);
        var specular = vec3<f32>(0.0);
        if (nl > 0.0) {
            let h = normalize(sun_dir + normalize(frame.eye_pos.xyz - in.world_pos - mapped_normal));
            let nh = dot(shade_n, h);
            let lh = max(0.0, dot(sun_dir, h));
            let r2 = roughness * roughness;
            let r4 = r2 * r2;
            let d = nh * nh * (r4 - 1.0) + 1.0;
            let denom = max(1e-6, d * d * lh * lh * (roughness * 4.0 + 2.0));
            specular = direct * (r4 * 0.008 * (1.0 + wet_edge) / denom);
        }

        let pigment = ink.rgb * mix(vec3<f32>(0.70, 0.54, 0.60), vec3<f32>(1.22, 0.90, 0.82), density);
        let lit = pigment * (probe_rgb + direct + vec3<f32>(0.1)) + specular;
        // Output coverage directly as alpha (no edge_fade, no opacity multiplier).
        return vec4<f32>(lit * fog.a + fog.rgb, coverage);
    }

    // ── HE Scorch (`slot 3`, normal alpha) & Molotov Burn (`slot 4`, 2x modulate) ──
    let variant = clamp(in.params.w, 0.0, 1.0);
    let scorch_strength = mix(0.90, 1.10, variant);
    if (slot == 3u) {
        let texel = textureSample(tex_he_scorch, decal_sampler, in.uv);
        let alpha = clamp(opacity * scorch_strength * texel.a, 0.0, 1.0);
        if (alpha < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        return vec4<f32>(texel.rgb * fog.a + fog.rgb, alpha);
    }
    if (slot == 4u) {
        let texel = textureSample(tex_molotov_scorch, decal_sampler, in.uv);
        var fade: f32 = 1.0;
        if (in.proj_aux.x >= 0.0) {
            let fade_sec = max(in.proj_aux.y, 1e-4);
            let since_ext = frame.sun_dir.w - in.proj_aux.x;
            fade = 1.0 - smoothstep(0.0, fade_sec, since_ext);
        }
        let alpha = clamp(opacity * scorch_strength * fade * texel.a, 0.0, 1.0);
        if (alpha < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        // In 2x modulate blending (`src = Dst, dst = Src`), `0.5` leaves dst unchanged.
        // 2x modulate: fog pulls the modulation back toward neutral 0.5 (no-op) with distance.
        return vec4<f32>(mix(vec3<f32>(0.5), mix(vec3<f32>(0.5), texel.rgb, alpha), fog.a), 1.0);
    }

    // ── Bullet holes with 6-step crater POM and a surface-specific rim ──
    let impact = impact_profile(slot);
    let depth = impact.depth * mix(0.84, 1.0, variant);
    let pom_res = eval_bullet_crater_pom(
        in.uv,
        in.world_pos,
        t,
        b,
        n,
        frame.eye_pos.w * depth,
        impact.radius,
    );
    let sample_uv = pom_res.xy;
    let pom_shadow = pom_res.z;
    let ink = sample_bullet_tex(slot, sample_uv, uv_dx, uv_dy);
    let from_center = (sample_uv - vec2<f32>(0.5)) * 2.0;
    let radius = length(from_center);
    let rim_pos = clamp((radius - 0.08) / (impact.radius - 0.08), 0.0, 1.0);
    let rim = 4.0 * rim_pos * (1.0 - rim_pos);
    let radial_dir = from_center / max(radius, 1e-4);
    let rim_n = normalize(n + (-t * radial_dir.x + b * radial_dir.y) * (0.5 * depth * rim));
    let half_dir = normalize(sun_dir + normalize(frame.eye_pos.xyz - in.world_pos));
    let diffuse = max(dot(rim_n, sun_dir), 0.0);
    let sparkle = pow(max(dot(rim_n, half_dir), 0.0), mix(96.0, 8.0, impact.roughness));
    let ambient = mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5);
    let rim_light = impact.rim * rim * (
        impact.roughness * (ambient + frame.sun_color.rgb * diffuse) * 0.3
        + (1.0 - impact.roughness) * frame.sun_color.rgb * diffuse * sparkle
    );

    // Modulated bullet holes (concrete = 0, wood = 1): multiply blend (`src = Dst, dst = Zero`).
    let is_modulated = (slot == 0u) || (slot == 1u);
    if (is_modulated) {
        if (opacity < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        // The projected concrete chip carries albedo + coverage. Retain
        // the wall lightmap and darken the cavity toward its centre.
        if (slot == 0u) {
            let cavity = mix(0.16, 1., smoothstep(0.05, impact.radius, radius));
            let shaded = ink.rgb * (cavity * pom_shadow) + rim_light;
            return vec4f(mix(vec3f(1.), shaded, ink.a * opacity * fog.a), 1.);
        }
        // Wood csgo_decalmodulate authors neutral grey at linear byte 128.
        let modulation = ink.rgb * MODULATE_NEUTRAL_GRAY_SCALE;
        let contrast = abs(modulation - vec3<f32>(1.0));
        let chip = clamp(3.0 * max(max(contrast.r, contrast.g), contrast.b), 0.0, 1.0);
        let modulated_rgb = mix(
            vec3<f32>(1.0),
            modulation * mix(1.0, pom_shadow, chip) + rim_light * chip,
            opacity,
        );
        // Multiply blend: fog pulls the modulation back toward neutral 1.0 (no-op) with distance.
        return vec4<f32>(mix(vec3<f32>(1.0), modulated_rgb, fog.a), 1.0);
    }

    // The glass chip uses the same authored mask with a pale, translucent fracture rim.
    let alpha = clamp(ink.a * opacity, 0.0, 1.0);
    if (alpha < ALPHA_DISCARD_THRESHOLD) {
        discard;
    }
    let glass = slot == 6u;
    let glass_ink = mix(ink.rgb, vec3<f32>(0.62, 0.78, 0.85), 0.68 * rim);
    return vec4<f32>(
        (select(ink.rgb, glass_ink, glass) * pom_shadow + rim_light) * fog.a + fog.rgb,
        select(alpha, alpha * 0.65, glass),
    );
}
