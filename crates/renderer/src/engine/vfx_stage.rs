//! Stage 5a: stepping volumetric smoke, ground fire, combat FX, and round decals.

use std::collections::HashMap;

use glam::Vec3;

use crate::{
    camera::{CameraMode, source_angles_to_forward, source_to_world},
    decals_gpu::WorldCollisionBvh,
    fire_gpu::{FireKind, GroundFireInput},
    fx_gpu::{
        CombatFrameInput, FlyingGrenadeState, GrenadeKind, MagDropEvent, PlantedC4State,
        TracerInput, WeaponAttachmentTransforms, combat_shot_has_tracer,
    },
    scene::{RenderCombatEvent, SceneFrameSnapshot, active_pov_player, weapon_name_to_item_def},
    shadows_gpu::DynamicPointLight as ShadowPointLight,
    smoke_gpu::{SmokeCloudInput, SmokeTeam},
    viewmodel_gpu::{ITEM_MOLOTOV, pov_molotov_wick_light, solve_pov_eye_height},
};

use super::{
    NativeSceneEngine,
    combat_events::{emit_combat_events, hits_body, receiver_behind_hit, unconfirmed_ray},
    decals_stage::replay_decal_events,
    round_decals::DecalUpdate,
    smoke_fields::utility_id,
    types::hash_u32,
};

pub(super) fn capture_frame_sec(snapshot: &SceneFrameSnapshot) -> f32 {
    snapshot
        .shot
        .map(|shot| shot.fps)
        .filter(|&fps| fps > 0)
        .map_or(0., |fps| 1. / fps as f32)
}

/// Resample flying tracers on every presentation, independently of the
/// one-shot event cursor. Both recorded segments and firing rays use the same
/// live muzzle, flight profile and ribbon. Impact emission stays on the
/// one-shot clock so resampling a tracer never creates another impact.
fn frame_tracers(
    snapshot: &SceneFrameSnapshot,
    bvh: Option<&WorldCollisionBvh>,
    pov_id: Option<&str>,
    pov_muzzle: Option<Vec3>,
    attachments: &HashMap<String, WeaponAttachmentTransforms>,
) -> Vec<TracerInput> {
    if !snapshot.show_utilities {
        return Vec::new();
    }
    let simulation_step_sec = 1. / snapshot.tick_rate.max(1.0) as f32;
    let segments = snapshot.tracers.iter().map(|tr| {
        let start = source_to_world(tr.start);
        let mut end = source_to_world(tr.end);
        let pov = tr.player_id.is_some() && tr.player_id.as_deref() == pov_id;
        // Preserve the recorded contact time before replacing the eye ray
        // by a muzzle ray converging on the wall chip behind the player.
        let mut body_distance = None;
        if let Some(age) = tr.age_sec
            && combat_shot_has_tracer(tr.weapon_item_def, tr.silenced, tr.shot_index, pov)
            && hits_body(
                &snapshot.events,
                (snapshot.tick - f64::from(age) * snapshot.tick_rate).round(),
                tr.start,
                tr.end,
            )
        {
            body_distance = Some(start.distance(end));
            if let Some(hit) = bvh.and_then(|world| receiver_behind_hit(world, start, end)) {
                end = hit.point;
            }
        }
        (
            tr.player_id.as_deref(),
            TracerInput {
                start_world: start,
                end_world: end,
                body_distance,
                pov,
                age_sec: tr
                    .age_sec
                    .unwrap_or_else(|| (1.0 - tr.alpha.clamp(0.0, 1.0)) * TracerInput::MAX_AGE_SEC),
                simulation_step_sec,
                weapon_item_def: tr.weapon_item_def,
                suppressed: tr.silenced,
                shot_index: tr.shot_index,
            },
        )
    });
    let rays = snapshot.events.iter().filter_map(|event| {
        let RenderCombatEvent::Fire {
            tick,
            player_id,
            weapon_item_def,
            silenced,
            ray: Some(ray),
            ..
        } = event
        else {
            return None;
        };
        let age_sec = ((snapshot.tick - tick) / snapshot.tick_rate.max(1.0)) as f32;
        let shot_index = Some(ray.shot_index);
        let pov = Some(player_id.as_str()) == pov_id;
        // Avoid a BVH query for an expired shot or a round with no tracer.
        if !(0.0..TracerInput::MAX_AGE_SEC).contains(&age_sec)
            || !combat_shot_has_tracer(*weapon_item_def, *silenced, shot_index, pov)
        {
            return None;
        }
        let path = unconfirmed_ray(bvh, &snapshot.events, *tick, *weapon_item_def, ray)?;
        Some((
            Some(player_id.as_str()),
            TracerInput {
                start_world: path.start,
                end_world: path.end,
                body_distance: None,
                pov,
                age_sec,
                simulation_step_sec,
                weapon_item_def: *weapon_item_def,
                suppressed: *silenced,
                shot_index,
            },
        ))
    });
    segments
        .chain(rays)
        .filter_map(|(player, mut tr)| {
            let ray = tr.end_world - tr.start_world;
            let length = ray.length();
            if length < 1.0 {
                return None;
            }
            tr.start_world = if tr.pov {
                pov_muzzle?
            } else if let Some(att) = player.and_then(|id| attachments.get(id)) {
                att.muzzle.w_axis.truncate()
            } else {
                tr.start_world + ray / length * length.min(22.0)
            };
            // A wall can be closer than the muzzle. Never send the tracer backwards.
            ((tr.end_world - tr.start_world).dot(ray) > 0.0).then_some(tr)
        })
        .collect()
}

