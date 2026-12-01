//! Third-person glove color and metalness from the installed glove compositor.
//! The glove layer mask stores three material blend channels and an indexed
//! palette in alpha. Cloth normals and roughness remain outside the replay bake.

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
    Ok(Some(PaintBake::with_mips(edge, bake.render(edge))))
}

struct Glove {
    masks: Image,
    surface: Option<Image>,
    pattern: Option<Image>,
    palette: [[f32; 3]; 8],
    metal: [f32; 4],
    damage: [f32; 4],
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
        let texture = |name| {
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
        let metal =
            std::array::from_fn(|layer| scalar(&format!("g_fDetailMetalness{}", layer + 1), 0.0));
        let damage =
            std::array::from_fn(|layer| scalar(&format!("g_fDamageBrightness{}", layer + 1), -0.3));
        let pattern_palette = vector(params, "g_vPatternPaletteIndices", [1.0, 2.0, 3.0, 4.0])
            .map(|value| integer(value).clamp(1, 8) - 1);
        Ok(Self {
            masks,
            surface,
            pattern,
            palette,
            metal,
            damage,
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

    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let mask = self.masks.sample(u, v);
        let region = integer(self.masks.nearest(u, v)[3] * 8.0).min(7);
        let mut colour = self.palette[region];
        let mut metal = pick(self.metal.map(|v| [v]), mask)[0];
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
        let brightness = lerp(
            1.0,
            1.0 + pick(self.damage.map(|value| [value]), mask)[0],
            wear,
        );
        let colour = colour.map(|channel| channel * brightness);
        [colour[0], colour[1], colour[2], metal].map(byte)
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "small bounded image coordinates"
    )]
    fn render(&self, edge: u32) -> Vec<u8> {
        let mut image = vec![0; edge as usize * edge as usize * 4];
        image
            .par_chunks_mut(edge as usize * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let v = (y as f32 + 0.5) / edge as f32;
                for (x, texel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *texel = self.sample((x as f32 + 0.5) / edge as f32, v);
                }
            });
        image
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
