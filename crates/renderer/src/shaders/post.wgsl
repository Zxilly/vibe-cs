// Fullscreen CS2 Multi-Pass Post-Process Composite + Isolated Fire Bloom Injection.
struct PostUniforms {
    // [p, q, r, s] of the authored CS2 VPOST filmic curve
    tone_curve: vec4<f32>,
    // [u, 2.8 (ENGINE_EXPOSURE_FACTOR), white, gain]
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
    let x = min(max(hdr, vec3<f32>(0.0)) * post.tone_range.y, vec3<f32>(post.tone_range.z));
    let num = x * (post.tone_curve.x * x + post.tone_curve.y);
    let den = max(x * (post.tone_curve.z * x + post.tone_curve.w) + post.tone_range.x, vec3<f32>(1e-6));
    return clamp((num / den) * post.tone_range.w, vec3<f32>(0.0), vec3<f32>(1.0));
}

// Additive injection of isolated smoke-occluded fire/HE bloom radiance into bloom mip 0
// (`968dc392:sourceBloom.ts` `effectsBloom` / `fireBloomSmoke.ts`).
@fragment
fn fs_add_fire_bloom(in: VsOut) -> @location(0) vec4<f32> {
    let fire_rad = max(textureSampleLevel(hdr_tex, hdr_sampler, in.uv, 0.0).rgb, vec3<f32>(0.0));
    return vec4<f32>(min(fire_rad, vec3<f32>(65504.0)), 1.0);
}

// ── Full Multi-Pass Post-Process Composite (SourceBloom + Auto-Exposure + Filmic Tonemap + 3D LUT + Letterbox) ──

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
    // [vignette_start, vignette_end, vignette_strength, grain_strength]
    vignette: vec4<f32>,
    // [local_contrast, chromatic_aberration, grain_time, dither_strength]
    effects: vec4<f32>,
};

@group(1) @binding(0) var<uniform> comp: CompositeUniforms;
@group(1) @binding(1) var bloom_tex: texture_2d<f32>;
@group(1) @binding(2) var exposure_tex: texture_2d<f32>;
@group(1) @binding(3) var lut_tex: texture_3d<f32>;
@group(1) @binding(4) var lut_sampler: sampler;

fn linear_to_srgb(linear_col: vec3<f32>) -> vec3<f32> {
    let clamped = max(linear_col, vec3<f32>(0.0));
    let hi = pow(clamped, vec3<f32>(1.0 / 2.4)) * 1.055 - vec3<f32>(0.055);
    let lo = clamped * 12.92;
    return select(hi, lo, clamped <= vec3<f32>(0.0031308));
}

fn lut_texel(c: vec3<i32>) -> vec3<f32> {
    let last = vec3<i32>(textureDimensions(lut_tex, 0)) - vec3<i32>(1);
    return textureLoad(lut_tex, clamp(c, vec3<i32>(0), last), 0).rgb;
}

// Exact 6-tetrahedron interpolation over the LUT lattice, as CS2 `colorcorrection_ps`
// grades: each cube cell splits along its main diagonal so neutral ramps stay neutral.
fn sample_lut_tetrahedral(display: vec3<f32>) -> vec3<f32> {
    let n = i32(textureDimensions(lut_tex, 0).x);
    // VRF post_processing.frag.slang:113 with PostProcessRenderer.cs:411-412: the texel-centre UVW is
    // saturate(c) * (1 - 1/N) + 0.5/N (lut_info.xy); times N minus half a texel it is the lattice
    // coordinate c * (N - 1). R indexes x (fastest), B indexes z (ScenePostProcessVolume.cs:603-606).
    let uvw = clamp(display, vec3<f32>(0.0), vec3<f32>(1.0)) * comp.lut_info.x + vec3<f32>(comp.lut_info.y);
    let scaled = clamp(uvw * f32(n) - vec3<f32>(0.5), vec3<f32>(0.0), vec3<f32>(f32(max(n - 1, 0))));
    let base = vec3<i32>(min(floor(scaled), vec3<f32>(f32(max(n - 2, 0)))));
    let f = scaled - vec3<f32>(base);
    let c000 = lut_texel(base);
    let c111 = lut_texel(base + vec3<i32>(1, 1, 1));
    if (f.r >= f.g) {
        if (f.g >= f.b) {
            let c100 = lut_texel(base + vec3<i32>(1, 0, 0));
            let c110 = lut_texel(base + vec3<i32>(1, 1, 0));
            return c000 + f.r * (c100 - c000) + f.g * (c110 - c100) + f.b * (c111 - c110);
        }
        if (f.r >= f.b) {
            let c100 = lut_texel(base + vec3<i32>(1, 0, 0));
            let c101 = lut_texel(base + vec3<i32>(1, 0, 1));
            return c000 + f.r * (c100 - c000) + f.b * (c101 - c100) + f.g * (c111 - c101);
        }
        let c001 = lut_texel(base + vec3<i32>(0, 0, 1));
        let c101 = lut_texel(base + vec3<i32>(1, 0, 1));
        return c000 + f.b * (c001 - c000) + f.r * (c101 - c001) + f.g * (c111 - c101);
    }
    if (f.b > f.g) {
        let c001 = lut_texel(base + vec3<i32>(0, 0, 1));
        let c011 = lut_texel(base + vec3<i32>(0, 1, 1));
        return c000 + f.b * (c001 - c000) + f.g * (c011 - c001) + f.r * (c111 - c011);
    }
    if (f.b > f.r) {
        let c010 = lut_texel(base + vec3<i32>(0, 1, 0));
        let c011 = lut_texel(base + vec3<i32>(0, 1, 1));
        return c000 + f.g * (c010 - c000) + f.b * (c011 - c010) + f.r * (c111 - c011);
    }
    let c010 = lut_texel(base + vec3<i32>(0, 1, 0));
    let c110 = lut_texel(base + vec3<i32>(1, 1, 0));
    return c000 + f.g * (c010 - c000) + f.r * (c110 - c010) + f.b * (c111 - c110);
}

