//! Stage 3a: timeline sync, combat timer updates, and Animgraph2 per-player pose driver.

use std::{collections::HashMap, sync::Arc};

use glam::Vec3;

use crate::{
    actor_cosmetics_gpu::{CharmFireSample, CharmMotionSample},
    animation_rig::{
        FOOT_IK_PROBE_RANGE, FlinchDirection, FlinchZone, PlayerAnimInput, WeaponActionKind,
        is_grenade_weapon, plant_feet_on_ground, third_person_fire_action,
    },
    camera::{CameraMode, source_to_world},
    fx_gpu::MagDropEvent,
    ragdoll::death_grip_release_tick,
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player, weapon_name_to_item_def},
    shadows_gpu::ShadowCasterBounds,
};

use super::{
    NativeSceneEngine,
    actor_prep_scratch::ActorPrepScratch,
    actors_ragdoll::{bake_player_corpses, resolve_player_action_and_flinch},
    session::ViewportSession,
    types::{BvhRagdollSurface, QueuedCosmetic, hash_u32},
};

pub(super) struct ActorStageOutput {
    pub(super) is_new_events_window: bool,
    pub(super) round_changed: bool,
    pub(super) seeked_back: bool,
    pub(super) queued_draws: Vec<QueuedCosmetic>,
    /// Dedicated first-person legs draw queue for the live local POV player (`csgo_legs_prepass:8ec206f3`).
    #[allow(dead_code)]
    pub(super) local_pov_legs: Vec<QueuedCosmetic>,
    pub(super) dynamic_casters: Vec<ShadowCasterBounds>,
    pub(super) player_muzzle_transforms: HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
    pub(super) emitted_mag_drops: Vec<MagDropEvent>,
}

impl NativeSceneEngine {
    /// Runs Stage 3: timeline sync, Animgraph2 evaluation, ragdolls, cosmetics, weapons, and bone upload.
    pub(super) fn prepare_actors_stage(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        camera_mode: CameraMode,
    ) -> ActorStageOutput {
        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate.max(1.0);
        let round_num = snapshot.round_number;
        let pov_player_id = active_pov_player(camera_mode, snapshot).map(|p| p.id.as_str());

        // Reuse persistent scratch buffers (capacity retained, recycled at frame end).
        let ActorPrepScratch {
            mut queued_draws,
            mut dynamic_casters,
            mut player_muzzle_transforms,
            mut emitted_mag_drops,
        } = self.actor_prep.begin_frame();
        let mut local_pov_legs = Vec::new();
        self.actor_bones_scratch.clear();
        self.ao_proxies.clear();

        let (is_new_events_window, round_changed, seeked_back) = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            sync_timeline_and_combat_timers(session, snapshot, tick, tick_rate, round_num)
        };

