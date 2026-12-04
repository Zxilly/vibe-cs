//! Synthetic artifacts built in code: no game bytes are involved.
//!
//! `VIBE_WRITE_FIXTURE=1 cargo test -p vibe-cs-source-assets player_fixtures`
//! rewrites the shared fixtures after a deliberate change of the format.
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};

use super::{
    format::{
        Alpha, Direction, KIT, Kit, MODEL, Material, Metal, Motion as Stance, Pose, PoseClass,
        Reload, SkinnedModel, Weapon, parse_kit, parse_model,
    },
    kit::{self, ClassClip, KitInput},
    nm,
    skinned::{self, Assembled, baked_levels, column_major},
    skins::PaintBake,
    *,
};
use crate::{
    VtexMip,
    container::Encoding,
    map_render::pose::{Bone, Motion, product, world},
};

/// A kit read the way a consumer reads it.
pub(super) struct KitView {
    pub(super) kit: Kit,
    binary: Vec<u8>,
}

/// A skinned model read the way a consumer reads it.
pub(super) struct ModelView {
    pub(super) model: SkinnedModel,
    binary: Vec<u8>,
}

fn floats(binary: &[u8], offset: usize, count: usize) -> Vec<f32> {
    binary[offset..offset + count * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect()
}

fn pose_frame(binary: &[u8], pose: Pose, frame: usize, bones: usize) -> Vec<Motion> {
    let translations = floats(binary, pose.translations + frame * bones * 12, bones * 3);
    let rotations = floats(binary, pose.rotations + frame * bones * 16, bones * 4);
    let scales = floats(binary, pose.scales + frame * bones * 4, bones);
    (0..bones)
        .map(|bone| Motion {
            translation: std::array::from_fn(|axis| translations[bone * 3 + axis]),
            rotation: std::array::from_fn(|axis| rotations[bone * 4 + axis]),
            scale: scales[bone],
        })
        .collect()
}

fn parents(parents: &[i32]) -> Vec<Option<usize>> {
    parents
        .iter()
        .map(|&parent| usize::try_from(parent).ok())
        .collect()
}

impl KitView {
    pub(super) fn new(bytes: &[u8]) -> Self {
        let (kit, binary) = parse_kit(bytes).expect("valid kit");
        Self {
            kit,
            binary: binary.to_vec(),
        }
    }

    pub(super) fn parents(&self) -> Vec<Option<usize>> {
        parents(&self.kit.skeletons[0].skeleton.parents)
    }

    pub(super) fn bone(&self, name: &str) -> usize {
        self.kit.skeletons[0]
            .skeleton
            .bones
            .iter()
            .position(|own| own == name)
            .expect(name)
    }

    pub(super) fn frame(&self, pose: Pose, frame: usize) -> Vec<Motion> {
        pose_frame(
            &self.binary,
            pose,
            frame,
            self.kit.skeletons[0].skeleton.bones.len(),
        )
    }

    pub(super) fn track_frame(
        &self,
        track: &super::format::PoseTrack,
        frame: usize,
    ) -> Vec<Motion> {
        let bones = self.kit.skeletons[track.skeleton_id].skeleton.bones.len();
        let mut result = vec![Motion::IDENTITY; bones];
        track
            .pose
            .channels(
                &self.binary,
                track.frames,
                bones,
                |bone, component, min, range, samples| {
                    let value = if samples.is_empty() {
                        min
                    } else {
                        let at = frame * 2;
                        let quantized = u16::from_le_bytes([samples[at], samples[at + 1]]);
                        min + (f32::from(quantized) / f32::from(u16::MAX)) * range
                    };
                    match component {
                        0..=2 => result[bone].translation[component] = value,
                        3..=6 => result[bone].rotation[component - 3] = value,
                        _ => result[bone].scale = value,
                    }
                },
            )
            .expect("valid packed pose");
        result
    }

    pub(super) fn clip(&self, name: &str) -> &super::format::Clip {
        self.kit
            .clips
            .iter()
            .find(|clip| clip.name == name)
            .expect(name)
    }

    pub(super) fn delta(&self, name: &str) -> &super::format::Delta {
        self.kit
            .deltas
            .iter()
            .find(|delta| delta.name == name)
            .expect(name)
    }

    /// Model-space transforms of the animation skeleton.
    pub(super) fn world(&self, local: &[Motion]) -> Vec<Motion> {
        world(self.parents(), local)
    }
}

impl ModelView {
    pub(super) fn new(bytes: &[u8], weapon: bool) -> Self {
        let (model, binary) = parse_model(bytes, weapon).expect("valid model");
        Self {
            model,
            binary: binary.to_vec(),
        }
    }

    pub(super) fn bones(&self) -> usize {
        self.model.skeleton.bones.len()
    }

    pub(super) fn floats(&self, offset: usize, count: usize) -> Vec<f32> {
        floats(&self.binary, offset, count)
    }

    pub(super) fn bytes(&self, offset: usize, count: usize) -> &[u8] {
        &self.binary[offset..offset + count]
    }

    pub(super) fn bind(&self) -> Vec<Motion> {
        pose_frame(&self.binary, self.model.skeleton.bind, 0, self.bones())
    }

    pub(super) fn bind_world(&self) -> Vec<Motion> {
        world(parents(&self.model.skeleton.parents), &self.bind())
    }

    pub(super) fn inverse_binds(&self) -> Vec<[f32; 16]> {
        self.floats(self.model.inverse_binds, self.bones() * 16)
            .as_chunks::<16>()
            .0
            .to_vec()
    }

    /// Model bones posed by an animation skeleton's model-space transforms:
    /// by name, else following the parent at bind.
    pub(super) fn retarget(&self, names: &[String], source: &[Motion]) -> Vec<Motion> {
        let bind = self.bind();
        let parents = parents(&self.model.skeleton.parents);
        let mut out: Vec<Motion> = Vec::with_capacity(bind.len());
        for (bone, name) in self.model.skeleton.bones.iter().enumerate() {
            let placed = match names.iter().position(|own| own.eq_ignore_ascii_case(name)) {
                Some(at) => source[at],
                None => match parents[bone] {
                    Some(parent) => out[parent].after(bind[bone]),
                    None => bind[bone],
                },
            };
            out.push(placed);
        }
        out
    }
}

pub(super) fn matrix(motion: Motion) -> [f32; 16] {
    column_major(motion.rows())
}

pub(super) fn multiply(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|at| {
        let (column, row) = (at / 4, at % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}

pub(super) fn transform(m: &[f32; 16], [x, y, z]: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|row| m[row] * x + m[4 + row] * y + m[8 + row] * z + m[12 + row])
}

/// Furthest an entry lies from the identity matrix.
pub(super) fn off_identity(m: &[f32; 16]) -> f32 {
    m.iter()
        .enumerate()
        .map(|(at, value)| (value - if at % 5 == 0 { 1.0 } else { 0.0 }).abs())
        .fold(0.0, f32::max)
}

/// Degrees between two rotations, from the chord between them, which unlike
/// their dot product stays precise for small angles.
pub(super) fn angle(a: [f32; 4], b: [f32; 4]) -> f32 {
    let chord = |sign: f32| {
        a.iter()
            .zip(&b)
            .map(|(x, y)| (x - sign * y).powi(2))
            .sum::<f32>()
            .sqrt()
    };
    let chord = chord(1.0).min(chord(-1.0)).min(2.0);
    4.0 * (chord / 2.0).asin().to_degrees()
}

pub(super) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter()
        .zip(&b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f32>()
        .sqrt()
}

// --- synthetic artifacts -----------------------------------------------------

const TURN: [f32; 4] = [
    0.0,
    0.0,
    std::f32::consts::FRAC_1_SQRT_2,
    std::f32::consts::FRAC_1_SQRT_2,
];

fn motion(translation: [f32; 3], rotation: [f32; 4]) -> Motion {
    Motion {
        rotation,
        translation,
        scale: 1.0,
    }
}

fn synthetic_skeleton() -> nm::Skeleton {
    nm::Skeleton {
        names: ["root_motion", "pelvis", "ball_L", "ball_R", "wpn"]
            .map(str::to_owned)
            .to_vec(),
        parents: vec![None, Some(0), Some(1), Some(1), Some(1)],
        secondary_mounts: BTreeMap::default(),
        bind: vec![
            Motion::IDENTITY,
            motion([0.0, 0.0, 40.0], [0.0, 0.0, 0.0, 1.0]),
            motion([0.0, 4.0, -40.0], [0.0, 0.0, 0.0, 1.0]),
            motion([0.0, -4.0, -40.0], [0.0, 0.0, 0.0, 1.0]),
            motion([10.0, 0.0, 15.0], TURN),
        ],
    }
}

/// A clip whose feet slide back 2 units a frame at 30 frames per second.
fn synthetic_clip(skeleton: &nm::Skeleton, frames: usize, crouch: f32) -> nm::Clip {
    nm::Clip {
        skeleton: kit::SKELETON.to_owned(),
        #[allow(clippy::cast_precision_loss, reason = "a frame count")]
        duration: (frames - 1) as f32 / 30.0,
        additive: false,
        secondary: Vec::new(),
        events: Vec::new(),
        frames: (0..frames)
            .map(|frame| {
                let mut pose = skeleton.bind.clone();
                pose[1].translation[2] -= crouch;
                pose[2].translation[2] += crouch;
                pose[3].translation[2] += crouch;
                #[allow(clippy::cast_precision_loss, reason = "a frame index")]
                let back = -2.0 * frame as f32;
                pose[2].translation[0] = back;
                pose[3].translation[0] = back;
                pose
            })
            .collect(),
    }
}

fn synthetic_kit() -> Vec<u8> {
    let skeleton = synthetic_skeleton();
    let weapon_rig = "animation/skeletons/weapons/ak47.vnmskel";
    let pov_reload_name = "animation/anims/viewmodel/rifle/rifle_ak/reload_ak.vnmclip";
    let weapon_skeleton = nm::Skeleton {
        names: ["weapon", "bolt", "clip"].map(str::to_owned).to_vec(),
        parents: vec![None, Some(0), Some(0)],
        bind: vec![Motion::IDENTITY; 3],
        secondary_mounts: BTreeMap::default(),
    };
    let mut clips = Vec::new();
    for class in PoseClass::ALL {
        clips.push(ClassClip {
            class,
            motion: Stance::Idle,
            direction: None,
            clip: synthetic_clip(&skeleton, 1, 0.0),
        });
        clips.push(ClassClip {
            class,
            motion: Stance::IdleCrouch,
            direction: None,
            clip: synthetic_clip(&skeleton, 1, 12.0),
        });
    }
    clips.push(ClassClip {
        class: PoseClass::Rifle,
        motion: Stance::Run,
        direction: Some(Direction::N),
        clip: synthetic_clip(&skeleton, 4, 0.0),
    });
    let mut stand = vec![
        Motion {
            scale: 0.0,
            ..Motion::IDENTITY
        };
        5
    ];
    stand[4].translation = [1.0, 0.0, 0.5];
    let mut crouch = stand.clone();
    crouch[4].rotation = TURN;
    let fire = nm::Clip {
        skeleton: kit::SKELETON.to_owned(),
        duration: 0.25,
        additive: true,
        secondary: Vec::new(),
        events: Vec::new(),
        frames: vec![
            vec![
                Motion {
                    scale: 0.0,
                    ..Motion::IDENTITY
                };
                5
            ],
            stand.clone(),
        ],
    };
    let mut pov_skeleton = skeleton.clone();
    pov_skeleton
        .secondary_mounts
        .insert(weapon_rig.to_owned(), "wpn".to_owned());
    let pov_reload = nm::Clip {
        skeleton: kit::VIEWMODEL.to_owned(),
        duration: 1.0,
        frames: vec![pov_skeleton.bind.clone(); 2],
        additive: false,
        events: vec![nm::ClipEvent {
            class: "CNmIDEvent".to_owned(),
            name: "WPN_DROP_MAG".to_owned(),
            start: 18.0 / 73.0,
            duration: 0.0,
            strings: [("m_secondaryID".to_owned(), "clip".to_owned())].into(),
        }],
        secondary: vec![nm::Clip {
            skeleton: weapon_rig.to_owned(),
            duration: 1.0,
            frames: vec![
                weapon_skeleton.bind.clone(),
                vec![
                    Motion::IDENTITY,
                    Motion::IDENTITY,
                    motion([1.0, -2.0, -3.0], TURN),
                ],
            ],
            additive: false,
            events: Vec::new(),
            secondary: Vec::new(),
        }],
    };
    let actions = [
        ("shoot_ak".to_owned(), fire),
        ("reload_ak".to_owned(), synthetic_clip(&skeleton, 4, 0.0)),
        (
            "reload_crouch_ak".to_owned(),
            synthetic_clip(&skeleton, 4, 12.0),
        ),
        (pov_reload_name.to_owned(), pov_reload),
    ]
    .into_iter()
    .collect();
    kit::encode(KitInput {
        rigs: vec![
            (kit::SKELETON.to_owned(), skeleton),
            (kit::VIEWMODEL.to_owned(), pov_skeleton),
            (weapon_rig.to_owned(), weapon_skeleton),
        ],
        clips,
        deltas: vec![("ak".to_owned(), [stand, crouch])],
        actions,
        weapons: vec![
            Weapon {
                item: 7,
                name: "weapon_ak47".to_owned(),
                pose_class: PoseClass::Rifle,
                delta: Some("ak".to_owned()),
                fire: Some("shoot_ak".to_owned()),
                reload: Some(Reload {
                    stand: "reload_ak".to_owned(),
                    crouch: "reload_crouch_ak".to_owned(),
                }),
                world_actions: BTreeMap::default(),
                viewmodel_actions: [("reload".to_owned(), pov_reload_name.to_owned())].into(),
                model: "weapons/models/ak47/weapon_rif_ak47.vmdl".to_owned(),
            },
            Weapon {
                item: 1,
                name: "weapon_deagle".to_owned(),
                pose_class: PoseClass::Pistol,
                delta: None,
                fire: None,
                reload: None,
                world_actions: BTreeMap::default(),
                viewmodel_actions: BTreeMap::default(),
                model: "weapons/models/deagle/weapon_pist_deagle.vmdl".to_owned(),
            },
        ],
    })
    .expect("kit")
}

/// Two bones and a quad on each: one textured with a BC1 level, one with a
/// baked skin.
fn synthetic_model(weapon: bool) -> Vec<u8> {
    let bones = vec![
        Bone {
            name: "weapon".to_owned(),
            parent: None,
            bind: motion([0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]),
        },
        Bone {
            name: "weapon_offset".to_owned(),
            parent: Some(0),
            bind: motion([2.0, 0.0, 0.0], TURN),
        },
    ];
    let attach = weapon.then(|| skinned::inverse_bind_world(&bones, 0));
    let bind = bones.iter().map(|bone| bone.bind).collect::<Vec<_>>();
    let inverse_binds = world(bones.iter().map(|bone| bone.parent), &bind)
        .iter()
        .map(|placed| placed.inverse().rows())
        .collect();
    let quad = |x: f32| {
        [
            [x, 0.0, 0.0],
            [x + 1.0, 0.0, 0.0],
            [x + 1.0, 1.0, 0.0],
            [x, 1.0, 0.0],
        ]
    };
    let bake = PaintBake {
        edge: 4,
        mips: vec![vec![200; 64], vec![100; 16], vec![50; 4]],
        surface: None,
        normal: None,
    };
    skinned::encode(Assembled {
        role: ModelRole::ThirdPerson,
        model_path: "fixtures/model.vmdl".to_owned(),
        rig: None,
        attachments: if weapon {
            vec![super::format::Attachment {
                name: "muzzle_flash".to_owned(),
                bone_index: 1,
                local_position: [2.0, 0.0, 0.0],
                local_rotation: TURN,
            }]
        } else {
            Vec::new()
        },
        bones,
        inverse_binds,
        positions: [quad(0.0), quad(2.0)].concat(),
        normals: vec![Some([0.0, 0.0, 1.0]); 8],
        uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].repeat(2),
        joints: [
            [[0, 0, 0, 0]; 4],
            [[1, 0, 0, 0], [1, 0, 0, 0], [0, 1, 0, 0], [0, 1, 0, 0]],
        ]
        .concat(),
        weights: [
            [[255, 0, 0, 0]; 4],
            [
                [255, 0, 0, 0],
                [255, 0, 0, 0],
                [128, 127, 0, 0],
                [128, 127, 0, 0],
            ],
        ]
        .concat(),
        triangles: vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]],
        texture_bases: HashMap::default(),
        draws: vec![
            super::format::Draw {
                first: 0,
                count: 6,
                material: 0,
            },
            super::format::Draw {
                first: 6,
                count: 6,
                material: 1,
            },
        ],
        materials: vec![
            Material {
                texture: Some(0),
                surface: super::format::SurfaceMaps {
                    normal: weapon.then_some(0),
                    normal_roughness_in_blue: false,
                    roughness_metalness: weapon.then_some(1),
                    occlusion: weapon.then_some(0),
                    metalness_range: if weapon { [0.0, 1.0] } else { [0.0; 2] },
                    metalness_transition_bias: if weapon { 1.5 } else { 2.0 },
                    ..Default::default()
                },
                tint: [1.0, 0.5, 0.25],
                sheen: None,
                eyes: None,
                distance_contrast: None,
                opacity: None,
                unlit: false,
                alpha: Alpha::Test,
                alpha_cutoff: 0.25,
                additive: false,
                two_sided: true,
                metal: Metal::None,
                label: None,
            },
            Material {
                texture: Some(1),
                surface: super::format::SurfaceMaps::default(),
                tint: [1.0; 3],
                sheen: None,
                eyes: None,
                distance_contrast: None,
                opacity: None,
                unlit: false,
                alpha: Alpha::Opaque,
                alpha_cutoff: 0.5,
                additive: false,
                two_sided: false,
                metal: Metal::Alpha,
                label: None,
            },
        ],
        textures: vec![
            (
                Encoding::Bc1,
                vec![VtexMip {
                    width: 4,
                    height: 4,
                    data: vec![0x1f, 0, 0xe0, 0x07, 0, 0, 0, 0],
                }],
            ),
            (Encoding::Rgba8, baked_levels(bake)),
        ],
        attach,
        sticker_finish_masks: Vec::new(),
    })
    .expect("model")
}