fn scene_luma(rgb: vec3<f32>) -> f32 {
    return dot(rgb, vec3<f32>(0.2125, 0.7154, 0.0721));
}

fn log_luma(rgb: vec3<f32>) -> f32 {
    return log2(max(scene_luma(max(rgb, vec3<f32>(0.0))), 1e-4));
}

fn local_contrast_log_blur(uv: vec2<f32>, center: f32) -> f32 {
    // Staggered 12-tap radial quadrature of a broad Gaussian mixture over unthresholded scene HDR:
    // the same 4/12/28 px rings and 0.1/0.2/0.3/0.4 weights (identical radial moments) as the old
    // 3x8 kernel, but 4 taps per ring with each ring rotated (0, 45, 22.5 deg) so the union still
    // covers 12 directions at half the full-res texture fetches.
    let axes = array<vec2<f32>, 4>(
        vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(-1.0, 0.0), vec2<f32>(0.0, -1.0),
    );
    let ring_rot = array<vec2<f32>, 3>(
        vec2<f32>(1.0, 0.0), vec2<f32>(0.707107, 0.707107), vec2<f32>(0.923880, 0.382683),
    );
    let radii = array<f32, 3>(4.0, 12.0, 28.0);
    let weights = array<f32, 3>(0.2, 0.3, 0.4);
    let texel = 1.0 / vec2<f32>(textureDimensions(hdr_tex, 0));
    let inset = min(texel * 0.5, (post.aperture.zw - post.aperture.xy) * 0.5);
    let uv_min = post.aperture.xy + inset;
    let uv_max = post.aperture.zw - inset;
    var blur = center * 0.1;
    for (var ring = 0u; ring < 3u; ring += 1u) {
        let c = ring_rot[ring];
        var sum = 0.0;
        for (var d = 0u; d < 4u; d += 1u) {
            let a = axes[d];
            let dir = vec2<f32>(a.x * c.x - a.y * c.y, a.x * c.y + a.y * c.x);
            let tap_uv = clamp(uv + dir * radii[ring] * texel, uv_min, uv_max);
            sum += log_luma(textureSampleLevel(hdr_tex, hdr_sampler, tap_uv, 0.0).rgb);
        }
        blur += sum * (weights[ring] / 4.0);
    }
    return blur;
}

// Valve-style screen-space triangular dither (Vlachos, "Advanced VR Rendering", GDC 2015) applied in
// display code space right before 8-bit quantization. Interleaved gradient noise plus an independent
// hash sum to a zero-mean triangular PDF strictly inside (-0.5, +0.5) LSB, so exact black/white still
// quantize to 0/255 and mean luminance is unchanged. Spatial-only (no time term) for repeatable frames.
fn screen_space_dither(pix: vec2<f32>) -> f32 {
    let p = floor(pix);
    let ign = fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
    let hash = fract(sin(dot(p, vec2<f32>(12.9898, 78.233))) * 43758.5453);
    return (ign + hash - 1.0) * (0.49 / 255.0);
}

