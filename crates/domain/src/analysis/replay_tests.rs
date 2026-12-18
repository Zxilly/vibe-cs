use std::sync::Arc;

use serde_json::json;

use super::*;

fn current_replay_artifact() -> ReplayArtifact {
    ReplayArtifact {
        he_detonations: Vec::new(),
        bullet_traces: Vec::new(),
        hurt_events: Vec::new(),
        death_events: Vec::new(),
        grenade_throw_events: Vec::new(),
        frames: vec![ReplayFrame {
            tick: 100,
            players: vec![ReplayPlayer {
                pitch: 0.0,
                id: "76561198000000000".to_owned(),
                name: "Player".to_owned(),
                team: "T".to_owned(),
                position: [1.0, 2.0, 3.0],
                yaw: 90.0,
                health: 100,
                armor: 100,
                alive: true,
                weapon: "ak47".to_owned(),
                input: None,
                side: Some(ReplaySide::Ct),
                character: Some(5037),
                duck: 0.5,
                weapon_item: Some(7),
                weapon_paint: Some(ReplayPaint {
                    kit: 724,
                    seed: 512,
                    wear: 0.25,
                }),
                pose: None,
                view: None,
                motion: None,
                inventory: None,
            }],
            projectiles: vec![ReplayProjectile {
                id: "fixture-projectile".to_owned(),
                owner_id: None,
                phase: crate::ReplayProjectilePhase::Effect,
                start_tick: 0,
                end_tick: 1_000_000,
                kind: "smoke".to_owned(),
                position: [4.0, 5.0, 6.0],
                active: true,
                radius: None,
                masks_vision: true,
                flames: vec![[1.0, 2.0, 3.0]],
                smoke_field: None,
                smoke_color: None,
            }],
            weapon_fires: Vec::new(),
            bomb: Some(ReplayBomb {
                position: [7.0, 8.0, 9.0],
                state: "carried".to_owned(),
                carrier_id: None,
            }),
        }],
        fidelity: ReplayFidelityMetadata {
            dynamic_props: None,
            mode: ReplayFidelityMode::EntitySnapshots,
            tick_rate: 64.0,
            frame_count: 1,
            positioned_event_count: 0,
            start_tick: 100,
            end_tick: 100,
        },
    }
}

#[test]
fn replay_player_looks_use_game_side_labels_and_require_every_nullable_field() {
    let current = serde_json::to_value(current_replay_artifact()).expect("current replay artifact");
    let player = &current["frames"]["samples"][0]["players"][0];
    assert_eq!(player["side"], json!("CT"));
    assert_eq!(
        player["weapon_paint"],
        json!({"kit": 724, "seed": 512, "wear": 0.25})
    );
    assert_eq!(
        current["frames"]["samples"][0]["projectiles"][0]["flames"],
        json!([[1.0, 2.0, 3.0]])
    );
    for field in ["side", "character", "duck", "weapon_item", "weapon_paint"] {
        let mut missing = current.clone();
        missing["frames"]["samples"][0]["players"][0]
            .as_object_mut()
            .expect("player object")
            .remove(field);
        assert!(
            serde_json::from_value::<ReplayArtifact>(missing).is_err(),
            "{field} must be present"
        );
    }
    assert_eq!(ReplaySide::from_team_num(2), Some(ReplaySide::T));
    assert_eq!(ReplaySide::from_team_num(1), None);
}

#[test]
fn replay_artifact_rejects_retired_fields_inside_typed_frames() {
    let current = serde_json::to_value(current_replay_artifact()).expect("current replay artifact");

    for path in [
        &["frames", "samples", "0"][..],
        &["frames", "samples", "0", "players", "0"][..],
        &["frames", "samples", "0", "projectiles", "0"][..],
        &["frames", "samples", "0", "bomb"][..],
    ] {
        let mut retired = current.clone();
        let mut node = &mut retired;
        for segment in path {
            node = if let Ok(index) = segment.parse::<usize>() {
                &mut node[index]
            } else {
                &mut node[*segment]
            };
        }
        node["retired_field"] = json!(true);
        assert!(
            serde_json::from_value::<ReplayArtifact>(retired).is_err(),
            "retired field at {path:?} must be rejected"
        );
    }
}

#[test]
fn replay_artifact_requires_current_nullable_fields_to_be_explicit() {
    let current = serde_json::to_value(current_replay_artifact()).expect("current replay artifact");

    for path in [
        &["frames", "samples", "0", "bomb"][..],
        &["frames", "samples", "0", "players", "0", "input"][..],
        &["frames", "samples", "0", "projectiles", "0", "radius"][..],
        &["frames", "samples", "0", "bomb", "carrier_id"][..],
    ] {
        let mut missing = current.clone();
        let (parent, field) = path.split_at(path.len() - 1);
        let mut node = &mut missing;
        for segment in parent {
            node = if let Ok(index) = segment.parse::<usize>() {
                &mut node[index]
            } else {
                &mut node[*segment]
            };
        }
        node.as_object_mut()
            .expect("typed replay object")
            .remove(field[0]);
        assert!(
            serde_json::from_value::<ReplayArtifact>(missing).is_err(),
            "missing nullable field at {path:?} must be rejected"
        );
    }
}

