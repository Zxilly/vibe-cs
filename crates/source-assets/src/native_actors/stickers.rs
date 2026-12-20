//! Project installed sticker materials into the UV islands authored on the weapon.

mod bake;
mod sample;
#[cfg(test)]
mod tests;

use std::sync::Arc;

pub(super) use bake::{BakedFinishKind, bake};
pub(super) use sample::{decode_normal, encode_normal, normalize};

use super::markup::stickermarkup;
use super::{
    Source,
    cosmetics_spec::StickerSlotSpec,
    skins::{
        SurfaceParams, read_vtex_archive_level,
        texture::{Image, srgb_to_linear},
    },
};
use crate::{Resource, Result, SourceAssetError, decode_kv3, map_render::model::Mesh};

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent installed VMAT options"
)]
pub(super) struct Sticker {
    colour: Image,
    normal: Option<Image>,
    scratches: Option<Image>,
    effects: Option<Image>,
    spectrum: Option<Image>,
    glitter_normal: Option<Image>,
    metallic: bool,
    automatic_pbr: bool,
    legacy_tint: bool,
    clamp_spectrum: bool,
    foil_mask: bool,
    paper_backing: bool,
    preserve_roughness: bool,
    scratch_strength: f32,
    wear_bias: [f32; 2],
    tint: [f32; 3],
    desaturation: f32,
    colour_boost: f32,
    sfx_boost: f32,
    albedo_levels: [f32; 3],
    metallic_levels: [f32; 3],
    dark_metallic_levels: [f32; 3],
    holo_levels: [f32; 3],
    boost_factor: f32,
    glitter_scale: f32,
    offset: [f32; 2],
    scale: f32,
    angle: (f32, f32),
    wear: f32,
    projection: Arc<[StickerDraw]>,
}

struct StickerDraw {
    material: String,
    triangles: Vec<StickerTriangle>,
}

struct StickerTriangle {
    paint: [[f32; 2]; 3],
    sticker: [[f32; 2]; 3],
}

pub(super) fn overlaps_sticker(triangle: [[f32; 2]; 3], stickers: &[Sticker]) -> bool {
    let min = [0, 1].map(|axis| {
        triangle[0][axis]
            .min(triangle[1][axis])
            .min(triangle[2][axis])
    });
    let max = [0, 1].map(|axis| {
        triangle[0][axis]
            .max(triangle[1][axis])
            .max(triangle[2][axis])
    });
    stickers.iter().any(|sticker| {
        let radius = std::f32::consts::FRAC_1_SQRT_2 / sticker.scale;
        (0..2).all(|axis| {
            min[axis] < sticker.offset[axis] + radius && max[axis] > sticker.offset[axis] - radius
        })
    })
}

pub(super) fn sticker_uvs(uvs: &[[f32; 2]], triangle: [u32; 3]) -> [[f32; 2]; 3] {
    // The weapon shader centers TEXCOORD2 before applying slot transforms.
    triangle.map(|vertex| uvs[vertex as usize].map(|uv| uv - 0.5))
}

