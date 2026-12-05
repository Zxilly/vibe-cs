//! Assembled geometry and decoded textures to the `VMSC` binary form: tints
//! resolved to one colour per vertex, coordinates quantised to 16 bits and
//! batches split to 16-bit indices.
use std::collections::{BTreeMap, HashMap};

use super::{
    cluster,
    format::{
        Alpha, Backdrop, Batch, DynamicProp, Encoding, FORMAT, Level, MAX_BATCH_VERTICES, Manifest,
        Material, Mip, PositionGrid, PropGeometry, Section as BatchSection, Sky, SkyCamera,
        Texture, Uvs, Visibility, container,
    },
    rebase::{Rebased, rebase, sampled},
    shading::{ActorLighting, Blend, Lighting, Lightmap, OcclusionChannel, Slot, SurfaceLayer},
};
use crate::{
    AlphaMode, BatchLight, MapRenderBatch, Result, SourceAssetError, SurfaceMaterial, VtexMip,
    VtexMipChain,
    container::Section,
    map_render::{
        DrawMembership, WorldVisibility, ambient::MapAmbientBundle, lighting::BakedLocalLight,
        sky::effects::SkyEffectsBundle, visibility,
    },
    material::srgb_to_linear,
};

const STEPS: f64 = 65_535.0;
const WHITE: [u8; 4] = [255; 4];
/// What a vertex without painted weights reads as.
const UNPAINTED: [u8; 4] = [0, 0, 0, 255];

#[derive(Default)]
struct Memberships {
    arena: Vec<u16>,
    offsets: HashMap<Vec<u16>, u32>,
}

impl Memberships {
    fn slice(&mut self, clusters: &[u16]) -> Result<[u32; 2]> {
        if clusters.is_empty() {
            return Ok([0, 0]);
        }
        let length = u32::try_from(clusters.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("visibility membership length"))?;
        if let Some(&offset) = self.offsets.get(clusters) {
            return Ok([offset, length]);
        }
        let offset = u32::try_from(self.arena.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("visibility membership offset"))?;
        self.offsets.insert(clusters.to_vec(), offset);
        self.arena.extend(clusters);
        Ok([offset, length])
    }

    fn runs(
        &mut self,
        draws: &[DrawMembership],
        vertices: &[u32],
        indices: &[u16],
    ) -> Result<Vec<[u32; 3]>> {
        if draws.is_empty() {
            return Ok(Vec::new());
        }
        let mut ranges = Vec::<[u32; 3]>::new();
        let mut last = usize::MAX;
        let mut membership = [0, 0];
        for (triangle, indices) in indices.as_chunks::<3>().0.iter().enumerate() {
            let vertex = vertices[usize::from(indices[0])];
            let previous_draw = last;
            if last == usize::MAX
                || vertex < draws[last].first_vertex
                || draws
                    .get(last + 1)
                    .is_some_and(|next| vertex >= next.first_vertex)
            {
                let draw = draws.partition_point(|draw| draw.first_vertex <= vertex);
                last = draw.checked_sub(1).unwrap_or(usize::MAX);
            }
            if last == usize::MAX || vertex >= draws[last].end_vertex {
                membership = [0, 0];
            } else if membership[1] == 0 || previous_draw != last {
                membership = self.slice(&draws[last].clusters)?;
            }
            let end = u32::try_from((triangle + 1) * 3)
                .map_err(|_| SourceAssetError::ArithmeticOverflow("visibility index range"))?;
            let [offset, len] = membership;
            if let Some(previous) = ranges
                .last_mut()
                .filter(|previous| previous[1..] == membership)
            {
                previous[0] = end;
            } else {
                ranges.push([end, offset, len]);
            }
        }
        if ranges.len() == 1 && ranges[0][2] == 0 {
            ranges.clear();
        }
        Ok(ranges)
    }
}

fn write_visibility(
    binary: &mut Section,
    source: visibility::Visibility,
    memberships: Memberships,
) -> Result<Visibility> {
    Ok(Visibility {
        min: source.min,
        max: source.max,
        grid_size: source.grid_size,
        cluster_count: source.cluster_count,
        row_bytes: source.row_bytes,
        row_count: source.rows.len() / source.row_bytes,
        sky_cluster: source.sky_cluster,
        sun_cluster: source.sun_cluster,
        node_count: source.nodes.len(),
        nodes: binary.view(
            source
                .nodes
                .into_iter()
                .flatten()
                .flat_map(u32::to_le_bytes),
        )?,
        region_count: source.regions.len(),
        regions: binary.view(
            source
                .regions
                .into_iter()
                .flatten()
                .flat_map(u32::to_le_bytes),
        )?,
        mask_count: source.masks.len(),
        masks: binary.view(source.masks.into_iter().flat_map(u64::to_le_bytes))?,
        rows: binary.view(source.rows)?,
        membership_count: memberships.arena.len(),
        memberships: binary.view(memberships.arena.into_iter().flat_map(u16::to_le_bytes))?,
    })
}

/// Everything one artifact holds besides the textures its materials name.
#[derive(Debug, Default)]
pub(crate) struct SceneInput {
    /// The map, in draw order.
    pub(crate) batches: Vec<MapRenderBatch>,
    pub(crate) dynamic_props: Vec<DynamicProp<Vec<MapRenderBatch>>>,
    pub(crate) lighting: Lighting<LightmapImage, Vec<u8>>,
    pub(crate) actor_lighting: Option<ActorLighting<Vec<[u8; 4]>>>,
    pub(crate) has_light_probes: bool,
    pub(crate) sky: Option<SceneSky>,
    pub(crate) backdrop: Option<SceneBackdrop>,
    pub(crate) fog_backdrop: Option<SceneBackdrop>,
    pub(crate) environment_brdf: Option<Vec<u8>>,
    pub(crate) baked_local_lights: Vec<BakedLocalLight>,
    pub(crate) ambient: MapAmbientBundle,
}

impl SceneInput {
    fn world_batches(&self) -> impl Iterator<Item = &MapRenderBatch> {
        self.batches
            .iter()
            .chain(self.dynamic_props.iter().flat_map(|prop| &prop.geometry))
    }
}

