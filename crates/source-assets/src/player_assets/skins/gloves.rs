//! Glove color and textile surface response from the installed compositor.
//! The layer mask stores three material blend channels and a palette index in alpha.

use std::collections::BTreeMap;

use rayon::prelude::*;

use super::{
    Package, PaintBake, Source, attribute_names,
    composite::{lerp, pick, vector},
    material_params, procedures,
    recipe::{Composite, Params, Value},
    required,
    texture::Image,
};
use crate::{Result, SourceAssetError, VpkArchive};

pub(in crate::player_assets) fn bake_glove_paint(
    package: &VpkArchive,
    material: &str,
    kit: &str,
    seed: u32,
    wear: f32,
    edge: u32,
) -> Result<Option<PaintBake>> {
    let source = Package(package);
    let target = required(&source, material)?;
    let attributes = attribute_names(&target)?;
    if !attributes.contains(&"composite_target") {
        return Ok(None);
    }
    let mut found = Vec::new();
    if !procedures(
        &source,
        &format!("gloves/paints/{kit}.vcompmat"),
        &mut found,
    )? {
        return Ok(None);
    }
    let composite = Composite::for_target(&found, material, &attributes)?;
    let Some(paint) = composite.paint_material() else {
        return Ok(None);
    };
    let paint = required(&source, paint)?;
    if paint.field("m_shaderName")?.string()? != "csgo_customglove.vfx" {
        return Ok(None);
    }
    let left = Value::Numbers(vec![f32::from(u8::from(attributes.contains(&"left")))]);
    let params = BTreeMap::from([
        ("paint", material_params(&paint)?),
        ("target", material_params(&target)?),
        ("handedness", Params::from([("left".to_owned(), left)])),
    ]);
    let Some(params) = composite.colour_params(&params, seed)? else {
        return Ok(None);
    };
    let bake = Glove::read(&source, &params, wear.clamp(0.0, 1.0), edge)?;
    let (colour, surface) = bake.render(edge);
    let mut bake = PaintBake::with_mips(edge, colour);
    bake.surface = Some(surface);
    Ok(Some(bake))
}

struct Glove {
    masks: Image,
    surface: Option<Image>,
    pattern: Option<Image>,
    palette: [[f32; 3]; 8],
    metal: [f32; 4],
    damage: [f32; 4],
    detail: [Option<Image>; 4],
    detail_scale: [f32; 4],
    roughness_contrast: [f32; 4],
    roughness_brightness: [f32; 4],
    detail_cloth: [f32; 4],
    damage_cloth: [f32; 4],
    pattern_palette: [usize; 4],
    pattern_mode: usize,
    pattern_region: usize,
    pattern_metal: f32,
    pattern_scale: f32,
    pattern_offset: [f32; 2],
    rotation: (f32, f32),
    flipped: bool,
    wear: f32,
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "material selects a discrete authored palette or mode"
)]
fn integer(value: f32) -> usize {
    value as usize
}

impl Glove {
    fn read(source: &impl Source, params: &Params, wear: f32, edge: u32) -> Result<Self> {
        let scalar = |name: &str, default| vector(params, name, [default])[0];
        let texture = |name: &str| {
            params
                .get(name)
                .and_then(Value::text)
                .filter(|name| !name.is_empty())
                .map(|path| source.texture(path, edge))
                .transpose()
        };
        let masks = texture("g_tLayerMask")?
            .ok_or_else(|| SourceAssetError::InvalidKv3("glove without a layer mask".to_owned()))?;
        let surface = texture("g_tSurface")?;
        let pattern = if scalar("F_PATTERN", 0.0) == 0.0 {
            None
        } else {
            texture("g_tPattern")?
        };
        let palette = std::array::from_fn(|index| {
            vector(params, &format!("g_vColorTint{}", index + 1), [0.5; 3])
        });
        let layer_values = |name: &str, default| {
            std::array::from_fn(|layer| scalar(&format!("{name}{}", layer + 1), default))
        };
        let pattern_palette = vector(params, "g_vPatternPaletteIndices", [1.0, 2.0, 3.0, 4.0])
            .map(|value| integer(value).clamp(1, 8) - 1);
        Ok(Self {
            masks,
            surface,
            pattern,
            palette,
            metal: layer_values("g_fDetailMetalness", 0.0),
            damage: layer_values("g_fDamageBrightness", -0.3),
            detail: [
                texture("g_tDetail1")?,
                texture("g_tDetail2")?,
                texture("g_tDetail3")?,
                texture("g_tDetail4")?,
            ],
            detail_scale: layer_values("g_fDetailScale", 1.0),
            roughness_contrast: layer_values("g_fDetailRoughnessContrast", 1.0),
            roughness_brightness: layer_values("g_fDetailRoughnessBrightness", 1.0),
            detail_cloth: layer_values("g_fDetailCloth", 0.0),
            damage_cloth: layer_values("g_fDamageCloth", 0.0),
            pattern_palette,
            wear,
            pattern_mode: integer(scalar("g_nPatternMode", 0.0)),
            pattern_region: integer(scalar("g_nPatternReplaceIndex", 8.0)).saturating_sub(1),
            pattern_metal: scalar("g_fPatternMetalness", 0.0),
            pattern_scale: scalar("g_fPatternTexCoordScale", 1.0),
            pattern_offset: vector(params, "g_fPatternTexCoordOffset", [0.0; 2]),
            rotation: scalar("g_fPatternTexCoordRotation", 0.0)
                .to_radians()
                .sin_cos(),
            flipped: scalar("g_bFlipFixup", 0.0) != 0.0,
        })
    }

