// Half-resolution 11-tap Scalable Ambient Obscurance (SAO) + Bilateral Depth-Aware Blur.
// Matches CS2 1.42.0.1 `ssao_scalable_ambient_obscurance_vulkan_50_ps` and
// `ssao_bilateral_blur_pc_50_ps`.
//
// Note: `post_gpu.rs` prepends:
//   @group(0) @binding(1) var depth_tex: texture_depth_2d; (or texture_depth_multisampled_2d)
//   fn load_depth_texel(pix: vec2<i32>) -> f32 { ... }
//   fn depth_dims() -> vec2<i32> { ... }

struct SaoUniforms {
    // [near, 1 - near / far, radius, bias]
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

@fragment
fn fs_estimate(in: VsOut) -> @location(0) vec4<f32> {
    let full_size = depth_dims();
    let half_size_int = (full_size + vec2<i32>(1)) / 2;
    let stride = vec2<f32>(full_size) / vec2<f32>(half_size_int);
    let frag_coord = in.pos.xy;
    let pixel = vec2<i32>(frag_coord);

    let radius = sao.depth_proj.z;
    let bias = sao.depth_proj.w;
    let strength = sao.params.x;

    let raw = fetch_half_depth(pixel, full_size, stride);
    let z = view_depth(raw);
    let center = position_at(frag_coord * stride, z);
    // WGSL framebuffer Y points down, so dpdy(center) walks toward -Y in view space.
    // cross(dpdy, dpdx) yields the camera-facing (+Z view) normal SAO expects.
    let normal_vec = cross(dpdy(center), dpdx(center));
    let normal_len2 = dot(normal_vec, normal_vec);
    let pixel_radius = abs(radius * (sao.viewport.w * 0.5 / (stride.y * abs(sao.view_ray.y))) / max(z, 1e-4));
    let center_key = select(1.0, depth_key(z), raw < 1.0);
    var visibility: f32 = 1.0;

    if (raw < 1.0 && pixel_radius > 1.0 && normal_len2 > 0.0) {
        let normal = normal_vec * inverseSqrt(normal_len2);
        let pixel_hash = f32((pixel.x * 3i) ^ (pixel.y + pixel.x * pixel.y)) * 8.0;
        let inv_r2 = 1.0 / max(radius * radius, 1e-4);

        var sum: f32 = 0.0;
        for (var i: i32 = 0; i < 11; i = i + 1) {
            let sample_index = f32(i) + 0.5;
            let raw_angle = sample_index * 3.9963641 + pixel_hash;
            let two_pi = 6.2831855;
            let angle = raw_angle - trunc(raw_angle / two_pi) * two_pi;
            let sample_radius = sample_index * 0.090909094 * pixel_radius;
            let tap = pixel + vec2<i32>(vec2<f32>(cos(angle), sin(angle)) * sample_radius);
            let level = clamp(i32(floor(log2(max(sample_radius, 1.0)))) - 3i, 0i, 5i);
            let mip_tap = depth_mip_texel(tap, level, half_size_int);
            let tap_z = view_depth(fetch_half_depth(mip_tap, full_size, stride));
            let tap_coord = (vec2<f32>(mip_tap) + vec2<f32>(0.5)) * stride;
            let v = position_at(tap_coord, tap_z) - center;
            let vv = dot(v, v);
            let falloff = max(1.0 - vv * inv_r2, 0.0);
            // Distance-normalized horizon elevation (`sin(theta)`), matching McGuire/CS2 SAO
            // so near foot-to-floor contacts get full weight instead of vanishing with `|v|/radius`.
            let horizon = max(dot(v, normal) - bias, 0.0) * inverseSqrt(vv + 1.0);
            sum = sum + falloff * falloff * horizon;
        }
        visibility = pow(clamp(1.0 - (sum * strength * 2.2) / 11.0, 0.0, 1.0), 1.4);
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
