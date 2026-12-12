// screenparticlescombine PS b8080669: full viewport pixel centers, bilinear clamp.
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(uv * vec2f(2, -2) + vec2f(-1, 1), 0, 1), uv);
}

@group(0) @binding(0) var particles: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;

@fragment
fn fs_screen_particles(input: Vertex) -> @location(0) vec4f {
    return textureSampleLevel(particles, bilinear, input.uv, 0.0);
}
