// AMD FidelityFX Super Resolution 1 (EASU + RCAS) Spatial Upscaler & Sharpening.
// Operates in linear HDR space before CS2 filmic tonemapping and 3D LUT grading.

struct Fsr1Uniforms {
    // [sharpness (0..1), packed resolve input, 0.0, 0.0]
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fsr: Fsr1Uniforms;
@group(0) @binding(1) var input_tex: texture_2d<f32>;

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

fn easu_luma(s: vec4<f32>) -> f32 {
    return s.r * 0.5 + s.g + s.b * 0.5;
}

fn accumulate_edge(
    dir: ptr<function, vec2<f32>>,
    len: ptr<function, f32>,
    w: f32,
    a_l: f32,
    b_l: f32,
    c_l: f32,
    d_l: f32,
    e_l: f32,
) {
    let eps = 1.0 / 65536.0;
    let dc = d_l - c_l;
    let cb = c_l - b_l;
    let dir_x = d_l - b_l;
    let len_x = max(abs(dc), abs(cb));
    let s_len_x = clamp(abs(dir_x) / max(len_x, eps), 0.0, 1.0);
    (*dir).x = (*dir).x + dir_x * w;
    *len = *len + s_len_x * s_len_x * w;

    let ec = e_l - c_l;
    let ca = c_l - a_l;
    let dir_y = e_l - a_l;
    let len_y = max(abs(ec), abs(ca));
    let s_len_y = clamp(abs(dir_y) / max(len_y, eps), 0.0, 1.0);
    (*dir).y = (*dir).y + dir_y * w;
    *len = *len + s_len_y * s_len_y * w;
}

fn accumulate_tap(
    a_c: ptr<function, vec4<f32>>,
    a_w: ptr<function, f32>,
    offset: vec2<f32>,
    dir: vec2<f32>,
    len2: vec2<f32>,
    lob: f32,
    clp: f32,
    color: vec4<f32>,
) {
    let vx = offset.x * dir.x + offset.y * dir.y;
    let vy = -offset.x * dir.y + offset.y * dir.x;
    let sx = vx * len2.x;
    let sy = vy * len2.y;
    let d2 = min(sx * sx + sy * sy, clp);
    let w_b = d2 * (2.0 / 5.0) - 1.0;
    let w_a = d2 * lob - 1.0;
    let w = (w_b * w_b * (25.0 / 16.0) - (25.0 / 16.0 - 1.0)) * (w_a * w_a);
    *a_c = *a_c + color * w;
    *a_w = *a_w + w;
}

// Pass 1: 12-tap cross edge-adaptive Lanczos2 spatial upsample.
@fragment
fn fs_easu(in: VsOut) -> @location(0) vec4<f32> {
    let size_int = vec2<i32>(textureDimensions(input_tex, 0));
    let max_coord = max(size_int - vec2<i32>(1), vec2<i32>(0));
    let pp = in.uv * vec2<f32>(size_int) - vec2<f32>(0.5);
    let fp = floor(pp);
    let f = fract(pp);
    let ifp = vec2<i32>(i32(fp.x), i32(fp.y));

    let s_b = textureLoad(input_tex, clamp(ifp + vec2<i32>(0, -1), vec2<i32>(0), max_coord), 0);
    let s_c = textureLoad(input_tex, clamp(ifp + vec2<i32>(1, -1), vec2<i32>(0), max_coord), 0);
    let s_e = textureLoad(input_tex, clamp(ifp + vec2<i32>(-1, 0), vec2<i32>(0), max_coord), 0);
    let s_f = textureLoad(input_tex, clamp(ifp + vec2<i32>(0, 0), vec2<i32>(0), max_coord), 0);
    let s_g = textureLoad(input_tex, clamp(ifp + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
    let s_h = textureLoad(input_tex, clamp(ifp + vec2<i32>(2, 0), vec2<i32>(0), max_coord), 0);
    let s_i = textureLoad(input_tex, clamp(ifp + vec2<i32>(-1, 1), vec2<i32>(0), max_coord), 0);
    let s_j = textureLoad(input_tex, clamp(ifp + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
    let s_k = textureLoad(input_tex, clamp(ifp + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
    let s_l = textureLoad(input_tex, clamp(ifp + vec2<i32>(2, 1), vec2<i32>(0), max_coord), 0);
    let s_n = textureLoad(input_tex, clamp(ifp + vec2<i32>(0, 2), vec2<i32>(0), max_coord), 0);
    let s_o = textureLoad(input_tex, clamp(ifp + vec2<i32>(1, 2), vec2<i32>(0), max_coord), 0);

    let b_l = easu_luma(s_b);
    let c_l = easu_luma(s_c);
    let e_l = easu_luma(s_e);
    let f_l = easu_luma(s_f);
    let g_l = easu_luma(s_g);
    let h_l = easu_luma(s_h);
    let i_l = easu_luma(s_i);
    let j_l = easu_luma(s_j);
    let k_l = easu_luma(s_k);
    let l_l = easu_luma(s_l);
    let n_l = easu_luma(s_n);
    let o_l = easu_luma(s_o);

    var dir = vec2<f32>(0.0);
    var len: f32 = 0.0;
    let w0 = (1.0 - f.x) * (1.0 - f.y);
    let w1 = f.x * (1.0 - f.y);
    let w2 = (1.0 - f.x) * f.y;
    let w3 = f.x * f.y;

    accumulate_edge(&dir, &len, w0, b_l, e_l, f_l, g_l, j_l);
    accumulate_edge(&dir, &len, w1, c_l, f_l, g_l, h_l, k_l);
    accumulate_edge(&dir, &len, w2, f_l, i_l, j_l, k_l, n_l);
    accumulate_edge(&dir, &len, w3, g_l, j_l, k_l, l_l, o_l);

    let dir_sq = dot(dir, dir);
    let dir_eps = 1.0 / 32768.0;
    let zro = dir_sq < dir_eps;
    let r_dir_len = 1.0 / sqrt(max(dir_sq, dir_eps));
    dir.x = select(dir.x, 1.0, zro);
    dir = dir * select(r_dir_len, 1.0, zro);

    len = len * 0.5;
    len = len * len;

    let stretch = dot(dir, dir) / max(max(abs(dir.x), abs(dir.y)), 1e-5);
    let len2 = vec2<f32>(1.0 + (stretch - 1.0) * len, 1.0 - len * 0.5);
    let lob = 0.5 + (0.25 - 0.04 - 0.5) * len;
    let clp = 1.0 / lob;

    var a_c = vec4<f32>(0.0);
    var a_w: f32 = 0.0;
    accumulate_tap(&a_c, &a_w, vec2<f32>( 0.0, -1.0) - f, dir, len2, lob, clp, s_b);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 1.0, -1.0) - f, dir, len2, lob, clp, s_c);
    accumulate_tap(&a_c, &a_w, vec2<f32>(-1.0,  0.0) - f, dir, len2, lob, clp, s_e);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 0.0,  0.0) - f, dir, len2, lob, clp, s_f);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 1.0,  0.0) - f, dir, len2, lob, clp, s_g);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 2.0,  0.0) - f, dir, len2, lob, clp, s_h);
    accumulate_tap(&a_c, &a_w, vec2<f32>(-1.0,  1.0) - f, dir, len2, lob, clp, s_i);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 0.0,  1.0) - f, dir, len2, lob, clp, s_j);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 1.0,  1.0) - f, dir, len2, lob, clp, s_k);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 2.0,  1.0) - f, dir, len2, lob, clp, s_l);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 0.0,  2.0) - f, dir, len2, lob, clp, s_n);
    accumulate_tap(&a_c, &a_w, vec2<f32>( 1.0,  2.0) - f, dir, len2, lob, clp, s_o);

    a_c = a_c / max(a_w, 1e-6);
    let min4 = min(min(s_f, s_g), min(s_j, s_k));
    let max4 = max(max(s_f, s_g), max(s_j, s_k));
    return clamp(a_c, min4, max4);
}