        // Evaluate all players (living + ragdoll corpses) when AnimRig is loaded.
        if snapshot.show_players
            && let Some(rig) = self.anim_rig.as_ref()
        {
            let rig_clone = Arc::clone(rig);
            let surface = self.map.as_ref().map(|m| BvhRagdollSurface {
                bvh: &m.collision_bvh,
            });
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            bake_player_corpses(
                &mut session.camera.ragdoll_manager,
                &session.anim_manager,
                &session.camera.recorded_deaths,
                &rig_clone,
                [
                    self.ct_ragdoll_physics.as_ref(),
                    self.t_ragdoll_physics.as_ref(),
                ],
                surface
                    .as_ref()
                    .map(|s| s as &dyn crate::ragdoll::RagdollSurfaceQuery),
                tick_rate,
            );

            for player in snapshot.render_players() {
                let is_local_pov =
                    player.alive && pov_player_id == Some(player.id.as_str());
                let agent_ref = self.resolve_player_agent(player, false);

                let (weapon_action, flinch) = {
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    if player.alive {
                        resolve_player_action_and_flinch(session, player, tick, tick_rate)
                    } else {
                        if let Some(loadout) = session.third_person_loadout.get_mut(&player.id) {
                            loadout.2 = false;
                        }
                        (None, None)
                    }
                };

                let vel_opt = (player.velocity[0].abs()
                    + player.velocity[1].abs()
                    + player.velocity[2].abs()
                    > 0.01)
                    .then_some(player.velocity);

                let (mut pose, death_tick_opt) = {
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    let death = session.camera.recorded_deaths.players.get(&player.id);
                    let pose = session.anim_manager.update_player(
                        &rig_clone,
                        &PlayerAnimInput {
                            player_id: &player.id,
                            tick,
                            tick_rate,
                            round_id: round_num,
                            alive: player.alive,
                            position: player.position,
                            velocity: vel_opt,
                            yaw: player.yaw,
                            pitch: player.pitch,
                            duck: player.duck,
                            on_ground: player.on_ground,
                            on_ladder: player.on_ladder,
                            planting: player.planting,
                            defusing: player.defusing,
                            flashed: player.flash_alpha > 0.25 || player.flash_remaining > 0.25,
                            weapon_item: player.weapon_item_def.and_then(|v| u16::try_from(v).ok()),
                            weapon_name: player.weapon.as_deref(),
                            weapon_action,
                            flinch,
                            corpse: session.camera.ragdoll_manager.get(&player.id),
                            death_age_sec: death.map_or(0.0, |d| d.age(tick, tick_rate)),
                            death_hit_zone: death
                                .map_or(
                            crate::ragdoll::RagdollHitZone::Chest,
                            crate::ragdoll::RecordedPlayerDeath::hit_zone,
                        ),
                        },
                    );
                    (pose, death.map(|d| d.tick))
                };

                // Foot IK: probe the visual floor under each ankle, drop the pelvis to the lower
                // supporting foot, and lift the higher foot through its leg chain (slopes/stairs).
                let pelvis_offset = if player.on_ground
                    && player.alive
                    && !player.on_ladder
                    && let Some(bvh) = self.map.as_ref().map(|m| &m.collision_bvh)
                    && !bvh.is_empty()
                {
                    let hull_floor_y = source_to_world(player.position).y;
                    plant_feet_on_ground(&rig_clone, &mut pose, hull_floor_y, |column| {
                        bvh.ground_below(column, FOOT_IK_PROBE_RANGE, FOOT_IK_PROBE_RANGE)
                            .map(|hit| hit.point.y)
                    })
                } else {
                    0.0
                };
                // Keep the rendered pelvis height so the ragdoll launch never pops vertically.
                if player.alive {
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    session
                        .anim_manager
                        .record_live_pelvis_offset(&player.id, tick, pelvis_offset);
                }

                // Forward `WPN_DROP_MAG` clip events into `CombatFxSystem`.
                for ev in &pose.emitted_events {
                    if ev.event.name.eq_ignore_ascii_case("wpn_drop_mag") {
                        let hand_pos = rig_clone
                            .weapon_hand_l
                            .and_then(|i| pose.world_bones.get(i))
                            .map_or(source_to_world(player.position) + Vec3::Y * 44.0, |m| {
                                (pose.player_world * *m).w_axis.truncate()
                            });
                        emitted_mag_drops.push(MagDropEvent {
                            position_world: hand_pos,
                            velocity_world: Vec3::new(0.0, -25.0, 0.0),
                            weapon: player.weapon.clone().unwrap_or_default(),
                            seed: hash_u32(&(&player.id, tick.to_bits())),
                        });
                    }
                }

                if is_local_pov {
                    // CS2 #12 First-Person Legs (`csgo_legs_prepass:8ec206f3`):
                    // Queue the local POV player's lower body into a dedicated 1P legs draw list
                    // so head/upper-torso clipping and legs prepass run at the official CS2 slot.
                    let mut legs_casters = Vec::new();
                    self.queue_player_agent_draw(
                        &rig_clone,
                        &pose,
                        player,
                        agent_ref,
                        &mut local_pov_legs,
                        &mut legs_casters,
                    );
                    continue;
                }

                let (agent_model_world, agent_bone_names) = self.queue_player_agent_draw(
                    &rig_clone,
                    &pose,
                    player,
                    agent_ref,
                    &mut queued_draws,
                    &mut dynamic_casters,
                );

                // 40 ms death-grip retention (P1-5): keep dead player's active weapon mounted in hand
                // while `tick < death_grip_release_tick(death_tick, tick_rate)` before handing off to dropped weapon.
                let retain_death_grip = !player.alive
                    && death_tick_opt
                        .is_some_and(|dt| tick < death_grip_release_tick(dt, tick_rate));
                if !player.alive && !retain_death_grip {
                    continue;
                }

                self.queue_player_held_weapon(
                    viewport_id,
                    &rig_clone,
                    &pose,
                    player,
                    &mut queued_draws,
                    &mut player_muzzle_transforms,
                );

                if !player.alive {
                    continue;
                }

                self.queue_player_secondary_weapons(
                    &rig_clone,
                    &pose,
                    player,
                    agent_model_world.as_deref(),
                    agent_bone_names.as_deref(),
                    &mut queued_draws,
                );
            }
        }

