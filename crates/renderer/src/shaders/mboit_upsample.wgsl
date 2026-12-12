// mboit_mixed_upsample ecfe3acd D0 (moments), D1 (color).
// The 8x8 group stages a 5x5 quarter tile and a 6x6 half tile including halos.
struct Filter { near: f32, far: f32, threshold: f32, sigma: f32 }
@group(0) @binding(0) var<uniform> p: Filter;
@group(0) @binding(1) var q_z: texture_2d<f32>;
@group(0) @binding(2) var h_z: texture_2d<f32>;
@group(0) @binding(3) var f_z: texture_2d<f32>;
@group(0) @binding(4) var q_span: texture_2d<f32>;
@group(0) @binding(5) var h_span: texture_2d<f32>;
@group(0) @binding(6) var q_b0: texture_2d<f32>;
@group(0) @binding(7) var h_b0: texture_2d<f32>;
@group(0) @binding(8) var q_b: texture_2d<f32>;
@group(0) @binding(9) var h_b: texture_2d<f32>;
// D1 binds the weighted output in place of extra.
@group(0) @binding(10) var q_payload: texture_2d<f32>;
@group(0) @binding(11) var h_payload: texture_2d<f32>;
@group(0) @binding(12) var f_payload: texture_2d<f32>;
@group(0) @binding(13) var dst_payload: texture_storage_2d<rgba16float,write>;
@group(0) @binding(14) var f_b0: texture_2d<f32>;
@group(0) @binding(15) var f_b: texture_2d<f32>;
@group(0) @binding(16) var dst_b0: texture_storage_2d<r32float,write>;
@group(0) @binding(17) var dst_b: texture_storage_2d<rgba16float,write>;
@group(0) @binding(18) var dst_span: texture_storage_2d<rgba16float,write>;

struct Tap {
    z: f32,
    b0: f32,
    span: vec2f,
    b: vec2f,
    payload: vec4f,
}
var<workgroup> quarter_tile: array<Tap,25>;
var<workgroup> half_tile: array<Tap,36>;

