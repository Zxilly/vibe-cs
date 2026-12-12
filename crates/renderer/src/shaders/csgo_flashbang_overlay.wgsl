// CS2 Render Graph #48: Official `csgo_flashbang_overlay` (`6a69fccf`, `client.dll` RVA `0x11e3937`).
// Provenance: `csgo_flashbang_overlay_vulkan_50_ps.vcs` (SID 0, D=0..4) VRF/SPIRV-Cross decompile:
//   s_shot  = srgb_eotf(saturate(g_flFlashbangScreenshotAlpha))
//   s_flash = srgb_eotf(saturate(g_flFlashbangAlpha))
//   output  = float4(pow(clamp(g_tFlashbangFrame.SampleLevel(g_sPointClamp, uv, 0).rgb, 0, 1), 2.2) * s_shot * 4.0 + s_flash, 0.0)

struct CsgoFlashbangUniforms {
    // x: g_flFlashbangAlpha, y: g_flFlashbangScreenshotAlpha, zw: PerViewConstantBuffer_t._m0.xy (inv_viewport)
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fb: CsgoFlashbangUniforms;
@group(0) @binding(1) var g_t_flashbang_frame: texture_2d<f32>;
@group(0) @binding(2) var g_s_point_clamp: sampler;
@group(0) @binding(3) var g_t_scene_frame: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VsOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return out;
}

// Verbatim IEC 61966-2-1 sRGB EOTF from `csgo_flashbang_overlay_vulkan_50_ps.vcs`.
fn cs2_srgb_eotf_scalar(v: f32) -> f32 {
    let s = saturate(v);
    if (s <= 0.04045) {
        return s * 0.07739938;
    }
    return pow(s * 0.94786733 + 0.05213270, 2.4);
}

fn cs2_srgb_eotf_vec3(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        cs2_srgb_eotf_scalar(c.x),
        cs2_srgb_eotf_scalar(c.y),
        cs2_srgb_eotf_scalar(c.z),
    );
}

fn cs2_linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let clamped = max(c, vec3<f32>(0.0));
    let hi = pow(clamped, vec3<f32>(0.41666666)) * 1.055 - vec3<f32>(0.055);
    let lo = clamped * 12.92;
    return saturate(select(hi, lo, clamped <= vec3<f32>(0.0031308)));
}

fn compute_flashbang_linear(frag_xy: vec2<f32>) -> vec3<f32> {
    let uv = frag_xy * fb.params.zw;
    let s_shot = cs2_srgb_eotf_scalar(fb.params.y);
    let s_flash = cs2_srgb_eotf_scalar(fb.params.x);
    let captured = clamp(
        textureSampleLevel(g_t_flashbang_frame, g_s_point_clamp, uv, 0.0).rgb,
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
    return (pow(captured, vec3<f32>(2.2)) * s_shot) * 4.0 + vec3<f32>(s_flash);
}

// Verbatim `csgo_flashbang_overlay_vulkan_50_ps.vcs` additive output (`a = 0.0`, blend ONE + ONE).
@fragment
fn fs_flashbang_additive(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(compute_flashbang_linear(in.pos.xy), 0.0);
}

// Display-space Rgba8Unorm composite when target is non-sRGB-view LDR.
@fragment
fn fs_flashbang_srgb_composite(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.pos.xy * fb.params.zw;
    let scene = textureSampleLevel(g_t_scene_frame, g_s_point_clamp, uv, 0.0).rgb;
    let linear = cs2_srgb_eotf_vec3(scene) + compute_flashbang_linear(in.pos.xy);
    return vec4<f32>(cs2_linear_to_srgb(linear), 1.0);
}
