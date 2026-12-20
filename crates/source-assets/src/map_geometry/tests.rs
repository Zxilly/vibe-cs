use std::collections::{BTreeMap, HashMap};

use super::{
    Builder, alignment,
    builder::{cross, dot},
    extract, extract_selected, extract_world_geometry, is_occluder,
};
use crate::{Kv3Value, decode_physics_kv3};

#[test]
fn mesh_membership_survives_unrelated_welded_surfaces_but_never_seals_an_open_source() {
    let mut builder = Builder::default();
    let vertices = [
        [0.0, 0.0, 0.0],
        [128.0, 0.0, 0.0],
        [0.0, 128.0, 0.0],
        [0.0, 0.0, 128.0],
    ]
    .map(|point| builder.vertex(point).unwrap());
    let tetra = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    builder.mesh(&vertices, &tetra).unwrap();
    builder.mesh(&vertices, &tetra[..3]).unwrap();
    assert_eq!(builder.geometry.closed_meshes, vec![vec![0, 1, 2, 3]]);
    assert_eq!(builder.geometry.triangles.len(), 7);
    assert!(builder.mesh(&vertices, &[[0, 1, 99]]).is_err());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_ALIGNMENT_SAMPLES from a real Demo"]
fn real_landing_coordinates_align_with_player_support() {
    let install = std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    let evidence: serde_json::Value = serde_json::from_slice(
        &std::fs::read(std::env::var_os("VIBE_ALIGNMENT_SAMPLES").unwrap()).unwrap(),
    )
    .unwrap();
    let map = evidence["map_name"].as_str().unwrap();
    let archive =
        crate::VpkArchive::open(install.join(format!("game/csgo/maps/{map}.vpk"))).unwrap();
    let root = decode_physics_kv3(
        &archive
            .read(&format!("maps/{map}/world_physics.vmdl_c"))
            .unwrap(),
    )
    .unwrap();
    let opaque = extract(&root).unwrap();
    // Only this diagnostic includes invisible player support. Rendering and
    // camera LOS continue to use extract(), which excludes playerclip.
    let support_mask = root
        .field("m_collisionAttributes")
        .unwrap()
        .array()
        .unwrap()
        .iter()
        .map(|attribute| {
            is_occluder(attribute).unwrap()
                || attribute
                    .field("m_InteractAsStrings")
                    .unwrap()
                    .array()
                    .unwrap()
                    .iter()
                    .any(|tag| matches!(tag, Kv3Value::String(value) if value == "playerclip"))
        })
        .collect::<Vec<_>>();
    let support = extract_selected(&root, &support_mask).unwrap();
    let samples = evidence["samples"].as_array().unwrap();
    assert!(samples.len() >= 32);
    let mut recovered = 0;
    let mut maximum = 0.0_f64;
    for sample in samples {
        assert_eq!(sample["flags_before"].as_u64().unwrap() & 1, 0);
        assert_eq!(sample["flags"].as_u64().unwrap() & 1, 1);
        let point = std::array::from_fn(|axis| sample["position"][axis].as_f64().unwrap());
        let surface = alignment::ground_below(&support, point, 16.0).unwrap();
        let error = (surface - point[2]).abs();
        maximum = maximum.max(error);
        assert!(
            error < 2.0,
            "tick {} has support error {error}",
            sample["tick"]
        );
        let opaque_error = alignment::ground_below(&opaque, point, 16.0)
            .map_or(f64::INFINITY, |height| (height - point[2]).abs());
        if opaque_error >= 2.0 {
            recovered += 1;
            println!(
                "tick={} opaque_error={opaque_error:.6} support_z={surface:.6} support_error={error:.6}",
                sample["tick"]
            );
        }
    }
    assert!(
        recovered > 0,
        "fixture must exercise invisible player support"
    );
    println!(
        "map={map} samples={} recovered={recovered} maximum_support_error={maximum:.6}",
        samples.len()
    );
}

fn object(fields: impl IntoIterator<Item = (&'static str, Kv3Value)>) -> Kv3Value {
    Kv3Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn attribute(tags: &[&str]) -> Kv3Value {
    object([(
        "m_InteractAsStrings",
        Kv3Value::Array(
            tags.iter()
                .map(|tag| Kv3Value::String((*tag).to_owned()))
                .collect(),
        ),
    )])
}

fn surface_filter_fixture(materials: &[u64], surface: u64) -> Kv3Value {
    let points = [
        [0.0_f32, 0.0, 0.0],
        [128.0, 0.0, 0.0],
        [0.0, 128.0, 0.0],
        [0.0, 0.0, 128.0],
    ];
    let triangles = [[0_u32, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    let mesh = object([
        ("m_nCollisionAttributeIndex", Kv3Value::Unsigned(0)),
        ("m_nSurfacePropertyIndex", Kv3Value::Unsigned(surface)),
        (
            "m_Mesh",
            object([
                (
                    "m_Vertices",
                    Kv3Value::Blob(
                        points
                            .into_iter()
                            .flatten()
                            .flat_map(f32::to_le_bytes)
                            .collect(),
                    ),
                ),
                (
                    "m_Triangles",
                    Kv3Value::Blob(
                        triangles
                            .into_iter()
                            .flatten()
                            .flat_map(u32::to_le_bytes)
                            .collect(),
                    ),
                ),
                (
                    "m_Materials",
                    Kv3Value::Array(materials.iter().copied().map(Kv3Value::Unsigned).collect()),
                ),
            ]),
        ),
    ]);
    object([
        ("m_bindPose", Kv3Value::Array(vec![])),
        (
            "m_collisionAttributes",
            Kv3Value::Array(vec![attribute(&[])]),
        ),
        (
            "m_surfacePropertyHashes",
            Kv3Value::Array(vec![
                Kv3Value::Unsigned(1_977_497_166),
                Kv3Value::Unsigned(2_711_388_870),
            ]),
        ),
        (
            "m_parts",
            Kv3Value::Array(vec![object([(
                "m_rnShape",
                object([
                    ("m_meshes", Kv3Value::Array(vec![mesh])),
                    ("m_hulls", Kv3Value::Array(vec![])),
                    ("m_spheres", Kv3Value::Array(vec![])),
                    ("m_capsules", Kv3Value::Array(vec![])),
                ]),
            )])]),
        ),
    ])
}

#[test]
fn excludes_invisible_bullet_faces_without_certifying_the_remaining_open_shell() {
    let complete = extract(&surface_filter_fixture(&[0, 0, 0, 0], 0)).unwrap();
    assert_eq!(complete.triangles.len(), 4);
    assert_eq!(complete.closed_meshes.len(), 1);
    assert_eq!(extract(&surface_filter_fixture(&[], 0)).unwrap(), complete);
    assert_eq!(
        extract(&surface_filter_fixture(&[0, 0, 0, 0], 1)).unwrap(),
        complete
    );
    let filtered = extract(&surface_filter_fixture(&[0, 1, 0, 0], 0)).unwrap();
    assert_eq!(filtered.triangles.len(), 3);
    assert_eq!(filtered.closed_meshes.len(), 0);
    assert!(extract(&surface_filter_fixture(&[], 1)).is_err());
    assert!(extract(&surface_filter_fixture(&[0, 2, 0, 0], 0)).is_err());
    assert!(extract(&surface_filter_fixture(&[0, 0], 0)).is_err());
}

#[test]
fn shot_geometry_keeps_invisible_blockers_and_ignores_player_and_los_clips() {
    let mut fixture = surface_filter_fixture(&[0, 1, 0, 0], 0);
    assert_eq!(extract(&fixture).unwrap().triangles.len(), 3);
    let shots = super::shots::extract(&fixture).unwrap();
    assert_eq!(shots.triangles.len(), 4);
    assert_eq!(shots.first_sky_triangle, 4);

    for (tags, solid) in [
        (vec!["playerclip", "npcclip"], false),
        (vec!["blocklos"], false),
        (vec!["passbullets", "window"], false),
        (vec!["solid", "passbullets"], false),
        (vec!["window"], true),
        (vec!["blocklight", "blocklos", "solid"], true),
    ] {
        let Kv3Value::Object(fields) = &mut fixture else {
            unreachable!()
        };
        fields.insert(
            "m_collisionAttributes".to_owned(),
            Kv3Value::Array(vec![attribute(&tags)]),
        );
        assert_eq!(super::shots::extract(&fixture).is_ok(), solid, "{tags:?}");
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn extracts_installed_competitive_shot_meshes() {
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    for map in [
        "de_mirage",
        "de_dust2",
        "de_inferno",
        "de_nuke",
        "de_ancient",
        "de_anubis",
        "de_train",
        "de_overpass",
    ] {
        let archive =
            crate::VpkArchive::open(root.join(format!("game/csgo/maps/{map}.vpk"))).unwrap();
        let bytes = archive
            .read(&format!("maps/{map}/world_physics.vmdl_c"))
            .unwrap();
        let mesh = super::extract_shot_geometry(&bytes).unwrap_or_else(|e| panic!("{map}: {e}"));
        assert!(mesh.first_sky_triangle > 10_000, "{map}");
        assert!(
            mesh.triangles
                .iter()
                .flatten()
                .all(|&i| (i as usize) < mesh.vertices.len()),
            "{map}"
        );
        let sky_faces = mesh.triangles.len() - mesh.first_sky_triangle;
        if map == "de_mirage" {
            assert!(sky_faces > 0);
        }
        eprintln!(
            "{map}: {} vertices, {} solid faces, {sky_faces} sky faces",
            mesh.vertices.len(),
            mesh.first_sky_triangle
        );
    }
}

#[test]
fn keeps_solids_and_filters_tool_collision_without_guessing_unknown_tags() {
    assert!(is_occluder(&attribute(&[])).unwrap());
    assert!(
        is_occluder(&attribute(&[
            "blocklight",
            "blocklos",
            "blocksound",
            "solid"
        ]))
        .unwrap()
    );
    assert!(is_occluder(&attribute(&["blocksound", "CONTENTS_SOLID"])).unwrap());
    assert!(is_occluder(&attribute(&["solid", "passbullets"])).unwrap());
    assert!(!is_occluder(&attribute(&["blocksound"])).unwrap());
    assert!(!is_occluder(&attribute(&["blocklight", "navclip"])).unwrap());
    assert!(!is_occluder(&attribute(&["CONTENTS_SOLID_NO_BLOCK_LOS"])).unwrap());
    for tags in [
        vec!["playerclip", "npcclip"],
        vec!["sky"],
        vec!["window", "passbullets"],
        vec!["passbullets"],
        vec!["ladder", "passbullets"],
        vec!["csgo_grenadeclip"],
    ] {
        assert!(!is_occluder(&attribute(&tags)).unwrap());
    }
    assert!(is_occluder(&attribute(&["new_game_tag"])).is_err());
}

#[test]
fn welds_quantized_vertices_and_rejects_invalid_geometry() {
    let mut builder = Builder::default();
    let a = builder.vertex([0.0; 3]).unwrap();
    assert_eq!(a, builder.vertex([0.01; 3]).unwrap());
    let b = builder.vertex([1.0, 0.0, 0.0]).unwrap();
    let c = builder.vertex([0.0, 1.0, 0.0]).unwrap();
    assert!(builder.vertex([f32::NAN; 3]).is_err());
    assert!(builder.vertex([f32::INFINITY; 3]).is_err());
    assert!(builder.vertex([1_000_001.0; 3]).is_err());
    builder.triangle(&[a, b, c], [0, 1, 2]).unwrap();
    builder.triangle(&[a, b, c], [0, 0, 2]).unwrap();
    assert!(builder.triangle(&[a, b, c], [0, 1, 3]).is_err());
    assert_eq!(builder.geometry.triangles, vec![[a, b, c]]);
}

#[test]
fn triangulates_convex_faces_and_rejects_broken_edge_cycles() {
    let mut builder = Builder::default();
    let vertices = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ]
    .into_iter()
    .map(|point| builder.vertex(point).unwrap())
    .collect::<Vec<_>>();
    let edges = vec![1, 0, 0, 0, 2, 0, 1, 0, 3, 0, 2, 0, 0, 0, 3, 0];
    let shape = |bytes| {
        object([
            ("m_Edges", Kv3Value::Blob(bytes)),
            ("m_Faces", Kv3Value::Blob(vec![0])),
        ])
    };
    builder.hull(&shape(edges.clone()), &vertices).unwrap();
    assert_eq!(builder.geometry.triangles, [[0, 1, 2], [0, 2, 3]]);
    let mut cycle = edges.clone();
    cycle[12] = 1;
    assert!(builder.hull(&shape(cycle), &vertices).is_err());
    let mut out_of_range = edges;
    out_of_range[0] = 255;
    assert!(builder.hull(&shape(out_of_range), &vertices).is_err());
}

#[test]
fn curved_shapes_are_closed_outward_surfaces_with_bounded_radial_error() {
    for end in [[1.0, 2.0, 3.0], [21.0, 12.0, 43.0]] {
        let start = [1.0, 2.0, 3.0];
        let mut builder = Builder::default();
        builder.capsule(start, end, 24.0).unwrap();
        let direction = std::array::from_fn(|axis| end[axis] - start[axis]);
        let length_squared = dot(direction, direction);
        let from_axis = |point: [f32; 3]| {
            let offset = std::array::from_fn(|axis| point[axis] - start[axis]);
            let t = if length_squared > 0.0 {
                (dot(offset, direction) / length_squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            std::array::from_fn(|axis| offset[axis] - t * direction[axis])
        };
        let mut edge_counts = HashMap::new();
        for triangle in &builder.geometry.triangles {
            let [a, b, c] = triangle.map(|index| builder.geometry.vertices[index as usize]);
            let normal = cross(
                std::array::from_fn(|axis| b[axis] - a[axis]),
                std::array::from_fn(|axis| c[axis] - a[axis]),
            );
            let centroid = std::array::from_fn(|axis| (a[axis] + b[axis] + c[axis]) / 3.0);
            let radial = from_axis(centroid);
            assert!(dot(normal, radial) > 0.0, "outward winding");
            assert!(
                (dot(radial, radial).sqrt() - 24.0).abs() < 0.55,
                "bounded surface approximation"
            );
            for [mut left, mut right] in [
                [triangle[0], triangle[1]],
                [triangle[1], triangle[2]],
                [triangle[2], triangle[0]],
            ] {
                if left > right {
                    std::mem::swap(&mut left, &mut right);
                }
                *edge_counts.entry((left, right)).or_insert(0) += 1;
            }
        }
        assert!(
            edge_counts.values().all(|count| *count == 2),
            "closed manifold"
        );
    }
    let mut builder = Builder::default();
    for radius in [0.0, -1.0, f32::NAN, f32::INFINITY, 1_000_000.0] {
        assert!(builder.capsule([0.0; 3], [1.0; 3], radius).is_err());
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn extracts_real_competitive_maps() {
    let root =
        std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    for map in [
        "de_mirage",
        "de_dust2",
        "de_inferno",
        "de_nuke",
        "de_ancient",
        "de_anubis",
        "de_train",
        "de_overpass",
    ] {
        let archive =
            crate::VpkArchive::open(root.join(format!("game/csgo/maps/{map}.vpk"))).unwrap();
        let bytes = archive
            .read(&format!("maps/{map}/world_physics.vmdl_c"))
            .unwrap();
        let geometry =
            extract_world_geometry(&bytes).unwrap_or_else(|error| panic!("{map}: {error}"));
        assert!(geometry.triangles.len() > 10_000, "{map}");
        assert!(geometry.excluded_shapes > 0, "{map}");
        assert!(
            geometry
                .triangles
                .iter()
                .flatten()
                .all(|index| (*index as usize) < geometry.vertices.len()),
            "{map}"
        );
        let encoded = crate::encode_map_geometry(&geometry).unwrap();
        assert!(encoded.len() < 10 * 1024 * 1024, "{map}");
        assert_eq!(
            crate::decode_map_geometry(&encoded).unwrap(),
            geometry,
            "{map}"
        );
        assert!(!geometry.convex_solids.is_empty(), "{map}");
        eprintln!(
            "{map}: {} vertices, {} triangles, {} convex solids, {} closed meshes ({} triangles), {} bytes (exact v3 round trip)",
            geometry.vertices.len(),
            geometry.triangles.len(),
            geometry.convex_solids.len(),
            geometry.closed_meshes.len(),
            geometry.closed_meshes.iter().map(Vec::len).sum::<usize>(),
            encoded.len()
        );
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn extracts_real_mirage_mesh_below_roadmap_size_budget() {
    let root =
        std::path::PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL"));
    let archive = crate::VpkArchive::open(root.join("game/csgo/maps/de_mirage.vpk")).unwrap();
    let bytes = archive.read("maps/de_mirage/world_physics.vmdl_c").unwrap();
    let geometry = extract_world_geometry(&bytes).unwrap();
    assert!(geometry.triangles.len() > 10_000);
    assert!(geometry.excluded_shapes > 0);
    assert!((geometry.vertices.len() + geometry.triangles.len()) * 12 < 10_000_000);
    assert!(
        geometry
            .triangles
            .iter()
            .flatten()
            .all(|index| (*index as usize) < geometry.vertices.len())
    );
}
