// spritecard Vulkan VS static 144, dynamic 0, camera-facing trail branch.
// The position and tangent sums retain the order in the reflected SPIR-V.
fn spritecard_trail_vertex(
    points: array<vec4<f32>, 4>,
    eye: vec3<f32>,
    corner: vec2<f32>,
) -> vec3<f32> {
    let p0 = points[0];
    let p1 = points[1];
    let p2 = points[2];
    let p3 = points[3];
    let half_y = corner.y * 0.5;
    let t = half_y + 0.5;
    let t2 = t * t;
    let half_t3 = t * (t2 * 0.5);
    let center = p1.xyz + (
        p2.xyz * (t * 0.5) + (
            p0.xyz * (t * -0.5) + (
                p3.xyz * (t2 * -0.5) + (
                    p2.xyz * (t2 * 2.0) + (
                        p1.xyz * (t2 * -2.5) + (
                            p0.xyz * t2 + (
                                p3.xyz * half_t3 + (
                                    p2.xyz * (half_t3 * -3.0) + (
                                        p1.xyz * (half_t3 * 3.0) + p0.xyz * -half_t3
                                    )
                                )
                            )
                        )
                    )
                )
            )
        )
    );
    let derivative_t2 = (3.0 * t) * t;
    let tangent = p2.xyz * 0.5 + (
        p0.xyz * -0.5 + (
            p3.xyz * (-0.5 - half_y) + (
                p2.xyz * (t * 4.0) + (
                    p1.xyz * (t * -5.0) + (
                        p0.xyz * (t * 2.0) + (
                            p3.xyz * (derivative_t2 * 0.5) + (
                                p2.xyz * (derivative_t2 * -1.5) + (
                                    p1.xyz * (derivative_t2 * 1.5) + p0.xyz * (derivative_t2 * -0.5)
                                )
                            )
                        )
                    )
                )
            )
        )
    );
    let width = 0.5 * (
        ((2.0 * p1.w) + ((p2.w - p0.w) * t)) +
        ((((2.0 * p0.w) - (5.0 * p1.w)) + (4.0 * p2.w)) - p3.w) * t2 +
        ((((3.0 * p1.w) - p0.w) - (3.0 * p2.w)) + p3.w) * (t2 * t)
    );
    let side = cross(tangent, eye - center);
    if dot(side, side) == 0.0 { return center; }
    return center + (normalize(side) * width) * corner.x;
}

// VS144 default UV branch before the sheet frame rectangle transform.
fn spritecard_trail_uv(corner: vec2<f32>, crop_and_flip: vec4<f32>) -> vec2<f32> {
    let local = corner * (crop_and_flip.zw * 2.0 - vec2(1.0));
    return (local * vec2(0.5, -0.5)) * (vec2(1.0) - crop_and_flip.xy) + vec2(0.5);
}

// VS144 converts the SHEET crop bounds from frame space to atlas space before
// applying the two frame rectangles. The same input frame bounds serve both rows.
fn spritecard_trail_sheet_uv(
    uv: vec4<f32>,
    first: vec4<f32>,
    second: vec4<f32>,
    frame_bounds: vec4<f32>,
) -> vec4<f32> {
    let frame_size = frame_bounds.zw - frame_bounds.xy;
    let first_scale = (first.zw - first.xy) / frame_size;
    let second_scale = (second.zw - second.xy) / frame_size;
    let first_min = first.xy - frame_bounds.xy * first_scale;
    let second_min = second.xy - frame_bounds.xy * second_scale;
    return vec4(
        first_min + uv.xy * ((first_min + first_scale) - first_min),
        second_min + uv.zw * ((second_min + second_scale) - second_min),
    );
}

// PS1536 tests the relevant bit of int(_m3.z) before the ClampV flag.
fn spritecard_trail_sample(
    tex: texture_2d<f32>,
    repeat_uv: sampler,
    clamp_v: sampler,
    clamp_uv: sampler,
    uv: vec2<f32>,
    clamp_both: bool,
    flags: u32,
) -> vec4<f32> {
    if clamp_both {
        return textureSample(tex, clamp_uv, uv);
    }
    if (flags & 16384u) != 0u {
        return textureSample(tex, clamp_v, uv);
    }
    return textureSample(tex, repeat_uv, uv);
}

