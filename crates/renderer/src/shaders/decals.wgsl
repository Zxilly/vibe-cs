// Persistent World Decals shader:
// - Category 0: POM bullet holes (concrete / wood / metal / glass / dirt)
// - Category 1: Normal-mapped wet blood splatters (floor + directional wall sprays)
// - Category 2: HE explosion & molotov scorch marks

struct DecalFrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,      // xyz = eye world pos, w = pom_strength (0..1)
    sun_dir: vec4<f32>,      // xyz = normalized sun dir, w = time_sec
    sun_color: vec4<f32>,    // rgb = linear sun color, w = 0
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
    // x = texture slot (0=concrete,1=wood,2=metal,3=he_scorch,4=molo_scorch,5=blood,6=glass,7=dirt)
    // y = opacity (0..1)
    // z = pom_depth / wetness
    // w = tint_variant (0..1)
    @location(4) params: vec4<f32>,
};

struct DecalOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) params: vec4<f32>,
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
    return out;
}

fn sample_bullet_tex(slot: u32, uv: vec2<f32>) -> vec4<f32> {
    if (slot == 1u) {
        return textureSample(tex_wood, decal_sampler, uv);
    }
    if (slot == 2u) {
        return textureSample(tex_metal, decal_sampler, uv);
    }
    return textureSample(tex_concrete, decal_sampler, uv);
}

fn radial_crater_height(uv: vec2<f32>) -> f32 {
    let d = length(uv - vec2<f32>(0.5)) * 2.0;
    return clamp(1.0 - smoothstep(0.15, 0.78, d), 0.0, 1.0);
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

    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let sun_dir = normalize(frame.sun_dir.xyz);
    let slot = u32(in.params.x + 0.5);
    let opacity = clamp(in.params.y, 0.0, 1.0);
    let pom_or_wet = in.params.z;

    let edge_fade = 1.0 - smoothstep(0.42, 0.50, max(abs(in.uv.x - 0.5), abs(in.uv.y - 0.5)));
    if (edge_fade <= 0.001 || opacity <= 0.001) {
        discard;
    }

    // Hemispheric + sun base lighting.
    let hemi = mix(frame.ground_color.rgb, frame.sky_color.rgb, n.y * 0.5 + 0.5);

    // ── Blood splatter with tangent-space normal mapping & wet specular ──
    if (slot == 5u) {
        let albedo_s = textureSample(tex_blood_albedo, decal_sampler, in.uv);
        let normal_s = textureSample(tex_blood_normal, decal_sampler, in.uv);
        let alpha = albedo_s.a * opacity * edge_fade;
        if (alpha <= 0.015) {
            discard;
        }

        let ts_xy = normal_s.rg * 2.0 - vec2<f32>(1.0);
        let ts_z = sqrt(max(1.0 - dot(ts_xy, ts_xy), 0.05));
        let world_n = normalize(t * ts_xy.x + b * ts_xy.y + n * ts_z);

        let ndotl = max(dot(world_n, sun_dir), 0.0);
        let half_v = normalize(sun_dir + view_dir);
        let ndoth = max(dot(world_n, half_v), 0.0);
        let fresnel = pow(1.0 - max(dot(world_n, view_dir), 0.0), 4.0);
        let wetness = clamp(pom_or_wet, 0.25, 1.0);
        let spec = pow(ndoth, mix(24.0, 72.0, wetness)) * (0.28 + 0.55 * wetness) + fresnel * 0.14 * wetness;

        // Deep arterial crimson tone modulated by CS2 blood albedo.
        let blood_base = albedo_s.rgb * vec3<f32>(0.52, 0.032, 0.028);
        let lit = blood_base * (hemi * 0.65 + frame.sun_color.rgb * (ndotl * 0.72 + 0.08))
            + (frame.sun_color.rgb * 0.65 + frame.sky_color.rgb * 0.35) * spec;
        return vec4<f32>(lit, alpha);
    }

    // ── HE & Molotov scorch marks ──
    if (slot == 3u || slot == 4u) {
        let s = select(
            textureSample(tex_molotov_scorch, decal_sampler, in.uv),
            textureSample(tex_he_scorch, decal_sampler, in.uv),
            slot == 3u,
        );
        let radial = 1.0 - smoothstep(0.28, 0.50, length(in.uv - vec2<f32>(0.5)));
        let alpha = clamp(s.a * radial * opacity, 0.0, 0.92);
        if (alpha <= 0.01) {
            discard;
        }
        let ndotl = max(dot(n, sun_dir), 0.0);
        let char_rgb = s.rgb * vec3<f32>(0.18, 0.16, 0.15) * (hemi * 0.55 + frame.sun_color.rgb * (ndotl * 0.45 + 0.15));
        return vec4<f32>(char_rgb, alpha);
    }

    // ── Bullet Holes with 4-step Parallax Occlusion Mapping (POM) ──
    let pom_scale = clamp(pom_or_wet * frame.eye_pos.w, 0.0, 0.12);
    var uv = in.uv;
    if (pom_scale > 0.001) {
        let view_ts = vec3<f32>(dot(view_dir, t), dot(view_dir, b), max(dot(view_dir, n), 0.22));
        let delta_uv = (view_ts.xy / view_ts.z) * pom_scale * 0.25;
        var cur_uv = in.uv;
        var layer_depth: f32 = 0.0;
        for (var step: i32 = 0; step < 4; step = step + 1) {
            let h = 1.0 - radial_crater_height(cur_uv);
            if (layer_depth >= h) {
                break;
            }
            cur_uv = cur_uv - delta_uv;
            layer_depth = layer_depth + 0.25;
        }
        uv = clamp(cur_uv, vec2<f32>(0.01), vec2<f32>(0.99));
    }

    let sample = sample_bullet_tex(slot, uv);
    let radial = 1.0 - smoothstep(0.32, 0.50, length(uv - vec2<f32>(0.5)));
    let alpha = clamp(sample.a * radial * opacity * edge_fade, 0.0, 1.0);
    if (alpha <= 0.015) {
        discard;
    }

    // Approximate crater rim normal tilt from radial gradient.
    let offset = (uv - vec2<f32>(0.5)) * 2.0;
    let rim_n = normalize(n - (t * offset.x + b * offset.y) * 0.55);
    let ndotl = max(dot(rim_n, sun_dir), 0.0);
    let crater_ao = mix(0.28, 1.0, smoothstep(0.08, 0.45, length(uv - vec2<f32>(0.5))));

    var mat_tint = vec3<f32>(1.0);
    var spec_boost: f32 = 0.05;
    if (slot == 2u) {
        // Metallic bullet dent rim highlight.
        mat_tint = vec3<f32>(0.82, 0.85, 0.90);
        spec_boost = 0.42;
    } else if (slot == 6u) {
        // Glass spiderweb crack bright edges.
        mat_tint = vec3<f32>(0.85, 0.94, 1.0);
        spec_boost = 0.55;
    } else if (slot == 7u) {
        // Dirt crater darkened soil.
        mat_tint = vec3<f32>(0.58, 0.48, 0.36);
        spec_boost = 0.02;
    }

    let half_v = normalize(sun_dir + view_dir);
    let spec = pow(max(dot(rim_n, half_v), 0.0), 36.0) * spec_boost;
    let lit = sample.rgb * mat_tint * crater_ao * (hemi * 0.62 + frame.sun_color.rgb * (ndotl * 0.72 + 0.10))
        + frame.sun_color.rgb * spec;
    return vec4<f32>(lit, alpha);
}