/// One level of a lightmap texture, its blocks as stored.
#[derive(Debug, PartialEq)]
pub(crate) struct LightmapImage {
    pub(crate) encoding: Encoding,
    pub(crate) level: VtexMip,
}

/// The 3D skybox. Its batches name textures of the same [`Textures`] as the
/// map's, and are lit per vertex if at all.
#[derive(Debug)]
pub(crate) struct SceneSky {
    pub(crate) reference: [f32; 3],
    pub(crate) camera: SkyCamera,
    pub(crate) sun_direction: [f32; 3],
    pub(crate) sun_color: [f32; 3],
    pub(crate) fog: Option<super::Atmosphere>,
    pub(crate) fog_backdrop: Option<SceneBackdrop>,
    pub(crate) effects: SkyEffectsBundle,
    pub(crate) ambient: MapAmbientBundle,
    /// In sky space, in draw order.
    pub(crate) batches: Vec<MapRenderBatch>,
}

/// The 2D sky cube, its blocks as stored.
#[derive(Debug, PartialEq)]
pub(crate) struct SceneBackdrop {
    /// Face edge of the first level.
    pub(crate) size: u32,
    /// Largest first; each holds six unsigned BC6H faces, +X -X +Y -Y +Z -Z.
    pub(crate) levels: Vec<Vec<u8>>,
    pub(crate) intensity: [f32; 3],
    pub(crate) shader: Option<[f32; 3]>,
    pub(crate) yaw: f32,
}

/// The decoded textures the materials name, by the names they use.
#[derive(Debug, Default)]
pub(super) struct Textures {
    pub(super) colors: BTreeMap<String, VtexMipChain>,
    /// A tint mask that a batch names but this does not hold is left out.
    pub(super) masks: BTreeMap<String, Vec<VtexMip>>,
    pub(super) volumes: BTreeMap<String, ([u32; 3], Vec<u8>)>,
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
    mut textures: Textures,
    limit: usize,
    mut visibility: Option<WorldVisibility>,
) -> Result<(Vec<u8>, Stats)> {
    if limit == super::MAP_SCENE_MAX_BYTES {
        bound_texture_detail(&scene, &mut textures, limit - 12 * 1024 * 1024);
    }
    let grid = position_grid(&scene.batches);
    let mut writer = Writer {
        binary: Section::new(FORMAT, estimate(&scene, &textures), limit),
        source: textures,
        color_indices: HashMap::new(),
        mask_indices: HashMap::new(),
        alpha_cutoffs: HashMap::new(),
        volume_indices: HashMap::new(),
        memberships: Memberships::default(),
        manifest: Manifest {
            position: grid,
            textures: Vec::new(),
            materials: Vec::new(),
            batches: Vec::new(),
            visibility: None,
            dynamic_props: Vec::new(),
            lighting: Lighting::default(),
            actor_lighting: None,
            has_light_probes: scene.has_light_probes,
            sky: None,
            backdrop: None,
            fog_backdrop: None,
            environment_brdf: None,
            baked_local_lights: scene.baked_local_lights,
            ambient: scene.ambient,
            foliage_volumes: Vec::new(),
        },
        stats: Stats::default(),
    };
    let (batches, error) = writer.batches(scene.batches, grid, true, visibility.as_mut())?;
    writer.manifest.batches = batches;
    writer.stats.max_position_error = error;
    if let Some(visibility) = visibility {
        let memberships = std::mem::take(&mut writer.memberships);
        writer.manifest.visibility = Some(write_visibility(
            &mut writer.binary,
            visibility.volume,
            memberships,
        )?);
    }
    for prop in scene.dynamic_props {
        let position = position_grid(&prop.geometry);
        let (batches, error) = writer.batches(prop.geometry, position, false, None)?;
        writer.stats.max_position_error = writer.stats.max_position_error.max(error);
        writer.manifest.dynamic_props.push(DynamicProp {
            identity: prop.identity,
            geometry: PropGeometry { position, batches },
        });
    }
    writer.lighting(scene.lighting)?;
    if let Some(probes) = scene.actor_lighting {
        writer.manifest.actor_lighting = Some(ActorLighting {
            origin: probes.origin,
            step: probes.step,
            dimensions: probes.dimensions,
            data: writer.binary.view(probes.data.into_iter().flatten())?,
        });
    }
    let mut sky_fog_backdrop = None;
    if let Some(mut sky) = scene.sky {
        sky_fog_backdrop = sky.fog_backdrop.take();
        writer.sky(sky)?;
    }
    let mut backdrops = Vec::new();
    writer.manifest.backdrop = writer.backdrop(scene.backdrop.as_ref(), &mut backdrops)?;
    writer.manifest.fog_backdrop = writer.backdrop(scene.fog_backdrop.as_ref(), &mut backdrops)?;
    let cube = writer.backdrop(sky_fog_backdrop.as_ref(), &mut backdrops)?;
    if let Some(sky) = &mut writer.manifest.sky {
        sky.fog_backdrop = cube;
    }
    if let Some(brdf) = scene.environment_brdf {
        writer.stats.texture_bytes += brdf.len();
        writer.manifest.environment_brdf = Some(writer.view(brdf)?);
    }
    let Writer {
        binary,
        manifest,
        mut stats,
        ..
    } = writer;
    stats.batches = manifest.batches.len()
        + manifest
            .dynamic_props
            .iter()
            .map(|prop| prop.geometry.batches.len())
            .sum::<usize>()
        + manifest.sky.as_ref().map_or(0, |sky| sky.batches.len());
    stats.materials = manifest.materials.len();
    stats.textures = manifest.textures.len();
    Ok((container(&manifest, binary.bytes, limit)?, stats))
}

