//! A map's static render geometry, in Source coordinates (Z up, game units),
//! grouped by material.
//!
//! Placement follows `ValveResourceFormat` `GltfModelExporter.World.cs`,
//! `GltfModelExporter.Mesh.cs`, `WorldNode.cs` and `WorldNodeLoader.cs`,
//! revision de4b5fd2bcd5897e56ac887f71e3ea8333281d86 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
//!
//! What the world nodes place is assembled: scene objects, aggregate fragments
//! and clutter. Not assembled, and not counted in [`MapRenderReport`]:
//! entity-placed props, the 3D skybox map, the projected decals of
//! `m_infoOverlays`, and the extra vertex streams that paint placed props.
//! Materials, models and layers that are left out of the three assembled kinds
//! are counted there. A material that cannot be used is such a case, not a
//! failure: the caller decides how much may be missing.
use std::{
    collections::{BTreeMap, HashMap},
    rc::Rc,
};

use crate::{
    Kv3Value, Resource, Result, SkipReason, SourceAssetError, VpkArchive, decode_kv3,
    material::{self, ResolvedMaterial, SurfaceMaterial, read_compiled_resource},
};

mod model;
#[cfg(test)]
mod real_map;
#[cfg(test)]
mod tests;

use model::{Draw, Model, in_lowest_level};

// Shipped maps differ widely: Mirage draws 1.2 million world triangles and
// Ancient 9.4 million.
const MAX_TRIANGLES: usize = 16_000_000;
// Layers other than this one are toggled by game logic.
const BASE_LAYER: &str = "world_layer_base";
const OVERLAY_FLAG: u64 = 0x2000;
const OVERLAY_NAME: &str = "OBJECT_TYPE_OVERLAY";

#[derive(Debug, Default)]
pub(crate) struct MapRender {
    /// Sorted by `overlay_order`, then material path, then `overlay`, so that
    /// drawing in sequence layers decals the way the map orders them.
    pub(crate) batches: Vec<MapRenderBatch>,
    pub(crate) report: MapRenderReport,
}

/// Triangles sharing one material, already placed in the world.
#[derive(Debug)]
pub(crate) struct MapRenderBatch {
    /// Source resource name (`materials/....vmat`); the compiled entry appends
    /// `_c`. Placement overrides and skins are already applied.
    pub(crate) material: String,
    /// How to draw that material.
    pub(crate) surface: SurfaceMaterial,
    /// The placement is a decal lying on other geometry, so it needs a depth
    /// offset to win against the surface under it.
    pub(crate) overlay: bool,
    /// Where decals cover each other, the higher order lies on top.
    pub(crate) overlay_order: i32,
    pub(crate) positions: Vec<[f32; 3]>,
    /// The coordinate set the material's colour texture is laid out on, as
    /// stored, with the origin at the texture's top left.
    pub(crate) uvs: Vec<[f32; 2]>,
    /// Per-vertex placement tint: sRGB colour, linear alpha. The material's own
    /// colour parameters are not included.
    pub(crate) tints: Vec<[u8; 4]>,
    /// Counter-clockwise front faces.
    pub(crate) triangles: Vec<[u32; 3]>,
}

