//! Stage 4a: stepping volumetric smoke, ground fire, combat FX, and round decals.

use std::collections::HashMap;

use glam::Vec3;

use crate::{
    camera::{CameraMode, source_angles_to_forward, source_to_world},
    fire_gpu::{FireKind, GroundFireInput},
    fx_gpu::{
        CombatFrameInput, FlyingGrenadeState, GrenadeKind, MagDropEvent, PlantedC4State,
        TracerInput,
    },
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player},
    shadows_gpu::{DynamicPointLight as ShadowPointLight, ShadowSmokeSphere},
    viewmodel_gpu::{pov_muzzle_flash_light, solve_pov_eye_height},
    smoke_gpu::{
        SmokeBlastHole, SmokeBulletTunnel, SmokeCloudInput, SmokeTeam, decode_smoke_field_cells,
    },
};

use super::{
    NativeSceneEngine,
    combat_events::emit_combat_events,
    decals_stage::replay_decal_events,
    session::CachedDecodedSmokeRuns,
    types::{hash_u32, hash_u64},
};

pub(super) struct VfxStageOutput {
    pub(super) smoke_shadow_spheres: Vec<ShadowSmokeSphere>,
    pub(super) blast_holes: Vec<SmokeBlastHole>,
    pub(super) bullet_tunnels: Vec<SmokeBulletTunnel>,
    pub(super) combined_point_lights: Vec<ShadowPointLight>,
}