// --- tests --------------------------------------------------------------------

/// Re-seal an edited manifest over the same binary section.
fn resealed<T: serde::Serialize>(
    format: crate::container::Format,
    manifest: &T,
    binary: &[u8],
) -> Vec<u8> {
    format
        .seal(manifest, binary.to_vec(), format.limit)
        .expect("seal")
}

#[test]
fn encodes_and_reads_a_kit() {
    let bytes = synthetic_kit();
    validate_player_kit(&bytes).expect("valid");
    let view = KitView::new(&bytes);
    let kit = &view.kit;
    assert_eq!(kit.skeletons[0].skeleton.parents, [-1, 0, 1, 1, 1]);
    assert_eq!(kit.clips.len(), 7);
    let run = view.clip("run_n_rifle");
    assert_eq!(
        (run.frames, run.direction, run.motion),
        (4, Some(Direction::N), Stance::Run)
    );
    assert!((run.fps - 30.0).abs() < 1e-3, "{}", run.fps);
    // Two units a frame at thirty frames a second.
    assert!((run.speed.expect("speed") - 60.0).abs() < 1e-3);
    let idle = view.clip("idle_crouch_knife");
    assert_eq!((idle.speed, idle.direction, idle.fps), (None, None, 0.0));
    assert_eq!(view.frame(idle.pose, 0)[1].translation, [0.0, 0.0, 28.0]);
    let last = view.frame(run.pose, 3);
    assert_eq!(last[2].translation, [-6.0, 4.0, -40.0]);

    // The delta adds to the class idle.
    let delta = view.delta("ak");
    let base = view.frame(view.clip("idle_rifle").pose, 0);
    let posed = nm::add(&base, &view.frame(delta.crouch, 0));
    assert_eq!(posed[4].translation, [11.0, 0.0, 15.5]);
    assert_eq!(posed[4].rotation, product(TURN, TURN));
    assert_eq!(kit.weapons[1].delta, None);
}