impl NativeSceneEngine {
    /// Runs Stage 5: volumetric smoke, ground fire, combat FX, and deterministic world decals.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_vfx_stage(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        tick: f64,
        player_muzzle_transforms: &HashMap<String, WeaponAttachmentTransforms>,
        emitted_mag_drops: &mut Vec<MagDropEvent>,
        elapsed_sec: f32,
    ) -> Vec<ShadowPointLight> {
        let tick_rate = snapshot.tick_rate.max(1.0);
        let round_num = snapshot.round_number;
        let decal_time_sec = if tick > 0.0 {
            (tick / tick_rate) as f32
        } else {
            elapsed_sec
        };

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

        let mut smoke_inputs: Vec<SmokeCloudInput> = Vec::new();
        let mut fire_inputs: Vec<GroundFireInput> = Vec::new();
        let mut flying_grenades: Vec<FlyingGrenadeState> = Vec::new();
        let mut combat_input = CombatFrameInput {
            round_index: round_num.unwrap_or(0),
            tick,
            tick_rate,
            // Use the shot clock so seeks and paused redraws sample the same exposure.
            capture_frame_sec: capture_frame_sec(snapshot),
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
                    let age = util.age_sec;
                    let clock_sec = util.smoke_clock_sec.unwrap_or_else(|| {
                        if tick > 0.0 {
                            (tick / tick_rate) as f32
                        } else {
                            age
                        }
                    });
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
                    let age = util.age_sec;
                    // Official CS2 inferno lifetimes: T Molotov = 7.0s, CT Incendiary = 5.5s (May 2024 patch).
                    let default_dur = if kind == FireKind::Incendiary {
                        5.5
                    } else {
                        7.0
                    };
                    let dur = util.duration_sec.unwrap_or(default_dur);
                    fire_inputs.push(GroundFireInput {
                        id: uid,
                        kind,
                        origin_source: util.position,
                        impact_velocity: util.velocity,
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
                                    source_to_world(cell.position),
                                    burn_birth + cell.birth_sec,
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
                    &mut session.decals,
                    bvh,
                    events,
                    tick,
                    tick_rate,
                    decal_time_sec,
                );
                if rebuild {
                    session.decals.end_round_rebuild();
                }
            });
        }

        // Muzzle sprites are attached each frame, including a paused redraw
        // after the first-person model finishes loading. One-shot effects
        // still use the event cursor in emit_combat_events.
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

        if let Some(map) = &self.map {
            map.place_shards(&mut combat_input.breakables);
            if let Some(probes) = map.raw_actor_probes.as_deref() {
                for hit in &mut combat_input.hurt_events {
                    let [r, g, b, sun] = crate::decals_gpu::sample_actor_probes_directional(
                        probes,
                        hit.victim_pos_world,
                        Vec3::Y,
                    );
                    hit.set_probe_tint(Vec3::new(r, g, b) + map.sun_color * sun);
                }
            }
        }
        combat_input.flying_grenades = flying_grenades;
        let pov_molotov = pov_held_molotov_wick(
            session.camera.mode,
            snapshot,
            session.pov_molotov_wick_world,
            session.pov_molotov_wick_fx_world,
        );
        combat_input.pov_molotov_wick_world = pov_molotov.map(|(_, fx_pos, _)| fx_pos);

        combat_input.tracers = frame_tracers(
            snapshot,
            bvh,
            active_pov_player(session.camera.mode, snapshot).map(|p| p.id.as_str()),
            session.pov_muzzle_fx_world.map(|muzzle| muzzle.position),
            player_muzzle_transforms,
        );

        // Update volumetric smoke clouds, ground fire (attenuated by smoke), and combat FX.
        session.smoke_system.update_clouds_from(
            &self.gpu.queue,
            smoke_inputs
                .iter()
                .map(|cloud| (cloud, session.smoke_fields.get(cloud.id))),
        );
        session.fire_system.update(&fire_inputs, bvh, elapsed_sec);
        session.combat_fx.step(&combat_input, bvh);
        *emitted_mag_drops = std::mem::take(&mut combat_input.mag_drops);

        let mut combined_point_lights: Vec<ShadowPointLight> = Vec::new();
        for l in session.fire_system.dynamic_point_lights() {
            combined_point_lights.push(ShadowPointLight {
                position: l.center_world,
                inverse_square: false,
                radius: l.radius,
                color: Vec3::from_array(l.color),
                intensity: l.intensity,
            });
        }
        for l in session.combat_fx.dynamic_point_lights() {
            combined_point_lights.push(ShadowPointLight {
                position: l.center_world,
                inverse_square: l.inverse_square,
                radius: l.radius,
                color: Vec3::from_array(l.color),
                intensity: l.intensity,
            });
        }

        if let Some((wick_world, _, eye_world)) = pov_molotov {
            combined_point_lights.push(pov_molotov_wick_light(wick_world, eye_world, elapsed_sec));
        }

        combined_point_lights
    }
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
    let eye =
        source_to_world(pov.position) + Vec3::Y * solve_pov_eye_height(pov.duck, pov.eye_offset_z);
    let fwd = source_angles_to_forward(pov.yaw, pov.pitch);
    let right = fwd.cross(Vec3::Y).normalize_or_zero();
    let up = right.cross(fwd).normalize_or_zero();
    let hand = if pov.left_handed { -1.0 } else { 1.0 };
    let fallback = eye + fwd * 18.0 + right * (6.0 * hand) - up * 4.5;
    let light_pos = wick_world.unwrap_or(fallback);
    let fx_pos = wick_fx_world.unwrap_or(fallback);
    Some((light_pos, fx_pos, eye))
}