impl NativeSceneEngine {
    /// Runs Stage 4: volumetric smoke, ground fire, combat FX, and deterministic world decals.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_vfx_stage(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        player_muzzle_transforms: &HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
        emitted_mag_drops: &mut Vec<MagDropEvent>,
        is_new_events_window: bool,
        round_changed: bool,
        seeked_back: bool,
        elapsed_sec: f32,
        dt_sec: f32,
    ) -> VfxStageOutput {
        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate.max(1.0);
        let round_num = snapshot.round_number;
        let decal_time_sec = if tick > 0.0 {
            (tick / tick_rate) as f32
        } else {
            elapsed_sec
        };

        // Breakables the replay hid since the last step (`apply_dynamic_props`).
        let hidden_breakables = self
            .map
            .as_mut()
            .map(|m| std::mem::take(&mut m.pending_shatters))
            .unwrap_or_default();
        let bvh = self.map.as_ref().map(|m| &m.collision_bvh);
        let session = self.sessions.get_mut(viewport_id).expect("session exists");

        session.decals.set_decal_time(decal_time_sec);
        session.smoke_system.step_holes(dt_sec);

        let mut smoke_inputs: Vec<SmokeCloudInput> = Vec::new();
        let mut fire_inputs: Vec<GroundFireInput> = Vec::new();
        let mut flying_grenades: Vec<FlyingGrenadeState> = Vec::new();
        let mut combat_input = CombatFrameInput {
            round_index: round_num.unwrap_or(0),
            tick,
            tick_rate,
            mag_drops: std::mem::take(emitted_mag_drops),
            ..CombatFrameInput::default()
        };

        if snapshot.show_utilities {
            for (u_idx, util) in snapshot.utilities.iter().enumerate() {
                let uid = util
                    .id
                    .as_deref()
                    .map_or(u_idx as u64 + 1, hash_u64);
                let kind_lower = util.kind.to_ascii_lowercase();
                if util.flying {
                    let vel_world = util
                        .velocity
                        .map_or(Vec3::ZERO, |v| Vec3::new(v[0], v[2], -v[1]));
                    flying_grenades.push(FlyingGrenadeState {
                        id: uid,
                        kind: GrenadeKind::from_name(&kind_lower),
                        position_world: source_to_world(util.position),
                        velocity_world: vel_world,
                        team_ct: util
                            .team
                            .as_deref()
                            .is_some_and(|t| t.eq_ignore_ascii_case("ct")),
                        age_sec: util.age_sec,
                    });
                    continue;
                }
                if kind_lower.contains("smoke") {
                    let team = match util.team.as_deref() {
                        Some(t) if t.eq_ignore_ascii_case("ct") => SmokeTeam::Ct,
                        Some(t) if t.eq_ignore_ascii_case("t") => SmokeTeam::T,
                        _ => SmokeTeam::Neutral,
                    };
                    let curr_bytes = util.smoke_field.as_deref().filter(|b| !b.is_empty());
                    let prev_bytes = util.prev_smoke_field.as_deref().filter(|b| !b.is_empty());
                    let (curr_voxels, prev_voxels) = if let Some(util_id) = util.id.as_ref() {
                        let ch = curr_bytes.map_or(0, hash_u64);
                        let ph = prev_bytes.map_or(0, hash_u64);
                        let entry = session
                            .cached_smoke_runs
                            .entry(util_id.clone())
                            .or_insert_with(|| CachedDecodedSmokeRuns {
                                curr_hash: u64::MAX,
                                curr: None,
                                prev_hash: u64::MAX,
                                prev: None,
                            });
                        if entry.curr_hash != ch {
                            entry.curr = curr_bytes.map(decode_smoke_field_cells);
                            entry.curr_hash = ch;
                        }
                        if entry.prev_hash != ph {
                            entry.prev = prev_bytes.map(decode_smoke_field_cells);
                            entry.prev_hash = ph;
                        }
                        (entry.curr.clone(), entry.prev.clone())
                    } else {
                        (
                            curr_bytes.map(decode_smoke_field_cells),
                            prev_bytes.map(decode_smoke_field_cells),
                        )
                    };
                    let age = if util.age_sec > 0.0 { util.age_sec } else { 3.5 };
                    let clock_sec = util
                        .smoke_clock_sec
                        .unwrap_or_else(|| if tick > 0.0 { (tick / tick_rate) as f32 } else { age });
                    smoke_inputs.push(SmokeCloudInput {
                        id: uid,
                        origin_source: util.position,
                        radius: util.radius.max(120.0),
                        age_sec: age,
                        clock_sec,
                        duration_sec: util.duration_sec.unwrap_or(18.0),
                        opacity: util.alpha.clamp(0.0, 1.0),
                        team,
                        custom_dye: util.smoke_color,
                        prev_voxels,
                        curr_voxels,
                        field_mix: util.smoke_field_mix.clamp(0.0, 1.0),
                    });
                } else if kind_lower.contains("molotov") || kind_lower.contains("inc") {
                    let age = if util.age_sec > 0.0 { util.age_sec } else { 1.5 };
                    let dur = util.duration_sec.unwrap_or(7.0);
                    fire_inputs.push(GroundFireInput {
                        id: uid,
                        kind: FireKind::from_name(&kind_lower),
                        origin_source: util.position,
                        flames_source: util.fire_cells.clone(),
                        radius: util.radius.max(95.0),
                        age_sec: age,
                        duration_sec: dur,
                        alpha: util.alpha.clamp(0.0, 1.0),
                    });
                    if let Some(b) = bvh {
                        let burn_birth = (decal_time_sec - age).max(0.0);
                        let burn_ext = Some(burn_birth + dur);
                        if util.fire_cells.is_empty() {
                            session.decals.add_molotov_burn_cell(
                                b,
                                source_to_world(util.position),
                                burn_birth,
                                burn_ext,
                                hash_u32(&(uid, 0u32)),
                            );
                        } else {
                            for (ci, &cell) in util.fire_cells.iter().enumerate() {
                                session.decals.add_molotov_burn_cell(
                                    b,
                                    source_to_world(cell),
                                    burn_birth,
                                    burn_ext,
                                    hash_u32(&(uid, ci as u32)),
                                );
                            }
                        }
                    }
                }
            }
        }

        // Planted C4 LED / detonation state.
        if snapshot.show_bomb
            && let Some(bomb) = &snapshot.bomb
            && (bomb.phase == "planted" || bomb.phase == "exploded" || bomb.phase == "defused")
        {
            let planted_age = bomb
                .planted_at_tick
                .map_or(elapsed_sec.rem_euclid(40.0), |pt| {
                    ((tick - pt) / tick_rate).max(0.0) as f32
                });
            let timer_sec = match (bomb.planted_at_tick, bomb.explode_at_tick) {
                (Some(pt), Some(et)) if et > pt => ((et - pt) / tick_rate) as f32,
                _ => 40.0,
            };
            let detonated_age_sec = (bomb.phase == "exploded").then(|| {
                bomb.explode_at_tick
                    .map_or(0.0, |et| ((tick - et) / tick_rate).max(0.0) as f32)
            });
            combat_input.planted_c4 = Some(PlantedC4State {
                position_world: source_to_world(bomb.position),
                planted_age_sec: planted_age,
                timer_sec,
                detonated_age_sec,
                defused: bomb.phase == "defused",
            });
        }

        // P0-12 + P1-11: Deterministic round decal rebuild on round change, backward seek,
        // or advancing `round_decal_revision`.
        let has_round_decal_stream =
            !snapshot.round_decal_events.is_empty() || snapshot.round_decal_revision.is_some();
        if !snapshot.round_decal_events.is_empty()
            && (snapshot.round_decal_revision != session.cached_round_decal_revision
                || session.cached_round_decal_events.is_empty())
        {
            session
                .cached_round_decal_events
                .clone_from(&snapshot.round_decal_events);
            session.cached_round_decal_revision = snapshot.round_decal_revision;
        }
        if has_round_decal_stream {
            let use_cached_events = snapshot.round_decal_events.is_empty()
                && snapshot.round_decal_revision.is_some()
                && snapshot.round_decal_revision == session.cached_round_decal_revision;
            let needs_rebuild = round_changed
                || seeked_back
                || snapshot.round_decal_revision != session.last_round_decal_revision;
            if needs_rebuild {
                if let Some(b) = bvh {
                    session.decals.begin_round_rebuild();
                    let round_events = if use_cached_events {
                        &session.cached_round_decal_events
                    } else {
                        &snapshot.round_decal_events
                    };
                    replay_decal_events(
                        &mut session.decals,
                        b,
                        round_events,
                        snapshot,
                        tick,
                        tick_rate,
                        decal_time_sec,
                    );
                    session.decals.end_round_rebuild();
                }
                session.last_round_decal_revision = snapshot.round_decal_revision;
            }
        }

        if is_new_events_window {
            emit_combat_events(
                session,
                bvh,
                snapshot,
                player_muzzle_transforms,
                &mut combat_input,
                has_round_decal_stream,
                tick,
                tick_rate,
                decal_time_sec,
            );
        }

        if round_changed || seeked_back {
            session.shattered_props.clear();
        }
        crate::map_gpu::prop_motion::merge_shatter_bursts(
            &mut combat_input.breakables,
            if is_new_events_window { hidden_breakables } else { Vec::new() },
            &mut session.shattered_props,
        );
        combat_input.flying_grenades = flying_grenades;

        // Deterministic CS2 flying bullet tracers anchored to weapon muzzles (never eye center).
        if snapshot.show_utilities && !snapshot.tracers.is_empty() {
            let pov_player = active_pov_player(session.camera.mode, snapshot);
            let pov_id = pov_player.map(|p| p.id.as_str());
            for tr in &snapshot.tracers {
                let raw_start = source_to_world(tr.start);
                let end_world = source_to_world(tr.end);
                let ray_delta = end_world - raw_start;
                let ray_len = ray_delta.length();
                if ray_len < 1.0 {
                    continue;
                }
                let ray_dir = ray_delta / ray_len;
                let start_world = if let Some(pid) = tr.player_id.as_deref() {
                    if pov_id == Some(pid) {
                        session
                            .pov_muzzle_fx_world
                            .or(session.pov_muzzle_world)
                            .unwrap_or_else(|| {
                                let right = ray_dir.cross(Vec3::Y).normalize_or_zero();
                                let up = right.cross(ray_dir).normalize_or_zero();
                                let hand = if pov_player.is_some_and(|p| p.left_handed) { -1.0 } else { 1.0 };
                                raw_start + ray_dir * ray_len.min(24.0) + right * (4.5 * hand) - up * 3.5
                            })
                    } else if let Some(att) = player_muzzle_transforms.get(pid) {
                        att.muzzle.w_axis.truncate()
                    } else {
                        raw_start + ray_dir * ray_len.min(22.0)
                    }
                } else {
                    raw_start + ray_dir * ray_len.min(22.0)
                };
                let age_sec = tr
                    .age_sec
                    .unwrap_or_else(|| (1.0 - tr.alpha.clamp(0.0, 1.0)) * 0.11);
                combat_input.tracers.push(TracerInput {
                    start_world,
                    end_world,
                    age_sec,
                    weapon_item_def: tr.weapon_item_def,
                    suppressed: tr.silenced,
                    shot_index: tr.shot_index,
                });
            }
        }

        // Update volumetric smoke clouds, ground fire (attenuated by smoke), and combat FX.
        session
            .smoke_system
            .update_clouds(&self.gpu.queue, &smoke_inputs);
        let bloom_smoke_slots = session.smoke_system.smoke_slots_for_fire_bloom();
        session
            .fire_system
            .update(&fire_inputs, bvh, Some(&session.smoke_system), elapsed_sec);
        session
            .fire_system
            .set_bloom_smoke_slots(&bloom_smoke_slots);
        session.combat_fx.step(&combat_input, bvh);
        *emitted_mag_drops = std::mem::take(&mut combat_input.mag_drops);

        let blast_holes = session.smoke_system.blast_holes().to_vec();
        let bullet_tunnels = session.smoke_system.bullet_tunnels().to_vec();

        let smoke_shadow_spheres: Vec<ShadowSmokeSphere> = session
            .smoke_system
            .active_shadow_spheres()
            .into_iter()
            .map(|s| ShadowSmokeSphere {
                center: s.center_world,
                radius: s.radius,
                opacity: s.opacity,
            })
            .collect();

        let mut combined_point_lights: Vec<ShadowPointLight> = Vec::new();
        for l in session.fire_system.dynamic_point_lights() {
            combined_point_lights.push(ShadowPointLight {
                position: l.center_world,
                radius: l.radius,
                color: Vec3::from_array(l.color),
                intensity: l.intensity,
            });
        }
        for l in session.combat_fx.dynamic_point_lights() {
            combined_point_lights.push(ShadowPointLight {
                position: l.center_world,
                radius: l.radius,
                color: Vec3::from_array(l.color),
                intensity: l.intensity,
            });
        }

        if let Some(light) = pov_muzzle_light(session.camera.mode, snapshot, session.pov_muzzle_world) {
            combined_point_lights.push(light);
        }

        VfxStageOutput {
            smoke_shadow_spheres,
            blast_holes,
            bullet_tunnels,
            combined_point_lights,
        }
    }
}