/// Leave headroom for quantization splits and the manifest on dense maps.
/// Trade one mip at a time by visible area and texture role. Losing the
/// next octave on a texture costs four times as much as losing its first.
fn bound_texture_detail(scene: &SceneInput, textures: &mut Textures, target: usize) {
    let mut excess = estimate(scene, textures).saturating_sub(target);
    if excess == 0 {
        return;
    }
    let usage = super::gather::texture_priority(
        scene.world_batches().map(|batch| (batch, 1.0)).chain(
            scene
                .sky
                .iter()
                .flat_map(|sky| sky.batches.iter().map(|batch| (batch, 0.05))),
        ),
    );
    let mut chains = textures
        .colors
        .iter_mut()
        .map(|(name, chain)| (name, &mut chain.mips))
        .chain(textures.masks.iter_mut())
        .filter(|(_, mips)| mips.len() > 1)
        .map(|(name, mips)| {
            (
                usage.get(name.as_str()).copied().unwrap_or_default(),
                mips,
                0,
            )
        })
        .collect::<Vec<_>>();
    let mut candidates = Vec::new();
    for (index, (area, mips, _)) in chains.iter().enumerate() {
        for (level, mip) in mips.iter().take(mips.len() - 1).enumerate() {
            let edge = mip.width.max(mip.height);
            if edge <= 64 {
                break;
            }
            // The byte savings are smaller at each octave. This naturally
            // protects the lower tiers and keeps large visible surfaces sharp.
            #[allow(clippy::cast_precision_loss, reason = "relative priority only")]
            let benefit_per_byte = area / mip.data.len() as f64;
            candidates.push((benefit_per_byte, index, level));
        }
    }
    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (_, index, level) in candidates {
        let (_, mips, drop) = &mut chains[index];
        excess = excess.saturating_sub(mips[level].data.len());
        *drop = level + 1;
        if excess == 0 {
            break;
        }
    }
    for (_, mips, drop) in chains {
        mips.drain(..drop);
    }
}

/// Roughly the binary size, to allocate it once.
fn estimate(scene: &SceneInput, textures: &Textures) -> usize {
    let sky = scene.sky.iter().flat_map(|sky| &sky.batches);
    let geometry = scene
        .world_batches()
        .chain(sky)
        .map(|batch| {
            let optional = batch.uvs2.len() + batch.paint.len() + batch.colors.len();
            // Ten bytes of position and coordinate, tint and light.
            batch.positions.len() * 18
                + batch.normals.len() * 2
                + optional * 4
                + batch.triangles.len() * 6
        })
        .sum::<usize>();
    let colors = textures.colors.values().flat_map(|chain| &chain.mips);
    let masks = textures.masks.values().flatten();
    let lightmaps = scene.lighting.lightmap.iter().flat_map(|lightmap| {
        [&lightmap.irradiance.level, &lightmap.shadow.level]
            .into_iter()
            .chain(lightmap.directional.iter().map(|image| &image.level))
    });
    let texels = colors
        .chain(masks)
        .chain(lightmaps)
        .map(|mip| mip.data.len())
        .sum::<usize>();
    let backdrop = scene
        .backdrop
        .iter()
        .flat_map(|backdrop| &backdrop.levels)
        .map(Vec::len)
        .sum::<usize>();
    // Room for the header and manifest that end up in front.
    let reflections = scene
        .lighting
        .local_ibl
        .iter()
        .flat_map(|ibl| &ibl.mips)
        .map(Vec::len)
        .sum::<usize>();
    let volumes = textures
        .volumes
        .values()
        .map(|(_, bytes)| bytes.len())
        .sum::<usize>();
    geometry + texels + backdrop + reflections + volumes + (1 << 20)
}

/// The smallest and the 65535th step of a grid that spans `low..=high`.
fn axis(low: f32, high: f32) -> (f32, f32) {
    if low > high {
        return (0.0, 1.0);
    }
    #[allow(clippy::cast_possible_truncation, reason = "the step is stored as f32")]
    let step = ((f64::from(high) - f64::from(low)) / STEPS) as f32;
    // A flat axis needs no steps, but a zero one cannot be divided by.
    (low, if step > 0.0 { step } else { 1.0 })
}

pub(crate) fn bounds<const N: usize>(
    values: impl Iterator<Item = [f32; N]>,
) -> ([f32; N], [f32; N]) {
    values.fold(
        ([f32::INFINITY; N], [f32::NEG_INFINITY; N]),
        |(low, high), value| {
            (
                std::array::from_fn(|i| low[i].min(value[i])),
                std::array::from_fn(|i| high[i].max(value[i])),
            )
        },
    )
}

fn position_grid(batches: &[MapRenderBatch]) -> PositionGrid {
    let (low, high) = bounds(
        batches
            .iter()
            .flat_map(|batch| batch.positions.iter().copied()),
    );
    let axes: [(f32, f32); 3] = std::array::from_fn(|i| axis(low[i], high[i]));
    PositionGrid {
        origin: axes.map(|(origin, _)| origin),
        step: axes.map(|(_, step)| step),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the u16 range first"
)]
fn quantise(value: f32, origin: f32, step: f32) -> u16 {
    ((f64::from(value) - f64::from(origin)) / f64::from(step))
        .round()
        .clamp(0.0, STEPS) as u16
}

fn error(value: f32, q: u16, origin: f32, step: f32) -> f32 {
    #[allow(clippy::cast_possible_truncation, reason = "a small difference")]
    let error =
        (f64::from(origin) + f64::from(q) * f64::from(step) - f64::from(value)).abs() as f32;
    error
}

fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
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

/// What a batch's vertices say about their tint.
fn tints(batch: &MapRenderBatch) -> Vec<[u8; 4]> {
    // Height blending tints each layer its own way, from the instance's colour.
    if matches!(batch.surface.blend.as_deref(), Some(Blend::Height { .. })) {
        return batch.tints.clone();
    }
    let table = tint_table(&batch.surface);
    batch
        .tints
        .iter()
        .map(|&[r, g, b, a]| {
            [
                table[0][usize::from(r)],
                table[1][usize::from(g)],
                table[2][usize::from(b)],
                a,
            ]
        })
        .collect()
}

/// The source vertices and local indices of one batch of at most 65535 vertices.
#[derive(Debug, Default)]
pub(super) struct Chunk {
    pub(super) vertices: Vec<u32>,
    pub(super) indices: Vec<u16>,
}

