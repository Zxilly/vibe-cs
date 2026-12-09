//! CS2's mask-octree VXVS layout. The packed node, region and mask fields
//! follow `ValveResourceFormat`'s VoxelVisibility.cs (MIT).
use crate::{Kv3Value, Resource, Result, decode_kv3};

use super::{invalid, word};

#[derive(Debug)]
pub(crate) struct Visibility {
    pub(crate) min: [f32; 3],
    pub(crate) max: [f32; 3],
    pub(crate) grid_size: f32,
    pub(crate) cluster_count: usize,
    pub(crate) row_bytes: usize,
    pub(crate) sky_cluster: usize,
    pub(crate) sun_cluster: usize,
    pub(crate) nodes: Vec<[u32; 2]>,
    pub(crate) regions: Vec<[u32; 2]>,
    pub(crate) masks: Vec<u64>,
    pub(crate) rows: Vec<u8>,
    pub(crate) enclosed_lists: Vec<[u32; 2]>,
    pub(crate) enclosed_clusters: Vec<u16>,
}

fn block<'a>(header: &Kv3Value, data: &'a [u8], name: &str, width: usize) -> Result<&'a [u8]> {
    let section = header.field(name)?;
    let start = section.field("m_nOffset")?.index()?;
    let count = section.field("m_nElementCount")?.index()?;
    count
        .checked_mul(width)
        .and_then(|size| start.checked_add(size))
        .and_then(|end| data.get(start..end))
        .ok_or_else(|| invalid(format!("truncated world visibility block {name}")))
}

fn pairs(bytes: &[u8]) -> impl Iterator<Item = [u32; 2]> + '_ {
    bytes.as_chunks::<8>().0.iter().copied().map(words)
}

pub(crate) fn words(raw: [u8; 8]) -> [u32; 2] {
    let (first, second) = raw.split_at(4);
    [
        u32::from_le_bytes(first.try_into().unwrap()),
        u32::from_le_bytes(second.try_into().unwrap()),
    ]
}

pub(crate) fn bounds_valid(min: [f32; 3], max: [f32; 3], grid_size: f32) -> bool {
    grid_size.is_finite()
        && grid_size > 0.0
        && (0..3).all(|axis| {
            let extent = max[axis] - min[axis];
            extent.is_finite() && extent > 0.0
        })
}

pub(crate) fn node_valid(
    at: usize,
    [first, second]: [u32; 2],
    nodes: usize,
    regions: usize,
) -> bool {
    let offset = (first >> 1) as usize;
    if first & 1 != 0 {
        offset + (second & 255) as usize <= regions
    } else {
        offset > at && offset + 8 <= nodes
    }
}

pub(crate) fn region_fields([low, high]: [u32; 2]) -> (u16, usize) {
    ((low & 0x7fff) as u16, (high >> 8) as usize)
}

fn tree_valid(nodes: &[[u32; 2]], regions: usize) -> bool {
    let mut levels = vec![0_u8; nodes.len()];
    levels[0] = 1;
    for (at, &node) in nodes.iter().enumerate() {
        if levels[at] == 0 || !node_valid(at, node, nodes.len(), regions) {
            return false;
        }
        if node[0] & 1 == 0 {
            let begin = (node[0] >> 1) as usize;
            let next = levels[at] + 1;
            for level in &mut levels[begin..begin + 8] {
                if *level != 0 || next > 32 {
                    return false;
                }
                *level = next;
            }
        }
    }
    true
}

