//! The materials of a scene: how a surface is drawn, one record for equal
//! surfaces, its tint baked into the vertices, and the check that each texture
//! it names suits its slot.
use serde::{Deserialize, Serialize};

use super::{
    blend::{self, Affine, Blend, ColorMatrix},
    encode::Writer,
    format::invalid,
    texture::{Encoding, Slot, Texture, texture},
    water::{self, Water},
};
use crate::{
    AlphaMode, MapRenderBatch, Result, SurfaceMaterial,
    material::{FogMode, linear_to_srgb, srgb_to_linear},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Alpha {
    Opaque,
    Cutout,
    Blend,
    Additive,
    Multiply,
    Mod2x,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "material switches; `check` ties the back normals to two-sided lit materials"
)]
pub(super) struct Material {
    /// sRGB base colour, layer 1 of a blend; absent means white, the colour
    /// coming from the tints.
    pub(super) texture: Option<usize>,
    /// A mask texture: where its red is zero the tint does not apply.
    pub(super) tint_mask: Option<usize>,
    /// The material has a mask blend whose red tint mask tints layer 1 and
    /// green layer 2, each before the two are blended. A one-channel mask
    /// reads green as zero, as CS2's sampler does, and tints layer 1 only.
    pub(super) tint_mask_layers: bool,
    pub(super) alpha: Alpha,
    /// Zero unless `alpha` is `cutout`.
    pub(super) alpha_cutoff: f32,
    pub(super) fog: FogMode,
    pub(super) opacity: f32,
    pub(super) two_sided: bool,
    /// The back faces of this two-sided lit material are shaded with the
    /// normal of the front instead of one turned towards the viewer.
    pub(super) keep_back_normals: bool,
    /// Only on a lit material without a layer blend, water or projection.
    pub(super) transmissive: Option<Transmission>,
    /// Of the colour texture (and tint mask) coordinates.
    pub(super) uv: Affine,
    /// The colour texture and tint mask are projected along the world axes the
    /// surface faces most, scaled by `uv`'s diagonal; the mesh coordinates are
    /// not sampled.
    pub(super) projected: bool,
    /// No lighting applies, and its batches carry no light.
    pub(super) unlit: bool,
    /// Coordinate units per second.
    pub(super) scroll: [f32; 2],
    pub(super) animation: Option<Animation>,
    /// Only on a lit material without a layer blend or water.
    pub(super) self_illum: Option<SelfIllum<usize>>,
    /// Rows of the colour matrix applied to the base colour: before the tint
    /// on an unlit material, after it on a lit one. Only without a blend or
    /// water.
    pub(super) color_adjust: Option<ColorMatrix>,
    /// The adjusted colour stops at zero, as foliage's does
    /// (`csgo_foliage.frag.slang`); a static overlay's goes below. Only with
    /// `color_adjust`.
    pub(super) color_adjust_clamped: bool,
    /// Multiplier of the colour, after the light.
    pub(super) color_boost: f32,
    /// Always set on opaque and cut out materials.
    pub(super) depth_write: bool,
    pub(super) depth_test: bool,
    pub(super) blend: Option<Blend<usize>>,
    pub(super) water: Option<Water<usize>>,
}

/// The light behind a lit surface that passes through it: the light from
/// behind the face times this colour adds to the light in front times the
/// albedo.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Transmission {
    /// sRGB colour on the colour texture's coordinates, times the whole vertex
    /// tint; absent where it is the albedo, tinted and colour adjusted.
    pub(super) texture: Option<usize>,
    /// Rows applied to the texture's colour before the tint; only with
    /// `texture`.
    pub(super) color_adjust: Option<ColorMatrix>,
}

/// Light a lit surface emits, added to its lit colour (VRF
/// `GetSelfIllumination`): `scale * mask * mix(1, albedo, albedo factor)`,
/// with the albedo tinted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelfIllum<T> {
    /// sRGB colour, on the colour texture's coordinates.
    pub(crate) mask: T,
    /// Linear: `2^brightness * scale * tint`.
    pub(crate) scale: [f32; 3],
    pub(crate) albedo_factor: f32,
    /// Mask coordinate units per second, on top of the colour texture's.
    pub(crate) scroll: [f32; 2],
}

impl<T> SelfIllum<T> {
    pub(crate) fn try_map<U>(&self, f: impl FnOnce(&T) -> Result<U>) -> Result<SelfIllum<U>> {
        Ok(SelfIllum {
            mask: f(&self.mask)?,
            scale: self.scale,
            albedo_factor: self.albedo_factor,
            scroll: self.scroll,
        })
    }
}

/// A sprite atlas stepped through in time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Animation {
    /// Columns and rows.
    pub(crate) grid: [u32; 2],
    pub(crate) frames: u32,
    pub(crate) frame_seconds: f32,
    pub(crate) offset_seconds: f32,
}