// Animated hash grain in [-0.5, 0.5].
fn grain_noise(pix: vec2<f32>, t: f32) -> f32 {
    let h = fract(sin(dot(vec3<f32>(pix, floor(t * 60.0)), vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
    return h - 0.5;
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    if (post.post_flags.x > 0.5) {
        if (in.uv.x < post.aperture.x || in.uv.x > post.aperture.z || in.uv.y < post.aperture.y || in.uv.y > post.aperture.w) {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }
    }

    var hdr = textureSampleLevel(hdr_tex, hdr_sampler, in.uv, 0.0).rgb;
    // VPOST chromatic aberration: radial red/blue split of the HDR scene.
    if (comp.effects.y > 0.0) {
        let shift = (in.uv - vec2<f32>(0.5)) * (comp.effects.y * 0.02);
        hdr.r = textureSampleLevel(hdr_tex, hdr_sampler, in.uv - shift, 0.0).r;
        hdr.b = textureSampleLevel(hdr_tex, hdr_sampler, in.uv + shift, 0.0).b;
    }
    var scene = max(hdr, vec3<f32>(0.0));
    if (comp.effects.x > 0.0) {
        let center = log_luma(scene);
        let detail = center - local_contrast_log_blur(in.uv, center);
        scene *= exp2(clamp(comp.effects.x * detail, -2.0, 2.0));
    }

    let auto_exp = select(
        comp.exposure_info.x,
        textureLoad(exposure_tex, vec2<i32>(0, 0), 0).r,
        comp.exposure_info.z > 0.5,
    );
    let frame_exposure = auto_exp * comp.exposure_info.y;
    scene = scene * frame_exposure;
    var exposed = scene * (1.0 - comp.bloom_weights.w);
    var screen_bloom = vec3<f32>(0.0);
    if (comp.exposure_info.w > 0.5) {
        let bloom_uv = min(in.uv, comp.bloom_uv.zw) * comp.bloom_uv.xy;
        let bl = max(textureSampleLevel(bloom_tex, hdr_sampler, bloom_uv, 0.0).rgb, vec3<f32>(0.0));
        // CS2 bloom is thresholded from the exposed scene (g_bBloomExposed, BloomRenderer.cs:60;
        // PostProcessRenderer.cs:386), so BLUR adds it at unit exposure (frag.slang:157-159), ADD is
        // never re-exposed (frag.slang:162) and SCREEN gets the exposure a second time (frag.slang:183).
        exposed = exposed + bl * comp.bloom_weights.z;
        exposed = exposed + bl * comp.bloom_weights.x;
        let bloom_screen_col = bl * frame_exposure;
        screen_bloom = clamp((bloom_screen_col * 1.035) / (bloom_screen_col + vec3<f32>(0.187)), vec3<f32>(0.0), vec3<f32>(1.0)) * comp.bloom_weights.y;
    }

    // CS2 VPOST filmic rational tonemap curve (exposure + user bias already applied above via bias_scale; tone_range.y is fixed 2.8).
    let linear_mapped = cs2_filmic_tonemap(exposed);
    let tonemapped = linear_to_srgb(linear_mapped);
    var display = tonemapped + screen_bloom - tonemapped * screen_bloom;

    // 3D LUT colour correction after tonemap + sRGB encode + screen bloom (frag.slang:179-193).
    // lut_info.z is the ungraded share (1 - weight, post_readback.rs:327), so this equals VRF's
    // mix(c, LUT(c), weight) (frag.slang:115).
    if (comp.lut_info.w > 0.5) {
        let graded = sample_lut_tetrahedral(display);
        display = mix(graded, display, comp.lut_info.z);
    }

    // VPOST vignette: radial darkening between start and end.
    if (comp.vignette.z > 0.0) {
        let radius = length(in.uv * 2.0 - vec2<f32>(1.0));
        let ramp = clamp((radius - comp.vignette.x) / max(comp.vignette.y - comp.vignette.x, 1e-4), 0.0, 1.0);
        display = display * (1.0 - comp.vignette.z * ramp);
    }
    // VPOST film grain after grading.
    if (comp.vignette.w > 0.0) {
        display = display + vec3<f32>(grain_noise(in.pos.xy, comp.effects.z) * comp.vignette.w);
    }

    // Optional view fade (flashbang / round fade).
    if (comp.fade_color.a > 0.0) {
        let faded = mix(comp.fade_color.rgb, comp.fade_color.rgb * display, comp.misc.w);
        display = mix(display, faded, comp.fade_color.a);
    }

    let final_rgb = pow(max(display, vec3<f32>(0.0)), vec3<f32>(comp.misc.z));
    // effects.w = dither strength (1 = +/-0.49 LSB triangular, 0 = off); neutral across channels.
    let dithered = final_rgb + vec3<f32>(screen_space_dither(in.pos.xy) * comp.effects.w);
    return vec4<f32>(clamp(dithered, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
