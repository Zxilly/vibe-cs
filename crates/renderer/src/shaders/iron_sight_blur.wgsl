// IronSightResolve -> Blur X -> Blur Y -> IronSightToScreen.
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;
@group(0) @binding(2) var stencil: texture_2d<u32>;
@group(0) @binding(3) var<uniform> opacity: f32;

// core downsample PS 6311a219, mode 1, linear. Use the original pixel
// footprint even when the extent isn't divisible by four.
@fragment
fn fs_sight_resolve(input: Vertex) -> @location(0) vec4f {
    let uv = input.position.xy * (4.0 / vec2f(textureDimensions(source)));
    return (textureSampleLevel(source, bilinear, uv, 0.0, vec2i(-1, -1)) +
            textureSampleLevel(source, bilinear, uv, 0.0, vec2i(-1,  1)) +
            textureSampleLevel(source, bilinear, uv, 0.0, vec2i( 1,  1)) +
            textureSampleLevel(source, bilinear, uv, 0.0, vec2i( 1, -1))) * 0.25;
}

// csgo_glow_blur.vmat (e7b9424f) -> blur PS ee532d85 SID 6, dynamic 8/9.
// The material uses its own bilinear kernel, not the host's FilterTaps_t.
const OFFSETS = array(-3.0f, -1.182425f, 0.0f, 1.182425f, 3.0f);
const WEIGHTS = array(0.004433f, 0.296042f, 0.399050f, 0.296042f, 0.004433f);

fn filter_at(uv: vec2f, viewport: vec2f) -> vec4f {
    let upper = (viewport - 1.5) / vec2f(textureDimensions(source));
    return textureSampleLevel(source, bilinear, max(vec2f(0), min(uv, upper)), 0.0);
}

fn blur(uv: vec2f, axis: vec2f) -> vec4f {
    let size = vec2f(textureDimensions(source));
    var rgb = vec3f(0);
    for (var i = 0u; i < 5u; i++) {
        rgb += filter_at(uv + axis * OFFSETS[i] / size, size).rgb * WEIGHTS[i];
    }
    // D_DISABLE_ALPHA_WRITE: RGB only over a black, opaque clear.
    return vec4f(rgb, 1);
}

@fragment
fn fs_sight_x(input: Vertex) -> @location(0) vec4f {
    return blur(input.uv, vec2f(1, 0));
}

@fragment
fn fs_sight_y(input: Vertex) -> @location(0) vec4f {
    return blur(input.uv, vec2f(0, 1));
}

// core general_filter PS 476518b3 SID 4, dynamic 2, one unit tap.
@fragment
fn fs_sight_screen(input: Vertex) -> @location(0) vec4f {
    // 11fe6cc..11fe722: NotEqual, read mask and reference both 0x02.
    if (textureLoad(stencil, vec2i(input.position.xy), 0).r & 2u) == 2u {
        discard;
    }
    let c = filter_at(input.uv, vec2f(textureDimensions(stencil)));
    return vec4f(c.rgb, c.a * opacity);
}
