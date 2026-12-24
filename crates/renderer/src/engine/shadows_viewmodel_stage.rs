//! Stage 6 (dynamic shadows) and Stage 4 (POV first-person viewmodel & optics/flash overlay).

use glam::Vec3;
use vibe_cs_source_assets::{NativeBloom, NativeExposure, NativeTonemap};

use crate::{
    camera::{CameraMatrices, CameraMode},
    scene::{
        RenderCombatEvent, RenderFlashMode, RenderPlayerState, SceneFrameSnapshot,
        active_pov_player, weapon_name_to_item_def,
    },
    shadows_gpu::{DynamicPointLight, ShadowCasterBounds, ShadowFrameInput, ShadowQuality},
    viewmodel_gpu::{
        CLASSIC_VIEWMODEL_PROFILE, ITEM_AUG, ITEM_SG553, PovFlashMode, PovOverlayState,
        PovScreenState, ViewmodelFrameInput, ViewmodelMotionInput, ViewmodelProfile,
        should_hide_viewmodel_for_zoom,
    },
};

use super::{
    NativeSceneEngine,
    cosmetics::resolve_model_ref_parts,
    types::{ApertureRect, ModelRef, RenderQuality, ShadowMode},
    viewmodel_state::{ViewmodelActionInput, ViewmodelActionState, inspect_take},
};

#[derive(Clone, Copy)]
pub(super) struct MapLightingSummary {
    pub(super) sun_dir: Vec3,
    pub(super) sun_color: Vec3,
    pub(super) sun_min_roughness: f32,
    pub(super) sky_color: Vec3,
    pub(super) ground_color: Vec3,
    pub(super) tonemap: NativeTonemap,
    pub(super) exposure_params: NativeExposure,
    pub(super) bloom: Option<NativeBloom>,
    pub(super) has_sky_cube: bool,
    pub(super) backdrop_intensity: [f32; 3],
    pub(super) backdrop_yaw_rad: f32,
}

pub(super) struct ViewmodelStageOutput {
    pub(super) pov_arms_ref: Option<ModelRef>,
    pub(super) pov_wpn_ref: Option<ModelRef>,
    pub(super) pov_overlay_state: PovOverlayState,
}

impl NativeSceneEngine {
    pub(super) fn extract_map_lighting(&self) -> MapLightingSummary {
        if let Some(map) = &self.map {
            MapLightingSummary {
                sun_dir: map.sun_dir,
                sun_color: map.sun_color,
                sun_min_roughness: map.sun_shadow.map_or(0.04, |sun| sun.min_roughness),
                sky_color: map.sky_color,
                ground_color: map.ground_color,
                tonemap: map.tonemap,
                exposure_params: map.exposure_params,
                bloom: map.bloom,
                has_sky_cube: map.has_sky_cube,
                backdrop_intensity: map.backdrop_intensity,
                backdrop_yaw_rad: map.backdrop_yaw_rad,
            }
        } else {
            MapLightingSummary {
                sun_dir: Vec3::new(0.4, 0.8, 0.4).normalize(),
                sun_color: Vec3::new(1.0, 0.96, 0.88),
                sun_min_roughness: 0.04,
                sky_color: Vec3::new(0.35, 0.45, 0.65),
                ground_color: Vec3::new(0.14, 0.14, 0.16),
                tonemap: NativeTonemap {
                    shoulder: 1.0,
                    linear_strength: 0.30,
                    linear_angle: 0.22 / 0.30,
                    toe_strength: 0.06,
                    toe_num: 0.0,
                    toe_den: 1.0,
                    scale: 2.8,
                    white: 11.2,
                    gain: 1.08,
                },
                exposure_params: NativeExposure {
                    enabled: false,
                    min: 0.25,
                    max: 4.0,
                    speed_up: 3.0,
                    speed_down: 1.5,
                    bias_scale: 1.0,
                    compensation: 1.0,
                    metering: None,
                },
                bloom: None,
                has_sky_cube: false,
                backdrop_intensity: [1.0; 3],
                backdrop_yaw_rad: 0.0,
            }
        }
    }

