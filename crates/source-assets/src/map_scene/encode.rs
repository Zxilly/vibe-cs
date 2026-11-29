//! Assembled geometry and decoded textures to the `VMSC` binary form: tints
//! resolved to one colour per vertex, coordinates quantised to 16 bits and
//! batches split to 16-bit indices.
use std::collections::{BTreeMap, HashMap};

use super::format::{
    Alpha, Batch, Encoding, MAX_BATCH_VERTICES, Manifest, Material, Mip, PositionGrid, Texture,
    container, too_large,
};
use crate::{
    AlphaMode, MapRenderBatch, Result, SourceAssetError, SurfaceMaterial, VtexEncoding, VtexMip,
    VtexMipChain, material::srgb_to_linear,
};

const STEPS: f64 = 65_535.0;
// Coordinates are quantised over the range a batch spans, so range costs
// precision: shipped maps hold pieces tens of thousands of repeats from the
// origin. A piece this many repeats out is moved back by whole repeats.
const FAR_REPEATS: f32 = 16.0;
// A piece spanning more than this many repeats gets chunks of its own, so that
// it does not coarsen the rest of its batch.
const WIDE_REPEATS: f32 = 64.0;
// This far out a single precision coordinate cannot address a texel, and some
// shipped meshes hold 2^127. Such values are junk.
const JUNK_REPEATS: f32 = 1_048_576.0;
const WHITE: [u8; 4] = [255; 4];

/// The decoded textures the batches name, by source path.
#[derive(Debug, Default)]
pub(super) struct Textures {
    pub(super) colors: BTreeMap<String, VtexMipChain>,
    /// A mask that a batch names but this does not hold is left out.
    pub(super) masks: BTreeMap<String, Vec<VtexMip>>,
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
    /// The same for texture coordinates, in texels of the colour texture's
    /// largest shipped level.
    pub(super) max_uv_error_texels: f32,
}

/// Encode `batches`, in their order, into an artifact of at most `limit` bytes.
/// Within a batch, the triangles of very wide pieces move behind the others.
/// Each batch is freed as soon as it is written: the largest maps hold hundreds
/// of MiB of geometry.
pub(super) fn encode(
    batches: Vec<MapRenderBatch>,
    textures: Textures,
    limit: usize,
) -> Result<(Vec<u8>, Stats)> {
    let grid = position_grid(&batches);
    let mut writer = Writer {
        binary: Vec::with_capacity(estimate(&batches, &textures).min(limit)),
        limit,
        source: textures,
        color_indices: HashMap::new(),
        mask_indices: HashMap::new(),
        manifest: Manifest {
            position: grid,
            textures: Vec::new(),
            materials: Vec::new(),
            batches: Vec::new(),
        },
        stats: Stats::default(),
    };
    for batch in batches {
        writer.batch(&batch)?;
    }
    let Writer {
        binary,
        manifest,
        mut stats,
        ..
    } = writer;
    stats.batches = manifest.batches.len();
    stats.materials = manifest.materials.len();
    stats.textures = manifest.textures.len();
    Ok((container(&manifest, binary, limit)?, stats))
}

