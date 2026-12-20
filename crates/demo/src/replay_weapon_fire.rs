//! Discrete events keep their server tick even when player snapshots use a coarser cadence.
use std::collections::HashMap;

use demoparser::second_pass::{game_events::GameEvent, variants::Variant};
use vibe_cs_domain::{REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayFireRay, ReplayWeaponFire};

use crate::{
    DemoError, DemoResult,
    replay_combat::{event_bool, event_field, event_unsigned},
};

// Game events use internal names; the parser item table contains display names (e.g. "USP-S").
// Use the event rather than the active entity, which may change on the same tick.
pub(crate) fn firearm(name: &str) -> Option<u16> {
    Some(match name.strip_prefix("weapon_").unwrap_or(name) {
        "deagle" => 1,
        "elite" => 2,
        "fiveseven" => 3,
        "glock" => 4,
        "ak47" => 7,
        "aug" => 8,
        "awp" => 9,
        "famas" => 10,
        "g3sg1" => 11,
        "galilar" => 13,
        "m249" => 14,
        "m4a1" => 16,
        "mac10" => 17,
        "p90" => 19,
        "mp5sd" => 23,
        "ump45" => 24,
        "xm1014" => 25,
        "bizon" => 26,
        "mag7" => 27,
        "negev" => 28,
        "sawedoff" => 29,
        "tec9" => 30,
        "taser" => 31,
        "hkp2000" => 32,
        "mp7" => 33,
        "mp9" => 34,
        "nova" => 35,
        "p250" => 36,
        "scar20" => 38,
        "sg556" => 39,
        "ssg08" => 40,
        "m4a1_silencer" => 60,
        "usp_silencer" => 61,
        "cz75a" => 63,
        "revolver" => 64,
        _ => return None,
    })
}

// Four draws of the shuffled Park-Miller stream. The packet seed advances
// once per bullet and the stream takes the magnitude of the signed seed.
fn spread_draws(seed: u32) -> [f32; 4] {
    const MODULUS: u32 = 2_147_483_647;
    let mut state = i32::from_le_bytes(seed.wrapping_add(1).to_le_bytes()).unsigned_abs();
    state = (state % MODULUS).max(1);
    let mut next = || {
        state = u32::try_from(16_807 * u64::from(state) % u64::from(MODULUS)).unwrap();
        state
    };
    let mut table = [0; 32];
    for _ in 0..8 {
        next();
    }
    for slot in table.iter_mut().rev() {
        *slot = next();
    }
    let mut previous = table[0];
    std::array::from_fn(|_| {
        let slot = (previous >> 26) as usize;
        previous = std::mem::replace(&mut table[slot], next());
        #[allow(clippy::cast_possible_truncation)]
        let draw = (f64::from(previous) / f64::from(MODULUS)).min(1.0 - 1.2e-7) as f32;
        draw
    })
}

fn fire_ray(event: &GameEvent) -> Option<ReplayFireRay> {
    let field = |name| match event_field(event, name)? {
        Variant::F32(v) => Some(*v),
        _ => None,
    };
    let Variant::VecXYZ(origin) = event_field(event, "start")? else {
        return None;
    };
    let mut ray = ReplayFireRay {
        origin: *origin,
        pitch: field("pitch")?,
        yaw: field("yaw")?,
    };
    if let Some(seed) = event_unsigned(event, "seed") {
        // The inaccuracy disk draws radius then angle. The spread disk
        // draws them in reverse order. Rotate both in the packet's aim plane.
        let [r, a, b, s] = spread_draws(seed);
        let r = r * field("inaccuracy").unwrap_or_default();
        let s = s * field("spread").unwrap_or_default();
        let roll = field("roll").unwrap_or_default().to_radians();
        let (sa, ca) = (a * std::f32::consts::TAU - roll).sin_cos();
        let (sb, cb) = (b * std::f32::consts::TAU - roll).sin_cos();
        let right = r * ca + s * cb;
        let up = r * sa + s * sb;
        let (sin, cos) = ray.pitch.to_radians().sin_cos();
        let forward = cos + up * sin;
        ray.pitch = (sin - up * cos).atan2(forward.hypot(right)).to_degrees();
        ray.yaw -= right.atan2(forward).to_degrees();
    }
    ray.is_finite().then_some(ray)
}