#[test]
fn tracer_rays_follow_cadence_stop_at_walls_and_yield_to_recorded_segments() {
    use crate::{
        RenderFireRay, RenderTracerState,
        decals_gpu::{CollisionTriangle, SurfaceMaterialKind},
    };
    let wall = WorldCollisionBvh::from_triangles(vec![CollisionTriangle::new(
        Vec3::new(300., -150., -150.),
        Vec3::new(300., 150., -150.),
        Vec3::new(300., 0., 150.),
        true,
        SurfaceMaterialKind::Concrete,
    )]);
    let origin = [0., 0., 64.];
    let fire = |tick, shot_index, silenced| RenderCombatEvent::Fire {
        tick,
        player_id: "shooter".into(),
        weapon: None,
        weapon_item_def: Some(33),
        silenced,
        ray: Some(RenderFireRay {
            origin,
            yaw: 0.,
            pitch: 0.,
            shot_index,
        }),
    };
    let muzzle = Vec3::new(21., 59., 4.);
    let mut frame = SceneFrameSnapshot {
        tick: 100.5,
        tick_rate: 64.,
        show_utilities: true,
        events: vec![
            fire(90., 0, false), // expired
            fire(99., 0, true),  // suppressed
            fire(100., 3, false),
            fire(105., 6, false), // future
        ],
        ..Default::default()
    };
    let sample = |frame: &SceneFrameSnapshot, socket| {
        frame_tracers(frame, Some(&wall), Some("shooter"), socket, &HashMap::new())
    };
    assert!(sample(&frame, None).is_empty());
    assert!(sample(&frame, Some(Vec3::X * 320.)).is_empty());
    let rays = sample(&frame, Some(muzzle));
    assert_eq!(rays.len(), 1);
    let ray = rays[0];
    assert_eq!(ray.start_world, muzzle);
    assert_eq!(ray.body_distance, None);
    assert!(ray.pov);
    assert!(!frame_tracers(&frame, Some(&wall), None, None, &HashMap::new())[0].pov);
    assert!(ray.end_world.abs_diff_eq(Vec3::new(300., 64., 0.), 1e-3));
    assert_eq!(ray.age_sec, 0.5 / 64.);
    assert_eq!(ray.shot_index, Some(3));
    assert!(frame.round_decal_events.is_empty());
    assert_eq!(sample(&frame, Some(muzzle))[0].end_world, ray.end_world);

    let end = [110., 0., 55.];
    frame.events.push(RenderCombatEvent::Impact {
        tick: 100.,
        start: origin,
        end,
    });
    frame.tracers.push(RenderTracerState {
        start: origin,
        end,
        player_id: Some("shooter".into()),
        weapon_item_def: Some(33),
        shot_index: Some(3),
        age_sec: Some(ray.age_sec),
        ..Default::default()
    });
    let confirmed = sample(&frame, Some(muzzle));
    assert_eq!(confirmed.len(), 1);
    assert_eq!(confirmed[0].start_world, muzzle);
    assert_eq!(confirmed[0].end_world, source_to_world(end));
    assert_eq!(confirmed[0].body_distance, None);
    assert!(confirmed[0].pov);
    frame.events.push(RenderCombatEvent::Hurt {
        tick: 100.,
        attacker_id: Some("shooter".into()),
        victim_id: "victim".into(),
        damage: 17.,
        headshot: false,
        hitgroup: 2,
        armor_damage: 0.,
        hit_pose: Some(crate::scene::RenderHitPose {
            victim_position: [110., 0., 0.],
            victim_duck: 0.,
            victim_yaw: 0.,
            attacker_position: Some([0.; 3]),
            attacker_duck: 0.,
            attacker_eye_z: Some(64.),
            blood_trace: Some([origin, end]),
            screen_hit: None,
        }),
    });
    let continued = sample(&frame, Some(muzzle));
    assert_eq!(continued.len(), 1);
    let behind = Vec3::new(300., 64. - 9. * 300. / 110., 0.);
    assert!(continued[0].end_world.abs_diff_eq(behind, 1e-3));
    assert_eq!(
        continued[0].body_distance,
        Some(source_to_world(origin).distance(source_to_world(end)))
    );
    assert_eq!(frame.tracers[0].end, end);
    // A round between remote tracers still leaves a streak in the scope
    // of the firing player's camera, including when it is only a ray.
    frame.events = vec![fire(100., 2, false)];
    frame.tracers.clear();
    assert_eq!(sample(&frame, Some(muzzle)).len(), 1);
    assert!(frame_tracers(&frame, Some(&wall), None, None, &HashMap::new()).is_empty());
    frame.show_utilities = false;
    assert!(sample(&frame, Some(muzzle)).is_empty());
}
