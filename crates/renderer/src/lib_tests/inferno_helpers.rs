//! Synthetic smoke & scene snapshot builders for the live CS2 VPK `de_inferno` verification test.

use crate::{
    CameraMode, NativeSceneEngine, RenderBombState, RenderCombatEvent, RenderGloveState,
    RenderPaintState, RenderPlayerState, RenderUtilityState, SceneFrameSnapshot,
};

/// Builds a synthetic 32x32x32 volumetric smoke dome encoded in Source 2 RLE span wire format.
pub(super) fn build_synthetic_smoke_field() -> Vec<u8> {
    let mut raw_smoke = vec![0u8; 32 * 32 * 32];
    for z in 0..32usize {
        for y in 0..32usize {
            for x in 0..32usize {
                let dx = (x as f32 - 15.5) / 11.0;
                let dy = (y as f32 - 15.5) / 11.0;
                let dz = (z as f32 - 11.0) / 9.5;
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 < 1.0 {
                    let v = ((1.0 - d2).sqrt() * 255.0).clamp(1.0, 255.0) as u8;
                    raw_smoke[z * 1024 + y * 32 + x] = v;
                }
            }
        }
    }
    let mut smoke_field = Vec::new();
    let mut idx = 0usize;
    while idx < raw_smoke.len() {
        if raw_smoke[idx] == 0 {
            idx += 1;
            continue;
        }
        let start = idx;
        while idx < raw_smoke.len() && raw_smoke[idx] != 0 && (idx - start) < 32 {
            idx += 1;
        }
        let count = (idx - start) as u16;
        smoke_field.extend_from_slice(&(start as u16).to_le_bytes());
        smoke_field.extend_from_slice(&count.to_le_bytes());
        smoke_field.extend_from_slice(&raw_smoke[start..idx]);
    }
    smoke_field
}

pub(super) struct InfernoSitePositions {
    pub ct1: [f32; 3],
    pub ct2: [f32; 3],
    pub ct3: [f32; 3],
    pub t1: [f32; 3],
    pub t2: [f32; 3],
    pub bomb: [f32; 3],
}

pub(super) fn ground_inferno_site_positions(engine: &NativeSceneEngine) -> InfernoSitePositions {
    let ground = |pos: [f32; 3]| engine.ground_below_source(pos);
    let pos = InfernoSitePositions {
        ct1: ground([2040.0, 260.0, 160.0]),
        ct2: ground([2160.0, 290.0, 160.0]),
        ct3: ground([1995.0, 315.0, 160.0]),
        t1: ground([1985.0, 95.0, 148.0]),
        t2: ground([2060.0, 115.0, 148.0]),
        bomb: ground([2005.0, 230.0, 160.0]),
    };
    eprintln!(
        "[INFERNO GROUNDING] ct1_z={:.2} ct2_z={:.2} ct3_z={:.2} t1_z={:.2} t2_z={:.2} bomb_z={:.2}",
        pos.ct1[2], pos.ct2[2], pos.ct3[2], pos.t1[2], pos.t2[2], pos.bomb[2]
    );
    pos
}

/// Builds the 5-operator Inferno A-site overview snapshot with smoke, fire, C4, and combat events.
pub(super) fn build_inferno_overview_snapshot(
    pos: &InfernoSitePositions,
    smoke_field: Vec<u8>,
) -> SceneFrameSnapshot {
    SceneFrameSnapshot {
        tick: 1200.0,
        tick_rate: 64.0,
        round_number: Some(4),
        mode: Some(CameraMode::Free),
        selected_player_id: Some("ct1".to_owned()),
        show_players: true,
        show_utilities: true,
        show_bomb: true,
        cutaway: false,
        players: vec![
            RenderPlayerState {
                id: "ct1".to_owned(),
                team: "CT".to_owned(),
                alive: true,
                position: pos.ct1,
                yaw: -120.0,
                pitch: -2.0,
                weapon: Some("weapon_m4a1_silencer".to_owned()),
                weapon_item_def: Some(60),
                weapon_paint: Some(RenderPaintState {
                    kit: 430,
                    seed: 123,
                    wear: 0.08,
                }),
                firing: true,
                ..Default::default()
            },
            RenderPlayerState {
                id: "ct2".to_owned(),
                team: "CT".to_owned(),
                alive: true,
                position: pos.ct2,
                yaw: -145.0,
                pitch: 2.0,
                duck: 0.9,
                weapon: Some("weapon_awp".to_owned()),
                weapon_item_def: Some(9),
                ..Default::default()
            },
            RenderPlayerState {
                id: "ct3".to_owned(),
                team: "CT".to_owned(),
                alive: true,
                position: pos.ct3,
                yaw: -95.0,
                pitch: 0.0,
                weapon: Some("weapon_usp_silencer".to_owned()),
                weapon_item_def: Some(61),
                ..Default::default()
            },
            RenderPlayerState {
                id: "t1".to_owned(),
                team: "T".to_owned(),
                alive: true,
                position: pos.t1,
                yaw: 62.0,
                pitch: -3.0,
                weapon: Some("weapon_ak47".to_owned()),
                weapon_item_def: Some(7),
                weapon_paint: Some(RenderPaintState {
                    kit: 180,
                    seed: 42,
                    wear: 0.12,
                }),
                firing: true,
                ..Default::default()
            },
            RenderPlayerState {
                id: "t2".to_owned(),
                team: "T".to_owned(),
                alive: true,
                position: pos.t2,
                yaw: 95.0,
                pitch: 0.0,
                weapon: Some("weapon_deagle".to_owned()),
                weapon_item_def: Some(1),
                has_c4: true,
                has_defuser: false,
                ..Default::default()
            },
        ],
        utilities: vec![
            RenderUtilityState {
                id: Some("smoke-a".to_owned()),
                kind: "smoke".to_owned(),
                team: Some("CT".to_owned()),
                position: [2130.0, 445.0, 162.0],
                radius: 132.0,
                alpha: 1.0,
                flying: false,
                age_sec: 4.0,
                duration_sec: Some(18.0),
                smoke_field: Some(smoke_field),
                // Fully settled keyframe: render the current voxel field, not a bloom from empty.
                smoke_field_mix: 1.0,
                smoke_color: Some([0.65, 0.72, 0.85]),
                ..Default::default()
            },
            RenderUtilityState {
                id: Some("molly-a".to_owned()),
                kind: "molotov".to_owned(),
                team: Some("T".to_owned()),
                position: [1945.0, 215.0, 160.0],
                radius: 105.0,
                alpha: 1.0,
                flying: false,
                age_sec: 2.0,
                duration_sec: Some(7.0),
                fire_cells: [
                    [1945.0, 215.0, 160.0],
                    [1970.0, 200.0, 160.0],
                    [1925.0, 230.0, 160.0],
                    [1955.0, 238.0, 160.0],
                    [1918.0, 202.0, 160.0],
                ]
                .into_iter()
                .map(|position| crate::RenderFireCell {
                    position,
                    birth_sec: 0.0,
                })
                .collect(),
                ..Default::default()
            },
        ],
        bomb: Some(RenderBombState {
            position: pos.bomb,
            phase: "planted".to_owned(),
            planted_at_tick: Some(1000.0),
            explode_at_tick: Some(3560.0),
            holder_id: None,
        }),
        events: vec![
            RenderCombatEvent::Fire {
                tick: 1200.0,
                player_id: "ct1".to_owned(),
                weapon: Some("weapon_m4a1_silencer".to_owned()),
                weapon_item_def: Some(60),
                silenced: true,
                ray: None,
            },
            RenderCombatEvent::Fire {
                tick: 1200.0,
                player_id: "t1".to_owned(),
                weapon: Some("weapon_ak47".to_owned()),
                weapon_item_def: Some(7),
                silenced: false,
                ray: None,
            },
            RenderCombatEvent::Impact {
                tick: 1200.0,
                start: [1985.0, 95.0, 202.0],
                end: [2040.0, 260.0, 195.0],
            },
        ],
        ..Default::default()
    }
}