/// Warm first-person muzzle light for the POV shooter's latest shot, anchored at the previous
/// frame's viewmodel `muzzle_flash` attachment (eye + forward when the viewmodel is hidden).
/// Derived statelessly from demo time so pause and seek leave no residue.
fn pov_muzzle_light(
    mode: CameraMode,
    snapshot: &SceneFrameSnapshot,
    muzzle_world: Option<Vec3>,
) -> Option<ShadowPointLight> {
    let pov = active_pov_player(mode, snapshot)?;
    let (fire_tick, weapon, silenced) = snapshot
        .events
        .iter()
        .filter_map(|ev| match ev {
            RenderCombatEvent::Fire {
                tick,
                player_id,
                weapon,
                silenced,
                ..
            } if *player_id == pov.id && *tick <= snapshot.tick => Some((*tick, weapon, *silenced)),
            _ => None,
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let age_sec = ((snapshot.tick - fire_tick) / snapshot.tick_rate.max(1.0)) as f32;
    let eye = source_to_world(pov.position) + Vec3::Y * solve_pov_eye_height(pov.duck, pov.eye_offset_z);
    let fwd = source_angles_to_forward(pov.yaw, pov.pitch);
    let muzzle = muzzle_world.unwrap_or(eye + fwd * 24.0 - Vec3::Y * 4.0);
    let name = weapon
        .as_deref()
        .or(pov.weapon.as_deref())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let suppressed = silenced || name.contains("silencer") || name.contains("mp5sd");
    let bolt_action = name.contains("awp") || name.contains("ssg08");
    pov_muzzle_flash_light(muzzle, eye, age_sec, suppressed, bolt_action)
}