#[test]
fn refuses_a_kit_whose_references_do_not_hold() {
    let bytes = synthetic_kit();
    let (kit, binary) = parse_kit(&bytes).expect("kit");
    let reseal = |edit: &dyn Fn(&mut Kit)| {
        let mut edited: Kit =
            serde_json::from_value(serde_json::to_value(&kit).expect("json")).expect("kit");
        edit(&mut edited);
        resealed(KIT, &edited, binary)
    };
    assert!(validate_player_kit(&reseal(&|_| {})).is_ok());
    let cases: [&dyn Fn(&mut Kit); 6] = [
        &|kit| kit.weapons[0].delta = Some("m4".to_owned()),
        &|kit| kit.clips[0].direction = Some(Direction::N),
        &|kit| kit.clips[6].speed = None,
        &|kit| kit.clips[6].frames = 400,
        &|kit| kit.skeletons[0].skeleton.parents[1] = 3,
        &|kit| kit.clips.retain(|clip| clip.motion != Stance::IdleCrouch),
    ];
    for (case, edit) in cases.iter().enumerate() {
        assert!(validate_player_kit(&reseal(edit)).is_err(), "case {case}");
    }
    let mut damaged = bytes;
    *damaged.last_mut().expect("bytes") ^= 1;
    assert!(validate_player_kit(&damaged).is_err());
}

