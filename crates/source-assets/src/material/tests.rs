//! Material parameters built in code: no game bytes are involved. `real_map`
//! checks the materials of an installed map.

mod real_map;

use super::*;
use crate::{
    map_scene::{BorderMode, Channel, Softness},
    test_support::kv3::object,
};

const IDENTITY: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

#[derive(Default)]
struct Fixture {
    ints: Vec<(&'static str, i64)>,
    attributes: Vec<(&'static str, i64)>,
    floats: Vec<(&'static str, f64)>,
    vectors: Vec<(&'static str, [f64; 4])>,
    textures: Vec<(&'static str, &'static str)>,
}

impl Fixture {
    fn classify(self, shader: &str) -> Result<ResolvedMaterial> {
        fn list<T>(items: Vec<(&str, T)>, key: &str, value: impl Fn(T) -> Kv3Value) -> Kv3Value {
            Kv3Value::Array(
                items
                    .into_iter()
                    .map(|(name, item)| {
                        object(vec![
                            ("m_name", Kv3Value::String(name.to_owned())),
                            (key, value(item)),
                        ])
                    })
                    .collect(),
            )
        }
        classify(&object(vec![
            ("m_shaderName", Kv3Value::String(format!("{shader}.vfx"))),
            (
                "m_intParams",
                list(self.ints, "m_nValue", Kv3Value::Integer),
            ),
            (
                "m_intAttributes",
                list(self.attributes, "m_nValue", Kv3Value::Integer),
            ),
            (
                "m_floatParams",
                list(self.floats, "m_flValue", Kv3Value::Float),
            ),
            (
                "m_vectorParams",
                list(self.vectors, "m_value", |value| {
                    Kv3Value::Array(value.into_iter().map(Kv3Value::Float).collect())
                }),
            ),
            (
                "m_textureParams",
                list(self.textures, "m_pValue", |path: &str| {
                    Kv3Value::String(path.to_owned())
                }),
            ),
        ]))
    }

    fn surface(self, shader: &str) -> SurfaceMaterial {
        match self.classify(shader).expect("classify") {
            ResolvedMaterial::Surface(surface) => surface,
            ResolvedMaterial::Skip(reason) => panic!("skipped: {reason:?}"),
        }
    }
}

fn colored(ints: &[(&'static str, i64)]) -> Fixture {
    Fixture {
        ints: ints.to_vec(),
        textures: vec![("g_tColor", "materials/a.vtex")],
        ..Fixture::default()
    }
}

#[test]
fn opaque_material_ignores_a_stored_alpha_reference() {
    let surface = Fixture {
        floats: vec![("g_flAlphaTestReference", 0.25), ("g_flOpacityScale", 0.5)],
        ..colored(&[])
    }
    .surface("csgo_vertexlitgeneric");
    assert_eq!(
        surface,
        SurfaceMaterial {
            shader: "csgo_vertexlitgeneric".to_owned(),
            color_texture: Some("materials/a.vtex".to_owned()),
            ..SurfaceMaterial::default()
        }
    );
}

#[test]
fn switches_select_cutout_translucency_and_blend_modes() {
    let cutout = Fixture {
        floats: vec![("g_flAlphaTestReference", 0.25)],
        ..colored(&[("F_ALPHA_TEST", 1), ("F_RENDER_BACKFACES", 1)])
    }
    .surface("csgo_foliage");
    assert_eq!(cutout.alpha, AlphaMode::Cutout { reference: 0.25 });
    assert!(cutout.two_sided);
    assert!(!cutout.keep_back_normals);
    assert_eq!(
        colored(&[("F_ALPHA_TEST", 1)])
            .surface("csgo_complex")
            .alpha,
        AlphaMode::Cutout { reference: 0.5 }
    );

    let overlay = Fixture {
        floats: vec![("g_flAlphaTestReference", 0.01), ("g_flOpacityScale", 0.5)],
        ..colored(&[("F_TRANSLUCENT", 1), ("F_OVERLAY", 1)])
    }
    .surface("csgo_lightmappedgeneric");
    assert_eq!(
        (overlay.alpha, overlay.opacity, overlay.overlay),
        (AlphaMode::Blend, 0.5, true)
    );
    assert_eq!(
        colored(&[("F_ADDITIVE_BLEND", 1), ("F_TRANSLUCENT", 1)])
            .surface("csgo_complex")
            .alpha,
        AlphaMode::Additive
    );

    for (mode, expected) in [
        (0, AlphaMode::Opaque),
        (1, AlphaMode::Blend),
        (2, AlphaMode::Cutout { reference: 0.5 }),
        (3, AlphaMode::Mod2x),
        (4, AlphaMode::Additive),
        (5, AlphaMode::Multiply),
        (6, AlphaMode::Multiply),
    ] {
        let surface = colored(&[("F_BLEND_MODE", mode)]).surface("csgo_static_overlay");
        assert_eq!(surface.alpha, expected, "mode {mode}");
        assert!(surface.overlay);
    }
    assert!(
        colored(&[("F_BLEND_MODE", 7)])
            .classify("csgo_static_overlay")
            .is_err()
    );
}

#[test]
fn each_shader_picks_how_fog_meets_it() {
    let fog = |shader: &str, ints: &[(&'static str, i64)]| colored(ints).surface(shader).fog;
    for (mode, expected) in [
        (1, FogMode::Tint),
        (3, FogMode::Mod2x),
        (4, FogMode::Tint),
        (5, FogMode::Tint),
        (6, FogMode::Tint),
    ] {
        assert_eq!(
            fog("csgo_static_overlay", &[("F_BLEND_MODE", mode)]),
            expected,
            "overlay {mode}"
        );
    }
    for (mode, expected) in [
        (0, FogMode::Tint),
        (1, FogMode::Fade),
        (2, FogMode::Tint),
        (3, FogMode::Premixed),
        (4, FogMode::Fade),
        (5, FogMode::Fade),
    ] {
        assert_eq!(
            fog("csgo_unlitgeneric", &[("F_BLEND_MODE", mode)]),
            expected,
            "unlit {mode}"
        );
    }
    // The premixed mode only ever meets a mod2x blend, and draws without the
    // opacity scale.
    let premixed = Fixture {
        floats: vec![("g_flOpacityScale", 0.5)],
        ..colored(&[("F_BLEND_MODE", 3)])
    }
    .surface("csgo_unlitgeneric");
    assert_eq!((premixed.alpha, premixed.opacity), (AlphaMode::Mod2x, 1.0));
    assert_eq!(
        fog("csgo_unlitgeneric", &[("F_TRANSLUCENT", 1)]),
        FogMode::Tint
    );
    assert_eq!(fog("csgo_decalmodulate", &[]), FogMode::Tint);
    assert_eq!(
        fog("csgo_complex", &[("F_ADDITIVE_BLEND", 1)]),
        FogMode::Fade
    );
    assert_eq!(
        fog("csgo_effects", &[("F_ADDITIVE_BLEND", 1)]),
        FogMode::Fade
    );
    assert_eq!(
        fog("csgo_vertexlitgeneric", &[("F_ADDITIVE_BLEND", 1)]),
        FogMode::Tint
    );
    let glass = Fixture {
        textures: vec![("g_tGlassDust", "materials/dust.vtex")],
        ..Fixture::default()
    };
    assert_eq!(glass.surface("csgo_glass").fog, FogMode::Glass);
    // Glass fog belongs to the pane's blend; an additive pane is tinted.
    let additive_glass = Fixture {
        ints: vec![("F_ADDITIVE_BLEND", 1)],
        textures: vec![("g_tGlassDust", "materials/dust.vtex")],
        ..Fixture::default()
    };
    assert_eq!(additive_glass.surface("csgo_glass").fog, FogMode::Tint);
}

#[test]
fn tints_multiply_in_linear_space() {
    let surface = Fixture {
        vectors: vec![
            ("g_vColorTint", [0.5, 1.0, 0.0, 0.0]),
            ("g_vLayer1Tint", [0.5, 0.5, 1.0, 0.0]),
        ],
        floats: vec![("g_flModelTintAmount", 0.25)],
        ..colored(&[])
    }
    .surface("csgo_lightmappedgeneric");
    let half = srgb_to_linear(0.5);
    assert!((half - 0.214).abs() < 0.001);
    for (actual, expected) in surface.tint.into_iter().zip([half * half, half, 0.0]) {
        assert!((actual - expected).abs() < 1e-6);
    }
    assert!((surface.model_tint_amount - 0.25).abs() < f32::EPSILON);
    assert!(
        colored(&[("F_NOTINT", 1)])
            .surface("csgo_vertexlitgeneric")
            .model_tint_amount
            .abs()
            < f32::EPSILON
    );
}

#[test]
fn layered_shaders_use_their_first_layer_and_its_transform() {
    let environment = Fixture {
        textures: vec![("g_tColor1", "one.vtex"), ("g_tColor2", "two.vtex")],
        vectors: vec![("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0])],
        ..Fixture::default()
    }
    .surface("csgo_environment_blend");
    assert_eq!(environment.color_texture.as_deref(), Some("one.vtex"));
    assert_eq!(environment.blend, None);
    near(environment.uv, [2.0, 0.0, 0.0, 0.0, 3.0, 0.0]);

    let transformed = Fixture {
        vectors: vec![("g_vLayer1TexCoordScale", [2.0, 4.0, 0.0, 0.0])],
        ..colored(&[("F_TEXTURETRANSFORMS", 1)])
    }
    .surface("csgo_lightmappedgeneric");
    // Scaled about the centre.
    near(transformed.uv, [2.0, 0.0, -0.5, 0.0, 4.0, -1.5]);
}

/// The expected rows are VRF's `TexCoordXform` and `SecondaryTexCoordXform`
/// (`utils.slang`) at a quarter turn.
#[test]
fn base_textures_turn_as_the_shaders_transform_them() {
    let complex = Fixture {
        floats: vec![("g_flTexCoordRotation", 90.0)],
        vectors: vec![
            ("g_vTexCoordScale", [2.0, 3.0, 0.0, 0.0]),
            ("g_vTexCoordOffset", [0.25, 0.0, 0.0, 0.0]),
        ],
        ..colored(&[])
    }
    .surface("csgo_complex");
    // Scaled about the origin, turned about the centre.
    near(complex.uv, [0.0, -3.0, 1.25, 2.0, 0.0, 0.0]);

    let lightmapped = |transforms: i64| {
        Fixture {
            floats: vec![("g_flLayer1TexCoordRotation", 90.0)],
            vectors: vec![("g_vLayer1TexCoordScale", [2.0, 4.0, 0.0, 0.0])],
            ..colored(&[("F_TEXTURETRANSFORMS", transforms)])
        }
        .surface("csgo_lightmappedgeneric")
        .uv
    };
    // Both about the centre.
    near(lightmapped(1), [0.0, -4.0, 2.5, 2.0, 0.0, 1.5]);
    near(lightmapped(0), IDENTITY);
}

#[test]
fn glass_draws_its_dust_and_black_surfaces_need_no_texture() {
    let glass = Fixture {
        textures: vec![
            ("g_tGlassTintColor", "tint.vtex"),
            ("g_tGlassDust", "dust.vtex"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_glass");
    assert_eq!(glass.color_texture.as_deref(), Some("dust.vtex"));
    assert_eq!(glass.alpha, AlphaMode::Blend);

    let black = Fixture::default().surface("csgo_black_unlit");
    assert_eq!(black.color_texture, None);
    assert_eq!(black.tint.map(f32::to_bits), [0; 3]);

    assert!(Fixture::default().classify("csgo_unknown").is_err());
}

#[test]
fn skips_surfaces_that_are_not_drawn() {
    let tool = Fixture {
        attributes: vec![("tools.toolsmaterial", 1)],
        ..Fixture::default()
    };
    for (fixture, shader, reason) in [
        (tool, "csgo_unlitgeneric", SkipReason::Tool),
        (Fixture::default(), "sky", SkipReason::Sky),
        (Fixture::default(), "sky_occluder", SkipReason::Sky),
        (
            colored(&[("F_DEPTH_FEATHER", 1)]),
            "csgo_effects",
            SkipReason::DepthFeather,
        ),
        // A mode that does not step through the material's own grid.
        (
            colored(&[("F_TEXTURE_ANIMATION", 1), ("F_TEXTURE_ANIMATION_MODE", 1)]),
            "csgo_static_overlay",
            SkipReason::Animated,
        ),
    ] {
        assert_eq!(
            fixture.classify(shader).expect("classify"),
            ResolvedMaterial::Skip(reason)
        );
    }
}

#[test]
fn missing_materials_are_skips_and_tools_need_not_ship() {
    for (name, reason) in [
        ("materials/tools/toolsclip.vmat", SkipReason::Tool),
        ("materials/de_x/wall.vmat", SkipReason::NotInstalled),
    ] {
        assert_eq!(
            resolve(name, None).expect("resolve"),
            ResolvedMaterial::Skip(reason)
        );
    }
}

#[test]
fn keeps_back_face_normals_only_on_two_sided_lit_surfaces() {
    let keep =
        |ints: &[(&'static str, i64)], shader| colored(ints).surface(shader).keep_back_normals;
    let both = [
        ("F_RENDER_BACKFACES", 1),
        ("F_DONT_FLIP_BACKFACE_NORMALS", 1),
    ];
    assert!(keep(&both, "csgo_vertexlitgeneric"));
    assert!(!keep(
        &[("F_DONT_FLIP_BACKFACE_NORMALS", 1)],
        "csgo_complex"
    ));
    assert!(!keep(&both, "csgo_unlitgeneric"));
}

#[test]
fn lets_light_through_lit_foliage_and_complex_surfaces_in_its_own_colour() {
    let through = |ints: &[(&'static str, i64)], shader| colored(ints).surface(shader).transmissive;
    let albedo = Some(Transmissive {
        texture: None,
        corrected: false,
        adjust: None,
    });
    let flag = [
        ("F_TRANSMISSIVE_BACKFACE_NDOTL", 1),
        ("F_USE_ALBEDO_FOR_TRANSMISSIVE", 1),
    ];
    assert_eq!(through(&flag, "csgo_foliage"), albedo);
    assert_eq!(through(&flag, "csgo_complex"), albedo);
    assert_eq!(through(&flag[1..], "csgo_foliage"), None);
    assert_eq!(through(&flag, "csgo_unlitgeneric"), None);
    assert_eq!(through(&flag, "csgo_vertexlitgeneric"), None);
    // An additive surface is lit, and adds the light through it as well.
    assert_eq!(
        through(&[flag[0], flag[1], ("F_ADDITIVE_BLEND", 1)], "csgo_complex"),
        albedo
    );
    // Without the albedo switch the texture is read, whatever image it was
    // compiled from; only foliage colour-adjusts it.
    let texture = |shader, corrected| {
        Fixture {
            textures: vec![
                ("g_tColor", "materials/a_color_psd_41a702fe.vtex"),
                (
                    "g_tTransmissiveColor",
                    "materials/a_transmissive_tga_b1de9384.vtex",
                ),
            ],
            ..colored(&[
                flag[0],
                ("g_bApplyColorCorrectionToTransmissiveColor", corrected),
            ])
        }
        .surface(shader)
        .transmissive
    };
    let own = |corrected| {
        Some(Transmissive {
            texture: Some("materials/a_transmissive_tga_b1de9384.vtex".to_owned()),
            corrected,
            adjust: None,
        })
    };
    assert_eq!(texture("csgo_foliage", 0), own(false));
    assert_eq!(texture("csgo_foliage", 1), own(true));
    assert_eq!(texture("csgo_complex", 1), own(false));
    assert_eq!(through(&flag[..1], "csgo_foliage"), None);
}

#[test]
fn foliage_adjusts_its_texture_colour() {
    let adjusted = Fixture {
        floats: vec![("g_fTextureColorSaturation", 1.2)],
        ..colored(&[])
    }
    .surface("csgo_foliage");
    let [adjust] = adjusted.color_adjust.as_slice() else {
        panic!("{:?}", adjusted.color_adjust);
    };
    assert_eq!(
        (adjust.contrast, adjust.saturation, adjust.brightness),
        (1.0, 1.2, 1.0)
    );
    assert!(adjust.tint_texture && !adjust.correct_untinted);
    assert_eq!(colored(&[]).surface("csgo_foliage").color_adjust, []);
}

#[test]
fn only_unlit_shaders_and_overlays_without_f_lit_take_no_light() {
    for shader in ["csgo_unlitgeneric", "csgo_effects", "csgo_decalmodulate"] {
        assert!(colored(&[]).surface(shader).unlit, "{shader}");
    }
    assert!(Fixture::default().surface("csgo_black_unlit").unlit);
    assert!(!colored(&[]).surface("csgo_complex").unlit);
    assert!(
        !colored(&[("F_TRANSLUCENT", 1)])
            .surface("csgo_complex")
            .unlit
    );
    // An additive csgo_complex adds its lit colour, and its glow with it.
    let additive = Fixture {
        textures: vec![("g_tColor", "a.vtex"), ("g_tSelfIllumMask", "glow.vtex")],
        ..colored(&[("F_ADDITIVE_BLEND", 1), ("F_SELF_ILLUM", 1)])
    }
    .surface("csgo_complex");
    assert_eq!(additive.alpha, AlphaMode::Additive);
    assert!(!additive.unlit && additive.self_illum.is_some());
    // The blend mode leaves an overlay's lighting to F_LIT.
    for mode in 3..=6 {
        let overlay = |lit| {
            colored(&[("F_BLEND_MODE", mode), ("F_LIT", lit)])
                .surface("csgo_static_overlay")
                .unlit
        };
        assert!(!overlay(1) && overlay(0), "blend mode {mode}");
    }
}

#[test]
fn modulating_decals_double_what_lies_under_them() {
    let decal = colored(&[]).surface("csgo_decalmodulate");
    assert_eq!(
        (decal.alpha, decal.overlay, decal.unlit),
        (AlphaMode::Mod2x, true, true)
    );
}

#[test]
fn effect_sheets_blend_without_a_translucency_switch() {
    let sheet = colored(&[]).surface("csgo_effects");
    assert!(sheet.is_effect_sheet());
    assert!(!colored(&[]).surface("csgo_complex").is_effect_sheet());
    assert_eq!(sheet.alpha, AlphaMode::Blend);
    assert_eq!(
        colored(&[("F_ADDITIVE_BLEND", 1)])
            .surface("csgo_effects")
            .alpha,
        AlphaMode::Additive
    );
}

#[test]
fn names_the_tint_mask_only_when_its_switch_is_on() {
    let mask = |shader: &str, ints: &[(&'static str, i64)]| {
        Fixture {
            textures: vec![("g_tColor", "a.vtex"), ("g_tTintMask", "mask.vtex")],
            ..colored(ints)
        }
        .surface(shader)
        .tint_mask
    };
    let on = [("F_TINT_MASK", 1)];
    assert_eq!(
        mask("csgo_vertexlitgeneric", &on).as_deref(),
        Some("mask.vtex")
    );
    assert_eq!(mask("csgo_vertexlitgeneric", &[]), None);
    let painted = [("F_TINT_MASK", 1), ("F_PAINT_VERTEX_COLORS", 1)];
    assert_eq!(mask("csgo_static_overlay", &painted), None);
}

fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() < 1e-5, "{actual:?} {expected:?}");
    }
}

#[test]
fn water_takes_its_parameters_and_the_shader_defaults() {
    let water = Fixture {
        ints: vec![("g_nWaveIterations", 7), ("F_REFLECTION_TYPE", 2)],
        floats: vec![
            ("g_flWaterFogStrength", 2.0),
            ("g_flWaterPlaneOffset", 2.5),
            ("g_flDebrisMin", 0.25),
            ("g_flSpecularBloomBoostStrength", 50.0),
        ],
        vectors: vec![
            ("g_vWaterFogColor", [0.5, 1.0, 0.0, 1.0]),
            ("g_vWaterDecayColor", [0.5, 0.25, 1.0, 1.0]),
            ("g_vWaveScale", [20.0, 15.0, 0.0, 0.0]),
            ("g_vSimpleSkyReflectionColor", [0.5, 0.25, 1.0, 1.0]),
        ],
        textures: vec![("g_tWavesNormalHeight", "waves.vtex")],
        ..Fixture::default()
    }
    .surface("csgo_water_fancy");
    assert_eq!(
        (water.color_texture.as_deref(), water.alpha, water.unlit),
        (None, AlphaMode::Blend, false)
    );
    assert_eq!((water.two_sided, water.overlay), (false, false));
    assert_eq!(water.lift.to_bits(), 2.5_f32.to_bits());
    let water = water.water.expect("water");
    assert_eq!(
        (water.waves.as_str(), water.debris.as_deref()),
        ("waves.vtex", None)
    );
    let params = water.params;
    near(params.fog_color, [srgb_to_linear(0.5), 1.0, 0.0]);
    // The decay colour is used as stored.
    near(params.decay_color, [0.5, 0.25, 1.0]);
    near(params.wave_scale, [20.0, 15.0]);
    near(params.debris_range, [0.25, 1.0]);
    near(params.debris_tint, [srgb_to_linear(0.7); 3]);
    near(
        [
            params.fog_strength,
            params.max_depth,
            params.decay_strength,
            params.phase_offset,
            params.specular_power,
            params.depth,
        ],
        [2.0, 100.0, 8.0, 0.4, 300.0, 0.0],
    );
    near(
        [
            params.specular_normal_multiple,
            params.bloom_boost_strength,
            params.bloom_boost_threshold,
        ],
        [2.0, 50.0, 0.7],
    );
    assert_eq!(params.iterations, 4);
    // Reflects its environment map at full brightness; the flat colour is sRGB.
    assert_eq!((params.reflection_type, water.capture), (2, None));
    near(
        [
            params.environment_brightness,
            params.glossiness,
            params.reflection_distance,
        ],
        [1.0, 0.75, 0.5],
    );
    near(
        params.simple_sky_reflection,
        [srgb_to_linear(0.5), srgb_to_linear(0.25), 1.0],
    );
    // Without a wave texture there is nothing to shade it with.
    assert!(Fixture::default().classify("csgo_water_fancy").is_err());
}

#[test]
fn atlases_step_through_their_own_grid_and_scroll_moves_plain_surfaces() {
    let atlas = |cells: i64, seconds: f64| {
        Fixture {
            ints: vec![("F_TEXTURE_ANIMATION", 1), ("g_nNumAnimationCells", cells)],
            floats: vec![("g_flAnimationTimePerFrame", seconds)],
            vectors: vec![("g_vAnimationGrid", [8.0, 4.0, 0.0, 0.0])],
            textures: vec![("g_tColor", "flame.vtex")],
            ..Fixture::default()
        }
        .classify("csgo_complex")
        .expect("classify")
    };
    let ResolvedMaterial::Surface(surface) = atlas(25, 0.05) else {
        panic!("skipped");
    };
    assert_eq!(
        surface.animation,
        Some(Animation {
            grid: [8, 4],
            frames: 25,
            frame_seconds: 0.05,
            offset_seconds: 0.0,
        })
    );
    for (cells, seconds) in [(0, 0.05), (33, 0.05), (25, 0.0)] {
        assert_eq!(
            atlas(cells, seconds),
            ResolvedMaterial::Skip(SkipReason::Animated),
            "{cells} {seconds}"
        );
    }

    let scrolling = |shader: &str| {
        Fixture {
            vectors: vec![("g_vTexCoordScrollSpeed", [0.5, -0.25, 0.0, 0.0])],
            ..colored(&[])
        }
        .surface(shader)
        .scroll
    };
    near(scrolling("csgo_vertexlitgeneric"), [0.5, -0.25]);
    near(scrolling("csgo_effects"), [0.0; 2]);
}

#[test]
fn layered_lightmapped_materials_compose_their_transforms_on_the_first() {
    let surface = Fixture {
        ints: vec![
            ("F_LAYERS", 1),
            ("F_FANCY_BLENDING", 2),
            ("F_TEXTURETRANSFORMS", 1),
        ],
        floats: vec![("g_flLayerBorderOffset", 0.125)],
        vectors: vec![
            ("g_vColorTint", [0.5, 1.0, 1.0, 0.0]),
            ("g_vLayer1Tint", [1.0, 0.5, 1.0, 0.0]),
            ("g_vLayer1TexCoordScale", [2.0, 2.0, 0.0, 0.0]),
            ("g_vLayer2TexCoordScale", [3.0, 1.0, 0.0, 0.0]),
            ("g_vLayer2TexCoordOffset", [0.25, 0.0, 0.0, 0.0]),
        ],
        textures: vec![
            ("g_tColor", "one.vtex"),
            ("g_tLayer2Color", "two.vtex"),
            ("g_tBlendModulation", "mask.vtex"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_lightmappedgeneric");
    // The first layer's tint is the blend's, not the surface's.
    near(surface.tint, [srgb_to_linear(0.5), 1.0, 1.0]);
    near(surface.uv, IDENTITY);
    let Some(Blend::Mask {
        layer2,
        layer1_uv,
        layer2_uv,
        tint1,
        tint2,
        mask: Some(mask),
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    assert_eq!(layer2, "two.vtex");
    near(*tint1, [1.0, srgb_to_linear(0.5), 1.0]);
    near(*tint2, [1.0; 3]);
    // Each scales about the centre; the second applies after the first.
    near(*layer1_uv, [2.0, 0.0, -0.5, 0.0, 2.0, -0.5]);
    near(*layer2_uv, [6.0, 0.0, -2.25, 0.0, 2.0, -0.5]);
    near(mask.params.uv, *layer1_uv);
    assert_eq!(mask.params.channel, Channel::G);
    assert_eq!(mask.params.softness, Softness::Constant { value: 0.5 });
    let border = mask.params.border.expect("border");
    near(
        [border.offset, border.softness, border.strength],
        [0.125, 0.5, 0.5],
    );

    let mode = |fancy: i64| {
        let surface = Fixture {
            ints: vec![("F_LAYERS", 1), ("F_FANCY_BLENDING", fancy)],
            textures: vec![
                ("g_tColor", "one.vtex"),
                ("g_tLayer2Color", "two.vtex"),
                ("g_tBlendModulation", "mask.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_lightmappedgeneric");
        let Some(Blend::Mask { mask, .. }) = surface.blend.as_deref() else {
            panic!("{:?}", surface.blend);
        };
        mask.as_ref().map(|mask| {
            (
                mask.params.channel,
                mask.params.softness,
                mask.params.border.is_some(),
            )
        })
    };
    assert_eq!(mode(0), None);
    assert_eq!(mode(1), Some((Channel::G, Softness::MaskRed, false)));
    assert_eq!(
        mode(3),
        Some((Channel::A, Softness::Constant { value: 0.5 }, true))
    );
}

#[test]
fn two_way_blends_scale_the_second_layer_and_soften_by_paint() {
    let surface = Fixture {
        vectors: vec![
            ("g_vTexCoordScale", [2.0, 2.0, 0.0, 0.0]),
            ("g_vTexCoordScale2", [0.5, 4.0, 0.0, 0.0]),
        ],
        textures: vec![
            ("g_tColorA", "a.vtex"),
            ("g_tColorB", "b.vtex"),
            ("g_tMask", "mask.vtex"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_simple_2way_blend");
    assert_eq!(surface.color_texture.as_deref(), Some("a.vtex"));
    let Some(Blend::Mask {
        layer1_uv,
        layer2_uv,
        mask: Some(mask),
        ..
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    near(*layer1_uv, [2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    near(*layer2_uv, [1.0, 0.0, 0.0, 0.0, 8.0, 0.0]);
    near(mask.params.uv, *layer2_uv);
    assert_eq!(
        (mask.params.channel, mask.params.softness),
        (Channel::R, Softness::PaintAlpha)
    );
}

#[test]
fn decal_textures_lie_over_an_ordinary_base_on_the_second_set() {
    let decal = |ints: &[(&'static str, i64)]| {
        Fixture {
            ints: ints.to_vec(),
            vectors: vec![("g_vTexCoordScale", [2.0, 2.0, 0.0, 0.0])],
            textures: vec![("g_tColor", "a.vtex"), ("g_tDecal", "decal.vtex")],
            ..Fixture::default()
        }
        .surface("csgo_vertexlitgeneric")
    };
    let surface = decal(&[("F_DECAL_TEXTURE", 1), ("F_DECAL_BLEND_MODE", 1)]);
    assert_eq!(
        surface.blend.as_deref(),
        Some(&Blend::Decal {
            texture: "decal.vtex".to_owned(),
            multiply: true,
        })
    );
    near(surface.uv, [2.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    assert!(decal(&[]).blend.is_none());
    let first_set = [("F_DECAL_TEXTURE", 1), ("g_bUseSecondaryUvForDecal", 0)];
    assert!(decal(&first_set).blend.is_none());
}

#[test]
fn environment_blends_read_layers_with_the_shader_defaults() {
    let surface = Fixture {
        ints: vec![
            ("F_ENABLE_LAYER_3", 1),
            ("F_SHARED_COLOR_OVERLAY", 1),
            ("F_BLEND_BY_FACING_DIRECTION_3", 2),
            ("g_nUVSet2", 2),
            ("g_nUVSet3", 0),
            ("g_bModelTint2", 0),
            ("g_nVertexColorMode3", 2),
            ("g_nColorOverlayMode", 2),
            ("g_nColorOverlayTintMask", 4),
        ],
        floats: vec![
            ("g_flTexCoordRotation2", 90.0),
            ("g_flBlendSoftness2", 0.25),
        ],
        vectors: vec![
            ("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0]),
            ("g_vTexCoordOffset1", [0.5, 0.0, 0.0, 0.0]),
            ("g_vTexCoordScale2", [1.25, 1.25, 0.0, 0.0]),
            ("g_vTexCoordScale3", [0.5, 0.5, 0.0, 0.0]),
            ("g_vColorTint", [0.5, 1.0, 1.0, 0.0]),
        ],
        textures: vec![
            ("g_tColor1", "c1.vtex"),
            ("g_tColor2", "c2.vtex"),
            ("g_tColor3", "c3.vtex"),
            ("g_tHeight1", "h1.vtex"),
            ("g_tHeight2", "h2.vtex"),
            ("g_tHeight3", "h3.vtex"),
            ("g_tSharedColorOverlay", "overlay.vtex"),
            ("g_tTintMask", "mask.vtex"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_environment_blend");
    assert_eq!(surface.color_texture.as_deref(), Some("c1.vtex"));
    assert_eq!((surface.tint_mask.as_deref(), surface.uv_set), (None, 1));
    near(surface.uv, IDENTITY);
    assert_eq!(surface.color_adjust.len(), 3);
    let Some(Blend::Height {
        new_blending,
        color_tint,
        model_tint_amount,
        softness_at_range,
        layers,
        overlay: Some(overlay),
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    assert!(!new_blending);
    near([*softness_at_range], [1.0]);
    near(*color_tint, [srgb_to_linear(0.5), 1.0, 1.0]);
    near([*model_tint_amount], [1.0]);
    let [first, second, third] = layers.as_slice() else {
        panic!("{layers:?}");
    };
    // The layers turn about their centre but scale about the origin.
    near(first.params.uv, [2.0, 0.0, 0.5, 0.0, 3.0, 0.0]);
    near(second.params.uv, [0.0, -1.25, 1.0, 1.25, 0.0, 0.0]);
    // A projected layer only scales.
    near(third.params.uv, [0.5, 0.0, 0.0, 0.0, 0.5, 0.0]);
    assert_eq!(
        [first, second, third].map(|layer| (
            layer.params.uv_set,
            layer.params.model_tint,
            layer.params.vertex_color_mode
        )),
        [(1, true, 0), (2, false, 0), (0, true, 2)]
    );
    near(
        [
            second.params.softness,
            third.params.softness,
            second.params.height_scale,
            second.params.height_zero,
            second.params.underlying,
            second.params.color_replace,
        ],
        [0.25, 0.01, 1.0, 0.5, 1.0, 1.0],
    );
    assert!(second.params.facing.is_none());
    assert!(layers.iter().all(|layer| layer.params.effects.is_none()));
    let facing = third.params.facing.expect("facing");
    near(facing.direction, [0.0, 0.0, 1.0]);
    near([facing.spread, facing.softness], [0.5, 0.1]);
    // The older blend's overlay names one layer and one masked layer.
    assert_eq!(overlay.params.uv_set, 2);
    near(overlay.params.layer_strength, [0.0, 1.0, 0.0]);
    near(overlay.params.mask_strength, [0.0; 3]);
}

#[test]
fn environment_layers_may_use_the_second_set_or_a_projection() {
    let set = |shader: &str, set: i64| {
        let surface = Fixture {
            ints: vec![("g_nUVSet1", set)],
            vectors: vec![
                ("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0]),
                ("g_vTexCoordOffset1", [0.5, 0.25, 0.0, 0.0]),
            ],
            textures: vec![("g_tColor", "a.vtex"), ("g_tColor1", "b.vtex")],
            ..Fixture::default()
        }
        .surface(shader);
        (surface.uv_set, surface.uv)
    };
    assert_eq!(set("csgo_environment_blend", 2).0, 2);
    assert_eq!(set("csgo_environment_blend", 1).0, 1);
    assert_eq!(set("csgo_environment", 2).0, 2);
    assert_eq!(set("csgo_complex", 2).0, 1);
    // A projection only scales, as a projected layer does.
    let (projected, uv) = set("csgo_environment", 0);
    assert_eq!(projected, 0);
    near(uv, [2.0, 0.0, 0.0, 0.0, 3.0, 0.0]);
    assert_eq!(set("csgo_environment_blend", 0).0, 0);

    // Without its height texture the single layer is an ordinary surface with
    // its numbered colour and transform.
    let environment = Fixture {
        vectors: vec![
            ("g_vTexCoordScale1", [2.0, 3.0, 0.0, 0.0]),
            ("g_vTexCoordOffset1", [0.5, 0.25, 0.0, 0.0]),
            ("g_vTexCoordScale", [5.0, 5.0, 0.0, 0.0]),
        ],
        textures: vec![("g_tColor1", "c1.vtex")],
        ..Fixture::default()
    }
    .surface("csgo_environment");
    assert_eq!(environment.color_texture.as_deref(), Some("c1.vtex"));
    assert_eq!(environment.blend, None);
    near(environment.uv, [2.0, 0.0, 0.5, 0.0, 3.0, 0.25]);
}

/// VRF `csgo_environment.frag.slang`: the layer is sampled as a height layer,
/// its tint mask in the height texture's green, its vertex colour always
/// masked by that.
#[test]
fn single_environment_layers_are_one_height_layer() {
    let environment = |reference: i64| {
        Fixture {
            ints: vec![
                ("g_nUVSet1", 0),
                ("g_nVertexColorMode1", 2),
                ("g_nColorCorrectionMode1", 1),
                ("F_MATERIAL_REFERENCE", reference),
                ("F_USE_NEW_BLENDING", 1),
                ("F_SHARED_COLOR_OVERLAY", 1),
            ],
            floats: vec![
                ("g_fTintMaskContrast1", 2.0),
                ("g_fTintMaskBrightness1", 0.5),
                ("g_fTextureColorContrast1", 1.5),
                ("g_flModelTintAmount", 0.5),
            ],
            vectors: vec![
                ("g_vTexCoordScale1", [4.0, 2.0, 0.0, 0.0]),
                ("g_vColorTint", [0.5, 1.0, 1.0, 0.0]),
                ("g_vTextureColorTint1", [1.0, 0.5, 0.5, 0.0]),
            ],
            textures: vec![
                ("g_tColor1", "c1.vtex"),
                ("g_tHeight1", "h1.vtex"),
                ("g_tSharedColorOverlay", "overlay.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_environment")
    };
    let surface = environment(1);
    assert_eq!(surface.color_texture.as_deref(), Some("c1.vtex"));
    assert_eq!((surface.uv_set, surface.uv), (1, IDENTITY));
    let Some(Blend::Height {
        new_blending,
        color_tint,
        model_tint_amount,
        layers,
        overlay,
        ..
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    assert_eq!((*new_blending, overlay.is_none()), (false, true));
    near(*color_tint, [srgb_to_linear(0.5), 1.0, 1.0]);
    near([*model_tint_amount], [0.5]);
    let [layer] = layers.as_slice() else {
        panic!("{layers:?}");
    };
    assert_eq!(
        (layer.texture.as_str(), layer.height.as_str()),
        ("c1.vtex", "h1.vtex")
    );
    assert_eq!(
        (layer.params.uv_set, layer.params.vertex_color_mode),
        (0, 0)
    );
    near(layer.params.uv, [4.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
    near(layer.params.tint_mask, [2.0, 0.5]);
    assert!(layer.params.effects.is_none());

    // The texture tint only applies under F_MATERIAL_REFERENCE; the
    // correction of the untinted texels always does.
    let average = [0.25; 3];
    let [adjust] = surface.color_adjust.as_slice() else {
        panic!("{:?}", surface.color_adjust);
    };
    let (correct, tinted) = adjust.matrices(average);
    assert!(correct.is_some());
    assert_ne!(
        tinted,
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]
    );
    let [adjust] = environment(0).color_adjust.try_into().expect("one layer");
    let (unreferenced, untinted) = adjust.matrices(average);
    assert_eq!(unreferenced, correct);
    assert_eq!(
        untinted,
        [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]
    );
}

#[test]
fn blend_effects_read_the_border_and_bevel_of_upper_layers() {
    let surface = Fixture {
        ints: vec![
            ("F_ENABLE_LAYER_3", 1),
            ("F_BLEND_EFFECTS_2", 1),
            ("F_BORDER_BLEND_MODE_2", 3),
            ("g_bBorderTintMask2", 1),
            ("F_BLEND_EFFECTS_3", 1),
            ("F_BORDER_BLEND_MODE_3", 7),
        ],
        floats: vec![
            ("g_flBorderSpread2", 0.25),
            ("g_flBevelStrength2", -0.5),
            ("g_flNormalReplace3", 0.25),
            ("g_flBlendSoftnessDistanceModifierStrength", 2.0),
        ],
        vectors: vec![
            ("g_vBorderTint2", [0.5, 1.0, 1.0, 0.0]),
            ("g_vBorderLayerAmount2", [0.25, 0.75, 0.0, 0.0]),
        ],
        textures: vec![
            ("g_tColor1", "c1.vtex"),
            ("g_tColor2", "c2.vtex"),
            ("g_tColor3", "c3.vtex"),
            ("g_tHeight1", "h1.vtex"),
            ("g_tHeight2", "h2.vtex"),
            ("g_tHeight3", "h3.vtex"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_environment_blend");
    let Some(Blend::Height {
        softness_at_range,
        layers,
        ..
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    near([*softness_at_range], [2.0]);
    let [first, second, third] = layers.as_slice() else {
        panic!("{layers:?}");
    };
    assert!(first.params.effects.is_none());
    let effects = second.params.effects.expect("effects");
    assert_eq!(
        (effects.border.mode, effects.border.tint_mask),
        (BorderMode::Colorize, true)
    );
    near(
        [
            effects.border.spread,
            effects.border.softness,
            effects.border.offset,
        ],
        [0.25, 0.1, 0.0],
    );
    near(effects.border.tint, [srgb_to_linear(0.5), 1.0, 1.0]);
    near(effects.border.layer_amount, [0.25, 0.75]);
    near(
        [
            effects.bevel.spread,
            effects.bevel.softness,
            effects.bevel.strength,
            effects.bevel.curve,
        ],
        [0.1, 0.1, -0.5, 0.0],
    );
    near(effects.bevel.layer_amount, [1.0, 1.0]);
    // The defaults, and any mode the shader does not name multiplies.
    let defaults = third.params.effects.expect("effects");
    assert_eq!(
        (defaults.border.mode, defaults.border.tint_mask),
        (BorderMode::Multiply, false)
    );
    near(defaults.border.layer_amount, [1.0, 0.0]);
    near(defaults.border.tint, [1.0; 3]);
    // How far each upper layer's flat normal covers the bevels below it.
    near(
        [first, second, third].map(|layer| layer.params.normal_replace),
        [1.0, 1.0, 0.25],
    );
}

#[test]
fn self_illumination_follows_its_switch_and_skips_the_second_set() {
    let illum = |shader: &str, ints: &[(&'static str, i64)]| {
        Fixture {
            floats: vec![
                ("g_flSelfIllumBrightness", 2.0),
                ("g_flSelfIllumScale", 0.5),
                ("g_flSelfIllumAlbedoFactor", 0.25),
            ],
            vectors: vec![
                ("g_vSelfIllumTint", [1.0, 0.5, 0.0, 0.0]),
                ("g_vSelfIllumScrollSpeed", [0.0, 0.125, 0.0, 0.0]),
            ],
            textures: vec![("g_tColor", "a.vtex"), ("g_tSelfIllumMask", "glow.vtex")],
            ..colored(ints)
        }
        .surface(shader)
        .self_illum
    };
    let on = [("F_SELF_ILLUM", 1)];
    let lit = illum("csgo_complex", &on).expect("self illumination");
    assert_eq!(lit.mask, "glow.vtex");
    // 2^2 * 0.5, by the linear tint.
    near(lit.scale, [2.0, 2.0 * srgb_to_linear(0.5), 0.0]);
    assert_eq!((lit.albedo_factor, lit.scroll), (0.25, [0.0, 0.125]));
    assert!(illum("csgo_vertexlitgeneric", &on).is_some());
    assert_eq!(illum("csgo_complex", &[]), None);
    assert_eq!(
        illum(
            "csgo_vertexlitgeneric",
            &[("F_SELF_ILLUM", 1), ("F_FORCE_UV2", 1)]
        ),
        None
    );
    // The second set only where the shader has one; without, the bool is unread.
    let second = ("g_bUseSecondaryUvForSelfIllum", 1);
    assert_eq!(
        illum(
            "csgo_complex",
            &[("F_SELF_ILLUM", 1), ("F_SECONDARY_UV", 1), second]
        ),
        None
    );
    assert!(illum("csgo_complex", &[("F_SELF_ILLUM", 1), second]).is_some());
    assert_eq!(
        illum(
            "csgo_vertexlitgeneric",
            &[("F_SELF_ILLUM", 1), ("F_DECAL_TEXTURE", 1), second]
        ),
        None
    );
    assert!(illum("csgo_vertexlitgeneric", &[("F_SELF_ILLUM", 1), second]).is_some());
    assert!(illum("csgo_static_overlay", &[("F_LIT", 1), second]).is_some());
    // The overlay's lit path always has it; unlit, it emits nothing.
    assert!(illum("csgo_static_overlay", &[("F_LIT", 1)]).is_some());
    assert!(
        illum(
            "csgo_static_overlay",
            &[("F_LIT", 1), ("F_MATERIAL_REFERENCE", 1)]
        )
        .is_some()
    );
    assert_eq!(illum("csgo_static_overlay", &[]), None);
    assert_eq!(illum("csgo_unlitgeneric", &on), None);
}

#[test]
fn effect_sheets_boost_their_colour() {
    let boosted = |shader: &str| {
        Fixture {
            floats: vec![("g_flColorBoost", 5.0)],
            ..colored(&[])
        }
        .surface(shader)
        .color_boost
    };
    assert_eq!(boosted("csgo_effects"), 5.0);
    assert_eq!(boosted("csgo_complex"), 1.0);
    assert_eq!(colored(&[]).surface("csgo_effects").color_boost, 1.0);
}

#[test]
fn notint_drops_the_colour_tint_where_the_vertex_shader_reads_it() {
    let tint = |shader: &str| {
        Fixture {
            ints: vec![("F_NOTINT", 1)],
            vectors: vec![
                ("g_vColorTint", [0.5, 0.5, 0.5, 1.0]),
                ("g_vLayer1Tint", [1.0, 0.0, 1.0, 1.0]),
            ],
            textures: vec![("g_tColor", "a.vtex")],
            ..Fixture::default()
        }
        .surface(shader)
    };
    let plain = tint("csgo_vertexlitgeneric");
    assert_eq!((plain.tint, plain.model_tint_amount), ([1.0; 3], 0.0));
    assert_eq!(tint("csgo_lightmappedgeneric").tint, [1.0, 0.0, 1.0]);
    let sheet = tint("csgo_effects");
    assert!(sheet.tint[0] < 0.5 && sheet.model_tint_amount > 0.0);
}

#[test]
fn overlays_are_lit_only_with_their_switch_and_adjust_their_texture() {
    let overlay = |ints: &[(&'static str, i64)]| {
        Fixture {
            floats: vec![
                ("g_fTextureColorContrast", 1.5),
                ("g_fTextureColorSaturation", 0.0),
            ],
            vectors: vec![("g_vTextureColorCorrectionTint", [1.0, 0.5, 0.5, 1.0])],
            ..colored(ints)
        }
        .surface("csgo_static_overlay")
    };
    let unlit = overlay(&[]);
    assert!(unlit.unlit);
    let [adjust] = unlit.color_adjust.as_slice() else {
        panic!("{:?}", unlit.color_adjust);
    };
    assert_eq!(
        (adjust.contrast, adjust.saturation, adjust.brightness),
        (1.5, 0.0, 1.0)
    );
    assert!(adjust.tint_texture && !adjust.correct_untinted);
    // The matrix waits for the texture's average colour.
    assert_eq!(unlit.texture_adjust, None);
    let lit = overlay(&[("F_LIT", 1)]);
    assert!(!lit.unlit && lit.color_adjust.len() == 1);
    let referenced = overlay(&[("F_LIT", 1), ("F_MATERIAL_REFERENCE", 1)]);
    assert_eq!(referenced.color_adjust, []);
    let plain = colored(&[]).surface("csgo_static_overlay");
    assert_eq!(plain.color_adjust, []);
}

#[test]
fn opaque_surfaces_fade_by_their_exponent() {
    let fade = |shader: &str| {
        Fixture {
            floats: vec![("g_flFadeExponent", 2.0)],
            ..colored(&[])
        }
        .surface(shader)
        .fade_exponent
    };
    assert_eq!(fade("csgo_vertexlitgeneric"), 2.0);
    assert_eq!(fade("csgo_effects"), 1.0);
}

#[test]
fn translucent_complex_writes_depth_unless_it_lies_on_something() {
    let depth = |shader: &str, ints: &[(&'static str, i64)]| {
        let surface = colored(ints).surface(shader);
        (surface.depth_write, surface.depth_test)
    };
    assert_eq!(depth("csgo_complex", &[]), (true, true));
    assert_eq!(depth("csgo_complex", &[("F_TRANSLUCENT", 1)]), (true, true));
    assert_eq!(
        depth("csgo_vertexlitgeneric", &[("F_TRANSLUCENT", 1)]),
        (false, true)
    );
    assert_eq!(
        depth("csgo_complex", &[("F_TRANSLUCENT", 1), ("F_OVERLAY", 1)]),
        (false, true)
    );
    assert_eq!(
        depth(
            "csgo_complex",
            &[("F_TRANSLUCENT", 1), ("F_DISABLE_Z_BUFFERING", 1)]
        ),
        (false, false)
    );
    assert_eq!(
        depth("csgo_vertexlitgeneric", &[("F_DISABLE_Z_BUFFERING", 1)]),
        (true, false)
    );
}

#[test]
fn two_way_blends_tint_their_layers_apart_by_their_tint_mask() {
    let blend = |ints: &[(&'static str, i64)]| {
        let surface = Fixture {
            ints: ints.to_vec(),
            textures: vec![
                ("g_tColorA", "a.vtex"),
                ("g_tColorB", "b.vtex"),
                ("g_tMask", "mask.vtex"),
                ("g_tTintMask", "tints.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_simple_2way_blend");
        (surface.tint_mask, surface.layer_tint_mask)
    };
    assert_eq!(
        blend(&[("F_ENABLE_TINT_MASKS", 1)]),
        (Some("tints.vtex".to_owned()), true)
    );
    assert_eq!(blend(&[("F_TINT_MASK", 1)]), (None, false));
}
