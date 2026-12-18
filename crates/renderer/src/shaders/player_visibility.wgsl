// Player data and silhouette contrast. The stencil proxy alone carries
// no height or distance and cannot supply the colour resolve.

struct ActorPbrFrameUniforms {
    view_proj: mat4x4<f32>,
    viewmodel_to_world: mat4x4<f32>,
    eye_pos: vec4<f32>,
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    sky_color: vec4<f32>,
    ground_color: vec3<f32>,
    mip_bias: f32,
    backdrop_intensity: vec4<f32>,
    viewmodel_anchor: vec4<f32>,
    clip_plane: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: ActorPbrFrameUniforms;
@group(0) @binding(6) var<storage, read> skin_bones: array<mat4x4<f32>>;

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

struct PlayerData {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) height: f32,
    @location(1) @interpolate(flat) distance: f32,
};

@vertex
fn vs_player_data(in: VertexInput, @location(9) origin: vec3<f32>, @location(10) base_slot: u32) -> PlayerData {
    let wp = (actor_skin(in, base_slot) * vec4<f32>(in.pos, 1.0)).xyz;
    var out: PlayerData;
    out.clip = frame.view_proj * vec4<f32>(wp, 1.0);
    // Source +Z is world +Y in the renderer. Distances remain in Source units.
    out.height = wp.y - origin.y;
    out.distance = distance(frame.eye_pos.xyz, origin);
    return out;
}

@fragment
fn fs_player_data(in: PlayerData) -> @location(0) vec4<f32> {
    let fade = saturate((in.distance - 80.0) / 40.0);
    return vec4<f32>(fade, abs(in.height) / 64.0, 1.0 - in.distance / 800.0, 1.0);
}

// `player_visibility_ps` (1e023bb5): 4x4 neighborhood silhouette contrast resolve.
struct PlayerVisUniforms {
    // xy: 1.0 / render_size, z: g_flPlayerVisStrength, w: unused
    inv_size_and_strength: vec4<f32>,
};

@group(0) @binding(0) var<uniform> vis_u: PlayerVisUniforms;
@group(0) @binding(1) var with_players_tex: texture_2d<f32>;
@group(0) @binding(2) var data_color_tex: texture_2d<f32>;
@group(0) @binding(3) var samp_linear: sampler;

const VIS_WEIGHTS: array<f32, 16> = array<f32, 16>(
    0.022816624, 0.048371244, 0.048371244, 0.022816624,
    0.048371244, 0.09948048,  0.13044089,  0.07933165,
    0.048371244, 0.09948048,  0.13044089,  0.07933165,
    0.022816624, 0.048371244, 0.048371244, 0.022816624,
);

const VIS_OFFSETS: array<f32, 4> = array<f32, 4>(-3.5, -1.5, 1.5, 2.5);
const VIS_LUMA: vec3<f32> = vec3<f32>(0.2125, 0.7154, 0.0721);

@vertex
fn vs_contrast(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vid << 1u) & 2u), f32(vid & 2u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

@fragment
fn fs_contrast(@builtin(position) frag_coord: vec4<f32>) -> @location(0) vec4<f32> {
    let inv_sz = vis_u.inv_size_and_strength.xy;
    let strength = vis_u.inv_size_and_strength.z;
    let uv = frag_coord.xy * inv_sz;

    var max_x: f32 = 0.0;
    var max_y: f32 = 0.0;
    var min_w: f32 = 1.0;
    var weighted_fg: f32 = 0.0;
    var max_z: f32 = 0.0;
    var bg_sum: vec3<f32> = vec3<f32>(0.0);
    var fg_count: f32 = 0.0;
    var fg_sum: vec3<f32> = vec3<f32>(0.0);

    for (var ix: i32 = 0; ix < 4; ix = ix + 1) {
        for (var iy: i32 = 0; iy < 4; iy = iy + 1) {
            let tap_uv = uv + vec2<f32>(VIS_OFFSETS[ix], VIS_OFFSETS[iy]) * inv_sz;
            let data = textureSampleLevel(data_color_tex, samp_linear, tap_uv, 0.0);
            let is_player = step(1e-5, data.x);
            weighted_fg = weighted_fg + is_player * VIS_WEIGHTS[ix * 4 + iy];
            let col = textureSampleLevel(with_players_tex, samp_linear, tap_uv, 0.0).rgb;
            bg_sum = bg_sum + col * (1.0 - is_player);
            fg_sum = fg_sum + col * is_player;
            max_y = max(max_y, data.y);
            max_z = max(max_z, data.z);
            min_w = min(min_w, data.w);
            max_x = max(max_x, data.x);
            fg_count = fg_count + is_player;
        }
    }

    if (max_x == 0.0 || max_y == 0.0 || min_w == 0.0) {
        discard;
    }
    let fg_avg = fg_sum / vec3<f32>(max(1.0, fg_count));
    let bg_avg = bg_sum / vec3<f32>(max(1.0, 16.0 - fg_count));
    let valid = min(min(1.0, fg_count), 1.0 - max_z);

    let center_data = textureSampleLevel(data_color_tex, samp_linear, uv, 0.0);
    let center_x = center_data.x;
    let center_col = textureSampleLevel(with_players_tex, samp_linear, uv, 0.0).rgb;

    let bg_luma = dot(bg_avg, VIS_LUMA);
    let fg_luma = dot(fg_avg, VIS_LUMA);
    let luma_diff = bg_luma - fg_luma;
    let is_fg = step(1e-5, center_x);

    let nx_p = textureSampleLevel(data_color_tex, samp_linear, uv + vec2<f32>(inv_sz.x, 0.0), 0.0).x;
    let nx_m = textureSampleLevel(data_color_tex, samp_linear, uv - vec2<f32>(inv_sz.x, 0.0), 0.0).x;
    let ny_p = textureSampleLevel(data_color_tex, samp_linear, uv + vec2<f32>(0.0, inv_sz.y), 0.0).x;
    let ny_m = textureSampleLevel(data_color_tex, samp_linear, uv - vec2<f32>(0.0, inv_sz.y), 0.0).x;
    let min_neighbor = min(min(min(min(center_x, nx_p), nx_m), ny_p), ny_m);
    let is_edge = select(0.0, 1.0, min_neighbor == 0.0) * is_fg * valid;

    let bg_dir = normalize(max(bg_avg, vec3<f32>(0.001)));
    let bg_boost = max(
        vec3<f32>(0.0),
        bg_dir * ((bg_luma + max(0.0, luma_diff * 4.0)) + min(0.0, luma_diff * 2.0)),
    );
    let contrast_falloff = pow(
        1.0 - clamp(abs(luma_diff) * (1.0 - smoothstep(0.25, 0.7, bg_luma * fg_luma)), 0.0, 1.0),
        8.0,
    );
    let halo_weight = mix(weighted_fg * weighted_fg, 1.0, min_w * valid)
        * contrast_falloff
        * strength
        * valid;

    let blended_bg = mix(bg_avg, bg_boost, vec3<f32>(halo_weight));
    let with_fg = mix(blended_bg, center_col, vec3<f32>(max(is_fg, is_edge)));
    let rgb = mix(
        with_fg,
        center_col + ((fg_avg - bg_avg) * 0.25) * strength,
        vec3<f32>(is_edge),
    );
    let out_alpha = ((1.0 / max(1.0, 8.0 - fg_count))
        * (max_y * smoothstep(0.06, 0.4, valid)))
        * min_w
        * max_x;
    let max_ch = max(max(rgb.x, rgb.y), rgb.z);
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(max_ch)), out_alpha);
}
