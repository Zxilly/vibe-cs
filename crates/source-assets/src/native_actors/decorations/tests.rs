use std::path::PathBuf;

use super::super::{WEAPON_EDGE, types::NativeWeaponLabel};
use super::super::{loader::Unpainted, skinned::assemble};
use super::*;
use crate::{Cs2AssetStore, native_actors};

// Mirage idle, FalleN's Fire Serpent, replay attributes 300–302.
const FALLEN_CHARM: [u32; 3] = [1_092_993_635, 1_054_731_433, 1_081_021_402];

fn mount(name: &str, bone_index: usize, local_position: [f32; 3]) -> NativeModelAttachment {
    NativeModelAttachment {
        name: name.to_owned(),
        bone_index,
        local_position,
        local_rotation: Motion::IDENTITY.rotation,
    }
}

#[test]
fn missing_vpk_accessory_is_reported_by_the_builder() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("pak01_dir.vpk"),
        include_bytes!("../../../tests/fixtures/de_fixture.vpk"),
    )
    .unwrap();
    let store = Cs2AssetStore::open(directory.path()).unwrap();
    native_actors::with_source(&store, |source| {
        let mut model = Model::default();
        model.skeleton.push(Bone {
            name: "weapon".to_owned(),
            parent: None,
            bind: Motion::IDENTITY,
        });
        let mut target = Assembled {
            model_path: "test_weapon.vmdl".to_owned(),
            attachments: vec![mount("stattrak", 0, [0.0; 3])],
            ..Assembled::default()
        };
        let diagnostics = assemble_weapon_accessories(
            source,
            &model,
            false,
            &Accessories {
                stattrak: true,
                name_tag: true,
                charm: None,
            },
            128,
            &mut target,
        )?;
        assert_eq!(target.positions, [] as [[f32; 3]; 0]);
        assert_eq!(
            serde_json::to_value(&diagnostics).unwrap(),
            serde_json::json!([
                { "accessory": "stat_trak", "reason": "missing_vpk_entry", "entry": format!("{STATTRAK}_c") },
                { "accessory": "name_tag", "reason": "missing_mount" }
            ])
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn charm_mounts_select_each_body_independently() {
    let attachments = [
        mount("keychain", 0, [1.0, 2.0, 3.0]),
        mount("keychain_legacy", 1, [-1.0, -2.0, -3.0]),
    ];
    let poses = [Motion::IDENTITY; 2];
    let (modern, modern_bone) = mounted(&attachments, &poses, "keychain", false).unwrap();
    let (legacy, legacy_bone) = mounted(&attachments, &poses, "keychain", true).unwrap();
    assert_ne!(modern.translation, legacy.translation);
    assert_eq!([modern_bone, legacy_bone], [0, 1]);
    assert!(mounted(&attachments[1..], &poses, "keychain", false).is_none());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn fallen_charm_stays_on_the_legacy_ak_handguard() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(PathBuf::from(root)).expect("installation");
    native_actors::with_source(&store, |source| {
        let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
        let model = read_model(source, path)?;
        let bytes = source.read(path)?;
        let meshes = native_actors::weapon_body(&model, Some(true));
        let mut weapon = assemble(source, &model, &meshes, false, 128, &Unpainted)?;
        weapon.attachments =
            selected_attachments(&Resource::parse(&bytes)?, &meshes, &weapon.bones)?;
        let parent = weapon
            .attachments
            .iter()
            .find(|a| a.name == "keychain_legacy")
            .unwrap()
            .bone_index;
        let body_vertices = weapon.positions.len();
        let anchor = FALLEN_CHARM.map(f32::from_bits);
        let diagnostics = assemble_weapon_accessories(
            source,
            &model,
            true,
            &Accessories {
                stattrak: false,
                name_tag: false,
                charm: Some(crate::CharmSpec {
                    id: 10,
                    sticker_id: None,
                    seed: 0,
                    anchor: Some(anchor),
                }),
            },
            128,
            &mut weapon,
        )?;
        assert_eq!(diagnostics, [] as [AccessoryDiagnostic; 0]);
        let distance = |a: [f32; 3], b: [f32; 3]| {
            a.into_iter()
                .zip(b)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f32>()
                .sqrt()
        };
        let closest = |points: &[[f32; 3]]| {
            points
                .iter()
                .map(|&p| distance(p, anchor))
                .fold(f32::INFINITY, f32::min)
        };
        let handguard_distance = closest(&weapon.positions[..body_vertices]);
        assert!(handguard_distance < 0.05);
        let attachment_distance = closest(&weapon.positions[body_vertices..]);
        assert!(attachment_distance < 0.15);
        let charm = &weapon.positions[body_vertices..];
        #[allow(clippy::cast_precision_loss, reason = "bounded vertex count")]
        let centre_z = charm.iter().map(|p| p[2]).sum::<f32>() / charm.len() as f32;
        assert!(centre_z < anchor[2] - 0.5, "charm hangs below the ring");
        let root = weapon
            .attachments
            .iter()
            .find(|a| a.name == CHARM_SWING)
            .unwrap()
            .bone_index;
        assert_eq!(weapon.bones[root].parent, Some(parent));
        assert!(
            weapon.joints[body_vertices..]
                .iter()
                .all(|j| usize::from(j[0]) == root)
        );
        let binds = weapon
            .bones
            .iter()
            .map(|bone| bone.bind)
            .collect::<Vec<_>>();
        let transforms = world(weapon.bones.iter().map(|bone| bone.parent), &binds);
        assert!(distance(transforms[root].translation, anchor) < 0.0001);
        Ok(())
    })
    .expect("FalleN charm on the AK handguard");
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn assembles_real_weapon_attachments() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(PathBuf::from(root)).expect("installation");
    native_actors::with_source(&store, |source| {
        let path = "weapons/models/ak47/weapon_rif_ak47.vmdl";
        let bytes = source.read(path)?;
        let model = read_model(source, path)?;
        let binds = model
            .skeleton
            .iter()
            .map(|bone| bone.bind)
            .collect::<Vec<_>>();
        let transforms = world(model.skeleton.iter().map(|bone| bone.parent), &binds);
        let resource = Resource::parse(&bytes)?;
        let legacy = native_actors::weapon_body(&model, Some(true));
        let modern = native_actors::weapon_body(&model, Some(false));
        let legacy_mounts = selected_attachments(&resource, &legacy, &model.skeleton)?;
        let modern_mounts = selected_attachments(&resource, &modern, &model.skeleton)?;
        assert_ne!(
            mounted(&legacy_mounts, &transforms, "keychain", true)
                .unwrap()
                .0
                .translation,
            mounted(&modern_mounts, &transforms, "keychain", false)
                .unwrap()
                .0
                .translation,
            "legacy and modern handguards have separate authored mounts"
        );
        for (stattrak, nametag, charm, label) in [
            (true, false, None, "StatTrak"),
            (false, true, None, "name tag"),
            (
                false,
                false,
                Some(crate::CharmSpec {
                    id: 24,
                    sticker_id: None,
                    seed: 0,
                    anchor: Some([4.0, 0.5, 1.5]),
                }),
                "charm 24",
            ),
        ] {
            let mut weapon = assemble(source, &model, &modern, true, WEAPON_EDGE, &Unpainted)?;
            weapon.attachments = selected_attachments(&resource, &modern, &weapon.bones)?;
            let base = weapon.triangles.len();
            let diagnostics = assemble_weapon_accessories(
                source,
                &model,
                false,
                &Accessories {
                    stattrak,
                    name_tag: nametag,
                    charm,
                },
                WEAPON_EDGE,
                &mut weapon,
            )?;
            assert_eq!(diagnostics, [] as [AccessoryDiagnostic; 0]);
            let additional = weapon.triangles.len() - base;
            assert!(additional > 0, "{label} had no triangles");
            let expected = match label {
                "StatTrak" => Some(NativeWeaponLabel::StatTrak),
                "name tag" => Some(NativeWeaponLabel::NameTag),
                _ => None,
            };
            if let Some(expected) = expected {
                assert!(
                    weapon
                        .materials
                        .iter()
                        .any(|material| material.label == Some(expected)
                            && material.albedo.is_some())
                );
            }
        }
        Ok(())
    })
    .expect("weapon accessories");
}
