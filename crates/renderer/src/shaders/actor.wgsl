// Native GPU-skinned CS2 Agent & Weapon PBR Shader (wgpu / Vulkan + DX12).
// Uses a single per-frame storage buffer of composed skin matrices indexed by `@builtin(instance_index)`
// plus exact Source 2 hemi-octahedral normal decoding, material AO, Smith-GGX sun specular, and sky IBL.

struct FrameUniforms {
    view_proj: mat4x4<f32>,
    eye_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    sky_color: vec4<f32>,
    ground_color: vec4<f32>,
    clip_plane: vec4<f32>,
    exposure: vec4<f32>,
    shadow_mask: vec4<f32>,
    backdrop_intensity: vec4<f32>,
};

struct ActorMaterialUniforms {
    // x: flags (bit0=has_normal, bit1=has_ao, bit2=is_cutout), y: alpha_cutoff, z: metalness, w: reflectance
    params: vec4<f32>,
    // rgb: linear tint, a: ao_channel (0=R, 2=B, 3=A)
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: FrameUniforms;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var samp_repeat: sampler;
@group(0) @binding(3) var samp_clamp: sampler;

@group(1) @binding(0) var<storage, read> skin_bones: array<mat4x4<f32>>;

@group(2) @binding(0) var<uniform> mat: ActorMaterialUniforms;
@group(2) @binding(1) var tex_albedo: texture_2d<f32>;
@group(2) @binding(2) var tex_normal: texture_2d<f32>;
@group(2) @binding(3) var tex_ao: texture_2d<f32>;

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) joints: vec4<u32>,
    @location(4) weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

fn decode_hemi_oct_normal(rg: vec2<f32>) -> vec3<f32> {
    let xy = vec2<f32>(rg.x + rg.y - 256.0 / 255.0, rg.y - rg.x);
    let z = 1.0 - abs(xy.x) - abs(xy.y);
    return normalize(vec3<f32>(xy, max(z, 0.001)));
}

fn to_sky_cube_dir(world_dir: vec3<f32>, yaw: f32) -> vec3<f32> {
    let src = vec3<f32>(world_dir.x, -world_dir.z, world_dir.y);
    let c = cos(yaw);
    let s = sin(yaw);
    return normalize(vec3<f32>(c * src.x + s * src.y, -s * src.x + c * src.y, src.z));
}

fn build_tbn(world_pos: vec3<f32>, base_n: vec3<f32>, uv: vec2<f32>) -> mat3x3<f32> {
    let dp1 = dpdx(world_pos);
    let dp2 = dpdy(world_pos);
    let duv1 = dpdx(uv);
    let duv2 = dpdy(uv);
    let det = duv1.x * duv2.y - duv1.y * duv2.x;
    let handedness = select(1.0, -1.0, det < 0.0);
    let raw_t = (dp1 * duv2.y - dp2 * duv1.y) * handedness;
    let ortho_t = raw_t - base_n * dot(raw_t, base_n);
    let len_sq = dot(ortho_t, ortho_t);
    if (len_sq < 1e-12) {
        let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(base_n.y) > 0.9);
        let fallback_t = normalize(cross(up, base_n));
        let fallback_b = cross(base_n, fallback_t);
        return mat3x3<f32>(fallback_t, fallback_b, base_n);
    }
    let t = ortho_t * inverseSqrt(len_sq);
    let b = cross(base_n, t) * handedness;
    return mat3x3<f32>(t, b, base_n);
}

fn select_channel(s: vec4<f32>, ch: f32) -> f32 {
    if (ch > 2.5) {
        return s.a;
    }
    if (ch > 1.5) {
        return s.b;
    }
    if (ch > 0.5) {
        return s.g;
    }
    return s.r;
}

