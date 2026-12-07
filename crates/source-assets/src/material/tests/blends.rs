use crate::map_scene::{Animation, Blend, Channel, Softness};

use super::super::{AlphaMode, ResolvedMaterial, SkipReason, srgb_to_linear};
use super::{Fixture, colored, near};

#[test]
fn water_takes_its_parameters_and_the_shader_defaults() {
    let water = Fixture {
        ints: vec![("g_nWaveIterations", 7)],
        floats: vec![
            ("g_flWaterFogStrength", 2.0),
            ("g_flWaterPlaneOffset", 2.5),
            ("g_flDebrisMin", 0.25),
        ],
        vectors: vec![
            ("g_vWaterFogColor", [0.5, 1.0, 0.0, 1.0]),
            ("g_vWaterDecayColor", [0.5, 0.25, 1.0, 1.0]),
            ("g_vWaveScale", [20.0, 15.0, 0.0, 0.0]),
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
    near([params.plane_offset, params.glossiness], [2.5, 0.75]);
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
    assert_eq!(params.iterations, 4);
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
    near(surface.uv_scale, [1.0; 2]);
    near(surface.uv_offset, [0.0; 2]);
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
    near(surface.uv_scale, [2.0; 2]);
    assert!(decal(&[]).blend.is_none());
    let first_set = [("F_DECAL_TEXTURE", 1), ("g_bUseSecondaryUvForDecal", 0)];
    assert!(decal(&first_set).blend.is_none());
}

#[test]
fn single_layer_environment_can_disable_instance_tint() {
    let surface = colored(&[("g_bModelTint1", 0)]).surface("csgo_environment");
    assert_eq!(surface.model_tint_amount.to_bits(), 0.0_f32.to_bits());
}

#[test]
fn environment_border_uses_the_authored_feature_and_color_space() {
    for (feature, mode, amount) in [
        (
            "F_BLEND_EFFECTS",
            "F_BORDER_BLEND_MODE",
            "g_vBorderLayerAmount",
        ),
        (
            "F_BLEND_EFFECTS_2",
            "F_BORDER_BLEND_MODE_2",
            "g_vBorderLayerAmount2",
        ),
    ] {
        let surface = Fixture {
            ints: vec![(feature, 1), (mode, 3), ("g_bBorderTintMask2", 1)],
            vectors: vec![
                (amount, [0.75, 0.25, 0.0, 0.0]),
                ("g_vBorderTint2", [0.5, 0.0, 1.0, 0.0]),
            ],
            textures: vec![
                ("g_tColor1", "c1.vtex"),
                ("g_tHeight1", "h1.vtex"),
                ("g_tColor2", "c2.vtex"),
                ("g_tHeight2", "h2.vtex"),
            ],
            ..Fixture::default()
        }
        .surface("csgo_environment_blend");
        let manifest = serde_json::to_value(surface.blend).unwrap();
        let border = &manifest["layers"][1]["borderRoughness"];
        assert!(border.get("roughness").is_none());
        assert_eq!(border["color"]["mode"], 3);
        assert_eq!(
            border["color"]["tint"][0],
            serde_json::json!(srgb_to_linear(0.5))
        );
        assert_eq!(border["layerAmount"], serde_json::json!([0.75, 0.25]));
        assert_eq!(border["tintMask"], true);
    }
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
    assert_eq!(
        (surface.tint_mask.as_deref(), surface.second_uv_set),
        (None, false)
    );
    near(surface.uv_scale, [1.0; 2]);
    assert_eq!(surface.color_adjust.len(), 3);
    let Some(Blend::Height {
        new_blending,
        color_tint,
        model_tint_amount,
        layers,
        overlay: Some(overlay),
    }) = surface.blend.as_deref()
    else {
        panic!("{:?}", surface.blend);
    };
    assert!(!new_blending);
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
    let facing = third.params.facing.expect("facing");
    near(facing.direction, [0.0, 0.0, 1.0]);
    near([facing.spread, facing.softness], [0.5, 0.1]);
    // The older blend's overlay names one layer and one masked layer.
    assert_eq!(overlay.params.uv_set, 2);
    near(overlay.params.layer_strength, [0.0, 1.0, 0.0]);
    near(overlay.params.mask_strength, [0.0; 3]);
}

#[test]
fn environment_layers_may_use_the_second_coordinate_set() {
    let second = |shader: &str, set: i64| {
        Fixture {
            ints: vec![("g_nUVSet1", set)],
            textures: vec![("g_tColor", "a.vtex"), ("g_tColor1", "b.vtex")],
            ..Fixture::default()
        }
        .surface(shader)
        .second_uv_set
    };
    assert!(second("csgo_environment_blend", 2));
    assert!(!second("csgo_environment_blend", 1));
    assert!(!second("csgo_complex", 2));
}
