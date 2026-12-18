use std::collections::HashMap;

use serde_json::json;
use vibe_cs_domain::{EventKind, ReplayFrame, ReplayProjectile};

use super::{
    event, frames_at, inferno_sample, named_grenade, utility_frames, utility_frames_with_flames,
};
use crate::{
    replay::{apply_replay_state, he_detonations, round_boundary},
    replay_projectiles::{InfernoFlames, InfernoSample, SmokeEvidence, SmokeVolume, TickEntity},
};

#[test]
fn he_prefix_keeps_original_tick_and_deduplicates_only_identical_events() {
    let mut e = named_grenade("hegrenade_detonate", 100, [1., 2., 3.]);
    e.detail = serde_json::json!({"entityid":148});
    let mut other = e.clone();
    other.detail = serde_json::json!({"entityid":149});
    let events = [other, e.clone(), e.clone()];
    let retained = he_detonations(&events, 420, 430, 64.).unwrap();
    assert_eq!(
        retained
            .iter()
            .map(|r| (r.tick, r.entity_id))
            .collect::<Vec<_>>(),
        [(100, 148), (100, 149)]
    );
    assert_eq!(he_detonations(&events, 421, 431, 64.).unwrap(), Vec::new());
    let mut conflict = e.clone();
    conflict.position = Some([0.; 3]);
    assert!(he_detonations(&[e, conflict], 100, 100, 64.).is_err());
}

#[test]
fn smoke_color_is_retained_independently_of_voxel_evidence() {
    let mut start = named_grenade("smokegrenade_detonate", 16, [0.0; 3]);
    let mut end = named_grenade("smokegrenade_expired", 32, [0.0; 3]);
    start.detail = json!({"entityid": 42});
    end.detail = start.detail.clone();
    let mut frames = [16, 24].map(|tick| ReplayFrame {
        weapon_fires: Vec::new(),
        tick,
        players: Vec::new(),
        projectiles: Vec::new(),
        bomb: None,
    });
    let smoke = SmokeEvidence {
        colors: HashMap::from([
            (
                TickEntity {
                    tick: 16,
                    entity: 42,
                },
                [180, 129, 50],
            ),
            (
                TickEntity {
                    tick: 24,
                    entity: 55,
                },
                [75, 127, 155],
            ),
        ]),
        ..SmokeEvidence::default()
    };
    apply_replay_state(&mut frames, &[start, end], &InfernoFlames::new(), &smoke).unwrap();
    assert_eq!(frames[0].projectiles[0].smoke_color, Some([180, 129, 50]));
    assert!(frames[0].projectiles[0].smoke_field.is_none());
    assert!(frames[1].projectiles[0].smoke_color.is_none());
}

#[test]
fn unavailable_smoke_does_not_reuse_the_previous_density() {
    let mut start = named_grenade("smokegrenade_detonate", 16, [0.0; 3]);
    let mut end = named_grenade("smokegrenade_expired", 32, [0.0; 3]);
    start.detail = json!({"entityid": 42});
    end.detail = start.detail.clone();
    let mut frames = [16, 20, 24, 28].map(|tick| ReplayFrame {
        weapon_fires: Vec::new(),
        tick,
        players: Vec::new(),
        projectiles: Vec::new(),
        bomb: None,
    });
    let key = vibe_cs_domain::ReplaySmokeKeyframe {
        tick: 16,
        server_tick: 116,
        cells: vec![1, 0, 2, 0, 255, 255],
    };
    let empty_key = vibe_cs_domain::ReplaySmokeKeyframe {
        tick: 24,
        server_tick: 124,
        cells: Vec::new(),
    };
    let observed = |tick, field| SmokeVolume {
        origin: [0.0; 3],
        field,
        serial: 4,
        owner: None,
        observed_until: tick,
    };
    let smoke = SmokeEvidence {
        volumes: HashMap::from([(
            42,
            [
                (16, observed(16, Some([key.clone()].into()))),
                (20, observed(20, None)),
                (24, observed(28, Some([empty_key.clone()].into()))),
            ]
            .into_iter()
            .collect(),
        )]),
        ..SmokeEvidence::default()
    };
    apply_replay_state(&mut frames, &[start, end], &InfernoFlames::new(), &smoke).unwrap();
    let densities = frames.map(|frame| frame.projectiles[0].smoke_field.clone());
    assert_eq!(densities[0].as_deref(), Some([key].as_slice()));
    assert!(densities[1].is_none());
    assert_eq!(densities[2].as_deref(), Some([empty_key].as_slice()));
    assert_eq!(densities[2], densities[3]);
}