fn compress_hdr(c: vec3<f32>) -> vec3<f32> {
    // Native-size RCAS needs linear taps, not the resolve's max-channel encoding.
    var linear = c;
    if (fsr.params.y != 0.0) {
        linear = c * (1.0 / (1.0 - max(c.x, max(c.y, c.z))));
    }
    let clamped = max(linear, vec3<f32>(0.0));
    return clamped / (clamped + vec3<f32>(1.0));
}

fn expand_hdr(c: vec3<f32>) -> vec3<f32> {
    let clamped = clamp(c, vec3<f32>(0.0), vec3<f32>(0.9999));
    return clamped / (vec3<f32>(1.0) - clamped);
}

// Pass 2: 5-tap contrast-adaptive sharpening in reversible compressed HDR space.
@fragment
fn fs_rcas(in: VsOut) -> @location(0) vec4<f32> {
    let size_int = vec2<i32>(textureDimensions(input_tex, 0));
    let max_coord = max(size_int - vec2<i32>(1), vec2<i32>(0));
    let p = clamp(vec2<i32>(floor(in.uv * vec2<f32>(size_int))), vec2<i32>(0), max_coord);

    let e = textureLoad(input_tex, p, 0);
    let b = compress_hdr(textureLoad(input_tex, clamp(p + vec2<i32>(0, -1), vec2<i32>(0), max_coord), 0).rgb);
    let d = compress_hdr(textureLoad(input_tex, clamp(p + vec2<i32>(-1, 0), vec2<i32>(0), max_coord), 0).rgb);
    let e_c = compress_hdr(e.rgb);
    let f = compress_hdr(textureLoad(input_tex, clamp(p + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0).rgb);
    let h = compress_hdr(textureLoad(input_tex, clamp(p + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0).rgb);

    let mn4 = min(min(b, d), min(f, h));
    let mx4 = max(max(b, d), max(f, h));
    let rcas_limit = 0.25 - 1.0 / 16.0;
    let hit_min = min(mn4, e_c) / max(mx4 * 4.0, vec3<f32>(1e-5));
    let hit_max = (vec3<f32>(1.0) - max(mx4, e_c)) / min(mn4 * 4.0 - vec3<f32>(4.0), vec3<f32>(-1e-5));
    let lobe_rgb = max(-hit_min, hit_max);

    let sharpness = clamp(fsr.params.x, 0.0, 1.0);
    let stops = (1.0 - sharpness) * 2.0;
    let con = select(0.0, exp2(-stops), sharpness > 0.0);
    let lobe = max(-rcas_limit, min(max(lobe_rgb.r, max(lobe_rgb.g, lobe_rgb.b)), 0.0)) * con;

    let sharpened = ((b + d + f + h) * lobe + e_c) / (lobe * 4.0 + 1.0);
    return vec4<f32>(expand_hdr(sharpened), e.a);
}
