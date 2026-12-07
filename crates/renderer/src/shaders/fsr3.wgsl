// FSR 3-style temporal super resolution accumulator (pure wgpu compute).
// Render-res jittered HDR + depth -> display-res accumulated HDR history.

struct Fsr3Uniforms {
    inv_vp: mat4x4<f32>,      // inverse unjittered view-projection (current)
    prev_vp: mat4x4<f32>,     // unjittered view-projection (previous frame)
    eye: vec4<f32>,           // xyz = current eye
    sizes: vec4<f32>,         // render_w, render_h, out_w, out_h
    jitter: vec4<f32>,        // jx, jy (render px), reset, reactive_scale
    aperture: vec4<f32>,      // normalized x0, y0, x1, y1
};

@group(0) @binding(0) var<uniform> u: Fsr3Uniforms;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var history_tex: texture_2d<f32>;
@group(0) @binding(4) var reactive_tex: texture_2d<f32>;
@group(0) @binding(5) var lin_samp: sampler;
@group(0) @binding(6) var out_history: texture_storage_2d<rgba16float, write>;

fn luma(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)); }
// Reversible Karis tonemap: bright speculars / fire cannot dominate filtering.
fn tm(c: vec3<f32>) -> vec3<f32> { return c / (1.0 + luma(c)); }
fn itm(c: vec3<f32>) -> vec3<f32> { return c / max(1.0 - luma(c), 1e-4); }
fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * c.r - 0.5 * c.b, -0.25 * c.r + 0.5 * c.g - 0.25 * c.b);
}
fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}
fn lanczos2(x: f32) -> f32 {
    let ax = abs(x);
    if (ax < 1e-4) { return 1.0; }
    if (ax >= 2.0) { return 0.0; }
    let px = 3.14159265 * ax;
    return 2.0 * sin(px) * sin(px * 0.5) / (px * px);
}
fn safe(c: vec3<f32>) -> vec3<f32> {
    return select(vec3<f32>(0.0), max(c, vec3<f32>(0.0)), c == c && abs(c) < vec3<f32>(65000.0));
}

// Normalized full-target UV -> NDC inside the aperture viewport.
fn uv_to_ndc(uv: vec2<f32>) -> vec2<f32> {
    let local = (uv - u.aperture.xy) / max(u.aperture.zw - u.aperture.xy, vec2<f32>(1e-5));
    return vec2<f32>(local.x * 2.0 - 1.0, 1.0 - local.y * 2.0);
}
fn ndc_to_uv(ndc: vec2<f32>) -> vec2<f32> {
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    return u.aperture.xy + local * (u.aperture.zw - u.aperture.xy);
}

// 5-tap Catmull-Rom history fetch (bilinear-optimized).
fn sample_history(uv: vec2<f32>) -> vec3<f32> {
    let size = u.sizes.zw;
    let pos = uv * size;
    let c = floor(pos - 0.5) + 0.5;
    let f = pos - c;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let tc12 = (c + w2 / w12) / size;
    let tc0 = (c - 1.0) / size;
    let tc3 = (c + 2.0) / size;
    var r = textureSampleLevel(history_tex, lin_samp, vec2<f32>(tc12.x, tc0.y), 0.0).rgb * (w12.x * w0.y);
    r += textureSampleLevel(history_tex, lin_samp, vec2<f32>(tc0.x, tc12.y), 0.0).rgb * (w0.x * w12.y);
    r += textureSampleLevel(history_tex, lin_samp, vec2<f32>(tc12.x, tc12.y), 0.0).rgb * (w12.x * w12.y);
    r += textureSampleLevel(history_tex, lin_samp, vec2<f32>(tc3.x, tc12.y), 0.0).rgb * (w3.x * w12.y);
    r += textureSampleLevel(history_tex, lin_samp, vec2<f32>(tc12.x, tc3.y), 0.0).rgb * (w12.x * w3.y);
    let wsum = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return safe(r / max(wsum, 1e-4));
}

