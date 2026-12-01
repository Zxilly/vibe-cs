//! Weapon skins baked into one texture of the body's texture space.
//!
//! The game composites a skin at run time from a paint kit's composite
//! material (`.vcompmat`): it generates a new colour and metalness texture for
//! the weapon body from the body's composite inputs (base colour, part masks,
//! position map, scales named by the body material's `composite_inputs`
//! attribute), the paint material's pattern and colours, and the shared wear
//! and grunge textures, placed by variables rolled from the item's seed. This
//! module follows that chain over the installed package and bakes one RGBA8
//! texture, colour in RGB and metalness in A, with its mips.
//!
//! The CPU bake follows the installed paint inputs and shader behavior for
//! patterns, substrate, wear and patina. Its material output is limited to
//! color and metalness. The paint's wear is held inside the item's kit range.
mod composite;
mod gloves;
mod recipe;
mod texture;

#[cfg(test)]
mod real_install;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use composite::{Inputs, Recipe};
pub(super) use gloves::bake_glove_paint;
use rayon::prelude::*;
use recipe::{Composite, attribute_names, material_params, string_attribute};
use texture::Image;

use crate::{
    Kv3Value, Resource, Result, SourceAssetError, VpkArchive, decode_kv3,
    vtex::read_vtex_archive_level,
};

/// The parts of an `items_game` paint kit a bake reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaintKit<'a> {
    pub name: &'a str,
    pub composite_material_path: Option<&'a str>,
    pub wear_remap_min: f32,
    pub wear_remap_max: f32,
}

/// RGBA8, colour in RGB and metalness in A; `mips[0]` is `edge`², each next
/// level half, down to 1×1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaintBake {
    pub edge: u32,
    pub mips: Vec<Vec<u8>>,
}

impl PaintBake {
    pub(super) fn with_mips(edge: u32, base: Vec<u8>) -> Self {
        Self {
            edge,
            mips: composite::mip_chain(base, edge),
        }
    }
}

/// Bakes `kit` with `seed` and `wear` over the texture space of the weapon
/// body material `material_path`, `edge` texels a side (a power of two).
/// `None` when `material_path` has no `@composite_inputs` or the kit's style
/// is not reproduced.
///
/// `package` is the game package from [`crate::Cs2AssetStore::package`]. A caller
/// baking many items holds one: each copy the store hands out opens the
/// archive files again, which costs tens of milliseconds on a shared folder.
pub(crate) fn bake_paint(
    package: &VpkArchive,
    material_path: &str,
    kit: &PaintKit<'_>,
    seed: u32,
    wear: f32,
    edge: u32,
) -> Result<Option<PaintBake>> {
    bake(&Package(package), material_path, kit, seed, wear, edge)
}

/// Where a bake reads compiled resources from, from any thread.
trait Source: Sync {
    /// The `DATA` tree of a compiled resource, `None` when it is not
    /// installed.
    fn data(&self, name: &str) -> Result<Option<Kv3Value>>;

    /// The smallest stored level of a texture with an edge of at least
    /// `min_edge`.
    fn texture(&self, name: &str, min_edge: u32) -> Result<Image>;
}

struct Package<'a>(&'a VpkArchive);

impl Package<'_> {
    /// The compiled bytes of `name`. Some kits name their composite material
    /// in a different case than the package stores it.
    fn compiled(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let compiled = format!("{name}_c");
        if self.0.entry(&compiled)?.is_some() {
            return self.0.read(&compiled).map(Some);
        }
        let Some(path) = self
            .0
            .entries()
            .map(crate::VpkEntry::path)
            .find(|path| path.eq_ignore_ascii_case(&compiled))
        else {
            return Ok(None);
        };
        self.0.read(path).map(Some)
    }
}

impl Source for Package<'_> {
    fn data(&self, name: &str) -> Result<Option<Kv3Value>> {
        self.compiled(name)?
            .map(|bytes| decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data))
            .transpose()
    }

    fn texture(&self, name: &str, min_edge: u32) -> Result<Image> {
        Image::from_level(read_vtex_archive_level(
            self.0,
            &format!("{name}_c"),
            min_edge,
        )?)
    }
}

fn required(source: &impl Source, name: &str) -> Result<Kv3Value> {
    source
        .data(name)?
        .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
}

/// The assembly procedures of a composite material, each include's before
/// those of the material including it. `false` when a file is not installed.
fn procedures(source: &impl Source, path: &str, found: &mut Vec<Kv3Value>) -> Result<bool> {
    let Some(document) = source.data(path)? else {
        return Ok(false);
    };
    for point in document
        .get("m_Points")
        .map_or(Ok(&[][..]), Kv3Value::array)?
    {
        let list = point
            .get("m_vecCompositeMaterialAssemblyProcedures")
            .map_or(Ok(&[][..]), Kv3Value::array)?;
        for procedure in list {
            for include in procedure
                .get("m_vecCompMatIncludes")
                .map_or(Ok(&[][..]), Kv3Value::array)?
            {
                if !procedures(source, include.string()?, found)? {
                    return Ok(false);
                }
            }
            found.push(procedure.clone());
        }
    }
    Ok(true)
}

