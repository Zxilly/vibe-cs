//! Static world collision geometry, in Source coordinates (Z up, game units).
//! Physics shape layout follows `ValveResourceFormat` `RubikonPhysics`, revision
//! b20af3819872f010da71c74c47e79191bb070c97 (MIT).
//! See ../../licenses/ValveResourceFormat-MIT.txt.
use crate::{Kv3Value, Result, SourceAssetError, decode_physics_kv3};

#[cfg(test)]
#[path = "../../examples/support/ground_alignment.rs"]
mod alignment;
mod builder;
mod shots;
#[cfg(test)]
mod tests;

use builder::Builder;
pub use shots::NativeShotGeometry;
pub(crate) use shots::extract_shot_geometry;

// Current Inferno has more than two million opaque collision triangles.
const MAX_TRIANGLES: usize = 4_000_000;
const QUANTIZATION: f32 = 16.0;
// CS2 materials/tools/toolsblockbullets_cs.vmat has nodraw=1 and this
// PhysicsSurfaceProperties value. StringToken("blockbullets"), Murmur2 seed pi.
const BLOCK_BULLETS_SURFACE: usize = 2_711_388_870;

#[derive(Debug, Default, PartialEq)]
pub struct MapGeometry {
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Vertex indices of original convex physics solids, before triangle welding
    /// can connect them to an open world mesh. Open surfaces are not solids.
    pub convex_solids: Vec<Vec<u32>>,
    /// Triangle indices of closed oriented shells, grouped by original mesh.
    /// Opposite winding is preserved so a nested inner shell remains a cavity.
    pub closed_meshes: Vec<Vec<u32>>,
    pub included_shapes: usize,
    pub excluded_shapes: usize,
}

fn invalid(message: impl Into<String>) -> SourceAssetError {
    SourceAssetError::InvalidPhysics(message.into())
}

fn blob<'a>(value: &'a Kv3Value, name: &str, stride: usize) -> Result<&'a [u8]> {
    let bytes = value.field(name)?.blob()?;
    if bytes.len() % stride != 0 {
        return Err(invalid(format!("misaligned physics field {name}")));
    }
    Ok(bytes)
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "finite Source coordinates and radii are bounded before conversion"
)]
fn scalar(value: &Kv3Value) -> Result<f32> {
    let Kv3Value::Float(value) = value else {
        return Err(invalid("expected physics float"));
    };
    if !value.is_finite() || value.abs() > 1_000_000.0 {
        return Err(invalid("invalid physics scalar"));
    }
    Ok(*value as f32)
}

fn vector(value: &Kv3Value) -> Result<[f32; 3]> {
    let values = value.array()?;
    if values.len() != 3 {
        return Err(invalid("expected physics three-vector"));
    }
    Ok([
        scalar(&values[0])?,
        scalar(&values[1])?,
        scalar(&values[2])?,
    ])
}

// Evidence: CS2 scripts/collision_properties.txt and core tools materials.
// Untagged/default geometry and explicit solid/LOS geometry block vision.
// Sound/light-only and navigation/player/grenade tool clips do not. Nuke has
// [blocklight, blocklos, blocksound, solid], which must not be discarded merely
// because one of its tags is a non-visual tool tag.
fn is_occluder(attribute: &Kv3Value) -> Result<bool> {
    let tags = attribute.field("m_InteractAsStrings")?.array()?;
    if tags.is_empty() {
        return Ok(true);
    }
    let mut blocks_vision = false;
    let mut passes_vision = false;
    for tag in tags {
        let tag = tag.string()?;
        if !matches!(
            tag,
            "playerclip"
                | "npcclip"
                | "csgo_grenadeclip"
                | "sky"
                | "ladder"
                | "passbullets"
                | "window"
                | "blocklight"
                | "navclip"
                | "blocksound"
                | "blocklos"
                | "solid"
                | "CONTENTS_SOLID"
                | "CONTENTS_SOLID_NO_BLOCK_LOS"
                | "csgo_droneclip"
                | ""
        ) {
            return Err(invalid(format!("unknown world collision tag {tag:?}")));
        }
        blocks_vision |= matches!(tag, "solid" | "CONTENTS_SOLID" | "blocklos");
        passes_vision |= matches!(tag, "window" | "CONTENTS_SOLID_NO_BLOCK_LOS");
    }
    Ok(blocks_vision && !passes_vision)
}

/// Extract opaque static hulls and triangle meshes from a world PHYS resource.
/// Unsupported transformed/animated shapes return an error rather than a mesh
/// in the wrong coordinate frame. Game resources are read locally, never bundled.
pub fn extract_world_geometry(resource: &[u8]) -> Result<MapGeometry> {
    let root = decode_physics_kv3(resource)?;
    extract(&root)
}

