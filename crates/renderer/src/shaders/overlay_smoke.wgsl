// overlay_smoke PS 1cd1c1a6, dynamic IDs 1/3 (update), 0 (world), 2 (VM).
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@group(0) @binding(0) var history: texture_2d<f32>;
@group(0) @binding(1) var moments: texture_2d<f32>;
@group(0) @binding(2) var smoke_color: texture_2d<f32>;
@group(0) @binding(3) var<uniform> tick: vec4f; // quantized seconds, HE flag, unused zw
@group(0) @binding(4) var bilinear: sampler;
@group(0) @binding(5) var<uniform> width_ratio: f32; // PerView c21.z / c20.z

@fragment
fn fs_accumulate(input: Vertex) -> @location(0) vec4f {
    let pixel = vec2i(input.position.xy);
    let prev = textureLoad(history, pixel, 0);
    let dt = tick.x;
    let decay = max(6.0 / 255.0, mix(3.5, 1.5, prev.a) * dt);
    var alpha = max(0.0, prev.a - decay);
    var rgb = prev.rgb;
    // Smoke depth uses log(dot(forward, sample - eye)) where the ray
    // reached 0.991 opacity, or its clipped end for a translucent ray.
    // Invert the overlay's -0.55 cutoff in view space.
    let dims = textureDimensions(moments);
    let coord = min(vec2u(input.uv * vec2f(dims)), dims - 1u);
    let m = textureLoad(moments, coord, 0);
    let near_limit = 4.0 * pow(24000.0 / 4.0, (1.0 - 0.55) * 0.5);
    if m.w > 0.0 && m.y < near_limit {
        let color = textureLoad(smoke_color, coord, 0);
        if color.a > alpha {
            alpha = min(color.a, alpha + 6.0 * dt);
        }
        // D_ACCUM_PASS integrates the ray's premultiplied light at 2/s.
        // Coverage approaches the current ray at 6/s independently. Using
        // the faster response for both leaves a bright veil over the gun.
        rgb = mix(rgb, color.rgb, saturate(2.0 * dt));
    }
    return vec4f(rgb, alpha) * select(1.0, 0.5, tick.y != 0.0);
}

fn corners(uv: vec2f) -> vec4f {
    let p = vec2f(0.05, 0.95) / width_ratio;
    let left = mix(textureSampleLevel(history, bilinear, p.xx, 0.0),
                   textureSampleLevel(history, bilinear, p.xy, 0.0), uv.y);
    let right = mix(textureSampleLevel(history, bilinear, p.yx, 0.0),
                    textureSampleLevel(history, bilinear, p.yy, 0.0), uv.y);
    let color = mix(left, right, uv.x);
    return vec4f(color.rgb, smoothstep(0.0, 0.95, color.a));
}

@fragment
fn fs_world(input: Vertex) -> @location(0) vec4f {
    return corners(input.uv);
}

@fragment
fn fs_viewmodel(input: Vertex) -> @location(0) vec4f {
    let c = corners(input.uv);
    return vec4f(c.rgb, c.a * (c.a * 0.75));
}
