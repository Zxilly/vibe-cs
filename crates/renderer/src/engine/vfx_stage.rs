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
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player, weapon_name_to_item_def},
    shadows_gpu::{DynamicPointLight as ShadowPointLight, ShadowSmokeSphere},
    viewmodel_gpu::{
        ITEM_MOLOTOV, pov_molotov_wick_light, pov_muzzle_flash_light, solve_pov_eye_height,
    },
    smoke_gpu::{
        SmokeBlastHole, SmokeBulletTunnel, SmokeCloudInput, SmokeTeam,
    },
};

use super::{
    NativeSceneEngine,
    combat_events::emit_combat_events,
    decals_stage::replay_decal_events,
    round_decals::DecalUpdate,
    smoke_fields::utility_id,
    types::hash_u32,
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
        tick: f64,
        player_muzzle_transforms: &HashMap<String, crate::fx_gpu::WeaponAttachmentTransforms>,
        emitted_mag_drops: &mut Vec<MagDropEvent>,
        is_new_events_window: bool,
        round_changed: bool,
        seeked_back: bool,
        elapsed_sec: f32,
        dt_sec: f32,
    ) -> VfxStageOutput {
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
        // Active map gradient fog for combat FX / decal fog parity with `map_full.wgsl::eval_map_fog`.
        let map_fog = self.map.as_ref().map_or([[0.0; 4]; 3], |m| {
            let lu = &m.lighting.uniforms;
            [lu.grad_fog, lu.grad_fog_height, lu.grad_fog_color]
        });
        let session = self.sessions.get_mut(viewport_id).expect("session exists");

        session.decals.set_decal_time(decal_time_sec);
        session.decals.set_map_fog(map_fog);
        session.combat_fx.set_map_fog(map_fog);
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
                let uid = utility_id(util, u_idx);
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
                        prev_voxels: None,
                        curr_voxels: None,
                        field_mix: util.smoke_field_mix.clamp(0.0, 1.0),
                    });
                } else if kind_lower.contains("molotov") || kind_lower.contains("inc") {
                    let kind = FireKind::from_name(&kind_lower);
                    let age = if util.age_sec > 0.0 { util.age_sec } else { 1.5 };
                    // Official CS2 inferno lifetimes: T Molotov = 7.0s, CT Incendiary = 5.5s (May 2024 patch).
                    let default_dur = if kind == FireKind::Incendiary { 5.5 } else { 7.0 };
                    let dur = util.duration_sec.unwrap_or(default_dur);
                    fire_inputs.push(GroundFireInput {
                        id: uid,
                        kind,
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

        let has_round_decal_stream = session.round_decals.active();
        if let Some(bvh) = bvh {
            session.round_decals.apply(|update| {
                let (events, rebuild) = match update {
                    DecalUpdate::Rebuild(events) => (events, true),
                    DecalUpdate::Append(events) => (events, false),
                };
                if rebuild {
                    session.decals.begin_round_rebuild();
                }
                replay_decal_events(
                    &mut session.decals, bvh, events, snapshot, tick, tick_rate, decal_time_sec,
                );
                if rebuild {
                    session.decals.end_round_rebuild();
                }
            });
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
        let pov_molotov = pov_held_molotov_wick(
            session.camera.mode,
            snapshot,
            session.pov_molotov_wick_world,
            session.pov_molotov_wick_fx_world,
        );
        combat_input.pov_molotov_wick_world = pov_molotov.map(|(_, fx_pos, _)| fx_pos);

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
            .update_clouds_from(
                &self.gpu.queue,
                smoke_inputs.iter().map(|cloud| (cloud, session.smoke_fields.get(cloud.id))),
            );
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
        if let Some((wick_world, _, eye_world)) = pov_molotov {
            combined_point_lights.push(pov_molotov_wick_light(wick_world, eye_world, elapsed_sec));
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

/// Returns `(wick_world, wick_fx_world, eye_world)` when the active POV player is alive and
/// holding a T Molotov (`ITEM_MOLOTOV`), so its burning cloth wick emits flame & firelight.
fn pov_held_molotov_wick(
    mode: CameraMode,
    snapshot: &SceneFrameSnapshot,
    wick_world: Option<Vec3>,
    wick_fx_world: Option<Vec3>,
) -> Option<(Vec3, Vec3, Vec3)> {
    let pov = active_pov_player(mode, snapshot)?;
    if !pov.alive {
        return None;
    }
    let item = pov
        .weapon_item_def
        .and_then(|v| u16::try_from(v).ok())
        .or_else(|| pov.weapon.as_deref().and_then(weapon_name_to_item_def));
    if item != Some(ITEM_MOLOTOV) {
        return None;
    }
    let eye = source_to_world(pov.position) + Vec3::Y * solve_pov_eye_height(pov.duck, pov.eye_offset_z);
    let fwd = source_angles_to_forward(pov.yaw, pov.pitch);
    let right = fwd.cross(Vec3::Y).normalize_or_zero();
    let up = right.cross(fwd).normalize_or_zero();
    let hand = if pov.left_handed { -1.0 } else { 1.0 };
    let fallback = eye + fwd * 18.0 + right * (6.0 * hand) - up * 4.5;
    let light_pos = wick_world.unwrap_or(fallback);
    let fx_pos = wick_fx_world.unwrap_or(fallback);
    Some((light_pos, fx_pos, eye))
}
