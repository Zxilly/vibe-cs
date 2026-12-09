// Per-object skinned motion-vector pass for 3P actors, weapons, and FP viewmodel.
// Depth-tested (LessEqual, depth_write=false) against the rendered depth buffer and
// overwrites `motion_tex` (Rg16Float) with exact per-vertex `prev_uv - cur_uv`.

struct ActorMotionUniforms {
    cur_vp_jittered: mat4x4<f32>,
    cur_vp_unjittered: mat4x4<f32>,
    prev_vp_unjittered: mat4x4<f32>,
    aperture: vec4<f32>,
    clip_plane: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: ActorMotionUniforms;
@group(0) @binding(1) var<storage, read> cur_bones: array<mat4x4<f32>>;
@group(0) @binding(2) var<storage, read> prev_bones: array<mat4x4<f32>>;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(6) joints: vec4<u32>,
    @location(7) weights: vec4<f32>,
    @builtin(instance_index) base_slot: u32,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) cur_clip: vec4<f32>,
    @location(1) prev_clip: vec4<f32>,
    @location(2) clip_dist: f32,
};

fn skin_pos_cur(pos: vec4<f32>, base: u32, j: vec4<u32>, w: vec4<f32>) -> vec4<f32> {
    let wsum = w.x + w.y + w.z + w.w;
    if (wsum < 1e-4) {
        return cur_bones[base] * pos;
    }
    let nw = w / wsum;
    return (cur_bones[base + j.x] * pos) * nw.x
         + (cur_bones[base + j.y] * pos) * nw.y
         + (cur_bones[base + j.z] * pos) * nw.z
         + (cur_bones[base + j.w] * pos) * nw.w;
}

fn skin_pos_prev(pos: vec4<f32>, base: u32, j: vec4<u32>, w: vec4<f32>) -> vec4<f32> {
    let wsum = w.x + w.y + w.z + w.w;
    if (wsum < 1e-4) {
        return prev_bones[base] * pos;
    }
    let nw = w / wsum;
    return (prev_bones[base + j.x] * pos) * nw.x
         + (prev_bones[base + j.y] * pos) * nw.y
         + (prev_bones[base + j.z] * pos) * nw.z
         + (prev_bones[base + j.w] * pos) * nw.w;
}

fn ndc_to_uv(ndc: vec2<f32>) -> vec2<f32> {
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return u.aperture.xy + local * (u.aperture.zw - u.aperture.xy);
}

@vertex
fn vs_main(in: VsIn) -> VsOut {
    let p = vec4<f32>(in.pos, 1.0);
    let cur_w = skin_pos_cur(p, in.base_slot, in.joints, in.weights);
    let prev_w = skin_pos_prev(p, in.base_slot, in.joints, in.weights);
    var out: VsOut;
    out.pos = u.cur_vp_jittered * cur_w;
    out.cur_clip = u.cur_vp_unjittered * cur_w;
    out.prev_clip = u.prev_vp_unjittered * prev_w;
    out.clip_dist = dot(cur_w.xyz, u.clip_plane.xyz) + u.clip_plane.w;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec2<f32> {
    if (in.clip_dist < 0.0) {
        discard;
    }
    let cur_uv = ndc_to_uv(in.cur_clip.xy / max(abs(in.cur_clip.w), 1e-6) * sign(in.cur_clip.w));
    let prev_uv = ndc_to_uv(in.prev_clip.xy / max(abs(in.prev_clip.w), 1e-6) * sign(in.prev_clip.w));
    var mv = prev_uv - cur_uv;
    if (!all(mv == mv) || any(abs(mv) > vec2<f32>(4.0))) {
        mv = vec2<f32>(0.0);
    }
    return mv;
}
