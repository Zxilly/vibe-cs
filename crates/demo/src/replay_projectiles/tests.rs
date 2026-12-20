use demoparser::second_pass::{
    game_events::{EventField, GameEvent},
    variants::Variant,
};

use super::*;

fn sample(tick: u64, serial: u64) -> Sample {
    Sample {
        tick,
        entity: 42,
        serial,
        owner: Some("76561198000000000".to_owned()),
        kind: "smoke".to_owned(),
        position: [0.0; 3],
        angles: None,
    }
}

#[test]
fn native_inferno_expiry_bounds_even_round_trimmed_samples() {
    let event = |name: &str, tick| GameEvent {
        name: name.to_owned(),
        fields: vec![EventField {
            name: "entityid".to_owned(),
            data: Some(Variant::I32(352)),
        }],
        tick,
    };
    let mut samples: InfernoFlames = [
        (23, 352),
        (24, 352),
        (25, 352),
        (26, 353),
        (37, 352),
        (38, 352),
    ]
    .into_iter()
    .map(|(tick, entity)| {
        (
            TickEntity { tick, entity },
            InfernoSample {
                serial: 42,
                incendiary: None,
                start_tick: None,
                positions: vec![[0.0; 3]],
            },
        )
    })
    .collect();
    apply_native_inferno_boundaries(
        &mut samples,
        &[
            event("inferno_expire", 24),
            event("inferno_startburn", 24),
            event("inferno_startburn", 10),
            event("inferno_expire", 30),
            event("inferno_startburn", 38),
        ],
    );
    assert_eq!(
        samples.keys().copied().collect::<Vec<_>>(),
        [
            TickEntity {
                tick: 23,
                entity: 352
            },
            TickEntity {
                tick: 25,
                entity: 352
            },
            TickEntity {
                tick: 26,
                entity: 353
            },
            TickEntity {
                tick: 38,
                entity: 352
            },
        ]
    );
    assert_eq!(
        samples[&TickEntity {
            tick: 23,
            entity: 352
        }]
            .start_tick,
        Some(10)
    );
    assert_eq!(
        samples[&TickEntity {
            tick: 25,
            entity: 352
        }]
            .start_tick,
        Some(24)
    );
    assert_eq!(
        samples[&TickEntity {
            tick: 26,
            entity: 353
        }]
            .start_tick,
        None
    );
    assert_eq!(
        samples[&TickEntity {
            tick: 38,
            entity: 352
        }]
            .start_tick,
        Some(38)
    );
}

#[test]
fn reused_entity_slots_remain_distinct_trajectories() {
    let mut airborne = sample(16, 1);
    airborne.angles = Some([-75.5, -148.25, 167.875]);
    let frames = materialize(
        vec![sample(8, 1), airborne, sample(24, 2), sample(32, 2)],
        &[],
    )
    .unwrap();
    assert_eq!(frames[&16][0].angles, Some([-75.5, -148.25, 167.875]));
    assert!(frames[&24][0].angles.is_none());
    assert_eq!(frames[&8][0].id, frames[&16][0].id);
    assert_ne!(frames[&16][0].id, frames[&24][0].id);
    assert_eq!(
        (frames[&24][0].start_tick, frames[&24][0].end_tick),
        (24, 32)
    );
    assert!(materialize(vec![sample(8, 1), sample(8, 1)], &[]).is_err());
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR"]
fn real_mirage_samples_preserve_ground_fire_identity() {
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(root.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
    let ticks = [82_400, 82_712, 82_755, 121_570];
    let (flights, flames, _) =
        collect_samples(&bytes, &ticks, &ParseCancellation::default(), 100_000).unwrap();
    // yuurih's incendiary after many preceding inferno rows. Each flame must
    // occupy a slot in the optional rotation column to keep these aligned.
    let angles = flights
        .iter()
        .find(|sample| sample.tick == 121_570 && sample.entity == 370)
        .unwrap()
        .angles
        .unwrap();
    for (actual, expected) in angles
        .into_iter()
        .zip([-75.485_344, -148.217_24, 167.915_04])
    {
        assert!((actual - expected).abs() < 0.001);
    }
    // The corresponding grenade_thrown events identify TeSeS's incendiary at 82063
    // and FalleN's Molotov at 82238. Both ground effects coexist at tick 82400.
    assert_eq!(
        flames[&TickEntity {
            tick: 82_400,
            entity: 333
        }]
            .incendiary,
        Some(true)
    );
    for &tick in &ticks[..3] {
        assert_eq!(
            flames[&TickEntity { tick, entity: 201 }].incendiary,
            Some(false)
        );
    }
}

#[test]
#[ignore = "requires VIBE_CS_REAL_DEMO_DIR"]
fn real_projectile_collection_obeys_the_shared_zero_row_budget() {
    let root = std::path::PathBuf::from(std::env::var_os("VIBE_CS_REAL_DEMO_DIR").unwrap());
    let bytes = std::fs::read(root.join("furia-vs-falcons-m1-mirage.dem")).unwrap();
    let error =
        collect_samples(&bytes, &[50_000, 60_000], &ParseCancellation::default(), 0).unwrap_err();
    assert!(
        matches!(error, DemoError::ParserResourceLimit { .. }),
        "{error}"
    );
}