pub(crate) fn collect(events: &[GameEvent]) -> Vec<ReplayWeaponFire> {
    // GOTV may deliver the firing message after the game event. Join on the
    // full pawn handle (including its serial) so simultaneous shots stay separate.
    let mut rays = HashMap::new();
    for event in events
        .iter()
        .filter(|event| event.name == "bullet_trace_origin")
    {
        let (Some(pawn), Some(item), Some(ray)) = (
            event_unsigned(event, "pawn"),
            event_unsigned(event, "item"),
            fire_ray(event),
        ) else {
            continue;
        };
        rays.insert((event.tick, pawn, item), ray);
    }
    let mut fires: Vec<_> = events
        .iter()
        .filter(|event| event.name == "weapon_fire")
        .filter_map(|event| {
            let field = |name| event_field(event, name);
            let Variant::String(weapon) = field("weapon")? else {
                return None;
            };
            let Variant::String(player_id) = field("user_steamid")? else {
                return None;
            };
            let weapon_item = firearm(weapon)?;
            let ray = event_unsigned(event, "user_CCSPlayerController.m_hPlayerPawn")
                .and_then(|pawn| rays.remove(&(event.tick, pawn, u32::from(weapon_item))));
            let weapon_entity = (event_unsigned(event, "user_item_def_idx")
                == Some(u32::from(weapon_item)))
            .then(|| event_unsigned(event, "user_active_weapon"))
            .flatten()
            .filter(|&handle| vibe_cs_domain::valid_replay_weapon_entity(handle));
            Some(ReplayWeaponFire {
                tick: u64::try_from(event.tick).ok()?,
                player_id: player_id.clone(),
                weapon_item,
                silenced: event_bool(event, "silenced").unwrap_or(false),
                weapon_entity,
                ray,
            })
        })
        .collect();
    fires.sort_by_key(|fire| fire.tick);
    fires
}

