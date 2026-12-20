mod cadence;
mod pose;
mod validation;

use super::writer::MAX_BYTES;
use super::*;
use vibe_cs_domain::{
    ReplayArtifact, ReplayBomb, ReplayDeathEvent, ReplayDroppedWeapon, ReplayDynamicProp,
    ReplayDynamicPropKind, ReplayDynamicPropState, ReplayFidelityMetadata, ReplayFidelityMode,
    ReplayFrame, ReplayGrenadeKind, ReplayGrenadeThrowEvent, ReplayHurtEvent, ReplayInputState,
    ReplayInventory, ReplayInventoryItem, ReplayMotion, ReplayPaint, ReplayPlayer,
    ReplayProjectile, ReplayRagdoll, ReplaySide, ReplayWeaponDropSample, ReplayWeaponFire,
};

pub(super) fn fixture_dynamic_props() -> Vec<ReplayDynamicProp> {
    let state = |tick, intact, angles, interpolate| ReplayDynamicPropState {
        tick,
        intact,
        angles,
        interpolate,
    };
    let breakable_angles = [0.0, -11.499_939, 0.0];
    let door_angles = [2.0, 179.0, -4.0];
    vec![
        ReplayDynamicProp {
            id: 101,
            kind: ReplayDynamicPropKind::Breakable,
            spawn_origin: [-1919.0, -269.84375, -72.0],
            spawn_angles: breakable_angles,
            name: None,
            states: vec![
                state(8, true, breakable_angles, false),
                state(11, false, breakable_angles, false),
                state(24, true, breakable_angles, false),
            ],
        },
        ReplayDynamicProp {
            id: 415,
            kind: ReplayDynamicPropKind::RotatingDoor,
            spawn_origin: [100.0, 200.0, -100.0],
            spawn_angles: door_angles,
            name: Some("control_door".to_owned()),
            states: vec![
                state(8, true, door_angles, false),
                state(12, true, [4.0, -179.0, 2.0], true),
                state(24, true, door_angles, false),
            ],
        },
    ]
}

pub(super) fn payload(artifact: ReplayArtifact) -> ReplayPayload {
    ReplayPayload {
        he_detonations: artifact.he_detonations,
        bullet_traces: artifact.bullet_traces,
        hurt_events: artifact.hurt_events,
        death_events: artifact.death_events,
        grenade_throw_events: artifact.grenade_throw_events,
        frames: artifact.frames,
        fidelity: artifact.fidelity,
        cache: crate::ReplayCacheMetadata {
            state: crate::ReplayCacheState::Generated,
            key: None,
            bytes: 0,
            generated_at: None,
            repaired: false,
            reason: None,
        },
    }
}