#[test]
fn grenade_coordinates_do_not_relocate_the_thrower() {
    let frames = utility_frames(&[event(EventKind::Grenade, 20, Some([4.0, 5.0, 6.0]))]).unwrap();

    assert_eq!(frames[0].players, [] as [vibe_cs_domain::ReplayPlayer; 0]);
    assert!(
        frames[0].projectiles[0]
            .position
            .into_iter()
            .zip([4.0, 5.0, 6.0])
            .all(|(actual, expected)| (actual - expected).abs() < f64::EPSILON)
    );
}

#[test]
fn explicit_effect_lifecycles_span_only_evidenced_frames() {
    let position = [40.0, 50.0, 6.0];
    let frames = utility_frames(&[
        named_grenade("smokegrenade_detonate", 10, position),
        event(EventKind::Damage, 15, Some([1.0, 2.0, 3.0])),
        named_grenade("smokegrenade_expired", 20, position),
        event(EventKind::Damage, 25, Some([2.0, 3.0, 4.0])),
    ])
    .unwrap();

    assert_eq!(frames[0].projectiles[0].kind, "smoke");
    assert_eq!(frames[1].projectiles[0].kind, "smoke");
    assert_eq!(
        frames[2].projectiles,
        [] as [vibe_cs_domain::ReplayProjectile; 0]
    );
    assert_eq!(
        frames[3].projectiles,
        [] as [vibe_cs_domain::ReplayProjectile; 0]
    );
}

#[test]
fn network_inferno_carries_only_observed_burning_samples_across_round_boundaries() {
    let burning = InfernoFlames::from([
        (
            TickEntity {
                tick: 10,
                entity: 352,
            },
            inferno_sample(9, 8, vec![[0.0, 3.0, 0.0]]),
        ),
        (
            TickEntity {
                tick: 18,
                entity: 352,
            },
            inferno_sample(9, 8, vec![[1.0, 3.0, 0.0]]),
        ),
        (
            TickEntity {
                tick: 34,
                entity: 352,
            },
            inferno_sample(9, 8, vec![[2.0, 3.0, 0.0]]),
        ),
        (
            TickEntity {
                tick: 42,
                entity: 352,
            },
            inferno_sample(10, 40, vec![[5.0, 0.0, 0.0]]),
        ),
        (
            TickEntity {
                tick: 50,
                entity: 352,
            },
            inferno_sample(10, 40, vec![[5.0, 0.0, 0.0], [6.0, 2.0, 2.0]]),
        ),
    ]);
    let events = [
        round_boundary(15, 64.0).unwrap(),
        round_boundary(37, 64.0).unwrap(),
    ];
    let mut whole = frames_at(&[2, 10, 18, 26, 34, 42, 50, 58]);
    apply_replay_state(&mut whole, &events, &burning, &SmokeEvidence::default()).unwrap();
    let before_reset = &whole[2].projectiles[0];
    assert_eq!(before_reset.id, "inferno-volume:352:9");
    assert_eq!((before_reset.start_tick, before_reset.end_tick), (8, 18));
    assert_eq!(before_reset.owner_id, None);
    assert_eq!(before_reset.position, [0.0, 3.0, 0.0]);
    assert_eq!(before_reset.flames, vec![[1.0, 3.0, 0.0]]);
    assert!(whole[3].projectiles.is_empty() && whole[4].projectiles.is_empty());
    assert_eq!(whole[5].projectiles[0].id, "inferno-volume:352:10");
    assert_eq!(whole[7].projectiles, [] as [ReplayProjectile; 0]);

    let mut selected = frames_at(&[18, 26, 34, 42, 50]);
    apply_replay_state(&mut selected, &events, &burning, &SmokeEvidence::default()).unwrap();
    let clipped = &selected[0].projectiles[0];
    assert_eq!(clipped.id, before_reset.id);
    assert_eq!((clipped.start_tick, clipped.end_tick), (8, 18));
    assert!(selected[1].projectiles.is_empty() && selected[2].projectiles.is_empty());
    assert_eq!(selected[3].projectiles[0], whole[5].projectiles[0]);
}