#[test]
fn encodes_and_reads_a_model() {
    let weapon = synthetic_model(true);
    validate_weapon(&weapon).expect("weapon");
    assert!(validate_agent(&weapon).is_err());
    let agent = synthetic_model(false);
    validate_agent(&agent).expect("agent");
    assert!(validate_weapon(&agent).is_err());

    let view = ModelView::new(&weapon, true);
    let model = &view.model;
    assert_eq!(
        (model.vertex_count, model.indices.width, model.indices.count),
        (8, 2, 12)
    );
    // Flat quads face up.
    let normals = view.floats(model.normals, 24);
    assert!(normals.chunks(3).all(|normal| normal == [0.0, 0.0, 1.0]));
    for (placed, inverse) in view.bind_world().into_iter().zip(view.inverse_binds()) {
        assert!(off_identity(&multiply(&matrix(placed), &inverse)) < 1e-5);
    }
    let attach = model.attach.expect("attach");
    assert_eq!(transform(&attach, [0.0, 0.0, 1.0]), [0.0, 0.0, 0.0]);
    let [plain, painted] = model.materials[..] else {
        panic!("two materials");
    };
    assert_eq!(
        (plain.alpha, plain.metal, painted.metal),
        (Alpha::Test, Metal::None, Metal::Alpha)
    );
    assert_eq!(
        (plain.tint, plain.alpha_cutoff, plain.two_sided),
        ([1.0, 0.5, 0.25], 0.25, true)
    );
    let baked = &model.textures[1];
    assert_eq!(baked.encoding, Encoding::Rgba8);
    let sizes = baked
        .mips
        .iter()
        .map(|mip| (mip.width, mip.length))
        .collect::<Vec<_>>();
    assert_eq!(sizes, [(4, 64), (2, 16), (1, 4)]);
    assert_eq!(view.bytes(baked.mips[2].offset, 4), [50; 4]);
    assert_eq!(view.bytes(model.joints + 24, 8), [0, 1, 0, 0, 0, 1, 0, 0]);
}