#[test]
fn whole_replay_interns_equal_shapes_without_losing_empty_and_missing_smoke() {
    let mut replay = current_replay_artifact();
    let field = |density: u8| {
        vec![crate::ReplaySmokeKeyframe {
            tick: 2,
            server_tick: 13,
            cells: vec![7, 0, 1, 0, density],
        }]
    };
    for (offset, shape) in [
        (1, Some(vec![])),
        (2, Some(field(255))),
        (3, Some(field(255))),
        (4, Some(field(32))),
    ] {
        let mut frame = replay.frames[0].clone();
        frame.tick += offset;
        frame.projectiles[0].smoke_field = shape.map(Arc::from);
        frame.projectiles[0].smoke_color = Some([180, 129, 50]);
        replay.frames.push(frame);
    }
    let artifact = serde_json::to_value(&replay).unwrap();
    assert_eq!(
        artifact["frames"]["smoke_fields"],
        json!([[], field(255), field(32)])
    );
    let samples = artifact["frames"]["samples"].as_array().unwrap();
    assert!(samples[0]["projectiles"][0].get("smoke_field").is_none());
    assert!(samples[0]["projectiles"][0].get("smoke_color").is_none());
    for (sample, expected) in samples[1..].iter().zip([0, 1, 1, 2]) {
        assert_eq!(sample["projectiles"][0]["smoke_field"], json!(expected));
        assert_eq!(
            sample["projectiles"][0]["smoke_color"],
            json!([180, 129, 50])
        );
    }
    let decoded: ReplayArtifact = serde_json::from_value(artifact).unwrap();
    assert_eq!(decoded, replay);
    assert!(!Arc::ptr_eq(
        replay.frames[2].projectiles[0]
            .smoke_field
            .as_ref()
            .unwrap(),
        replay.frames[3].projectiles[0]
            .smoke_field
            .as_ref()
            .unwrap(),
    ));
    assert!(Arc::ptr_eq(
        decoded.frames[2].projectiles[0]
            .smoke_field
            .as_ref()
            .unwrap(),
        decoded.frames[3].projectiles[0]
            .smoke_field
            .as_ref()
            .unwrap(),
    ));
    assert_eq!(
        serde_json::to_vec(&decoded).unwrap(),
        serde_json::to_vec(&replay).unwrap()
    );
    let individual_frame = serde_json::to_value(&replay.frames[2]).unwrap();
    assert_eq!(
        individual_frame["projectiles"][0]["smoke_field"],
        json!(field(255))
    );
}

#[test]
fn whole_replay_rejects_invalid_smoke_references_and_runs() {
    let mut replay = current_replay_artifact();
    replay.frames[0].projectiles[0].smoke_field = Some(Arc::from([crate::ReplaySmokeKeyframe {
        tick: 2,
        server_tick: 13,
        cells: vec![7, 0, 1, 0, 255],
    }]));
    let good = serde_json::to_value(&replay).unwrap();
    for invalid in [json!(1), json!(null), json!([[7, 9, 255]])] {
        let mut broken = good.clone();
        broken["frames"]["samples"][0]["projectiles"][0]["smoke_field"] = invalid;
        assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
    }
    for invalid in [
        json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0] }]),
        json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 1, 0, 0] }]),
        json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 0, 0] }]),
        json!([{ "tick": 2, "server_tick": 13, "cells": [255, 127, 2, 0, 32, 32] }]),
        json!([{ "tick": 2, "server_tick": 13, "cells": [7, 0, 1, 0, 32, 7, 0, 1, 0, 255] }]),
        json!([{ "tick": 2, "server_tick": 13, "cells": [] }, { "tick": 2, "server_tick": 13, "cells": [] }]),
    ] {
        let mut broken = good.clone();
        broken["frames"]["smoke_fields"][0] = invalid;
        assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
    }
    let mut wrong_effect = good;
    wrong_effect["frames"]["samples"][0]["projectiles"][0]["kind"] = json!("flash");
    assert!(serde_json::from_value::<ReplayArtifact>(wrong_effect).is_err());
}