#[test]
fn inferno_network_fallback_retains_metadata_from_the_observed_start_event() {
    let mut start = named_grenade("inferno_startburn", 10, [4.0, 5.0, 6.0]);
    start.actor = Some("76561197960265729".to_owned());
    start.detail = json!({"entityid": 352, "radius": 124});
    let burning = InfernoFlames::from([
        (
            TickEntity {
                tick: 10,
                entity: 352,
            },
            inferno_sample(42, 10, vec![[1.0, 2.0, 3.0]]),
        ),
        (
            TickEntity {
                tick: 18,
                entity: 352,
            },
            inferno_sample(42, 10, vec![[1.0, 2.0, 3.0], [4.0, 4.0, 3.0]]),
        ),
    ]);
    let mut frames = frames_at(&[10, 18, 26]);
    apply_replay_state(&mut frames, &[start], &burning, &SmokeEvidence::default()).unwrap();
    assert_eq!(frames[0].projectiles.len(), 1);
    let fire = &frames[1].projectiles[0];
    assert_eq!(fire.id, "inferno-volume:352:42");
    assert_eq!(fire.owner_id.as_deref(), Some("76561197960265729"));
    assert_eq!(fire.position, [4.0, 5.0, 6.0]);
    assert_eq!(fire.radius, Some(124.0));
    assert_eq!((fire.start_tick, fire.end_tick), (10, 18));
    assert_eq!(frames[2].projectiles, [] as [ReplayProjectile; 0]);
}

#[test]
fn paired_inferno_expiry_prevents_disjoint_samples_from_reopening_the_effect() {
    let position = [4.0, 5.0, 6.0];
    let mut start = named_grenade("inferno_startburn", 10, position);
    start.detail = json!({"entityid": 352});
    let mut expire = named_grenade("inferno_expire", 24, position);
    expire.detail = json!({"entityid": 352});
    let burning = InfernoFlames::from([
        (
            TickEntity {
                tick: 10,
                entity: 352,
            },
            inferno_sample(42, 10, vec![position]),
        ),
        (
            TickEntity {
                tick: 18,
                entity: 352,
            },
            inferno_sample(42, 10, vec![position]),
        ),
        (
            TickEntity {
                tick: 34,
                entity: 352,
            },
            inferno_sample(42, 10, vec![position]),
        ),
    ]);
    let mut frames = frames_at(&[10, 18, 26, 34]);
    apply_replay_state(
        &mut frames,
        &[start, expire],
        &burning,
        &SmokeEvidence::default(),
    )
    .unwrap();

    assert_eq!(frames[0].projectiles[0].id, "effect:inferno:id:352:10");
    assert_eq!(frames[1].projectiles[0].end_tick, 23);
    assert!(frames[2..].iter().all(|frame| frame.projectiles.is_empty()));
}

#[test]
fn inferno_effects_project_the_networked_weapon_and_keep_unknown_types_generic() {
    let mut burning = InfernoFlames::new();
    for (entity, incendiary) in [(41, Some(false)), (42, Some(true)), (43, None)] {
        burning.insert(
            TickEntity { tick: 10, entity },
            InfernoSample {
                incendiary,
                ..inferno_sample(1, 10, vec![[0.0; 3]])
            },
        );
    }
    let mut frames = frames_at(&[10]);
    apply_replay_state(&mut frames, &[], &burning, &SmokeEvidence::default()).unwrap();
    let kinds = frames[0]
        .projectiles
        .iter()
        .map(|item| item.kind.as_str())
        .collect::<Vec<_>>();
    assert_eq!(kinds, ["incendiary", "inferno", "molotov"]);
}

#[test]
fn inferno_effects_carry_the_burning_flames_of_their_entity_at_each_frame_tick() {
    let position = [4.0, 5.0, 6.0];
    let mut start = named_grenade("inferno_startburn", 10, position);
    start.detail = json!({"entityid": 109});
    let mut expire = named_grenade("inferno_expire", 30, position);
    expire.detail = json!({"entityid": 109});
    let mut smoke = named_grenade("smokegrenade_detonate", 20, position);
    smoke.detail = json!({"entityid": 109});
    let burning = InfernoFlames::from([
        (
            TickEntity {
                tick: 10,
                entity: 109,
            },
            inferno_sample(1, 10, vec![[1.0, 2.0, 3.0]]),
        ),
        (
            TickEntity {
                tick: 20,
                entity: 109,
            },
            inferno_sample(1, 10, vec![[1.0, 2.0, 3.0], [9.0, 8.0, 7.0]]),
        ),
        (
            TickEntity {
                tick: 20,
                entity: 110,
            },
            inferno_sample(2, 20, vec![[0.0; 3]]),
        ),
    ]);
    let frames = utility_frames_with_flames(&[start, smoke, expire], &burning).unwrap();
    let inferno = |frame: &ReplayFrame| {
        frame
            .projectiles
            .iter()
            .find(|effect| effect.id == "effect:inferno:id:109:10")
            .map(|effect| effect.flames.clone())
    };
    assert_eq!(inferno(&frames[0]), Some(vec![[1.0, 2.0, 3.0]]));
    assert_eq!(
        inferno(&frames[1]),
        Some(vec![[1.0, 2.0, 3.0], [9.0, 8.0, 7.0]])
    );
    assert!(
        frames[1]
            .projectiles
            .iter()
            .filter(|effect| effect.kind != "inferno")
            .all(|effect| effect.flames.is_empty())
    );
}

