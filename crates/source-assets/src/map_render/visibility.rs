//! CS2's mask-octree VXVS layout. The packed node, region and mask fields
//! follow `ValveResourceFormat`'s VoxelVisibility.cs (MIT).
use crate::{Kv3Value, Resource, Result, decode_kv3};

use super::{invalid, word};

#[derive(Debug)]
#[allow(dead_code, reason = "full Source 2 VXVS metadata")]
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
        if self.large && enclosed != 0x00ff_ffff {
            let [start, count] = self.visibility.enclosed_lists[enclosed].map(|v| v as usize);
            self.clusters
                .extend_from_slice(&self.visibility.enclosed_clusters[start..start + count]);
        } else if first & 1 != 0 {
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
mod tests {
    use super::*;

    fn leaf() -> Visibility {
        Visibility {
            min: [0.0; 3],
            max: [4.0; 3],
            grid_size: 1.0,
            cluster_count: 4,
            row_bytes: 1,
            sky_cluster: 4,
            sun_cluster: 5,
            nodes: vec![[1, 0xffff_ff03]],
            regions: vec![[1, 0], [2, 1 << 8], [3, 2 << 8]],
            masks: vec![1, 1 << 63, 1 << 38],
            rows: vec![15, 3, 5, 9, 15, 15],
            enclosed_lists: Vec::new(),
            enclosed_clusters: Vec::new(),
        }
    }

    #[test]
    fn box_queries_use_voxel_occupancy_and_leave_unassigned_bounds_open() {
        let visibility = leaf();
        assert_eq!(visibility.clusters([0.2; 3], [0.7; 3]), [1]);
        assert_eq!(visibility.clusters([3.2; 3], [3.7; 3]), [2]);
        assert_eq!(visibility.clusters([2.2, 1.2, 2.2], [2.7, 1.7, 2.7]), [3]);
        assert_eq!(visibility.clusters([2.2, 1.2, 2.2], [3.7; 3]), [2, 3]);
        assert_eq!(visibility.clusters([1.2; 3], [1.7; 3]), [] as [u16; 0]);
        assert_eq!(visibility.clusters([-4.0; 3], [-1.0; 3]), [] as [u16; 0]);
        assert_eq!(visibility.clusters([-4.0; 3], [5.0; 3]), [] as [u16; 0]);
    }

    #[test]
    fn compiler_memberships_and_visibility_opt_out_use_source_flags() {
        fn object(items: &[(&str, u64)]) -> Kv3Value {
            Kv3Value::Object(
                items
                    .iter()
                    .map(|&(k, v)| (k.to_owned(), Kv3Value::Unsigned(v)))
                    .collect(),
            )
        }
        let visibility = leaf();
        let membership = [3, 2, 2, 1].map(Kv3Value::Unsigned);
        let scene = object(&[
            ("m_nObjectTypeFlags", 0x4000),
            ("m_VisClusterMemberBits", 0x102),
        ]);
        assert_eq!(
            visibility.members(&scene, &membership, false).unwrap(),
            Some(vec![2])
        );
        let fragment = object(&[
            ("m_objectFlags", 0x4000),
            ("m_nVisClusterMemberOffset", 2),
            ("m_nVisClusterMemberCount", 2),
        ]);
        assert_eq!(
            visibility.members(&fragment, &membership, true).unwrap(),
            Some(vec![1, 2])
        );
        let opt_out = object(&[
            ("m_nObjectTypeFlags", 0x14000),
            ("m_VisClusterMemberBits", 0xff),
        ]);
        assert_eq!(
            visibility.members(&opt_out, &membership, false).unwrap(),
            Some(vec![])
        );
        assert!(visibility.members(&scene, &[], false).is_err());
        assert_eq!(
            visibility
                .members(&object(&[]), &membership, false)
                .unwrap(),
            None
        );
    }

    #[test]
    fn validates_child_and_leaf_storage_before_traversal() {
        assert!(node_valid(0, [2, 0], 9, 3));
        assert!(!node_valid(0, [0, 0], 9, 3));
        assert!(!node_valid(1, [2, 0], 9, 3));
        assert!(!node_valid(0, [4, 0], 9, 3));
        assert!(node_valid(8, [1, 0xffff_ff03], 9, 3));
        assert!(!node_valid(8, [3, 0xffff_ff03], 9, 3));
    }

    #[test]
    #[ignore = "requires the installed CS2 Active Duty map packages"]
    fn reads_installed_active_duty_visibility() {
        use crate::{Cs2AssetStore, VpkArchive, read_compiled_resource};
        let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
        let store = Cs2AssetStore::open(root).unwrap();
        for map in [
            "mirage", "nuke", "anubis", "inferno", "train", "dust2", "ancient", "overpass",
        ] {
            let name = format!("de_{map}");
            let source = store.map_scene_sources(&name).unwrap();
            let packages = source
                .packages
                .iter()
                .map(VpkArchive::open)
                .collect::<Result<Vec<_>>>()
                .unwrap();
            let packages = packages.iter().collect::<Vec<_>>();
            let bytes =
                read_compiled_resource(&packages, &format!("maps/{name}/world_visibility.vvis"))
                    .unwrap();
            let v = Visibility::decode(&bytes).unwrap().unwrap();
            println!(
                "{name}: {} bytes, {} clusters, {} nodes, {} regions, {} masks, bounds {:?} to {:?}",
                bytes.len(),
                v.cluster_count,
                v.nodes.len(),
                v.regions.len(),
                v.masks.len(),
                v.min,
                v.max
            );
            if map == "anubis" {
                let left = v.clusters(
                    [-2130.525, -1854.869, 15.290_985],
                    [-1439.3992, -1298.9858, 274.0506],
                );
                let bark = v.clusters(
                    [-2061.2837, -1773.4164, -137.89459],
                    [-1526.161, -1366.3885, 210.83177],
                );
                let eye = [-530.0, -3370.0, -72.0];
                let mut min = v.min;
                let mut max = v.max;
                let mut descend = || {
                    let mut octant = 0;
                    for axis in 0..3 {
                        let mid = f32::midpoint(min[axis], max[axis]);
                        if eye[axis] > mid {
                            octant |= 1 << axis;
                            min[axis] = mid;
                        } else {
                            max[axis] = mid;
                        }
                    }
                    octant
                };
                let mut at = 0;
                while v.nodes[at][0] & 1 == 0 {
                    at = (v.nodes[at][0] >> 1) as usize + descend();
                }
                let [start, flags] = v.nodes[at];
                let coarse = descend();
                let fine = descend();
                let bit = (coarse & 1) * 2
                    + (coarse & 2) * 4
                    + (coarse & 4) * 8
                    + (fine & 1)
                    + (fine & 2) * 2
                    + (fine & 4) * 4;
                let start = (start >> 1) as usize;
                let eyes = v.regions[start..start + (flags & 255) as usize]
                    .iter()
                    .copied()
                    .map(region_fields)
                    .filter_map(|(cluster, mask)| {
                        (v.masks[mask] & (1 << bit) != 0).then_some(usize::from(cluster))
                    })
                    .collect::<Vec<_>>();
                let visible = |clusters: &[u16]| {
                    eyes.iter().any(|&eye| {
                        clusters.iter().any(|&cluster| {
                            let cluster = usize::from(cluster);
                            v.rows[eye * v.row_bytes + (cluster >> 3)] & (1 << (cluster & 7)) != 0
                        })
                    })
                };
                println!(
                    "anubis-water eye clusters {eyes:?}, leaves {:?} with visible={}, bark {:?} with visible={}",
                    left,
                    visible(&left),
                    bark,
                    visible(&bark)
                );
                assert_ne!(eyes, [] as [usize; 0]);
                assert!(!left.is_empty() && !visible(&left));
                assert!(!bark.is_empty() && !visible(&bark));
            }
        }
    }
}
