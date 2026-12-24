//! Wave 10C-2a contracts: live ShadowSystem CSM on the volumetric smoke (official
//! `w10c_smoke_volume_cs_vrf.vfx:32205-32385`), server-clock ray jitter, and the
//! official HE carve constants shared by the smoke shadow projection.

use super::pipeline::smoke_ray_wgsl_source;
use crate::{
    actor_cosmetics_gpu::ActorPbrPipelines,
    gpu::GpuContext,
    map_lighting_gpu::MapFullPipelines,
    shadows_gpu::{ShadowSystem, create_shadow_sample_bgl},
};

const SMOKE_RAY: &str = include_str!("../shaders/smoke_ray.wgsl");
const SMOKE_SHADOW_PROJECT: &str = include_str!("../shaders/smoke_shadow_project.wgsl");

/// Real engine `ShadowSystem` whose `@group(3)` bind group feeds the smoke raymarch pass.
pub(super) fn test_shadow_system(gpu: &GpuContext) -> ShadowSystem {
    let layout = create_shadow_sample_bgl(&gpu.device);
    let actors = ActorPbrPipelines::new(gpu, &layout);
    let maps = MapFullPipelines::new(gpu, &layout);
    ShadowSystem::new(gpu, &maps.depth_material_bgl, &actors.material_bgl)
}

#[test]
#[cfg(windows)]
fn smoke_shadow_depth_compiles_with_dx12_fxc() {
    // Vulkan-first hosts normally never send fs_sun through FXC. It checks
    // depth returns after a discarded ray differently from Naga's validator.
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    let gpu = match GpuContext::from_instance(wgpu::Instance::new(desc), None) {
        Ok(gpu) => gpu,
        Err(crate::gpu::GpuError::NoAdapter) => return,
        Err(error) => panic!("DX12 device creation failed: {error}"),
    };
    assert_eq!(gpu.backend, wgpu::Backend::Dx12);
    eprintln!("DX12 FXC adapter {}", gpu.adapter_name);
    let _shadows = test_shadow_system(&gpu);
}

