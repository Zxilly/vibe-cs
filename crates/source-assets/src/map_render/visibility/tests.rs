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
fn large_boxes_include_boundary_voxels_and_enclosed_clusters() {
    let mut visibility = leaf();
    visibility.max = [2048.0; 3];
    visibility.grid_size = 512.0;
    visibility.nodes[0][1] = 3;
    visibility.enclosed_lists = vec![[0, 1]];
    visibility.enclosed_clusters = vec![3];

    // The box reaches the first voxel on its low XY boundary. The far corner
    // voxel (cluster 2) is outside its Z range.
    assert_eq!(
        visibility.clusters([512.0, 512.0, 0.0], [1536.0, 1536.0, 10.0]),
        [1, 3]
    );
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