        self.queue_world_weapons(snapshot, &mut queued_draws);
        self.build_prev_actor_bones(viewport_id, &queued_draws);
        self.upload_actor_bones();

        ActorStageOutput {
            is_new_events_window,
            round_changed,
            seeked_back,
            queued_draws,
            local_pov_legs,
            dynamic_casters,
            player_muzzle_transforms,
            emitted_mag_drops,
        }
    }

    fn build_prev_actor_bones(&mut self, viewport_id: &str, queued_draws: &[QueuedCosmetic]) {
        self.prev_actor_bones_scratch.clear();
        self.prev_actor_bones_scratch
            .resize(self.actor_bones_scratch.len(), [[0.0; 4]; 4]);
        let session = self.sessions.get_mut(viewport_id).expect("session exists");
        if session.temporal.current.is_some_and(|f| f.reset_history) {
            session.prev_actor_bones.clear();
        }
        // Update `prev_actor_bones` in-place (reusing inner Vec allocations) so steady frames
        // allocate zero heap memory for previous-frame motion vector bone palettes.
        for q in queued_draws {
            let start = q.base_slot as usize;
            let end = start + q.bone_count as usize;
            let Some(cur_slice) = self.actor_bones_scratch.get(start..end) else {
                continue;
            };
            let entry = session
                .prev_actor_bones
                .entry(q.entity_key)
                .or_insert_with(|| Vec::with_capacity(cur_slice.len()));
            if entry.len() == cur_slice.len() {
                self.prev_actor_bones_scratch[start..end].copy_from_slice(entry);
                entry.copy_from_slice(cur_slice);
            } else {
                self.prev_actor_bones_scratch[start..end].copy_from_slice(cur_slice);
                entry.clear();
                entry.extend_from_slice(cur_slice);
            }
        }
        if session.prev_actor_bones.len() > queued_draws.len().saturating_add(16) {
            session
                .prev_actor_bones
                .retain(|k, _| queued_draws.iter().any(|q| q.entity_key == *k));
        }
    }
}

