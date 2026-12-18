//! Stage 5b: dispatching new combat events into `CombatFxSystem`, smoke holes, and world decals.

use std::collections::HashMap;

use glam::Vec3;

use crate::{
    camera::{source_angles_to_forward, source_to_world},
    decals_gpu::{SurfaceMaterialKind, WorldCollisionBvh},
    fx_gpu::{
        BombEvent, BombEventKind, BreakableEvent, CombatFrameInput, FireEvent,
        GrenadeDetonateEvent, GrenadeKind, HurtEvent, ImpactEvent, KillEvent,
    },
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player},
};

use super::{
    decals_stage::{build_kill_dedup_set, event_birth_sec, resolve_blood_impact_and_dir},
    session::ViewportSession,
    types::hash_u32,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_combat_events(
    session: &mut ViewportSession,
    bvh: Option<&WorldCollisionBvh>,
    snapshot: &SceneFrameSnapshot,
    player_muzzle_transforms: &HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
    combat_input: &mut CombatFrameInput,
    has_round_decal_stream: bool,
    tick: f64,
    tick_rate: f64,
    decal_time_sec: f32,
) {
    let kill_dedup = build_kill_dedup_set(&snapshot.events, tick);
    let mut max_ev_tick = session.last_emitted_event_tick;
    let pov_shooter = active_pov_player(session.camera.mode, snapshot).map(|p| p.id.clone());
    for (e_idx, ev) in snapshot.events.iter().enumerate() {
        let seed = hash_u32(&(tick.to_bits(), e_idx as u32));
        match ev {
            RenderCombatEvent::Fire {
                tick: ev_tick,
                player_id,
                weapon,
                silenced,
                ..
            } if *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                let newly_emitted = *ev_tick > session.last_emitted_event_tick;
                if ev_age_sec <= 0.35
                    && let Some(p) = snapshot.players.iter().find(|p| p.id == *player_id)
                {
                    let is_pov_shooter = pov_shooter.as_deref() == Some(player_id.as_str());
                    let attachments = player_muzzle_transforms.get(player_id).copied();
                    let eject_attachment_world = if is_pov_shooter {
                        session.pov_eject_world
                    } else {
                        attachments.and_then(|a| a.eject)
                    };
                    let socket = if is_pov_shooter {
                        session.pov_muzzle_world
                    } else {
                        attachments.map(|a| a.muzzle)
                    };
                    let (fwd, right, up) = if let Some(m) = socket {
                        (
                            m.x_axis.truncate().normalize_or_zero(),
                            -m.y_axis.truncate().normalize_or_zero(),
                            m.z_axis.truncate().normalize_or_zero(),
                        )
                    } else {
                        let fwd = source_angles_to_forward(p.yaw, p.pitch);
                        let right = fwd.cross(Vec3::Y).normalize_or_zero();
                        (fwd, right, right.cross(fwd).normalize_or_zero())
                    };
                    // A generic eye offset cannot stand in for an unloaded first-person model.
                    let pov = if is_pov_shooter {
                        let Some(muzzle) = session.pov_muzzle_fx_world else {
                            continue;
                        };
                        Some(muzzle)
                    } else {
                        None
                    };
                    let muzzle_pos_world = socket.map_or_else(
                        || {
                            source_to_world(p.position)
                                + Vec3::Y * (56.0 - 14.0 * p.duck)
                                + fwd * 26.0
                        },
                        |m| m.w_axis.truncate(),
                    );
                    let wname = weapon
                        .as_deref()
                        .or(p.weapon.as_deref())
                        .unwrap_or("weapon_ak47");
                    let lower = wname.to_ascii_lowercase();
                    let is_suppressed =
                        *silenced || lower.contains("silencer") || lower.contains("mp5sd");
                    let is_sniper = lower.contains("awp")
                        || lower.contains("ssg08")
                        || lower.contains("scar20")
                        || lower.contains("g3sg1");
                    let is_bolt = lower.contains("awp") || lower.contains("ssg08");
                    let is_pistol = lower.contains("glock")
                        || lower.contains("usp")
                        || lower.contains("hkp2000")
                        || lower.contains("deagle")
                        || lower.contains("p250")
                        || lower.contains("fiveseven")
                        || lower.contains("tec9")
                        || lower.contains("elite")
                        || lower.contains("cz75a");
                    combat_input.fire_events.push(FireEvent {
                        pov,
                        weapon: wname.to_owned(),
                        muzzle_pos_world,
                        muzzle_forward: fwd,
                        muzzle_right: right,
                        muzzle_up: up,
                        suppressed: is_suppressed,
                        is_sniper,
                        is_pistol,
                        is_bolt_action: is_bolt,
                        age_sec: ev_age_sec as f32,
                        newly_emitted,
                        seed: hash_u32(&(ev_tick.to_bits(), player_id)),
                        eject_attachment_world,
                    });
                }
            }
            RenderCombatEvent::Impact {
                tick: ev_tick,
                start,
                end,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let s_w = source_to_world(*start);
                let e_w = source_to_world(*end);
                // Pass 0.0 to use official CS2 smoke bullet tunnel defaults (`20.0u`, `1.0s`).
                session.smoke_system.add_bullet_tunnel(s_w, e_w, 0.0, 0.0);
                let (hit_pos, hit_n, hit_mat) = bvh
                    .and_then(|b| b.segment_cast(s_w, e_w + (e_w - s_w).normalize_or_zero() * 8.0))
                    .map_or((e_w, Vec3::Y, SurfaceMaterialKind::Concrete), |h| {
                        (h.point, h.normal, h.material)
                    });
                if !has_round_decal_stream && let Some(b) = bvh {
                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    session
                        .decals
                        .add_bullet_impact(b, s_w, e_w, None, decal_seed);
                }
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                if ev_age_sec <= 0.35 {
                    combat_input.impact_events.push(ImpactEvent {
                        start_world: s_w,
                        end_world: hit_pos,
                        normal_world: hit_n,
                        material: hit_mat,
                        seed,
                    });
                }
            }
            RenderCombatEvent::Hurt {
                tick: ev_tick,
                victim_id,
                attacker_id,
                damage,
                headshot,
                armor_damage,
                hitgroup,
                hit_pose,
                ..
            } if *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let age_sec = ((tick - *ev_tick) / tick_rate) as f32;
                // Resample this layer on every presentation, including paused redraws
                // and seeks. Turning after a hit must not move it to another edge.
                if pov_shooter.as_deref() == Some(victim_id)
                    && *damage > 0.0
                    && *hitgroup != 0
                    && let Some(pose) = hit_pose
                    && let Some(attacker) = pose.attacker_position
                {
                    let (sin, cos) = pose.victim_yaw.to_radians().sin_cos();
                    let rear = (attacker[0] - pose.victim_position[0]) * cos
                        + (attacker[1] - pose.victim_position[1]) * sin
                        < 0.;
                    combat_input.screen_hits.push(crate::fx_gpu::ScreenHit {
                        age_sec,
                        damage: *damage,
                        rear,
                        seed: hash_u32(&(ev_tick.to_bits(), victim_id, attacker_id, hitgroup)),
                    });
                }
                // The longer screen effect has no bearing on one-shot world FX.
                if *ev_tick <= session.last_emitted_event_tick || age_sec > 0.25 {
                    continue;
                }
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(ev, &snapshot.events)
                {
                    // P0-3: never stamp duplicate blood for a Hurt matching a Kill at the same tick.
                    let dedup_key = (
                        ev_tick.round() as i64,
                        victim_id.clone(),
                        attacker_id.clone().unwrap_or_default(),
                    );
                    if !has_round_decal_stream
                        && !kill_dedup.contains(&dedup_key)
                        && let Some(b) = bvh
                    {
                        let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                        let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                        session.decals.add_blood_splatter_at_time(
                            b, v_pos, shot_dir, *damage, *headshot, false, birth_sec, decal_seed,
                        );
                    }
                    combat_input.hurt_events.push(HurtEvent {
                        victim_pos_world: v_pos,
                        shot_dir_world: shot_dir,
                        damage: *damage,
                        headshot: *headshot,
                        helmet_dink: *headshot && *armor_damage > 0.0,
                        seed: hash_u32(&(ev_tick.to_bits(), victim_id, attacker_id, hitgroup)),
                    });
                }
            }
            RenderCombatEvent::Kill {
                tick: ev_tick,
                headshot,
                ..
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                if let Some((v_pos, shot_dir)) = resolve_blood_impact_and_dir(ev, &snapshot.events)
                {
                    if !has_round_decal_stream && let Some(b) = bvh {
                        let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                        let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                        session.decals.add_blood_splatter_at_time(
                            b, v_pos, shot_dir, 100.0, *headshot, true, birth_sec, decal_seed,
                        );
                    }
                    let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                    if ev_age_sec <= 0.35 {
                        combat_input.kill_events.push(KillEvent {
                            victim_pos_world: v_pos,
                            shot_dir_world: shot_dir,
                            headshot: *headshot,
                            seed,
                        });
                    }
                }
            }
            RenderCombatEvent::GrenadeDetonate {
                tick: ev_tick,
                grenade,
                position,
                team,
                ..
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let pos_w = source_to_world(*position);
                let kind = GrenadeKind::from_name(grenade);
                let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                if kind == GrenadeKind::HeGrenade {
                    session.smoke_system.add_he_blast_hole(pos_w);
                    if !has_round_decal_stream && let Some(b) = bvh {
                        session.decals.add_he_scorch(b, pos_w, 64.0, decal_seed);
                    }
                } else if !has_round_decal_stream
                    && matches!(kind, GrenadeKind::Molotov | GrenadeKind::Incendiary)
                    && let Some(b) = bvh
                {
                    let birth_sec = event_birth_sec(*ev_tick, tick, tick_rate, decal_time_sec);
                    session.decals.add_molotov_burn_cell(
                        b,
                        pos_w,
                        birth_sec,
                        Some(birth_sec + 7.0),
                        decal_seed,
                    );
                }
                let ev_age_sec = ((tick - *ev_tick) / tick_rate).max(0.0);
                if ev_age_sec <= 1.5 {
                    combat_input.grenade_detonates.push(GrenadeDetonateEvent {
                        kind,
                        position_world: pos_w,
                        team_ct: team
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case("ct")),
                        seed,
                    });
                }
            }
            RenderCombatEvent::Breakable {
                tick: ev_tick,
                entity_index,
                position,
                half_extents,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let he = half_extents.map_or(Vec3::splat(20.0), |h| {
                    Vec3::new(h[0].abs(), h[2].abs(), h[1].abs())
                });
                combat_input.breakables.push(BreakableEvent {
                    prop_id: *entity_index,
                    position_world: source_to_world(*position),
                    half_extents: he,
                    material: SurfaceMaterialKind::Glass,
                    seed,
                });
            }
            RenderCombatEvent::Bomb {
                tick: ev_tick,
                event,
                position,
            } if *ev_tick > session.last_emitted_event_tick && *ev_tick <= tick => {
                max_ev_tick = max_ev_tick.max(*ev_tick);
                let bkind = match event.as_str() {
                    "exploded" => BombEventKind::Exploded,
                    "defused" => BombEventKind::Defused,
                    _ => BombEventKind::Planted,
                };
                let pos_w = source_to_world(*position);
                if !has_round_decal_stream
                    && bkind == BombEventKind::Exploded
                    && let Some(b) = bvh
                {
                    let decal_seed = hash_u32(&(ev_tick.to_bits(), e_idx as u32));
                    session.decals.add_he_scorch(b, pos_w, 96.0, decal_seed);
                }
                combat_input.bomb_events.push(BombEvent {
                    kind: bkind,
                    position_world: pos_w,
                    seed,
                });
            }
            _ => {}
        }
    }
    if max_ev_tick > session.last_emitted_event_tick {
        session.last_emitted_event_tick = max_ev_tick;
    }
}
