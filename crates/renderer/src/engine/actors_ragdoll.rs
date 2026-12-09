//! Per-player ragdoll corpse baking and third-person weapon action/flinch timer resolution.


use crate::{
    animation_rig::{
        AnimRig, FlinchSample, PlayerAnimManager, WeaponActionKind, WeaponActionSample,
        third_person_action_window_sec,
    },
    ragdoll::{CorpsePose, RagdollHitZone, RagdollSurfaceQuery, ragdoll_impact},
    scene::{
        RenderCombatEvent, RenderPlayerState, SceneFrameSnapshot, weapon_name_to_item_def,
    },
};

use super::{actor_prep_scratch::KillEventIndex, session::ViewportSession, types::BvhRagdollSurface};

#[allow(clippy::too_many_arguments)]
pub(super) fn update_player_ragdoll(
    session: &mut ViewportSession,
    rig: &AnimRig,
    snapshot: &SceneFrameSnapshot,
    player: &RenderPlayerState,
    kill_events_by_victim: &KillEventIndex<'_>,
    bvh_surface: Option<&BvhRagdollSurface<'_>>,
    tick: f64,
    tick_rate: f64,
) -> (Option<CorpsePose>, f32, Option<f64>) {
    if player.alive {
        session.ragdoll_manager.remove_player(&player.id);
        session.death_ticks.remove(&player.id);
        return (None, 0.0_f32, None);
    }
    let world_skel = rig.world_skeleton();
    let death_tick = *session.death_ticks.entry(player.id.clone()).or_insert(tick);
    let death_age = ((tick - death_tick) / tick_rate).max(0.0) as f32;
    let corpse = if let Some(rag_rig) = &rig.ragdoll_rig {
        let yaw_fallback = |yaw_deg: f32| -> [f32; 3] {
            let rad = yaw_deg.to_radians();
            [-60.0 * rad.cos(), -60.0 * rad.sin(), 0.0]
        };
        let (impulse, native_impact, hit_zone, death_yaw, vel) =
            if let Some(RenderCombatEvent::Kill {
                attacker_id,
                headshot,
                hitgroup,
                victim_position,
                attacker_position,
                ragdoll_velocity,
                ragdoll_force,
                force_is_direction,
                death_yaw,
                ..
            }) = kill_events_by_victim.get(player.id.as_str())
            {
                let is_head = *headshot || *hitgroup == Some(1);
                let zone = if is_head {
                    RagdollHitZone::Head
                } else if *hitgroup == Some(3) {
                    RagdollHitZone::Stomach
                } else {
                    RagdollHitZone::Chest
                };
                let strength = if is_head { 115.0 } else { 82.0 };
                let resolved_yaw = death_yaw.unwrap_or(player.yaw);
                let (imp, is_native) = if let Some(force) = ragdoll_force {
                    if *force_is_direction {
                        let flen =
                            (force[0] * force[0] + force[1] * force[1] + force[2] * force[2])
                                .sqrt();
                        let dir = if flen > 1e-6 {
                            [force[0] / flen, force[1] / flen, force[2] / flen]
                        } else {
                            *force
                        };
                        (ragdoll_impact(dir, true, strength), false)
                    } else {
                        (ragdoll_impact(*force, false, strength), true)
                    }
                } else {
                    let vp = victim_position.unwrap_or(player.position);
                    let ap_opt = attacker_position.or_else(|| {
                        attacker_id.as_deref().and_then(|aid| {
                            snapshot
                                .players
                                .iter()
                                .find(|p| p.id == aid)
                                .map(|p| p.position)
                        })
                    });
                    if let Some(ap) = ap_opt {
                        let dx = vp[0] - ap[0];
                        let dy = vp[1] - ap[1];
                        let xy_len = dx.hypot(dy);
                        if xy_len > 1e-4 {
                            (
                                [
                                    (dx / xy_len) * strength,
                                    (dy / xy_len) * strength,
                                    if is_head { 12.0 } else { 0.0 },
                                ],
                                false,
                            )
                        } else {
                            (yaw_fallback(resolved_yaw), false)
                        }
                    } else {
                        (yaw_fallback(resolved_yaw), false)
                    }
                };
                (
                    imp,
                    is_native,
                    zone,
                    resolved_yaw,
                    ragdoll_velocity.unwrap_or(player.velocity),
                )
            } else {
                (
                    yaw_fallback(player.yaw),
                    false,
                    RagdollHitZone::Chest,
                    player.yaw,
                    player.velocity,
                )
            };
        let ground_z = bvh_surface
            .and_then(|s| {
                s.sample_ground(
                    player.position[0],
                    player.position[1],
                    player.position[2],
                    Some(death_tick),
                )
            })
            .unwrap_or(player.position[2]);
        let surface_dyn: Option<&dyn RagdollSurfaceQuery> =
            bvh_surface.map(|s| s as &dyn RagdollSurfaceQuery);
        // Launch the ragdoll from the player's actual last live skeleton pose (preserving crouch,
        // strafe, aim, and weapon grip) instead of snapping to the standing bind A-pose.
        let (launch_local, launch_yaw) =
            if let Some((live_local, live_body_yaw)) = session.anim_manager.last_live_pose(&player.id)
            {
                (live_local.to_vec(), live_body_yaw)
            } else {
                let item = player
                    .weapon_item_def
                    .and_then(|v| u16::try_from(v).ok())
                    .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
                (
                    PlayerAnimManager::fallback_live_pose(
                        rig,
                        item,
                        player.weapon.as_deref(),
                        player.duck,
                        death_yaw,
                        player.pitch,
                    ),
                    death_yaw,
                )
            };
        Some(
            session
                .ragdoll_manager
                .ensure_corpse(
                    &player.id,
                    rag_rig,
                    world_skel,
                    &launch_local,
                    player.position,
                    launch_yaw,
                    death_tick,
                    tick_rate,
                    vel,
                    impulse,
                    native_impact,
                    hit_zone,
                    None,
                    ground_z,
                    surface_dyn,
                )
                .clone(),
        )
    } else {
        None
    };
    (corpse, death_age, Some(death_tick))
}

