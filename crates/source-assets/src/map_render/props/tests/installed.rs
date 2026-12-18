//! Opt-in checks against shipped CS2 installations for entity props and brushes.
use std::collections::{BTreeMap, BTreeSet};

use super::*;

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn audits_active_duty_entity_meshes_and_native_scenes() {
    use crate::{Cs2AssetStore, load_native_map_scene};

    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    for map in [
        "de_mirage",
        "de_nuke",
        "de_inferno",
        "de_anubis",
        "de_ancient",
        "de_dust2",
        "de_overpass",
        "de_train",
    ] {
        let sources = store.map_scene_sources(map).unwrap();
        let packages = sources
            .packages
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let search = packages.iter().collect::<Vec<_>>();
        let mut source = Packages(&search);
        for package in &packages {
            assert!(
                !package
                    .entries()
                    .any(|entry| entry.path().ends_with(".vmesh_c")),
                "{} contains standalone meshes",
                package.directory_path().display()
            );
        }
        let models = audit_entity_mesh_references(&mut source, &packages[0]);
        let scene =
            load_native_map_scene(&sources).unwrap_or_else(|error| panic!("{map}: {error}"));
        if let Some(brush) = W06_BRUSHES.iter().find(|brush| brush.map == map) {
            check_installed_brush(&mut source, brush);
            assert_eq!(
                scene.report.world.undrawn_entity_classes.get(brush.class),
                Some(&1),
                "{}",
                brush.model
            );
        }
        for report in [&scene.report.world, &scene.report.dynamic_prop_models]
            .into_iter()
            .chain(scene.report.sky.as_ref())
        {
            assert!(
                report.skipped_models.is_empty(),
                "{map}: {:?}",
                report.skipped_models
            );
            for (material, skip) in &report.skipped_materials {
                assert!(!skip.reason.is_missing(), "{map}: {material} {skip:?}");
            }
        }
        assert!(
            scene.report.unread_layer_textures.is_empty(),
            "{map}: {:?}",
            scene.report.unread_layer_textures
        );
        assert!(
            scene.report.unread_tint_masks.is_empty(),
            "{map}: {:?}",
            scene.report.unread_tint_masks
        );
        assert!(!scene.batches.is_empty(), "{map}");
        println!(
            "{map}: {models} entity models inspected, {} triangles, {} batches, {} textures",
            scene.report.triangles,
            scene.batches.len(),
            scene.textures.len(),
        );
    }
}

fn audit_entity_mesh_references(source: &mut Packages<'_>, map: &VpkArchive) -> usize {
    let mut names = BTreeSet::new();
    for entry in map
        .entries()
        .filter(|entry| entry.path().ends_with(".vents_c"))
    {
        let lump = source
            .data(entry.path().strip_suffix("_c").unwrap())
            .unwrap()
            .unwrap();
        for item in items(&lump, "m_entityKeyValues").unwrap() {
            let values = item
                .field("keyValues3Data")
                .unwrap()
                .field("values")
                .unwrap();
            let name = Entity::new(values.object().unwrap()).path("model");
            if std::path::Path::new(&name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vmdl"))
            {
                names.insert(name);
            }
        }
    }
    assert!(!names.is_empty(), "{}", map.directory_path().display());
    for name in &names {
        let bytes = source
            .compiled(name)
            .unwrap()
            .unwrap_or_else(|| panic!("missing entity model {name}"));
        let resource = Resource::parse(&bytes).unwrap();
        let data = decode_kv3(resource.required(*b"DATA").unwrap().data).unwrap();
        assert!(
            items(&data, "m_refMeshes")
                .unwrap()
                .iter()
                .all(|reference| reference
                    .string()
                    .map_or(matches!(reference, Kv3Value::Null), str::is_empty)),
            "{name}: m_refMeshes {:?}",
            data.get("m_refMeshes")
        );
        for kind in [*b"RERL", *b"REDI", *b"EXTL"] {
            assert!(
                !resource
                    .matching(kind)
                    .any(|block| block.data.windows(6).any(|window| window == b".vmesh")),
                "{name}: external mesh in {kind:?}"
            );
        }
        if let Some(block) = resource.unique(*b"RED2").unwrap() {
            let edit_info =
                decode_kv3(block.data).unwrap_or_else(|error| panic!("{name} RED2: {error}"));
            assert!(!has_mesh_path(&edit_info), "{name}: external mesh in RED2");
        }
    }
    names.len()
}

fn has_mesh_path(value: &Kv3Value) -> bool {
    match value {
        Kv3Value::String(path) => std::path::Path::new(path)
            .extension()
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("vmesh") || extension.eq_ignore_ascii_case("vmesh_c")
            }),
        Kv3Value::Object(fields) => fields.values().any(has_mesh_path),
        Kv3Value::Array(values) => values.iter().any(has_mesh_path),
        _ => false,
    }
}