fn read_image(source: &Source, path: Option<&str>, edge: u32) -> Result<Option<Image>> {
    let Some(path) = path else { return Ok(None) };
    let compiled;
    let path = if path.ends_with("_c") {
        path
    } else {
        compiled = format!("{path}_c");
        &compiled
    };
    match read_vtex_archive_level(source.package, path, edge).and_then(Image::from_level) {
        Ok(image) => Ok(Some(image)),
        Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

struct Placement {
    id: u32,
    offset: [f32; 2],
    scale: f32,
    rotation: f32,
    wear: f32,
}

impl Sticker {
    pub(super) fn read(
        source: &Source<'_>,
        model_bytes: &[u8],
        visible_meshes: &[&Mesh],
        slots: [Option<StickerSlotSpec>; 5],
        edge: u32,
    ) -> Result<Vec<Self>> {
        if slots.iter().all(Option::is_none) {
            return Ok(Vec::new());
        }
        let data = decode_kv3(Resource::parse(model_bytes)?.required(*b"DATA")?.data)?;
        let layouts = stickermarkup(&data);
        let active_layouts = layouts
            .iter()
            .filter(|layout| visible_meshes.iter().any(|mesh| mesh.name == layout.mesh));
        let placements = slots.into_iter().flatten().filter_map(|spec| {
            // The inventory index orders decals. The schema slot selects the
            // projection anchor even when the sticker has no translation.
            let layout = active_layouts
                .clone()
                .find(|layout| layout.slot == spec.schema_slot as usize)?;
            let dynamic = [spec.offset_x, spec.offset_y];
            let offset = if dynamic.iter().all(|value| (-0.65..=0.65).contains(value)) {
                [layout.offset[0] + dynamic[0], layout.offset[1] + dynamic[1]]
            } else {
                layout.offset
            };
            let authored_scale = layout.scale;
            let authored_rotation = layout.rotation;
            let scale = authored_scale
                * if (0.25..=4.0).contains(&spec.scale) {
                    spec.scale.recip()
                } else {
                    1.0
                };
            let rotation = authored_rotation
                + if spec.rotation.is_finite() {
                    spec.rotation.rem_euclid(360.0)
                } else {
                    0.0
                };
            let wear = if spec.wear.is_finite() {
                spec.wear.clamp(0.0, 1.0)
            } else {
                0.0
            };
            Some(Placement {
                id: spec.id,
                offset,
                scale,
                rotation,
                wear,
            })
        });
        Self::project(source, visible_meshes, placements, edge)
    }

    pub(super) fn display_case(
        source: &Source<'_>,
        meshes: &[&Mesh],
        sticker_id: u32,
        edge: u32,
    ) -> Result<Vec<Self>> {
        // The case uses the whole second UV chart. Its installed weapon
        // material uses slot zero with identity scale, rotation and offset.
        Self::project(
            source,
            meshes,
            [Placement {
                id: sticker_id,
                offset: [0.; 2],
                scale: 1.,
                rotation: 0.,
                wear: 0.,
            }],
            edge,
        )
    }

    fn project(
        source: &Source<'_>,
        visible_meshes: &[&Mesh],
        placements: impl IntoIterator<Item = Placement>,
        edge: u32,
    ) -> Result<Vec<Self>> {
        let projection: Arc<[_]> = visible_meshes
            .iter()
            .flat_map(|mesh| &mesh.draws)
            .filter(|draw| draw.has_uv && !draw.second_uvs.is_empty())
            .map(|draw| StickerDraw {
                material: draw.material.clone(),
                triangles: draw
                    .triangles
                    .iter()
                    .map(|triangle| StickerTriangle {
                        paint: triangle.map(|vertex| draw.uvs[vertex as usize]),
                        sticker: sticker_uvs(&draw.second_uvs, *triangle),
                    })
                    .collect(),
            })
            .collect();
        let schema = source.schema()?;
        let mut stickers = Vec::new();
        for Placement {
            id,
            offset,
            scale,
            rotation,
            wear,
        } in placements
        {
            let Some(path) = schema.stickers.get(&id) else {
                continue;
            };
            let angle = rotation.to_radians().sin_cos();
            let material = match source
                .read(&format!("stickers/{path}.vmat"))
                .and_then(|bytes| decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data))
            {
                Ok(material) => material,
                Err(SourceAssetError::EntryNotFound(_)) => continue,
                Err(error) => return Err(error),
            };
            let params = SurfaceParams::read(&material)?;
            let image = |name: &str| read_image(source, params.texture(name), edge);
            let Some(colour) = image("g_tSticker0")? else {
                continue;
            };
            let holo = params.enabled("g_bHolographicSticker0");
            let glitter = params.enabled("g_bGlitterSticker0");
            let foil_mask = params.enabled("g_bFoilUsingGlitterMaskSticker0");
            let number = |name: &str, default: f32| params.vector(name, [default])[0];
            let effects = if holo || glitter || foil_mask {
                image("g_tSfxMaskSticker0")?
            } else {
                None
            };
            stickers.push(Self {
                colour,
                normal: image("g_tNormalRoughnessSticker0")?,
                scratches: if wear > 0.0 {
                    image("g_tStickerScratches")?
                } else {
                    None
                },
                effects,
                spectrum: if holo {
                    image("g_tHoloSpectrumSticker0")?
                } else {
                    None
                },
                glitter_normal: if glitter {
                    image("g_tGlitterNormalSticker0")?
                } else {
                    None
                },
                metallic: params.enabled("g_bMetallicSticker0"),
                automatic_pbr: number("g_bAutomaticPBRColorFittingSticker0", 1.0) != 0.0,
                legacy_tint: params.enabled("g_bLegacyTintMultiplySticker0"),
                clamp_spectrum: number("g_bClampSpectrumVSticker0", 1.0) != 0.0,
                foil_mask,
                paper_backing: params.enabled("g_bPaperBackingSticker0"),
                preserve_roughness: params.enabled("g_bPreserveRoughnessSticker0"),
                scratch_strength: number("g_fWearScratchesSticker0", 1.0),
                wear_bias: params.vector("g_vWearBiasSticker0", [1.0; 2]),
                tint: params
                    .vector("g_vColorTintSticker0", [1.0; 3])
                    .map(srgb_to_linear),
                // Both csgo_weapon and csgo_weapon_sticker declare
                // Expression(1-this). Their shader receives the weight
                // towards luminance, not the authored saturation.
                desaturation: 1.0 - number("g_flTintSaturateSticker0", 1.0),
                colour_boost: number("g_flColorBoostSticker0", 1.0),
                sfx_boost: number("g_flSfxColorBoostSticker0", 1.0),
                albedo_levels: params.vector("g_vAlbedoLevels", [0.045, 0.737, 0.85]),
                metallic_levels: params.vector("g_vMetallicAlbedoLevels", [0.45, 0.737, 0.92]),
                dark_metallic_levels: params
                    .vector("g_vDarkMetallicAlbedoLevels", [0.1, 0.737, 0.92]),
                holo_levels: params.vector("g_vHoloAlbedoLevels", [0.05, 0.6215, 0.85]),
                boost_factor: number("g_fColorBoostFactor", 63.0),
                glitter_scale: number("g_flGlitterScaleSticker0", 1.0),
                offset,
                scale,
                angle,
                wear,
                projection: Arc::clone(&projection),
            });
        }
        Ok(stickers)
    }
}