impl Visibility {
    pub(crate) fn decode(bytes: &[u8]) -> Result<Option<Self>> {
        let resource = Resource::parse(bytes)?;
        let Some(vxvs) = resource.unique(*b"VXVS")? else {
            return Ok(None);
        };
        let header = decode_kv3(resource.required(*b"DATA")?.data)?;
        let count = |name| header.field(name)?.index();
        let cluster_count = count("m_nBaseClusterCount")?;
        if cluster_count <= 2 {
            return Ok(None);
        }
        let read = |name, width| block(&header, vxvs.data, name, width);
        let nodes = pairs(read("m_NodeBlock", 8)?).collect::<Vec<_>>();
        let regions = pairs(read("m_RegionBlock", 8)?).collect::<Vec<_>>();
        let enclosed_lists = pairs(read("m_EnclosedClusterListBlock", 8)?).collect::<Vec<_>>();
        let enclosed_clusters = read("m_EnclosedClustersBlock", 2)?
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        let masks = read("m_MasksBlock", 8)?
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_le_bytes)
            .collect::<Vec<_>>();
        let rows = read("m_nVisBlocks", 1)?;
        let min = header.field("m_vMinBounds")?.vector::<3>()?;
        let max = header.field("m_vMaxBounds")?.vector::<3>()?;
        #[allow(
            clippy::cast_possible_truncation,
            reason = "native single-precision grid size"
        )]
        let grid_size = header.field("m_flGridSize")?.float()? as f32;
        let row_bytes = count("m_nPVSBytesPerCluster")?;
        let sky_cluster = count("m_nSkyVisibilityCluster")?;
        let sun_cluster = count("m_nSunVisibilityCluster")?;
        let row_count = rows.len().checked_div(row_bytes).unwrap_or(0);
        if cluster_count > 0x8000
            || row_bytes < cluster_count.div_ceil(8)
            || rows.len() % row_bytes != 0
            || row_count < cluster_count
            || sky_cluster >= row_count
            || sun_cluster >= row_count
            || !bounds_valid(min, max, grid_size)
            || nodes.is_empty()
            || !tree_valid(&nodes, regions.len())
            || nodes.iter().any(|node| {
                let list = node[1] >> 8;
                list != 0x00ff_ffff && list as usize >= enclosed_lists.len()
            })
            || enclosed_lists
                .iter()
                .any(|&[start, count]| start as usize + count as usize > enclosed_clusters.len())
            || enclosed_clusters
                .iter()
                .any(|&cluster| usize::from(cluster) >= cluster_count)
            || regions.iter().any(|&region| {
                let (cluster, mask) = region_fields(region);
                usize::from(cluster) >= cluster_count || mask >= masks.len()
            })
        {
            return Err(invalid("invalid world visibility octree"));
        }
        Ok(Some(Self {
            min,
            max,
            grid_size,
            cluster_count,
            row_bytes,
            sky_cluster,
            sun_cluster,
            nodes,
            regions,
            masks,
            rows: rows.to_vec(),
            enclosed_lists,
            enclosed_clusters,
        }))
    }

    /// Query the cells touched by a Source-space object or fragment box. A
    /// draw without assigned cells is kept in every view.
    pub(super) fn clusters(&self, min: [f32; 3], max: [f32; 3]) -> Vec<u16> {
        const EPSILON: f32 = 1.0 / 32.0;
        let min = min.map(|v| v - EPSILON);
        let max = max.map(|v| v + EPSILON);
        if (0..3).all(|i| min[i] <= self.min[i] && max[i] >= self.max[i]) {
            return Vec::new();
        }
        let large = (0..3).filter(|&i| max[i] - min[i] >= 1024.0).count() > 1;
        let mut query = BoxQuery {
            visibility: self,
            min,
            max,
            large,
            clusters: Vec::new(),
        };
        query.visit(0, self.min, self.max);
        query.clusters.sort_unstable();
        query.clusters.dedup();
        query.clusters
    }

    /// Source scene objects pack the membership count in the low byte and
    /// its offset above it. Aggregate fragments store separate fields.
    pub(super) fn members(
        &self,
        object: &Kv3Value,
        membership: &[Kv3Value],
        aggregate: bool,
    ) -> Result<Option<Vec<u16>>> {
        let flag_name = if aggregate {
            "m_objectFlags"
        } else {
            "m_nObjectTypeFlags"
        };
        let flags = object.get(flag_name);
        let has = |bit, name| match flags {
            Some(Kv3Value::String(names)) => Ok(names.split('|').any(|part| part.trim() == name)),
            Some(value) => Ok(value.unsigned()? & bit != 0),
            None => Ok(false),
        };
        if has(0x10000_u64, "OBJECT_TYPE_DISABLE_VIS_CULLING")? {
            return Ok(Some(Vec::new()));
        }
        if !has(0x4000_u64, "OBJECT_TYPE_PRECOMPUTED_VISMEMBERS")? {
            return Ok(None);
        }
        let (offset, count) = if aggregate {
            let offset = object.field("m_nVisClusterMemberOffset")?.integer()?;
            if offset < 0 {
                return Ok(Some(Vec::new()));
            }
            let offset =
                usize::try_from(offset).map_err(|_| invalid("visibility membership offset"))?;
            (offset, object.field("m_nVisClusterMemberCount")?.index()?)
        } else if let Some(packed) = object.get("m_VisClusterMemberBits") {
            let packed = word(packed.integer()?)? as usize;
            (packed >> 8, packed & 255)
        } else {
            return Ok(None);
        };
        if count == 0 {
            return Ok(Some(Vec::new()));
        }
        let stored = offset
            .checked_add(count)
            .and_then(|end| membership.get(offset..end))
            .ok_or_else(|| invalid("world visibility membership outside the world node"))?;
        let mut clusters = stored
            .iter()
            .map(|value| {
                let cluster = value.index()?;
                if cluster >= self.cluster_count {
                    return Err(invalid("invalid world visibility cluster membership"));
                }
                u16::try_from(cluster)
                    .map_err(|_| invalid("invalid world visibility cluster membership"))
            })
            .collect::<Result<Vec<_>>>()?;
        clusters.sort_unstable();
        clusters.dedup();
        Ok(Some(clusters))
    }
}