fn bake(
    source: &impl Source,
    material_path: &str,
    kit: &PaintKit<'_>,
    seed: u32,
    wear: f32,
    edge: u32,
) -> Result<Option<PaintBake>> {
    let Some(params) = colour_params(source, material_path, kit, seed)? else {
        return Ok(None);
    };
    let Some(recipe) = Recipe::read(&params)? else {
        return Ok(None);
    };
    let inputs = load(source, &recipe, edge)?;
    let wear = wear.max(kit.wear_remap_min).min(kit.wear_remap_max);
    let top = recipe.composite(&inputs, wear, edge);
    Ok(Some(PaintBake::with_mips(edge, top)))
}

/// The parameters the kit's colour texture is generated with on this body,
/// `None` when the body takes no composite paint or the kit paints no weapon.
fn colour_params(
    source: &impl Source,
    material_path: &str,
    kit: &PaintKit<'_>,
    seed: u32,
) -> Result<Option<recipe::Params>> {
    let target = required(source, material_path)?;
    let Some(inputs_path) = string_attribute(&target, "composite_inputs")? else {
        return Ok(None);
    };
    let composite_inputs = required(source, inputs_path)?;
    let path = kit.composite_material_path.map_or_else(
        || format!("weapons/paints/legacy/{}.vcompmat", kit.name),
        str::to_owned,
    );
    let mut found = Vec::new();
    if !procedures(source, &path, &mut found)? {
        return Ok(None);
    }
    let attributes = attribute_names(&target)?;
    let composite = Composite::for_target(&found, material_path, &attributes)?;
    let Some(paint_path) = composite.paint_material() else {
        return Ok(None);
    };
    let paint = required(source, paint_path)?;
    if paint.field("m_shaderName")?.string()? != "csgo_customweapon.vfx" {
        return Ok(None);
    }
    let materials = BTreeMap::from([
        ("paint", material_params(&paint)?),
        ("composite_inputs", material_params(&composite_inputs)?),
        ("target", material_params(&target)?),
    ]);
    composite.colour_params(&materials, seed)
}

/// Reads the needed mip of each recipe texture in parallel.
fn load(source: &impl Source, recipe: &Recipe, edge: u32) -> Result<Inputs> {
    // A pattern repeated `scale` times needs that many more texels.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a small positive texel count"
    )]
    let pattern_edge =
        (edge as f32 * recipe.pattern_placement.scale.abs().clamp(1.0, 8.0)).ceil() as u32;
    let optional = [
        (recipe.base_metalness.as_ref(), edge),
        (recipe.masks.as_ref(), edge),
        (recipe.position.as_ref(), edge),
        (recipe.pattern.as_ref(), pattern_edge),
        (recipe.ambient_occlusion.as_ref(), edge),
        (recipe.surface.as_ref(), edge),
        (recipe.case_hardening.as_ref().map(|case| &case.ramp), 256),
        (
            recipe
                .case_hardening
                .as_ref()
                .and_then(|case| case.normal.as_ref()),
            edge,
        ),
        (
            recipe.overlay.as_ref().map(|overlay| &overlay.texture),
            edge,
        ),
        (
            recipe
                .overlay
                .as_ref()
                .and_then(|overlay| overlay.mask.as_ref()),
            edge,
        ),
    ];
    let ((base, wear), (grunge, optional)) = rayon::join(
        || {
            rayon::join(
                || source.texture(&recipe.base, edge),
                || source.texture(&recipe.wear, edge),
            )
        },
        || {
            rayon::join(
                || source.texture(&recipe.grunge, edge),
                || {
                    optional
                        .into_par_iter()
                        .map(|(name, min_edge)| {
                            name.map(|name| source.texture(name, min_edge)).transpose()
                        })
                        .collect::<Result<Vec<_>>>()
                },
            )
        },
    );
    let mut optional = optional?.into_iter();
    Ok(Inputs {
        base: base?,
        wear: wear?,
        grunge: grunge?,
        base_metalness: optional.next().flatten(),
        masks: optional.next().flatten(),
        position: optional.next().flatten(),
        pattern: optional.next().flatten(),
        ambient_occlusion: optional.next().flatten(),
        surface: optional.next().flatten(),
        case_ramp: optional.next().flatten(),
        case_normal: optional.next().flatten(),
        overlay: optional.next().flatten(),
        overlay_mask: optional.next().flatten(),
    })
}