/// Cut a batch into chunks of 16-bit indices, keeping the triangle order. A
/// vertex that triangles of two chunks share is copied into both.
pub(super) fn split(
    vertex_count: usize,
    triangles: &[[u32; 3]],
    mut emit: impl FnMut(&Chunk) -> Result<()>,
) -> Result<()> {
    const UNUSED: u16 = u16::MAX;
    let mut local = vec![UNUSED; vertex_count];
    let mut chunk = Chunk::default();
    for triangle in triangles {
        let new = triangle
            .iter()
            .filter(|&&vertex| local[vertex as usize] == UNUSED)
            .count();
        if chunk.vertices.len() + new > MAX_BATCH_VERTICES {
            emit(&chunk)?;
            for &vertex in &chunk.vertices {
                local[vertex as usize] = UNUSED;
            }
            chunk.vertices.clear();
            chunk.indices.clear();
        }
        for &vertex in triangle {
            let slot = &mut local[vertex as usize];
            if *slot == UNUSED {
                *slot = u16::try_from(chunk.vertices.len())
                    .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex"))?;
                chunk.vertices.push(vertex);
            }
            chunk.indices.push(*slot);
        }
    }
    if !chunk.indices.is_empty() {
        emit(&chunk)?;
    }
    Ok(())
}

/// What the chunks of one source batch share.
struct Source<'a> {
    batch: &'a MapRenderBatch,
    rebased: &'a Rebased<'a>,
    /// The tint of each vertex as stored.
    tints: &'a [[u8; 4]],
    material: usize,
    grid: PositionGrid,
    partition: bool,
    visibility: &'a [DrawMembership],
    /// Texels per coordinate unit of each set, to express its error in.
    texels: [[f32; 2]; 2],
}

/// The chunks written for one batch list.
#[derive(Default)]
struct Written {
    batches: Vec<Batch>,
    max_position_error: f32,
}

struct Writer {
    binary: Section,
    source: Textures,
    /// Shared textures are stored once. A name may be read both ways.
    color_indices: HashMap<String, usize>,
    mask_indices: HashMap<String, usize>,
    alpha_cutoffs: HashMap<(usize, u32), Vec<f32>>,
    volume_indices: HashMap<String, usize>,
    memberships: Memberships,
    manifest: Manifest,
    stats: Stats,
}

impl Writer {
    /// Append one view, keeping the next one aligned.
    fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> Result<usize> {
        self.binary.view(bytes)
    }

