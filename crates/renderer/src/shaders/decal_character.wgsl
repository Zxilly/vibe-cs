// Official CS2 Character Decal Projection & Normal Generation:
// - `csgo_decal_renderer` (VS CRC32 d134fe2d, PS CRC32 095f9ce0)
// - `generate_decal_normals` (PS CRC32 f1ffdce7)

struct CharacterDecalUniforms {
    // xyz: decal center in world space, w: decal size (`g_flDecalSize`)
    center_and_size: vec4<f32>,
    // xyz: basis X axis, w: project_to_backfaces (0 or 1)
    basis_x_and_backface: vec4<f32>,
    // xyz: basis Y axis, w: unused
    basis_y: vec4<f32>,
    // xyz: basis Z axis, w: unused
    basis_z: vec4<f32>,
};

@group(0) @binding(6) var<storage, read> skin_bones: array<mat4x4<f32>>;

@group(1) @binding(0) var<uniform> decal_u: CharacterDecalUniforms;
@group(1) @binding(1) var prev_rt: texture_2d<f32>;
@group(1) @binding(2) var decal_tex: texture_2d<f32>;
@group(1) @binding(3) var samp_clamp: sampler;

struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) smooth_normal: vec3<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) uv: vec2<f32>,
    @location(5) uv2: vec2<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
    @location(8) sss_curvature: vec2<f32>,
};

struct DecalProjectOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv2: vec2<f32>,
    @location(1) decal_uv: vec3<f32>,
    @location(2) facing: f32,
};

fn actor_skin(in: VertexInput, base_slot: u32) -> mat4x4<f32> {
    let raw_w_sum = in.weights.x + in.weights.y + in.weights.z + in.weights.w;
    if (raw_w_sum <= 1e-5) {
        return skin_bones[base_slot];
    }
    let w = in.weights / raw_w_sum;
    return skin_bones[base_slot + in.joints.x] * w.x
        + skin_bones[base_slot + in.joints.y] * w.y
        + skin_bones[base_slot + in.joints.z] * w.z
        + skin_bones[base_slot + in.joints.w] * w.w;
}

// `csgo_decal_renderer_vs` (d134fe2d) lines 175-197: rasterize skinned mesh into UV2 atlas.
@vertex
fn vs_decal_project(in: VertexInput, @builtin(instance_index) base_slot: u32) -> DecalProjectOutput {
    let skin = actor_skin(in, base_slot);
    let world_pos = (skin * vec4<f32>(in.pos, 1.0)).xyz;
    let world_normal = normalize((skin * vec4<f32>(in.normal, 0.0)).xyz + vec3<f32>(0.0, 1e-5, 0.0));

    let delta = world_pos - decal_u.center_and_size.xyz;
    let inv_size = 1.5 / max(decal_u.center_and_size.w, 1e-5);
    let proj = vec3<f32>(
        dot(delta, decal_u.basis_x_and_backface.xyz),
        dot(delta, decal_u.basis_y.xyz),
        dot(delta, decal_u.basis_z.xyz),
    ) * inv_size;

    let raw_ndotz = -dot(world_normal, decal_u.basis_z.xyz);
    let signed_ndotz = select(raw_ndotz, abs(raw_ndotz), decal_u.basis_x_and_backface.w > 0.5);

    var out: DecalProjectOutput;
    out.clip_pos = vec4<f32>(in.uv2.x * 2.0 - 1.0, 1.0 - in.uv2.y * 2.0, 0.0, 1.0);
    out.uv2 = in.uv2;
    out.decal_uv = proj * 0.5 + vec3<f32>(0.5);
    out.facing = clamp(signed_ndotz * 2.0, 0.0, 1.0);
    return out;
}

// `csgo_decal_renderer_ps` (095f9ce0) static=1 dynamic=0: accumulate onto previous RT.
@fragment
fn fs_decal_project(in: DecalProjectOutput) -> @location(0) vec4<f32> {
    let prev = textureSample(prev_rt, samp_clamp, in.uv2);
    let decal = textureSample(decal_tex, samp_clamp, clamp(in.decal_uv.xy, vec2<f32>(0.0), vec2<f32>(1.0)));
    return vec4<f32>(prev.xy, max(prev.z, decal.x * in.facing), prev.w + decal.y * in.facing);
}

// `csgo_decal_renderer_ps` (095f9ce0) static=1 dynamic=1 (D_FIRST_FRAME): initial clear + project.
@fragment
fn fs_decal_project_first(in: DecalProjectOutput) -> @location(0) vec4<f32> {
    let decal = textureSample(decal_tex, samp_clamp, clamp(in.decal_uv.xy, vec2<f32>(0.0), vec2<f32>(1.0)));
    return vec4<f32>(0.0, 0.0, max(0.0, decal.x * in.facing), decal.y * in.facing);
}

// `generate_decal_normals` (f1ffdce7): fullscreen pass converting heightfield `.w` to normals.
@group(0) @binding(0) var heightfield_tex: texture_2d<f32>;
@group(0) @binding(1) var heightfield_samp: sampler;

struct FullscreenOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_generate_normals(@builtin(vertex_index) vid: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
    var out: FullscreenOut;
    out.clip_pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_generate_normals(in: FullscreenOut) -> @location(0) vec4<f32> {
    let center = textureSample(heightfield_tex, heightfield_samp, in.uv);
    let h0 = center.w;
    let h_xm = textureSampleLevel(heightfield_tex, heightfield_samp, in.uv, 0.0, vec2<i32>(-1, 0)).w;
    let h_ym = textureSampleLevel(heightfield_tex, heightfield_samp, in.uv, 0.0, vec2<i32>(0, -1)).w;
    let h_xp = textureSampleLevel(heightfield_tex, heightfield_samp, in.uv, 0.0, vec2<i32>(1, 0)).w;
    let h_yp = textureSampleLevel(heightfield_tex, heightfield_samp, in.uv, 0.0, vec2<i32>(0, 1)).w;
    let nx = (h_xm - h0) * (-5.0) + 5.0 * (h_ym - h0);
    let ny = (h_xp - h0) * (-5.0) + 5.0 * (h_yp - h0);
    return vec4<f32>(vec2<f32>(nx, ny) * 0.5 + vec2<f32>(0.5), center.z, h0);
}
