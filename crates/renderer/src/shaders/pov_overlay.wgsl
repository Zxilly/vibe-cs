// CS2 First-Person POV Optics & Flashbang Overlay Shader (wgpu / Vulkan + DX12).
// Entry points:
// - `vs_fullscreen`: full-screen triangle with top-left (0, 0) -> bottom-right (1, 1) UVs.
// - `fs_sniper_scope`: AWP / SSG08 / SCAR20 / G3SG1 scope mask, curved-lens reticle with velocity /
//   inaccuracy blur, specular glass sheen, and radial chromatic rim fringe.
// - `fs_rifle_sight`: AUG / SG553 illuminated optic (ring + center dot) with glass vignette,
//   look-lag parallax sway, and a masked/darkened eyepiece periphery.
// - `fs_flash_overlay`: CS2 `csgo_flashbang_overlay_pc_50_ps` white blind + captured afterimage blend.

struct PovOverlayUniforms {
    // xy: aperture_scale (width / lens_size, height / lens_size), z: opacity, w: blur (0..1)
    scope_params: vec4<f32>,
    // x: line_blur_width, y: flash_alpha, z: screenshot_alpha, w: unused
    extra_params: vec4<f32>,
    // rgb: rifle sight dot color in display sRGB [0, 1], a: unused
    dot_color: vec4<f32>,
    // x: low_hp, y: damage, z: underwater, w: inside-smoke intensity (0..1)
    screen_fx: vec4<f32>,
    // x: damage source yaw relative to view (rad, +right), y: time_sec
    screen_fx_extra: vec4<f32>,
    // xy: normalized look-lag sway [-1, 1] (x right, y up) for reticle parallax, zw: unused
    optic_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> overlay: PovOverlayUniforms;
@group(0) @binding(1) var tex_scope_circle: texture_2d<f32>;
@group(0) @binding(2) var tex_scope_lens: texture_2d<f32>;
@group(0) @binding(3) var tex_scope_line_blur: texture_2d<f32>;
@group(0) @binding(4) var tex_scene_frame: texture_2d<f32>;
@group(0) @binding(5) var tex_flash_frame: texture_2d<f32>;
@group(0) @binding(6) var samp_clamp: sampler;

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VertexOutput {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[idx];
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(p, 0.0, 1.0);
    // Top-left (0, 0) to bottom-right (1, 1) matching screen-space UV conventions.
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

fn srgb_eotf(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    let high = pow(clamped * 0.94786733 + vec3<f32>(0.05213270), vec3<f32>(2.4));
    let low = clamped * 0.07739938;
    return select(high, low, clamped <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    let high = pow(clamped, vec3<f32>(1.0 / 2.4)) * 1.055 - vec3<f32>(0.055);
    let low = clamped * 12.92;
    return clamp(select(high, low, clamped <= vec3<f32>(0.0031308)), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Soft upper-left glass sheen direction shared by both optics.
const SHEEN_DIR: vec2<f32> = vec2<f32>(-0.6, -0.8);

@fragment
fn fs_sniper_scope(in: VertexOutput) -> @location(0) vec4<f32> {
    let opacity = overlay.scope_params.z;
    let blur = overlay.scope_params.w;
    let center = in.uv - vec2<f32>(0.5);
    let p = center * overlay.scope_params.xy;
    let fw_p = max(fwidth(p), vec2<f32>(1e-6));

    if (opacity <= 0.0) {
        return vec4<f32>(0.0);
    }

    let lens_uv = clamp(p + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let mask = textureSampleLevel(tex_scope_circle, samp_clamp, lens_uv, 0.0).a;
    let lens = textureSampleLevel(tex_scope_lens, samp_clamp, lens_uv, 0.0);
    // r = 1 at the aperture rim.
    let r = length(p) * 2.0;

    // Retain authored glass rim while leaving central scene un-dimmed.
    let glass = lens.a * smoothstep(0.65, 0.97, r);

    // Lens curvature: the reticle is seen through a mildly barrel-magnified coordinate, and
    // drifts against the look lag (parallax) before settling on the bore axis.
    let curved = p * (1.0 - 0.06 * r * r) - overlay.optic_params.xy * 0.012;

    // Anti-aliased 1-pixel reticle lines.
    let pixel_dist = abs(curved) / fw_p;
    let sharp = clamp(1.0 - min(pixel_dist.x, pixel_dist.y), 0.0, 1.0) * 0.65;
    var stroke = sharp;
    if (blur > 0.0) {
        let blur_w = max(overlay.extra_params.x, 1e-4);
        let vert_uv = clamp(vec2<f32>(curved.x / blur_w + 0.5, lens_uv.y), vec2<f32>(0.0), vec2<f32>(1.0));
        let horz_uv = clamp(vec2<f32>(curved.y / blur_w + 0.5, lens_uv.x), vec2<f32>(0.0), vec2<f32>(1.0));
        let vert = textureSampleLevel(tex_scope_line_blur, samp_clamp, vert_uv, 0.0).a;
        let horz = textureSampleLevel(tex_scope_line_blur, samp_clamp, horz_uv, 0.0).a;
        stroke = mix(sharp, max(vert, horz) * 0.70, blur);
    }

    let clear = (1.0 - mask) * (1.0 - stroke);
    let inside = 1.0 - smoothstep(0.97, 1.0, r);

    // Specular glass reflection: broad sheen plus a thin crescent highlight inside the rim.
    let toward = max(dot(normalize(p + vec2<f32>(1e-5)), SHEEN_DIR), 0.0);
    let sheen = smoothstep(0.15, 0.95, dot(p * 2.0, SHEEN_DIR)) * 0.05;
    let crescent = smoothstep(0.80, 0.92, r) * (1.0 - smoothstep(0.92, 0.98, r)) * toward * 0.10;
    // Radial chromatic fringe hugging the rim: warm outer edge, cool inner edge.
    let warm = smoothstep(0.90, 0.96, r) * vec3<f32>(0.20, 0.05, 0.0);
    let cool = smoothstep(0.84, 0.90, r) * (1.0 - smoothstep(0.90, 0.95, r)) * vec3<f32>(0.0, 0.05, 0.14);
    let spec = (vec3<f32>(sheen + crescent) * vec3<f32>(0.85, 0.92, 1.0) + warm + cool) * inside;

    let premult_rgb = lens.rgb * glass * clear + spec * clear * (1.0 - glass);
    let alpha = 1.0 - clear * (1.0 - glass);
    return vec4<f32>(premult_rgb, alpha) * opacity;
}

@fragment
fn fs_rifle_sight(in: VertexOutput) -> @location(0) vec4<f32> {
    let opacity = overlay.scope_params.z;
    let blur = overlay.scope_params.w;
    let center = in.uv - vec2<f32>(0.5);
    let p = center * overlay.scope_params.xy;
    let fw = max(fwidth(p).x, 1e-6);

    if (opacity <= 0.0) {
        return vec4<f32>(0.0);
    }

    // Clean eyepiece mask (radius 0.5 lens units): the periphery is the darkened scope body.
    let radius = length(p);
    let aperture = 1.0 - smoothstep(0.5 - fw, 0.5 + fw, radius);
    let body = (1.0 - aperture) * mix(0.62, 0.9, smoothstep(0.5, 0.95, radius));
    // Glass vignette toward the eyepiece edge.
    let vignette = smoothstep(0.28, 0.5, radius) * 0.42 * aperture;

    // Illuminated reticle (ring + center dot) with parallax drift against the look lag.
    let rp = p - overlay.optic_params.xy * 0.035;
    let rr = length(rp);
    let soft = fw * (1.0 + 3.0 * blur);
    let ring_half = max(0.0045, fw * 0.75);
    let ring = 1.0 - smoothstep(ring_half - soft * 0.5, ring_half + soft * 0.5, abs(rr - 0.075));
    let dot_r = max(0.0085, fw * 1.2);
    let core = 1.0 - smoothstep(dot_r - soft * 0.5, dot_r + soft * 0.5, rr);
    let glow = exp(-0.5 * pow(rr / (dot_r * 2.5 + soft), 2.0)) * mix(0.12, 0.22, blur);
    let reticle = min(max(ring * mix(0.9, 0.55, blur), core) + glow, 1.0) * aperture;
    let tint = mix(overlay.dot_color.rgb, vec3<f32>(1.0), core * 0.3 * (1.0 - blur));

    // Subtle specular glass sheen inside the eyepiece.
    let sheen = smoothstep(0.1, 0.5, dot(p, SHEEN_DIR)) * 0.04 * aperture;

    let dark = clamp(body + vignette, 0.0, 1.0);
    let rgb = tint * reticle + vec3<f32>(sheen) * (1.0 - dark);
    let alpha = dark + reticle * (1.0 - dark);
    return vec4<f32>(rgb, alpha) * opacity;
}

@fragment
fn fs_flash_overlay(in: VertexOutput) -> @location(0) vec4<f32> {
    let scene = textureSampleLevel(tex_scene_frame, samp_clamp, in.uv, 0.0).rgb;
    let flash_alpha = overlay.extra_params.y;
    let screenshot_alpha = overlay.extra_params.z;

    var screenshot = vec3<f32>(0.0);
    if (screenshot_alpha > 0.0) {
        screenshot = textureSampleLevel(tex_flash_frame, samp_clamp, in.uv, 0.0).rgb;
    }

    let flash_contrib = pow(clamp(screenshot, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2.2))
        * 4.0
        * srgb_eotf(vec3<f32>(screenshot_alpha))
        + srgb_eotf(vec3<f32>(flash_alpha));
    let linear = srgb_eotf(scene) + flash_contrib;
    return vec4<f32>(linear_to_srgb(linear), 1.0);
}

// First-person screen states: underwater, inside smoke, low HP, directional damage.
@fragment
fn fs_screen_fx(in: VertexOutput) -> @location(0) vec4<f32> {
    let fx = overlay.screen_fx;
    let t = overlay.screen_fx_extra.y;
    var uv = in.uv;
    if fx.z > 0.0 {
        let wave = vec2<f32>(
            sin(uv.y * 23.0 + t * 2.3) + 0.5 * sin(uv.y * 41.0 - t * 3.1),
            cos(uv.x * 19.0 + t * 1.7),
        );
        uv = clamp(uv + wave * 0.0035 * fx.z, vec2<f32>(0.0), vec2<f32>(1.0));
    }
    var c = srgb_eotf(textureSampleLevel(tex_scene_frame, samp_clamp, uv, 0.0).rgb);
    let luma_w = vec3<f32>(0.2126, 0.7152, 0.0722);
    if fx.z > 0.0 {
        let graded = vec3<f32>(dot(c, luma_w)) * vec3<f32>(0.35, 0.85, 0.8) * 0.85 + c * vec3<f32>(0.05, 0.2, 0.22);
        c = mix(c, graded, fx.z);
    }
    if fx.w > 0.0 {
        let gray = vec3<f32>(dot(c, luma_w));
        let crushed = clamp((gray - 0.18) * 0.35 + 0.18, vec3<f32>(0.0), vec3<f32>(1.0)) * vec3<f32>(0.9, 0.9, 0.92);
        c = mix(c, crushed, fx.w);
    }
    let centered = in.uv * 2.0 - 1.0;
    let edge = smoothstep(0.45, 1.35, length(centered));
    if fx.x > 0.0 {
        c = mix(c, vec3<f32>(dot(c, luma_w)), 0.6 * fx.x);
        let pulse = 0.75 + 0.25 * sin(t * 6.2831853 * 0.9);
        c = mix(c, vec3<f32>(0.45, 0.0, 0.0), edge * 0.35 * fx.x * pulse);
    }
    if fx.y > 0.0 {
        let yaw = overlay.screen_fx_extra.x;
        let dir = vec2<f32>(sin(yaw), -cos(yaw));
        let toward = max(dot(normalize(centered + vec2<f32>(1e-5)), dir), 0.0);
        let mask = edge * smoothstep(0.2, 1.0, toward);
        c = mix(c, vec3<f32>(0.6, 0.0, 0.0), clamp(mask * fx.y * 0.85, 0.0, 1.0));
    }
    return vec4<f32>(linear_to_srgb(c), 1.0);
}