fn check_installed_brush(source: &mut Packages<'_>, brush: &BrushFixture) {
    let world = source
        .data(&format!("maps/{}/world.vwrld", brush.map))
        .unwrap()
        .unwrap();
    let entities = entities::read(source, &world, &mut MapRenderReport::default()).unwrap();
    let matches = entities
        .iter()
        .filter(|entity| entity.path("model") == brush.model)
        .collect::<Vec<_>>();
    let [entity] = matches.as_slice() else {
        panic!("{}: expected one world entity", brush.model)
    };
    assert_eq!(entity.class(), brush.class);
    assert_eq!(entity.text("targetname"), brush.target);
    assert_eq!(entity.text("hammeruniqueid"), brush.hammer_id);
    assert!(!hidden(entity));

    let bytes = source.compiled(brush.model).unwrap().unwrap();
    let resource = Resource::parse(&bytes).unwrap();
    let physics = decode_kv3(resource.required(*b"PHYS").unwrap().data).unwrap();
    let parts = items(&physics, "m_parts").unwrap();
    assert_eq!(parts.len(), 1);
    let hulls = items(parts[0].field("m_rnShape").unwrap(), "m_hulls").unwrap();
    assert_eq!(hulls.len(), 1);
    let edit_info = decode_kv3(resource.required(*b"RED2").unwrap().data).unwrap();
    let counts = edit_info.field("m_SearchableUserData").unwrap();
    assert_eq!(
        counts
            .field("model_total_triangle_count")
            .unwrap()
            .unsigned()
            .unwrap(),
        0
    );
    assert_eq!(
        counts
            .field("model_total_vertex_count")
            .unwrap()
            .unsigned()
            .unwrap(),
        0
    );
    assert!(collision_only_brush(source, brush.model).unwrap());
    println!(
        "{} {} (Hammer {}) {}: one collision hull, zero render triangles",
        brush.class, brush.target, brush.hammer_id, brush.model
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL and VIBE_SCENE_OUT"]
fn inventories_installed_dynamic_entities() {
    use crate::{Cs2AssetStore, VpkArchive};
    use serde_json::json;
    use std::{fs, path::PathBuf};

    let root = PathBuf::from(std::env::var_os("VIBE_CS2_INSTALL").unwrap());
    let out = PathBuf::from(std::env::var_os("VIBE_SCENE_OUT").unwrap());
    let store = Cs2AssetStore::open(root).unwrap();
    fs::create_dir_all(&out).unwrap();
    for map in std::env::var("VIBE_CS2_MAPS").unwrap().split(',') {
        let paths = store.map_scene_sources(map).unwrap().packages;
        let opened = paths
            .iter()
            .map(|path| VpkArchive::open(path).unwrap())
            .collect::<Vec<_>>();
        let packages = opened.iter().collect::<Vec<_>>();
        let vpk = packages[0];
        let mut source = Packages(&packages);
        let mut records = Vec::new();
        let mut lumps = BTreeMap::new();
        for entry in vpk
            .entries()
            .filter(|entry| entry.path().ends_with(".vents_c"))
        {
            let name = entry.path().strip_suffix("_c").unwrap();
            let lump = source.data(name).unwrap().unwrap();
            let lump_items = crate::map_render::items(&lump, "m_entityKeyValues").unwrap();
            let entities = lump_items
                .iter()
                .map(|item| {
                    let values = item
                        .field("keyValues3Data")
                        .unwrap()
                        .field("values")
                        .unwrap();
                    Entity::new(values.object().unwrap())
                })
                .collect::<Vec<_>>();
            lumps.insert(name, entities.len());
            let kinds = prop_kinds(&mut source, &entities).unwrap();
            for (index, (entity, kind)) in entities.iter().zip(kinds).enumerate() {
                let Some(kind) = kind else { continue };
                let connections =
                    crate::map_render::items(&lump_items[index], "m_connections").unwrap();
                records.push(json!({
                    "lump": name,
                    "index": index,
                    "kind": kind,
                    "classname": entity.class(),
                    "targetname": entity.has("targetname").then(|| entity.text("targetname")),
                    "origin": entity.vector::<3>("origin"),
                    "angles": entity.vector::<3>("angles"),
                    "model": entity.has("model").then(|| entity.text("model")),
                    "health": entity.number("health"),
                    "spawnflags": entity.number("spawnflags"),
                    "distance": entity.number("distance"),
                    "hammerUniqueId": entity_name(entity, "hammeruniqueid"),
                    "connections": connections.iter().map(|output| json!({
                        "output": crate::map_render::text(output, "m_outputName").unwrap(),
                        "input": crate::map_render::text(output, "m_inputName").unwrap(),
                        "targetname": crate::map_render::text(output, "m_targetName").unwrap(),
                    })).collect::<Vec<_>>(),
                }));
            }
        }
        assert!(!lumps.is_empty(), "{map}: no entities");
        let inventory =
            json!({ "package": vpk.directory_path(), "lumps": lumps, "props": records });
        fs::write(
            out.join(format!("{map}.entities.json")),
            serde_json::to_vec_pretty(&inventory).unwrap(),
        )
        .unwrap();
        println!("{map}: {} addressable props", records.len());
    }
}