@compute @workgroup_size(8, 8, 1)
fn cs_accumulate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let out_size = vec2<u32>(u.sizes.zw);
    if (gid.x >= out_size.x || gid.y >= out_size.y) { return; }
    let rsize = u.sizes.xy;
    let irsize = vec2<i32>(rsize);
    let uv = (vec2<f32>(gid.xy) + 0.5) / u.sizes.zw;
    let jitter = u.jitter.xy;

    // Position of this output pixel in jittered render-pixel space.
    let rpos = uv * rsize + jitter;
    let rbase = vec2<i32>(floor(rpos));

    // 3x3 Lanczos2 current-frame reconstruction + YCoCg moments + closest-depth dilation.
    var sum = vec3<f32>(0.0);
    var wsum = 0.0;
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    var closest = 2.0;
    var closest_px = clamp(rbase, vec2<i32>(0), irsize - 1);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let p = clamp(rbase + vec2<i32>(dx, dy), vec2<i32>(0), irsize - 1);
            let c = tm(safe(textureLoad(color_tex, p, 0).rgb));
            let d = vec2<f32>(p) + 0.5 - rpos;
            let w = lanczos2(d.x) * lanczos2(d.y);
            sum += c * w;
            wsum += w;
            let y = to_ycocg(c);
            m1 += y;
            m2 += y * y;
            let z = textureLoad(depth_tex, p, 0);
            if (z < closest) { closest = z; closest_px = p; }
        }
    }
    let cur_tm = max(sum / max(wsum, 1e-4), vec3<f32>(0.0));
    let mean = m1 / 9.0;
    let sigma = sqrt(max(m2 / 9.0 - mean * mean, vec3<f32>(0.0)));

    let reactive = clamp(textureSampleLevel(reactive_tex, lin_samp, uv, 0.0).r * u.jitter.w, 0.0, 1.0);

    if (u.jitter.z > 0.5) {
        textureStore(out_history, vec2<i32>(gid.xy), vec4<f32>(safe(itm(cur_tm)), 1.0));
        return;
    }

    // Reproject using the dilated closest depth (unjittered matrices).
    let cuv = (vec2<f32>(closest_px) + 0.5 - jitter) / rsize;
    let ndc = uv_to_ndc(cuv);
    var prev_uv: vec2<f32>;
    if (closest >= 0.9999) {
        let wp = u.inv_vp * vec4<f32>(ndc, 1.0, 1.0);
        let dir = wp.xyz / wp.w - u.eye.xyz;
        let pc = u.prev_vp * vec4<f32>(dir, 0.0);
        prev_uv = ndc_to_uv(pc.xy / max(abs(pc.w), 1e-6) * sign(pc.w));
    } else {
        let wp = u.inv_vp * vec4<f32>(ndc, closest, 1.0);
        let pc = u.prev_vp * vec4<f32>(wp.xyz / wp.w, 1.0);
        prev_uv = ndc_to_uv(pc.xy / pc.w);
    }
    let motion = prev_uv - cuv;
    let huv = uv + motion;

    if (any(huv < vec2<f32>(0.0)) || any(huv > vec2<f32>(1.0))) {
        textureStore(out_history, vec2<i32>(gid.xy), vec4<f32>(safe(itm(cur_tm)), 1.0));
        return;
    }

    // Variance AABB clip in YCoCg (tighter when moving).
    let speed = length(motion * u.sizes.zw);
    let gamma = mix(1.25, 1.0, clamp(speed * 0.25, 0.0, 1.0));
    let lo = mean - gamma * sigma;
    let hi = mean + gamma * sigma;
    let hist_y = to_ycocg(tm(sample_history(huv)));
    let center = 0.5 * (lo + hi);
    let ext = max(0.5 * (hi - lo), vec3<f32>(1e-5));
    let off = hist_y - center;
    let ts = abs(off / ext);
    let tmax = max(ts.x, max(ts.y, ts.z));
    var clipped = hist_y;
    if (tmax > 1.0) { clipped = center + off / tmax; }
    let disocclusion = clamp((tmax - 1.0) * 0.5, 0.0, 1.0);

    // Blend factor: base accumulation, boosted by reactive / disocclusion / motion.
    var alpha = 0.1;
    alpha = max(alpha, reactive * 0.9);
    alpha = max(alpha, disocclusion * 0.5);
    alpha = clamp(alpha + speed * 0.002, 0.05, 1.0);

    let cur_y = to_ycocg(cur_tm);
    let res_y = mix(clipped, cur_y, alpha);
    let res = safe(itm(max(from_ycocg(res_y), vec3<f32>(0.0))));
    textureStore(out_history, vec2<i32>(gid.xy), vec4<f32>(res, 1.0));
}