fn sync_timeline_and_combat_timers(
    session: &mut ViewportSession,
    snapshot: &SceneFrameSnapshot,
    tick: f64,
    tick_rate: f64,
    round_num: Option<u32>,
) -> (bool, bool, bool) {
    let round_changed =
        round_num.is_some() && session.last_round.is_some() && round_num != session.last_round;
    let seeked_back = session
        .last_processed_tick
        .is_some_and(|prev| tick < prev - 1e-3);
    if round_changed || seeked_back {
        session.reset_combat_render_state();
    }
    session.last_round = round_num;
    session.last_processed_tick = Some(tick);
    session.anim_manager.sync_timeline(tick, round_num);
    session.charm_inertia.sync_timeline(tick, round_num);

    // Feed per-player motion history into charm swing inertia tracker (P1-3).
    for player in snapshot.render_players() {
        let weapon_item = player.weapon_item_def.or_else(|| {
            player
                .weapon
                .as_deref()
                .and_then(weapon_name_to_item_def)
                .map(u32::from)
        });
        session.charm_inertia.record_sample(
            &player.id,
            CharmMotionSample {
                tick,
                alive: player.alive,
                position: player.position,
                yaw: player.yaw,
                pitch: player.pitch,
                weapon_item,
            },
            tick_rate,
        );
    }

    // Track recent weapon fire / hurt / kill event timers for Animgraph2 layering & charm recoil.
    for ev in &snapshot.events {
        match ev {
            RenderCombatEvent::Fire {
                tick: ev_tick,
                player_id,
                weapon,
                weapon_item_def,
                ..
            } if *ev_tick <= tick => {
                let ev_item = (*weapon_item_def)
                    .and_then(|v| u16::try_from(v).ok())
                    .or_else(|| weapon.as_deref().and_then(weapon_name_to_item_def));
                let shooter_opt = snapshot.players.iter().find(|p| p.id == *player_id);
                // Events are replayed every frame: only a newer trigger may replace the
                // current timer, otherwise an old shot would clobber a later deploy/reload.
                let is_strictly_newer = session
                    .action_timers
                    .get(player_id)
                    .is_none_or(|(t, _)| *t < *ev_tick - 1e-4);
                if session
                    .action_timers
                    .get(player_id)
                    .is_none_or(|(t, _)| *t <= *ev_tick)
                {
                    let kind = if ev_item == Some(2) {
                        let parity = session
                            .dual_shot_parity
                            .entry(player_id.clone())
                            .or_insert(false);
                        if is_strictly_newer {
                            *parity = !*parity;
                        }
                        WeaponActionKind::DualFire { left: *parity }
                    } else if is_grenade_weapon(ev_item) {
                        let underhand = shooter_opt
                            .and_then(|s| s.throw_strength)
                            .is_some_and(|st| st < 0.35);
                        WeaponActionKind::GrenadeThrow { underhand }
                    } else {
                        third_person_fire_action(ev_item)
                    };
                    session
                        .action_timers
                        .insert(player_id.clone(), (*ev_tick, kind));
                }
                if let Some(shooter) = shooter_opt {
                    let w_item = (*weapon_item_def).or_else(|| {
                        weapon
                            .as_deref()
                            .or(shooter.weapon.as_deref())
                            .and_then(weapon_name_to_item_def)
                            .map(u32::from)
                    });
                    session.charm_inertia.record_fire(
                        player_id,
                        CharmFireSample {
                            tick: *ev_tick,
                            weapon_item: w_item,
                            yaw: shooter.yaw,
                        },
                        tick_rate,
                    );
                }
            }
            RenderCombatEvent::Hurt {
                tick: ev_tick,
                victim_id,
                attacker_id,
                hitgroup,
                headshot,
                ..
            } if *ev_tick <= tick => {
                let zone = if *headshot || *hitgroup == 1 {
                    FlinchZone::Head
                } else if *hitgroup == 3 {
                    FlinchZone::Stomach
                } else {
                    FlinchZone::Chest
                };
                if session
                    .flinch_timers
                    .get(victim_id)
                    .is_none_or(|(t, _, _)| *t <= *ev_tick)
                {
                    let dir = attacker_id
                        .as_deref()
                        .and_then(|aid| snapshot.players.iter().find(|p| p.id == aid))
                        .zip(snapshot.players.iter().find(|p| p.id == *victim_id))
                        .map_or(FlinchDirection::Front, |(attacker, victim)| {
                            let bearing_deg = (attacker.position[1] - victim.position[1])
                                .atan2(attacker.position[0] - victim.position[0])
                                .to_degrees();
                            let rel = (bearing_deg - victim.yaw + 540.0).rem_euclid(360.0) - 180.0;
                            FlinchDirection::from_relative_angle_deg(rel)
                        });
                    session
                        .flinch_timers
                        .insert(victim_id.clone(), (*ev_tick, zone, dir));
                }
            }
            _ => {}
        }
    }
    (
        tick > session.last_emitted_event_tick,
        round_changed,
        seeked_back,
    )
}