/// Per channel and instance byte, the sRGB byte of the vertex's whole tint:
/// `material tint * mix(1, linear(instance), model tint amount)`.
fn tint_table(surface: &SurfaceMaterial) -> [[u8; 256]; 3] {
    let amount = surface.model_tint_amount;
    surface.tint.map(|material| {
        std::array::from_fn(|byte| {
            #[allow(clippy::cast_precision_loss, reason = "a byte value")]
            let instance = srgb_to_linear(byte as f32 / 255.0);
            let total = material * ((1.0 - amount) + instance * amount);
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let encoded = (linear_to_srgb(total.clamp(0.0, 1.0)) * 255.0).round() as u8;
            encoded
        })
    })
}

/// Per alpha byte, the byte raised to the fade exponent (VRF
/// `GetTintColorLinear`).
fn fade_table(exponent: f32) -> [u8; 256] {
    std::array::from_fn(|byte| {
        #[allow(clippy::cast_precision_loss, reason = "a byte value")]
        let alpha = byte as f32 / 255.0;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a power of a value in 0..=1"
        )]
        let faded = (alpha.powf(exponent.max(1e-4)) * 255.0).round() as u8;
        faded
    })
}

/// What a batch's vertices say about their tint.
pub(super) fn tints(batch: &MapRenderBatch) -> Vec<[u8; 4]> {
    // Height blending tints each layer its own way, from the instance's
    // colour, and keeps its alpha as it is.
    if matches!(batch.surface.blend.as_deref(), Some(Blend::Height { .. })) {
        return batch.tints.clone();
    }
    let table = tint_table(&batch.surface);
    let fade = fade_table(batch.surface.fade_exponent);
    batch
        .tints
        .iter()
        .map(|&[r, g, b, a]| {
            [
                table[0][usize::from(r)],
                table[1][usize::from(g)],
                table[2][usize::from(b)],
                fade[usize::from(a)],
            ]
        })
        .collect()
}

impl Writer {
    /// The index of the material record `surface` needs; equal records are
    /// shared. A mask is only shipped for surfaces that are tinted at all.
    pub(super) fn material(&mut self, surface: &SurfaceMaterial, tinted: bool) -> Result<usize> {
        let texture = surface
            .color_texture
            .as_deref()
            .map(|name| self.color(name))
            .transpose()?;
        let tint_mask = match surface.tint_mask.as_deref().filter(|_| tinted) {
            Some(name) => self.mask(name)?,
            None => None,
        };
        let self_illum = surface
            .self_illum
            .as_ref()
            .map(|illum| illum.try_map(|name| self.color(name)))
            .transpose()?;
        let blend = surface
            .blend
            .as_ref()
            .map(|blend| blend.try_map(|name, slot| self.named(name, slot)))
            .transpose()?;
        let water = surface
            .water
            .as_ref()
            .map(|water| water.try_map(|name, slot| self.named(name, slot)))
            .transpose()?;
        let transmissive = match &surface.transmissive {
            Some(transmissive) => Some(Transmission {
                texture: transmissive
                    .texture
                    .as_deref()
                    .map(|name| self.color(name))
                    .transpose()?,
                color_adjust: transmissive.adjust,
            }),
            None => None,
        };
        let (alpha, alpha_cutoff) = match surface.alpha {
            AlphaMode::Opaque => (Alpha::Opaque, 0.0),
            AlphaMode::Cutout { reference } => (Alpha::Cutout, reference),
            AlphaMode::Blend => (Alpha::Blend, 0.0),
            AlphaMode::Additive => (Alpha::Additive, 0.0),
            AlphaMode::Multiply => (Alpha::Multiply, 0.0),
            AlphaMode::Mod2x => (Alpha::Mod2x, 0.0),
        };
        let material = Material {
            texture,
            tint_mask_layers: surface.layer_tint_mask && tint_mask.is_some(),
            tint_mask,
            alpha,
            alpha_cutoff,
            fog: surface.fog,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            keep_back_normals: surface.keep_back_normals,
            transmissive,
            uv: surface.uv,
            projected: surface.uv_set == 0,
            unlit: surface.unlit,
            scroll: surface.scroll,
            animation: surface.animation,
            self_illum,
            color_adjust: surface.texture_adjust,
            color_adjust_clamped: surface.texture_adjust.is_some()
                && surface.shader == "csgo_foliage",
            color_boost: surface.color_boost,
            depth_write: surface.depth_write,
            depth_test: surface.depth_test,
            blend,
            water,
        };
        let materials = &mut self.manifest.materials;
        Ok(materials
            .iter()
            .position(|known| *known == material)
            .unwrap_or_else(|| {
                materials.push(material);
                materials.len() - 1
            }))
    }
}