/// What was assembled, and what was left out and why.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MapRenderReport {
    pub world_nodes: usize,
    /// Draw calls emitted, counting each placement.
    pub placed_draws: usize,
    /// Of those, placements that move, rotate or scale their model.
    pub transformed_draws: usize,
    pub mirrored_draws: usize,
    /// Emitted draws without the coordinate set their material samples; their
    /// UVs are zero, or the base set when only the second one is missing.
    pub draws_without_uv: usize,
    /// Clutter instances placed, such as grass and litter.
    pub clutter_instances: usize,
    /// Scene objects, aggregates and clutter on layers that game logic toggles.
    pub hidden_layer_objects: usize,
    /// Aggregate fragments of coarser levels of detail.
    pub lod_fragments: usize,
    /// Placements whose transform collapses them to nothing.
    pub degenerate_placements: usize,
    pub skipped_materials: BTreeMap<String, SkippedMaterial>,
    pub skipped_models: BTreeMap<String, SkippedModel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedMaterial {
    pub reason: SkipReason,
    pub triangles: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSkip {
    NotInstalled,
    /// Has meshes in buffer encodings that are not read: the older binary
    /// `vbib_block` layout, or meshopt codec version 0.
    LegacyBuffers,
    /// Keeps its meshes in separate resources, which is not read.
    NoEmbeddedMeshes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkippedModel {
    pub reason: ModelSkip,
    /// Scene objects, aggregate fragments and clutter instances that name the
    /// model.
    pub placements: u64,
    /// Triangles thereby missing: the unread meshes, counted for every scene
    /// object and clutter instance and once for an aggregate. Zero when the
    /// model cannot be read at all and so cannot be measured.
    pub triangles: u64,
}

/// Assemble `map_name`, taking each resource from the first package that holds
/// it. Nothing is written or cached.
pub(crate) fn assemble_packages(packages: &[&VpkArchive], map_name: &str) -> Result<MapRender> {
    assemble(&mut Packages(packages), map_name)
}

/// The installed resources assembly asks for, by source name.
trait AssetSource {
    /// The `DATA` tree of a compiled resource, `None` when not installed.
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>>;
    fn model(&mut self, name: &str) -> Result<Option<Model>>;
}

struct Packages<'a>(&'a [&'a VpkArchive]);

impl Packages<'_> {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match read_compiled_resource(self.0, name) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(SourceAssetError::EntryNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

impl AssetSource for Packages<'_> {
    fn data(&mut self, name: &str) -> Result<Option<Kv3Value>> {
        self.read(name)?
            .map(|bytes| {
                decode_kv3(Resource::parse(&bytes)?.required(*b"DATA")?.data)
                    .map_err(|error| invalid(format!("{name}: {error}")))
            })
            .transpose()
    }

    fn model(&mut self, name: &str) -> Result<Option<Model>> {
        self.read(name)?
            .map(|bytes| Model::parse(&bytes).map_err(|error| invalid(format!("{name}: {error}"))))
            .transpose()
    }
}

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidResource {
        offset: 0,
        message: message.into(),
    }
}

fn too_many_triangles(actual: u64) -> SourceAssetError {
    SourceAssetError::LimitExceeded {
        kind: "map render triangle count",
        actual,
        limit: MAX_TRIANGLES as u64,
    }
}

/// An array member, empty when the member is absent.
fn items<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a [Kv3Value]> {
    value.get(name).map_or(Ok(&[]), Kv3Value::array)
}

/// A string member, empty when the member is absent.
fn text<'a>(value: &'a Kv3Value, name: &str) -> Result<&'a str> {
    value.get(name).map_or(Ok(""), Kv3Value::string)
}

fn assemble(source: &mut impl AssetSource, map_name: &str) -> Result<MapRender> {
    let mut required = |name: String| {
        source
            .data(&name)?
            .ok_or_else(|| SourceAssetError::EntryNotFound(format!("{name}_c")))
    };
    let world = required(format!("maps/{map_name}/world.vwrld"))?;
    let nodes = world
        .field("m_worldNodes")?
        .array()?
        .iter()
        .map(|node| {
            let prefix = node.field("m_worldNodePrefix")?.string()?;
            required(format!("{}.vwnod", prefix.replace('\\', "/")))
        })
        .collect::<Result<Vec<_>>>()?;

    let mut assembler = Assembler {
        source,
        models: HashMap::new(),
        materials: HashMap::new(),
        batches: BTreeMap::new(),
        triangles: 0,
        report: MapRenderReport {
            world_nodes: nodes.len(),
            ..MapRenderReport::default()
        },
    };
    for node in &nodes {
        assembler.node(node)?;
    }
    Ok(MapRender {
        batches: assembler.batches.into_values().collect(),
        report: assembler.report,
    })
}