fn extract(root: &Kv3Value) -> Result<MapGeometry> {
    let include = root
        .field("m_collisionAttributes")?
        .array()?
        .iter()
        .map(is_occluder)
        .collect::<Result<Vec<_>>>()?;
    extract_selected(root, &include)
}

fn extract_selected(root: &Kv3Value, include: &[bool]) -> Result<MapGeometry> {
    let mut builder = Builder::default();
    append_shapes(root, include, &mut builder)?;
    if builder.geometry.triangles.is_empty() {
        return Err(invalid("world physics contains no opaque triangles"));
    }
    Ok(builder.geometry)
}

fn append_shapes(root: &Kv3Value, include: &[bool], builder: &mut Builder) -> Result<()> {
    if !root.field("m_bindPose")?.array()?.is_empty() {
        return Err(invalid("transformed world physics parts are not supported"));
    }
    let surfaces = root
        .field("m_surfacePropertyHashes")?
        .array()?
        .iter()
        .map(|value| {
            value
                .index()
                .map(|hash| builder.for_shots || hash != BLOCK_BULLETS_SURFACE)
        })
        .collect::<Result<Vec<_>>>()?;
    let keeps_surface = |surface: usize| {
        surfaces
            .get(surface)
            .copied()
            .ok_or_else(|| invalid("surface property outside table"))
    };
    for part in root.field("m_parts")?.array()? {
        let shape = part.field("m_rnShape")?;
        for (collection, key) in [
            ("m_meshes", "m_Mesh"),
            ("m_hulls", "m_Hull"),
            ("m_spheres", "m_Sphere"),
            ("m_capsules", "m_Capsule"),
        ] {
            for descriptor in shape.field(collection)?.array()? {
                let attribute = descriptor.field("m_nCollisionAttributeIndex")?.index()?;
                if !*include
                    .get(attribute)
                    .ok_or_else(|| invalid("collision attribute outside table"))?
                {
                    builder.geometry.excluded_shapes += 1;
                    continue;
                }
                let data = descriptor.field(key)?;
                let surface = descriptor.field("m_nSurfacePropertyIndex")?.index()?;
                let default_surface = keeps_surface(surface)?;
                if key != "m_Mesh" && !default_surface {
                    builder.geometry.excluded_shapes += 1;
                    continue;
                }
                if matches!(key, "m_Sphere" | "m_Capsule") {
                    let radius = scalar(data.field("m_flRadius")?)?;
                    let centers = data.field("m_vCenter")?;
                    let (start, end) = if key == "m_Sphere" {
                        let center = vector(centers)?;
                        (center, center)
                    } else {
                        let centers = centers.array()?;
                        if centers.len() != 2 {
                            return Err(invalid("capsule requires two centers"));
                        }
                        (vector(&centers[0])?, vector(&centers[1])?)
                    };
                    builder.capsule(start, end, radius)?;
                    builder.geometry.included_shapes += 1;
                    continue;
                }
                let vertex_name = if data.object()?.contains_key("m_VertexPositions") {
                    "m_VertexPositions"
                } else {
                    "m_Vertices"
                };
                let positions = blob(data, vertex_name, 12)?;
                let mut vertices = Vec::new();
                for bytes in positions.as_chunks::<12>().0 {
                    let point = std::array::from_fn(|axis| {
                        f32::from_le_bytes(bytes[axis * 4..axis * 4 + 4].try_into().unwrap())
                    });
                    vertices.push(builder.vertex(point)?);
                }
                if key == "m_Mesh" {
                    let bytes = blob(data, "m_Triangles", 12)?;
                    let materials = data.field("m_Materials")?.array()?;
                    if !materials.is_empty() && materials.len() != bytes.len() / 12 {
                        return Err(invalid("mesh surface count does not match triangles"));
                    }
                    let mut triangles = Vec::new();
                    for (triangle, bytes) in bytes.as_chunks::<12>().0.iter().enumerate() {
                        let keep = if materials.is_empty() {
                            default_surface
                        } else {
                            keeps_surface(materials[triangle].index()?)?
                        };
                        if !keep {
                            continue;
                        }
                        let indices = std::array::from_fn(|axis| {
                            u32::from_le_bytes(bytes[axis * 4..axis * 4 + 4].try_into().unwrap())
                        });
                        triangles.push(indices);
                    }
                    if triangles.is_empty() {
                        builder.geometry.excluded_shapes += 1;
                        continue;
                    }
                    // Determine closed shells after removing invisible faces;
                    // a tool face must never seal a solid for camera diagnostics.
                    builder.mesh(&vertices, &triangles)?;
                } else {
                    builder.hull(data, &vertices)?;
                }
                builder.geometry.included_shapes += 1;
            }
        }
    }
    Ok(())
}