@vertex
fn vs_main(in: VertexInput, @builtin(instance_index) base_slot: u32) -> VertexOutput {
    let w_sum = max(in.weights.x + in.weights.y + in.weights.z + in.weights.w, 1e-5);
    let w = in.weights / w_sum;
    let skin = skin_bones[base_slot + in.joints.x] * w.x
             + skin_bones[base_slot + in.joints.y] * w.y
             + skin_bones[base_slot + in.joints.z] * w.z
             + skin_bones[base_slot + in.joints.w] * w.w;

    let wp = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    let wn = normalize((skin * vec4<f32>(in.normal, 0.0)).xyz + vec3<f32>(0.0, 1e-5, 0.0));

    var out: VertexOutput;
    out.clip_pos = frame.view_proj * vec4<f32>(wp, 1.0);
    out.world_pos = wp;
    out.world_normal = wn;
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let flags = u32(mat.params.x + 0.5);
    let has_normal = (flags & 1u) != 0u;
    let has_ao = (flags & 2u) != 0u;
    let is_cutout = (flags & 4u) != 0u;

    let base_sample = textureSample(tex_albedo, samp_repeat, in.uv);
    if (is_cutout && base_sample.a < mat.params.y) {
        discard;
    }

    var base_n = normalize(in.world_normal);
    if (!front_facing) {
        base_n = -base_n;
    }

    var shade_n = base_n;
    var roughness: f32 = 0.62;
    if (has_normal) {
        let nr = textureSample(tex_normal, samp_repeat, in.uv);
        let ts_n = decode_hemi_oct_normal(nr.rg);
        let tbn = build_tbn(in.world_pos, base_n, in.uv);
        shade_n = normalize(tbn * ts_n);
        roughness = clamp(nr.b, 0.08, 0.96);
    }

    var ao: f32 = 1.0;
    if (has_ao) {
        let ao_s = textureSample(tex_ao, samp_repeat, in.uv);
        ao = clamp(select_channel(ao_s, mat.tint.a), 0.2, 1.0);
    }

    let albedo = base_sample.rgb * mat.tint.rgb;
    let view_dir = normalize(frame.eye_pos.xyz - in.world_pos);
    let sun_dir = normalize(frame.sun_dir.xyz);
    let ndotl = max(dot(shade_n, sun_dir), 0.0);
    let ndotv = max(dot(shade_n, view_dir), 0.001);

    // Rich hemisphere + warm ground bounce + sun direct light so operators feel grounded in the map.
    let hemi = mix(frame.ground_color.rgb * 0.65, frame.sky_color.rgb * 0.95, shade_n.y * 0.5 + 0.5);
    let metalness = clamp(mat.params.z, 0.0, 1.0);
    let f0 = mix(vec3<f32>(clamp(mat.params.w, 0.02, 0.16)), albedo, metalness);
    let diffuse = albedo * (1.0 - metalness);

    let half_vec = normalize(sun_dir + view_dir);
    let ndoth = clamp(dot(shade_n, half_vec), 0.0, 1.0);
    let vdoth = clamp(dot(view_dir, half_vec), 0.0, 1.0);
    let alpha_r = max(roughness * roughness, 1e-4);
    let proj = ndoth * alpha_r;
    let denom = (1.0 - ndoth * ndoth) + proj * proj;
    let distribution = min(alpha_r / max(denom, 1e-6), 453.5);
    let smith = (roughness + 1.0) * (roughness + 1.0) * 0.125;
    let visibility = 0.25 / max(mix(ndotl, 1.0, smith) * mix(ndotv, 1.0, smith), 1e-4);
    let fresnel_sun = mix(f0, vec3<f32>(1.0), pow(1.0 - vdoth, 5.0));
    let sun_spec = distribution * distribution * visibility * fresnel_sun;

    let refl_dir = reflect(-view_dir, shade_n);
    var env_spec = mix(frame.ground_color.rgb, frame.sky_color.rgb, clamp(refl_dir.y * 0.5 + 0.5, 0.0, 1.0));
    if (frame.ground_color.w > 0.5) {
        let cube_dir = to_sky_cube_dir(refl_dir, frame.backdrop_intensity.w);
        env_spec = max(textureSampleLevel(sky_cube, samp_clamp, cube_dir, roughness * 4.5).rgb * frame.backdrop_intensity.rgb, vec3<f32>(0.0));
    }
    let env_fresnel = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - ndotv, 5.0);
    let ibl_spec = env_spec * env_fresnel * (1.0 - roughness * 0.8) * 0.35 * ao;

    // Subtle grazing cloth/gear rim so silhouettes read crisply against stone walls.
    let rim = pow(1.0 - ndotv, 3.5) * 0.12 * frame.sky_color.rgb * ao;
    let indirect = diffuse * hemi * ao + ibl_spec + rim;
    let direct = (diffuse + sun_spec) * frame.sun_color.rgb * (ndotl * 0.92);
    return vec4<f32>(max(indirect + direct, vec3<f32>(0.0)), 1.0);
}