#[test]
fn unmatched_persistent_effect_is_event_only() {
    let frames =
        utility_frames(&[named_grenade("inferno_startburn", 10, [4.0, 5.0, 6.0])]).unwrap();

    assert_eq!(frames[0].projectiles[0].kind, "inferno_event");
    assert_eq!(frames[0].tick, 10);
}

#[test]
fn persistent_effects_never_pair_across_round_boundaries() {
    let position = [4.0, 5.0, 6.0];
    let mut start = named_grenade("smokegrenade_detonate", 10, position);
    start.detail = json!({"entityid": 319});
    let mut next_round = event(EventKind::RoundStart, 20, None);
    next_round.actor = None;
    next_round.target = None;
    let mut expired = named_grenade("smokegrenade_expired", 30, position);
    expired.detail = json!({"entityid": 319});

    let frames = utility_frames(&[
        start,
        next_round,
        expired,
        event(EventKind::Damage, 40, Some([1.0, 2.0, 3.0])),
    ])
    .expect("bounded utility replay");

    assert_eq!(frames[0].tick, 10);
    assert_eq!(frames[0].projectiles[0].kind, "smoke_event");
    assert!(
        frames
            .iter()
            .skip(1)
            .all(|frame| frame.projectiles.is_empty())
    );
}

#[test]
fn instantaneous_effect_uses_evidenced_tick_rate_window() {
    let frames = utility_frames(&[
        named_grenade("flashbang_detonate", 64, [4.0, 5.0, 6.0]),
        event(EventKind::Damage, 80, Some([1.0, 2.0, 3.0])),
        event(EventKind::Damage, 81, Some([2.0, 3.0, 4.0])),
    ])
    .unwrap();

    assert_eq!(frames[0].projectiles[0].kind, "flash");
    assert_eq!(frames[1].projectiles[0].kind, "flash");
    assert_eq!(
        frames[2].projectiles,
        [] as [vibe_cs_domain::ReplayProjectile; 0]
    );
}

#[test]
fn bomb_state_reuses_planted_position_and_resets_next_round() {
    let planted = [12.0, 24.0, 3.0];
    let mut round_start = event(EventKind::RoundStart, 30, None);
    round_start.actor = None;
    round_start.target = None;
    let frames = utility_frames(&[
        event(EventKind::BombPlant, 10, Some(planted)),
        event(EventKind::BombDefuse, 20, None),
        round_start,
        named_grenade("hegrenade_detonate", 35, [2.0, 3.0, 4.0]),
    ])
    .unwrap();

    assert_eq!(frames[0].bomb.as_ref().unwrap().state, "planted");
    assert_eq!(frames[1].bomb.as_ref().unwrap().state, "defused");
    assert!(
        frames[1]
            .bomb
            .as_ref()
            .unwrap()
            .position
            .into_iter()
            .zip(planted)
            .all(|(actual, expected)| (actual - expected).abs() < f64::EPSILON)
    );
    assert!(frames.last().unwrap().bomb.is_none());
    assert_eq!(
        frames.last().unwrap().players,
        [] as [vibe_cs_domain::ReplayPlayer; 0]
    );
}

#[test]
fn bomb_completion_without_a_planted_position_does_not_invent_one() {
    let mut exploded = event(EventKind::BombExplode, 10, Some([40.0, 50.0, 6.0]));
    exploded.actor = None;
    exploded.target = None;
    exploded.detail = json!({"user_X": 40.0, "user_Y": 50.0, "user_Z": 6.0});

    let frames = utility_frames(&[
        exploded,
        named_grenade("hegrenade_detonate", 20, [2.0, 3.0, 4.0]),
    ])
    .expect("effect evidence remains replayable");

    assert!(frames.iter().all(|frame| frame.bomb.is_none()));
}
