use super::{
    GroundFireSystem,
    emit_soot::SOOT_MAX_PARTICLES,
    types::{FireKind, FireShaderKind, GroundFireInput},
};
use crate::gpu::GpuContext;

fn soot_for(kind: FireKind) -> Vec<[f32; 4]> {
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let mut fire = GroundFireSystem::new_procedural(&gpu, 1);
    let mut input = GroundFireInput::new(7, kind, [0.0, 0.0, 0.0], 3.0);
    input.flames_source = vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0], [0.0, 40.0, 0.0]];
    fire.update(&[input], None, None, 3.0);
    fire.particles()
        .iter()
        .filter(|p| p.shader_kind == FireShaderKind::Soot)
        .map(|p| p.color)
        .collect()
}

#[test]
fn molotov_emits_premultiplied_dark_soot_plumes() {
    let soot = soot_for(FireKind::Molotov);
    assert!(
        !soot.is_empty(),
        "active molotov must emit KIND_SOOT particles"
    );
    assert!(soot.len() <= SOOT_MAX_PARTICLES);
    for c in &soot {
        // `molotovEndSmoke` color / `color_fade` x render_tint (39/255) stays dark in linear space:
        // the brightest sourced channel is linear(252) * 39/255 ~= 0.149 at end of life.
        assert!(
            c[0] < 0.15 && c[1] < 0.15 && c[2] < 0.15,
            "soot too bright: {c:?}"
        );
        assert!(c[3] > 0.0 && c[3] <= 0.352_941 + 1e-4);
    }
    assert!(FireShaderKind::Soot.is_outline_alpha_pass());
    assert!((FireShaderKind::Soot.cover() - 1.0).abs() < f32::EPSILON);
    let incendiary = soot_for(FireKind::Incendiary);
    assert!(
        !incendiary.is_empty(),
        "active incendiary must emit lighter KIND_SOOT particles"
    );
}

#[test]
fn fire_wgsl_soot_branch_is_premultiplied_and_parses() {
    let src = include_str!("../shaders/fire.wgsl");
    assert_eq!(FireShaderKind::Soot as u32, 11);
    assert!(src.contains("const KIND_SOOT: u32 = 11u;"));
    assert!(src.contains("} else if (kind == KIND_SOOT) {"));
    // Building the procedural fire system creates every `fire.wgsl` pipeline (naga/wgpu validation;
    // an invalid module aborts via the uncaptured-error handler).
    let gpu = GpuContext::new(None).expect("headless Vulkan GPU context");
    let _fire = GroundFireSystem::new_procedural(&gpu, 1);
}
