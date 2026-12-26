//! Synthetic unit tests for in-memory `native_actors` kit assembly, smooth
//! seam-welded normals, mesh group selection, and pose calibration.

use std::collections::BTreeMap;

use super::{
    kit::{ClassClip, KitInput, SKELETON, VIEWMODEL, assemble_kit, clip_name, planted_speed},
    nm,
    skinned::{Assembled, smooth_normals},
    *,
};
use crate::map_render::{
    model::{Mesh, Model},
    pose::{Bone, Motion},
};

#[test]
fn worker_reads_models_by_virtual_path_and_caches_schema_per_store() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static SCHEMAS: AtomicUsize = AtomicUsize::new(0);
    let store = Cs2AssetStore::from_reader(|path| match path {
        crate::cosmetics::ITEMS_GAME_PATH => {
            SCHEMAS.fetch_add(1, Ordering::Relaxed);
            Ok(br#""items_game" {
                "prefabs" {} "paint_kits" {}
                "items" {
                    "7" { "name" "rifle" "model_player" "weapons/models/Rifle.vmdl" }
                    "8" { "name" "agent" "model_player" "agents/models/Agent.vmdl" }
                }
            }"#
            .to_vec())
        }
        "weapons/models/rifle.vmdl_c" | "agents/models/agent.vmdl_c" => {
            Err(SourceAssetError::EntryNotFound(path.to_owned()))
        }
        _ => panic!("unexpected worker request {path}"),
    });
    assert!(matches!(
        store.load_native_weapon(7, None, [None; 5], false, None, None, true, None),
        Err(SourceAssetError::EntryNotFound(path)) if path == "weapons/models/rifle.vmdl_c"
    ));
    assert!(matches!(
        store.load_native_agent(8, None, None, true),
        Err(SourceAssetError::EntryNotFound(path)) if path == "agents/models/agent.vmdl_c"
    ));
    assert_eq!(SCHEMAS.load(Ordering::Relaxed), 1);

    let another =
        Cs2AssetStore::from_reader(|path| Err(SourceAssetError::EntryNotFound(path.to_owned())));
    assert!(matches!(
        another.load_native_agent(8, None, None, true),
        Err(SourceAssetError::EntryNotFound(path)) if path == crate::cosmetics::ITEMS_GAME_PATH
    ));
}

#[test]
fn worker_rejects_unsafe_model_paths_before_reading() {
    let store = Cs2AssetStore::from_reader(|_| panic!("unsafe read"));
    for path in [
        "../secret",
        "/root",
        "materials/../file",
        "C:/Windows",
        r"foo\bar",
    ] {
        assert!(matches!(
            with_source(&store, |source| source.read(path)),
            Err(SourceAssetError::UnsafeVirtualPath { .. })
        ));
    }
}

#[test]
fn agent_twist_uses_the_bone_tokens_and_slave_weight_from_vmdl_text() {
    use crate::Kv3Value::{Object, String as Text};

    let bones = ["hand_r", "arm_lower_R_TWIST"].map(|name| Bone {
        name: name.into(),
        parent: None,
        bind: Motion::IDENTITY,
    });
    let parse = |text: &str| {
        let info = Object(BTreeMap::from([(
            "m_keyValueText".into(),
            Text(text.into()),
        )]));
        let data = Object(BTreeMap::from([("m_modelInfo".into(), info)]));
        twists::constraints(&data, &bones)
    };
    let text = r#"
        BoneConstraintList = [
            { _class = "CPointConstraint" },
            {
                _class = "CTiltTwistConstraint"
                m_slaves = [ { m_nBoneHash = 2861220322 m_flWeight = 0.5 }, ]
                m_targets = [
                    {
                        m_qOffset = [ 0.684638, -0.0025270376, 0.03596654, 0.72799087 ]
                        m_nBoneHash = 3782808388 m_flWeight = 1.0
                    },
                ]
                m_nTargetAxis = 0
                m_nSlaveAxis = 0
            },
        ]"#;
    assert_eq!(
        parse(text).unwrap(),
        [NativeTwistConstraint {
            bone: 1,
            target: 0,
            weight: 0.5,
            offset: [0.684_638, -0.002_527_037_6, 0.035_966_54, 0.727_990_87],
        }]
    );
    assert!(parse(&text.replace("0.684638", "NaN")).is_err());
    assert!(parse(&text.replace("3782808388", "0")).is_err());
}