pub(crate) fn bucket(
    fires: Vec<ReplayWeaponFire>,
    ranges: &[[u64; 2]],
    roster: &[u64],
    ticks: &[u64],
    mut insert: impl FnMut(usize, ReplayWeaponFire),
) -> DemoResult<()> {
    let Some(&first) = ticks.first() else {
        return Ok(());
    };
    let mut previous = None;
    let mut count = 0;
    for fire in fires {
        if fire.tick < first || !fire.player_id.parse().is_ok_and(|id| roster.contains(&id)) {
            continue;
        }
        let index = ticks.partition_point(|&tick| tick < fire.tick);
        let Some(&sample) = ticks.get(index) else {
            continue;
        };
        if !ranges
            .iter()
            .any(|&[start, end]| start <= fire.tick && sample <= end)
        {
            continue;
        }
        if previous != Some(index) {
            previous = Some(index);
            count = 0;
        }
        count += 1;
        if count > REPLAY_MAX_WEAPON_FIRES_PER_FRAME {
            return Err(DemoError::Parse(
                "too many weapon fire events between replay samples".into(),
            ));
        }
        insert(index, fire);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use demoparser::second_pass::game_events::EventField;

    #[test]
    fn seeded_flights_reach_independent_glock_and_mp7_impact_packets() {
        // Mirage 8997 and 9006. The latter seed has its high bit set.
        for (tick, start, pitch, yaw, seed, inaccuracy, spread, end) in [
            (
                8997,
                [-2036.8542, 738.2405, 70.116_486],
                44.272_717,
                156.0855,
                1_653_763_545,
                0.118_988_89,
                0.002,
                [-2186.8616, 801.98456, -88.055_435],
            ),
            (
                9006,
                [-2209.4143, 799.7606, -63.478_043],
                -37.363,
                -18.864_798,
                3_929_809_747,
                0.023_689_784,
                0.0006,
                [-2064.621, 751.9446, 54.485_245],
            ),
        ] {
            let event = GameEvent {
                name: "bullet_trace_origin".into(),
                tick,
                fields: [
                    ("start", Variant::VecXYZ(start)),
                    ("pitch", Variant::F32(pitch)),
                    ("yaw", Variant::F32(yaw)),
                    ("seed", Variant::U32(seed)),
                    ("inaccuracy", Variant::F32(inaccuracy)),
                    ("spread", Variant::F32(spread)),
                ]
                .map(|(name, value)| EventField {
                    name: name.into(),
                    data: Some(value),
                })
                .into(),
            };
            let ray = fire_ray(&event).unwrap();
            let (sp, cp) = ray.pitch.to_radians().sin_cos();
            let (sy, cy) = ray.yaw.to_radians().sin_cos();
            let delta = [0, 1, 2].map(|i| end[i] - ray.origin[i]);
            let distance = delta.iter().map(|d| d * d).sum::<f32>().sqrt();
            for (dir, offset) in [cp * cy, cp * sy, -sp].into_iter().zip(delta) {
                assert!((dir * distance - offset).abs() < 0.001);
            }
        }
    }

    #[test]
    fn firing_packets_join_once_by_tick_full_pawn_handle_and_item() {
        let event = |name: &str, tick, fields: Vec<(&str, Variant)>| GameEvent {
            name: name.to_owned(),
            tick,
            fields: fields
                .into_iter()
                .map(|(key, value)| EventField {
                    name: key.to_owned(),
                    data: Some(value),
                })
                .collect(),
        };
        let fire = |pawn, id: &str| {
            event(
                "weapon_fire",
                110,
                vec![
                    ("user_steamid", Variant::String(id.to_owned())),
                    ("weapon", Variant::String("weapon_mp7".to_owned())),
                    ("user_CCSPlayerController.m_hPlayerPawn", Variant::U32(pawn)),
                ],
            )
        };
        let packet = |tick, pawn, item, yaw| {
            event(
                "bullet_trace_origin",
                tick,
                vec![
                    ("start", Variant::VecXYZ([1.0, 2.0, 3.0])),
                    ("pawn", Variant::U32(pawn)),
                    ("item", Variant::U32(item)),
                    ("pitch", Variant::F32(-1.25)),
                    ("yaw", Variant::F32(yaw)),
                ],
            )
        };
        let shots = collect(&[
            fire(7, "1"),
            fire(7 + (1 << 15), "2"),
            fire(8, "3"),
            fire(7, "1"),
            packet(110, 7 + (1 << 15), 33, 10.0),
            packet(110, 7, 33, -20.0),
            packet(110, 8, 7, 45.0),
            packet(111, 8, 33, 60.0),
            packet(110, 8, 33, f32::NAN),
        ]);
        assert_eq!(shots.len(), 4);
        let yaws: Vec<_> = shots
            .iter()
            .map(|shot| shot.ray.as_ref().map(|ray| ray.yaw))
            .collect();
        assert_eq!(yaws, [Some(-20.0), Some(10.0), None, None]);
    }

    #[test]
    fn off_stride_bursts_and_simultaneous_shooters_keep_their_ticks() {
        let mut result = Vec::new();
        let shots = [
            (6, 1),
            (8, 1),
            (9, 1),
            (9, 2),
            (10, 1),
            (11, 3),
            (17, 1),
            (32, 2),
            (33, 1),
        ]
        .map(|(tick, id)| ReplayWeaponFire {
            tick,
            player_id: id.to_string(),
            weapon_item: 7,
            silenced: false,
            weapon_entity: None,
            ray: None,
        });
        bucket(
            shots.to_vec(),
            &[[6, 16], [30, 32]],
            &[1, 2],
            &[8, 16, 32],
            |i, fire| result.push((i, fire.tick, fire.player_id)),
        )
        .unwrap();
        assert_eq!(
            result.iter().map(|(i, t, _)| (*i, *t)).collect::<Vec<_>>(),
            [(0, 8), (1, 9), (1, 9), (1, 10), (2, 32)]
        );
        assert_eq!(firearm("weapon_usp_silencer"), Some(61));
        assert_eq!(firearm("weapon_m4a1_silencer"), Some(60));
    }
}
