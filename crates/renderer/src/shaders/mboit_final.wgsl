// mboitfinal 065dd963, SID 0 D0/2/8/16, equal-size point samples.
@group(0) @binding(0) var weighted: texture_2d<f32>;
@group(0) @binding(1) var zeroth: texture_2d<f32>;
@group(0) @binding(2) var hi_res: texture_2d<f32>;
@group(0) @binding(3) var mask: texture_2d<f32>;

@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0,1);
}
fn resolve(pixel: vec2i, additional_weight: f32) -> vec4f {
    let c = textureLoad(weighted,pixel,0);
    let a = 1.0-exp(-textureLoad(zeroth,pixel,0).x);
    return vec4f(c.rgb*(a/(c.a+additional_weight+1e-5)),select(a,1.0,a >= 0.9999));
}
@fragment fn final_main(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return resolve(vec2i(pos.xy),0.0);
}
@fragment fn final_hi(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let pixel = vec2i(pos.xy);
    return resolve(pixel,textureLoad(hi_res,pixel,0).a);
}
@fragment fn cover_gaps(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let directions = array(vec2i(-1,0),vec2i(1,0),vec2i(0,-1),vec2i(0,1));
    var sum = vec4f(0);
    var count = 0;
    for (var i = 0; i < 4; i++) {
        for (var j = 1; j < 4; j++) {
            let xy = vec2i(pos.xy)+directions[i]*j;
            if any(xy < vec2i(0)) || any(xy >= vec2i(textureDimensions(mask))) { break; }
            if textureLoad(mask,xy,0).x == 0.0 {
                sum += textureLoad(weighted,xy,0);
                count++;
                break;
            }
        }
    }
    if count == 0 { return vec4f(0.5,0.5,0.5,1); }
    return sum/f32(count);
}
@fragment fn opaque(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return vec4f(textureLoad(weighted,vec2i(pos.xy),0).xyz,1);
}