pub(super) fn resolve_player_action_and_flinch(
    session: &mut ViewportSession,
    player: &RenderPlayerState,
    tick: f64,
    tick_rate: f64,
) -> (Option<WeaponActionSample>, Option<FlinchSample>) {
    // Upper-body draw: weapon switch or respawn (seen on a previous frame) plays `draw`.
    let item_now = player
        .weapon_item_def
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
    let entity_now = player.active_weapon_entity;
    if let Some((prev_item, prev_entity, prev_alive)) = session
        .third_person_loadout
        .insert(player.id.clone(), (item_now, entity_now, player.alive))
    {
        let respawned = player.alive && !prev_alive;
        let entity_changed =
            entity_now.is_some() && prev_entity.is_some() && prev_entity != entity_now;
        let switched =
            player.alive && item_now.is_some() && (prev_item != item_now || entity_changed);
        if respawned || switched {
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::Deploy));
        }
    }
    let w_act = if player.reloading {
        let (start_t, kind) = if let Some((
            t,
            k @ (WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty),
        )) = session.action_timers.get(&player.id)
        {
            (*t, k.clone())
        } else {
            let k = if player.active_weapon_ammo == Some(0) {
                WeaponActionKind::ReloadEmpty
            } else {
                WeaponActionKind::Reload
            };
            session
                .action_timers
                .insert(player.id.clone(), (tick, k.clone()));
            (tick, k)
        };
        Some(WeaponActionSample {
            kind,
            age: ((tick - start_t) / tick_rate).max(0.0) as f32,
            remaining: f32::INFINITY,
            hold: false,
        })
    } else if player.pin_pulled {
        let start_t = if let Some((t, WeaponActionKind::GrenadePullpin)) =
            session.action_timers.get(&player.id)
        {
            *t
        } else {
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::GrenadePullpin));
            tick
        };
        Some(WeaponActionSample {
            kind: WeaponActionKind::GrenadePullpin,
            age: ((tick - start_t) / tick_rate).max(0.0) as f32,
            remaining: f32::INFINITY,
            hold: true,
        })
    } else {
        if matches!(
            session.action_timers.get(&player.id),
            Some((
                _,
                WeaponActionKind::Reload
                    | WeaponActionKind::ReloadEmpty
                    | WeaponActionKind::GrenadePullpin
            ))
        ) {
            session.action_timers.remove(&player.id);
        }
        let timed = session
            .action_timers
            .get(&player.id)
            .and_then(|(ev_tick, kind)| {
                let age = ((tick - *ev_tick) / tick_rate).max(0.0) as f32;
                (age < third_person_action_window_sec(kind)).then(|| WeaponActionSample {
                    kind: kind.clone(),
                    age,
                    remaining: f32::INFINITY,
                    hold: false,
                })
            });
        timed.or_else(|| {
            if !player.firing {
                return None;
            }
            session
                .action_timers
                .insert(player.id.clone(), (tick, WeaponActionKind::Fire));
            Some(WeaponActionSample {
                kind: WeaponActionKind::Fire,
                age: 0.0,
                remaining: f32::INFINITY,
                hold: false,
            })
        })
    };
    let fl = session
        .flinch_timers
        .get(&player.id)
        .and_then(|(ev_t, zone, direction)| {
            let age = ((tick - *ev_t) / tick_rate).max(0.0) as f32;
            (age < 0.45).then_some(FlinchSample {
                zone: *zone,
                direction: *direction,
                age,
            })
        });
    (w_act, fl)
}
