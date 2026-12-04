//! Player assets of a real installation, measured and checked against the
//! research decoder.
//!
//! `VIBE_CS2_INSTALL=<install root> cargo test --release -p
//! vibe-cs-source-assets player_assets::real_install -- --ignored --nocapture`
//!
//! `VIBE_PLAYER_OUT=<directory>` also writes the kit, the SAS and Phoenix
//! agents and the AK-47 there.
use std::{collections::BTreeSet, path::PathBuf, time::Instant};

use super::{
    items::package_deltas,
    kit::clip_name,
    nm,
    tests::{KitView, ModelView, angle, distance, matrix, multiply, off_identity, transform},
    *,
};
use crate::{
    Cs2AssetStore,
    map_render::pose::Motion,
    player_assets::format::{Motion as Stance, PoseClass},
};

/// Every weapon item the three IEM Cologne 2026 final demos show held.
const DEMO_WEAPONS: [u16; 31] = [
    1, 2, 3, 4, 7, 8, 9, 10, 13, 16, 17, 23, 30, 31, 33, 34, 36, 43, 44, 45, 46, 47, 48, 49, 60,
    61, 507, 508, 515, 42, 59,
];
const SAS: u16 = 5037;
const PHOENIX: u16 = 5036;
const AK: u16 = 7;

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn authored_skin_scattering_and_anisotropic_gloss() {
    let store = install();
    for (character, glove) in [
        (PHOENIX, (5034, 10033, 208, 0.38)),
        (SAS, (5034, 10033, 260, 0.20)),
    ] {
        let bytes = store
            .build_first_person_agent(character, Some(glove))
            .expect("installed arms");
        let (arms, binary) = parse_model(&bytes, false).expect("first-person arms");
        let skin = arms
            .materials
            .iter()
            .find_map(|m| m.surface.skin_scattering)
            .expect("SSS on bare arms");
        let mask = &arms.textures[skin.mask].mips[0];
        let falloff = &arms.textures[skin.diffuse_falloff].mips[0];
        assert_eq!([falloff.width, falloff.height], [512, 512]);
        let rgba = &binary[falloff.offset..falloff.offset + falloff.length];
        assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[0] > p[2]));
        assert!(
            arms.materials
                .iter()
                .any(|m| m.surface.skin_scattering.is_none())
        );
        println!(
            "agent {character}: SSS mask {}×{}, falloff 512×512",
            mask.width, mask.height
        );
        write(&format!("actor_{character}_firstperson.vskm"), &bytes);
    }
    let bytes = build_agent_appearance(&store, SAS, None, None).expect("installed SAS");
    let (sas, _) = parse_model(&bytes, false).expect("SAS model");
    let gloss = sas
        .materials
        .iter()
        .find_map(|m| m.surface.anisotropic_gloss)
        .expect("authored SAS gloss");
    let mip = &sas.textures[gloss].mips[0];
    println!(
        "SAS RG anisotropic gloss: {}×{} ({:?})",
        mip.width, mip.height, sas.textures[gloss].encoding
    );
    write("ctm_sas_anisotropic.vskm", &bytes);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn fallen_fire_serpent_first_person_appearance() {
    let store = install();
    let stickers = [
        [7294, 0, 3_188_486_988, 1_037_723_512, 0, 3_242_196_992, 0],
        [8261, 3, 1_047_686_024, 1_015_807_328, 0, 3_225_419_776, 0],
        [9654, 2, 1_042_716_654, 1_014_425_120, 0, 0, 1_060_991_140],
        [9658, 3, 1_043_149_394, 1_010_747_424, 0, 0, 0],
        [
            7595,
            3,
            1_039_489_928,
            1_021_232_256,
            0,
            1_106_247_680,
            1_054_615_798,
        ],
    ];
    let anchor = [1_092_993_635, 1_054_731_433, 1_081_021_402].map(f32::from_bits);
    let paint = Some((180, 572, 0.117_184_475));
    let bytes = store
        .build_first_person_weapon(
            AK,
            paint,
            stickers.map(Some),
            false,
            true,
            Some((10, Some(anchor))),
        )
        .expect("FalleN's Fire Serpent");
    let (decorated, binary) = parse_model(&bytes, true).expect("decorated AK");
    assert_eq!(decorated.role, ModelRole::FirstPerson);
    assert!(
        decorated
            .materials
            .iter()
            .any(|m| m.label == Some(format::Label::NameTag))
    );
    let clean = store
        .build_first_person_weapon(AK, paint, [None; 5], false, true, None)
        .expect("base Fire Serpent");
    let (base, base_binary) = parse_model(&clean, true).expect("base AK");
    assert!(decorated.vertex_count > base.vertex_count);
    let view = ModelView::new(&bytes, true);
    let vertices = view.floats(decorated.positions, decorated.vertex_count * 3);
    let vertices = vertices.as_chunks::<3>().0;
    let nearest = |start: usize, end: usize| {
        (start..end)
            .map(|index| (distance(vertices[index], anchor), index))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap()
    };
    let handguard = nearest(0, base.vertex_count);
    let ring = nearest(base.vertex_count, decorated.vertex_count);
    assert!(handguard.0 < 0.05 && ring.0 < 0.15);
    println!(
        "FalleN Fire Serpent: closest handguard vertex {} at {:.4} in; ring vertex {} at {:.4} in",
        handguard.1, handguard.0, ring.1, ring.0
    );
    let base_colour = base.materials[base.draws[0].material].texture.unwrap();
    let decorated_colour = decorated.materials[decorated.draws[0].material]
        .texture
        .unwrap();
    assert_ne!(
        format::ModelMip::level(&base, base_colour, 0, base_binary),
        format::ModelMip::level(&decorated, decorated_colour, 0, binary),
    );
    write("weapon_7_fallen_FirstPerson.vskm", &bytes);
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn default_grenade_surface_maps() {
    let store = install();
    for item in 43..=48 {
        let bytes = build_weapon(&store, item, None).expect("grenade");
        let (model, _) = parse_model(&bytes, true).expect("valid grenade model");
        let bodies: Vec<_> = model
            .materials
            .iter()
            .filter(|m| m.surface.roughness_metalness.is_some())
            .collect();
        assert_eq!(bodies.len(), 1, "grenade {item}");
        let body = bodies[0].surface;
        assert!(body.normal.is_some() && body.occlusion.is_some());
        assert_eq!(body.metalness_range, [0.0, 1.0]);
        assert!(
            (body.metalness_transition_bias - if item == 43 { 1.332 } else { 1.5 }).abs() < 0.0001
        );
        assert!(!body.normal_roughness_in_blue);
        if item == 46 {
            let glass = model
                .materials
                .iter()
                .find(|m| m.surface.normal_roughness_in_blue)
                .expect("glass");
            assert_eq!(glass.metal, format::Metal::Alpha);
            assert_eq!(glass.alpha, format::Alpha::Opaque);
            let flame = model.materials.iter().find(|m| m.additive).expect("flame");
            assert_eq!(flame.surface, format::SurfaceMaps::default());
        }
        write(&format!("{item}.vskm"), &bytes);
        println!(
            "grenade {item}: {} materials, {} textures, {} bytes",
            model.materials.len(),
            model.textures.len(),
            bytes.len()
        );
    }
}

fn install() -> Cs2AssetStore {
    let root = std::env::var_os("VIBE_CS2_INSTALL").expect("VIBE_CS2_INSTALL");
    Cs2AssetStore::open(PathBuf::from(root)).expect("installation")
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn native_weapon_tracks_and_events() {
    let store = install();
    super::with_source(&store, |source| {
        for (path, rig, names) in [
            (
                "world/rifle/rifle_ak/shoot_ak",
                "ak47",
                &["bolt", "clip", "cliprelease", "trigger"][..],
            ),
            ("world/rifle/rifle_ak/reload_ak", "ak47", &["clip"][..]),
            ("viewmodel/rifle/rifle_ak/reload_ak", "ak47", &["clip"][..]),
            (
                "viewmodel/rifle/rifle_awp/shoot1_awp",
                "awp",
                &["bolt_action"][..],
            ),
            (
                "world/rifle/rifle_nova/shoot_nova",
                "nova",
                &["pump", "shell", "loader"][..],
            ),
            (
                "viewmodel/pistol/pistol_glock18/reload_glock",
                "glock18",
                &["magazine", "slide"][..],
            ),
        ] {
            let clip = nm::Clip::read(&source.read(&format!("animation/anims/{path}.vnmclip"))?)?;
            let rig = format!("animation/skeletons/weapons/{rig}.vnmskel");
            let secondary = clip
                .secondary
                .iter()
                .find(|track| track.skeleton == rig)
                .expect(path);
            let skeleton = nm::Skeleton::read(&source.read(&rig)?)?;
            assert_eq!(secondary.frames[0].len(), skeleton.names.len());
            assert_eq!(secondary.frames.len(), clip.frames.len());
            for name in names {
                assert!(
                    skeleton.bone(name).is_some(),
                    "{path}: {name}, {:?}",
                    skeleton.names
                );
            }
            let moving = match path {
                "world/rifle/rifle_ak/shoot_ak" => "bolt",
                _ => names[0],
            };
            let joint = skeleton.bone(moving).unwrap();
            assert!(
                secondary
                    .frames
                    .iter()
                    .any(|frame| frame[joint] != secondary.frames[0][joint]),
                "{path}: {moving}"
            );
            if path == "viewmodel/rifle/rifle_ak/reload_ak" {
                assert_eq!(clip.frames.len(), 74);
                let event = clip
                    .events
                    .iter()
                    .find(|event| event.name == "WPN_DROP_MAG")
                    .unwrap();
                assert!((event.start - 18.0 / 73.0).abs() < 1e-6);
                assert_eq!(event.strings["m_secondaryID"], "clip");
                assert!(
                    clip.events
                        .iter()
                        .any(|event| event.name == "WPN_RELOAD_ADD_AMMO")
                );
            } else if path == "viewmodel/rifle/rifle_awp/shoot1_awp" {
                assert_eq!(clip.frames.len(), 49);
                let casing = clip
                    .events
                    .iter()
                    .find(|event| {
                        event
                            .strings
                            .get("m_attachmentPoint0")
                            .is_some_and(|value| value == "shell_eject")
                    })
                    .unwrap();
                assert_eq!(casing.start, 0.4375);
                assert!(casing.name.ends_with("weapon_shell_casing_awp.vpcf"));
                assert!(
                    clip.events
                        .iter()
                        .any(|event| event.name.contains("muzzleflash"))
                );
            }
            println!(
                "{path}: {} frames, {} s, additive={}, {} secondary bones, {} events",
                clip.frames.len(),
                clip.duration,
                clip.additive,
                skeleton.names.len(),
                clip.events.len()
            );
        }
        Ok(())
    })
    .unwrap();
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn first_person_agents_and_weapon_surface_maps() {
    let store = install();
    for character in [SAS, PHOENIX] {
        for glove in [None, Some((5030, 10018, 21, 0.15))] {
            let bytes = store
                .build_first_person_agent(character, glove)
                .expect("first-person arms");
            let view = ModelView::new(&bytes, false);
            let model = &view.model;
            assert_eq!(model.role, ModelRole::FirstPerson);
            assert_eq!(model.rig.as_deref(), Some(kit::VIEWMODEL));
            let rig = super::with_source(&store, |source| {
                nm::Skeleton::read(&source.read(kit::VIEWMODEL)?)
            })
            .unwrap();
            let joints = view.bytes(model.joints, model.vertex_count * 4);
            let weights = view.bytes(model.weights, model.vertex_count * 4);
            let weighted = joints
                .iter()
                .zip(weights)
                .filter(|&(_, &weight)| weight > 0)
                .map(|(&joint, _)| usize::from(joint))
                .collect::<BTreeSet<_>>();
            let extra = weighted
                .iter()
                .filter_map(|&bone| {
                    let name = &model.skeleton.bones[bone];
                    rig.bone(name).is_none().then_some(name)
                })
                .collect::<Vec<_>>();
            assert!(extra.iter().all(|name| name.contains("_TWIST")));
            assert!(weighted.len() - extra.len() >= 40);
            if glove.is_some() {
                assert_first_person_surface(&bytes, false, true);
                write(
                    &format!("agent_{character}_firstperson_gloves.vskm"),
                    &bytes,
                );
            }
            println!(
                "agent {character} glove={}: {} bytes, {} vertices, {} attachments, {} weighted bones, {} normal / {} roughness / {} AO materials",
                glove.is_some(),
                bytes.len(),
                model.vertex_count,
                model.attachments.len(),
                weighted.len(),
                model
                    .materials
                    .iter()
                    .filter(|m| m.surface.normal.is_some())
                    .count(),
                model
                    .materials
                    .iter()
                    .filter(|m| m.surface.normal_roughness_in_blue
                        || m.surface.roughness_metalness.is_some())
                    .count(),
                model
                    .materials
                    .iter()
                    .filter(|m| m.surface.occlusion.is_some())
                    .count()
            );
        }
    }
    for (item, paint, role) in [
        (AK, None, ModelRole::ThirdPerson),
        (9, None, ModelRole::ThirdPerson),
        (AK, Some((180, 572, 0.1172)), ModelRole::FirstPerson),
        (9, Some((344, 123, 0.25)), ModelRole::FirstPerson),
    ] {
        let bytes = match role {
            ModelRole::FirstPerson => {
                store.build_first_person_weapon(item, paint, [None; 5], false, false, None)
            }
            ModelRole::ThirdPerson => build_weapon(&store, item, paint),
        }
        .unwrap();
        let view = ModelView::new(&bytes, true);
        let model = &view.model;
        assert_eq!(model.role, role);
        for name in ["muzzle_flash", "shell_eject"] {
            assert!(
                model
                    .attachments
                    .iter()
                    .any(|attachment| attachment.name == name),
                "{item}: {name}"
            );
        }
        let packed = model
            .materials
            .iter()
            .filter_map(|material| {
                let surface = material.surface;
                let index = surface.roughness_metalness?;
                assert!(surface.normal.is_some());
                assert_eq!(surface.occlusion, Some(index));
                let map = &model.textures[index];
                assert_eq!(map.encoding, crate::container::Encoding::Rgba8);
                let limit = if role == ModelRole::FirstPerson {
                    WEAPON_FINISH_EDGE
                } else {
                    WEAPON_EDGE
                };
                assert!(map.mips[0].width.max(map.mips[0].height) <= limit);
                Some(index)
            })
            .collect::<Vec<_>>();
        assert_ne!(packed, [] as [usize; 0]);
        if role == ModelRole::FirstPerson {
            assert_first_person_surface(&bytes, true, item == AK);
        }
        let joint = if item == AK { "clip" } else { "bolt_action" };
        let bone = model
            .skeleton
            .bones
            .iter()
            .position(|name| name == joint)
            .unwrap();
        let vertices = model.vertex_count * 4;
        assert!(
            view.bytes(model.joints, vertices)
                .iter()
                .zip(view.bytes(model.weights, vertices))
                .any(|(&joint, &weight)| usize::from(joint) == bone && weight > 0)
        );
        write(&format!("weapon_{item}_{role:?}.vskm"), &bytes);
        println!(
            "weapon {item} {role:?} paint={paint:?}: {} bytes, {} attachments, {}/{} packed PBR materials",
            bytes.len(),
            model.attachments.len(),
            packed.len(),
            model.materials.len()
        );
    }
}

fn assert_first_person_surface(bytes: &[u8], weapon: bool, full_normal: bool) {
    use super::skins::texture::Image;
    use crate::{container::Encoding, vtex::VtexLevel};

    let (model, binary) = parse_model(bytes, weapon).expect("VSKM v5");
    assert_eq!(&bytes[..8], b"VSKM\x05\0\0\0");
    assert!(bytes.len() < PLAYER_ASSET_MAX_BYTES);
    let edge = |index: usize| {
        let top = &model.textures[index].mips[0];
        top.width.max(top.height)
    };
    let ranges = |index: usize| {
        let texture = &model.textures[index];
        let top = &texture.mips[0];
        let format = match texture.encoding {
            Encoding::Bc1 => 1,
            Encoding::Bc3 => 2,
            Encoding::Bc5 => 21,
            Encoding::Bc7 => 20,
            Encoding::Rgba8 => 4,
            _ => panic!("unexpected player texture encoding {:?}", texture.encoding),
        };
        let image = Image::from_level(VtexLevel {
            format,
            width: top.width,
            height: top.height,
            data: super::format::ModelMip::level(&model, index, 0, binary),
        })
        .unwrap();
        let mut lo = [f32::INFINITY; 4];
        let mut hi = [f32::NEG_INFINITY; 4];
        for y in 0_u16..64 {
            for x in 0_u16..64 {
                let sample =
                    image.nearest((f32::from(x) + 0.5) / 64.0, (f32::from(y) + 0.5) / 64.0);
                for (i, value) in sample.into_iter().enumerate() {
                    lo[i] = lo[i].min(value);
                    hi[i] = hi[i].max(value);
                }
            }
        }
        std::array::from_fn::<_, 4, _>(|i| hi[i] - lo[i])
    };
    let mut detailed = 0;
    let mut high_res = 0;
    for material in &model.materials {
        let (Some(colour), Some(normal), Some(surface)) = (
            material.texture,
            material.surface.normal,
            material.surface.roughness_metalness,
        ) else {
            continue;
        };
        assert_eq!(material.surface.occlusion, Some(surface));
        let [nx, ny, ..] = ranges(normal);
        let [roughness, metalness, ao, cloth] = ranges(surface);
        let normal_detail = nx.max(ny) > 0.05;
        let packed_detail = roughness > 0.05 && ao > 0.05 && (!weapon || metalness > 0.05);
        let expected = if weapon && full_normal {
            WEAPON_FINISH_EDGE
        } else {
            VIEWMODEL_EDGE
        };
        if edge(colour) >= expected
            && edge(surface) >= expected
            && packed_detail
            && (!full_normal || edge(normal) >= expected && normal_detail)
        {
            high_res += 1;
        }
        if normal_detail {
            detailed += 1;
        }
        println!(
            "  colour/normal/RMA edges={}/{}/{}: normal Δ=({nx:.3}, {ny:.3}), roughness Δ={roughness:.3}, metalness Δ={metalness:.3}, AO Δ={ao:.3}, cloth Δ={cloth:.3}",
            edge(colour),
            edge(normal),
            edge(surface)
        );
    }
    assert!(
        detailed > 0 && high_res > 0,
        "viewmodel material has no authored normal, roughness and AO contrast"
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn first_person_weapon_tier_fits_the_asset_limit() {
    let store = install();
    let mut largest = (0, 0);
    for item in DEMO_WEAPONS {
        let bytes = store
            .build_first_person_weapon(item, None, [None; 5], false, false, None)
            .unwrap_or_else(|error| panic!("first-person weapon {item}: {error}"));
        assert!(bytes.len() < PLAYER_ASSET_MAX_BYTES);
        largest = largest.max((bytes.len(), item));
    }
    println!(
        "{} stock viewmodels: largest item {} at {} bytes",
        DEMO_WEAPONS.len(),
        largest.1,
        largest.0
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn third_person_agent_replaces_default_hands_with_painted_gloves() {
    let store = install();
    for character in [PHOENIX, SAS] {
        let default = build_agent_appearance(&store, character, None, None).expect("default agent");
        let bare = build_agent_appearance(&store, character, Some(2), None).expect("masked agent");
        let painted =
            build_agent_appearance(&store, character, Some(2), Some((5030, 10018, 21, 0.15)))
                .expect("third-person Sport Gloves with Superconductor");
        let unpainted = build_agent_appearance(&store, character, Some(2), Some((5030, 0, 0, 0.0)))
            .expect("third-person Sport Gloves without a finish");
        write(
            if character == SAS {
                "ctm_sas.vskm"
            } else {
                "tm_phoenix.vskm"
            },
            &default,
        );
        let (default, _) = parse_model(&default, false).expect("default model");
        let (bare, _) = parse_model(&bare, false).expect("masked model");
        let (painted, painted_bytes) = parse_model(&painted, false).expect("painted model");
        let (unpainted, unpainted_bytes) = parse_model(&unpainted, false).expect("unpainted model");
        assert!(bare.vertex_count < default.vertex_count);
        assert!(painted.vertex_count > bare.vertex_count);
        assert_eq!(painted.skeleton.bones, default.skeleton.bones);
        assert_eq!(painted.vertex_count, unpainted.vertex_count);
        assert_eq!(painted.materials.len(), unpainted.materials.len());
        let changed_colours = painted
            .materials
            .iter()
            .zip(&unpainted.materials)
            .filter(|(paint, base)| {
                let (Some(paint_index), Some(unpainted_index)) = (paint.texture, base.texture)
                else {
                    return false;
                };
                let painted_mip = &painted.textures[paint_index].mips[0];
                let unpainted_mip = &unpainted.textures[unpainted_index].mips[0];
                painted_bytes[painted_mip.offset..painted_mip.offset + painted_mip.length]
                    != unpainted_bytes
                        [unpainted_mip.offset..unpainted_mip.offset + unpainted_mip.length]
            })
            .count();
        assert_eq!(changed_colours, 2, "both glove colours are baked");
    }
}

fn write(name: &str, bytes: &[u8]) {
    if let Some(directory) = std::env::var_os("VIBE_PLAYER_OUT") {
        std::fs::write(PathBuf::from(directory).join(name), bytes).expect("write artifact");
    }
}

#[allow(clippy::cast_precision_loss, reason = "sizes for printing")]
fn kib(bytes: usize) -> f64 {
    bytes as f64 / 1024.0
}

fn timed<T>(label: &str, build: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let output = build();
    println!(
        "{label}: {:.0} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
    output
}

/// Materials that tint, are two-sided, test alpha at another reference than
/// one half, and add their colour.
fn tally(view: &ModelView, counts: &mut [usize; 4]) {
    for material in &view.model.materials {
        let flags = [
            material.tint.iter().any(|value| (value - 1.0).abs() > 1e-6),
            material.two_sided,
            (material.alpha_cutoff - 0.5).abs() > 1e-6,
            material.additive,
        ];
        for (count, flag) in counts.iter_mut().zip(flags) {
            *count += usize::from(flag);
        }
    }
}

/// The worst translation and angle between two poses.
fn apart(a: &[Motion], b: &[Motion]) -> (f32, f32) {
    a.iter().zip(b).fold((0.0, 0.0), |(far, turned), (a, b)| {
        (
            far.max(distance(a.translation, b.translation)),
            turned.max(angle(a.rotation, b.rotation)),
        )
    })
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn builds_the_kit_and_every_delta_adds_up_to_its_twin() {
    let store = install();
    timed("item schema", || store.item_schema().expect("schema"));
    let bytes = timed("player kit", || build_player_kit(&store).expect("kit"));
    println!("player kit: {:.0} KiB", kib(bytes.len()));
    write("player_kit.vpkt", &bytes);
    let view = KitView::new(&bytes);
    let kit = &view.kit;
    assert_eq!(kit.skeletons[1].skeleton.bones.len(), 56);
    let pov = kit
        .action_clips
        .iter()
        .filter(|clip| clip.track.skeleton_id == 1)
        .count();
    let world_actions = kit.action_clips.len() - pov;
    let secondary = kit
        .action_clips
        .iter()
        .map(|clip| clip.track.secondary.len())
        .sum::<usize>();
    let events = kit
        .action_clips
        .iter()
        .map(|clip| clip.track.events.len())
        .sum::<usize>();
    assert!(bytes.len() < 40 * 1024 * 1024);
    println!(
        "VPKT v3: {} bytes, {} rigs, {} world class clips, {world_actions} world actions, {pov} POV actions, {secondary} secondary tracks, {events} action events",
        bytes.len(),
        kit.skeletons.len(),
        kit.clips.len()
    );
    let bindings = |item| {
        &kit.weapons
            .iter()
            .find(|weapon| weapon.item == item)
            .unwrap()
            .viewmodel_actions
    };
    for item in [
        1, 3, 4, 7, 8, 9, 10, 13, 16, 17, 25, 30, 34, 35, 36, 39, 40, 60, 61,
    ] {
        for action in ["idle", "draw", "shoot", "reload"] {
            assert!(bindings(item).contains_key(action), "{item}: {action}");
        }
    }
    for item in [43, 44, 45, 46, 48] {
        for action in [
            "pullpin",
            "throwcharge_high",
            "throwcharge_mid",
            "throwcharge_low",
            "throw_overhand",
            "throw_underhand",
        ] {
            assert!(bindings(item).contains_key(action), "{item}: {action}");
        }
    }
    for item in [41, 42, 59, 507, 515] {
        for action in ["light_hit", "light_miss", "heavy_hit", "heavy_miss"] {
            assert!(bindings(item).contains_key(action), "{item}: {action}");
        }
    }
    assert!(bindings(49).contains_key("plant"));
    for name in [
        "death_chest_b",
        "death_gut_a",
        "death_poses_head",
        "death_poses_crouch_body",
        "jump_additive_start_rifle",
        "jump_additive_land_pistol",
        "flinch_head_rear",
        "flinch_chest_left",
        "flinch_stomach_rear",
        "ladder_facing_fast_rifle",
        "ladder_back_slow_pistol",
        "ladder_facing_crouch_knife",
    ] {
        assert!(
            kit.action_clips
                .iter()
                .any(|clip| clip.name == name && clip.track.skeleton_id == 0),
            "{name}"
        );
    }
    let frames = kit.clips.iter().map(|clip| clip.frames).sum::<usize>();
    println!(
        "{} bones, {} clips of {frames} frames, {} deltas, {} weapons, {} weapon actions",
        kit.skeletons[0].skeleton.bones.len(),
        kit.clips.len(),
        kit.deltas.len(),
        kit.weapons.len(),
        kit.action_clips.len()
    );
    for clip in &kit.clips {
        // How far the last frame lies from the first: zero when a gait's
        // last frame repeats its first.
        let (far, turned) = apart(
            &view.frame(clip.pose, 0),
            &view.frame(clip.pose, clip.frames - 1),
        );
        println!(
            "  {:24} {:3} frames {:.3} s {:5.1} fps speed {:6.1} last-to-first {far:.2} units {turned:.1} degrees",
            clip.name,
            clip.frames,
            clip.duration,
            clip.fps,
            clip.speed.unwrap_or_default(),
        );
    }
    // The research measured the `n` gaits' planted feet at 210, 113 and 88.
    for (gait, expected) in [("run", 210.0), ("walk", 113.0), ("crouch", 88.0)] {
        let speed = view.clip(&format!("{gait}_n_rifle")).speed.expect("speed");
        assert!((speed - expected).abs() < expected * 0.1, "{gait}: {speed}");
    }

    let items = kit
        .weapons
        .iter()
        .map(|weapon| weapon.item)
        .collect::<BTreeSet<_>>();
    for item in DEMO_WEAPONS {
        assert!(items.contains(&item), "item {item} has no pose");
    }
    for weapon in &kit.weapons {
        println!(
            "  {:5} {:32} {:7} {:12} {}",
            weapon.item,
            weapon.name,
            weapon.pose_class.name(),
            weapon.delta.as_deref().unwrap_or("-"),
            weapon.model
        );
    }

    // Class idle plus delta is the shipped non-additive twin, for every delta.
    let package = store.package().expect("package");
    let read = |name: &str| {
        nm::Clip::read(&crate::read_compiled_resource(&[&package], name).expect(name)).expect(name)
    };
    let deltas = package_deltas(&package);
    let mut checked = BTreeSet::new();
    let mut fire_count = 0;
    let mut reload_count = 0;
    for weapon in &kit.weapons {
        let source_folder = weapon
            .delta
            .as_ref()
            .map(|name| deltas[name].stand.rsplit_once('/').unwrap().0);
        let fire = weapon.fire.iter();
        let reload = weapon
            .reload
            .iter()
            .flat_map(|pose| [&pose.stand, &pose.crouch]);
        fire_count += usize::from(weapon.fire.is_some());
        reload_count += usize::from(weapon.reload.is_some());
        for name in fire.chain(reload).filter(|name| checked.insert(*name)) {
            let clip = kit
                .action_clips
                .iter()
                .find(|clip| &clip.name == name)
                .unwrap();
            let clip = &clip.track;
            let path = format!("{}/{name}.vnmclip", source_folder.unwrap());
            let original = read(&path);
            assert_eq!(clip.frames, original.frames.len(), "{path}");
            assert_eq!(
                clip.duration.to_bits(),
                original.duration.to_bits(),
                "{path}"
            );
            assert_eq!(clip.additive, original.additive, "{path}");
            assert_ne!(
                original.frames[0],
                original.frames[original.frames.len() - 2],
                "{path}"
            );
            for (index, pose) in original.frames.iter().enumerate() {
                let (position, angle) = apart(&view.track_frame(clip, index), pose);
                assert!(
                    position < 0.005 && angle < 0.02,
                    "{path} frame {index}: {position}, {angle}"
                );
            }
        }
    }
    assert!(checked.len() >= 103);
    assert!(
        fire_count >= 35 && reload_count >= 34,
        "{fire_count} fires / {reload_count} reloads"
    );
    println!(
        "{fire_count} weapons fire, {reload_count} reload, {} clips match installed frames",
        checked.len()
    );

    let mut worst = (0.0_f32, 0.0_f32);
    for (name, clips) in deltas {
        let delta = view.delta(&name);
        let [stand_twin, crouch_twin] = clips.twins().map(|twin| read(&twin));
        for (stance, own, twin) in [
            (Stance::Idle, delta.stand, stand_twin),
            (Stance::IdleCrouch, delta.crouch, crouch_twin),
        ] {
            let base = view.frame(view.clip(&clip_name(clips.class, stance, None)).pose, 0);
            let posed = nm::add(&base, &view.frame(own, 0));
            let (far, turned) = apart(&posed, &twin.frames[0]);
            assert!(
                far < 0.01 && turned < 0.1,
                "{name} {stance:?}: {far} units, {turned} degrees"
            );
            worst = (worst.0.max(far), worst.1.max(turned));
        }
    }
    println!(
        "deltas against their twins: at most {:.4} units, {:.3} degrees",
        worst.0, worst.1
    );
}

/// Model-space SAS bones posed by frame 0 of `idle_rifle`, from the research
/// decoder (`research/player-assets/scripts/oracle.py` over `pose.py`):
/// translation and rotation.
const ORACLE: [(&str, [f32; 3], [f32; 4]); 7] = [
    (
        "pelvis",
        [-3.7203, 5.3759, 38.6464],
        [0.606_696, 0.338_312, 0.653_099, -0.301_541],
    ),
    (
        "head_0",
        [4.4673, -0.4967, 63.9743],
        [0.553_037, 0.251_647, 0.551_022, -0.572_013],
    ),
    (
        "hand_R",
        [8.0069, -5.3274, 55.8318],
        [-0.064_12, -0.032_104, -0.997_045, 0.027_567],
    ),
    (
        "ankle_L",
        [10.7087, 10.0742, 4.3634],
        [-0.678_729, -0.114_607, 0.250_607, -0.680_726],
    ),
    (
        "wpn",
        [15.1433, -3.9552, 60.3153],
        [-0.006_193, -0.004_868, -0.003_077, -0.999_964],
    ),
    // Not animated: they follow their parents at bind.
    (
        "jiggle_primary",
        [-11.0998, 4.3011, 51.7827],
        [-0.5404, -0.544_725, 0.542_117, -0.342_567],
    ),
    (
        "eyeball_l",
        [8.2229, -0.6652, 64.7852],
        [-0.159_175, -0.161_191, 0.140_199, -0.963_86],
    ),
];

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn agents_bind_and_pose_as_the_research_decoder_does() {
    let store = install();
    let kit = KitView::new(&build_player_kit(&store).expect("kit"));
    for (character, name) in [(SAS, "ctm_sas"), (PHOENIX, "tm_phoenix")] {
        let bytes = timed(name, || {
            build_agent_appearance(&store, character, None, None).expect("agent")
        });
        let view = ModelView::new(&bytes, false);
        let model = &view.model;
        let texture_bytes = model
            .textures
            .iter()
            .flat_map(|texture| &texture.mips)
            .map(|mip| mip.length)
            .sum::<usize>();
        println!(
            "{name}: {:.0} KiB ({:.0} KiB textures), {} vertices, {} triangles, {} bones, {} draws, {} materials",
            kib(bytes.len()),
            kib(texture_bytes),
            model.vertex_count,
            model.indices.count / 3,
            view.bones(),
            model.draws.len(),
            model.materials.len()
        );
        write(&format!("{name}.vskm"), &bytes);
    }

    let sas = ModelView::new(
        &build_agent_appearance(&store, SAS, None, None).expect("SAS"),
        false,
    );
    let idle = kit.frame(kit.clip("idle_rifle").pose, 0);
    let posed = sas.retarget(&kit.kit.skeletons[0].skeleton.bones, &kit.world(&idle));
    for (bone, translation, rotation) in ORACLE {
        let at = sas
            .model
            .skeleton
            .bones
            .iter()
            .position(|own| own == bone)
            .expect(bone);
        let (far, turned) = (
            distance(posed[at].translation, translation),
            angle(posed[at].rotation, rotation),
        );
        assert!(
            far < 0.01 && turned < 0.1,
            "{bone}: {far} units, {turned} degrees"
        );
    }

    // Every agent's inverse binds undo its bind pose.
    let schema = store.item_schema().expect("schema");
    let models = schema
        .items
        .iter()
        .filter(|(_, item)| {
            item.model_player
                .as_deref()
                .is_some_and(|model| model.starts_with("agents/models/"))
        })
        .map(|(&id, item)| (item.model_player.clone().expect("model"), id))
        .collect::<std::collections::BTreeMap<_, _>>();
    let started = Instant::now();
    let mut counts = [0; 4];
    let mut worst = 0.0_f32;
    let mut largest = (0, String::new());
    for (model, character) in &models {
        let bytes = build_agent_appearance(&store, *character, None, None)
            .unwrap_or_else(|error| panic!("{model}: {error}"));
        largest = largest.max((bytes.len(), model.clone()));
        let view = ModelView::new(&bytes, false);
        tally(&view, &mut counts);
        for (placed, inverse) in view.bind_world().into_iter().zip(view.inverse_binds()) {
            let off = off_identity(&multiply(&matrix(placed), &inverse));
            assert!(off < 0.01, "{model}: {off}");
            worst = worst.max(off);
        }
    }
    println!("agent materials tinted, two-sided, other cutoff, additive: {counts:?}");
    println!(
        "{} agents in {:.1} s, world x inverse bind at most {worst:.5} off the identity, largest {} at {:.0} KiB",
        models.len(),
        started.elapsed().as_secs_f64(),
        largest.1,
        kib(largest.0)
    );
}

#[test]
#[ignore = "requires VIBE_CS2_INSTALL pointing at a real CS2 installation"]
fn builds_the_weapons_the_demos_show_and_holds_the_ak() {
    let store = install();
    let kit = KitView::new(&build_player_kit(&store).expect("kit"));
    for item in DEMO_WEAPONS {
        let weapon = kit
            .kit
            .weapons
            .iter()
            .find(|weapon| weapon.item == item)
            .expect("weapon");
        let bytes = timed(&format!("weapon {item} {}", weapon.name), || {
            build_weapon(&store, item, None).expect("weapon")
        });
        let view = ModelView::new(&bytes, true);
        println!(
            "  {:.0} KiB, {} vertices, {} triangles, {} materials",
            kib(bytes.len()),
            view.model.vertex_count,
            view.model.indices.count / 3,
            view.model.materials.len()
        );
    }
    let dual = build_weapon(&store, 2, None).expect("Dual Berettas");
    let (model, binary) = super::format::parse_model(&dual, true).expect("valid Dual Berettas");
    let joints = &binary[model.joints..model.joints + model.vertex_count * 4];
    let weights = &binary[model.weights..model.weights + model.vertex_count * 4];
    for name in ["weapon_l", "weapon_r"] {
        let bone = model
            .skeleton
            .bones
            .iter()
            .position(|entry| entry == name)
            .expect(name);
        assert!(
            joints
                .iter()
                .zip(weights)
                .any(|(&joint, &weight)| usize::from(joint) == bone && weight > 0),
            "{name} has no influenced vertices"
        );
    }
    write("weapon_elite.vskm", &dual);
    // Every weapon of the table builds with either body, and its root bone is
    // bone 0, so that the attachment and the first inverse bind agree.
    let started = Instant::now();
    let mut counts = [0; 4];
    for weapon in &kit.kit.weapons {
        // Kit 1171 asks for the HD body.
        for paint in [None, Some((1171, 0, 0.0))] {
            let bytes = build_weapon(&store, weapon.item, paint)
                .unwrap_or_else(|error| panic!("{} {paint:?}: {error}", weapon.name));
            let view = ModelView::new(&bytes, true);
            tally(&view, &mut counts);
            assert_eq!(
                view.model.attach,
                Some(view.inverse_binds()[0]),
                "{}",
                weapon.name
            );
            assert_eq!(view.model.skeleton.bones[0], "weapon");
        }
    }
    println!("weapon materials tinted, two-sided, other cutoff, additive: {counts:?}");
    println!(
        "{} weapons with both bodies in {:.1} s",
        kit.kit.weapons.len(),
        started.elapsed().as_secs_f64()
    );
    let fire_serpent = timed("AK-47 Fire Serpent (legacy body, bake placeholder)", || {
        build_weapon(&store, AK, Some((180, 572, 0.1172))).expect("painted")
    });
    let inheritance = timed("AK-47 Inheritance (HD body, bake placeholder)", || {
        build_weapon(&store, AK, Some((1171, 134, 0.069))).expect("painted")
    });
    let unskinned = build_weapon(&store, AK, None).expect("AK");
    write("weapon_ak47.vskm", &unskinned);
    // Unskinned and a legacy kit draw the same body; the HD kit another.
    let [legacy, serpent, hd] = [&unskinned, &fire_serpent, &inheritance]
        .map(|bytes| ModelView::new(bytes, true).model.indices.count / 3);
    println!("AK-47 legacy {legacy} triangles, HD {hd}");
    assert!(serpent == legacy && hd > legacy);

    // Held at the `wpn` bone of `idle_rifle` with the AK delta.
    let ak = ModelView::new(&unskinned, true);
    let base = kit.frame(
        kit.clip(&clip_name(PoseClass::Rifle, Stance::Idle, None))
            .pose,
        0,
    );
    let local = nm::add(&base, &kit.frame(kit.delta("ak").stand, 0));
    let world = kit.world(&local);
    let wpn = world[kit.bone("wpn")];
    let weapon_to_player = multiply(&matrix(wpn), &ak.model.attach.expect("attach"));
    let root = ak.bind_world()[0].translation;
    assert!(distance(transform(&weapon_to_player, root), wpn.translation) < 1e-3);
    let positions = ak.floats(ak.model.positions, ak.model.vertex_count * 3);
    let held = positions
        .as_chunks::<3>()
        .0
        .iter()
        .map(|&point| transform(&weapon_to_player, point))
        .collect::<Vec<_>>();
    for (finger, within) in [("finger_index_1_R", 2.0), ("finger_middle_0_L", 3.0)] {
        let at = world[kit.bone(finger)].translation;
        let gap = held
            .iter()
            .map(|&point| distance(point, at))
            .fold(f32::INFINITY, f32::min);
        println!("{finger} lies {gap:.2} units from the AK");
        assert!(gap < within, "{finger}: {gap}");
    }
}