pub(super) fn build_inferno_closeup_snapshot(
    overview_snap: &SceneFrameSnapshot,
    pos: &InfernoSitePositions,
) -> SceneFrameSnapshot {
    let mut closeup_snap = overview_snap.clone();
    closeup_snap.tick = 1244.0;
    if let Some(t2) = closeup_snap.players.iter_mut().find(|p| p.id == "t2") {
        t2.alive = false;
        t2.health = 0;
    }
    closeup_snap.events = vec![
        RenderCombatEvent::Fire {
            tick: 1244.0,
            player_id: "t1".to_owned(),
            weapon: Some("weapon_ak47".to_owned()),
            weapon_item_def: Some(7),
            silenced: false,
            ray: None,
        },
        RenderCombatEvent::Kill {
            tick: 1204.0,
            victim_id: "t2".to_owned(),
            attacker_id: Some("ct1".to_owned()),
            headshot: true,
            hitgroup: Some(1),
            weapon: None,
            victim_position: Some(pos.t2),
            attacker_position: Some(pos.ct1),
            ragdoll_velocity: None,
            ragdoll_force: Some([30.0, -140.0, 40.0]),
            force_is_direction: false,
            death_yaw: Some(95.0),
            force_bone: None,
            ragdoll_origin: None,
            impact_position: None,
        },
    ];
    closeup_snap
}

pub(super) fn build_inferno_tspawn_snapshot(
    p_tpov: [f32; 3],
    p_tmate1: [f32; 3],
    p_tmate2: [f32; 3],
) -> SceneFrameSnapshot {
    let t_op = |id: &str, pos: [f32; 3]| RenderPlayerState {
        id: id.to_owned(),
        team: "T".to_owned(),
        alive: true,
        position: pos,
        yaw: 90.0,
        weapon: Some("weapon_ak47".to_owned()),
        weapon_item_def: Some(7),
        health: 100,
        ..Default::default()
    };
    SceneFrameSnapshot {
        tick: 3200.0,
        tick_rate: 64.0,
        round_number: Some(5),
        mode: Some(CameraMode::Pov),
        selected_player_id: Some("tpov".to_owned()),
        show_players: true,
        players: vec![
            RenderPlayerState {
                id: "tpov".to_owned(),
                team: "T".to_owned(),
                alive: true,
                position: p_tpov,
                yaw: 90.0,
                pitch: 2.0,
                health: 100,
                weapon: Some("weapon_knife_m9_bayonet".to_owned()),
                weapon_item_def: Some(508),
                weapon_paint: Some(RenderPaintState {
                    kit: 12,
                    seed: 7,
                    wear: 0.08,
                }),
                glove: Some(RenderGloveState {
                    item_def: 5034,
                    paint_kit: 10033,
                    seed: 3,
                    wear: 0.1,
                    paint: Some(RenderPaintState {
                        kit: 10033,
                        seed: 3,
                        wear: 0.1,
                    }),
                }),
                left_handed: false,
                ..Default::default()
            },
            t_op("tmate1", p_tmate1),
            t_op("tmate2", p_tmate2),
        ],
        ..Default::default()
    }
}
