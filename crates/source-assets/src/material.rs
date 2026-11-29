//! What a browser renderer needs to draw a compiled CS2 material.
//!
//! Parameter meanings follow `ValveResourceFormat` (`Material.cs`,
//! `ShaderDataProvider.cs` and the `csgo_*` shaders), revision
//! de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../licenses/ValveResourceFormat-MIT.txt. Which shaders and parameter
//! names occur was surveyed over the installed competitive maps.
//!
//! Only the first layer's base colour is modelled. Not applied: further blend
//! layers, detail textures, vertex colours, the colour correction of
//! environment and foliage shaders, texture coordinate rotation and address
//! modes, self illumination, the masks of effect sheets, the light a glass pane
//! lets through, and the slight alpha fade of translucent overlays.

use crate::{Kv3Value, Result, SourceAssetError, VpkArchive};

/// How a surface combines with what is behind it. The colour texture's alpha
/// is opacity for every mode but [`AlphaMode::Opaque`], where it holds other
/// data (metalness, occlusion) and must be ignored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AlphaMode {
    Opaque,
    /// Texels with alpha below `reference` are not drawn.
    Cutout {
        reference: f32,
    },
    /// Ordinary `source alpha, one minus source alpha` translucency.
    Blend,
    /// `destination + source * alpha`.
    Additive,
    /// `destination * mix(1, colour, alpha)`.
    Multiply,
    /// `2 * destination * mix(0.5, colour, alpha)` with the colour left sRGB
    /// encoded, so that mid grey changes nothing.
    Mod2x,
}

/// Why a material's surfaces are left out of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Editor helpers such as nodraw, clip and light blockers.
    Tool,
    Sky,
    /// Soft particle-like sheets that only look right faded against depth.
    DepthFeather,
    /// Water has no base colour; its look is computed by its shader.
    Water,
    /// The colour texture is a sheet of animation frames, which is not read.
    /// Drawing the whole sheet, or a plain colour in its place, would be wrong.
    Animated,
    /// None of the given packages holds the material.
    NotInstalled,
    /// The material resource cannot be read or decoded.
    Unreadable,
    /// Its shader or blend mode is not one that can be drawn.
    Unsupported,
    /// Its colour texture is missing or cannot be decoded.
    Texture,
}