// PS1536 consumes the frame weights emitted by VS144 in input_4.xy.
// For this reflected variant the weighted-luminance path is unreachable:
// its predicate compares (flags & 65536u) to 1u.
fn spritecard_trail_frames(
    tex: texture_2d<f32>,
    repeat_uv: sampler,
    clamp_v: sampler,
    clamp_uv: sampler,
    packed_uv: vec4<f32>,
    frame_weight: f32,
    perspective_w: f32,
    clamp_both: bool,
    modulate_base: bool,
    flags: u32,
) -> vec4<f32> {
    let u_scale = select(1.0 / perspective_w, 1.0, (flags & 262144u) != 0u);
    let first = spritecard_trail_sample(
        tex, repeat_uv, clamp_v, clamp_uv,
        vec2(packed_uv.x * u_scale, packed_uv.y), clamp_both, flags,
    );
    let second = spritecard_trail_sample(
        tex, repeat_uv, clamp_v, clamp_uv,
        vec2(packed_uv.z * u_scale, packed_uv.w), clamp_both, flags,
    );
    let bias = select(vec4(0.0), vec4(0.005859375, 0.009765625, 0.005859375, 0.0), modulate_base);
    let base = first - bias;
    if (flags & 32768u) != 0u && frame_weight > -1.0 && (flags & 1024u) != 0u {
        return mix(base, second - bias, frame_weight);
    }
    return base;
}

// PS1536 D_DEPTH_FEATHERING. depth_range corresponds to PerView.m1/m2,
// inverse_depth to PerView.m0.zw, and feather to PixelControls.m1.xy.
fn spritecard_trail_feather(
    alpha: f32,
    sampled_alpha: f32,
    scene_depth: f32,
    world: vec3<f32>,
    eye: vec3<f32>,
    forward: vec3<f32>,
    depth_range: vec2<f32>,
    inverse_depth: vec2<f32>,
    feather: vec2<f32>,
    texture_depth_scale: f32,
) -> f32 {
    let ray = world - eye;
    let z = saturate((scene_depth - depth_range.x) / (depth_range.y - depth_range.x));
    let scene_world = eye + ray * (1.0 / ((z * inverse_depth.x + inverse_depth.y) * dot(forward, ray)));
    let distance_to_surface = distance(world, scene_world);
    let texture_depth = (1.0 - sampled_alpha) * (feather.y * texture_depth_scale);
    return alpha * saturate((distance_to_surface - texture_depth - feather.x) / (feather.y - feather.x));
}

// PS1536 regular output with modulation and fog disabled. The signed output
// control selects premultiplication and scales the output alpha independently.
fn spritecard_trail_blend_output(rgb: vec3<f32>, alpha: f32, output_control: f32) -> vec4<f32> {
    return vec4(rgb * mix(alpha, 1.0, saturate(-output_control)), alpha * abs(output_control));
}

// spritecard PS static 1536. Inputs are the base and second texture after
// the shader's channel selection and frame blending.
fn spritecard_trail_layer_mix(
    base: vec4<f32>,
    layer: vec4<f32>,
    blend_mode: u32,
    weight: f32,
) -> vec4<f32> {
    var combined: vec4<f32>;
    switch blend_mode {
        case 0u: { combined = base * layer; }
        case 1u: { combined = base * (layer * 2.0); }
        case 3u: { combined = base + layer; }
        case 4u: { combined = base - layer; }
        case 5u: { combined = (base + layer) * 0.5; }
        case 6u: {
            let luminance = dot(layer.xyz, vec3(
                0.2125000059604644775390625,
                0.7153999805450439453125,
                0.07209999859333038330078125,
            ));
            combined = vec4(base.xyz * luminance, layer.w);
        }
        default: { combined = layer; }
    }
    return max(mix(base, combined, weight), vec4(0.0));
}