fn load_tap(coord: vec2i, is_half: bool, z: texture_2d<f32>, depth: texture_2d<f32>,
            b0: texture_2d<f32>, b: texture_2d<f32>, payload: texture_2d<f32>) -> Tap {
    let xy = clamp(coord,vec2i(0),vec2i(textureDimensions(z))-1);
    var t: Tap;
    t.z = textureLoad(z,xy,0).x;
    t.b0 = textureLoad(b0,xy,0).x;
    if t.b0 == 0.0 && is_half {
        t.span = vec2f(2,-2);
        return t;
    }
    t.span = textureLoad(depth,xy,0).xy;
    if t.span.y > 1.5 { t.span.y = -t.span.y; }
    if t.b0 != 0.0 {
        t.b = textureLoad(b,xy,0).xy;
        t.payload = textureLoad(payload,xy,0);
    }
    return t;
}
struct Contribution {
    tap: Tap,
    occupied: bool,
    rejected: bool,
}
fn interpolate(a: Tap,b: Tap,c: Tap,d: Tap, uv: vec2f, z: f32) -> Contribution {
    var r: Contribution;
    let f = fract(uv);
    var w = vec4f(1-f.x,f.x,1-f.x,f.x)*vec4f(1-f.y,1-f.y,f.y,f.y);
    let b0 = vec4f(a.b0,b.b0,c.b0,d.b0);
    if dot(w,b0) == 0.0 { return r; }
    r.occupied = true;
    let lo = min(min(a.span.x,b.span.x),min(c.span.x,d.span.x));
    let hi = max(max(a.span.y,b.span.y),max(c.span.y,d.span.y));
    r.tap.span = vec2f(lo,hi);
    let n = log(p.near);
    let depth = (log(z)-n)/(log(p.far)-n)*2.0-1.0;
    if hi >= -1.0 && depth <= hi {
        if depth < lo {
            w = vec4f(0);
        } else {
            let e = abs(vec4f(z)-vec4f(a.z,b.z,c.z,d.z))/z;
            if !all(e < vec4f(p.threshold)) {
                // Unlike the mixed combine PS these weights are NOT normalized.
                w *= exp(-(e*e)/(2.0*p.sigma*p.sigma));
            }
        }
    }
    r.rejected = all(w == vec4f(0));
    r.tap.b0 = dot(w,b0);
    r.tap.b = a.b*w.x + b.b*w.y + c.b*w.z + d.b*w.w;
    r.tap.payload = a.payload*w.x + b.payload*w.y + c.payload*w.z + d.payload*w.w;
    return r;
}
fn stage(group: vec2u, local: vec2u, moments: bool, qb: texture_2d<f32>, hb: texture_2d<f32>) {
    let lane = local.y*8u + local.x;
    if lane < 25u {
        let xy = vec2i(group*2u + vec2u(lane%5u,lane/5u))-1;
        quarter_tile[lane] = load_tap(xy,false,q_z,q_span,q_b0,qb,q_payload);
    } else if lane < 61u {
        let j = lane-25u;
        let xy = vec2i(group*4u + vec2u(j%6u,j/6u))-1;
        half_tile[j] = load_tap(xy,true,h_z,h_span,h_b0,hb,h_payload);
    }
    workgroupBarrier();
    if all(local < vec2u(6)) {
        let uv = vec2f(local)*0.5+0.25;
        let k = u32(uv.y)*5u + u32(uv.x);
        let j = local.y*6u + local.x;
        var h = half_tile[j];
        let q = interpolate(quarter_tile[k],quarter_tile[k+1u],quarter_tile[k+5u],quarter_tile[k+6u],uv,h.z);
        if q.occupied {
            h.b0 += q.tap.b0;
            h.b += q.tap.b;
            h.payload += q.tap.payload;
            if moments { h.span = vec2f(min(h.span.x,q.tap.span.x),max(h.span.y,q.tap.span.y)); }
            half_tile[j] = h;
        }
    }
    workgroupBarrier();
}
fn reconstruct(xy: vec2u, local: vec2u) -> Contribution {
    let uv = (vec2f(local)+0.5)*0.5+0.5;
    let j = u32(uv.y)*6u + u32(uv.x);
    return interpolate(half_tile[j],half_tile[j+1u],half_tile[j+6u],half_tile[j+7u],uv,textureLoad(f_z,xy,0).x);
}
@compute @workgroup_size(8,8)
fn moments_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_id) local: vec3u,
                @builtin(global_invocation_id) pixel: vec3u) {
    stage(group.xy,local.xy,true,q_b,h_b);
    if all(local.xy > vec2u(0)) && all(local.xy < vec2u(5)) {
        let dst = group.xy*4u + local.xy-1u;
        if all(dst < textureDimensions(dst_span)) {
            var span = half_tile[local.y*6u+local.x].span;
            if span.y < -1.0 { span.y = 2.0; }
            textureStore(dst_span,dst,vec4f(span,0,0));
        }
    }
    let xy = pixel.xy;
    if any(xy >= textureDimensions(f_z)) { return; }
    let t = reconstruct(xy,local.xy).tap;
    textureStore(dst_b0,xy,vec4f(textureLoad(f_b0,xy,0).x+t.b0));
    textureStore(dst_b,xy,vec4f(textureLoad(f_b,xy,0).xy+t.b,0,0));
    textureStore(dst_payload,xy,textureLoad(f_payload,xy,0)+t.payload);
}
@compute @workgroup_size(8,8)
fn color_main(@builtin(workgroup_id) group: vec3u, @builtin(local_invocation_id) local: vec3u,
              @builtin(global_invocation_id) pixel: vec3u) {
    stage(group.xy,local.xy,false,q_payload,h_payload);
    let xy = pixel.xy;
    if any(xy >= textureDimensions(f_z)) { return; }
    let r = reconstruct(xy,local.xy);
    let color = textureLoad(f_payload,xy,0)+r.tap.payload;
    // D1 explicitly writes this marker when a nonempty footprint loses every tap.
    textureStore(dst_payload,xy,select(color,vec4f(1,0,0,color.a),r.rejected));
}
