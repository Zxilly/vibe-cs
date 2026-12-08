// CMAA2-style post-tonemap conservative morphological anti-aliasing (official CS2 `ApplyCMAA2`).
//
// Per pixel and per side: luma edge detect against the neighbour, then walk the edge run along the
// perpendicular axis to find its ends. The step direction at each end classifies the run as a Z, L
// or U shape; the reconstructed edge line gives the fraction of this pixel covered by the neighbour
// colour. Pixels without a luma edge are returned untouched, so flat regions stay bit-identical.

const LUMA = vec3<f32>(0.299, 0.587, 0.114);
const EDGE_THRESHOLD: f32 = 0.07;
const MAX_SEARCH: i32 = 8;

@group(0) @binding(0) var src_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((idx << 1u) & 2u), f32(idx & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

fn luma_at(p: vec2<i32>) -> f32 {
    let size = vec2<i32>(textureDimensions(src_tex, 0));
    return dot(textureLoad(src_tex, clamp(p, vec2<i32>(0), size - 1), 0).rgb, LUMA);
}

fn is_edge(a: vec2<i32>, b: vec2<i32>) -> bool {
    return abs(luma_at(a) - luma_at(b)) > EDGE_THRESHOLD;
}

// +1: the edge steps into the neighbour's row at this run end, -1: into our row, 0: no step.
fn end_step(end: vec2<i32>, inward: vec2<i32>, dir: vec2<i32>) -> f32 {
    let into_neighbour = is_edge(end + dir, end + dir + inward);
    let into_self = is_edge(end, end + inward);
    return f32(into_neighbour) - f32(into_self);
}

// Fraction of pixel `c` covered by the colour across its edge towards `c + dir`.
fn edge_coverage(c: vec2<i32>, dir: vec2<i32>, along: vec2<i32>) -> f32 {
    if (!is_edge(c, c + dir)) {
        return 0.0;
    }
    var dl = 0;
    for (var i = 1; i <= MAX_SEARCH; i = i + 1) {
        let p = c - along * i;
        if (!is_edge(p, p + dir)) { break; }
        dl = i;
    }
    var dr = 0;
    for (var i = 1; i <= MAX_SEARCH; i = i + 1) {
        let p = c + along * i;
        if (!is_edge(p, p + dir)) { break; }
        dr = i;
    }
    let el = end_step(c - along * (dl + 1), along, dir);
    let er = end_step(c + along * (dr + 1), -along, dir);

    let n = f32(dl + dr + 1);
    let u = (f32(dl) + 0.5) / n;
    var h = 0.0;
    if (el != 0.0 && er != 0.0 && el != er) {
        h = 0.5 * mix(el, er, u); // Z shape: the line crosses the pixel boundary mid-run.
    } else if (el != 0.0 && er == el) {
        h = 0.5 * el * abs(1.0 - 2.0 * u); // U shape: both ends bend the same way.
    } else if (el != 0.0) {
        h = 0.5 * el * (1.0 - u); // L shape (left step).
    } else if (er != 0.0) {
        h = 0.5 * er * u; // L shape (right step).
    }
    return max(-h, 0.0);
}

@fragment
fn fs_cmaa2(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let c = vec2<i32>(frag.xy);
    let center = textureLoad(src_tex, c, 0);
    let w_l = edge_coverage(c, vec2<i32>(-1, 0), vec2<i32>(0, 1));
    let w_r = edge_coverage(c, vec2<i32>(1, 0), vec2<i32>(0, 1));
    let w_t = edge_coverage(c, vec2<i32>(0, -1), vec2<i32>(1, 0));
    let w_b = edge_coverage(c, vec2<i32>(0, 1), vec2<i32>(1, 0));
    let total = w_l + w_r + w_t + w_b;
    if (total <= 0.0) {
        return center;
    }
    let norm = select(1.0, 1.0 / total, total > 1.0);
    let size = vec2<i32>(textureDimensions(src_tex, 0)) - 1;
    let blended = textureLoad(src_tex, clamp(c + vec2<i32>(-1, 0), vec2<i32>(0), size), 0).rgb * w_l
        + textureLoad(src_tex, clamp(c + vec2<i32>(1, 0), vec2<i32>(0), size), 0).rgb * w_r
        + textureLoad(src_tex, clamp(c + vec2<i32>(0, -1), vec2<i32>(0), size), 0).rgb * w_t
        + textureLoad(src_tex, clamp(c + vec2<i32>(0, 1), vec2<i32>(0), size), 0).rgb * w_b;
    let keep = 1.0 - min(total, 1.0);
    return vec4<f32>(center.rgb * keep + blended * norm, center.a);
}
