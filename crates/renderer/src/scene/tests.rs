//! Unit tests for `scene` snapshot JSON deserialization and cosmetic wire formats.

use super::*;

#[test]
fn kill_event_round_trips_native_ragdoll_fields_in_camel_case() {
    let json = serde_json::json!({
        "kind": "kill", "tick": 256.0, "victimId": "t1", "weapon": "ak47",
        "headshot": true, "hitgroup": 1, "deathYaw": 90.0, "forceBone": 7,
        "ragdollOrigin": [10.0, 20.0, 30.0], "impactPosition": [10.0, 20.0, 98.0],
        "ragdollForce": [0.0, -25000.0, 0.0], "ragdollVelocity": [0.0, 40.0, 0.0]
    });
    let event: RenderCombatEvent = serde_json::from_value(json.clone()).unwrap();
    let output = serde_json::to_value(&event).unwrap();
    for (key, value) in json.as_object().unwrap() {
        assert_eq!(&output[key], value, "{key}");
    }
    let short: RenderCombatEvent = serde_json::from_value(serde_json::json!({
        "kind": "kill", "tick": 256.0, "victimId": "t1"
    })).unwrap();
    assert!(matches!(short, RenderCombatEvent::Kill {
        force_bone: None, ragdoll_origin: None, impact_position: None, ..
    }));
}

