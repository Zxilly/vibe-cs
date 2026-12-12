// denoise_blur PS 497b0bf8. materials/dev/denoise_blur.vmat_c selects
// F_BOX_KERNEL=2 and g_flBlurZThresh=0.002. deferred.rs supplies receiver_depth.
const OFFSETS = array(-9, -6, -3, 0, 3, 6, 9);
const BLUR_Z_THRESH = 0.002;

struct BlurParams {
    viewport: vec4f, // PerView c22.xy, g_vDepthBufferSize.xy
    depth_numerator: f32, // PerView c23.z
};
@group(0) @binding(0) var<uniform> p: BlurParams;
@group(0) @binding(2) var raw_input: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let triangle = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
    return vec4f(triangle[i], 0, 1);
}

fn depth_at(pixel: vec2i) -> f32 {
    return p.depth_numerator / receiver_depth(vec2f(pixel), p.viewport);
}

fn blur(pixel: vec2i, vertical: bool) -> vec4f {
    let last = vec2i(textureDimensions(raw_input)) - 1;
    let center = depth_at(pixel);
    var sum = vec3f(0);
    var red_count = 0.0;
    var weight_sum = 0.0;
    for (var i = 0u; i < 7u; i++) {
        let tap = pixel + select(vec2i(OFFSETS[i], 0), vec2i(0, OFFSETS[i]), vertical);
        let weight = 1.0 - saturate(abs(depth_at(tap) - center) / BLUR_Z_THRESH);
        let value = textureLoad(raw_input, clamp(tap, vec2i(0), last), 0);
        // Only X excludes fully lit red. Green has an unweighted numerator;
        // blue is the bilateral visibility sampled by particle_sun_visibility.
        let red = select(0.0, 1.0, vertical || value.r < 1.0);
        sum += vec3f(value.r * red, value.g, value.b * weight);
        red_count += red;
        weight_sum += weight;
    }
    var result = vec3f(1);
    if (red_count > 0.0) { result.r = sum.r / red_count; }
    if (weight_sum > 0.0) {
        result.g = sum.g / weight_sum;
        result.b = sum.b / weight_sum;
    }
    return vec4f(result, 0.0);
}

@fragment
fn fs_x(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return blur(vec2i(pos.xy), false);
}

@fragment
fn fs_y(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return blur(vec2i(pos.xy), true);
}
