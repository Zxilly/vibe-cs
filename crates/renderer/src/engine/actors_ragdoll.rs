//! Recorded death state, corpse baking, and third-person action timers.

use glam::Vec3;

use crate::{
    animation_rig::{
        AnimRig, FlinchSample, PlayerAnimManager, WeaponActionKind, WeaponActionSample,
        third_person_action_window_sec,
    },
    ragdoll::{
        RagdollHitZone, RagdollManager, RagdollSurfaceQuery, RecordedDeaths, ragdoll_impact,
    },
    scene::{RenderCombatEvent, RenderPlayerState, weapon_name_to_item_def},
};

use super::session::ViewportSession;

pub(super) fn bake_player_corpses(
    ragdolls: &mut RagdollManager,
    animations: &PlayerAnimManager,
    deaths: &RecordedDeaths,
    rig: &AnimRig,
    surface: Option<&dyn RagdollSurfaceQuery>,
    tick_rate: f64,
) {
    let Some(ragdoll_rig) = &rig.ragdoll_rig else {
        return;
    };
    let skeleton = rig.world_skeleton();
    let mut pending: Vec<_> = deaths
        .players
        .iter()
        .filter(|(id, death)| {
            ragdolls
                .get(id)
                .is_none_or(|corpse| corpse.death_tick != death.tick)
        })
        .filter_map(|(_, death)| death.player.as_ref().map(|p| (death, p)))
        .collect();
    pending
        .sort_unstable_by(|(a, p), (b, q)| a.tick.total_cmp(&b.tick).then_with(|| p.id.cmp(&q.id)));

    for (death, player) in pending {
        let hit_zone = death.hit_zone();
        let strength = if hit_zone == RagdollHitZone::Head {
            115.0
        } else {
            82.0
        };
        let attacker_direction = death
            .attacker_position
            .map(|position| {
                (Vec3::from_array(player.position) - Vec3::from_array(position))
                    .with_z(0.0)
                    .normalize_or_zero()
            })
            .filter(|direction| *direction != Vec3::ZERO);
        let fallback_impulse = attacker_direction.map_or_else(
            || {
                let yaw = player.yaw.to_radians();
                [-60.0 * yaw.cos(), -60.0 * yaw.sin(), 0.0]
            },
            |direction| {
                (direction * strength
                    + Vec3::Z
                        * if hit_zone == RagdollHitZone::Head {
                            12.0
                        } else {
                            0.0
                        })
                .to_array()
            },
        );
        let mut impulse = fallback_impulse;
        let mut native_impact = false;
        let mut velocity = player.velocity;
        let mut force_bone = None;
        let mut impact_position = None;
        let mut yaw = None;
        if let Some(RenderCombatEvent::Kill {
            ragdoll_force,
            force_is_direction,
            ragdoll_velocity,
            force_bone: bone,
            impact_position: impact,
            death_yaw,
            ..
        }) = death.event.as_ref()
        {
            if let Some(force) = ragdoll_force {
                native_impact = !force_is_direction;
                impulse = if native_impact {
                    *force
                } else {
                    ragdoll_impact(
                        Vec3::from_array(*force).normalize_or_zero().to_array(),
                        true,
                        strength,
                    )
                };
            }
            velocity = ragdoll_velocity.unwrap_or(velocity);
            force_bone = bone.and_then(|index| usize::try_from(index).ok());
            impact_position = *impact;
            yaw = *death_yaw;
        }

        let [x, y, z] = player.position;
        let ground_z = surface
            .and_then(|s| s.sample_ground(x, y, z, Some(death.tick)))
            .unwrap_or(z);
        let fallback_pose;
        let (launch_local, launch_yaw) = if let Some(pose) = animations.last_live_pose(&player.id) {
            pose
        } else {
            let item = player
                .weapon_item_def
                .and_then(|v| u16::try_from(v).ok())
                .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def));
            fallback_pose = PlayerAnimManager::fallback_live_pose(
                rig,
                item,
                player.weapon.as_deref(),
                player.duck,
                player.yaw,
                player.pitch,
            );
            (fallback_pose.as_slice(), player.yaw)
        };
        ragdolls.ensure_corpse(
            &player.id,
            ragdoll_rig,
            skeleton,
            launch_local,
            player.position,
            yaw.unwrap_or(launch_yaw),
            death.tick,
            tick_rate,
            velocity,
            impulse,
            native_impact,
            hit_zone,
            force_bone,
            impact_position,
            ground_z,
            surface,
        );
    }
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
        let (start_t, kind) =
            if let Some((t, k @ (WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty))) =
                session.action_timers.get(&player.id)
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
