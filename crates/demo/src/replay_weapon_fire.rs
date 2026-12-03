//! Discrete events keep their server tick even when player snapshots use a coarser cadence.
use demoparser::second_pass::{game_events::GameEvent, variants::Variant};
use vibe_cs_domain::{REPLAY_MAX_WEAPON_FIRES_PER_FRAME, ReplayWeaponFire};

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

pub(crate) fn collect(events: &[GameEvent]) -> Vec<ReplayWeaponFire> {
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
