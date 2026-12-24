//! Stage 3a: timeline sync, combat timer updates, and Animgraph2 per-player pose driver.

use std::sync::Arc;

use glam::Vec3;

use crate::{
    actor_cosmetics_gpu::{CharmFireSample, CharmMotionSample},
    animation_rig::{
        FOOT_IK_PROBE_RANGE, FlinchDirection, FlinchZone, PlayerAnimInput, WeaponActionKind,
        airborne_root_offset, is_grenade_weapon, plant_feet_on_ground, third_person_fire_action,
    },
    camera::{CameraMode, source_to_world},
    fx_gpu::MagDropEvent,
    replay_store::RemoteTime,
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player, weapon_name_to_item_def},
    viewmodel_gpu::{cs2_duck_eye_height, solve_pov_eye_height},
};

use super::{
    NativeSceneEngine,
    actor_prep_scratch::ActorPrepScratch,
    actors_ragdoll::{bake_player_corpses, resolve_player_action_and_flinch},
    session::ViewportSession,
    types::{QueuedCosmetic, hash_u32},
};

impl NativeSceneEngine {
    /// Runs Stage 3: timeline sync, Animgraph2 evaluation, ragdolls, cosmetics, weapons, and bone upload.
    pub(super) fn prepare_actors_stage(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        camera_mode: CameraMode,
    ) -> ActorPrepScratch {
        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate.max(1.0);
        let remote = RemoteTime::new(tick, tick_rate, snapshot.shot);
        let round_num = snapshot.round_number;
        let pov_player_id = active_pov_player(camera_mode, snapshot).map(|p| p.id.as_str());

        // Reuse persistent scratch buffers (capacity retained, recycled at frame end).
        let mut actors = self.actor_prep.begin_frame();
        self.actor_bones_scratch.clear();
        self.ao_proxies.clear();

        let next_tick = {
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let previous = session.last_processed_tick;
            let same_round = session.last_round == round_num;
            sync_timeline_and_combat_timers(session, snapshot, tick, tick_rate, round_num);
            if same_round || previous.is_none() {
                next_frame_tick(snapshot, previous)
            } else {
                None
            }
        };

        // Evaluate all players (living + ragdoll corpses) when AnimRig is loaded.
        if snapshot.show_players
            && let Some(rig) = self.anim_rig.as_ref()
        {
            let rig_clone = Arc::clone(rig);
            bake_player_corpses(self, viewport_id, &rig_clone, tick_rate, None);

            for player in snapshot.render_players() {
                let is_local_pov = player.alive && pov_player_id == Some(player.id.as_str());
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
                            recorded_pose: player.pose.as_ref(),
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
                            death_hit_zone: death.map_or(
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
                    let view_step = solve_pov_eye_height(player.duck, player.eye_offset_z)
                        - cs2_duck_eye_height(player.duck);
                    plant_feet_on_ground(&rig_clone, &mut pose, hull_floor_y, view_step, |column| {
                        bvh.ground_below(column, FOOT_IK_PROBE_RANGE, FOOT_IK_PROBE_RANGE)
                            .map(|hit| hit.point.y)
                    })
                } else if !player.on_ground
                    && player.alive
                    && !player.on_ladder
                    && let Some(packet) = &player.pose
                    && let Some(eye_z) = player.eye_offset_z
                {
                    let offset = airborne_root_offset(packet, player.duck, eye_z);
                    pose.player_world.w_axis.y += offset;
                    offset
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
                        actors.emitted_mag_drops.push(MagDropEvent {
                            position_world: hand_pos,
                            velocity_world: Vec3::new(0.0, -25.0, 0.0),
                            weapon: player.weapon.clone().unwrap_or_default(),
                            seed: hash_u32(&(&player.id, tick.to_bits())),
                        });
                    }
                }

                // The POV rig casts its full body shadow, even when the legs
                // prepass clips the upper body from the camera.
                let agent = self.queue_player_agent_draw(
                    &rig_clone,
                    &pose,
                    player,
                    agent_ref,
                    if is_local_pov {
                        &mut actors.local_pov_legs
                    } else {
                        &mut actors.queued_draws
                    },
                    &mut actors.dynamic_casters,
                );
                let weapons = if is_local_pov {
                    &mut actors.local_pov_weapons
                } else {
                    &mut actors.queued_draws
                };

                // Hand off to the detached entity on the same packet as Drops::at.
                if !player.alive && death_tick_opt.is_none_or(|dt| remote.received_tick >= dt) {
                    continue;
                }

                self.queue_player_held_weapon(
                    viewport_id,
                    &rig_clone,
                    &pose,
                    player,
                    weapons,
                    &mut actors.player_muzzle_transforms,
                );

                if !player.alive {
                    continue;
                }

                self.queue_player_secondary_weapons(
                    &rig_clone,
                    &pose,
                    player,
                    agent.as_ref(),
                    weapons,
                );
            }

            // Animation and foot IK have now recorded this frame's launch pose.
            // A predicted solve stays invisible until the actual kill confirms it.
            let session = self.sessions.get(viewport_id).expect("session exists");
            if let Some(through) = next_tick
                && let Some(replay) = &session.replay
                && let Some(event) = replay.store.next_death(tick, through)
                && let Some(death) = session
                    .camera
                    .recorded_deaths
                    .preview_death(event, snapshot)
            {
                bake_player_corpses(self, viewport_id, &rig_clone, tick_rate, Some(&death));
            }
        }