/// A row-major 3x4 placement applied to column vectors: `p' = R p + t`, with
/// the translation in the last element of each row.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Transform([[f32; 4]; 3]);

impl Transform {
    const IDENTITY: Self = Self([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ]);

    /// Scene objects store three rows, aggregate fragments twelve flat numbers.
    fn read(value: &Kv3Value) -> Result<Self> {
        let parts = value.array()?;
        let mut rows = [[0.0; 4]; 3];
        if parts.len() == 3 {
            for (row, part) in rows.iter_mut().zip(parts) {
                *row = part.vector::<4>()?;
            }
        } else {
            let flat = value.vector::<12>()?;
            rows.as_flattened_mut().copy_from_slice(&flat);
        }
        Self(rows).finite()
    }

    /// A clutter instance: uniform scale, then rotation, then position. The
    /// rotation is a quaternion packed into 32 bits, `x` in bits 0-10, `y` in
    /// 11-20, `z` in 21-30, each mapped from `0..=1` to `-1..=1`; `w` follows
    /// from unit length and is negative when bit 31 is set.
    #[allow(clippy::many_single_char_names, reason = "quaternion and matrix terms")]
    fn instance(position: [f32; 3], packed: u32, scale: f32) -> Result<Self> {
        let part = |shift: u32, most: u16| {
            #[allow(clippy::cast_possible_truncation, reason = "masked to eleven bits")]
            let bits = ((packed >> shift) & u32::from(most)) as u16;
            f32::from(bits) * (2.0 / f32::from(most)) - 1.0
        };
        let (x, y, z) = (part(0, 0x7ff), part(11, 0x3ff), part(21, 0x3ff));
        let length = (x * x + y * y + z * z).min(0.999_999);
        let sign = if packed >> 31 == 0 { 1.0 } else { -1.0 };
        let w = sign * (1.0 - length).sqrt();
        let rotation = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        Self(std::array::from_fn(|row| {
            let [a, b, c] = rotation[row].map(|value| value * scale);
            [a, b, c, position[row]]
        }))
        .finite()
    }

    fn finite(self) -> Result<Self> {
        if self.0.iter().flatten().any(|element| !element.is_finite()) {
            return Err(invalid("non-finite placement transform"));
        }
        Ok(self)
    }

    fn apply(&self, point: [f32; 3]) -> [f32; 3] {
        self.0
            .map(|row| row[0] * point[0] + row[1] * point[1] + row[2] * point[2] + row[3])
    }

    /// Of the linear part: negative mirrors the model, zero collapses it.
    fn determinant(&self) -> f32 {
        let [a, b, c] = self.0;
        a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0])
    }
}

/// Object flags are a bit set, or the enum name when only one bit is set.
fn is_overlay(flags: Option<&Kv3Value>) -> Result<bool> {
    Ok(match flags {
        None => false,
        Some(Kv3Value::String(names)) => names.split('|').any(|name| name.trim() == OVERLAY_NAME),
        Some(bits) => bits.unsigned()? & OVERLAY_FLAG != 0,
    })
}

/// The 32 bits of a word that is stored as a signed number when its top bit is
/// set, and as an unsigned one in other files.
fn word(value: i64) -> Result<u32> {
    u32::try_from(value)
        .or_else(|_| i32::try_from(value).map(i32::cast_unsigned))
        .map_err(|_| invalid("value outside 32 bits"))
}

/// A tint stored as bytes. Some maps store a fourth one, which the reference
/// ignores.
fn byte_tint(color: &Kv3Value) -> Result<[f32; 4]> {
    let channels = color.array()?;
    if channels.len() < 3 {
        return Err(invalid("placement tint with under three channels"));
    }
    let mut tint = [1.0; 4];
    for (slot, channel) in tint[..3].iter_mut().zip(channels) {
        #[allow(clippy::cast_possible_truncation, reason = "a byte value")]
        let channel = channel.float()? as f32;
        *slot = channel / 255.0;
    }
    Ok(tint)
}

struct Placement<'a> {
    transform: Transform,
    tint: [f32; 4],
    material: &'a str,
    overlay: bool,
    overlay_order: i32,
}

