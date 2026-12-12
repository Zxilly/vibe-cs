mod blends;
mod real_map;

use super::{
    AlphaMode, ResolvedMaterial, SkipReason, SurfaceMaterial, classify::classify, resolve,
    srgb_to_linear,
};
use crate::{Kv3Value, Result};

fn object(members: Vec<(&str, Kv3Value)>) -> Kv3Value {
    Kv3Value::Object(
        members
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

#[derive(Default)]
pub(super) struct Fixture {
    pub(super) ints: Vec<(&'static str, i64)>,
    pub(super) attributes: Vec<(&'static str, i64)>,
    pub(super) floats: Vec<(&'static str, f64)>,
    pub(super) vectors: Vec<(&'static str, [f64; 4])>,
    pub(super) textures: Vec<(&'static str, &'static str)>,
}

impl Fixture {
    pub(super) fn classify(self, shader: &str) -> Result<ResolvedMaterial> {
        fn list<T>(
            items: Vec<(&str, T)>,
            key: &str,
            value: impl Fn(T) -> Kv3Value,
        ) -> Kv3Value {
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

    pub(super) fn surface(self, shader: &str) -> SurfaceMaterial {
        match self.classify(shader).expect("classify") {
            ResolvedMaterial::Surface(surface) => *surface,
            ResolvedMaterial::Skip(reason) => panic!("skipped: {reason:?}"),
        }
    }
}

pub(super) fn colored(ints: &[(&'static str, i64)]) -> Fixture {
    Fixture {
        ints: ints.to_vec(),
        textures: vec![("g_tColor", "materials/a.vtex")],
        ..Fixture::default()
    }
}

pub(super) fn near<const N: usize>(actual: [f32; N], expected: [f32; N]) {
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() < 1e-5, "{actual:?} {expected:?}");
    }
}

#[test]
fn normal_roughness_and_material_ao_follow_the_shader_inputs() {
    let coords = Fixture {
        ints: vec![("F_TEXTURETRANSFORMS", 1)],
        vectors: vec![
            ("g_vLayer1TexCoordScale", [2.0, 3.0, 0.0, 0.0]),
            ("g_vLayer1NormalTexCoordScale", [4.0, 5.0, 0.0, 0.0]),
        ],
        textures: vec![
            ("g_tColor", "c"),
            ("g_tLayer1NormalRoughness", "n"),
            ("g_tLayer1AmbientOcclusion", "a"),
        ],
        ..Fixture::default()
    }
    .surface("csgo_lightmappedgeneric");
    let [input] = coords.surface_layers.as_slice() else {
        panic!("one surface layer")
    };
    assert_eq!(input.normal_roughness.as_deref(), Some("n"));
    assert_eq!(input.occlusion.as_deref(), Some("a"));
    assert_eq!(input.normal_uv, [8.0, 0.0, -3.5, 0.0, 15.0, -7.0]);
    assert_eq!(input.occlusion_uv, [2.0, 0.0, -0.5, 0.0, 3.0, -1.0]);

    for (alpha, expected, channel) in [
        (0, "c", crate::map_scene::OcclusionChannel::A),
        (1, "h", crate::map_scene::OcclusionChannel::B),
    ] {
        let env = Fixture {
            ints: vec![("F_ALPHA_TEST", alpha)],
            textures: vec![("g_tColor1", "c"), ("g_tHeight1", "h"), ("g_tNormal1", "n")],
            ..Fixture::default()
        }
        .surface("csgo_environment");
        assert_eq!(env.surface_layers[0].occlusion.as_deref(), Some(expected));
        assert_eq!(env.surface_layers[0].occlusion_channel, channel);
    }
    for (forced, expected_set) in [(0, 1), (1, 2)] {
        let prop = Fixture {
            ints: vec![("F_FORCE_UV2", forced)],
            textures: vec![("g_tColor", "c"), ("g_tAmbientOcclusion", "ao")],
            ..Fixture::default()
        }
        .surface("csgo_vertexlitgeneric");
        assert_eq!(prop.surface_layers[0].occlusion_uv_set, expected_set);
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
            wetness: None,
            shader: "csgo_vertexlitgeneric".to_owned(),
            color_texture: Some("materials/a.vtex".to_owned()),
            tint: [1.0; 3],
            model_tint_amount: 1.0,
            tint_mask: None,
            alpha: AlphaMode::Opaque,
            opacity: 1.0,
            two_sided: false,
            dont_flip_backface_normals: false,
            no_shadow_cast: false,
            alpha_edge_strength: None,
            uv_model_scale_axes: [None; 2],
            two_texture: None,
            overlay: false,
            second_uv_set: false,
            surface_layers: Vec::new(),
            uv_scale: [1.0; 2],
            uv_offset: [0.0; 2],
            unlit: false,
            scroll: [0.0; 2],
            animation: None,
            blend: None,
            color_adjust: Vec::new(),
            water: None,
            lift: 0.0,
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
    assert_eq!(
        environment.uv_scale.map(f32::to_bits),
        [2.0_f32, 3.0].map(f32::to_bits)
    );

    let transformed = Fixture {
        vectors: vec![("g_vLayer1TexCoordScale", [2.0, 4.0, 0.0, 0.0])],
        ..colored(&[("F_TEXTURETRANSFORMS", 1)])
    }
    .surface("csgo_lightmappedgeneric");
    assert_eq!(
        transformed.uv_offset.map(f32::to_bits),
        [-0.5_f32, -1.5].map(f32::to_bits)
    );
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

    let cubemap_glass = Fixture {
        ints: vec![("F_OPAQUE_CUBEMAP_REFRACTION", 1)],
        textures: vec![("g_tGlassDust", "dust.vtex")],
        ..Fixture::default()
    }
    .surface("csgo_glass");
    assert_eq!(cubemap_glass.alpha, AlphaMode::Opaque);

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
fn unlit_shaders_and_modes_that_act_on_lit_pixels_take_no_light() {
    for shader in ["csgo_unlitgeneric", "csgo_effects"] {
        assert!(colored(&[]).surface(shader).unlit, "{shader}");
    }
    assert!(Fixture::default().surface("csgo_black_unlit").unlit);
    assert!(!colored(&[]).surface("csgo_complex").unlit);
    assert!(
        !colored(&[("F_TRANSLUCENT", 1)])
            .surface("csgo_complex")
            .unlit
    );
    for switch in [("F_ADDITIVE_BLEND", 1), ("F_BLEND_MODE", 3)] {
        let shader = if switch.0 == "F_BLEND_MODE" {
            "csgo_static_overlay"
        } else {
            "csgo_complex"
        };
        assert!(colored(&[switch]).surface(shader).unlit, "{switch:?}");
    }
    // An overlay takes light only when it asks for it, in any blend mode.
    let overlay =
        |lit| colored(&[("F_LIT", lit), ("F_BLEND_MODE", 1)]).surface("csgo_static_overlay");
    assert!(overlay(0).unlit);
    assert!(!overlay(1).unlit);
}

#[test]
fn effect_sheets_blend_without_a_translucency_switch() {
    assert_eq!(colored(&[]).surface("csgo_effects").alpha, AlphaMode::Blend);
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
