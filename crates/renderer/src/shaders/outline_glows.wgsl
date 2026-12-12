@group(0) @binding(0) var input_tex: texture_2d<f32>;
@group(0) @binding(1) var linear_clamp: sampler;
@group(0) @binding(2) var<uniform> outline_width: f32;
@group(0) @binding(3) var scene: texture_2d<f32>;
@group(0) @binding(4) var stencil: texture_2d<u32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(p[i], 0, 1);
}

fn sample_mask(uv: vec2f) -> vec4f {
    return textureSampleLevel(input_tex, linear_clamp, uv, 0.0);
}

// downsample_outlineglows f34706de D0 (half input) and D1 (full input).
// Fragment centers scale by the *source* texel size, even for odd dimensions.
@fragment
fn reduce_half(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return sample_mask(p.xy * (2.0 / vec2f(textureDimensions(input_tex))));
}

@fragment
fn reduce_full(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let uv = p.xy * (4.0 / vec2f(textureDimensions(input_tex)));
    return 0.25 * (
        textureSampleLevel(input_tex, linear_clamp, uv, 0.0, vec2i(-1, -1)) +
        textureSampleLevel(input_tex, linear_clamp, uv, 0.0, vec2i(-1,  1)) +
        textureSampleLevel(input_tex, linear_clamp, uv, 0.0, vec2i( 1,  1)) +
        textureSampleLevel(input_tex, linear_clamp, uv, 0.0, vec2i( 1, -1)));
}

// csgo_glow_blur.vmat: Gaussian kernel 1, sRGB read (blur ee532d85 S6 D0/D1).
fn gaussian(p: vec2f, axis: vec2f) -> vec4f {
    let offsets = array(-3.0, -1.182425, 0.0, 1.182425, 3.0);
    let weights = array(0.004433, 0.296042, 0.39905, 0.296042, 0.004433);
    let texel = 1.0 / vec2f(textureDimensions(input_tex));
    let upper = max(vec2f(0.0), 1.0 - 1.5 * texel);
    var sum = vec4f(0.0);
    for (var i = 0; i < 5; i++) {
        let uv = (p + axis * offsets[i]) * texel;
        sum += weights[i] * sample_mask(clamp(uv, vec2f(0.0), upper));
    }
    return sum;
}

@fragment
fn blur_x(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return gaussian(p.xy, vec2f(1, 0));
}

@fragment
fn blur_y(@builtin(position) p: vec4f) -> @location(0) vec4f {
    return gaussian(p.xy, vec2f(0, 1)) * outline_width;
}

// core sampletexture_bicubic cb998a7d: group cubic B-spline weights into
// two linear samples per axis. xy are texel offsets; z is the left weight.
fn cubic(t: f32) -> vec3f {
    let t2 = t * t;
    let coeff = mat4x4f(
        vec4f(-1.0/6.0, 0.5, -0.5, 1.0/6.0),
        vec4f(0.5, -1, 0.5, 0),
        vec4f(-0.5, 0, 0.5, 0),
        vec4f(1.0/6.0, 2.0/3.0, 1.0/6.0, 0));
    let w = coeff * vec4f(t2*t, t2, t, 1);
    return vec3f(w.y / (w.x+w.y) - 1.0, w.w / (w.z+w.w) + 1.0, w.x+w.y);
}

@fragment
fn stencil_to_screen(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(p.xy);
    let hdr = textureLoad(scene, pixel, 0);
    if textureLoad(stencil, pixel, 0).r != 0u { return hdr; }
    let size = vec2f(textureDimensions(input_tex));
    let coord = p.xy / vec2f(textureDimensions(scene)) * size - 0.5;
    let center = floor(coord) + 0.5;
    let x = cubic(fract(coord.x));
    let y = cubic(fract(coord.y));
    let a = (center + vec2f(x.x, y.x)) / size;
    let b = (center + vec2f(x.y, y.y)) / size;
    let glow = mix(mix(sample_mask(b), sample_mask(vec2f(b.x, a.y)), y.z),
                   mix(sample_mask(vec2f(a.x, b.y)), sample_mask(a), y.z), x.z);
    // bicubicfilter_invalphablended: SrcBlend=ONE, DstBlend=SRC_ALPHA.
    return vec4f(glow.rgb + hdr.rgb * glow.a, hdr.a);
}