fn synthetic_world_skeleton() -> nm::Skeleton {
    nm::Skeleton {
        names: vec![
            "pelvis".to_owned(),
            "ball_L".to_owned(),
            "ball_R".to_owned(),
            "weapon_hand_r".to_owned(),
        ],
        parents: vec![None, Some(0), Some(0), Some(0)],
        bind: vec![
            Motion {
                translation: [0.0, 0.0, 36.0],
                ..Motion::IDENTITY
            },
            Motion {
                translation: [0.0, 4.0, -35.5],
                ..Motion::IDENTITY
            },
            Motion {
                translation: [0.0, -4.0, -35.5],
                ..Motion::IDENTITY
            },
            Motion {
                translation: [10.0, -8.0, 12.0],
                ..Motion::IDENTITY
            },
        ],
        secondary_mounts: BTreeMap::from([(
            "animation/skeletons/weapons/ak47.vnmskel".to_owned(),
            "weapon_hand_r".to_owned(),
        )]),
    }
}

fn synthetic_viewmodel_skeleton() -> nm::Skeleton {
    nm::Skeleton {
        names: vec!["camera".to_owned(), "hand_r".to_owned()],
        parents: vec![None, Some(0)],
        bind: vec![Motion::IDENTITY, Motion::IDENTITY],
        secondary_mounts: BTreeMap::new(),
    }
}

fn synthetic_weapon_skeleton() -> nm::Skeleton {
    nm::Skeleton {
        names: vec!["weapon".to_owned(), "magazine".to_owned()],
        parents: vec![None, Some(0)],
        bind: vec![Motion::IDENTITY, Motion::IDENTITY],
        secondary_mounts: BTreeMap::new(),
    }
}

#[test]
fn planted_speed_calibrates_ground_stride_from_foot_motion() {
    let skeleton = synthetic_world_skeleton();
    // 3 frames over 0.2s (dt = 0.1s). ball_L moves -20 units/step in X while z = 0.5 (< 1.8).
    let make_frame = |dx: f32| {
        let mut frame = skeleton.bind.clone();
        frame[1].translation[0] += dx;
        frame[2].translation[2] += 10.0; // right foot in the air
        frame
    };
    let clip = nm::Clip {
        skeleton: SKELETON.to_owned(),
        duration: 0.2,
        additive: false,
        frames: vec![make_frame(0.0), make_frame(-20.0), make_frame(-40.0)],
        secondary: Vec::new(),
        events: Vec::new(),
    };
    let speed = planted_speed(&skeleton, &clip).expect("planted foot speed");
    assert!(
        (speed - 200.0).abs() < 1e-3,
        "expected ~200 u/s, got {speed}"
    );
}