    fn sample(&self, u: f32, v: f32) -> ([u8; 4], [u8; 4]) {
        let mask = self.masks.sample(u, v);
        let layer = |values: [f32; 4]| pick(values.map(|value| [value]), mask)[0];
        let region = integer(self.masks.nearest(u, v)[3] * 8.0).min(7);
        let mut colour = self.palette[region];
        let mut metal = layer(self.metal);
        if let Some(pattern) = &self.pattern
            && (self.pattern_mode % 2 == 1 || region == self.pattern_region)
        {
            let (sin, cos) = self.rotation;
            let x = if self.flipped { -u } else { u };
            let texel = pattern.sample(
                (x * cos - v * sin) * self.pattern_scale + self.pattern_offset[0],
                (x * sin + v * cos) * self.pattern_scale + self.pattern_offset[1],
            );
            colour = if self.pattern_mode < 2 {
                pick(self.pattern_palette.map(|index| self.palette[index]), texel)
            } else {
                [texel[0], texel[1], texel[2]]
            };
            metal = self.pattern_metal;
        }
        let [curvature, cavity, _, damage] = self
            .surface
            .as_ref()
            .map_or([0.75, 1.0, 0.0, 0.0], |image| image.sample(u, v));
        let wear = (self.wear * (damage + 1.0 - curvature) * cavity).clamp(0.0, 1.0);
        let brightness = lerp(1.0, 1.0 + layer(self.damage), wear);
        let colour = colour.map(|channel| channel * brightness);
        let scale = layer(self.detail_scale);
        let gloss = layer(self.detail.each_ref().map(|image| {
            image
                .as_ref()
                .map_or(0.5, |image| image.sample(u * scale, v * scale)[3])
        }));
        // The installed compositor blends alpha as gloss, then shapes perceptual roughness.
        let roughness = (0.5
            + layer(self.roughness_contrast) * (0.85 * (1.0 - gloss).powi(2) - 0.35))
            * layer(self.roughness_brightness);
        let cloth = lerp(layer(self.detail_cloth), layer(self.damage_cloth), wear) * (1.0 - metal);
        (
            [colour[0], colour[1], colour[2], metal].map(byte),
            [roughness, metal, cavity, cloth].map(byte),
        )
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "small bounded image coordinates"
    )]
    fn render(&self, edge: u32) -> (Vec<u8>, Vec<u8>) {
        let stride = edge as usize * 4;
        let mut colour = vec![0; edge as usize * stride];
        let mut surface = vec![0; colour.len()];
        colour
            .par_chunks_mut(stride)
            .zip(surface.par_chunks_mut(stride))
            .enumerate()
            .for_each(|(y, (colours, surfaces))| {
                let v = (y as f32 + 0.5) / edge as f32;
                let pixels = colours
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(surfaces.as_chunks_mut::<4>().0);
                for (x, (colour, surface)) in pixels.enumerate() {
                    (*colour, *surface) = self.sample((x as f32 + 0.5) / edge as f32, v);
                }
            });
        (colour, surface)
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded byte"
)]
fn byte(channel: f32) -> u8 {
    (channel.clamp(0.0, 1.0) * 255.0).round() as u8
}