#[test]
fn deserializes_ts_native_scene_frame_snapshot_with_charm_glove_drops_events_flash_and_decals() {
    let json = r#"{
        "tick": 1280,
        "tickRate": 64,
        "roundNumber": 3,
        "flashMode": "observer",
        "mode": "camera",
        "selectedPlayerId": "p1",
        "showPlayers": true,
        "showUtilities": true,
        "showBomb": true,
        "cutaway": false,
        "cameraAspectRatio": 1.7777778,
        "cameraPose": null,
        "cameraPath": [],
        "players": [
            {
                "id": "p1",
                "team": "CT",
                "alive": true,
                "position": [100.0, 200.0, 16.0],
                "yaw": 45.0,
                "pitch": -5.0,
                "duck": 0.0,
                "health": 100,
                "weapon": "weapon_ak47",
                "hasC4": false,
                "flashAlpha": 255.0,
                "flashMaxAlpha": 255.0,
                "flashDuration": 4.2,
                "flashRemaining": 2.8,
                "flashOnsetTick": 1190.0,
                "flashCaptureOnsetTick": 1296.0,
                "glove": {
                    "itemDef": 5030,
                    "paint": { "kit": 10037, "seed": 42, "wear": 0.12 }
                },
                "weaponItemDef": 7,
                "weaponCharm": {
                    "charmId": 24,
                    "seed": 777,
                    "offset": [4.0, 0.5, 1.5]
                },
                "inventory": [
                    {
                        "itemDef": 7,
                        "active": true,
                        "charm": {
                            "charmId": 24,
                            "seed": 777,
                            "offset": [4.0, 0.5, 1.5]
                        }
                    }
                ]
            }
        ],
        "utilities": [],
        "tracers": [],
        "bomb": {
            "position": [500.0, -100.0, 64.0],
            "phase": "planted",
            "plantedAtTick": 900.0,
            "explodeAtTick": 3460.0,
            "holderId": null
        },
        "dynamicProps": [],
        "droppedWeapons": [
            {
                "id": "drop:1200:p2:7",
                "itemDef": 7,
                "weapon": "weapon_ak47",
                "position": [120.0, 210.0, 17.25],
                "angles": [0.0, 135.0, 0.0],
                "paint": { "kit": 180, "seed": 99, "wear": 0.08 }
            }
        ],
        "events": [
            {
                "kind": "breakable",
                "tick": 1278.0,
                "entityIndex": 42,
                "position": [250.0, 50.0, 96.0],
                "halfExtents": [16.0, 4.0, 32.0]
            },
            {
                "kind": "bomb",
                "tick": 1280.0,
                "event": "exploded",
                "position": [500.0, -100.0, 64.0]
            }
        ],
        "roundDecalEvents": [
            {
                "kind": "impact",
                "tick": 800.0,
                "start": [0.0, 0.0, 64.0],
                "end": [200.0, 0.0, 64.0]
            },
            {
                "kind": "hurt",
                "tick": 820.0,
                "victimId": "p2",
                "attackerId": "p1",
                "damage": 27.0,
                "hitgroup": 2,
                "headshot": false,
                "armorDamage": 4.0
            },
            {
                "kind": "kill",
                "tick": 830.0,
                "victimId": "p2",
                "attackerId": "p1",
                "headshot": true,
                "hitgroup": 1
            },
            {
                "kind": "grenadeDetonate",
                "tick": 1100.0,
                "grenade": "hegrenade",
                "position": [300.0, 150.0, 16.0]
            }
        ],
        "roundDecalRevision": 4
    }"#;

    let snap: SceneFrameSnapshot =
        serde_json::from_str(json).expect("TS NativeSceneFrameSnapshot JSON must deserialize");
    assert_eq!(snap.round_number, Some(3));
    assert_eq!(snap.flash_mode, Some(RenderFlashMode::Observer));
    assert_eq!(snap.round_decal_revision, Some(4));
    assert_eq!(snap.round_decal_events.len(), 4);
    assert_eq!(snap.dropped_weapons.len(), 1);
    assert_eq!(snap.dropped_weapons[0].item_def, Some(7));
    assert_eq!(snap.dropped_weapons[0].angles, [0.0, 135.0, 0.0]);
    assert_eq!(
        snap.dropped_weapons[0].paint.as_ref().map(|p| p.kit),
        Some(180)
    );

    let p = &snap.players[0];
    assert_eq!(p.flash_max_alpha, 255.0);
    assert_eq!(p.flash_remaining, 2.8);
    assert_eq!(p.flash_onset_tick, Some(1190.0));
    assert_eq!(p.flash_capture_onset_tick, Some(1296.0));

    let charm = p
        .weapon_charm
        .as_ref()
        .expect("weapon charm deserialized via charmId/offset");
    assert_eq!(charm.id, 24);
    assert_eq!(charm.seed, 777);
    assert_eq!(charm.anchor, Some([4.0, 0.5, 1.5]));

    let inv_charm = p.inventory[0]
        .charm
        .as_ref()
        .expect("inventory charm deserialized");
    assert_eq!(inv_charm.id, 24);
    assert_eq!(inv_charm.seed, 777);

    let glove = p.glove.as_ref().expect("glove deserialized");
    assert_eq!(glove.item_def, 5030);
    assert_eq!(
        glove.resolved_paint(),
        vibe_cs_source_assets::PaintSpec {
            kit: 10037,
            seed: 42,
            wear: 0.12,
        }
    );
    assert_eq!(glove.paint_kit, 10037);
    assert_eq!(glove.seed, 42);
    assert!((glove.wear - 0.12).abs() < 1e-6);

    assert_eq!(snap.events.len(), 2);
    assert!(matches!(
        &snap.events[0],
        RenderCombatEvent::Breakable {
            entity_index: 42,
            half_extents: Some([16.0, 4.0, 32.0]),
            ..
        }
    ));
    assert!(matches!(
        &snap.events[1],
        RenderCombatEvent::Bomb { event, .. } if event == "exploded"
    ));

    // Verify direct `id` / `anchor` and flat glove fields also deserialize cleanly.
    let flat_charm: RenderCharmState =
        serde_json::from_str(r#"{"id": 9, "anchor": [1.0, 2.0, 3.0]}"#).expect("direct id");
    assert_eq!(flat_charm.id, 9);
    assert_eq!(flat_charm.seed, 0);
    assert_eq!(flat_charm.anchor, Some([1.0, 2.0, 3.0]));

    let flat_glove: RenderGloveState =
        serde_json::from_str(r#"{"itemDef": 5031, "paintKit": 10040, "seed": 5, "wear": 0.25}"#)
            .expect("flat glove");
    assert_eq!(
        flat_glove.resolved_paint(),
        vibe_cs_source_assets::PaintSpec {
            kit: 10040,
            seed: 5,
            wear: 0.25,
        }
    );

    let in_eye: RenderFlashMode = serde_json::from_str(r#""inEye""#).expect("inEye");
    assert_eq!(in_eye, RenderFlashMode::InEye);
    let in_eye_kebab: RenderFlashMode = serde_json::from_str(r#""in-eye""#).expect("in-eye");
    assert_eq!(in_eye_kebab, RenderFlashMode::InEye);

    // Contract: aimPunch, viewPunch, hex meshGroupMask ("10" == 0x10), and smoke RLE bytes.
    let extra_player: RenderPlayerState = serde_json::from_str(
        r#"{
            "id": "p2",
            "team": "CT",
            "alive": true,
            "position": [0.0, 0.0, 0.0],
            "yaw": 0.0,
            "pitch": 0.0,
            "duck": 0.0,
            "health": 100,
            "weapon": "weapon_ak47",
            "hasC4": false,
            "meshGroupMask": "10",
            "aimPunch": [1.5, -2.25],
            "viewPunch": [3.0, 4.0, -0.5]
        }"#,
    )
    .expect("extra player");
    assert_eq!(extra_player.mesh_group_mask, Some(16));
    assert_eq!(extra_player.aim_punch, [1.5, -2.25]);
    assert_eq!(extra_player.view_punch, [3.0, 4.0, -0.5]);
}
