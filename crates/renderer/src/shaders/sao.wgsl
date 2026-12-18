// core ssao_scalable_ambient_obscurance PS SID 0/D0, 69b5ff90.
// Depth access is specialized for single-sample/MSAA by prepend_depth_helpers.
struct SaoUniforms {
    depth_proj: vec4<f32>, // near, 1 - near / far, projection scale, padding
    view_ray: vec4<f32>,
    viewport: vec4<f32>,
    sao_params: vec4<f32>, // radius, bias, strength, power
};
@group(0) @binding(0) var<uniform> sao: SaoUniforms;
@group(0) @binding(2) var sao_input: texture_2d<f32>;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let triangle = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
    return vec4(triangle[i], 0.0, 1.0);
}

// Fold the six levels of ssao_downsample_depth (3ad58064) into the fetch.
// Each level selects (1-y%2, 1-x%2) from the next finer 2x2 block.
fn depth_mip_texel(tap: vec2i, level: i32) -> vec2i {
    let shift = vec2u(u32(level));
    let last = max(depth_dims() >> shift, vec2i(1)) - vec2i(1);
    var p = clamp(tap >> shift, vec2i(0), last);
    for (var i = 0; i < level; i++) {
        p = p * 2 + (vec2i(1) - (p.yx & vec2i(1)));
    }
    return min(p, depth_dims() - vec2i(1));
}

fn position_at(coord: vec2<f32>, raw: f32) -> vec3<f32> {
    let z = sao.depth_proj.x / (1.0 - sao.depth_proj.y * raw);
    let uv = (coord - sao.viewport.xy) / sao.viewport.zw;
    let ndc = uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0);
    return vec3(ndc * sao.view_ray.xy + sao.view_ray.zw, -1.0) * z;
}

@fragment fn fs_estimate(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    // scenesystem.dll 0xc5b7, 0xc667, 0xc717. g_flAngleBias defaults to 0.
    let radius = sao.sao_params.x;
    let bias = sao.sao_params.y;
    let strength = sao.sao_params.z;
    let power = sao.sao_params.w;
    let falloff = 1.0 / pow(radius, 2.4);
    let pixel = vec2i(pos.xy);
    let raw = load_depth_texel(pixel);
    let center = position_at(pos.xy, raw);
    let normal = normalize(cross(dpdy(center), dpdx(center)));
    if (raw == 1.0) { return vec4(1.0, 1.0, 0.0, 1.0); }
    let spin = f32((3 * pixel.x) ^ (pixel.y + pixel.x * pixel.y)) * 8.0;
    let extent = abs(sao.depth_proj.z * radius / center.z);
    var sum = 0.0;
    for (var i = 0; i < 11; i++) {
        let t = f32(i) + 0.5;
        let angle = (t * 3.996364116668701 + spin) % 6.283185482025146;
        let distance_px = (t * (1.0 / 11.0)) * extent;
        let level = clamp(i32(floor(log2(distance_px))) - 3, 0, 5);
        let tap = pixel + vec2i(vec2(cos(angle), sin(angle)) * distance_px);
        let tap_depth = load_depth_texel(depth_mip_texel(tap, level));
        let delta = position_at(vec2f(tap) + vec2(0.5), tap_depth) - center;
        sum += 4.0 * max(1.0 - dot(delta, delta) * falloff, 0.0) * max(dot(delta, normal) - bias, 0.0);
    }
    let ao = pow(saturate(1.0 - strength * sum / (11.0 * radius)), power);
    return vec4(ao, saturate(abs(center.z) * 0.0002), 0.0, 1.0);
}

// ssao_bilateral_blur PS SID 0/D0, 67419ece.
fn blur(pixel: vec2i, axis: vec2i) -> vec4<f32> {
    let kernel = array(0.153170, 0.144893, 0.122649, 0.092902, 0.062970);
    let center = textureLoad(sao_input, pixel, 0).xy;
    var total = kernel[0];
    var sum = center.x * total;
    for (var i = -4; i <= 4; i++) {
        if (i == 0) { continue; }
        let tap = textureLoad(sao_input, pixel + axis * (i * 2), 0).xy;
        let weight = (0.3 + kernel[abs(i)]) * max(0.0, 1.0 - 2000.0 * abs(tap.y - center.y));
        sum += tap.x * weight;
        total += weight;
    }
    return vec4(sum / (total + 0.0001), center.y, 0.0, 1.0);
}

@fragment fn fs_blur_h(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(vec2i(pos.xy), vec2i(1, 0));
}
@fragment fn fs_blur_v(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return blur(vec2i(pos.xy), vec2i(0, 1));
}