impl Material {
    /// Its probe-lit batches may carry the probes' light off their back: a lit
    /// material without a layer blend, water or projection that is
    /// transmissive, or two-sided and reverses the normal of its back faces
    /// (`SurfaceMaterial::lit_from_behind`).
    pub(super) fn lit_from_behind(&self) -> bool {
        let layered = matches!(self.blend, Some(Blend::Height { .. } | Blend::Mask { .. }));
        !self.unlit
            && !layered
            && self.water.is_none()
            && !self.projected
            && (self.transmissive.is_some() || (self.two_sided && !self.keep_back_normals))
    }
}

pub(super) fn check(material: &Material, textures: &[Texture]) -> Result<()> {
    let reference = |index: usize, accepts: fn(Encoding) -> bool| {
        if !accepts(texture(textures, index)?.encoding) {
            return Err(invalid("texture of the wrong kind for its slot"));
        }
        Ok(index)
    };
    let slot = |&index: &usize, slot: Slot| match slot {
        Slot::Colour => reference(index, Encoding::is_colour),
        Slot::ColourOrMask => {
            reference(index, |encoding| encoding.is_colour() || encoding.is_mask())
        }
    };
    if let Some(index) = material.texture {
        reference(index, Encoding::is_colour)?;
    }
    if let Some(index) = material.tint_mask {
        reference(index, Encoding::is_mask)?;
    }
    if material.tint_mask_layers
        && (material.tint_mask.is_none() || !matches!(material.blend, Some(Blend::Mask { .. })))
    {
        return Err(invalid("layer tint mask"));
    }
    let plain = material.blend.is_none() && material.water.is_none();
    if let Some(illum) = &material.self_illum {
        reference(illum.mask, Encoding::is_colour)?;
        let layered = matches!(
            material.blend,
            Some(Blend::Height { .. } | Blend::Mask { .. })
        );
        if material.unlit
            || layered
            || material.water.is_some()
            || illum.scale.iter().any(|&channel| channel < 0.0)
        {
            return Err(invalid("self illumination"));
        }
    }
    if material.color_adjust.is_some() && !plain {
        return Err(invalid("colour adjustment of a blend or water"));
    }
    if material.color_adjust_clamped && material.color_adjust.is_none() {
        return Err(invalid("clamped colour adjustment without one"));
    }
    let blended = !matches!(material.alpha, Alpha::Opaque | Alpha::Cutout);
    if material.color_boost < 0.0 || (!blended && !material.depth_write) {
        return Err(invalid("colour boost or depth write"));
    }
    if let Some(blend) = &material.blend {
        blend.try_map(slot)?;
        blend::check(material, blend)?;
    }
    if let Some(water) = &material.water {
        water.try_map(slot)?;
        water::check(material, water)?;
    }
    #[allow(clippy::float_cmp, reason = "the classifier writes exactly one")]
    let fog_suits_alpha = match material.fog {
        FogMode::Tint => true,
        FogMode::Fade => matches!(
            material.alpha,
            Alpha::Blend | Alpha::Additive | Alpha::Multiply
        ),
        FogMode::Mod2x => material.alpha == Alpha::Mod2x,
        // Drawn as one opaque sheet, which takes no opacity.
        FogMode::Premixed => material.alpha == Alpha::Mod2x && material.opacity == 1.0,
        FogMode::Glass => material.alpha == Alpha::Blend,
    };
    if !fog_suits_alpha {
        return Err(invalid("fog of the wrong kind for the alpha mode"));
    }
    if material.keep_back_normals && (!material.two_sided || material.unlit) {
        return Err(invalid(
            "back normals kept on a one-sided or unlit material",
        ));
    }
    if let Some(transmissive) = &material.transmissive {
        if let Some(index) = transmissive.texture {
            reference(index, Encoding::is_colour)?;
        }
        let layered = matches!(
            material.blend,
            Some(Blend::Height { .. } | Blend::Mask { .. })
        );
        if material.unlit
            || layered
            || material.water.is_some()
            || material.projected
            || (transmissive.color_adjust.is_some() && transmissive.texture.is_none())
        {
            return Err(invalid("transmissive material"));
        }
    }
    let projection_only =
        material.blend.is_none() && material.water.is_none() && material.animation.is_none();
    if material.projected && !projection_only {
        return Err(invalid("projected material"));
    }
    if let Some(animation) = material.animation {
        let [columns, rows] = animation.grid;
        if animation.frames == 0
            || u64::from(animation.frames) > u64::from(columns) * u64::from(rows)
            || animation.frame_seconds <= 0.0
        {
            return Err(invalid("animation"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