#[test]
fn refuses_a_model_whose_references_do_not_hold() {
    let bytes = synthetic_model(true);
    let (model, binary) = parse_model(&bytes, true).expect("model");
    let reseal = |edit: &dyn Fn(&mut SkinnedModel)| {
        let mut edited: SkinnedModel =
            serde_json::from_value(serde_json::to_value(&model).expect("json")).expect("model");
        edit(&mut edited);
        resealed(MODEL, &edited, binary)
    };
    assert!(validate_weapon(&reseal(&|_| {})).is_ok());
    let cases: [&dyn Fn(&mut SkinnedModel); 16] = [
        &|model| model.skeleton.bones.truncate(1),
        &|model| model.vertex_count = 2,
        &|model| model.indices.width = 3,
        &|model| model.draws[1].count = 9,
        &|model| model.draws[0].material = 2,
        &|model| model.materials[1].texture = Some(0),
        &|model| model.textures[0].mips[0].length = 16,
        &|model| model.attach = None,
        &|model| model.materials[0].tint[1] = -1.0,
        &|model| model.materials[0].alpha_cutoff = 2.0,
        &|model| model.materials[0].additive = true,
        &|model| model.materials[0].surface.normal = Some(2),
        &|model| model.materials[0].surface.roughness_metalness = Some(2),
        &|model| model.materials[0].surface.occlusion = Some(2),
        &|model| model.materials[0].surface.normal_roughness_in_blue = true,
        &|model| model.materials[0].surface.metalness_transition_bias = -1.0,
    ];
    for (case, edit) in cases.iter().enumerate() {
        assert!(validate_weapon(&reseal(edit)).is_err(), "case {case}");
    }
    // A joint the skeleton does not have.
    let mut binary = binary.to_vec();
    binary[model.joints] = 2;
    assert!(validate_weapon(&resealed(MODEL, &model, &binary)).is_err());
}