#[test]
fn compact_pose_preserves_integer_phase_and_rejects_invalid_samples() {
    let mut replay = current_replay_artifact();
    let sample = ReplayPoseSample {
        clip: "planted_start_w_rifle".into(),
        phase: 21121,
        weight: u16::MAX,
    };
    replay.frames[0].players[0].pose = Some(ReplayPose {
        samples: vec![sample],
        aim: Some(ReplayAim {
            yaw: 29123,
            pitch: 33416,
            weapon_drop: 196,
        }),
        velocity: Some([-55.875, 32.0, 0.0]),
        fire: Some(ReplayPoseSample {
            clip: "shoot_ak".into(),
            phase: 44_211,
            weight: u16::MAX,
        }),
    });
    let good = serde_json::to_value(&replay).unwrap();
    assert_eq!(
        serde_json::from_value::<ReplayArtifact>(good.clone()).unwrap(),
        replay
    );
    let one = json!([["idle_rifle", 23, 65535]]);
    for pose in [
        json!([[], null, null, null]),
        json!([
            vec![("idle_rifle", 1, 1); REPLAY_MAX_POSE_SAMPLES + 1],
            null,
            null,
            null
        ]),
        json!([[["../run_e_rifle", 0, 65535]], null, null, null]),
        json!([[["walk_n_rifle", 23, 0]], null, null, null]),
        json!([one, [1, 0, 2048], null, null]),
        json!([one, null, 0, ["run_e_rifle", 1, 1]]),
    ] {
        let mut invalid = good.clone();
        invalid["frames"]["samples"][0]["players"][0]["pose"] = pose;
        assert!(serde_json::from_value::<ReplayArtifact>(invalid).is_err());
    }
}

#[test]
fn whole_replay_caps_nested_lists_during_decode() {
    let good = serde_json::to_value(current_replay_artifact()).unwrap();
    for (list, limit) in [
        ("players", 64),
        ("projectiles", 512),
        ("flames", REPLAY_MAX_FLAMES),
    ] {
        let mut payload = good.clone();
        let sample = &mut payload["frames"]["samples"][0];
        let entries = if list == "flames" {
            &mut sample["projectiles"][0][list]
        } else {
            &mut sample[list]
        };
        *entries = json!(vec![entries[0].clone(); limit + 1]);
        let error = serde_json::from_value::<ReplayArtifact>(payload).unwrap_err();
        assert!(error.to_string().contains(&format!("at most {limit}")));
    }
}

#[test]
fn whole_replay_interns_inventory_and_keeps_unobserved_equipment_distinct() {
    let mut replay = current_replay_artifact();
    let empty = ReplayInventory {
        weapons: vec![],
        glove: None,
        mesh_group_mask: None,
    };
    let equipped = ReplayInventory {
        weapons: vec![ReplayInventoryItem {
            item: 7,
            active: true,
            attributes: vec![[113, 500]],
            name: Some("名前".into()),
        }],
        glove: None,
        mesh_group_mask: Some("2".into()),
    };
    for (offset, inventory) in [(1, &empty), (2, &equipped), (3, &equipped)] {
        let mut frame = replay.frames[0].clone();
        frame.tick += offset;
        frame.players[0].inventory = Some(Arc::new(inventory.clone()));
        replay.frames.push(frame);
    }
    let encoded = serde_json::to_value(&replay).unwrap();
    assert_eq!(encoded["frames"]["inventories"], json!([empty, equipped]));
    let samples = encoded["frames"]["samples"].as_array().unwrap();
    assert!(samples[0]["players"][0].get("inventory").is_none());
    for (sample, index) in samples[1..].iter().zip([0, 1, 1, 2]) {
        assert_eq!(sample["players"][0]["inventory"], json!(index));
    }
    let decoded: ReplayArtifact = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded, replay);
    assert!(!Arc::ptr_eq(
        replay.frames[2].players[0].inventory.as_ref().unwrap(),
        replay.frames[3].players[0].inventory.as_ref().unwrap(),
    ));
    assert!(Arc::ptr_eq(
        decoded.frames[2].players[0].inventory.as_ref().unwrap(),
        decoded.frames[3].players[0].inventory.as_ref().unwrap(),
    ));
    assert_eq!(
        serde_json::to_vec(&decoded).unwrap(),
        serde_json::to_vec(&replay).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&replay.frames[2]).unwrap()["players"][0]["inventory"],
        json!(equipped)
    );
    for reference in [json!(2), json!(null), json!(empty)] {
        let mut broken = encoded.clone();
        broken["frames"]["samples"][0]["players"][0]["inventory"] = reference;
        assert!(serde_json::from_value::<ReplayArtifact>(broken).is_err());
    }
    let mut invalid = encoded;
    invalid["frames"]["inventories"][1]["weapons"][0]["item"] = json!(0);
    assert!(serde_json::from_value::<ReplayArtifact>(invalid).is_err());
}
