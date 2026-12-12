// csgo depthtolineardepth b95d5a60; core downsample_depth 24e7366e D16/17.
struct View {
    inverse_vp: mat4x4f,
    eye: vec4f,
    forward: vec4f,
    depth: vec4f,
    rays: array<vec4f, 3>,
    lo: array<vec4f, 16>,
    hi: array<vec4f, 16>,
    origin: array<vec4f, 16>,
    checker: u32,
}
@group(0) @binding(0) var<uniform> v: View;
@group(0) @binding(1) var scene: texture_depth_2d;
@group(0) @binding(2) var atlas: texture_3d<f32>;
@group(0) @binding(3) var linear_clamp: sampler;
const triangle = array(vec2f(-1,-1), vec2f(3,-1), vec2f(-1,3));
struct SceneVertex {
    @builtin(position) pos: vec4f,
    @location(0) ray: vec3f,
    @location(1) clip: vec2f,
}
@vertex fn vs_scene(@builtin(vertex_index) i: u32) -> SceneVertex {
    return SceneVertex(vec4f(triangle[i],0,1), v.rays[i].xyz, triangle[i]);
}
fn distance_z(raw: f32, dir: vec3f) -> f32 {
    let z = saturate((raw - v.depth.x) / (v.depth.y - v.depth.x));
    return 1.0 / ((z * v.depth.z + v.depth.w) * dot(v.forward.xyz, dir));
}
@fragment fn linear_depth(i: SceneVertex) -> @location(0) f32 {
    return distance_z(textureLoad(scene, vec2i(i.pos.xy), 0), normalize(i.ray));
}
fn scaled_z(pixel: vec2i) -> f32 {
    let a = pixel * 2;
    let z = textureLoad(scene, a, 0);
    if v.checker == 0u { return z; }
    let b = min(a + 1, vec2i(textureDimensions(scene)) - 1);
    let r = textureLoad(scene, vec2i(b.x,a.y), 0);
    let s = textureLoad(scene, vec2i(a.x,b.y), 0);
    let t = textureLoad(scene, b, 0);
    return select(max(max(s,t),max(r,z)), min(min(s,t),min(r,z)), ((pixel.x + pixel.y) & 1) == 1);
}
// The renderer stacks padded 34^3 slots on Z instead of native X (smoke_ray.cloud_atlas_uvw).
fn field(id: u32, cell: vec3f) -> vec4f {
    let uv = (cell + 1.0 + vec3f(0,0,34.0*v.origin[id].w)) / vec3f(textureDimensions(atlas));
    return textureSampleLevel(atlas, linear_clamp, uv, 0);
}
fn slab(id: u32, start: vec3f, dir: vec3f) -> vec2f {
    let inv = 1.0 / dir;
    let a = inv * (v.lo[id].xyz - start);
    let b = inv * (v.hi[id].xyz - start);
    let lo = min(a,b);
    let hi = max(a,b);
    return vec2f(max(lo.x,max(lo.y,lo.z)), min(hi.x,min(hi.y,hi.z)));
}
// smoke_volume_mask b14d276f D4, w10c_smoke_volume_mask_vrf:486-628.
fn covered(id: u32, dir: vec3f, limit: f32) -> bool {
    let span = slab(id, v.eye.xyz, dir);
    let begin = max(0.0,span.x);
    if span.x > span.y || begin >= limit { return false; }
    let p = v.eye.xyz + dir*begin - v.origin[id].xyz + 320.0;
    let grid = clamp(p * 0.05, vec3f(0), vec3f(31));
    let step_dir = sign(dir);
    let delta = abs(length(dir) / dir);
    var cell = floor(grid);
    var edge = (step_dir * (cell - grid) + step_dir * 0.5 + 0.5) * delta;
    for (var n = 0; n < 32; n++) {
        if any(cell < vec3f(0)) || any(cell > vec3f(32)) { break; }
        if any(field(id,cell) > vec4f(0)) { return true; }
        if length(cell * 20.0 - p) > min(span.y,limit) - begin { break; }
        let advance = edge <= min(edge.yzx,edge.zxy);
        edge = select(edge, edge + delta, advance);
        cell += select(vec3f(0), step_dir, advance);
    }
    return false;
}
struct Level {
    @location(0) linear: f32,
    @location(1) mask: f32,
    @builtin(frag_depth) raw: f32,
}
@fragment fn scaled_depth_mask(i: SceneVertex) -> Level {
    let z = scaled_z(vec2i(i.pos.xy));
    let far = v.inverse_vp * vec4f(i.clip,1,1);
    let dir = normalize(far.xyz / far.w - v.eye.xyz);
    let limit = distance_z(z,dir);
    var mask = 0u;
    for (var id = 0u; id < u32(v.lo[0].w); id++) {
        if covered(id,dir,limit) { mask |= 1u << id; }
    }
    return Level(distance_z(z,normalize(i.ray)), f32(mask), z);
}