impl SkipReason {
    /// Whether the surface belongs in the picture, so that leaving it out
    /// leaves a hole.
    pub(crate) const fn is_missing(self) -> bool {
        matches!(
            self,
            Self::NotInstalled | Self::Unreadable | Self::Unsupported | Self::Texture
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SurfaceMaterial {
    /// Shader name without the `.vfx` suffix.
    pub(crate) shader: String,
    /// Source path of the sRGB base colour texture (`_c` not appended). Absent
    /// when the surface is `tint` alone.
    pub(crate) color_texture: Option<String>,
    /// Linear RGB multiplier of the base colour.
    pub(crate) tint: [f32; 3],
    /// Share of an instance's own tint that applies: multiply by
    /// `mix(1, linear(instance tint), model_tint_amount)`.
    pub(crate) model_tint_amount: f32,
    /// Source path of a single-channel texture (`_c` not appended, read with
    /// [`decode_vtex_mask_chain`](crate::decode_vtex_mask_chain)) that limits
    /// where the surface is tinted. With `total` being `tint` times the instance
    /// share above, the multiplier of the base colour is `mix(1, total, mask)`:
    /// where the mask is zero the colour stays as it is. That is how the
    /// vertex lit, complex, foliage, static overlay and parallax shaders use
    /// it. Sampled with the base coordinates; materials that move the mask to
    /// the second set are not told apart.
    pub(crate) tint_mask: Option<String>,
    pub(crate) alpha: AlphaMode,
    /// Multiplier of the texture alpha in the blending modes.
    pub(crate) opacity: f32,
    pub(crate) two_sided: bool,
    /// Lies on another surface, so it needs a depth bias.
    pub(crate) overlay: bool,
    /// The colour texture is laid out on the mesh's second coordinate set.
    /// The assembled batch's coordinates already hold that set.
    pub(crate) second_uv_set: bool,
    /// The colour texture is sampled at `uv * uv_scale + uv_offset`.
    pub(crate) uv_scale: [f32; 2],
    pub(crate) uv_offset: [f32; 2],
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ResolvedMaterial {
    Surface(SurfaceMaterial),
    Skip(SkipReason),
}

/// The compiled form of a source resource name such as a material or texture
/// path, from the first package that holds it. Pass the map package before the
/// game package.
pub(crate) fn read_compiled_resource(packages: &[&VpkArchive], name: &str) -> Result<Vec<u8>> {
    let compiled = format!("{name}_c");
    for package in packages {
        if package.entry(&compiled)?.is_some() {
            return package.read(&compiled);
        }
    }
    Err(SourceAssetError::EntryNotFound(compiled))
}

/// How to draw a draw call's material, such as `materials/a/b.vmat`: `data` is
/// its `DATA` tree, `None` when it is not installed.
pub(crate) fn resolve(name: &str, data: Option<&Kv3Value>) -> Result<ResolvedMaterial> {
    match data {
        Some(data) => classify(data),
        // Maps name some editor-only materials that the game does not ship.
        None if name.starts_with("materials/tools/") => {
            Ok(ResolvedMaterial::Skip(SkipReason::Tool))
        }
        None => Ok(ResolvedMaterial::Skip(SkipReason::NotInstalled)),
    }
}

fn classify(data: &Kv3Value) -> Result<ResolvedMaterial> {
    let name = data.field("m_shaderName")?.string()?;
    let shader = name.strip_suffix(".vfx").unwrap_or(name);
    let params = Params(data);
    if let Some(reason) = skip_reason(shader, &params)? {
        return Ok(ResolvedMaterial::Skip(reason));
    }

    let alpha = alpha_mode(shader, &params)?;
    let opacity = match alpha {
        AlphaMode::Opaque | AlphaMode::Cutout { .. } => 1.0,
        _ => params.float("g_flOpacityScale")?.unwrap_or(1.0),
    };
    let color_texture = color_texture(shader, &params)?;
    let (uv_scale, uv_offset) = uv_transform(shader, &params)?;
    let model_tint_amount = if params.flag("F_NOTINT")? || shader == "csgo_glass" {
        0.0
    } else {
        params.float("g_flModelTintAmount")?.unwrap_or(1.0)
    };

    Ok(ResolvedMaterial::Surface(SurfaceMaterial {
        tint: tint(shader, &params)?,
        shader: shader.to_owned(),
        color_texture,
        model_tint_amount,
        tint_mask: tint_mask(shader, &params)?,
        second_uv_set: matches!(shader, "csgo_environment" | "csgo_environment_blend")
            && params.integer("m_intParams", "g_nUVSet1")? == 2,
        alpha,
        opacity,
        two_sided: params.flag("F_RENDER_BACKFACES")?,
        overlay: matches!(shader, "csgo_static_overlay" | "csgo_decalmodulate")
            || params.flag("F_OVERLAY")?
            || params.flag("F_DEPTH_BIAS")?
            || params.flag("F_DEPTHBIAS")?,
        uv_scale,
        uv_offset,
    }))
}

fn skip_reason(shader: &str, params: &Params<'_>) -> Result<Option<SkipReason>> {
    Ok(if matches!(shader, "sky" | "sky_occluder") {
        Some(SkipReason::Sky)
    } else if params.attribute("tools.toolsmaterial")? {
        Some(SkipReason::Tool)
    } else if params.flag("F_DEPTH_FEATHER")? {
        Some(SkipReason::DepthFeather)
    } else if shader == "csgo_water_fancy" || params.attribute("mapbuilder.water")? {
        Some(SkipReason::Water)
    } else if params.flag("F_TEXTURE_ANIMATION")? {
        Some(SkipReason::Animated)
    } else {
        None
    })
}

/// Only the shader switches decide: an alpha test reference is also stored on
/// materials that do not test, and opaque colour textures carry other data in
/// their alpha.
fn alpha_mode(shader: &str, params: &Params<'_>) -> Result<AlphaMode> {
    if shader == "csgo_decalmodulate" {
        return Ok(AlphaMode::Mod2x);
    }
    let cutout = || -> Result<AlphaMode> {
        let reference = match params.float("g_flAlphaTestReference")? {
            Some(reference) => reference,
            None => params.float("g_flAlphaTestReference1")?.unwrap_or(0.5),
        };
        Ok(AlphaMode::Cutout { reference })
    };
    if matches!(shader, "csgo_static_overlay" | "csgo_unlitgeneric") {
        match params.integer("m_intParams", "F_BLEND_MODE")? {
            0 => {}
            1 => return Ok(AlphaMode::Blend),
            2 => return cutout(),
            3 => return Ok(AlphaMode::Mod2x),
            4 => return Ok(AlphaMode::Additive),
            5 => return Ok(AlphaMode::Multiply),
            // The overlay shader's mode 6 fades towards black and blends to
            // the same result as multiplying.
            6 if shader == "csgo_static_overlay" => return Ok(AlphaMode::Multiply),
            mode => {
                return Err(SourceAssetError::InvalidKv3(format!(
                    "unsupported blend mode {mode} of shader {shader}"
                )));
            }
        }
    }
    Ok(if params.flag("F_ADDITIVE_BLEND")? {
        AlphaMode::Additive
    } else if matches!(shader, "csgo_glass" | "csgo_effects") || params.flag("F_TRANSLUCENT")? {
        AlphaMode::Blend
    } else if params.flag("F_ALPHA_TEST")? {
        cutout()?
    } else {
        AlphaMode::Opaque
    })
}

fn color_texture(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok(None),
        // The pane itself is the dust layer; its tint texture only colours the
        // light passing through.
        "csgo_glass" => &["g_tGlassDust"],
        // Blend shaders number their layers; the first one stands for all.
        _ => &["g_tColor", "g_tColor1", "g_tColorA"],
    };
    for name in names {
        if let Some(path) = params.texture(name)? {
            return Ok(Some(path.to_owned()));
        }
    }
    Err(SourceAssetError::InvalidKv3(format!(
        "shader {shader} material names no known base colour texture"
    )))
}

fn tint_mask(shader: &str, params: &Params<'_>) -> Result<Option<String>> {
    // On overlays, vertex paint takes the place of the masked tint.
    let painted = shader == "csgo_static_overlay" && params.flag("F_PAINT_VERTEX_COLORS")?;
    if painted || !params.flag("F_TINT_MASK")? {
        return Ok(None);
    }
    Ok(params.texture("g_tTintMask")?.map(str::to_owned))
}

fn tint(shader: &str, params: &Params<'_>) -> Result<[f32; 3]> {
    let names: &[&str] = match shader {
        "csgo_black_unlit" => return Ok([0.0; 3]),
        // Vertex tint applies to transmitted light, not to the dust.
        "csgo_glass" => &[],
        "csgo_lightmappedgeneric" => &["g_vColorTint", "g_vLayer1Tint"],
        _ => &["g_vColorTint"],
    };
    let mut tint = [1.0_f32; 3];
    for name in names {
        if let Some(value) = params.vector(name)? {
            for (channel, encoded) in tint.iter_mut().zip(value) {
                *channel *= srgb_to_linear(encoded.max(0.0));
            }
        }
    }
    Ok(tint)
}

pub(crate) fn srgb_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.040_45 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

fn uv_transform(shader: &str, params: &Params<'_>) -> Result<([f32; 2], [f32; 2])> {
    let pair = |name: &str, default: f32| -> Result<[f32; 2]> {
        Ok(params
            .vector(name)?
            .map_or([default; 2], |value| [value[0], value[1]]))
    };
    Ok(match shader {
        "csgo_environment" | "csgo_environment_blend" => (
            pair("g_vTexCoordScale1", 1.0)?,
            pair("g_vTexCoordOffset1", 0.0)?,
        ),
        "csgo_lightmappedgeneric" => {
            if params.flag("F_TEXTURETRANSFORMS")? {
                let scale = pair("g_vLayer1TexCoordScale", 1.0)?;
                let offset = pair("g_vLayer1TexCoordOffset", 0.0)?;
                // This shader scales about a centre point.
                let center = pair("g_vLayer1TexCoordCenter", 0.5)?;
                (
                    scale,
                    std::array::from_fn(|axis| offset[axis] + center[axis] * (1.0 - scale[axis])),
                )
            } else {
                ([1.0; 2], [0.0; 2])
            }
        }
        _ => (
            pair("g_vTexCoordScale", 1.0)?,
            pair("g_vTexCoordOffset", 0.0)?,
        ),
    })
}

/// The `{ m_name, value }` lists of a material.
struct Params<'a>(&'a Kv3Value);

impl<'a> Params<'a> {
    fn find(&self, list: &str, name: &str, value: &str) -> Result<Option<&'a Kv3Value>> {
        let Some(items) = self.0.get(list) else {
            return Ok(None);
        };
        for item in items.array()? {
            if item.field("m_name")?.string()? == name {
                return item.field(value).map(Some);
            }
        }
        Ok(None)
    }

    /// Zero when absent, which is the default of every switch read here.
    fn integer(&self, list: &str, name: &str) -> Result<i64> {
        match self.find(list, name, "m_nValue")? {
            None => Ok(0),
            Some(Kv3Value::Bool(value)) => Ok(i64::from(*value)),
            Some(value) => value.integer(),
        }
    }

    fn flag(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intParams", name)? != 0)
    }

    fn attribute(&self, name: &str) -> Result<bool> {
        Ok(self.integer("m_intAttributes", name)? != 0)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "shader parameters are stored at single precision"
    )]
    fn float(&self, name: &str) -> Result<Option<f32>> {
        let Some(value) = self.find("m_floatParams", name, "m_flValue")? else {
            return Ok(None);
        };
        finite(name, [value.float()? as f32]).map(|[value]| Some(value))
    }