#[test]
fn smoke_ray_with_shadow_sample_module_validates_with_naga() {
    let src = smoke_ray_wgsl_source();
    let module = wgpu::naga::front::wgsl::parse_str(&src)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
    wgpu::naga::valid::Validator::new(
        wgpu::naga::valid::ValidationFlags::all(),
        wgpu::naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
}

#[test]
fn smoke_ray_ports_official_csm_sun_shadow_term() {
    // vfx:31447 `_1470[4]` and vfx:31448 `_289[25]` verbatim.
    assert!(SMOKE_RAY.contains(
        "const SMOKE_CSM_KERNEL_RADIUS: array<f32, 4> = array<f32, 4>(0.004999999888241291046142578125, \
         0.0024999999441206455230712890625, 0.0003124999930150806903839111328125, \
         0.00015624999650754034519195556640625);"
    ));
    assert!(
        SMOKE_RAY.contains(
            "    vec2<f32>(-0.9786980152130126953125, -0.088412098586559295654296875),\n"
        )
    );
    assert!(
        SMOKE_RAY
            .contains("    vec2<f32>(0.991882026195526123046875, -0.65733802318572998046875),\n")
    );
    // vfx:32273-32322 25-tap sum * 0.04 for `m5.x >= 0.6`, 9-tap below (vfx:32244).
    assert!(SMOKE_RAY.contains("for (var i: i32 = 0; i < 25; i = i + 1) {"));
    assert!(SMOKE_RAY.contains("if (p.x >= 0.0 && p.y >= 0.0 && p.x <= 1.0 && p.y <= 1.0) {"));
    assert!(SMOKE_RAY.contains("return sum * 0.039999999105930328369140625;"));
    assert!(SMOKE_RAY.contains("if (opacity < 0.60000002384185791015625) {"));
    assert!(SMOKE_RAY.contains("if (corners == 0.0 || corners == 1.0) {"));
    // Forward-Z LessEqual ShadowSystem convention: bias subtracted, dynamic+static min per tap.
    assert!(SMOKE_RAY.contains("return saturate(uvz.z - SUN_CONSTANT_BIAS_TEXELS * max(shadow_u.sun_cascade_params[c].y, 1e-9));"));
    assert!(SMOKE_RAY.contains("return min(dyn_lit, static_lit);"));
    // Cascade blend with next cascade 9-tap (1.0 past the last), 1.0 with no cascades (vfx:32385).
    assert!(SMOKE_RAY.contains("vis = mix(next_vis, vis, edge_fade);"));
    assert!(SMOKE_RAY.contains(
        "if (u32(shadow_u.sun_right_mode.w + 0.5) == 0u || count == 0) {\n        return 1.0;"
    ));
    // vfx:32387-32390: sun_vis = sun * lpv.w * csm at the HE and noise displaced position `_13734`.
    assert!(SMOKE_RAY.contains("let sun_lpv = sun * lpv.w; // _22438"));
    assert!(SMOKE_RAY.contains("csm_vis = smoke_csm_visibility(displaced, c.aabb_max.w);"));
    assert!(SMOKE_RAY.contains("sun_vis = sun_lpv * mix(0.25, 1.0, csm_vis);"));
}

#[test]
fn smoke_gpu_samples_blue_noise_with_replay_time() {
    assert!(
        include_str!("../shaders/smoke_field.wgsl")
            .contains("@binding(4) var blue_noise: texture_2d<f32>")
    );
    assert!(SMOKE_RAY.contains("textureLoad(blue_noise, vec2<i32>(noise_pixel), 0).x;"));
    assert!(SMOKE_RAY.contains("let clock = scene.clouds[0].state.w;"));
    assert!(SMOKE_RAY.contains("fract(blue + clock * 0.61803399)"));
    assert!(!SMOKE_RAY.contains("frame.counts.w"));
}

#[test]
fn smoke_shadow_projection_uses_official_he_carve_constants() {
    use super::{
        SMOKE_HE_CORE_RADIUS, SMOKE_HE_FEATHER_RADIUS, SMOKE_HE_INFLUENCE_RADIUS,
        SMOKE_HE_RESIDUAL_DENSITY,
    };
    assert_eq!(
        [
            SMOKE_HE_CORE_RADIUS,
            SMOKE_HE_FEATHER_RADIUS,
            SMOKE_HE_INFLUENCE_RADIUS,
            SMOKE_HE_RESIDUAL_DENSITY
        ],
        [200.0, 240.0, 250.0, 0.02]
    );
    for line in [
        "const HE_CORE_RADIUS: f32 = 200.0;",
        "const HE_FEATHER_RADIUS: f32 = 240.0;",
        "const HE_INFLUENCE_RADIUS: f32 = 250.0;",
        "const HE_RESIDUAL_DENSITY: f32 = 0.02;",
    ] {
        assert!(SMOKE_SHADOW_PROJECT.contains(line), "{line}");
    }
}

#[test]
fn smoke_ray_ports_new_visuals_lpv_saturation_ao_and_rim_terms() {
    // sm02a2.vfx:1335-1432: LPV irradiance RGB->HSV, S = saturate(S * 1.1), HSV->RGB before the ambient term.
    assert!(SMOKE_RAY.contains("let sat = saturate(s * 1.10000002384185791015625);"));
    assert!(SMOKE_RAY.contains("let lpv_rgb = smoke_lpv_ambient_rgb(lpv.xyz);"));
    assert!(
        SMOKE_RAY.contains("normalize(lpv_rgb + vec3<f32>(0.001)) * min(length(lpv_rgb), 4.0)")
    );
    // sm02a2.vfx:1434 uses PVL.m5 unclamped; the [0, 1] clamp belongs to the sm0122.vfx:840 combo.
    assert!(SMOKE_RAY.contains("let sun_rgb = frame.sun_color.rgb;"));
    assert!(!SMOKE_RAY.contains("saturate(frame.sun_color.rgb)"));
    // sm02a2.vfx:648 `_20845 = saturate(saturate((d - 0.01) * 1.0101)) * m5.x`.
    assert!(
        SMOKE_RAY.contains("let opacity = saturate((density - 0.01) * 1.010101) * c.aabb_max.w;")
    );
    assert!(!SMOKE_RAY.contains("saturate(2.0 * c.aabb_max.w - 0.5)"));
    // sm02a2.vfx:647/1438 contact AO and :1459-1470 sums, folded in at :2799; rim light at :2798/:2803.
    assert!(SMOKE_RAY.contains(
        "let ao = smoothstep(0.0, 0.2, material + 0.3) * (saturate((16.0 - ao_dist) / 16.0) * d * 6.0 * 0.06);"
    ));
    assert!(SMOKE_RAY.contains("ao_sum += ao * weight;"));
    assert!(SMOKE_RAY.contains("sun_sum += sun_vis * weight;"));
    assert!(SMOKE_RAY.contains("let ao_k = saturate(ao_sum - acc.w * 0.2);"));
    assert!(
        SMOKE_RAY
            .contains("let rim = pow(saturate(dot(world_to_source(rd), src_sun)), 4.0) * 0.25;")
    );
    assert!(
        SMOKE_RAY
            .contains("let rim_gain = (rim + pow(rim, 50.0) * 8.0) * (1.0 - sqrt(acc.w)) * acc.w;")
    );
}
