//! The `csgo_effects.vfx` draws of a 3D skybox. Geometry stays in prefab
//! coordinates for the same camera as the opaque sky. Texture names use the
//! prefab's package search order, with sRGB colour and linear red masks.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::super::{
    Assembler, AssetSource, MapRenderBatch, MapRenderReport, Model, Packages, entities, invalid,
    items, probes, text,
};
use crate::{Kv3Value, Result, SourceAssetError, VpkArchive};

use super::parameter;

/// Authored sky material parameters. The sky shader receives linear gains.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code, reason = "used by the backdrop extraction wiring")]
pub(super) struct BackdropMaterial {
    pub(super) brightness: f32,
    pub(super) render_gain: f32,
    pub(super) rotation: f32,
    pub(super) horizon_offset: f32,
    pub(super) tint: [f32; 3],
}

#[allow(dead_code, reason = "used by the backdrop extraction wiring")]
impl BackdropMaterial {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "sky shader parameters are f32"
    )]
    pub(super) fn read(material: &Kv3Value) -> Result<Self> {
        let scalar = |name| -> Result<f32> {
            Ok(parameter(material, "m_floatParams", "m_flValue", name)?
                .map(Kv3Value::float)
                .transpose()?
                .unwrap_or(0.0) as f32)
        };
        let tint = parameter(material, "m_vectorParams", "m_value", "g_vTint")?
            .map(Kv3Value::vector::<4>)
            .transpose()?
            .map_or([1.0; 3], |[r, g, b, _]| [r, g, b]);
        let params = Self {
            brightness: scalar("g_flBrightnessExposureBias")?.exp2(),
            render_gain: scalar("g_flRenderOnlyExposureBias")?.exp2(),
            rotation: scalar("g_flRotation")?,
            horizon_offset: scalar("g_flHorizonOffset")?,
            tint,
        };
        if [
            params.brightness,
            params.render_gain,
            params.rotation,
            params.horizon_offset,
        ]
        .into_iter()
        .chain(params.tint)
        .any(|value| !value.is_finite())
        {
            return Err(invalid("sky material has a nonfinite shader parameter"));
        }
        Ok(params)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct SkyEffectsBundle {
    pub(crate) layers: Vec<SkyEffectLayer>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkyEffectLayer {
    pub(crate) material: String,
    pub(crate) positions: Vec<[f32; 3]>,
    pub(crate) normals: Vec<[f32; 3]>,
    pub(crate) uvs: Vec<[f32; 2]>,
    /// RGB is sRGB, alpha is linear.
    pub(crate) tints: Vec<[u8; 4]>,
    pub(crate) triangles: Vec<[u32; 3]>,
    pub(crate) render_order: i32,
    pub(crate) params: SkyEffectParams,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent VMAT shader switches"
)]
pub(crate) struct SkyEffectParams {
    pub(crate) color_texture: String,
    pub(crate) masks: [SkyEffectMask; 3],
    pub(crate) tint_mask: Option<String>,
    pub(crate) address: [SkyEffectAddress; 2],
    pub(crate) color_scroll: [f32; 2],
    pub(crate) color_boost: f32,
    /// The authored sRGB tint. The material's fourth component is unused.
    pub(crate) color_tint: [f32; 3],
    pub(crate) opacity_scale: f32,
    pub(crate) fresnel: SkyEffectFade,
    pub(crate) fresnel_exponent: f32,
    pub(crate) fade: SkyEffectFade,
    pub(crate) fade_distance: f32,
    pub(crate) fog_enabled: bool,
    pub(crate) blend: SkyEffectBlend,
    pub(crate) two_sided: bool,
    pub(crate) flip_backface_normals: bool,
    pub(crate) depth_test: bool,
    pub(crate) depth_feather: Option<SkyEffectFeather>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkyEffectMask {
    pub(crate) texture: Option<String>,
    pub(crate) pan_speed: [f32; 2],
    pub(crate) scale: [f32; 2],
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SkyEffectFade {
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) falloff: f32,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SkyEffectFeather {
    pub(crate) distance: f32,
    pub(crate) falloff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SkyEffectAddress {
    Repeat,
    Mirror,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SkyEffectBlend {
    Translucent,
    Additive,
}

impl SkyEffectParams {
    fn read(data: &Kv3Value) -> Result<Self> {
        let texture = |name| {
            parameter(data, "m_textureParams", "m_pValue", name)?
                .map(Kv3Value::string)
                .transpose()
                .map(|path| path.filter(|path| !path.is_empty()).map(str::to_owned))
        };
        let integer = |name, default| match parameter(data, "m_intParams", "m_nValue", name)? {
            Some(Kv3Value::Bool(value)) => Ok(i64::from(*value)),
            Some(value) => value.integer(),
            None => Ok(default),
        };
        let flag = |name| Ok::<_, SourceAssetError>(integer(name, 0)? != 0);
        let scalar = |name, default| {
            let Some(value) = parameter(data, "m_floatParams", "m_flValue", name)? else {
                return Ok(default);
            };
            #[allow(
                clippy::cast_possible_truncation,
                reason = "single-precision shader uniforms"
            )]
            let value = value.float()? as f32;
            if !value.is_finite() {
                return Err(invalid(format!("non-finite sky effect parameter {name}")));
            }
            Ok(value)
        };
        let vector = |name, default| {
            let value = parameter(data, "m_vectorParams", "m_value", name)?
                .map_or(Ok([default; 4]), Kv3Value::vector::<4>)?;
            if value.iter().any(|value| !value.is_finite()) {
                return Err(invalid(format!("non-finite sky effect parameter {name}")));
            }
            Ok(value)
        };
        let pair = |name, default| vector(name, default).map(|[x, y, ..]| [x, y]);
        let mask = |texture_name, pan, scale| {
            Ok::<_, SourceAssetError>(SkyEffectMask {
                texture: texture(texture_name)?,
                pan_speed: pair(pan, 0.0)?,
                scale: pair(scale, 1.0)?,
            })
        };
        let fade = |min, max, falloff| {
            Ok::<_, SourceAssetError>(SkyEffectFade {
                min: scalar(min, 0.0)?,
                max: scalar(max, 1.0)?,
                falloff: scalar(falloff, 1.0)?,
            })
        };
        let address = |name| match integer(name, 0)? {
            0 => Ok(SkyEffectAddress::Repeat),
            1 => Ok(SkyEffectAddress::Mirror),
            2 => Ok(SkyEffectAddress::Clamp),
            mode => Err(invalid(format!("sky effect texture address mode {mode}"))),
        };
        let [red, green, blue, _] = vector("g_vColorTint", 1.0)?;
        let two_sided = flag("F_RENDER_BACKFACES")?;
        Ok(Self {
            color_texture: texture("g_tColor")?
                .ok_or_else(|| invalid("sky effect has no g_tColor"))?,
            masks: [
                mask("g_tMask1", "g_vMask1PanSpeed", "g_vMask1Scale")?,
                mask("g_tMask2", "g_vMask2PanSpeed", "g_vMask2Scale")?,
                mask("g_tMask3", "g_vMask3PanSpeed", "g_vMask3Scale")?,
            ],
            tint_mask: if flag("F_TINT_MASK")? {
                texture("g_tTintMask")?
            } else {
                None
            },
            address: [
                address("g_nTextureAddressModeU")?,
                address("g_nTextureAddressModeV")?,
            ],
            color_scroll: pair("g_vTexCoordScrollSpeed", 0.0)?,
            color_boost: scalar("g_flColorBoost", 1.0)?,
            color_tint: [red, green, blue],
            opacity_scale: scalar("g_flOpacityScale", 1.0)?,
            fresnel: fade("g_flFresnelMin", "g_flFresnelMax", "g_flFresnelFalloff")?,
            fresnel_exponent: scalar("g_flFresnelExponent", 0.001)?,
            fade: fade("g_flFadeMin", "g_flFadeMax", "g_flFadeFalloff")?,
            fade_distance: scalar("g_flFadeDistance", 1.0)?,
            fog_enabled: integer("g_bFogEnabled", 1)? != 0,
            blend: if flag("F_ADDITIVE_BLEND")? {
                SkyEffectBlend::Additive
            } else {
                SkyEffectBlend::Translucent
            },
            two_sided,
            flip_backface_normals: two_sided && !flag("F_DONT_FLIP_BACKFACE_NORMALS")?,
            depth_test: !flag("F_DISABLE_Z_BUFFERING")?,
            depth_feather: if flag("F_DEPTH_FEATHER")? {
                Some(SkyEffectFeather {
                    distance: scalar("g_flFeatherDistance", 0.0)?,
                    falloff: scalar("g_flFeatherFalloff", 1.0)?,
                })
            } else {
                None
            },
        })
    }
}

/// `map_name` is the target from the main map's skybox reference (without
/// `maps/` or the extension). Search the prefab VPK before shared game VPKs.
pub(crate) fn extract(packages: &[&VpkArchive], map_name: &str) -> Result<SkyEffectsBundle> {
    let mut assets = Packages(packages);
    let world = required(&mut assets, &format!("maps/{map_name}/world.vwrld"))?;
    let mut source = EffectsSource {
        assets,
        materials: HashMap::new(),
    };
    let mut report = MapRenderReport::default();
    let entities = entities::read(&mut source, &world, &mut report)?;
    let mut assembler = Assembler {
        source: &mut source,
        models: HashMap::new(),
        materials: HashMap::new(),
        batches: BTreeMap::new(),
        triangles: 0,
        lightmapped: false,
        sky: false,
        report,
    };
    for node in items(&world, "m_worldNodes")? {
        let path = text(node, "m_worldNodePrefix")?.replace('\\', "/");
        let node = required(assembler.source, &format!("{path}.vwnod"))?;
        assembler.node(&node)?;
    }
    assembler.entities(&entities)?;
    let batches = assembler.batches.into_values();
    let layers = batches
        .map(|batch| layer(batch, &source.materials))
        .collect::<Result<_>>()?;
    Ok(SkyEffectsBundle { layers })
}

fn required(source: &mut impl AssetSource, name: &str) -> Result<Kv3Value> {
    source
        .data(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

fn layer(batch: MapRenderBatch, materials: &HashMap<String, Kv3Value>) -> Result<SkyEffectLayer> {
    let params = SkyEffectParams::read(&materials[&batch.material])
        .map_err(|error| invalid(format!("{}: {error}", batch.material)))?;
    Ok(SkyEffectLayer {
        material: batch.material,
        normals: probes::normals(&batch.positions, &batch.triangles),
        positions: batch.positions,
        uvs: batch.uvs,
        tints: batch.tints,
        triangles: batch.triangles,
        render_order: batch.overlay_order,
        params,
    })
}

/// Use the same placement, material override, LOD and winding code as the
/// opaque sky. The placement assembler needs only base streams and has no
/// depth feather pass. Keep the original material for the effect renderer.
struct EffectsSource<'a> {
    assets: Packages<'a>,
    materials: HashMap<String, Kv3Value>,
}

impl AssetSource for EffectsSource<'_> {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        let data = self.assets.data(name)?;
        if !Path::new(name)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vmat"))
        {
            return Ok(data);
        }
        let Some(Kv3Value::Object(mut data)) = data else {
            return Ok(None);
        };
        if !matches!(
            data.get("m_shaderName")
                .and_then(|value| value.string().ok()),
            Some("csgo_effects" | "csgo_effects.vfx")
        ) {
            return Ok(None);
        }
        self.materials
            .insert(name.to_owned(), Kv3Value::Object(data.clone()));
        if let Some(Kv3Value::Array(flags)) = data.get_mut("m_intParams") {
            flags.retain(|flag| text(flag, "m_name").ok() != Some("F_DEPTH_FEATHER"));
        }
        Ok(Some(Kv3Value::Object(data)))
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        self.assets.model(name)
    }

    fn compiled(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        self.assets.compiled(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Cs2AssetStore, SkyPackage, VtexEncoding, decode_vtex_mask_chain, decode_vtex_mip_chain,
        map_render::{
            sky_map_name,
            tests::{floats, int, list, object, string},
        },
    };

    #[test]
    fn separates_backdrop_gains_from_direction_and_tint() {
        let float = |name, value| {
            object([
                ("m_name", string(name)),
                ("m_flValue", Kv3Value::Float(value)),
            ])
        };
        let material = object([
            (
                "m_floatParams",
                list(vec![
                    float("g_flBrightnessExposureBias", -1.0),
                    float("g_flRenderOnlyExposureBias", 2.0),
                    float("g_flRotation", 0.25),
                    float("g_flHorizonOffset", -0.125),
                ]),
            ),
            (
                "m_vectorParams",
                list(vec![object([
                    ("m_name", string("g_vTint")),
                    ("m_value", floats([0.25, 0.5, 0.75, 1.0])),
                ])]),
            ),
        ]);
        let p = BackdropMaterial::read(&material).unwrap();
        assert_eq!(
            p,
            BackdropMaterial {
                brightness: 0.5,
                render_gain: 4.0,
                rotation: 0.25,
                horizon_offset: -0.125,
                tint: [0.25, 0.5, 0.75],
            }
        );
    }

    #[test]
    fn reads_shader_defaults_and_independent_mask_slots() {
        let param = |name, key, value| object([("m_name", string(name)), (key, value)]);
        let material = object([
            (
                "m_intParams",
                list(vec![
                    param("F_ADDITIVE_BLEND", "m_nValue", int(1)),
                    param("g_bFogEnabled", "m_nValue", Kv3Value::Bool(false)),
                    param("g_nTextureAddressModeU", "m_nValue", int(2)),
                ]),
            ),
            (
                "m_textureParams",
                list(vec![
                    param("g_tColor", "m_pValue", string("sun.vtex")),
                    param("g_tMask3", "m_pValue", string("noise.vtex")),
                ]),
            ),
            (
                "m_vectorParams",
                list(vec![
                    param("g_vMask3Scale", "m_value", floats([5.0, 6.0, 9.0, 0.0])),
                    param(
                        "g_vMask3PanSpeed",
                        "m_value",
                        floats([-0.01, 0.04, 0.0, 0.0]),
                    ),
                ]),
            ),
        ]);
        let p = SkyEffectParams::read(&material).unwrap();
        assert_eq!(p.blend, SkyEffectBlend::Additive);
        assert_eq!(
            p.address,
            [SkyEffectAddress::Clamp, SkyEffectAddress::Repeat]
        );
        assert!(!p.fog_enabled);
        assert!(p.depth_test);
        assert!(p.depth_feather.is_none());
        assert_eq!(p.masks[0].texture, None);
        assert_eq!(p.masks[0].scale, [1.0, 1.0]);
        assert_eq!(p.masks[0].pan_speed, [0.0, 0.0]);
        assert_eq!(p.masks[1].texture, None);
        assert_eq!(p.masks[2].texture.as_deref(), Some("noise.vtex"));
        assert_eq!(p.masks[2].scale, [5.0, 6.0]);
        assert_eq!(p.masks[2].pan_speed, [-0.01, 0.04]);
        let json = serde_json::to_value(p).unwrap();
        assert_eq!(json["colorTexture"], "sun.vtex");
        assert_eq!(json["blend"], "additive");
        assert_eq!(
            json["fade"],
            serde_json::json!({"min": 0.0, "max": 1.0, "falloff": 1.0})
        );
        assert_eq!(json["colorTint"], serde_json::json!([1.0, 1.0, 1.0]));
    }

    fn installed(
        store: &Cs2AssetStore,
        map: &str,
        check: impl FnOnce(SkyEffectsBundle, &mut Packages<'_>),
    ) {
        let sources = store.map_scene_sources(map).expect("map scene sources");
        let archives = sources
            .packages
            .iter()
            .map(VpkArchive::open)
            .collect::<Result<Vec<_>>>()
            .unwrap();
        let map_packages = archives.iter().collect::<Vec<_>>();
        let name = sky_map_name(&map_packages, map)
            .unwrap()
            .expect("actual skybox_reference");
        let sky = match sources.sky.expect("installed prefab") {
            SkyPackage::Loose(path) => VpkArchive::open(path).unwrap(),
            SkyPackage::Nested { package, entry } => {
                archives[package].open_nested(&entry).unwrap().unwrap()
            }
        };
        let packages = std::iter::once(&sky)
            .chain(map_packages)
            .collect::<Vec<_>>();
        let effects = extract(&packages, &name).unwrap();
        println!(
            "{map} ({name}): {} layers, {} triangles",
            effects.layers.len(),
            effects
                .layers
                .iter()
                .map(|layer| layer.triangles.len())
                .sum::<usize>()
        );
        let mut assets = Packages(&packages);
        let mut textures = std::collections::BTreeSet::new();
        for layer in &effects.layers {
            println!(
                "  {}: {} triangles, {:?}, feather {:?}",
                layer.material,
                layer.triangles.len(),
                layer.params.blend,
                layer.params.depth_feather
            );
            let count = layer.positions.len();
            assert_eq!(layer.uvs.len(), count);
            assert_eq!(layer.normals.len(), count);
            assert_eq!(layer.tints.len(), count);
            assert!(
                layer
                    .triangles
                    .iter()
                    .flatten()
                    .all(|&index| (index as usize) < count)
            );
            let p = &layer.params;
            if textures.insert((&p.color_texture, true)) {
                let bytes = assets.compiled(&p.color_texture).unwrap().unwrap();
                assert!(
                    !decode_vtex_mip_chain(&bytes, 2048).unwrap().mips.is_empty(),
                    "{}",
                    p.color_texture
                );
            }
            for path in p
                .masks
                .iter()
                .filter_map(|mask| mask.texture.as_ref())
                .chain(p.tint_mask.iter())
            {
                if textures.insert((path, false)) {
                    let bytes = assets.compiled(path).unwrap().unwrap();
                    assert!(
                        !decode_vtex_mask_chain(&bytes, 2048).unwrap().is_empty(),
                        "{path}"
                    );
                }
            }
        }
        check(effects, &mut assets);
    }

    #[test]
    #[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
    fn extracts_installed_sky_effects() {
        let store = Cs2AssetStore::open(std::path::PathBuf::from(
            std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"),
        ))
        .unwrap();
        installed(&store, "de_mirage", |effects, assets| {
            assert_eq!(effects.layers.len(), 4);
            let find = |name: &str| {
                effects
                    .layers
                    .iter()
                    .find(|layer| layer.material == name)
                    .unwrap()
            };
            let clouds = find("materials/effects/clouds_001.vmat");
            assert_eq!(clouds.triangles.len(), 270);
            let p = &clouds.params;
            assert_eq!(p.blend, SkyEffectBlend::Translucent);
            assert!(!p.fog_enabled);
            assert_eq!(p.color_boost, 1.5);
            assert_eq!(
                p.color_texture,
                "materials/effects/glows/sun_glow_003_trans_psd_716d1bb6.vtex"
            );
            let color =
                decode_vtex_mip_chain(&assets.compiled(&p.color_texture).unwrap().unwrap(), 2048)
                    .unwrap();
            assert_eq!(color.encoding, VtexEncoding::Bc7);
            assert_eq!((color.mips[0].width, color.mips[0].height), (512, 512));
            for (mask, (path, size, pan, scale)) in p.masks.iter().zip([
                (
                    "materials/effects/clouds_001_mask_psd_a537be2a.vtex",
                    2048,
                    [-0.002, 0.004],
                    [5.0, 6.0],
                ),
                (
                    "materials/effects/noise_fractal_001_mask_psd_88aff3b4.vtex",
                    256,
                    [0.0, 0.001],
                    [1.0, 1.5],
                ),
                (
                    "materials/effects/noise_fractal_001_mask_psd_88aff3b4.vtex",
                    256,
                    [-0.01, 0.01],
                    [5.0, 5.0],
                ),
            ]) {
                assert_eq!(mask.texture.as_deref(), Some(path));
                assert_eq!(mask.pan_speed, pan);
                assert_eq!(mask.scale, scale);
                let levels =
                    decode_vtex_mask_chain(&assets.compiled(path).unwrap().unwrap(), 2048).unwrap();
                assert_eq!((levels[0].width, levels[0].height), (size, size));
                assert_ne!(levels[0].data.iter().min(), levels[0].data.iter().max());
            }
            for name in ["sun_disc_glow_001", "sun_glow_001"] {
                let layer = find(&format!("materials/effects/glows/{name}.vmat"));
                assert_eq!(layer.triangles.len(), 2);
                assert_eq!(layer.params.blend, SkyEffectBlend::Additive);
            }
            let dust = find("materials/effects/smoke/dust_002_skybox.vmat");
            assert_eq!(dust.triangles.len(), 26);
            assert!(dust.params.depth_feather.is_some());
        });
        for (map, count, total, material, material_triangles) in [
            ("de_anubis", 3, 450, "vertigo_clouds_001.vmat", 304),
            ("de_inferno", 2, 18, "cloud_001_b.vmat", 16),
            ("de_nuke", 4, 932, "nuke_clouds_003.vmat", 270),
            ("de_train", 2, 144, "train_clouds_001.vmat", 124),
            ("de_overpass", 1, 124, "nuke_clouds_001.vmat", 124),
            ("de_dust2", 3, 98, "dust_001_skybox.vmat", 36),
        ] {
            installed(&store, map, |effects, _| {
                assert_eq!(effects.layers.len(), count, "{map}");
                assert_eq!(
                    effects
                        .layers
                        .iter()
                        .map(|layer| layer.triangles.len())
                        .sum::<usize>(),
                    total,
                    "{map}"
                );
                assert!(
                    effects
                        .layers
                        .iter()
                        .any(|layer| layer.material.ends_with(material)
                            && layer.triangles.len() == material_triangles),
                    "{map}: {material}"
                );
            });
        }
    }
}

impl SkyEffectParams {
    pub(crate) fn texture_paths(&self) -> impl Iterator<Item = (&str, bool)> {
        std::iter::once((self.color_texture.as_str(), true))
            .chain(
                self.masks
                    .iter()
                    .filter_map(|mask| mask.texture.as_deref())
                    .map(|name| (name, false)),
            )
            .chain(self.tint_mask.as_deref().map(|name| (name, false)))
    }
}
