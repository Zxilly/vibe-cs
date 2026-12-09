//! Deterministic round-scoped blood/impact/scorch decal replay and blood trace matching.

use std::collections::{HashMap, HashSet};

use glam::Vec3;

use crate::{
    camera::{source_dir_to_world, source_to_world},
    decals_gpu::{WorldCollisionBvh, WorldDecalSystem},
    fx_gpu::GrenadeKind,
    scene::{RenderCombatEvent, SceneFrameSnapshot},
    viewmodel_gpu::solve_pov_eye_height,
};

use super::types::hash_u32;

/// Exact CS2 blood impact height in Source units matching `968dc392:worldDecals.ts::hitgroupHeight`.
fn blood_hitgroup_height(hitgroup: Option<u32>, headshot: bool, duck: f32) -> f32 {
    let d = duck.clamp(0.0, 1.0);
    if headshot || hitgroup == Some(1) {
        64.0 - 18.0 * d
    } else if hitgroup == Some(3) {
        41.0 - 13.0 * d
    } else if matches!(hitgroup, Some(6 | 7)) {
        22.0 - 5.0 * d
    } else if hitgroup == Some(8) {
        58.0 - 16.0 * d
    } else {
        50.0 - 15.0 * d
    }
}

pub(super) fn event_birth_sec(
    ev_tick: f64,
    current_tick: f64,
    tick_rate: f64,
    decal_time_sec: f32,
) -> f32 {
    if current_tick > 0.0 && ev_tick >= 0.0 {
        (ev_tick / tick_rate.max(1.0)) as f32
    } else {
        decal_time_sec
    }
}

pub(super) fn build_kill_dedup_set(
    events: &[RenderCombatEvent],
    max_tick: f64,
) -> HashSet<(i64, String, String)> {
    let mut kills = HashSet::new();
    for ev in events {
        if let RenderCombatEvent::Kill {
            tick: ev_tick,
            victim_id,
            attacker_id,
            ..
        } = ev
            && *ev_tick <= max_tick
        {
            kills.insert((
                ev_tick.round() as i64,
                victim_id.clone(),
                attacker_id.clone().unwrap_or_default(),
            ));
        }
    }
    kills
}

/// Resolves world-space `(impact_pos, shot_dir)` for a blood event using `hitgroupHeight`,
/// victim duck / attacker eye offset, and matching replay bullet traces within ±1 tick
/// (eye within 24u, segment impact within 22u, `968dc392:worldDecals.ts::bloodImpact`).
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_blood_impact_and_dir(
    snapshot: &SceneFrameSnapshot,
    events: &[RenderCombatEvent],
    ev_tick: f64,
    current_tick: f64,
    victim_id: &str,
    attacker_id: Option<&str>,
    victim_position: Option<[f32; 3]>,
    attacker_position: Option<[f32; 3]>,
    hitgroup: Option<u32>,
    headshot: bool,
) -> Option<(Vec3, Vec3)> {
    const EYE_MATCH_RADIUS_SQ: f32 = 24.0 * 24.0;
    const IMPACT_MATCH_RADIUS_SQ: f32 = 22.0 * 22.0;
    const TRACE_OVERSHOOT: f32 = 12.0;

    let victim_player = snapshot.players.iter().find(|p| p.id == victim_id);
    let victim_feet = victim_position.or_else(|| victim_player.map(|p| p.position))?;
    let victim_duck = victim_player.map_or(0.0, |p| p.duck);
    let impact_src = Vec3::new(
        victim_feet[0],
        victim_feet[1],
        victim_feet[2] + blood_hitgroup_height(hitgroup, headshot, victim_duck),
    );

    let attacker_player = attacker_id.and_then(|aid| snapshot.players.iter().find(|p| p.id == aid));
    let attacker_feet = attacker_position.or_else(|| attacker_player.map(|p| p.position));

    let mut final_impact_src = impact_src;
    let mut dir_src = Vec3::ZERO;

    if let Some(af) = attacker_feet
        && attacker_id != Some(victim_id)
    {
        let attacker_duck = attacker_player.map_or(0.0, |p| p.duck);
        let attacker_eye_off = attacker_player.and_then(|p| p.eye_offset_z);
        let eye_src = Vec3::new(
            af[0],
            af[1],
            af[2] + solve_pov_eye_height(attacker_duck, attacker_eye_off),
        );

        let mut best: Option<(f32, Vec3, Vec3)> = None;
        let mut consider_trace = |start: [f32; 3], end: [f32; 3]| {
            let origin = Vec3::from_array(start);
            let eye_dist_sq = origin.distance_squared(eye_src);
            if eye_dist_sq > EYE_MATCH_RADIUS_SQ {
                return;
            }
            let delta = Vec3::from_array(end) - origin;
            let len = delta.length();
            if len < 1e-4 {
                return;
            }
            let dir = delta / len;
            let along = (impact_src - origin).dot(dir);
            if along < 0.0 || along > len + TRACE_OVERSHOOT {
                return;
            }
            let closest = origin + dir * along.min(len);
            let miss_sq = closest.distance_squared(impact_src);
            if miss_sq > IMPACT_MATCH_RADIUS_SQ {
                return;
            }
            let score = eye_dist_sq + miss_sq;
            if best.is_none_or(|(best_score, _, _)| score < best_score) {
                best = Some((score, closest, dir));
            }
        };

        for ev in events {
            if let RenderCombatEvent::Impact {
                tick: imp_tick,
                start,
                end,
            } = ev
                && (*imp_tick - ev_tick).abs() < 0.5
            {
                consider_trace(*start, *end);
            }
        }
        if (ev_tick - current_tick).abs() < 0.5 {
            for tr in &snapshot.tracers {
                consider_trace(tr.start, tr.end);
            }
        }

        if let Some((_, matched_pos, matched_dir)) = best {
            final_impact_src = matched_pos;
            dir_src = matched_dir;
        } else {
            dir_src = (impact_src - eye_src).normalize_or_zero();
        }
    }

    let pos_world = source_to_world(final_impact_src.to_array());
    let dir_world = if dir_src.length_squared() > 1e-4 {
        source_dir_to_world(dir_src.to_array())
    } else {
        Vec3::ZERO
    };
    Some((pos_world, dir_world))
}

