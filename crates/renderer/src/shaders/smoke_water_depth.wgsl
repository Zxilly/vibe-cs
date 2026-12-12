// write_smoke_depth_water_reflection fc7723f4; w10c_smoke_write_depth_water_vrf D0.
struct Params {
    world_to_view: mat4x4f,
    depth: vec4f,
    eye: vec4f,
    forward: vec4f,
    coefficients: vec4f,
    noise_mask: vec2u,
    force_mixed: u32,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var zeroth: texture_2d<f32>;
@group(0) @binding(2) var noise: texture_2d<f32>;
@group(0) @binding(3) var half_depth: texture_2d<f32>;
@group(0) @binding(4) var quarter_depth: texture_2d<f32>;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0,1);
}
@fragment fn water_depth(@builtin(position) pos: vec4f) -> @builtin(frag_depth) f32 {
    let pixel = vec2u(pos.xy);
    let b0 = textureLoad(zeroth,select(pixel,pixel/2u,p.force_mixed != 0u),0).x;
    if b0 <= 0.0 { return 1.0; }
    let threshold = mix(0.8,textureLoad(noise,pixel & p.noise_mask,0).x,0.2);
    if 1.0 - exp(-b0) <= threshold { return 1.0; }
    let z = min(textureLoad(half_depth,pixel/2u,0).x,textureLoad(quarter_depth,pixel/4u,0).x);
    if z == 2.0 { return 1.0; }
    let near_log = log(p.depth.z);
    let distance = exp((z+1.0)*0.5*(log(p.depth.w)-near_log)+near_log)*1.04+70.0;
    let view_z = (p.world_to_view * vec4f(p.eye.xyz + p.forward.xyz*distance,1)).z;
    let c = p.coefficients.xyz;
    return saturate((c.x/view_z-c.z)/c.y)*(p.depth.y-p.depth.x)+p.depth.x;
}