#[test]
fn keeps_authored_normals_across_split_vertices() {
    // A roof of two faces whose ridge vertices are split, as a seam splits them.
    let positions = vec![
        [0.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, -1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 1.0],
    ];
    let model = Assembled {
        model_path: "fixtures/ridge.vmdl".to_owned(),
        bones: vec![Bone {
            name: "root".to_owned(),
            parent: None,
            bind: Motion::IDENTITY,
        }],
        inverse_binds: vec![Motion::IDENTITY.rows()],
        uvs: vec![[0.0; 2]; 8],
        joints: vec![[0; 4]; 8],
        weights: vec![[255, 0, 0, 0]; 8],
        // Mirrored, so that each ridge vertex has as much face on either side.
        triangles: vec![[0, 2, 1], [0, 3, 2], [4, 7, 5], [7, 6, 5]],
        draws: vec![super::format::Draw {
            first: 0,
            count: 12,
            material: 0,
        }],
        materials: vec![Material {
            texture: None,
            surface: super::format::SurfaceMaps::default(),
            tint: [1.0; 3],
            sheen: None,
            eyes: None,
            distance_contrast: None,
            opacity: None,
            unlit: false,
            alpha: Alpha::Opaque,
            alpha_cutoff: 0.5,
            additive: false,
            two_sided: false,
            metal: Metal::None,
            label: None,
        }],
        positions,
        normals: vec![
            None,
            Some([0.0, -0.6, 0.8]),
            None,
            None,
            Some([0.0, 0.6, 0.8]),
            None,
            None,
            None,
        ],
        ..Assembled::default()
    };
    let view = ModelView::new(&skinned::encode(model).expect("model"), false);
    let normals = view.floats(view.model.normals, 24);
    // The two authored values at one point survive the seam.
    assert_eq!(&normals[3..6], [0.0, -0.6, 0.8]);
    assert_eq!(&normals[12..15], [0.0, 0.6, 0.8]);
    // Missing normals use the welded topology at the other ridge vertex.
    for ridge in [2, 7] {
        let normal = &normals[ridge * 3..ridge * 3 + 3];
        assert!(
            normal[0].abs() < 1e-6 && normal[1].abs() < 1e-6 && (normal[2] - 1.0).abs() < 1e-6,
            "{normal:?}"
        );
    }
}