#[test]
fn assembles_in_memory_animation_kit_with_secondary_tracks_deltas_and_events() {
    let world = synthetic_world_skeleton();
    let vm = synthetic_viewmodel_skeleton();
    let wpn_path = "animation/skeletons/weapons/ak47.vnmskel";
    let wpn = synthetic_weapon_skeleton();

    let idle_clip = nm::Clip {
        skeleton: SKELETON.to_owned(),
        duration: 1.0,
        additive: false,
        frames: vec![world.bind.clone(), world.bind.clone()],
        secondary: Vec::new(),
        events: Vec::new(),
    };
    let mut run_frame_1 = world.bind.clone();
    run_frame_1[1].translation[0] -= 25.0;
    let run_clip = nm::Clip {
        skeleton: SKELETON.to_owned(),
        duration: 0.1,
        additive: false,
        frames: vec![world.bind.clone(), run_frame_1],
        secondary: Vec::new(),
        events: Vec::new(),
    };

    let mag_event = NativeClipEvent {
        class: "CNmIDEvent".to_owned(),
        name: "WPN_DROP_MAG".to_owned(),
        start: 0.25,
        duration: 0.0,
        strings: BTreeMap::from([("m_ID".to_owned(), "WPN_DROP_MAG".to_owned())]),
    };
    let reload_clip = nm::Clip {
        skeleton: VIEWMODEL.to_owned(),
        duration: 2.0,
        additive: false,
        frames: vec![vm.bind.clone(); 3],
        secondary: vec![nm::Clip {
            skeleton: wpn_path.to_owned(),
            duration: 2.0,
            additive: false,
            frames: vec![wpn.bind.clone(); 3],
            secondary: Vec::new(),
            events: Vec::new(),
        }],
        events: vec![mag_event.clone()],
    };

    let kit = assemble_kit(KitInput {
        rigs: vec![
            (SKELETON.to_owned(), world.clone()),
            (VIEWMODEL.to_owned(), vm),
            (wpn_path.to_owned(), wpn),
        ],
        clips: vec![
            ClassClip {
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Idle,
                direction: None,
                clip: idle_clip,
            },
            ClassClip {
                class: NativePoseClass::Rifle,
                motion: NativeMotion::Run,
                direction: Some(NativeDirection::N),
                clip: run_clip,
            },
        ],
        deltas: vec![(
            "ak".to_owned(),
            [
                vec![Motion::IDENTITY; world.names.len()],
                vec![Motion::IDENTITY; world.names.len()],
            ],
        )],
        actions: BTreeMap::from([("reload_ak".to_owned(), reload_clip)]),
        weapons: vec![NativeWeaponEntry {
            item: 7,
            name: "weapon_ak47".to_owned(),
            pose_class: NativePoseClass::Rifle,
            delta: Some("ak".to_owned()),
            fire: Some("shoot_ak".to_owned()),
            reload: Some(NativeWeaponReload {
                stand: "reload_ak".to_owned(),
                crouch: "reload_crouch_ak".to_owned(),
            }),
            world_actions: BTreeMap::new(),
            viewmodel_actions: BTreeMap::from([("reload".to_owned(), "reload_ak".to_owned())]),
            model: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
        }],
    })
    .expect("assemble synthetic animation kit");

    assert_eq!(kit.skeletons.len(), 3);
    assert_eq!(
        kit.world_skeleton().unwrap().secondary_mounts.get(&2),
        Some(&3)
    );
    assert_eq!(kit.viewmodel_skeleton().unwrap().path, VIEWMODEL);
    assert_eq!(kit.skeleton_by_path(wpn_path).unwrap().0, 2);

    let run = kit
        .class_clip(
            NativePoseClass::Rifle,
            NativeMotion::Run,
            Some(NativeDirection::N),
        )
        .expect("run_n_rifle");
    assert_eq!(
        run.name,
        clip_name(
            NativePoseClass::Rifle,
            NativeMotion::Run,
            Some(NativeDirection::N)
        )
    );
    assert!((run.speed.unwrap() - 250.0).abs() < 1e-3);

    assert!(kit.delta("ak").is_some());
    let reload = kit.action_clip("reload_ak").expect("reload action");
    assert_eq!(reload.skeleton_id, 1);
    assert_eq!(reload.secondary.len(), 1);
    assert_eq!(reload.secondary[0].skeleton_id, 2);
    assert_eq!(reload.events, vec![mag_event]);
    assert_eq!(kit.weapon_by_item(7).unwrap().name, "weapon_ak47");
    assert_eq!(kit.weapon_by_name("weapon_ak47").unwrap().item, 7);
}