pub(super) fn fixture() -> ReplayPayload {
    let mut player = ReplayPlayer {
        id: "76561198000000001".to_owned(),
        name: "Player".to_owned(),
        team: "A".to_owned(),
        position: [-1000.0, 64.0, 32.0],
        yaw: 179.0,
        pitch: -32.0,
        health: 100,
        armor: 50,
        alive: true,
        weapon: "ak47".to_owned(),
        input: Some(ReplayInputState {
            forward: true,
            fire: true,
            ..ReplayInputState::default()
        }),
        side: Some(ReplaySide::T),
        character: Some(5036),
        duck: 0.0,
        weapon_item: Some(7),
        weapon_paint: Some(ReplayPaint {
            kit: 724,
            seed: 512,
            wear: 0.125,
        }),
        motion: Some(ReplayMotion {
            airborne: Some(true),
            planting: false,
            defusing: false,
            flash_remaining: 1.25,
            reloading: Some(false),
            flash_max_alpha: 193.0,
            flash_onset_tick: Some(7),
            scoped: true,
            zoom_level: 2,
            fov_override: Some(15),
            on_ladder: true,
            silencer_on: Some(false),
            needs_bolt_action: true,
            pin_pulled: true,
            throw_strength: Some(0.5),
            active_weapon_ammo: Some(0),
            active_weapon_entity: Some(0x1_4321),
            weapon_switch_tick: Some(7),
            weapon_draw_alt: true,
            weapon_inspect: Some((8, 991)),
            stride_phase: Some(15230),
            pawn_entity: Some(0x4_0002),
            aim_punch_pitch: -2.125,
            aim_punch_yaw: 0.25,
            view_punch: Some([-0.5, 0.0, 1.0]),
            eye_offset_z: Some(51.75),
            left_handed: Some(true),
            viewmodel_fov: Some(68.0),
            viewmodel_offset: Some([1.25, -0.5, -1.75]),
        }),
        pose: None,
        view: None,
        inventory: Some(
            ReplayInventory {
                weapons: vec![ReplayInventoryItem {
                    item: 7,
                    active: true,
                    attributes: vec![[113, 5_342]],
                    name: Some("Test AK".to_owned()),
                }],
                glove: Some(ReplayInventoryItem {
                    item: 5_030,
                    active: false,
                    attributes: vec![],
                    name: None,
                }),
                mesh_group_mask: Some("2".to_owned()),
            }
            .into(),
        ),
    };
    let mut other = ReplayPlayer {
        id: "76561198000000002".to_owned(),
        name: "Other".to_owned(),
        team: "B".to_owned(),
        position: [500.0, -250.0, 0.0],
        yaw: 0.0,
        pitch: 0.0,
        health: 100,
        armor: 0,
        alive: true,
        weapon: "flashbang".to_owned(),
        input: None,
        side: Some(ReplaySide::Ct),
        character: Some(5037),
        duck: 1.0,
        weapon_item: Some(43),
        weapon_paint: None,
        motion: None,
        pose: None,
        view: None,
        inventory: None,
    };
    let flight = ReplayProjectile {
        id: "projectile:42:3".to_owned(),
        owner_id: Some(player.id.clone()),
        kind: "smoke".to_owned(),
        phase: ReplayProjectilePhase::Flying,
        start_tick: 8,
        end_tick: 15,
        position: [1.0, 2.0, 3.0],
        angles: Some([-75.5, -148.25, 167.875]),
        active: true,
        radius: None,
        masks_vision: false,
        flames: Vec::new(),
        smoke_field: None,
        smoke_color: None,
    };
    let mut effect = ReplayProjectile {
        id: "effect:smoke:id:42:16".to_owned(),
        phase: ReplayProjectilePhase::Effect,
        start_tick: 16,
        end_tick: 64,
        position: [4.0, 5.0, 0.0],
        angles: None,
        radius: Some(144.0),
        masks_vision: true,
        smoke_field: Some(
            [ReplaySmokeKeyframe {
                tick: 16,
                server_tick: 980,
                cells: vec![0, 2, 2, 0, 255, 128, 46, 134, 1, 0, 32],
            }]
            .into(),
        ),
        smoke_color: Some([180, 129, 50]),
        ..flight.clone()
    };
    let mut inferno = ReplayProjectile {
        id: "effect:inferno:id:109:16".to_owned(),
        kind: "inferno".to_owned(),
        phase: ReplayProjectilePhase::Effect,
        start_tick: 16,
        end_tick: 400,
        position: [-200.0, 300.0, -40.0],
        angles: None,
        radius: Some(150.0),
        flames: vec![[-210.0, 290.5, -40.0], [-180.25, 310.0, -38.0]],
        smoke_field: None,
        ..flight.clone()
    };
    let mut frames = vec![ReplayFrame {
        tick: 8,
        players: vec![player.clone(), other.clone()],
        projectiles: vec![flight],
        weapon_fires: Vec::new(),
        bomb: None,
    }];
    other.view = Some(Box::new(vibe_cs_domain::ReplayView {
        eyes: vec![vibe_cs_domain::ReplayEyeSample {
            offset: 1,
            position: [500.5, -249.75, 0.125],
            eye_z: 63.875,
            pitch: 15.625,
            yaw: -178.75,
        }],
        kicks: vec![
            vibe_cs_domain::ReplayKickSample {
                time: 256,
                angles: [0.0; 5],
            },
            vibe_cs_domain::ReplayKickSample {
                time: 256,
                angles: [-0.5, 1.25, -1.125, 0.25, 0.],
            },
        ],
    }));
    player.position = [-999.9375, 65.0, 31.9375];
    player.yaw = -179.0;
    player.pitch = 45.0;
    player.duck = 0.5;
    player.motion.as_mut().unwrap().reloading = Some(true);
    other.character = None;
    let bomb = ReplayBomb {
        position: [4.0, 5.0, 0.0],
        state: "planted".to_owned(),
        carrier_id: None,
    };
    frames.push(ReplayFrame {
        tick: 16,
        players: vec![player.clone(), other.clone()],
        projectiles: vec![effect.clone(), inferno.clone()],
        weapon_fires: vec![
            ReplayWeaponFire {
                player_id: player.id.clone(),
                tick: 10,
                weapon_item: 7,
                silenced: false,
                weapon_entity: Some(0x1_4321),
                ray: Some(vibe_cs_domain::ReplayFireRay {
                    origin: [42.0, -11.0, 64.5],
                    pitch: -12.5,
                    yaw: 135.0,
                }),
            },
            ReplayWeaponFire {
                player_id: other.id.clone(),
                tick: 10,
                weapon_item: 61,
                silenced: true,
                weapon_entity: None,
                ray: None,
            },
            ReplayWeaponFire {
                player_id: player.id.clone(),
                tick: 16,
                weapon_item: 7,
                silenced: false,
                weapon_entity: Some(0x1_4321),
                ray: None,
            },
        ],
        bomb: Some(bomb.clone()),
    });
    other.view = None;
    player.duck = 1.0;
    player.motion.as_mut().unwrap().reloading = None;
    other.alive = false;
    other.side = None;
    other.weapon_item = None;
    inferno.flames.push([-195.0, 330.0, -39.5]);
    effect.smoke_color = Some([75, 127, 155]);
    frames.push(ReplayFrame {
        tick: 24,
        players: vec![player, other],
        projectiles: vec![effect, inferno],
        weapon_fires: Vec::new(),
        bomb: Some(bomb),
    });
    payload(ReplayArtifact {
        hurt_events: vec![ReplayHurtEvent {
            tick: 10,
            victim_player_id: "76561198000000002".into(),
            attacker_player_id: Some("76561198000000001".into()),
            hitgroup: 1,
            damage: 100,
            armor_damage: 8,
            headshot: true,
        }],
        death_events: vec![ReplayDeathEvent {
            tick: 10,
            victim_player_id: "76561198000000002".into(),
            attacker_player_id: Some("76561198000000001".into()),
            weapon_item: Some(7),
            hitgroup: Some(1),
            headshot: true,
            penetrated: 2,
            noscope: false,
            throughsmoke: true,
            ragdoll: Some(ReplayRagdoll {
                victim_position: [42.03125, -12.015_625, 64.125],
                attacker_position: Some([40.25, -10.5, 64.]),
                ragdoll_origin: Some([42.125, -12., 63.]),
                ragdoll_velocity: Some([120., 3., -36.]),
                ragdoll_force: Some([24., -20., 71.5]),
                force_is_direction: false,
                impact_position: Some([41.75, -12., 128.125]),
                force_bone: Some(6),
                death_yaw: Some(-97.25),
                death_pose: Some(15),
                death_frame: Some(3),
            }),
            dropped_weapons: vec![
                ReplayDroppedWeapon {
                    weapon_item: 13,
                    weapon_entity: 6_635_896,
                    end_tick: Some(22),
                    samples: vec![
                        ReplayWeaponDropSample {
                            tick: 10,
                            position: [42., -12.5, 110.25],
                            angles: [-2.5, 179.75, 0.5],
                        },
                        ReplayWeaponDropSample {
                            tick: 13,
                            position: [39.5, -13., 111.],
                            angles: [-5., -176.5, -1.],
                        },
                    ],
                },
                ReplayDroppedWeapon {
                    weapon_item: 31,
                    weapon_entity: 4_899_169,
                    end_tick: None,
                    samples: vec![ReplayWeaponDropSample {
                        tick: 10,
                        position: [41., -11., 109.],
                        angles: [5., 90., -90.],
                    }],
                },
                ReplayDroppedWeapon {
                    weapon_item: 43,
                    weapon_entity: 14_172_296,
                    end_tick: Some(21),
                    samples: vec![ReplayWeaponDropSample {
                        tick: 10,
                        position: [39., -9., 108.],
                        angles: [-1., 140., 0.],
                    }],
                },
            ],
        }],
        grenade_throw_events: vec![ReplayGrenadeThrowEvent {
            tick: 9,
            player_id: "76561198000000002".into(),
            kind: ReplayGrenadeKind::Smoke,
            strength: Some(0.5),
        }],
        bullet_traces: vec![
            vibe_cs_domain::ReplayBulletTrace {
                tick: 4,
                start: [1.5, 2., 3.],
                end: [4., 5., -6.25],
            },
            vibe_cs_domain::ReplayBulletTrace {
                tick: 11,
                start: [7., 8., 9.],
                end: [10., 11., 12.],
            },
            vibe_cs_domain::ReplayBulletTrace {
                tick: 11,
                start: [7., 8., 9.],
                end: [-13., 14., 15.],
            },
        ],
        he_detonations: vec![
            vibe_cs_domain::ReplayHeDetonation {
                tick: 4,
                entity_id: 148,
                position: [-664.75, -930.71875, -191.5625],
            },
            vibe_cs_domain::ReplayHeDetonation {
                tick: 16,
                entity_id: 201,
                position: [12., 24., 36.],
            },
        ],
        fidelity: ReplayFidelityMetadata {
            dynamic_props: Some(fixture_dynamic_props()),
            mode: ReplayFidelityMode::Hybrid,
            tick_rate: 64.0,
            frame_count: 3,
            positioned_event_count: 1,
            start_tick: 8,
            end_tick: 24,
        },
        frames,
    })
}

pub(super) fn inflate(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;

    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&bytes[16..])
        .read_to_end(&mut out)
        .unwrap();
    out
}