    /// Runs Stage 6: dual-cascade CSM, 2x2 local atlas, smoke voxel shadows, and 4 combat point lights.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_shadows_stage(
        &mut self,
        viewport_id: &str,
        cam: &CameraMatrices,
        lighting: &MapLightingSummary,
        quality: RenderQuality,
        clip_plane: [f32; 4],
        dynamic_casters: &[ShadowCasterBounds],
        point_lights: &[DynamicPointLight],
    ) {
        let (sun_shadow, local_lights, map_gen) =
            self.map.as_ref().map_or((None, &[][..], 0u64), |m| {
                (m.sun_shadow, m.baked_local_lights.as_slice(), m.generation)
            });
        let mut shadow_in = ShadowFrameInput::from_engine_mode(
            quality.shadow_mode,
            cam,
            lighting.sun_dir,
            sun_shadow,
        );
        shadow_in.quality = ShadowQuality::from(quality.shadow_mode);
        shadow_in.viewmodel_visible = self.sessions[viewport_id].viewmodel.visible;
        shadow_in.enable_local_shadows = quality.shadow_mode == ShadowMode::All;
        shadow_in.clip_plane = clip_plane;
        shadow_in.map_generation = map_gen;
        shadow_in.has_lm_shadows = self.map.as_ref().is_some_and(|map| map.has_lm_shadows);
        shadow_in.local_lights = local_lights;
        shadow_in.dynamic_casters = dynamic_casters;
        shadow_in.point_lights = point_lights;
        let _ = self.shadows.prepare_frame(&self.gpu.queue, &shadow_in);
    }

    /// Runs Stage 4: POV first-person viewmodel (1024px FP arms + 2048px FP weapon) & overlay state.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_viewmodel_stage(
        &mut self,
        viewport_id: &str,
        snapshot: &SceneFrameSnapshot,
        camera_mode: CameraMode,
        is_pov: bool,
        cam: &CameraMatrices,
        aperture: ApertureRect,
        lighting: &MapLightingSummary,
        elapsed_sec: f32,
        dt_sec: f32,
    ) -> ViewmodelStageOutput {
        let mut pov_arms_ref: Option<ModelRef> = None;
        let mut pov_wpn_ref: Option<ModelRef> = None;
        let mut pov_overlay_state = PovOverlayState::default();

        let tick = snapshot.tick;
        let tick_rate = snapshot.tick_rate.max(1.0);
        let round_num = snapshot.round_number;
        if let Some(session) = self.sessions.get_mut(viewport_id) {
            session.viewmodel.visible = false;
            session.pov_muzzle_world = None;
            session.pov_muzzle_fx_world = None;
            session.pov_eject_world = None;
            session.pov_molotov_wick_world = None;
            session.pov_molotov_wick_fx_world = None;
            if !is_pov {
                session.vm_motion.reset();
            }
        }

        if is_pov && let Some(pov_p) = active_pov_player(camera_mode, snapshot) {
            let item_def = pov_p
                .weapon_item_def
                .and_then(|v| u16::try_from(v).ok())
                .or_else(|| pov_p.weapon.as_deref().and_then(weapon_name_to_item_def));
            let hide_vm = should_hide_viewmodel_for_zoom(item_def, pov_p.zoom_level);
            let is_rifle_sight = matches!(item_def, Some(ITEM_AUG | ITEM_SG553));
            let ironsight = if is_rifle_sight && pov_p.zoom_level > 0 {
                1.0
            } else {
                0.0
            };

            let horiz_speed = pov_p.velocity[0].hypot(pov_p.velocity[1]);
            let move_norm = (horiz_speed / 250.0).clamp(0.0, 1.0);
            let session = self.sessions.get_mut(viewport_id).expect("session exists");
            let motion = &mut session.vm_motion;
            if let (Some(replay), Some(shot)) = (&session.replay, snapshot.shot) {
                // Re-anchor on the capture grid for every presentation, including cold
                // seeks, slow scrubs and redraws after a cosmetic finishes loading.
                motion.reset();
                replay
                    .store
                    .visit_pov_history(shot, &pov_p.id, tick, 1.6, |time, sample| {
                        let mut input = motion_input(&pov_p.id, sample, time, tick_rate, 0.0);
                        input.packet_turn_deg = replay.store.pov_packet_turn(&pov_p.id, time);
                        motion.step(&input);
                    });
            }
            let frame_sec = snapshot
                .shot
                .filter(|shot| shot.fps > 0)
                .map_or(dt_sec, |shot| 1. / shot.fps as f32);
            let mut input = motion_input(&pov_p.id, pov_p, tick, tick_rate, frame_sec);
            input.packet_turn_deg = session
                .replay
                .as_ref()
                .and_then(|replay| replay.store.pov_packet_turn(&pov_p.id, tick));
            let bob_sway = motion.step(&input);
            let look_sway = motion.look_sway();
            let flash_mode = match snapshot.flash_mode.unwrap_or_default() {
                RenderFlashMode::Observer => PovFlashMode::Observer,
                RenderFlashMode::InEye => PovFlashMode::InEye,
            };
            let flash_remaining = if pov_p.flash_remaining > 0.0 {
                pov_p.flash_remaining
            } else if pov_p.flash_alpha > 0.01 && pov_p.flash_duration > 0.0 {
                let norm = if pov_p.flash_alpha > 1.0 {
                    pov_p.flash_alpha / 255.0
                } else {
                    pov_p.flash_alpha
                };
                pov_p.flash_duration * norm
            } else {
                0.0
            };
            let flash_max_alpha = if pov_p.flash_max_alpha > 0.0 {
                pov_p.flash_max_alpha
            } else if pov_p.flash_alpha > 1.0 {
                pov_p.flash_alpha
            } else {
                pov_p.flash_alpha * 255.0
            };
            pov_overlay_state = PovOverlayState {
                weapon_item: item_def,
                zoom_level: pov_p.zoom_level,
                scope_alpha: if pov_p.zoom_level > 0 { 1.0 } else { 0.0 },
                // Crouching steadies the optic; airborne inaccuracy fully blurs the reticle.
                movement: move_norm * (1.0 - 0.45 * pov_p.duck.clamp(0.0, 1.0)),
                scope_inaccuracy: if pov_p.on_ground { 0.0 } else { 1.0 },
                look_sway,
                flash_remaining,
                flash_max_alpha: snapshot
                    .shot
                    .and_then(|shot| shot.pov)
                    .map_or(flash_max_alpha, |pov| {
                        flash_max_alpha * (f32::from(pov.flash_alpha) / 255.0)
                    }),
                flash_duration: (pov_p.flash_duration > 0.0).then_some(pov_p.flash_duration),
                flash_packet_step_sec: snapshot
                    .shot
                    .filter(|shot| shot.fps > 0)
                    .map(|shot| PovOverlayState::flash_packet_step(tick, tick_rate, shot.fps)),
                flash_onset_tick: pov_p.flash_onset_tick,
                // Freeze the first scene presented at or after the flash. A
                // 30 Hz take may have no frame in the onset tick at all.
                flash_capture_onset_tick: pov_p.flash_onset_tick.filter(|&at| {
                    !session.flash_afterimage.holds(at, Some(&pov_p.id))
                        || session.exposure_view.is_none()
                }),
                flash_view_id: Some(pov_p.id.clone()),
                flash_mode,
                ..PovOverlayState::default()
            };
            let eye = cam.eye;
            let underwater = self
                .map
                .as_ref()
                .is_some_and(|m| eye_under_water(&m.water_bounds, eye));
            pov_overlay_state.screen = PovScreenState {
                health: pov_p.health,
                underwater,
                time_sec: elapsed_sec,
            };

            if !hide_vm && self.anim_rig.is_some() {
                // Always step the viewmodel action state machine even while FP arms/weapon models
                // finish loading asynchronously so late cosmetic readiness never triggers a fake
                // `draw` or drops fire events.
                let last_fire_tick = snapshot
                    .events
                    .iter()
                    .filter_map(|ev| match ev {
                        RenderCombatEvent::Fire {
                            tick: ev_tick,
                            player_id,
                            weapon_item_def,
                            ..
                        } if player_id == &pov_p.id
                            && *ev_tick <= tick
                            && super::combat_events::holds_fired_weapon(
                                pov_p,
                                *ev_tick,
                                *weapon_item_def,
                            ) =>
                        {
                            Some(*ev_tick)
                        }
                        _ => None,
                    })
                    .fold(None::<f64>, |acc, t| Some(acc.map_or(t, |a| a.max(t))));
                let (vm_now_sec, action_branch, action_age_sec, inspection_draw, casing) = {
                    let rig = self.anim_rig.as_ref().expect("rig present");
                    let session = self.sessions.get_mut(viewport_id).expect("session exists");
                    let weapon = item_def.and_then(|id| rig.kit.weapon_by_item(id));
                    let clip = |branch: &str| {
                        weapon
                            .and_then(|w| w.viewmodel_actions.get(branch))
                            .and_then(|name| rig.kit.action_clip(name))
                    };
                    let inspect = pov_p.weapon_inspect.and_then(|(at, step)| {
                        inspect_take(step, tick_rate, |branch| {
                            let track = clip(branch)?;
                            let intro = track
                                .events
                                .iter()
                                .find(|e| e.name == "WPN_INSPECT_INTRO")?;
                            Some(intro.duration * track.duration)
                        })
                        .map(|branch| (at, branch))
                    });
                    let vm_now_sec =
                        super::viewmodel_state::viewmodel_time(tick, tick_rate, elapsed_sec);
                    let input = ViewmodelActionInput {
                        item: item_def,
                        weapon_entity: pov_p.active_weapon_entity,
                        weapon_switch_tick: pov_p.weapon_switch_tick,
                        weapon_draw_alt: pov_p.weapon_draw_alt,
                        inspect,
                        alive: pov_p.alive,
                        firing: pov_p.firing,
                        secondary_fire: pov_p.secondary_fire,
                        reloading: pov_p.reloading,
                        pin_pulled: pov_p.pin_pulled,
                        pin_transition_tick: pov_p.pin_transition_tick,
                        planting: pov_p.planting,
                        silencer_on: pov_p.silencer_on,
                        throw_strength: pov_p.throw_strength,
                        needs_bolt_action: pov_p.needs_bolt_action,
                        ammo: pov_p.active_weapon_ammo,
                        round: round_num,
                        position: pov_p.position,
                        tick,
                        tick_rate,
                        last_fire_tick,
                        shot: snapshot.shot,
                        now_sec: vm_now_sec,
                    };
                    let duration = |branch: &str| clip(branch).map(|t| t.duration);
                    let (branch, age) = session.vm_action.advance(&input, duration);
                    let draw = ViewmodelActionState::inspection_draw(&input, duration);
                    let casing =
                        clip(branch).and_then(vibe_cs_source_assets::NativeCasingEvent::from_track);
                    (vm_now_sec, branch, age, draw, casing)
                };

                pov_arms_ref = self.resolve_player_agent(pov_p, true);
                pov_wpn_ref = self.resolve_weapon_model(
                    pov_p.weapon.as_deref(),
                    pov_p.weapon_item_def,
                    pov_p.weapon_paint.as_ref(),
                    &pov_p.weapon_stickers,
                    pov_p.weapon_stattrak,
                    pov_p.weapon_nametag.as_deref(),
                    pov_p.weapon_charm.as_ref(),
                    true,
                    Some(&pov_p.team),
                );

                if let Some(a_ref) = &pov_arms_ref {
                    let arms_model = resolve_model_ref_parts(
                        self.default_ct_agent.as_ref(),
                        self.default_t_agent.as_ref(),
                        &self.default_weapons,
                        &self.cosmetics_cache,
                        a_ref,
                    );
                    let wpn_model = pov_wpn_ref.as_ref().and_then(|r| {
                        resolve_model_ref_parts(
                            self.default_ct_agent.as_ref(),
                            self.default_t_agent.as_ref(),
                            &self.default_weapons,
                            &self.cosmetics_cache,
                            r,
                        )
                    });
                    if let (Some(arms_m), Some(rig)) = (arms_model, self.anim_rig.as_ref()) {
                        let session = self.sessions.get_mut(viewport_id).expect("session exists");
                        let default = CLASSIC_VIEWMODEL_PROFILE;
                        let [offset_x, offset_y, offset_z] = pov_p.viewmodel_offset.unwrap_or([
                            default.offset_x,
                            default.offset_y,
                            default.offset_z,
                        ]);
                        let profile = ViewmodelProfile {
                            fov: snapshot
                                .shot
                                .and_then(|shot| shot.pov)
                                .map(|pov| {
                                    let source_fov = crate::viewmodel_gpu::pov_zoom_fov(
                                        item_def.unwrap_or_default(),
                                        pov_p.zoom_level,
                                        None,
                                    );
                                    pov.lenses(source_fov).1
                                })
                                .or(pov_p.viewmodel_fov)
                                .unwrap_or(default.fov),
                            offset_x,
                            offset_y,
                            offset_z,
                        };
                        let camera_to_world = cam.view.inverse();
                        let charm_impulses = session.charm_inertia.impulses_for_player(&pov_p.id);
                        let vm_in = ViewmodelFrameInput {
                            weapon_item: item_def,
                            action_branch,
                            action_age_sec,
                            inspection_draw,
                            muzzle_pose_age: last_fire_tick
                                .filter(|_| action_branch.starts_with("shoot"))
                                .and_then(|at| {
                                    session.combat_fx.muzzle_pose_age(
                                        item_def.map(u32::from),
                                        super::types::hash_u32(&(at.to_bits(), &pov_p.id)),
                                        ((tick - at) / tick_rate) as f32,
                                        super::vfx_stage::capture_frame_sec(snapshot),
                                    )
                                }),
                            casing,
                            eject_pose_age: last_fire_tick.zip(casing).and_then(|(at, event)| {
                                session
                                    .combat_fx
                                    .eject_timing(
                                        event,
                                        at,
                                        tick,
                                        tick_rate,
                                        at > session.last_emitted_event_tick,
                                        super::vfx_stage::capture_frame_sec(snapshot),
                                    )
                                    .map(|(slide_age, _)| slide_age)
                            }),
                            idle_age_sec: vm_now_sec as f32,
                            camera_to_world,
                            player_source_pos: pov_p.position,
                            // Camera shake is already in cam.view. The weapon
                            // tracks the firing direction relative to that camera.
                            weapon_kick: crate::viewmodel_gpu::weapon_kick(
                                pov_p.aim_punch,
                                camera_to_world.z_axis.y.clamp(-1., 1.).asin(),
                            ),
                            bob_sway,
                            profile,
                            left_handed: pov_p.left_handed,
                            ironsight,
                            hide_viewmodel: false,
                            sun_dir_world: lighting.sun_dir,
                            sun_color: lighting.sun_color,
                            sun_min_roughness: lighting.sun_min_roughness,
                            sky_color: lighting.sky_color,
                            ground_color: lighting.ground_color,
                            mip_bias: session.targets.as_ref().map_or(0.0, |t| {
                                session
                                    .quality
                                    .temporal_mip_bias(t.output_width, t.render_width)
                            }),
                            has_sky_cube: lighting.has_sky_cube,
                            backdrop_intensity: lighting.backdrop_intensity,
                            backdrop_yaw_rad: lighting.backdrop_yaw_rad,
                            charm_impulses,
                        };
                        let visible = session.viewmodel.prepare(
                            &self.gpu,
                            &self.pipelines.actor_pbr,
                            &rig.kit,
                            arms_m,
                            wpn_model,
                            aperture.scene_aspect,
                            &vm_in,
                        );
                        // Project sockets and sprite extents through the selected pair
                        // of viewmodel and world lenses. Keep physical lights unscaled.
                        let vm_vfov =
                            crate::camera::source_horizontal_to_vertical_fov_deg(profile.fov)
                                .to_radians();
                        let tan_vm = (vm_vfov * 0.5).tan().max(1e-4);
                        let tan_world = 1.0 / cam.proj.y_axis.y.abs().max(1e-4);
                        let fov_scale = (tan_world / tan_vm).clamp(0.5, 2.5);
                        let match_eye_to_world = |p_eye: Vec3| -> Vec3 {
                            camera_to_world.transform_point3(Vec3::new(
                                p_eye.x * fov_scale,
                                p_eye.y * fov_scale,
                                p_eye.z,
                            ))
                        };
                        let muzzle_eye =
                            session.viewmodel.muzzle_attachment_eye.filter(|_| visible);
                        session.pov_muzzle_world = muzzle_eye.map(|m| camera_to_world * m);
                        session.pov_muzzle_fx_world = muzzle_eye.map(|m| {
                            let axis = m.x_axis.truncate().normalize_or_zero();
                            crate::fx_gpu::ProjectedMuzzle {
                                position: match_eye_to_world(m.w_axis.truncate()),
                                axis: camera_to_world
                                    .transform_vector3(axis * Vec3::new(fov_scale, fov_scale, 1.)),
                                radius_scale: fov_scale,
                            }
                        });
                        session.pov_eject_world = session
                            .viewmodel
                            .shell_eject_attachment_eye
                            .filter(|_| visible)
                            .zip(casing)
                            .map(|(m, event)| {
                                let mut wm = camera_to_world * m;
                                wm.w_axis = match_eye_to_world(m.w_axis.truncate()).extend(1.0);
                                crate::fx_gpu::EjectionPort {
                                    event,
                                    transform: wm,
                                }
                            });
                        let wick_eye = session
                            .viewmodel
                            .molotov_wick_attachment_eye
                            .filter(|_| visible);
                        session.pov_molotov_wick_world =
                            wick_eye.map(|m| camera_to_world.transform_point3(m.w_axis.truncate()));
                        session.pov_molotov_wick_fx_world =
                            wick_eye.map(|m| match_eye_to_world(m.w_axis.truncate()));
                    }
                }
            }
        }

        ViewmodelStageOutput {
            pov_arms_ref,
            pov_wpn_ref,
            pov_overlay_state,
        }
    }
}