#[test]
fn smooth_normals_weld_split_seam_vertices() {
    // Two triangles sharing an edge along X=0..1, Y=0, with duplicate vertices on the seam.
    // Triangle 0 lies in the XY plane (normal +Z), Triangle 1 lies in the XZ plane (normal -Y).
    let positions = [
        [0.0, 0.0, 0.0], // 0: seam A
        [1.0, 0.0, 0.0], // 1: seam B
        [0.0, 1.0, 0.0], // 2
        [0.0, 0.0, 0.0], // 3: duplicate of seam A
        [0.0, 0.0, 1.0], // 4
        [1.0, 0.0, 0.0], // 5: duplicate of seam B
    ];
    let triangles = [[0, 1, 2], [3, 5, 4]];
    let normals = smooth_normals(&positions, &triangles);
    // Seam duplicates must receive identical welded smooth normals (~45 deg between +Z and -Y).
    assert_eq!(normals[0], normals[3]);
    assert_eq!(normals[1], normals[5]);
    assert!((normals[0][1] + std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
    assert!((normals[0][2] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-4);
}

#[test]
fn weapon_body_selects_legacy_or_hd_mesh_groups() {
    let make_mesh = |index, name: &str, shown, groups| Mesh {
        index,
        name: name.to_owned(),
        shown,
        skinned: false,
        groups: Some(groups),
        bones: Vec::new(),
        draws: Vec::new(),
    };
    let mut model = Model::default();
    model.mesh_groups = vec![
        "0#&body_hd".to_owned(),
        "1#&body_legacy".to_owned(),
        "2#&holster".to_owned(),
    ];
    model.meshes = vec![
        make_mesh(0, "body_hd", true, 1 << 0),
        make_mesh(1, "body_legacy", false, 1 << 1),
        make_mesh(2, "holster", true, 1 << 2),
    ];
    let default_names: Vec<&str> = weapon_body(&model, None)
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(default_names, vec!["body_hd"]);
    let legacy_names: Vec<&str> = weapon_body(&model, Some(true))
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(legacy_names, vec!["body_legacy"]);
    let hd_names: Vec<&str> = weapon_body(&model, Some(false))
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(hd_names, vec!["body_hd"]);
}

#[test]
fn agent_groups_switch_to_hidden_default_gloves_when_custom_gloves_equipped() {
    let mut model = Model::default();
    model.mesh_groups = vec![
        "0#&thirdperson_default".to_owned(),
        "1#&thirdperson_hide_default_gloves".to_owned(),
        "2#&firstperson_default".to_owned(),
        "3#&patch_chest".to_owned(),
    ];
    // With custom glove and a patch bit set, thirdperson_default is cleared and hidden is set.
    let mask = agent_groups(&model, Some((1 << 0) | (1 << 3)), true).unwrap();
    assert_eq!(mask, (1 << 1) | (1 << 3));
    // Passing a first-person mask in third-person remaps to thirdperson_default.
    let remapped = agent_groups(&model, Some(1 << 2), false).unwrap();
    assert_eq!(remapped, 1 << 0);
}

#[test]
fn assembled_into_model_omits_uvs2_when_absent_and_fills_fallback_normals() {
    let mut assembled = Assembled {
        bones: vec![Bone {
            name: "root".to_owned(),
            parent: None,
            bind: Motion::IDENTITY,
        }],
        inverse_binds: vec![[
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]],
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        normals: vec![None, None, None],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        uvs2: vec![[0.0, 0.0]; 3],
        has_uvs2: false,
        joints: vec![[0; 4]; 3],
        weights: vec![[255, 0, 0, 0]; 3],
        triangles: vec![[0, 1, 2]],
        ..Assembled::default()
    };
    let model = assembled.into_model();
    assert_eq!(model.uvs2, Vec::<[f32; 2]>::new());
    assert_eq!(model.indices, vec![0, 1, 2]);
    assert_eq!(model.normals, vec![[0.0, 0.0, 1.0]; 3]);

    assembled = Assembled {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        normals: vec![Some([0.0, 0.0, 1.0]); 3],
        uvs: vec![[0.0, 0.0]; 3],
        uvs2: vec![[0.2, 0.3], [0.4, 0.5], [0.6, 0.7]],
        has_uvs2: true,
        triangles: vec![[0, 1, 2]],
        ..Assembled::default()
    };
    let model_with_uv2 = assembled.into_model();
    assert_eq!(model_with_uv2.uvs2.len(), 3);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_smoke_material_groups_recolor_the_same_held_and_thrown_body() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    for first_person in [false, true] {
        let [default, ct, t] = [None, Some("smoke_ct"), Some("smoke_t")].map(|group| {
            store
                .load_native_weapon(45, None, [None; 5], false, None, None, first_person, group)
                .unwrap()
        });
        let color = |model: &NativeSkinnedModel| {
            let material = &model.materials[model.draws[0].material];
            let mip = &model.textures[material.albedo.unwrap()].mips[0];
            crc32fast::hash(&mip.data)
        };
        assert_ne!(color(&default), color(&ct));
        assert_ne!(color(&default), color(&t));
        assert_ne!(color(&ct), color(&t));
        assert_eq!(ct.positions, t.positions);
        assert_eq!(ct.indices, t.indices);
        assert_eq!(ct.thrown_bones, t.thrown_bones);
        assert_eq!(ct.thrown_bones.is_empty(), first_person);
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn installed_grenade_sequences_scale_the_body_and_hide_released_parts() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    for (item, scale) in [
        (43, 1.5),
        (44, 1.3),
        (45, 1.6),
        (46, 1.0),
        (47, 1.5),
        (48, 1.5),
    ] {
        let model = store
            .load_native_weapon(item, None, [None; 5], false, None, None, false, None)
            .unwrap();
        assert_eq!(model.thrown_bones.len(), model.bones.len(), "item {item}");
        let bone_scale = |name: &str| {
            let index = model
                .bones
                .iter()
                .position(|bone| bone.name == name)
                .unwrap();
            let [x, y, z, _] = model.thrown_bones[index][0];
            (x * x + y * y + z * z).sqrt()
        };
        if item == 46 {
            assert!(bone_scale("lighter") < 0.001);
        } else {
            assert!((bone_scale("weapon_offset") - scale).abs() < 0.001);
            assert!(bone_scale("pin") < 0.001);
            assert!(bone_scale("handle") < 0.001);
        }
    }
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn ragdoll_physics_reads_installed_ct_and_t() {
    let store = Cs2AssetStore::open(std::env::var_os("VIBE_CS2_INSTALL").unwrap()).unwrap();
    let pack = store.load_native_actor_pack().unwrap();
    for (path, physics) in [
        (&pack.ct_agent.model_path, pack.ct_ragdoll_physics.unwrap()),
        (&pack.t_agent.model_path, pack.t_ragdoll_physics.unwrap()),
    ] {
        let from_path = store.load_native_ragdoll_physics(path).unwrap();
        assert_eq!(from_path.as_ref(), Some(&physics));
        let (bodies, joints) = (physics.bodies.len(), physics.joints.len());
        let pairs = physics.disabled_collision_pairs.len();
        assert_eq!((bodies, joints, pairs), (15, 14, 14));
        for required in ["pelvis", "spine_2", "head_0", "arm_upper_l", "leg_lower_r"] {
            assert!(physics.bodies.iter().any(|body| body.bone_name == required));
        }
        let mut capsules = 0;
        for body in &physics.bodies {
            assert!(body.mass.is_finite() && body.mass > 0.0);
            let dynamics = body.dynamics;
            assert!((dynamics.inertia_scale - 7.0).abs() < 1e-5);
            assert!(dynamics.linear_damping.abs() < 1e-5);
            let angular = match body.bone_name.as_str() {
                "head_0" => 3.0,
                "hand_l" | "hand_r" => 1.0,
                _ => 2.0,
            };
            assert!((dynamics.angular_damping - angular).abs() < 1e-5);
            assert!((dynamics.friction - 0.8).abs() < 1e-5);
            assert!((dynamics.restitution - 0.25).abs() < 1e-5);
            for capsule in &body.capsules {
                capsules += 1;
                assert!(capsule.radius.is_finite() && capsule.radius > 0.0);
                let mut axes = capsule.start.into_iter().zip(capsule.end);
                assert!(axes.any(|(a, b)| (a - b).abs() > 1e-5));
            }
        }
        assert!(capsules > 0);
        let valid_range = |[min, max]: [f32; 2]| min.is_finite() && max.is_finite() && min <= max;
        for joint in &physics.joints {
            assert!(joint.twist_limit_rad.is_some_and(valid_range));
            assert!(joint.swing_limit_rad.is_none_or(valid_range));
        }
        let spheres: usize = physics.bodies.iter().map(|body| body.spheres.len()).sum();
        let hulls: usize = physics
            .bodies
            .iter()
            .map(|body| body.hull_points.len())
            .sum();
        println!("{path}: {bodies} bodies, {joints} joints, {pairs} disabled pairs");
        println!("  {capsules} capsules, {spheres} spheres, {hulls} hulls");
    }
    let ak = &pack.weapons["weapon_ak47"];
    let ak_physics = store.load_native_ragdoll_physics(&ak.model_path).unwrap();
    assert!(ak_physics.is_none());
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn real_install_loads_animation_kit_agents_gloves_and_painted_weapons() {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    let store = Cs2AssetStore::open(root).expect("open CS2 install");

    // 1. Full Animgraph2 animation kit
    let kit = store
        .load_native_animation_kit()
        .expect("load_native_animation_kit");
    assert_eq!(kit.world_skeleton().unwrap().path, SKELETON);
    assert_eq!(kit.viewmodel_skeleton().unwrap().path, VIEWMODEL);
    assert!(kit.skeletons.len() > 2, "expected weapon rigs");
    for class in NativePoseClass::ALL {
        assert!(kit.class_clip(class, NativeMotion::Idle, None).is_some());
        assert!(
            kit.class_clip(class, NativeMotion::IdleCrouch, None)
                .is_some()
        );
        for gait in NativeMotion::GAITS {
            for dir in NativeDirection::ALL {
                let clip = kit
                    .class_clip(class, gait, Some(dir))
                    .unwrap_or_else(|| panic!("missing {class:?} {gait:?} {dir:?}"));
                assert!(
                    clip.speed.is_some_and(|s| s > 0.0),
                    "expected calibrated planted speed for {}",
                    clip.name
                );
            }
        }
    }
    let ak = kit.weapon_by_item(7).expect("AK-47 in weapon table");
    assert_eq!(ak.pose_class, NativePoseClass::Rifle);
    assert_eq!(ak.delta.as_deref(), Some("ak"));
    assert!(kit.delta("ak").is_some());
    assert!(
        ak.fire
            .as_deref()
            .is_some_and(|f| kit.action_clip(f).is_some())
    );
    assert!(ak.reload.is_some());
    assert!(!ak.viewmodel_actions.is_empty());
    for (item, branch, name) in [
        (45, "throw_underhand", "throw_underhand_grenade"),
        (507, "draw", "draw_karambit"),
        (515, "draw2", "draw2_butterfly"),
    ] {
        let weapon = kit.weapon_by_item(item).unwrap();
        assert_eq!(weapon.world_actions[branch], name);
        let clip = kit.action_clip(name).unwrap();
        assert_eq!(clip.skeleton_id, 0);
        assert!(!clip.additive);
    }
    assert!(
        kit.action_clips
            .values()
            .any(|track| !track.events.is_empty()),
        "expected clip events on action tracks"
    );

    // 2. Third-person agent with custom gloves & 4-layer glove paint + first-person 1024px arms
    let schema = store.item_schema().expect("schema");
    let glove_item = schema
        .items
        .iter()
        .find_map(|(&id, item)| {
            item.model_player
                .as_deref()
                .is_some_and(|p| p.starts_with("agents/models/shared/arms/glove_sporty"))
                .then_some(id)
        })
        .expect("sporty glove item");
    let glove_kit = schema
        .paint_kits
        .iter()
        .find_map(|(&id, kit)| (kit.name == "sporty_purple").then_some(id))
        .unwrap_or(10037);
    let glove_spec = crate::GloveSpec {
        item_def: glove_item,
        paint: crate::PaintSpec {
            kit: glove_kit,
            seed: 123,
            wear: 0.12,
        },
    };
    let tp_agent = store
        .load_native_agent(5037, None, Some(glove_spec), false)
        .expect("third-person agent with custom gloves");
    assert_eq!(tp_agent.role, NativeModelRole::ThirdPerson);
    assert_eq!(tp_agent.rig.as_deref(), Some(SKELETON));
    assert!(tp_agent.indices.len() >= 3);

    let fp_arms = store
        .load_native_agent(5037, None, Some(glove_spec), true)
        .expect("first-person 1024px arms with custom gloves");
    assert_eq!(fp_arms.role, NativeModelRole::FirstPerson);
    assert_eq!(fp_arms.rig.as_deref(), Some(VIEWMODEL));
    assert_eq!(fp_arms.twist_constraints, tp_agent.twist_constraints);
    for (bone, target, weight) in [
        ("arm_lower_L_TWIST", "hand_L", 0.5),
        ("arm_lower_L_TWIST1", "hand_L", 1.),
        ("arm_lower_R_TWIST", "hand_R", 0.5),
        ("arm_lower_R_TWIST1", "hand_R", 1.),
        ("arm_upper_R_TWIST", "arm_upper_R", -1.),
    ] {
        let driver = fp_arms
            .twist_constraints
            .iter()
            .find(|c| fp_arms.bones[c.bone].name == bone)
            .expect("procedural arm twist");
        assert_eq!(fp_arms.bones[driver.target].name, target);
        assert!((driver.weight - weight).abs() < f32::EPSILON);
    }
    assert!(
        fp_arms
            .textures
            .iter()
            .any(|t| t.mips.first().is_some_and(|m| m.width == 1024))
    );

    // 3. First-person painted weapon with stickers, StatTrak, NameTag, Charm, and MDAT attachments
    let ak_model = store
        .load_native_weapon(
            7,
            Some(crate::PaintSpec {
                kit: 180,
                seed: 572,
                wear: 0.12,
            }),
            [None; 5],
            true,
            Some(crate::NametagText::new("vibe")),
            Some(crate::CharmSpec {
                id: 10,
                sticker_id: None,
                seed: 0,
                anchor: None,
            }),
            true,
            None,
        )
        .expect("painted AK-47 with accessories");
    assert_eq!(ak_model.role, NativeModelRole::FirstPerson);
    assert!(ak_model.rig.is_some());
    assert!(
        ak_model
            .attachments
            .iter()
            .any(|a| a.name == "muzzle_flash")
    );
    assert!(
        ak_model
            .attachments
            .iter()
            .any(|a| a.name == decorations::CHARM_SWING)
    );
    assert!(
        ak_model
            .materials
            .iter()
            .any(|m| m.label == Some(NativeWeaponLabel::StatTrak))
    );
    assert!(
        ak_model
            .materials
            .iter()
            .any(|m| m.label == Some(NativeWeaponLabel::NameTag))
    );
    assert!(
        ak_model
            .materials
            .iter()
            .any(|m| m.roughness_metalness.is_some())
    );
}