/// Roughly the binary size, to allocate it once.
fn estimate(batches: &[MapRenderBatch], textures: &Textures) -> usize {
    let geometry = batches
        .iter()
        .map(|batch| batch.positions.len() * 14 + batch.triangles.len() * 6)
        .sum::<usize>();
    let colors = textures.colors.values().flat_map(|chain| &chain.mips);
    let masks = textures.masks.values().flatten();
    let texels = colors.chain(masks).map(|mip| mip.data.len()).sum::<usize>();
    // Room for the header and manifest that end up in front.
    geometry + texels + (1 << 20)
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

fn bounds<const N: usize>(values: impl Iterator<Item = [f32; N]>) -> ([f32; N], [f32; N]) {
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

/// The root of a vertex's connected piece, halving the path on the way.
fn root(parent: &mut [u32], mut vertex: u32) -> u32 {
    while parent[vertex as usize] != vertex {
        let next = parent[parent[vertex as usize] as usize];
        parent[vertex as usize] = next;
        vertex = next;
    }
    vertex
}

/// What the chunks of one batch are cut from.
struct Rebased {
    /// The coordinate to quantise for each vertex.
    uvs: Vec<[f32; 2]>,
    /// The triangles of ordinary pieces, then those of very wide ones, each in
    /// source order.
    groups: [Vec<[u32; 3]>; 2],
}

/// Prepare a batch's coordinates for quantisation.
///
/// A piece is the triangles that share vertices. One far from the origin moves
/// back by whole repeats, which a repeating sampler cannot tell; so only axes
/// whose scale is a whole number move. A coordinate that is junk or not a number
/// would ruin the grid of its neighbours and becomes zero.
fn rebase(uvs: &[[f32; 2]], triangles: &[[u32; 3]], scale: [f32; 2]) -> Result<Rebased> {
    let mut uvs = uvs
        .iter()
        .map(|uv| {
            uv.map(|value| {
                if value.abs() < JUNK_REPEATS {
                    value
                } else {
                    0.0
                }
            })
        })
        .collect::<Vec<_>>();
    let count = u32::try_from(uvs.len())
        .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
    let mut parent = (0..count).collect::<Vec<_>>();
    for &[a, b, c] in triangles {
        let a = root(&mut parent, a);
        for other in [b, c] {
            let other = root(&mut parent, other);
            parent[other as usize] = a;
        }
    }
    // Indexed by the root of each piece.
    let mut extents = vec![([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]); uvs.len()];
    for (vertex, uv) in (0..count).zip(&uvs) {
        let (low, high) = &mut extents[root(&mut parent, vertex) as usize];
        for i in 0..2 {
            low[i] = low[i].min(uv[i]);
            high[i] = high[i].max(uv[i]);
        }
    }
    for (vertex, uv) in (0..count).zip(&mut uvs) {
        let (low, _) = extents[root(&mut parent, vertex) as usize];
        for i in 0..2 {
            let whole = low[i].floor();
            if scale[i].fract() == 0.0 && whole.abs() >= FAR_REPEATS {
                uv[i] -= whole;
            }
        }
    }
    let mut groups = [Vec::new(), Vec::new()];
    for &triangle in triangles {
        let (low, high) = extents[root(&mut parent, triangle[0]) as usize];
        let wide = (0..2).any(|i| (high[i] - low[i]) * scale[i].abs() > WIDE_REPEATS);
        groups[usize::from(wide)].push(triangle);
    }
    Ok(Rebased { uvs, groups })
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
    /// The rebased texture coordinate of each vertex.
    uvs: &'a [[f32; 2]],
    /// The total tint of each vertex.
    tints: &'a [[u8; 4]],
    material: usize,
    texels: [f32; 2],
}

struct Writer {
    binary: Vec<u8>,
    limit: usize,
    source: Textures,
    /// Shared textures are stored once. A name may be read both ways.
    color_indices: HashMap<String, usize>,
    mask_indices: HashMap<String, usize>,
    manifest: Manifest,
    stats: Stats,
}

impl Writer {
    /// Append one view, keeping the next one aligned.
    fn view(&mut self, bytes: impl IntoIterator<Item = u8>) -> Result<usize> {
        let offset = self.binary.len();
        self.binary.extend(bytes);
        self.binary.resize(self.binary.len().next_multiple_of(4), 0);
        if self.binary.len() > self.limit {
            return Err(too_large(self.binary.len(), self.limit));
        }
        Ok(offset)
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
        let encoding = match chain.encoding {
            VtexEncoding::Bc1 => Encoding::Bc1,
            VtexEncoding::Bc3 => Encoding::Bc3,
            VtexEncoding::Bc7 => Encoding::Bc7,
            VtexEncoding::Rgba8 => Encoding::Rgba8,
        };
        let index = self.texture(encoding, chain.mips)?;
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

    /// The index of the material record `surface` needs; equal records are
    /// shared. A mask is only shipped for surfaces that are tinted at all.
    fn material(&mut self, surface: &SurfaceMaterial, tinted: bool) -> Result<usize> {
        let texture = surface
            .color_texture
            .as_deref()
            .map(|name| self.color(name))
            .transpose()?;
        let tint_mask = match surface.tint_mask.as_deref().filter(|_| tinted) {
            Some(name) => self.mask(name)?,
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
            tint_mask,
            alpha,
            alpha_cutoff,
            opacity: surface.opacity,
            two_sided: surface.two_sided,
            uv_scale: surface.uv_scale,
            uv_offset: surface.uv_offset,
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

    fn batch(&mut self, batch: &MapRenderBatch) -> Result<()> {
        let table = tint_table(&batch.surface);
        let tints = batch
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
            .collect::<Vec<_>>();
        let tinted = tints.iter().any(|&tint| tint != WHITE);
        let material = self.material(&batch.surface, tinted)?;
        // Texels per coordinate unit, to express the coordinate error in.
        let texels = self.manifest.materials[material]
            .texture
            .map_or([0.0; 2], |texture| {
                let top = &self.manifest.textures[texture].mips[0];
                let scale = batch.surface.uv_scale;
                #[allow(clippy::cast_precision_loss, reason = "a texture edge")]
                let edges = [top.width as f32, top.height as f32];
                std::array::from_fn(|i| edges[i] * scale[i].abs())
            });
        let Rebased { uvs, groups } = rebase(&batch.uvs, &batch.triangles, batch.surface.uv_scale)?;
        let source = Source {
            batch,
            uvs: &uvs,
            tints: &tints,
            material,
            texels,
        };
        for triangles in &groups {
            split(batch.positions.len(), triangles, |chunk| {
                self.chunk(&source, chunk)
            })?;
        }
        Ok(())
    }

    fn chunk(&mut self, source: &Source<'_>, chunk: &Chunk) -> Result<()> {
        let &Source {
            batch,
            uvs: coordinates,
            tints,
            material,
            texels,
        } = source;
        let grid = self.manifest.position;
        let mut positions = Vec::with_capacity(chunk.vertices.len() * 6);
        for &vertex in &chunk.vertices {
            let position = batch.positions[vertex as usize];
            for (i, value) in position.into_iter().enumerate() {
                let (origin, step) = (grid.origin[i], grid.step[i]);
                let q = quantise(value, origin, step);
                positions.extend_from_slice(&q.to_le_bytes());
                self.stats.max_position_error = self
                    .stats
                    .max_position_error
                    .max(error(value, q, origin, step));
            }
        }

        let coordinate = |vertex: u32| coordinates[vertex as usize];
        let (low, high) = bounds(chunk.vertices.iter().map(|&vertex| coordinate(vertex)));
        let axes: [(f32, f32); 2] = std::array::from_fn(|i| axis(low[i], high[i]));
        let mut uvs = Vec::with_capacity(chunk.vertices.len() * 4);
        for &vertex in &chunk.vertices {
            let uv = coordinate(vertex);
            for i in 0..2 {
                let (origin, step) = axes[i];
                let q = quantise(uv[i], origin, step);
                uvs.extend_from_slice(&q.to_le_bytes());
                self.stats.max_uv_error_texels = self
                    .stats
                    .max_uv_error_texels
                    .max(error(uv[i], q, origin, step) * texels[i]);
            }
        }

        let positions = self.view(positions)?;
        let uvs = self.view(uvs)?;
        let tinted = chunk
            .vertices
            .iter()
            .any(|&vertex| tints[vertex as usize] != WHITE);
        let tints = tinted
            .then(|| {
                self.view(
                    chunk
                        .vertices
                        .iter()
                        .flat_map(|&vertex| tints[vertex as usize]),
                )
            })
            .transpose()?;
        let indices = self.view(chunk.indices.iter().flat_map(|index| index.to_le_bytes()))?;
        self.stats.vertices += chunk.vertices.len() as u64;
        self.stats.triangles += chunk.indices.len() as u64 / 3;
        self.manifest.batches.push(Batch {
            material,
            overlay: batch.overlay || batch.surface.overlay,
            order: batch.overlay_order,
            vertex_count: chunk.vertices.len(),
            index_count: chunk.indices.len(),
            uv_origin: axes.map(|(origin, _)| origin),
            uv_step: axes.map(|(_, step)| step),
            positions,
            uvs,
            tints,
            indices,
        });
        Ok(())
    }
}