// smoke_volume_depth 36c4d7f5 D0, w10c_smoke_volume_depth_vrf:144-468.
struct Volume {
    projection: mat4x4f,
    translation: vec4f,
    near_origins: array<vec4f, 3>,
    rays: array<vec4f, 3>,
    state: array<vec4f, 16>,
    wave: vec4f,
    cavities: array<vec4f, 5>,
    affected_bits: array<vec4u, 2>,
    clock: f32,
    count: u32,
    time: f32,
    bias: f32,
    noise_mask: vec2u,
    animate: u32,
}
@group(0) @binding(4) var<uniform> vol: Volume;
@group(0) @binding(5) var noise: texture_2d<f32>;
struct VolumeVertex {
    @builtin(position) pos: vec4f,
    @location(0) start: vec3f,
    @location(1) ray: vec3f,
}
@vertex fn vs_volume(@builtin(vertex_index) i: u32) -> VolumeVertex {
    return VolumeVertex(vec4f(triangle[i],0,1),vol.near_origins[i].xyz,normalize(vol.rays[i].xyz));
}
fn density(id: u32, cell: vec3f) -> f32 {
    let s = field(id,cell);
    let pair = mix(s.xz,s.yw,vec2f(vol.state[id].y));
    return max(pair.x,pair.y);
}
fn trace(id: u32, dir: vec3f, start: vec3f, span: f32) -> vec4f {
    let axis = sign(dir);
    let ray = dir + select(vec3f(0),vec3f(1e-5),dir == vec3f(0));
    let delta = abs(1.0/ray);
    var edge = ((select(vec3f(0),vec3f(1),axis > vec3f(0)) - fract(start))*axis
        + select(vec3f(0),vec3f(span),axis == vec3f(0))) * delta;
    var cell = start;
    for (var n = 0; n < 32; n += 2) {
        if any(cell < vec3f(0)) || any(cell > vec3f(32)) { break; }
        var sum = density(id,cell);
        if sum > 0.1 {
            var q = cell;
            for (var j = 0; j < 4; j++) {
                q += ray * 0.8;
                if any(q < vec3f(0)) || any(q > vec3f(32)) { break; }
                let a = q + vec3f(0.3,-0.4,-0.5)*vol.time*1.44;
                let w = sin(a.x*1.22)*0.89 + sin(a.y*1.17)*0.43 + sin(a.z*3.0)*0.2;
                sum += density(id,q)*2.0*saturate(abs(w));
            }
            return vec4f(cell,saturate(sum));
        }
        let advance = select(vec3f(0),vec3f(1),edge <= min(edge.yzx,edge.zxy));
        cell = start + ray*dot(advance,edge);
        edge += advance*delta;
    }
    return vec4f(0);
}

fn attenuate(state: vec4f, hit: vec3f, end: vec3f, value: f32) -> f32 {
    var q = hit;
    var keep = 1.0;
    for (var k = 0u; k < vol.count; k++) {
        if (vol.affected_bits[k/4u][k%4u] & (1u << u32(state.w))) == 0u { continue; }
        let c = vol.cavities[k];
        let age = vol.clock - c.w;
        let d = distance(q,c.xyz);
        if age < state.x - 0.4 && d < 250.0 {
            let onset = pow(1.0-smoothstep(0.0,2.0,age),128.0);
            keep = min(keep,max(smoothstep(200.0,240.0,d+onset*250.0)
                + pow(smoothstep(0.5,5.0,age),1.8),0.0));
            q = mix(q,c.xyz,(1.0-smoothstep(100.0,250.0,d))*step(age*1250.0,d)*(1.0-onset));
        }
    }
    var a = mix(value*0.02,value,keep);
    if vol.wave.w > 0.0 && vol.wave.w < state.x {
        let r = vol.wave.w*3000.0;
        let d = distance(q,vol.wave.xyz);
        let band = smoothstep(0.0,50.0,r-d)*smoothstep(r-20000.0,r-4000.0,d);
        a = mix(a*0.02,a,max(1.0-band,saturate((48.0-distance(hit,end))*(1.0/48.0))));
    }
    return a;
}
@fragment fn volume_depth(i: VolumeVertex) -> @builtin(frag_depth) f32 {
    var first = vec3f(0);
    var found = false;
    var opacity = 0.0;
    for (var id = 0u; id < u32(v.lo[0].w); id++) {
        let span = slab(id,i.start,i.ray);
        if span.x > span.y { continue; }
        let begin = max(0.0,span.x);
        let state = vol.state[id];
        let local = i.start + i.ray*begin - v.origin[id].xyz;
        let scale = select(mix(2.0,1.0,saturate(state.z*2.0)),1.0,state.x > 1.0);
        let h = trace(id,i.ray,clamp((local*scale+320.0)*0.05,vec3f(0),vec3f(31)),span.y-begin);
        if h.w <= 0.0 { continue; }
        if !found {
            first = h.xyz*20.0 - 320.0 + v.origin[id].xyz - i.ray*5.0;
            if dot(i.ray,normalize(first-v.eye.xyz)) < 0.0 { first = i.start + i.ray*5.0; }
            found = true;
        }
        let a = (h.w+0.3)*saturate(state.z+select(0.0,0.5,state.x > 1.0));
        let t = attenuate(state,first,i.start+i.ray*span.y,a);
        opacity += mix(t,saturate((t-0.7)*10.0),state.z);
        if opacity > 1.0 { opacity = 1.0; break; }
    }
    let n = textureLoad(noise,vec2u(i.pos.xy) & vol.noise_mask,0).y;
    let phase = select(0.0,vol.time*0.618034,vol.animate != 0u);
    if !found || fma(opacity,2.0,-1.5) + fract(n+phase) < 0.0 { discard; }
    let clip = (vec4f(first-4.0,1.0)+vol.translation)*vol.projection;
    return clip.z/clip.w + vol.bias*0.1;
}