        self.queue_world_weapons(snapshot, &mut actors.queued_draws);
        self.build_prev_actor_bones(viewport_id, &actors.queued_draws);
        self.upload_actor_bones();

        actors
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

fn next_frame_tick(snapshot: &SceneFrameSnapshot, previous: Option<f64>) -> Option<f64> {
    let rate = snapshot.tick_rate.max(1.0);
    let step = previous.map(|previous| snapshot.tick - previous);
    if step.is_some_and(|step| step <= 0.0 || step > rate * 0.25) {
        return None;
    }
    let interval = snapshot
        .shot
        .filter(|shot| shot.fps > 0)
        .map(|shot| rate / f64::from(shot.fps))
        .or(step)?;
    Some(snapshot.tick + interval + 1e-6)
}

fn sync_timeline_and_combat_timers(
    session: &mut ViewportSession,
    snapshot: &SceneFrameSnapshot,
    tick: f64,
    tick_rate: f64,
    round_num: Option<u32>,
) {
    let round_changed =
        round_num.is_some() && session.last_round.is_some() && round_num != session.last_round;
    let seeked_back = session
        .last_processed_tick
        .is_some_and(|prev| tick < prev - 1e-3);
    if round_changed || seeked_back {
        session.reset_combat_render_state();
    } else if let Some(previous) = session.last_processed_tick {
        // A paused redraw must not close a bullet tunnel. The capture and
        // viewport clocks can advance by different amounts per presentation.
        session
            .smoke_system
            .step_holes(((tick - previous) / tick_rate) as f32);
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
                if !is_grenade_weapon(ev_item)
                    && shooter_opt.is_some_and(|p| {
                        !super::combat_events::holds_fired_weapon(
                            p,
                            *ev_tick,
                            ev_item.map(u32::from),
                        )
                    })
                {
                    continue;
                }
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
}

#[cfg(test)]
mod tests {
    use super::{SceneFrameSnapshot, next_frame_tick};

    #[test]
    fn death_lookahead_uses_the_shot_grid_or_one_continuous_frame() {
        let mut frame = SceneFrameSnapshot {
            tick: 112.5,
            tick_rate: 64.0,
            ..Default::default()
        };
        assert!(next_frame_tick(&frame, None).is_none());
        assert!((next_frame_tick(&frame, Some(112.25)).unwrap() - 112.75).abs() < 1e-5);
        frame.shot = Some(crate::ReplayShot {
            start_tick: 100,
            fps: 128,
            pov: None,
        });
        assert!((next_frame_tick(&frame, Some(112.25)).unwrap() - 113.0).abs() < 1e-5);
        for previous in [112.5, 113.0, 90.0] {
            assert!(next_frame_tick(&frame, Some(previous)).is_none());
        }
    }
}
