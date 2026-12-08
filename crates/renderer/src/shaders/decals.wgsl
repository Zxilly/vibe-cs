// Persistent World Decals shader — 1:1 port of `968dc392:worldDecals.ts`:
// - Scorch & Molotov burn (`slot 3, 4`): 2x modulate (`Dst*Src + Src*Dst`), neutral gray 0.5, 34s burn fade
// - Concrete/Wood/Dirt bullets (`slot 0, 1, 7`): multiply (`Dst*Src`), 6-step crater POM, neutral gray 128/255
// - Metal/Glass bullets (`slot 2, 6`): alpha-blended 6-step crater POM with radial rim normal
// - Blood splatters (`slot 5`): CS2 coverage threshold (`(a - 0.86) * 6.25`), aging/spread/drying curve,
//   octahedral normal decode, directional probe lighting, and CS2 GGX specular (`0.008`)

const BLOOD_HALF_TEXEL: f32 = 0.5 / 512.0;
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
    // x = texture slot (0=concrete,1=wood,2=metal,3=he_scorch,4=molo_burn,5=blood,6=glass,7=dirt)
    // y = opacity (blood style.x, bullet/scorch/burn opacity)
    // z = blood birth_sec | bullet pom_depth_scale
    // w = variant / blood density
    @location(4) params: vec4<f32>,
    // Blood: (-tangent_up/w, bitangent_up/h, 0.5 + local_z/10, mirror_sign)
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
    @location(4) params: vec4<f32>,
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

fn sample_bullet_tex(slot: u32, uv: vec2<f32>) -> vec4<f32> {
    if (slot == 1u) {
        return textureSample(tex_wood, decal_sampler, uv);
    }
    if (slot == 2u) {
        return textureSample(tex_metal, decal_sampler, uv);
    }
    if (slot == 6u) {
        return glass_star_crack(uv);
    }
    if (slot == 7u) {
        return dirt_soil_crater(uv);
    }
    return textureSample(tex_concrete, decal_sampler, uv);
}

fn decal_hash11(x: f32) -> f32 {
    return fract(sin(x * 127.1 + 311.7) * 43758.5453);
}

// Glass bullet impact (`decals/glass/shot*`): punched core, star-burst radial cracks and two
// concentric stress rings, alpha-blended pale over the pane (slot 6, alpha pass).
fn glass_star_crack(uv: vec2<f32>) -> vec4<f32> {
    let d = (uv - vec2<f32>(0.5)) * 2.0;
    let r = length(d);
    if (r > 1.0) {
        return vec4<f32>(0.0);
    }
    let ang = atan2(d.y, d.x) / 6.2831853 + 0.5;
    let spokes = 11.0;
    let cell = floor(ang * spokes);
    let jitter = decal_hash11(cell) * 0.35 - 0.175;
    let spoke_pos = fract(ang * spokes) - 0.5 - jitter;
    let reach = 0.55 + 0.45 * decal_hash11(cell + 17.0);
    let width = 0.035 + 0.05 * (1.0 - r);
    let spoke = (1.0 - smoothstep(0.0, width, abs(spoke_pos))) * (1.0 - smoothstep(reach * 0.8, reach, r));
    let ring1 = 1.0 - smoothstep(0.0, 0.025, abs(r - 0.32 - 0.04 * decal_hash11(cell + 5.0)));
    let ring2 = (1.0 - smoothstep(0.0, 0.02, abs(r - 0.62))) * step(0.45, decal_hash11(cell + 9.0));
    let core = 1.0 - smoothstep(0.06, 0.13, r);
    let frost = (1.0 - smoothstep(0.1, 0.28, r)) * 0.55;
    let crack = clamp(max(max(spoke, ring1 * 0.85), ring2 * 0.7), 0.0, 1.0);
    let a = clamp(max(max(crack * 0.9, frost), core), 0.0, 1.0);
    let rgb = mix(vec3<f32>(0.86, 0.9, 0.92), vec3<f32>(0.04, 0.045, 0.05), core);
    return vec4<f32>(rgb, a);
}