    fn vector(&self, name: &str) -> Result<Option<[f32; 4]>> {
        let Some(value) = self.find("m_vectorParams", name, "m_value")? else {
            return Ok(None);
        };
        finite(name, value.vector::<4>()?).map(Some)
    }

    fn texture(&self, name: &str) -> Result<Option<&'a str>> {
        let Some(value) = self.find("m_textureParams", name, "m_pValue")? else {
            return Ok(None);
        };
        Ok(Some(value.string()?).filter(|path| !path.is_empty()))
    }
}

fn finite<const N: usize>(name: &str, values: [f32; N]) -> Result<[f32; N]> {
    if values.iter().all(|value| value.is_finite()) {
        Ok(values)
    } else {
        Err(SourceAssetError::InvalidKv3(format!(
            "material parameter {name} is not finite"
        )))
    }
}

#[cfg(test)]
mod tests {
    mod real_map;

    use super::*;

    fn object(members: Vec<(&str, Kv3Value)>) -> Kv3Value {
        Kv3Value::Object(
            members
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        )
    }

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
                tint: [1.0; 3],
                model_tint_amount: 1.0,
                tint_mask: None,
                alpha: AlphaMode::Opaque,
                opacity: 1.0,
                two_sided: false,
                overlay: false,
                second_uv_set: false,
                uv_scale: [1.0; 2],
                uv_offset: [0.0; 2],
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
            (Fixture::default(), "csgo_water_fancy", SkipReason::Water),
            (
                colored(&[("F_TEXTURE_ANIMATION", 1)]),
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
}