/// Depth below a water surface that still counts as submerged (about one standing player height).
const WATER_SUBMERGE_DEPTH: f32 = 72.0;
/// Water-surface batches thicker than this are not treated as a single flat plane.
const WATER_PLANE_MAX_THICKNESS: f32 = 8.0;

/// True when the eye sits just under a flat water-surface batch footprint (renderer Y-up space).
/// AABB-footprint heuristic: non-planar water batches are ignored rather than over-triggering.
fn eye_under_water(water_bounds: &[(Vec3, Vec3)], eye: Vec3) -> bool {
    water_bounds.iter().any(|(bmin, bmax)| {
        bmax.y - bmin.y <= WATER_PLANE_MAX_THICKNESS
            && eye.x >= bmin.x
            && eye.x <= bmax.x
            && eye.z >= bmin.z
            && eye.z <= bmax.z
            && eye.y < bmax.y
            && eye.y > bmin.y - WATER_SUBMERGE_DEPTH
    })
}

fn motion_input<'a>(
    player_id: &'a str,
    state: &RenderPlayerState,
    tick: f64,
    tick_rate: f64,
    frame_sec: f32,
) -> ViewmodelMotionInput<'a> {
    ViewmodelMotionInput {
        player_id,
        tick,
        tick_rate,
        frame_sec,
        yaw_deg: state.yaw,
        pitch_deg: state.pitch,
        packet_turn_deg: None,
        horizontal_velocity: [state.velocity[0], state.velocity[1]],
        left_handed: state.left_handed,
        stride_phase: state.stride_phase,
        vertical_speed: state.velocity[2],
        on_ground: state.on_ground,
    }
}