struct BoxQuery<'a> {
    visibility: &'a Visibility,
    min: [f32; 3],
    max: [f32; 3],
    large: bool,
    clusters: Vec<u16>,
}

impl BoxQuery<'_> {
    fn visit(&mut self, at: usize, min: [f32; 3], max: [f32; 3]) {
        if (0..3).any(|axis| self.min[axis] > max[axis] || min[axis] > self.max[axis]) {
            return;
        }
        let [first, second] = self.visibility.nodes[at];
        let offset = (first >> 1) as usize;
        let enclosed = (second >> 8) as usize;
        // Enclosed lists omit clusters straddling the node's boundary. Also
        // traverse the intersecting voxels to collect those clusters.
        if self.large && enclosed != 0x00ff_ffff {
            let [start, count] = self.visibility.enclosed_lists[enclosed].map(|v| v as usize);
            self.clusters
                .extend_from_slice(&self.visibility.enclosed_clusters[start..start + count]);
        }
        if first & 1 != 0 {
            let mask = cell_mask(self.min, self.max, min, max);
            for &region in &self.visibility.regions[offset..offset + (second & 255) as usize] {
                let (cluster, index) = region_fields(region);
                if mask & self.visibility.masks[index] != 0 {
                    self.clusters.push(cluster);
                }
            }
        } else {
            let mid = std::array::from_fn::<_, 3, _>(|i| min[i].midpoint(max[i]));
            for child in 0..8 {
                let low = std::array::from_fn(|i| {
                    if child & (1 << i) == 0 {
                        min[i]
                    } else {
                        mid[i]
                    }
                });
                let high = std::array::from_fn(|i| {
                    if child & (1 << i) == 0 {
                        mid[i]
                    } else {
                        max[i]
                    }
                });
                self.visit(offset + child, low, high);
            }
        }
    }
}

fn cell_mask(query_min: [f32; 3], query_max: [f32; 3], min: [f32; 3], max: [f32; 3]) -> u64 {
    const AXES: [u64; 3] = [
        0x1111_1111_1111_1111,
        0x000f_000f_000f_000f,
        0x0000_0000_0000_ffff,
    ];
    let mut mask = u64::MAX;
    for axis in 0..3 {
        let size = (max[axis] - min[axis]) * 0.25;
        let mut cells = 0;
        for cell in 0_u16..4 {
            let low = min[axis] + f32::from(cell) * size;
            if low < query_max[axis] && query_min[axis] < low + size {
                cells |= AXES[axis] << (usize::from(cell) << (axis * 2));
            }
        }
        mask &= cells;
    }
    mask
}

#[cfg(test)]
mod tests;
