// Half-resolution Ground-Truth Ambient Occlusion (GTAO, Jimenez 2016) + Bilateral Depth-Aware Blur.
// Horizon search and analytic cosine-weighted arc integral follow VRF
// `Renderer/Shaders/citadel/xegtao.comp.slang` (pass 1, lines 245-363); blur matches `ssao_bilateral_blur_pc_50_ps`.
//
// Note: `post_gpu.rs` prepends:
//   @group(0) @binding(1) var depth_tex: texture_depth_2d; (or texture_depth_multisampled_2d)
//   fn load_depth_texel(pix: vec2<i32>) -> f32 { ... }
//   fn depth_dims() -> vec2<i32> { ... }

struct SaoUniforms {
    // [near, 1 - near / far, effect_radius (world units), thin_occluder_compensation]
    depth_proj: vec4<f32>,
    // [1 / P00, 1 / P11, P20 / P00, P21 / P11]
    view_ray: vec4<f32>,
    // Framebuffer-space [x, y, width, height] of the projected viewport.
    viewport: vec4<f32>,
    // [strength, depth_key_scale, blur_stride, inv_depth_key_range]
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sao: SaoUniforms;
@group(0) @binding(2) var sao_input: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VsOut;
    let p = positions[idx];
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn view_depth(raw_d: f32) -> f32 {
    return sao.depth_proj.x / max(1.0 - sao.depth_proj.y * raw_d, 1e-6);
}

fn depth_key(z: f32) -> f32 {
    // Per-layer key range keeps far world geometry below the 1.0 sky sentinel.
    return clamp(abs(z) * sao.params.w, 0.0, 0.999);
}

fn depth_weight(tap_key: f32, center_key: f32) -> f32 {
    return max(0.0, 1.0 - abs(tap_key - center_key) * sao.params.y);
}

fn position_at(coord: vec2<f32>, z: f32) -> vec3<f32> {
    let uv_norm = (coord - sao.viewport.xy) / sao.viewport.zw;
    let ndc = vec2<f32>(uv_norm.x * 2.0 - 1.0, 1.0 - uv_norm.y * 2.0);
    let ray = ndc * sao.view_ray.xy + sao.view_ray.zw;
    return vec3<f32>(ray, -1.0) * z;
}

// Virtual checkerboard mip selection matching `ssao_downsample_depth_pc_50_ps`.
fn depth_mip_texel(tap: vec2<i32>, level: i32, half_size_int: vec2<i32>) -> vec2<i32> {
    let shift = vec2<u32>(u32(level));
    let max_pixel = max(half_size_int >> shift, vec2<i32>(1)) - vec2<i32>(1);
    let pixel = clamp(tap >> shift, vec2<i32>(0), max_pixel);
    let parity = pixel & vec2<i32>(1);
    let inverted = vec2<i32>(1) - parity.yx;
    let is_even = (level & 1) == 0;
    let low_bits = select(
        inverted * 21 + parity * 10,
        parity * 21 + inverted * 10,
        is_even,
    );
    let low_mask = (1i << u32(level)) - 1i;
    return min((pixel << shift) | (low_bits & vec2<i32>(low_mask)), half_size_int - vec2<i32>(1));
}

fn fetch_half_depth(p: vec2<i32>, full_size: vec2<i32>, stride: vec2<f32>) -> f32 {
    let mapped = vec2<i32>((vec2<f32>(p) + vec2<f32>(0.5)) * stride);
    let clamped = clamp(mapped, vec2<i32>(0), full_size - vec2<i32>(1));
    let center = vec2<f32>(clamped) + vec2<f32>(0.5);
    let relative = center - sao.viewport.xy;
    if (any(relative < vec2<f32>(0.0)) || any(relative >= sao.viewport.zw)) {
        return 1.0;
    }
    return load_depth_texel(clamped);
}

// GTAO constants from VRF `citadel/xegtao.comp.slang:12-22`. The tap budget is 4 slices x 2 steps x 2 sides
// (16 taps) instead of VRF's 3 x 3 x 2; 4 evenly spaced slices keep unoccluded tilted planes at 1.0.
const GTAO_SLICE_COUNT: i32 = 4;
const GTAO_STEPS_PER_SLICE: i32 = 2;
const GTAO_FALLOFF_RANGE: f32 = 0.615;
const GTAO_SAMPLE_DISTRIBUTION_POWER: f32 = 2.0;
const GTAO_PIXEL_TOO_CLOSE_THRESHOLD: f32 = 1.3;
const GTAO_DEPTH_MIP_SAMPLING_OFFSET: f32 = 3.3;
const GTAO_PI: f32 = 3.14159265;
// Quality "High" (strength 0.55) maps to exponent 1.0, i.e. unmodified ground-truth visibility.
const GTAO_STRENGTH_TO_POWER: f32 = 1.8181818;

// Position in the Hilbert curve of a 64x64 tile (xegtao:150-175).
fn gtao_hilbert_index(px: u32, py: u32) -> u32 {
    var pos_x = px;
    var pos_y = py;
    var index = 0u;
    for (var level = 32u; level > 0u; level = level / 2u) {
        let region_x = select(0u, 1u, (pos_x & level) > 0u);
        let region_y = select(0u, 1u, (pos_y & level) > 0u);
        index = index + level * level * ((3u * region_x) ^ region_y);
        if (region_y == 0u) {
            if (region_x == 1u) {
                pos_x = 63u - pos_x;
                pos_y = 63u - pos_y;
            }
            let swapped = pos_x;
            pos_x = pos_y;
            pos_y = swapped;
        }
    }
    return index;
}

// Per-pixel R2 noise for slice rotation and step offsets (xegtao:178-183).
fn gtao_noise(pixel: vec2<i32>) -> vec2<f32> {
    let tile = vec2<u32>(max(pixel, vec2<i32>(0))) % vec2<u32>(64u);
    let index = f32(gtao_hilbert_index(tile.x, tile.y));
    return fract(vec2<f32>(0.5) + vec2<f32>(0.75487766, 0.56984029) * index);
}

// View-space delta from the horizon origin to the depth texel covering `tap` (xegtao:321-333).
fn gtao_sample_delta(
    tap: vec2<i32>,
    level: i32,
    half_size_int: vec2<i32>,
    full_size: vec2<i32>,
    stride: vec2<f32>,
    origin: vec3<f32>,
) -> vec3<f32> {
    let mip_tap = depth_mip_texel(tap, level, half_size_int);
    let tap_z = view_depth(fetch_half_depth(mip_tap, full_size, stride));
    let tap_coord = (vec2<f32>(mip_tap) + vec2<f32>(0.5)) * stride;
    return position_at(tap_coord, tap_z) - origin;
}

@fragment
fn fs_estimate(in: VsOut) -> @location(0) vec4<f32> {
    let full_size = depth_dims();
    let half_size_int = (full_size + vec2<i32>(1)) / 2;
    let stride = vec2<f32>(full_size) / vec2<f32>(half_size_int);
    let frag_coord = in.pos.xy;
    let pixel = vec2<i32>(frag_coord);

    let effect_radius = sao.depth_proj.z;
    let thin_factor = 1.0 + sao.depth_proj.w;
    let strength = sao.params.x;

    let raw = fetch_half_depth(pixel, full_size, stride);
    let z = view_depth(raw);
    let center = position_at(frag_coord * stride, z);
    // Reconstruct the view-space normal from the closest-depth cardinal neighbors so 2x2 quad
    // derivatives never cross sky/silhouette discontinuities (falling back to quad derivatives).
    let quad_normal = cross(dpdy(center), dpdx(center));
    let raw_l = fetch_half_depth(pixel + vec2<i32>(-1, 0), full_size, stride);
    let raw_r = fetch_half_depth(pixel + vec2<i32>(1, 0), full_size, stride);
    let raw_u = fetch_half_depth(pixel + vec2<i32>(0, -1), full_size, stride);
    let raw_d = fetch_half_depth(pixel + vec2<i32>(0, 1), full_size, stride);
    let z_l = view_depth(raw_l);
    let z_r = view_depth(raw_r);
    let z_u = view_depth(raw_u);
    let z_d = view_depth(raw_d);
    let pos_l = position_at((frag_coord + vec2<f32>(-1.0, 0.0)) * stride, z_l);
    let pos_r = position_at((frag_coord + vec2<f32>(1.0, 0.0)) * stride, z_r);
    let pos_u = position_at((frag_coord + vec2<f32>(0.0, -1.0)) * stride, z_u);
    let pos_d = position_at((frag_coord + vec2<f32>(0.0, 1.0)) * stride, z_d);
    let use_l = raw_l < 1.0 && (raw_r >= 1.0 || abs(z_l - z) < abs(z_r - z));
    let use_u = raw_u < 1.0 && (raw_d >= 1.0 || abs(z_u - z) < abs(z_d - z));
    let has_x = raw_l < 1.0 || raw_r < 1.0;
    let has_y = raw_u < 1.0 || raw_d < 1.0;
    let dx = select(pos_r - center, center - pos_l, use_l);
    let dy = select(pos_d - center, center - pos_u, use_u);
    let normal_vec = select(quad_normal, cross(dy, dx), has_x && has_y);
    let normal_len2 = dot(normal_vec, normal_vec);
    // Effect radius in half-resolution pixels at this depth.
    let screen_radius = abs(effect_radius * (sao.viewport.w * 0.5 / (stride.y * abs(sao.view_ray.y))) / max(z, 1e-4));
    let center_key = select(1.0, depth_key(z), raw < 1.0);
    var visibility: f32 = 1.0;

    if (raw < 1.0 && screen_radius > 1.0 && normal_len2 > 0.0) {
        // xegtao:266-276: keep the origin out of its own depth, view vector, view-facing normal.
        let pixel_pos = center * 0.9992;
        let view_vec = normalize(-pixel_pos);
        var view_normal = normal_vec * inverseSqrt(normal_len2);
        if (dot(view_normal, view_vec) < 0.0) {
            view_normal = -view_normal;
        }
        // xegtao:33-39 falloff weight = saturate(dist * mul + add), fading over the outer 61.5% of the radius.
        let falloff_range = GTAO_FALLOFF_RANGE * effect_radius;
        let falloff_mul = -1.0 / falloff_range;
        let falloff_add = effect_radius * (1.0 - GTAO_FALLOFF_RANGE) / falloff_range + 1.0;
        let min_step = GTAO_PIXEL_TOO_CLOSE_THRESHOLD / screen_radius;
        let noise = gtao_noise(pixel);
        // xegtao:289: fade the occlusion out when the radius covers only a few pixels.
        var sum = clamp((10.0 - screen_radius) / 100.0, 0.0, 1.0) * 0.5;

        for (var slice: i32 = 0; slice < GTAO_SLICE_COUNT; slice = slice + 1) {
            // xegtao:293-304: slice direction, its plane axis and the projected normal angle.
            let phi = (f32(slice) + noise.x) * (GTAO_PI / f32(GTAO_SLICE_COUNT));
            let dir2 = vec2<f32>(cos(phi), sin(phi));
            let omega = dir2 * screen_radius;
            // Framebuffer +Y is view -Y in `position_at`, so the view-space slice direction flips y.
            let direction_vec = vec3<f32>(dir2.x, -dir2.y, 0.0);
            let ortho_direction_vec = direction_vec - view_vec * dot(direction_vec, view_vec);
            let axis_vec = normalize(cross(ortho_direction_vec, view_vec));
            let projected_normal_vec = view_normal - axis_vec * dot(view_normal, axis_vec);
            let sign_norm = sign(dot(ortho_direction_vec, projected_normal_vec));
            var projected_len = length(projected_normal_vec);
            let cos_norm = clamp(dot(projected_normal_vec, view_vec) / max(projected_len, 1e-6), 0.0, 1.0);
            let normal_angle = sign_norm * acos(cos_norm);
            // xegtao:306-309: horizons start at the tangent plane.
            let low_horizon_cos0 = cos(normal_angle + GTAO_PI * 0.5);
            let low_horizon_cos1 = cos(normal_angle - GTAO_PI * 0.5);
            var horizon_cos0 = low_horizon_cos0;
            var horizon_cos1 = low_horizon_cos1;

            for (var step_i: i32 = 0; step_i < GTAO_STEPS_PER_SLICE; step_i = step_i + 1) {
                // xegtao:313-319: noisy quadratic step distribution.
                let step_base_noise = f32(slice + step_i * GTAO_STEPS_PER_SLICE) * 0.6180339887;
                let step_noise = fract(noise.y + step_base_noise);
                var s = (f32(step_i) + step_noise) / f32(GTAO_STEPS_PER_SLICE);
                s = pow(s, GTAO_SAMPLE_DISTRIBUTION_POWER) + min_step;
                let sample_offset = s * omega;
                let mip_level = clamp(log2(max(length(sample_offset), 1.0)) - GTAO_DEPTH_MIP_SAMPLING_OFFSET, 0.0, 4.0);
                let level = i32(round(mip_level));
                let offset_px = vec2<i32>(round(sample_offset));
                let delta0 = gtao_sample_delta(pixel + offset_px, level, half_size_int, full_size, stride, pixel_pos);
                let delta1 = gtao_sample_delta(pixel - offset_px, level, half_size_int, full_size, stride, pixel_pos);
                // xegtao:335-345: thin-occluder compensation stretches the view-depth axis of the falloff
                // distance so foreground silhouettes far in front fade out instead of haloing.
                let dist0 = length(vec3<f32>(delta0.xy, delta0.z * thin_factor));
                let dist1 = length(vec3<f32>(delta1.xy, delta1.z * thin_factor));
                let sample_cos0 = dot(delta0 * inverseSqrt(max(dot(delta0, delta0), 1e-12)), view_vec);
                let sample_cos1 = dot(delta1 * inverseSqrt(max(dot(delta1, delta1), 1e-12)), view_vec);
                let weight0 = clamp(dist0 * falloff_mul + falloff_add, 0.0, 1.0);
                let weight1 = clamp(dist1 * falloff_mul + falloff_add, 0.0, 1.0);
                horizon_cos0 = max(horizon_cos0, mix(low_horizon_cos0, sample_cos0, weight0));
                horizon_cos1 = max(horizon_cos1, mix(low_horizon_cos1, sample_cos1, weight1));
            }

            // xegtao:348-356: analytic cosine-weighted arc integral between the two horizons.
            projected_len = mix(projected_len, 1.0, 0.05);
            let h0 = -acos(clamp(horizon_cos1, -1.0, 1.0));
            let h1 = acos(clamp(horizon_cos0, -1.0, 1.0));
            let iarc0 = (cos_norm + 2.0 * h0 * sin(normal_angle) - cos(2.0 * h0 - normal_angle)) * 0.25;
            let iarc1 = (cos_norm + 2.0 * h1 * sin(normal_angle) - cos(2.0 * h1 - normal_angle)) * 0.25;
            sum = sum + projected_len * (iarc0 + iarc1);
        }

        // xegtao:359-362 + 441: average, floor at 0.03, saturate (the /1.5 and *1.5 term scales cancel).
        let gtao = clamp(max(0.03, sum / f32(GTAO_SLICE_COUNT)), 0.0, 1.0);
        visibility = pow(gtao, max(strength, 0.0) * GTAO_STRENGTH_TO_POWER);
    }

    return vec4<f32>(visibility, center_key, 0.0, 1.0);
}


fn blur(in: VsOut, axis: vec2<i32>) -> vec4<f32> {
    let tap_weights = array<f32, 4>(0.444893, 0.422649, 0.392902, 0.362970);
    let size = vec2<i32>(textureDimensions(sao_input, 0));
    let max_coord = max(size - vec2<i32>(1), vec2<i32>(0));
    let pixel = clamp(vec2<i32>(in.pos.xy), vec2<i32>(0), max_coord);
    let center = textureLoad(sao_input, pixel, 0).rg;
    if (center.g == 1.0) {
        return vec4<f32>(1.0, center.g, 0.0, 1.0);
    }

    var total: f32 = 0.153170;
    var sum: f32 = center.r * 0.153170;

    for (var i: i32 = -4; i <= 4; i = i + 1) {
        if (i != 0) {
            let tap_pixel = pixel + axis * (i * i32(sao.params.z));
            if (any(tap_pixel < vec2<i32>(0)) || any(tap_pixel >= size)) {
                continue;
            }
            let tap = textureLoad(sao_input, tap_pixel, 0).rg;
            if (tap.g == 1.0) {
                continue;
            }
            let w_idx = abs(i) - 1;
            let w = tap_weights[w_idx] * depth_weight(tap.g, center.g);
            sum = sum + w * tap.r;
            total = total + w;
        }
    }

    return vec4<f32>(sum / total, center.g, 0.0, 1.0);
}

@fragment
fn fs_blur_h(in: VsOut) -> @location(0) vec4<f32> {
    return blur(in, vec2<i32>(1, 0));
}

@fragment
fn fs_blur_v(in: VsOut) -> @location(0) vec4<f32> {
    return blur(in, vec2<i32>(0, 1));
}