/// Deterministically replays a round's decal history up to `current_tick` (P0-12, P1-11, P0-3, P1-21).
pub(super) fn replay_decal_events(
    decals: &mut WorldDecalSystem,
    bvh: &WorldCollisionBvh,
    events: &[RenderCombatEvent],
    snapshot: &SceneFrameSnapshot,
    current_tick: f64,
    tick_rate: f64,
    decal_time_sec: f32,
) {
    let kill_dedup = build_kill_dedup_set(events, current_tick);
    // Deduplicate multiple Hurt events for the same `(tick, victim, attacker)` preferring headshot then higher damage.
    let mut best_hurt_idx: HashMap<(i64, String, String), (usize, bool, f32)> = HashMap::new();
    for (idx, ev) in events.iter().enumerate() {
        if let RenderCombatEvent::Hurt {
            tick: ev_tick,
            victim_id,
            attacker_id,
            damage,
            headshot,
            ..
        } = ev
            && *ev_tick <= current_tick
            && *damage > 0.0
        {
            let key = (
                ev_tick.round() as i64,
                victim_id.clone(),
                attacker_id.clone().unwrap_or_default(),
            );
            if kill_dedup.contains(&key) {
                continue;
            }
            let replace = match best_hurt_idx.get(&key) {
                None => true,
                Some(&(_, prev_hs, prev_dmg)) => {
                    if *headshot == prev_hs {
                        *damage > prev_dmg
                    } else {
                        *headshot
                    }
                }
            };
            if replace {
                best_hurt_idx.insert(key, (idx, *headshot, *damage));
            }
        }
    }

    for (e_idx, ev) in events.iter().enumerate() {
        match ev {
            RenderCombatEvent::Impact {
                tick: ev_tick,
                start,
                end,
            } if *ev_tick <= current_tick => {
                let s_w = source_to_world(*start);
                let e_w = source_to_world(*end);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                decals.add_bullet_impact(bvh, s_w, e_w, None, seed);
            }
            RenderCombatEvent::Hurt {
                tick: ev_tick,
                victim_id,
                attacker_id,
                damage,
                hitgroup,
                headshot,
                ..
            } if *ev_tick <= current_tick => {
                let key = (
                    ev_tick.round() as i64,
                    victim_id.clone(),
                    attacker_id.clone().unwrap_or_default(),
                );
                if best_hurt_idx
                    .get(&key)
                    .is_none_or(|&(idx, _, _)| idx != e_idx)
                {
                    continue;
                }
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                    snapshot,
                    events,
                    *ev_tick,
                    current_tick,
                    victim_id,
                    attacker_id.as_deref(),
                    None,
                    None,
                    Some(*hitgroup),
                    *headshot,
                ) {
                    let birth_sec =
                        event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    decals.add_blood_splatter_for_victim(
                        bvh,
                        Some(victim_id),
                        v_pos,
                        shot_dir,
                        *damage,
                        *headshot,
                        false,
                        birth_sec,
                        seed,
                    );
                }
            }
            RenderCombatEvent::Kill {
                tick: ev_tick,
                victim_id,
                attacker_id,
                headshot,
                hitgroup,
                victim_position,
                attacker_position,
                ..
            } if *ev_tick <= current_tick => {
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(
                    snapshot,
                    events,
                    *ev_tick,
                    current_tick,
                    victim_id,
                    attacker_id.as_deref(),
                    *victim_position,
                    *attacker_position,
                    *hitgroup,
                    *headshot,
                ) {
                    let birth_sec =
                        event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    decals.add_blood_splatter_for_victim(
                        bvh,
                        Some(victim_id),
                        v_pos,
                        shot_dir,
                        100.0,
                        *headshot,
                        true,
                        birth_sec,
                        seed,
                    );
                }
            }
            RenderCombatEvent::GrenadeDetonate {
                tick: ev_tick,
                grenade,
                position,
                extinguished_tick,
                ..
            } if *ev_tick <= current_tick => {
                let pos_w = source_to_world(*position);
                let kind = GrenadeKind::from_name(grenade);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                if kind == GrenadeKind::HeGrenade {
                    decals.add_he_scorch(bvh, pos_w, 64.0, seed);
                } else if matches!(kind, GrenadeKind::Molotov | GrenadeKind::Incendiary) {
                    let birth_sec =
                        event_birth_sec(*ev_tick, current_tick, tick_rate, decal_time_sec);
                    let ext_sec = extinguished_tick.map_or(birth_sec + 7.0, |et| {
                        event_birth_sec(et, current_tick, tick_rate, decal_time_sec)
                    });
                    decals.add_molotov_burn_cell(bvh, pos_w, birth_sec, Some(ext_sec), seed);
                }
            }
            RenderCombatEvent::Bomb {
                tick: ev_tick,
                event,
                position,
            } if *ev_tick <= current_tick && event == "exploded" => {
                let pos_w = source_to_world(*position);
                let seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                decals.add_he_scorch(bvh, pos_w, 96.0, seed);
            }
            _ => {}
        }
    }
}