    fn texture(&mut self, encoding: Encoding, mips: Vec<VtexMip>) -> Result<usize> {
        let mips = mips
            .into_iter()
            .map(|mip| {
                let length = mip.data.len();
                self.stats.texture_bytes += length;
                Ok(Mip {
                    width: mip.width,
                    height: mip.height,
                    offset: self.view(mip.data)?,
                    length,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        self.manifest.textures.push(Texture { encoding, mips });
        Ok(self.manifest.textures.len() - 1)
    }

    fn color(&mut self, name: &str) -> Result<usize> {
        if let Some(&index) = self.color_indices.get(name) {
            return Ok(index);
        }
        let chain = self
            .source
            .colors
            .remove(name)
            .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()))?;
        let index = self.texture(Encoding::of_vtex(chain.encoding), chain.mips)?;
        self.color_indices.insert(name.to_owned(), index);
        Ok(index)
    }

    fn mask(&mut self, name: &str) -> Result<Option<usize>> {
        if let Some(&index) = self.mask_indices.get(name) {
            return Ok(Some(index));
        }
        let Some(mips) = self.source.masks.remove(name) else {
            return Ok(None);
        };
        let index = self.texture(Encoding::R8, mips)?;
        self.mask_indices.insert(name.to_owned(), index);
        Ok(Some(index))
    }

    /// A texture that a blend or water material names.
    fn named(&mut self, name: &str, slot: Slot) -> Result<usize> {
        let held_as_colour =
            self.color_indices.contains_key(name) || self.source.colors.contains_key(name);
        if slot == Slot::ColourOrMask && !held_as_colour {
            return self
                .mask(name)?
                .ok_or_else(|| SourceAssetError::EntryNotFound(name.to_owned()));
        }
        self.color(name)
    }

    fn optional_texture(&mut self, name: Option<&str>, slot: Slot) -> Result<Option<usize>> {
        let Some(name) = name else {
            return Ok(None);
        };
        if self.source.colors.contains_key(name) || self.color_indices.contains_key(name) {
            return self.color(name).map(Some);
        }
        if slot == Slot::ColourOrMask {
            return self.mask(name);
        }
        Ok(None)
    }

    fn foliage_volume(&mut self, name: &str) -> Result<Option<usize>> {
        if let Some(&index) = self.volume_indices.get(name) {
            return Ok(Some(index));
        }
        let Some((dimensions, data)) = self.source.volumes.remove(name) else {
            return Ok(None);
        };
        self.stats.texture_bytes += data.len();
        let offset = self.view(data)?;
        let index = self.manifest.foliage_volumes.len();
        self.manifest
            .foliage_volumes
            .push(super::format::FoliageVolume { dimensions, offset });
        self.volume_indices.insert(name.to_owned(), index);
        Ok(Some(index))
    }

    /// The index of the material record `surface` needs; equal records are
    /// shared. A mask is only shipped for surfaces that are tinted at all.
    fn material(&mut self, batch: &MapRenderBatch, tinted: bool) -> Result<usize> {
        let surface = &batch.surface;
        let texture = surface
            .color_texture
            .as_deref()
            .map(|name| self.color(name))
            .transpose()?;
        let tint_mask = match surface.tint_mask.as_deref().filter(|_| tinted) {
            Some(name) => self.mask(name)?,
            None => None,
        };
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
        let wetness = surface
            .wetness
            .as_ref()
            .map(|wetness| wetness.try_map(|name| self.color(name)).map(Box::new))
            .transpose()?;
        let (alpha, alpha_cutoff) = match surface.alpha {
            AlphaMode::Opaque => (Alpha::Opaque, 0.0),
            AlphaMode::Cutout { reference } => (Alpha::Cutout, reference),
            AlphaMode::Blend => (Alpha::Blend, 0.0),
            AlphaMode::Additive => (Alpha::Additive, 0.0),
            AlphaMode::Multiply => (Alpha::Multiply, 0.0),
            AlphaMode::Mod2x => (Alpha::Mod2x, 0.0),
        };
        let mut surface_layers = Vec::with_capacity(surface.surface_layers.len());
        for layer in &surface.surface_layers {
            let normal_roughness = layer
                .normal_roughness
                .as_deref()
                .filter(|name| {
                    self.source.colors.contains_key(*name) || self.color_indices.contains_key(*name)
                })
                .map(|name| self.color(name))
                .transpose()?;
            let occlusion = if let Some(name) = &layer.occlusion {
                if self.source.colors.contains_key(name) || self.color_indices.contains_key(name) {
                    Some(self.color(name)?)
                } else if layer.occlusion_channel == OcclusionChannel::R {
                    self.mask(name)?
                } else {
                    None
                }
            } else {
                None
            };
            surface_layers.push(SurfaceLayer {
                normal_roughness,
                occlusion,
                normal_uv: layer.normal_uv,
                normal_uv_set: layer.normal_uv_set,
                occlusion_channel: layer.occlusion_channel,
                occlusion_uv: layer.occlusion_uv,
                occlusion_uv_set: layer.occlusion_uv_set,
            });
        }
        if !surface_layers
            .iter()
            .any(|layer| layer.normal_roughness.is_some() || layer.occlusion.is_some())
        {
            surface_layers.clear();
        }
        let response = &batch.response;
        let glass = response
            .glass
            .as_ref()
            .map(|glass| -> Result<_> {
                Ok(super::Glass {
                    tint: glass
                        .tint
                        .as_ref()
                        .map(|name| self.color(name))
                        .transpose()?,
                    opacity_range: glass.opacity_range,
                    roughness: glass.roughness,
                })
            })
            .transpose()?;
        let parallax = response
            .parallax
            .as_ref()
            .map(|parallax| -> Result<_> {
                let mut layer = |layer: &super::ParallaxLayer<String>| -> Result<_> {
                    Ok(super::ParallaxLayer {
                        color: self.color(&layer.color)?,
                        offset: layer.offset,
                        refraction: layer.refraction,
                        blur: layer.blur,
                        emissive: layer.emissive,
                    })
                };
                let layers = [layer(&parallax.layers[0])?, layer(&parallax.layers[1])?];
                Ok(super::Parallax {
                    mask: self.named(&parallax.mask, Slot::ColourOrMask)?,
                    layers,
                    emissive_fresnel: parallax.emissive_fresnel,
                })
            })
            .transpose()?;
        let detail = response
            .detail
            .iter()
            .map(|detail| -> Result<_> {
                let mut texture = |name: &Option<String>, slot| {
                    name.as_deref()
                        .map(|name| self.named(name, slot))
                        .transpose()
                };
                Ok(super::Detail {
                    layer: detail.layer,
                    color: texture(&detail.color, Slot::Colour)?,
                    normal: texture(&detail.normal, Slot::Colour)?,
                    mask: texture(&detail.mask, Slot::ColourOrMask)?,
                    mode: detail.mode,
                    uv: detail.uv,
                    uv_set: detail.uv_set,
                    mask_uv_set: detail.mask_uv_set,
                    strength: detail.strength,
                    blend_factor: detail.blend_factor,
                    blend_to_full: detail.blend_to_full,
                    gamma22: detail.gamma22,
                    tint: detail.tint,
                })
            })
            .collect::<Result<_>>()?;
        let alpha_cutoffs =
            texture
                .filter(|_| alpha == Alpha::Cutout)
                .map_or_else(Vec::new, |index| {
                    self.alpha_cutoffs
                        .entry((index, alpha_cutoff.to_bits()))
                        .or_insert_with(|| {
                            coverage_cutoffs(
                                &self.manifest.textures[index],
                                &self.binary.bytes,
                                alpha_cutoff,
                            )
                        })
                        .clone()
                });
        let effects = self.material_effects(&response.effects)?;
        let two_texture = surface
            .two_texture
            .as_ref()
            .map(|layer| -> Result<_> {
                Ok(super::TwoTexture {
                    texture: self.color(&layer.texture)?,
                    primary_uv: layer.primary_uv,
                    secondary_uv: layer.secondary_uv,
                    offset_rate: layer.offset_rate,
                })
            })
            .transpose()?;
        let material = Material {
            surface_layers,
            wetness,
            texture,
            tint_mask,
            alpha,
            alpha_cutoff,
            alpha_cutoffs,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            dont_flip_backface_normals: surface.dont_flip_backface_normals,
            no_shadow_cast: surface.no_shadow_cast,
            alpha_edge_strength: surface.alpha_edge_strength,
            two_texture,
            uv_scale: surface.uv_scale,
            uv_offset: surface.uv_offset,
            unlit: surface.unlit,
            scroll: surface.scroll,
            animation: surface.animation,
            blend,
            water,
            response: super::MapMaterialResponse {
                effects,
                metalness: response.metalness,
                reflectance: response.reflectance,
                detail,
                water_refraction_limit: response.water_refraction_limit,
                metalness_texture: response.metalness_texture,
                glass,
                parallax,
            },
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

    fn material_effects(
        &mut self,
        effects: &crate::map_render::material::MapMaterialEffects<String>,
    ) -> Result<crate::map_render::material::MapMaterialEffects<usize>> {
        use crate::{
            map_render::material::MapMaterialEffects,
            material::{
                FoliageParams, SelfIllumParams, TransmissiveParams, WaterFoamCausticsParams,
            },
        };
        let self_illum = effects
            .self_illum
            .as_ref()
            .map(|effect| -> Result<_> {
                Ok(SelfIllumParams {
                    mask_texture: self
                        .optional_texture(effect.mask_texture.as_deref(), Slot::ColourOrMask)?,
                    tint: effect.tint,
                    brightness: effect.brightness,
                    scale: effect.scale,
                    albedo_factor: effect.albedo_factor,
                    scroll_speed: effect.scroll_speed,
                    use_secondary_uv: effect.use_secondary_uv,
                })
            })
            .transpose()?;
        let foliage = effects
            .foliage
            .as_ref()
            .map(|effect| -> Result<_> {
                Ok(FoliageParams {
                    surface: effect.surface.clone(),
                    noise_map: effect
                        .noise_map
                        .as_deref()
                        .map(|name| self.foliage_volume(name))
                        .transpose()?
                        .flatten(),
                    wind: effect.wind.clone(),
                })
            })
            .transpose()?;
        let transmissive = effects
            .transmissive
            .as_ref()
            .map(|effect| -> Result<_> {
                Ok(TransmissiveParams {
                    texture: self.optional_texture(effect.texture.as_deref(), Slot::Colour)?,
                    use_albedo: effect.use_albedo,
                    disable_shadows: effect.disable_shadows,
                })
            })
            .transpose()?;
        let water_foam_caustics = effects
            .water_foam_caustics
            .as_ref()
            .map(|effect| -> Result<_> {
                Ok(WaterFoamCausticsParams {
                    foam_texture: self
                        .optional_texture(effect.foam_texture.as_deref(), Slot::Colour)?,
                    debris_normal_texture: self
                        .optional_texture(effect.debris_normal_texture.as_deref(), Slot::Colour)?,
                    caustics_enabled: effect.caustics_enabled,
                    caustics_strength: effect.caustics_strength,
                    foam_scale: effect.foam_scale,
                    foam_depth: effect.foam_depth,
                    foam_range: effect.foam_range,
                    foam_wobble: effect.foam_wobble,
                    foam_color: effect.foam_color,
                    debris_normal_strength: effect.debris_normal_strength,
                    caustic_uv_scale: effect.caustic_uv_scale,
                    caustic_distortion: effect.caustic_distortion,
                    caustic_sharpness: effect.caustic_sharpness,
                    caustic_depth_falloff: effect.caustic_depth_falloff,
                    caustic_shadow_cutoff: effect.caustic_shadow_cutoff,
                    caustics_tint: effect.caustics_tint,
                })
            })
            .transpose()?;
        Ok(MapMaterialEffects {
            self_illum,
            foliage,
            transmissive,
            water_foam_caustics,
        })
    }

    fn batches(
        &mut self,
        batches: Vec<MapRenderBatch>,
        grid: PositionGrid,
        world: bool,
        mut visibility: Option<&mut WorldVisibility>,
    ) -> Result<(Vec<Batch>, f32)> {
        let mut written = Written::default();
        for batch in batches {
            let draws = visibility
                .as_deref_mut()
                .map_or_else(Vec::new, |v| v.take_draws(&batch));
            self.batch(&batch, grid, world, &draws, &mut written)?;
        }
        Ok((written.batches, written.max_position_error))
    }

    fn batch(
        &mut self,
        batch: &MapRenderBatch,
        grid: PositionGrid,
        world: bool,
        visibility: &[DrawMembership],
        written: &mut Written,
    ) -> Result<()> {
        let tints = tints(batch);
        let tinted = tints.iter().any(|&tint| tint != WHITE);
        let material = self.material(batch, tinted)?;
        let partition = world
            && !batch.overlay
            && !batch.surface.overlay
            && batch.surface.water.is_none()
            && matches!(
                batch.surface.alpha,
                AlphaMode::Opaque | AlphaMode::Cutout { .. }
            );
        let transforms = sampled(&batch.surface, &batch.response.detail);
        let top = self.manifest.materials[material]
            .texture
            .map(|texture| &self.manifest.textures[texture].mips[0]);
        #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
        let [width, height] = top.map_or([0.0; 2], |top| [top.width as f32, top.height as f32]);
        let texels = transforms.each_ref().map(|set| {
            std::array::from_fn(|axis| {
                set.iter()
                    .map(|rows| (width * rows[0][axis]).hypot(height * rows[1][axis]))
                    .fold(0.0, f32::max)
            })
        });
        let rebased = rebase(
            &transforms,
            batch.surface.animation.is_none(),
            &batch.uvs,
            &batch.uvs2,
            &batch.triangles,
        )?;
        let source = Source {
            batch,
            rebased: &rebased,
            tints: &tints,
            material,
            grid,
            partition,
            visibility,
            texels,
        };
        for triangles in &rebased.groups {
            let mut emit = |triangles: &[[u32; 3]]| {
                split(batch.positions.len(), triangles, |chunk| {
                    self.chunk(&source, chunk, written)
                })
            };
            if batch.response.glass.is_some() && world && !batch.overlay {
                for pane in glass_tiles(&batch.positions, triangles).values() {
                    emit(pane)?;
                }
            } else {
                emit(triangles)?;
            }
        }
        Ok(())
    }

    /// One coordinate set of a chunk, on a grid of its own.
    fn coordinates(
        &mut self,
        coordinates: &[[f32; 2]],
        texels: [f32; 2],
        chunk: &Chunk,
    ) -> Result<Uvs> {
        let coordinate = |vertex: u32| coordinates[vertex as usize];
        let (low, high) = bounds(chunk.vertices.iter().map(|&vertex| coordinate(vertex)));
        let axes: [(f32, f32); 2] = std::array::from_fn(|i| axis(low[i], high[i]));
        let mut quantised = Vec::with_capacity(chunk.vertices.len() * 4);
        for &vertex in &chunk.vertices {
            let uv = coordinate(vertex);
            for i in 0..2 {
                let (origin, step) = axes[i];
                let q = quantise(uv[i], origin, step);
                quantised.extend_from_slice(&q.to_le_bytes());
                self.stats.max_uv_error_texels = self
                    .stats
                    .max_uv_error_texels
                    .max(error(uv[i], q, origin, step) * texels[i]);
            }
        }
        Ok(Uvs {
            origin: axes.map(|(origin, _)| origin),
            step: axes.map(|(_, step)| step),
            offset: self.view(quantised)?,
        })
    }

    /// Four bytes per vertex of a chunk, left out when there are none or every
    /// vertex holds what an absent view reads as.
    fn stream(
        &mut self,
        values: &[[u8; 4]],
        absent: [u8; 4],
        chunk: &Chunk,
    ) -> Result<Option<usize>> {
        if values.is_empty()
            || chunk
                .vertices
                .iter()
                .all(|&vertex| values[vertex as usize] == absent)
        {
            return Ok(None);
        }
        self.view(
            chunk
                .vertices
                .iter()
                .flat_map(|&vertex| values[vertex as usize]),
        )
        .map(Some)
    }

    fn chunk(&mut self, source: &Source<'_>, chunk: &Chunk, written: &mut Written) -> Result<()> {
        let &Source {
            batch,
            rebased,
            tints,
            material,
            grid,
            partition,
            visibility,
            texels,
        } = source;
        let mut positions = Vec::with_capacity(chunk.vertices.len() * 6);
        for &vertex in &chunk.vertices {
            let position = batch.positions[vertex as usize];
            for (i, value) in position.into_iter().enumerate() {
                let (origin, step) = (grid.origin[i], grid.step[i]);
                let q = quantise(value, origin, step);
                positions.extend_from_slice(&q.to_le_bytes());
                written.max_position_error = written
                    .max_position_error
                    .max(error(value, q, origin, step));
            }
        }

        let positions = self.view(positions)?;
        let normals = if batch.normals.is_empty() {
            None
        } else {
            Some(
                self.view(
                    chunk
                        .vertices
                        .iter()
                        .flat_map(|&vertex| octahedral_normal(batch.normals[vertex as usize])),
                )?,
            )
        };
        let uvs = self.coordinates(&rebased.uvs, texels[0], chunk)?;
        let uvs2 = (!rebased.uvs2.is_empty())
            .then(|| self.coordinates(&rebased.uvs2, texels[1], chunk))
            .transpose()?;
        let tints = self.stream(tints, WHITE, chunk)?;
        let paint = self.stream(&batch.paint, UNPAINTED, chunk)?;
        let colors = self.stream(&batch.colors, WHITE, chunk)?;
        // Light is never left out: every lit batch has its probe light, and a
        // lightmapped one its lightmap coordinates as well.
        let (coordinates, light) = match &batch.light {
            BatchLight::None => (None, None),
            BatchLight::Lightmap { coordinates, light } => (Some(coordinates), Some(light)),
            BatchLight::Vertex(light) => (None, Some(light)),
        };
        let lightmap_uvs = coordinates
            .map(|coordinates| {
                self.view(chunk.vertices.iter().flat_map(|&vertex| {
                    let [u, v] = coordinates[vertex as usize].map(u16::to_le_bytes);
                    [u[0], u[1], v[0], v[1]]
                }))
            })
            .transpose()?;
        let light = light
            .map(|light| {
                self.view(
                    chunk
                        .vertices
                        .iter()
                        .flat_map(|&vertex| light[vertex as usize]),
                )
            })
            .transpose()?;
        let indices = self.view(chunk.indices.iter().flat_map(|index| index.to_le_bytes()))?;
        let runs = self
            .memberships
            .runs(visibility, &chunk.vertices, &chunk.indices)?;
        let visibility_runs = if runs.is_empty() {
            None
        } else {
            let count = runs.len();
            let offset = self.view(runs.into_iter().flatten().flat_map(u32::to_le_bytes))?;
            Some([offset, count])
        };
        let sections = if partition {
            let quantize = |point: [f32; 3]| {
                std::array::from_fn(|axis| {
                    quantise(point[axis], grid.origin[axis], grid.step[axis])
                })
            };
            cluster::sections(&batch.positions, &chunk.vertices, &chunk.indices)
                .into_iter()
                .map(|section| BatchSection {
                    index_count: section.index_count,
                    min: quantize(section.min),
                    max: quantize(section.max),
                })
                .collect()
        } else {
            Vec::new()
        };
        self.stats.vertices += chunk.vertices.len() as u64;
        self.stats.triangles += chunk.indices.len() as u64 / 3;
        written.batches.push(Batch {
            distance_fade: batch.distance_fade,
            material,
            overlay: batch.overlay || batch.surface.overlay,
            order: batch.overlay_order,
            vertex_count: chunk.vertices.len(),
            index_count: chunk.indices.len(),
            uv_origin: uvs.origin,
            uv_step: uvs.step,
            positions,
            normals,
            uvs: uvs.offset,
            uvs2,
            tints,
            paint,
            colors,
            lightmap_uvs,
            light,
            indices,
            sections,
            visibility_runs,
        });
        Ok(())
    }

    fn lighting(&mut self, lighting: Lighting<LightmapImage, Vec<u8>>) -> Result<()> {
        let lightmap = lighting
            .lightmap
            .map(|lightmap| -> Result<_> {
                let mut level =
                    |image: LightmapImage| self.texture(image.encoding, vec![image.level]);
                Ok(Lightmap {
                    irradiance: level(lightmap.irradiance)?,
                    directional: lightmap.directional.map(&mut level).transpose()?,
                    shadow: level(lightmap.shadow)?,
                    shadow_mask: lightmap.shadow_mask,
                    uv_scale: lightmap.uv_scale,
                })
            })
            .transpose()?;
        let color_correction = lighting
            .color_correction
            .map(|lut| -> Result<_> {
                Ok(super::ColorCorrection {
                    size: lut.size,
                    data: self.view(lut.data)?,
                })
            })
            .transpose()?;
        self.manifest.lighting = Lighting {
            sun_direction: lighting.sun_direction,
            sun_color: lighting.sun_color,
            sun_shadow: lighting.sun_shadow,
            tonemap: lighting.tonemap,
            exposure: lighting.exposure,
            bloom: lighting.bloom,
            color_correction,
            local_ibl: lighting
                .local_ibl
                .map(|ibl| -> Result<_> {
                    Ok(super::LocalIbl {
                        slices: ibl.slices,
                        probes: ibl.probes,
                        mips: ibl
                            .mips
                            .into_iter()
                            .map(|level| {
                                self.stats.texture_bytes += level.len();
                                self.view(level)
                            })
                            .collect::<Result<_>>()?,
                    })
                })
                .transpose()?,
            fog: lighting.fog,
            wet_weather: lighting.wet_weather,
            lightmap,
        };
        Ok(())
    }

    fn sky(&mut self, sky: SceneSky) -> Result<()> {
        let position = position_grid(&sky.batches);
        let (batches, error) = self.batches(sky.batches, position, false, None)?;
        self.stats.max_sky_position_error = error;
        let names = sky
            .effects
            .layers
            .iter()
            .flat_map(|layer| layer.params.texture_paths())
            .map(|(name, _)| name)
            .collect::<std::collections::BTreeSet<_>>();
        let effect_textures = names
            .into_iter()
            .filter_map(|name| {
                self.optional_texture(Some(name), Slot::ColourOrMask)
                    .transpose()
                    .map(|result| result.map(|index| (name.to_owned(), index)))
            })
            .collect::<Result<_>>()?;
        self.manifest.sky = Some(Sky {
            reference: sky.reference,
            camera: sky.camera,
            sun_direction: sky.sun_direction,
            sun_color: sky.sun_color,
            fog: sky.fog,
            fog_backdrop: None,
            position,
            batches,
            effects: sky.effects,
            effect_textures,
            ambient: sky.ambient,
        });
        Ok(())
    }

    fn backdrop<'a>(
        &mut self,
        backdrop: Option<&'a SceneBackdrop>,
        previous: &mut Vec<(&'a SceneBackdrop, Vec<Level>)>,
    ) -> Result<Option<Backdrop>> {
        let Some(backdrop) = backdrop else {
            return Ok(None);
        };
        let mips = if let Some((_, mips)) = previous
            .iter()
            .find(|(source, _)| source.size == backdrop.size && source.levels == backdrop.levels)
        {
            mips.clone()
        } else {
            let mips = backdrop
                .levels
                .iter()
                .map(|level| {
                    let length = level.len();
                    self.stats.texture_bytes += length;
                    Ok(Level {
                        offset: self.binary.view(level.iter().copied())?,
                        length,
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            previous.push((backdrop, mips.clone()));
            mips
        };
        Ok(Some(Backdrop {
            size: backdrop.size,
            mips,
            intensity: backdrop.intensity,
            shader: backdrop.shader,
            yaw: backdrop.yaw,
        }))
    }
}

/// L1 projection preserves direction through arbitrary placement scales.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "encoded octahedral coordinates in 0..=254"
)]
fn octahedral_normal([x, y, z]: [f32; 3]) -> [u8; 2] {
    let length = x.abs() + y.abs() + z.abs();
    if length == 0.0 {
        return [255; 2];
    }
    let [x, y] = [x / length, y / length];
    let axes = if z < 0.0 {
        [(1.0 - y.abs()).copysign(x), (1.0 - x.abs()).copysign(y)]
    } else {
        [x, y]
    };
    axes.map(|axis| (axis * 127.0 + 127.0).round() as u8)
}

fn alpha_histogram(texture: Encoding, mip: &Mip, binary: &[u8]) -> Option<[usize; 256]> {
    let input = &binary[mip.offset..mip.offset + mip.length];
    let mut counts = [0; 256];
    match texture {
        Encoding::Rgba8 => {
            for pixel in input.as_chunks::<4>().0 {
                counts[usize::from(pixel[3])] += 1;
            }
        }
        Encoding::Bc3 | Encoding::Bc7 => {
            let (width, height) = (mip.width as usize, mip.height as usize);
            let mut decoded = vec![0; width * height];
            match texture {
                Encoding::Bc3 => texture2ddecoder::decode_bc3(input, width, height, &mut decoded),
                _ => texture2ddecoder::decode_bc7(input, width, height, &mut decoded),
            }
            .ok()?;
            for pixel in decoded {
                counts[usize::from(pixel.to_le_bytes()[3])] += 1;
            }
        }
        _ => return None,
    }
    Some(counts)
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "alpha bytes, texel counts and normalized thresholds"
)]
fn coverage_cutoffs(texture: &Texture, binary: &[u8], reference: f32) -> Vec<f32> {
    if texture.mips.len() < 2 || !(0.0..1.0).contains(&reference) {
        return Vec::new();
    }
    let top = &texture.mips[0];
    let Some(base) = alpha_histogram(texture.encoding, top, binary) else {
        return Vec::new();
    };
    let covered = base[(reference * 255.0).ceil() as usize..]
        .iter()
        .sum::<usize>();
    if covered == 0 || covered == top.width as usize * top.height as usize {
        return Vec::new();
    }
    let coverage = covered as f64 / (f64::from(top.width) * f64::from(top.height));
    let mut thresholds = vec![reference];
    for mip in &texture.mips[1..] {
        let Some(histogram) = alpha_histogram(texture.encoding, mip, binary) else {
            return Vec::new();
        };
        let expected = (coverage * f64::from(mip.width) * f64::from(mip.height)).round() as usize;
        let mut kept = 0;
        let mut best = (usize::MAX, f32::INFINITY, reference);
        for (bin, count) in histogram.into_iter().enumerate().rev() {
            kept += count;
            let cutoff = bin as f32 / 255.0;
            if cutoff < reference * 0.45 || cutoff > 0.98 {
                continue;
            }
            let score = (kept.abs_diff(expected), (cutoff - reference).abs(), cutoff);
            if score.0 < best.0 || score.0 == best.0 && score.1 < best.1 {
                best = score;
            }
        }
        thresholds.push(best.2);
    }
    thresholds
}

/// Blended windows sharing a VMAT should sort around each pane, not around
/// the centre of the whole map. Keep spatially distinct triangles in separate draws.
#[allow(
    clippy::cast_possible_truncation,
    reason = "bounded map positions are binned into integral cells"
)]
fn glass_tiles(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
) -> BTreeMap<[i32; 3], Vec<[u32; 3]>> {
    const CELL: f32 = 192.0;
    let mut tiles = BTreeMap::<_, Vec<_>>::new();
    for &triangle in triangles {
        let [a, b, c] = triangle.map(|index| positions[index as usize]);
        let cell = std::array::from_fn(|i| ((a[i] + b[i] + c[i]) / (3.0 * CELL)).floor() as i32);
        tiles.entry(cell).or_default().push(triangle);
    }
    tiles
}
