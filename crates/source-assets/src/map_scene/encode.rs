//! Assembled geometry and decoded textures to the `VMSC` binary form. The
//! [`Writer`] appends views and builds the manifest; each section module adds
//! the `impl Writer` block that writes its part.
use std::collections::HashMap;

use super::{
    backdrop::{SceneBackdrop, SceneCube},
    fog::{Fog, SceneFog},
    format::{Manifest, container, invalid, too_large},
    geometry::position_grid,
    lighting::{Lighting, LightmapImage},
    post::{ColorLut, Post},
    sky::SceneSky,
    texture::Textures,
};
use crate::{BatchLight, MapRenderBatch, Result};

/// Everything one artifact holds besides the textures its materials name.
#[derive(Debug, Default)]
pub(crate) struct SceneInput {
    /// The map, in draw order.
    pub(crate) batches: Vec<MapRenderBatch>,
    pub(crate) lighting: Lighting<LightmapImage>,
    pub(crate) post: Post<ColorLut>,
    pub(crate) sky: Option<SceneSky>,
    pub(crate) backdrop: Option<SceneBackdrop>,
    pub(crate) fog: SceneFog,
    /// The cubes water captures name, by index.
    pub(crate) captures: Vec<SceneCube>,
}

#[derive(Debug, Default)]
pub(super) struct Stats {
    pub(super) batches: usize,
    pub(super) materials: usize,
    pub(super) textures: usize,
    pub(super) texture_bytes: usize,
    pub(super) vertices: u64,
    pub(super) triangles: u64,
    /// Furthest a decoded coordinate lies from its source on any axis.
    pub(super) max_position_error: f32,
    /// The same for the 3D skybox, in its own units.
    pub(super) max_sky_position_error: f32,
    /// The same for texture coordinates, in texels of the colour texture's
    /// largest shipped level.
    pub(super) max_uv_error_texels: f32,
}

/// Encode `scene`, keeping the batch order, into an artifact of at most `limit`
/// bytes. Within a batch, the triangles of very wide pieces move behind the
/// others. Each batch is freed as soon as it is written: the largest maps hold
/// hundreds of MiB of geometry.
pub(super) fn encode(
    scene: SceneInput,
    textures: Textures,
    limit: usize,
) -> Result<(Vec<u8>, Stats)> {
    let grid = position_grid(&scene.batches);
    let mut writer = Writer {
        binary: Vec::with_capacity(estimate(&scene, &textures).min(limit)),
        limit,
        source: textures,
        color_indices: HashMap::new(),
        mask_indices: HashMap::new(),
        cube_indices: HashMap::new(),
        manifest: Manifest {
            position: grid,
            textures: Vec::new(),
            materials: Vec::new(),
            batches: Vec::new(),
            lighting: Lighting::default(),
            post: Post::default(),
            sky: None,
            cubes: Vec::new(),
            backdrop: None,
            fog: Fog::default(),
        },
        stats: Stats::default(),
    };
    // First, so that the cubes keep the indices the water captures hold.
    for (index, cube) in scene.captures.into_iter().enumerate() {
        if writer.cube(cube)? != index {
            return Err(invalid("water captures share a cube"));
        }
    }
    let (batches, error) = writer.batches(scene.batches, grid)?;
    writer.manifest.batches = batches;
    writer.stats.max_position_error = error;
    writer.lighting(scene.lighting)?;
    writer.post(scene.post)?;
    if let Some(sky) = scene.sky {
        writer.sky(sky)?;
    }
    if let Some(backdrop) = scene.backdrop {
        writer.backdrop(backdrop)?;
    }
    writer.fog(scene.fog)?;
    let Writer {
        binary,
        manifest,
        mut stats,
        ..
    } = writer;
    stats.batches =
        manifest.batches.len() + manifest.sky.as_ref().map_or(0, |sky| sky.batches.len());
    stats.materials = manifest.materials.len();
    stats.textures = manifest.textures.len();
    Ok((container(&manifest, binary, limit)?, stats))
}

/// About the size of the artifact, to allocate it once. Every source vertex is
/// counted once and with a tint, although a vertex that two chunks share is
/// written twice and one that no triangle names, or an untinted chunk's tint,
/// not at all.
fn estimate(scene: &SceneInput, textures: &Textures) -> usize {
    let sky = scene.sky.iter().flat_map(|sky| &sky.batches);
    let geometry = scene
        .batches
        .iter()
        .chain(sky)
        .map(|batch| {
            // Position and normal 8, coordinates 4 and tint 4 bytes a vertex,
            // then 4 for the light of a lit vertex, 4 for its lightmap
            // coordinates and 4 for each further stream the batch has.
            let light = match &batch.light {
                BatchLight::None => 0,
                BatchLight::Vertex(_) | BatchLight::Stream(_) => 4,
                BatchLight::Lightmap { .. } => 8,
            };
            let streams = batch.uvs2.len()
                + batch.paint.len()
                + batch.colors.len()
                + batch.shadows.len()
                + batch.back_light.len();
            batch.positions.len() * (16 + light) + streams * 4 + batch.triangles.len() * 6
        })
        .sum::<usize>();
    let colors = textures.colors.values().flat_map(|chain| &chain.mips);
    let masks = textures.masks.values().flat_map(|chain| &chain.mips);
    let lightmaps = scene
        .lighting
        .lightmap
        .iter()
        .flat_map(|lightmap| [&lightmap.irradiance.level, &lightmap.shadow.level]);
    let texels = colors
        .chain(masks)
        .chain(lightmaps)
        .map(|mip| mip.data.len())
        .sum::<usize>();
    let cubes = scene
        .backdrop
        .iter()
        .map(|backdrop| &backdrop.cube)
        .chain(scene.fog.cubemap.iter().map(|fog| &fog.cube))
        .chain(&scene.captures)
        .flat_map(|cube| &cube.levels)
        .map(Vec::len)
        .sum::<usize>();
    let lut = scene
        .post
        .color_correction
        .as_ref()
        .map_or(0, |lut| lut.texels.len());
    // Room for the header and manifest that end up in front.
    geometry + texels + cubes + lut + (1 << 20)
}

/// Appends the views of one artifact and builds its manifest. The section
/// modules add what they write: [`texture`](super::texture),
/// [`geometry`](super::geometry), [`material`](super::material),
/// [`lighting`](super::lighting), [`post`](super::post), [`sky`](super::sky),
/// [`backdrop`](super::backdrop) and [`fog`](super::fog).
pub(super) struct Writer {
    pub(super) binary: Vec<u8>,
    pub(super) limit: usize,
    pub(super) source: Textures,
    /// Shared textures are stored once. A name may be read both ways.
    pub(super) color_indices: HashMap<String, usize>,
    pub(super) mask_indices: HashMap<String, usize>,
    /// Sky cubes by texture name.
    pub(super) cube_indices: HashMap<String, usize>,
    pub(super) manifest: Manifest,
    pub(super) stats: Stats,
}

impl Writer {
    /// Append one view, keeping the next one aligned.
    pub(super) fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> Result<usize> {
        let offset = self.binary.len();
        self.binary.extend(bytes);
        self.binary.resize(self.binary.len().next_multiple_of(4), 0);
        if self.binary.len() > self.limit {
            return Err(too_large(self.binary.len(), self.limit));
        }
        Ok(offset)
    }
}