#[test]
fn held_body_selection_respects_masks_and_leaves_the_holster_to_its_own_mount() {
    use crate::map_render::model::{Mesh, Model};

    let mut model = Model::default();
    model.mesh_groups = [
        "body_@0_#&body_hd",
        "body_@1_#&body_legacy",
        "body_@2_#&body_hidden",
        "autodefault",
    ]
    .map(str::to_owned)
    .to_vec();
    model.meshes = [(2, false), (1, true), (8, true), (1, true)]
        .into_iter()
        .enumerate()
        .map(|(index, (mask, shown))| Mesh {
            index,
            shown,
            groups: Some(mask),
            name: String::new(),
            skinned: true,
            bones: Vec::new(),
            draws: Vec::new(),
        })
        .collect();
    let meshes = |legacy| {
        super::weapon_body(&model, legacy)
            .iter()
            .map(|mesh| mesh.index)
            .collect::<Vec<_>>()
    };
    assert_eq!(meshes(None), [1, 3]);
    assert_eq!(meshes(Some(false)), [1, 3]);
    assert_eq!(meshes(Some(true)), [0]);
}

#[test]
fn reproduces_the_player_fixtures() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/player_assets/fixtures");
    if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
        std::fs::create_dir_all(&directory).expect("fixture directory");
    }
    for (name, bytes) in [
        ("player_kit.vpkt", synthetic_kit()),
        ("player_weapon.vskm", synthetic_model(true)),
        ("player_agent.vskm", synthetic_model(false)),
    ] {
        let path = directory.join(name);
        if std::env::var_os("VIBE_WRITE_FIXTURE").is_some() {
            std::fs::write(&path, &bytes).expect("write fixture");
        }
        assert_eq!(bytes, std::fs::read(&path).expect("fixture"), "{name}");
    }
}

#[test]
fn rejects_invalid_action_clip_references_and_views() {
    let bytes = synthetic_kit();
    let (mut kit, binary) = parse_kit(&bytes).expect("valid kit");
    let seal = |kit: &Kit| KIT.seal(kit, binary.to_vec(), KIT.limit).expect("kit");
    let fire = kit.weapons[0].fire.clone();
    kit.weapons[0].fire = Some("missing".to_owned());
    assert!(parse_kit(&seal(&kit)).is_err());
    kit.weapons[0].fire = fire;
    let reload = kit.weapons[0].reload.as_mut().unwrap();
    let stand = reload.stand.clone();
    reload.stand = "shoot_ak".to_owned();
    assert!(parse_kit(&seal(&kit)).is_err());
    kit.weapons[0].reload.as_mut().unwrap().stand = stand;
    kit.action_clips[0].track.frames = usize::MAX;
    assert!(parse_kit(&seal(&kit)).is_err());
}