// Dirt / sand bullet impact: dark churned soil crater in neutral-gray modulate space (slot 7).
// `ink.rgb * MODULATE_NEUTRAL_GRAY_SCALE == 1` leaves the ground unchanged.
fn dirt_soil_crater(uv: vec2<f32>) -> vec4<f32> {
    let d = (uv - vec2<f32>(0.5)) * 2.0;
    let r = length(d);
    let ang = atan2(d.y, d.x);
    let lobe = 0.08 * sin(ang * 5.0 + 1.3) + 0.05 * sin(ang * 9.0 + 0.4);
    let edge = 0.78 + lobe;
    let pit = 1.0 - smoothstep(0.05, 0.42, r);
    let spray = 1.0 - smoothstep(edge * 0.55, edge, r);
    let soil = vec3<f32>(0.42, 0.33, 0.24);
    let darkness = clamp(spray * 0.55 + pit * 0.4, 0.0, 0.92);
    let neutral = vec3<f32>(1.0 / MODULATE_NEUTRAL_GRAY_SCALE);
    let rgb = mix(neutral, neutral * soil * (1.0 - pit * 0.6), darkness);
    return vec4<f32>(rgb, spray);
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

fn radial_crater_depth(uv: vec2<f32>) -> f32 {
    let radial = length((uv - vec2<f32>(0.5)) * 2.0);
    return 1.0 - smoothstep(0.08, 0.72, radial);
}

// 6-step radial crater POM matching `968dc392:worldDecals.ts::tslBulletCraterPom`.
fn eval_bullet_crater_pom(
    base_uv: vec2<f32>,
    world_pos: vec3<f32>,
    axis_t: vec3<f32>,
    axis_b: vec3<f32>,
    axis_n: vec3<f32>,
    pom_strength: f32,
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
                let crater_depth = radial_crater_depth(cur_uv);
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

// Analytical crater rim normal tilt from the radial smoothstep profile (0.08..0.72).
fn crater_rim_normal(uv: vec2<f32>, t: vec3<f32>, b: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let delta = (uv - vec2<f32>(0.5)) * 2.0;
    let r = length(delta);
    if (r <= 0.08 || r >= 0.72) {
        return n;
    }
    let u = clamp((r - 0.08) / (0.72 - 0.08), 0.0, 1.0);
    // Derivative of smoothstep(0, 1, u) is 6 * u * (1 - u).
    let slope = 6.0 * u * (1.0 - u) * 0.42;
    let dir = delta / max(r, 1e-4);
    // Crater slopes inward toward center (`-dir.x * t + dir.y * b` since v points along `-b`).
    return normalize(n + (-t * dir.x + b * dir.y) * slope);
}

@fragment
fn fs_main(in: DecalOut) -> @location(0) vec4<f32> {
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
    let hemi = mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5);

    // ── Blood splatter (`968dc392:worldDecals.ts::createBloodDecalMaterial`) ──
    if (slot == 5u) {
        let base_uv = in.uv;
        let age = max(0.0, frame.sun_dir.w - in.params.z);
        let proj = in.proj_aux;
        let local_x = select(base_uv.x, 1.0 - base_uv.x, proj.w < 0.0);
        let local = vec3<f32>(local_x, base_uv.y, proj.z);
        let color_uv = clamp(base_uv, vec2<f32>(BLOOD_HALF_TEXEL), vec2<f32>(1.0 - BLOOD_HALF_TEXEL));
        let ink = textureSample(tex_blood_albedo, decal_sampler, color_uv);

        let facing = dot(n, frame.eye_pos.xyz - in.world_pos) / 10.0;
        if (facing < 0.0) {
            discard;
        }
        let a = ink.a * clamp(facing, 0.0, 1.0);
        if (a < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }

        let aging = (age < 10.0) || (opacity < 0.98);
        let weight = clamp(ink.r * a, 0.0, 1.0) * (1.0 - length(local - vec3<f32>(0.5)));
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
        let sampled_normal = textureSample(tex_blood_normal, decal_sampler, normal_uv).rgb;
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
        let roughness = mix(authored_normal.b, 0.6, dried);

        // Directional probe lighting (or hemisphere fallback when map probes are absent).
        let has_probe = in.probe_light.w >= 0.0;
        let probe_rgb = select(hemi * 0.65, in.probe_light.rgb, has_probe);
        let probe_sun = select(1.0, clamp(in.probe_light.w, 0.0, 1.0), has_probe);

        let nl = max(dot(shade_n, sun_dir), 0.0);
        let direct = frame.sun_color.rgb * (nl * probe_sun);
        var specular = vec3<f32>(0.0);
        if (nl > 0.0) {
            let h = normalize(sun_dir + normalize(frame.eye_pos.xyz - in.world_pos));
            let nh = dot(shade_n, h);
            let lh = max(0.0, dot(sun_dir, h));
            let r2 = roughness * roughness;
            let r4 = r2 * r2;
            let d = nh * nh * (r4 - 1.0) + 1.0;
            let denom = max(1e-6, d * d * lh * lh * (roughness * 4.0 + 2.0));
            specular = direct * (r4 * 0.008 / denom);
        }

        let lit = ink.rgb * (probe_rgb + direct + vec3<f32>(0.1)) + specular;
        // Output coverage directly as alpha (no edge_fade, no opacity multiplier).
        return vec4<f32>(lit, coverage);
    }

    // ── HE Scorch & Molotov Burn (2x modulate: `Dst * Src + Src * Dst`, neutral gray = 0.5) ──
    if (slot == 3u || slot == 4u) {
        let texel = select(
            textureSample(tex_molotov_scorch, decal_sampler, in.uv),
            textureSample(tex_he_scorch, decal_sampler, in.uv),
            slot == 3u,
        );
        var fade: f32 = 1.0;
        if (slot == 4u && in.proj_aux.x >= 0.0) {
            let fade_sec = max(in.proj_aux.y, 1e-4);
            let since_ext = frame.sun_dir.w - in.proj_aux.x;
            fade = 1.0 - smoothstep(0.0, fade_sec, since_ext);
        }
        let alpha = clamp(opacity * fade * texel.a, 0.0, 1.0);
        if (alpha < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        // In 2x modulate blending (`src = Dst, dst = Src`), `0.5` leaves dst unchanged.
        return vec4<f32>(mix(vec3<f32>(0.5), texel.rgb, alpha), 1.0);
    }

    // ── Bullet Holes with 6-step Crater POM (`968dc392:worldDecals.ts`) ──
    let pom_res = eval_bullet_crater_pom(
        in.uv,
        in.world_pos,
        t,
        b,
        n,
        frame.eye_pos.w * clamp(in.params.z, 0.0, 1.0),
    );
    let sample_uv = pom_res.xy;
    let pom_shadow = pom_res.z;
    let ink = sample_bullet_tex(slot, sample_uv);

    // Modulated bullet holes (concrete = 0, wood = 1, dirt = 7): multiply blend (`src = Dst, dst = Zero`).
    let is_modulated = (slot == 0u) || (slot == 1u) || (slot == 7u);
    if (is_modulated) {
        if (opacity < ALPHA_DISCARD_THRESHOLD) {
            discard;
        }
        // Concrete and wood csgo_decalmodulate materials author neutral gray at byte 128 in linear space.
        // Dirt (7) authors its own dark soil albedo in `dirt_soil_crater`, so no tint is applied.
        let modulated_rgb = mix(
            vec3<f32>(1.0),
            ink.rgb * MODULATE_NEUTRAL_GRAY_SCALE * pom_shadow,
            opacity,
        );
        return vec4<f32>(modulated_rgb, 1.0);
    }

    // Alpha-blended bullet holes (metal = 2, glass = 6) with crater rim normal shading.
    let alpha = clamp(ink.a * opacity, 0.0, 1.0);
    if (alpha < ALPHA_DISCARD_THRESHOLD) {
        discard;
    }
    let rim_n = crater_rim_normal(sample_uv, t, b, n);
    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let ndotl = max(dot(rim_n, sun_dir), 0.0);
    let half_v = normalize(sun_dir + view_dir);
    let spec_boost = select(0.18, 0.32, slot == 6u);
    let spec = pow(max(dot(rim_n, half_v), 0.0), 36.0) * spec_boost;
    let lit = ink.rgb * pom_shadow * (hemi * 0.55 + frame.sun_color.rgb * (ndotl * 0.65 + 0.15))
        + frame.sun_color.rgb * spec;
    return vec4<f32>(lit, alpha);
}