struct Assembler<'s, S> {
    source: &'s mut S,
    models: HashMap<String, Option<Rc<Model>>>,
    materials: HashMap<String, Rc<ResolvedMaterial>>,
    batches: BTreeMap<(i32, String, bool), MapRenderBatch>,
    triangles: usize,
    report: MapRenderReport,
}

impl<S: AssetSource> Assembler<'_, S> {
    fn node(&mut self, node: &Kv3Value) -> Result<()> {
        let layers = items(node, "m_layerNames")?
            .iter()
            .map(Kv3Value::string)
            .collect::<Result<Vec<_>>>()?;
        let hidden = |layer: Option<&Kv3Value>| -> Result<bool> {
            let Some(layer) = layer else {
                return Ok(false);
            };
            let name = layers
                .get(layer.index()?)
                .ok_or_else(|| invalid("layer index outside the layer names"))?;
            Ok(*name != BASE_LAYER)
        };

        let object_layers = items(node, "m_sceneObjectLayerIndices")?;
        let mut overrides = HashMap::<u64, Vec<&Kv3Value>>::new();
        for replacement in items(node, "m_materialOverrides")? {
            overrides
                .entry(replacement.field("m_nSceneObjectIndex")?.unsigned()?)
                .or_default()
                .push(replacement);
        }
        for (ordinal, object) in items(node, "m_sceneObjects")?.iter().enumerate() {
            if hidden(object_layers.get(ordinal))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            let replacements = overrides
                .get(&(ordinal as u64))
                .map_or(&[][..], Vec::as_slice);
            self.scene_object(object, replacements)?;
        }
        for aggregate in items(node, "m_aggregateSceneObjects")? {
            if hidden(aggregate.get("m_nLayer"))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            self.aggregate(aggregate)?;
        }
        for clutter in items(node, "m_clutterSceneObjects")? {
            if hidden(clutter.get("m_nLayer"))? {
                self.report.hidden_layer_objects += 1;
                continue;
            }
            self.clutter(clutter)?;
        }
        Ok(())
    }

    fn model(&mut self, name: &str) -> Result<Option<Rc<Model>>> {
        if !self.models.contains_key(name) {
            let model = self.source.model(name)?.map(Rc::new);
            self.models.insert(name.to_owned(), model);
        }
        Ok(self.models[name].clone())
    }

    fn skip_model(&mut self, name: &str, reason: ModelSkip, placements: u64, triangles: u64) {
        let skipped = self
            .report
            .skipped_models
            .entry(name.to_owned())
            .or_insert(SkippedModel {
                reason,
                placements: 0,
                triangles: 0,
            });
        skipped.placements = skipped.placements.saturating_add(placements);
        skipped.triangles = skipped.triangles.saturating_add(triangles);
    }

    /// The model of a scene object or of clutter, `None` when it is not
    /// installed. Whatever of it cannot be drawn is counted for `placements`.
    fn placed_model(&mut self, name: &str, placements: u64) -> Result<Option<Rc<Model>>> {
        let Some(model) = self.model(name)? else {
            self.skip_model(name, ModelSkip::NotInstalled, placements, 0);
            return Ok(None);
        };
        if let Some(triangles) = model.unread_triangles {
            let missing = triangles.saturating_mul(placements);
            self.skip_model(name, ModelSkip::LegacyBuffers, placements, missing);
        } else if model.meshes.is_empty() {
            self.skip_model(name, ModelSkip::NoEmbeddedMeshes, placements, 0);
        }
        Ok(Some(model))
    }

    fn scene_object(&mut self, object: &Kv3Value, replacements: &[&Kv3Value]) -> Result<()> {
        let name = text(object, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let Some(model) = self.placed_model(name, 1)? else {
            return Ok(());
        };
        let transform = Transform::read(object.field("m_vTransform")?)?;
        if transform.determinant() == 0.0 {
            self.report.degenerate_placements += 1;
            return Ok(());
        }
        let mut tint = object
            .get("m_vTintColor")
            .map_or(Ok([1.0; 4]), Kv3Value::vector::<4>)?;
        // Zero alpha marks a tint that was never set.
        if tint[3] == 0.0 {
            tint = [1.0; 4];
        }
        let overlay_order = object
            .get("m_nOverlayRenderOrder")
            .map_or(Ok(0), Kv3Value::integer)?;
        let placement = Placement {
            transform,
            tint,
            material: "",
            overlay: is_overlay(object.get("m_nObjectTypeFlags"))?,
            overlay_order: i32::try_from(overlay_order)
                .map_err(|_| invalid("overlay render order"))?,
        };
        let skin = skin(&model, text(object, "m_skin")?);
        self.place_meshes(&model, &placement, &skin, replacements)
    }

    /// Every draw call of a model at one placement. Each takes its material from
    /// the world node's replacements, else the skin, else itself.
    fn place_meshes(
        &mut self,
        model: &Model,
        placement: &Placement<'_>,
        skin: &HashMap<&str, &str>,
        replacements: &[&Kv3Value],
    ) -> Result<()> {
        for mesh in &model.meshes {
            for (ordinal, draw) in mesh.draws.iter().enumerate() {
                let material = match replacement(replacements, mesh.index, ordinal)? {
                    Some(material) => material,
                    None => skin
                        .get(draw.material.as_str())
                        .copied()
                        .unwrap_or(&draw.material),
                };
                self.place(
                    draw,
                    &Placement {
                        material,
                        ..*placement
                    },
                )?;
            }
        }
        Ok(())
    }

    fn clutter(&mut self, clutter: &Kv3Value) -> Result<()> {
        let name = text(clutter, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let positions = clutter.field("m_instancePositions")?.array()?;
        let scales = clutter.field("m_instanceScales")?.array()?;
        let rotations = clutter.field("m_InstanceOrientations32")?.array()?;
        let tints = clutter.field("m_instanceTintSrgb")?.array()?;
        // Only instances that a tile covers are drawn. The last index of a tile
        // is one past its last instance.
        let mut tiles = Vec::new();
        let mut placements = 0_u64;
        for tile in items(clutter, "m_tiles")? {
            let first = tile.field("m_nFirstInstance")?.index()?;
            let end = tile.field("m_nLastInstance")?.index()?;
            if first > end || end > positions.len() {
                return Err(invalid(format!("{name}: clutter tile range")));
            }
            placements = placements.saturating_add((end - first) as u64);
            tiles.push(first..end);
        }
        // Tiles partition the instances, so together they cannot hold more.
        if placements > positions.len() as u64 {
            return Err(invalid(format!("{name}: clutter tiles overlap")));
        }
        let Some(model) = self.placed_model(name, placements)? else {
            return Ok(());
        };
        let skin = skin(&model, text(clutter, "m_materialGroup")?);
        let overlay = is_overlay(clutter.get("m_flags"))?;
        let instance = |values: &'_ [Kv3Value], index: usize| {
            values
                .get(index)
                .cloned()
                .ok_or_else(|| invalid(format!("{name}: missing clutter instance value")))
        };
        for index in tiles.into_iter().flatten() {
            #[allow(clippy::cast_possible_truncation, reason = "a model scale")]
            let scale = instance(scales, index)?.float()? as f32;
            let transform = Transform::instance(
                instance(positions, index)?.vector::<3>()?,
                word(instance(rotations, index)?.integer()?)?,
                scale,
            )?;
            if transform.determinant() == 0.0 {
                self.report.degenerate_placements += 1;
                continue;
            }
            let placement = Placement {
                transform,
                tint: byte_tint(&instance(tints, index)?)?,
                material: "",
                overlay,
                overlay_order: 0,
            };
            self.place_meshes(&model, &placement, &skin, &[])?;
            self.report.clutter_instances += 1;
        }
        Ok(())
    }

    fn aggregate(&mut self, aggregate: &Kv3Value) -> Result<()> {
        let name = text(aggregate, "m_renderableModel")?;
        if name.is_empty() {
            return Ok(());
        }
        let fragments = aggregate.field("m_aggregateMeshes")?.array()?;
        let placements = fragments.len() as u64;
        let Some(model) = self.model(name)? else {
            self.skip_model(name, ModelSkip::NotInstalled, placements, 0);
            return Ok(());
        };
        // An aggregate's model is merged for it alone and by far the largest
        // kind, so it is not kept for later placements.
        self.models.remove(name);
        if let Some(triangles) = model.unread_triangles {
            self.skip_model(name, ModelSkip::LegacyBuffers, placements, triangles);
            return Ok(());
        }
        if model.meshes.is_empty() {
            self.skip_model(name, ModelSkip::NoEmbeddedMeshes, placements, 0);
            return Ok(());
        }
        let [mesh] = model.meshes.as_slice() else {
            return Err(invalid(format!(
                "{name}: aggregate model has {} meshes, expected one",
                model.meshes.len()
            )));
        };

        // Levels are numbered within each LOD setup, so the most detailed one
        // has to be found per setup.
        let setup = |fragment: &Kv3Value| {
            fragment
                .get("m_nLODSetupIndex")
                .map_or(Ok(-1), Kv3Value::integer)
        };
        let mask = |fragment: &Kv3Value| {
            fragment
                .get("m_nLODGroupMask")
                .map_or(Ok(0), Kv3Value::unsigned)
        };
        let mut combined = HashMap::<i64, u64>::new();
        for fragment in fragments {
            *combined.entry(setup(fragment)?).or_default() |= mask(fragment)?;
        }

        let mut transforms = items(aggregate, "m_fragmentTransforms")?.iter();
        for fragment in fragments {
            // Transforms are consumed in order, including by fragments that are
            // then not drawn.
            let transform = if fragment.field("m_bHasTransform")?.boolean()? {
                Transform::read(
                    transforms
                        .next()
                        .ok_or_else(|| invalid(format!("{name}: missing fragment transform")))?,
                )?
            } else {
                Transform::IDENTITY
            };
            if transform.determinant() == 0.0 {
                self.report.degenerate_placements += 1;
                continue;
            }
            let levels = mask(fragment)?;
            if levels != 0 && !in_lowest_level(levels, combined[&setup(fragment)?]) {
                self.report.lod_fragments += 1;
                continue;
            }
            let draw = mesh
                .draws
                .get(fragment.field("m_nDrawCallIndex")?.index()?)
                .ok_or_else(|| invalid(format!("{name}: fragment draw call index")))?;
            self.place(
                draw,
                &Placement {
                    transform,
                    tint: fragment
                        .get("m_vTintColor")
                        .map_or(Ok([1.0; 4]), byte_tint)?,
                    material: &draw.material,
                    overlay: is_overlay(fragment.get("m_objectFlags"))?,
                    overlay_order: 0,
                },
            )?;
        }
        Ok(())
    }

    fn material(&mut self, name: &str) -> Result<Rc<ResolvedMaterial>> {
        if let Some(material) = self.materials.get(name) {
            return Ok(Rc::clone(material));
        }
        let resolved = match self.source.data(name) {
            Ok(data) => material::resolve(name, data.as_ref())
                .unwrap_or(ResolvedMaterial::Skip(SkipReason::Unsupported)),
            Err(error) if error.is_package_fault() => return Err(error),
            Err(_) => ResolvedMaterial::Skip(SkipReason::Unreadable),
        };
        let resolved = Rc::new(resolved);
        self.materials.insert(name.to_owned(), Rc::clone(&resolved));
        Ok(resolved)
    }

    fn place(&mut self, draw: &Draw, placement: &Placement<'_>) -> Result<()> {
        let name = placement.material;
        if name.is_empty() || draw.triangles.is_empty() {
            return Ok(());
        }
        let resolved = self.material(name)?;
        let surface = match resolved.as_ref() {
            ResolvedMaterial::Surface(surface) => surface,
            &ResolvedMaterial::Skip(reason) => {
                let skipped = self
                    .report
                    .skipped_materials
                    .entry(name.to_owned())
                    .or_insert(SkippedMaterial {
                        reason,
                        triangles: 0,
                    });
                skipped.triangles = skipped
                    .triangles
                    .saturating_add(draw.triangles.len() as u64);
                return Ok(());
            }
        };

        self.triangles += draw.triangles.len();
        if self.triangles > MAX_TRIANGLES {
            return Err(too_many_triangles(self.triangles as u64));
        }
        let batch = self
            .batches
            .entry((placement.overlay_order, name.to_owned(), placement.overlay))
            .or_insert_with(|| MapRenderBatch {
                material: name.to_owned(),
                surface: surface.clone(),
                overlay: placement.overlay,
                overlay_order: placement.overlay_order,
                positions: Vec::new(),
                uvs: Vec::new(),
                tints: Vec::new(),
                triangles: Vec::new(),
            });
        let first = u32::try_from(batch.positions.len())
            .map_err(|_| SourceAssetError::ArithmeticOverflow("batch vertex count"))?;
        let transform = placement.transform;
        for &position in &draw.positions {
            let placed = transform.apply(position);
            if placed.iter().any(|value| !value.is_finite()) {
                return Err(invalid("placed vertex is not finite"));
            }
            batch.positions.push(placed);
        }
        let second = surface.second_uv_set && !draw.second_uvs.is_empty();
        batch
            .uvs
            .extend_from_slice(if second { &draw.second_uvs } else { &draw.uvs });
        let has_uv = if surface.second_uv_set {
            second
        } else {
            draw.has_uv
        };
        let tint = std::array::from_fn(|channel| {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the byte range first"
            )]
            let byte = (placement.tint[channel] * draw.tint[channel] * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            byte
        });
        batch
            .tints
            .extend(std::iter::repeat_n(tint, draw.positions.len()));
        // A mirrored placement turns the faces inside out unless the winding is
        // reversed with it.
        let mirrored = transform.determinant() < 0.0;
        batch
            .triangles
            .extend(draw.triangles.iter().map(|&[a, b, c]| {
                let [b, c] = if mirrored { [c, b] } else { [b, c] };
                [first + a, first + b, first + c]
            }));

        self.report.placed_draws += 1;
        self.report.transformed_draws += usize::from(transform != Transform::IDENTITY);
        self.report.mirrored_draws += usize::from(mirrored);
        self.report.draws_without_uv += usize::from(!has_uv);
        Ok(())
    }
}

