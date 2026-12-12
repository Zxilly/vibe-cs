// csgo_refract:fa6fcfcc (PS S0..23 D0), VS 4ff94bf6. The framebuffer
// copy is sampled at distorted UV. OpaqueRefractDepth is the Z attachment,
// not an extra color-displacement or rejection input at that UV.
struct Params {
    clip_from_world: mat4x4<f32>,
    world_from_local: mat4x4<f32>,
    viewport: vec4<f32>,
    rect: vec4<f32>,
    uv_transform: vec4<f32>,
    secondary_scale: vec2<f32>,
    refract_scale: f32,
    combos: u32,
    tint: vec4<f32>,
    eye_and_scale: vec4<f32>,
    fog_color_bias: vec4<f32>,
    fog_params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var normal: texture_2d<f32>;
@group(0) @binding(3) var secondary: texture_2d<f32>;
@group(0) @binding(4) var tint_map: texture_2d<f32>;
@group(0) @binding(5) var scene_sampler: sampler;
@group(0) @binding(6) var material_sampler: sampler;

struct Surface {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) secondary_uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) color: vec4<f32>,
}

@vertex
fn vs_main(@location(0) pos: vec3<f32>, @location(2) uv: vec2<f32>,
           @location(8) color: vec4<f32>) -> Surface {
    let world = params.world_from_local * vec4(pos, 1.0);
    var out: Surface;
    out.position = params.clip_from_world * world;
    out.world = world.xyz;
    out.uv = uv * params.uv_transform.xy + params.uv_transform.zw;
    // VS writes (v,u) to zw; PS reads wz.
    out.secondary_uv = uv * params.secondary_scale;
    out.color = select(vec4(1.0), color, (params.combos & 1u) != 0u);
    return out;
}

fn copy_rgb(uv: vec2<f32>) -> vec3<f32> {
    return textureSample(scene, scene_sampler, uv).rgb;
}

@fragment
fn fs_main(in: Surface) -> @location(0) vec4<f32> {
    let primary = textureSample(normal, material_sampler, in.uv);
    var n = primary.rgb * 2.0 - 1.0;
    if (params.combos & 2u) != 0u {
        let n2 = textureSample(secondary, material_sampler, in.secondary_uv).rgb * 2.0 - 1.0;
        n = normalize(n + n2);
    }
    let screen = (in.position.xy - params.viewport.xy) * params.viewport.zw;
    let offset = n.xy * ((primary.a * params.refract_scale) * in.color.a);
    let uv = mix(params.rect.xy, params.rect.zw, screen + offset);
    if (params.combos & 16u) != 0u {
        let src = textureSample(scene, scene_sampler, uv);
        let d = distance(in.world, params.eye_and_scale.xyz);
        let f = saturate(d * params.fog_params.x + params.fog_color_bias.w);
        let weight = saturate(min(params.fog_params.y, pow(f, params.fog_params.z)));
        return vec4(mix(src.rgb, params.fog_color_bias.rgb, weight) * params.eye_and_scale.w, src.a);
    }
    var tint = params.tint.rgb;
    if (params.combos & 4u) != 0u {
        tint = (tint * 2.0) * textureSample(tint_map, material_sampler, in.uv).rgb;
    }
    var rgb: vec3<f32>;
    if (params.combos & 8u) != 0u {
        // S_BLUR: fixed normalized UV offsets, not inverse target dimensions.
        let lo = -0.0009765625;
        let hi = 0.001953125;
        rgb = copy_rgb(uv + vec2(lo, lo)) * 0.4444443881511688
            + copy_rgb(uv + vec2(hi, lo)) * 0.2222221940755844
            + copy_rgb(uv + vec2(lo, hi)) * 0.2222221940755844
            + copy_rgb(uv + vec2(hi, hi)) * 0.1111110970377922;
    } else {
        rgb = copy_rgb(uv);
    }
    return vec4(rgb * (tint * in.color.rgb), in.color.a * primary.a);
}
