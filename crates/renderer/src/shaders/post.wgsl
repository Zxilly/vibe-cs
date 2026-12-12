// Fullscreen CS2 Multi-Pass Post-Process Composite + Isolated Fire Bloom Injection.
struct PostUniforms {
    // [shoulder, linear strength, linear angle, toe strength] of the authored CS2 VPOST filmic curve
    tone_curve: vec4<f32>,
    // [toe numerator, toe denominator, white, gain]
    tone_range: vec4<f32>,
    // [aperture_x0, aperture_y0, aperture_x1, aperture_y1] in normalized [0, 1] UV
    aperture: vec4<f32>,
    post_flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniforms;
@group(0) @binding(1) var hdr_tex: texture_2d<f32>;
@group(0) @binding(2) var hdr_sampler: sampler;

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

fn cs2_filmic_tonemap(hdr: vec3<f32>) -> vec3<f32> {
    // csgo post_process PS static 0, dynamic 0.
    let x = min(hdr * 2.8, vec3<f32>(post.tone_range.z));
    let shoulder = x * post.tone_curve.x;
    let num = x * (shoulder + vec3<f32>(post.tone_curve.z * post.tone_curve.y))
        + vec3<f32>(post.tone_curve.w * post.tone_range.x);
    let den = x * (shoulder + vec3<f32>(post.tone_curve.y))
        + vec3<f32>(post.tone_curve.w * post.tone_range.y);
    return (num / den - vec3<f32>(post.tone_range.x / post.tone_range.y)) * post.tone_range.w;
}

struct CompositeUniforms {
    // [bloom_uv_scale_x, bloom_uv_scale_y, bloom_uv_clamp_x, bloom_uv_clamp_y]
    bloom_uv: vec4<f32>,
    // [norm_add, norm_screen, norm_blur, blur_strength]
    bloom_weights: vec4<f32>,
    // [fixed_exposure, bias_scale, has_auto_exposure, has_bloom]
    exposure_info: vec4<f32>,
    // [lut_scale, lut_offset, lut_default_weight, has_lut]
    lut_info: vec4<f32>,
    // [render_w, render_h, gamma_ratio, fade_mode]
    misc: vec4<f32>,
    // [fade_r, fade_g, fade_b, fade_a]
    fade_color: vec4<f32>,
};

@group(1) @binding(0) var<uniform> comp: CompositeUniforms;
@group(1) @binding(1) var bloom_tex: texture_2d<f32>;
@group(1) @binding(2) var exposure_tex: texture_2d<f32>;
@group(1) @binding(3) var lut_tex: texture_3d<f32>;
@group(1) @binding(4) var lut_sampler: sampler;

fn linear_to_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let hi = pow(linear_col, vec3<f32>(0.41666666)) * 1.055 - vec3<f32>(0.055);
    let lo = linear_col * 12.92;
    return select(hi, lo, linear_col <= vec3<f32>(0.0031308));
}

fn apply_color_correction(display: vec3<f32>) -> vec3<f32> {
    // csgo post_process PS static 0, dynamic 12 (display output).
    let uvw = saturate(display) * comp.lut_info.x + vec3<f32>(comp.lut_info.y);
    let graded = textureSampleLevel(lut_tex, lut_sampler, uvw, 0.0).rgb;
    return mix(graded, display, comp.lut_info.z);
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    if (post.post_flags.x > 0.5) {
        if (in.uv.x < post.aperture.x || in.uv.x > post.aperture.z || in.uv.y < post.aperture.y || in.uv.y > post.aperture.w) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }

    let hdr = textureSampleLevel(hdr_tex, hdr_sampler, in.uv, 0.0).rgb;
    let auto_exp = select(
        comp.exposure_info.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        comp.exposure_info.z > 0.5,
    );
    let frame_exposure = auto_exp * comp.exposure_info.y;
    // post_processing PS SID 0, D_COLORBUFFER_TONEMAPSPACE=2. RCAS, when
    // enabled, has already expanded the packed samples before sharpening.
    var scene = hdr * frame_exposure;
    if (post.post_flags.y != 0.0) {
        scene = hdr;
        if (post.post_flags.z != 0.0) {
            scene = hdr * (1.0 / (1.0 - max(hdr.x, max(hdr.y, hdr.z))));
        }
    }
    var exposed = scene * (1.0 - comp.bloom_weights.w);
    var screen_bloom = vec3<f32>(0.0);
    if (comp.exposure_info.w > 0.5) {
        let bloom_uv = min(in.uv, comp.bloom_uv.zw) * comp.bloom_uv.xy;
        let bl = textureSampleLevel(bloom_tex, hdr_sampler, bloom_uv, 0.0).rgb;
        // Dynamic 408 omits exposure on blur but retains it on screen bloom.
        if (post.post_flags.y != 0.0) {
            exposed = exposed + bl * comp.bloom_weights.z;
        } else {
            exposed = exposed + bl * (comp.bloom_weights.z * frame_exposure);
        }
        exposed = exposed + bl * comp.bloom_weights.x;
        let bloom_screen_col = bl * frame_exposure;
        screen_bloom = saturate((bloom_screen_col / (bloom_screen_col + vec3<f32>(0.187))) * 1.035)
            * comp.bloom_weights.y;
    }

    // The filmic curve applies to the exposed scene with linear bloom.
    let linear_mapped = cs2_filmic_tonemap(exposed);
    let tonemapped = linear_to_srgb(linear_mapped);
    var display = tonemapped + screen_bloom - tonemapped * screen_bloom;

    // The display-output combo grades after the OETF and screen bloom.
    if (comp.lut_info.w > 0.5) {
        display = apply_color_correction(display);
    }

    // Optional view fade (flashbang / round fade).
    if (comp.fade_color.a > 0.0) {
        let faded = mix(comp.fade_color.rgb, comp.fade_color.rgb * display, comp.misc.w);
        display = mix(display, faded, comp.fade_color.a);
    }

    let final_rgb = pow(display, vec3<f32>(comp.misc.z));
    return vec4<f32>(final_rgb, 1.0);
}