/// The material replacements a named skin makes. Unknown names, like the
/// default ones, keep the model's own materials.
fn skin<'a>(model: &'a Model, name: &str) -> HashMap<&'a str, &'a str> {
    if matches!(name, "" | "0" | "default") {
        return HashMap::new();
    }
    let Some((default, others)) = model.material_groups.split_first() else {
        return HashMap::new();
    };
    others
        .iter()
        .find(|(group, _)| group == name)
        .map(|(_, materials)| {
            default
                .1
                .iter()
                .map(String::as_str)
                .zip(materials.iter().map(String::as_str))
                .collect()
        })
        .unwrap_or_default()
}

/// The world node's replacement material for one draw call of a scene object. A
/// replacement for every draw call wins over single ones.
fn replacement<'a>(
    replacements: &[&'a Kv3Value],
    mesh: usize,
    draw: usize,
) -> Result<Option<&'a str>> {
    let mut single = None;
    for &replacement in replacements {
        let material = text(replacement, "m_pMaterial")?;
        if material.is_empty() {
            continue;
        }
        let target = replacement.field("m_nDrawCallIndex")?.unsigned()?;
        if target == u64::from(u32::MAX) {
            return Ok(Some(material));
        }
        if target == draw as u64
            && replacement.field("m_nSubSceneObject")?.unsigned()? == mesh as u64
        {
            single = Some(material);
        }
    }
    Ok(single)
}
