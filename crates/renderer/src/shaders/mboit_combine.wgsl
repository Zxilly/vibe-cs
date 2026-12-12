// mboit_mixed_combine 121c3fe9, SID 0. Gather order: BL, BR, TR, TL.
struct Params {
    inverse_vp: mat4x4f,
    eye: vec4f,
    forward: vec4f,
    depth: vec4f,
    near_far: vec2f,
    discard_behind: u32,
    ignore_depth: u32,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var linear_clamp: sampler;
@group(0) @binding(2) var zeroth: texture_2d<f32>;
@group(0) @binding(3) var moments: texture_2d<f32>;
@group(0) @binding(4) var extra: texture_2d<f32>;
@group(0) @binding(5) var low: texture_depth_2d;
@group(0) @binding(6) var high: texture_depth_2d;
@group(0) @binding(7) var smoke: texture_2d<f32>;
@group(0) @binding(8) var weighted: texture_2d<f32>;
@group(0) @binding(9) var half_span: texture_2d<f32>;
const triangle = array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3));
struct Vertex {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) ray: vec3f,
}
@vertex fn vs_flat(@builtin(vertex_index) i: u32) -> Vertex {
    return Vertex(vec4f(triangle[i],0,1),triangle[i]*vec2f(0.5,-0.5)+0.5,vec3f(0));
}
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> Vertex {
    let pos = vec4f(triangle[i],0,1);
    let far = p.inverse_vp * vec4f(triangle[i],1,1);
    return Vertex(pos,triangle[i]*vec2f(0.5,-0.5)+0.5,normalize(far.xyz/far.w-p.eye.xyz));
}
struct Moments {
    @location(0) b0: f32,
    @location(1) b: vec2f,
    @location(2) extra: vec4f,
}
fn linear(t: texture_2d<f32>, uv: vec2f) -> vec4f {
    return textureSampleLevel(t,linear_clamp,uv,0);
}
// D0/1: resample the complete moment set.
@fragment fn combine(i: Vertex) -> Moments {
    return Moments(linear(zeroth,i.uv).x,linear(moments,i.uv).xy,linear(extra,i.uv));
}
fn smallest(x: vec4f) -> f32 { return min(min(x.x,x.y),min(x.z,x.w)); }
fn largest(x: vec4f) -> f32 { return max(max(x.x,x.y),max(x.z,x.w)); }
fn exits(uv: vec2f, front: vec4f) -> vec4f {
    let back = textureGather(1,smoke,linear_clamp,uv);
    return select(-back,back,front < vec4f(1));
}
// D8: no quarter smoke means the half interval survives unchanged.
@fragment fn upscale_depth(i: Vertex) -> @location(0) vec4f {
    let front = textureGather(0,smoke,linear_clamp,i.uv);
    if all(front >= vec4f(1)) { return vec4f(textureLoad(half_span,vec2i(i.pos.xy),0).xy,0,0); }
    return vec4f(smallest(front),largest(exits(i.uv,front)),0,0);
}
struct Footprint {
    uv: vec2f,
    weights: vec4f,
    total: f32,
    bilinear: bool,
}
fn footprint(i: Vertex) -> Footprint {
    if linear(zeroth,i.uv).x == 0.0 { discard; }
    let range = p.depth.y-p.depth.x;
    let z = saturate((textureLoad(high,vec2i(i.pos.xy),0)-p.depth.x)/range);
    var compare = true;
    if p.ignore_depth == 0u {
        let front = textureGather(0,smoke,linear_clamp,i.uv);
        let distance = 1.0 / ((z*p.depth.z+p.depth.w)*dot(p.forward.xyz,normalize(i.ray)));
        let n = log(p.near_far.x);
        let depth = (log(distance)-n)/(log(p.near_far.y)-n)*2.0-1.0;
        if any(front < vec4f(1)) {
            if p.discard_behind != 0u && depth < smallest(front) { discard; }
            compare = depth < largest(exits(i.uv,front)) || any(front >= vec4f(1));
        }
    }
    var error = vec4f(0);
    if compare {
        let depths = textureGather(low,linear_clamp,i.uv);
        error = abs(vec4f(z)-saturate((depths-p.depth.x)/range))/z;
    }
    let threshold = mix(0.0012,0.00004,saturate((z-0.9700000286102295)*33.33336639404297));
    if all(error < vec4f(threshold)) { return Footprint(i.uv,vec4f(0),0,true); }
    let f = fract(i.uv*vec2f(textureDimensions(low))+0.5);
    let sigma = mix(0.0009,0.00006,saturate((z-0.9)*9.999998092651367));
    let w = exp(-(error*error)/(2.0*sigma*sigma))*vec4f(1-f.x,f.x,f.x,1-f.x)*vec4f(f.y,f.y,1-f.y,1-f.y);
    return Footprint(i.uv,w,w.x+w.y+w.z+w.w,false);
}
fn filtered(t: texture_2d<f32>, f: Footprint) -> vec4f {
    if f.bilinear { return linear(t,f.uv); }
    let dims = vec2i(textureDimensions(t));
    let coord = f.uv * vec2f(dims);
    if f.total < 1e-5 { return textureLoad(t,clamp(vec2i(coord),vec2i(0),dims-1),0); }
    let base = vec2i(floor(coord-0.5));
    let a = clamp(base,vec2i(0),dims-1);
    let b = clamp(base+1,vec2i(0),dims-1);
    return (textureLoad(t,vec2i(a.x,b.y),0)*f.weights.x + textureLoad(t,b,0)*f.weights.y
        + textureLoad(t,vec2i(b.x,a.y),0)*f.weights.z + textureLoad(t,a,0)*f.weights.w)/f.total;
}
// D2 and D4 share the same depth test and normalized footprint.
@fragment fn low_high(i: Vertex) -> Moments {
    let f = footprint(i);
    return Moments(filtered(zeroth,f).x,filtered(moments,f).xy,filtered(extra,f));
}
@fragment fn low_high_output(i: Vertex) -> @location(0) vec4f {
    return filtered(weighted,footprint(i));
}
