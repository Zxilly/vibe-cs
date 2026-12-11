//! Stateful multi-player animation tracking with timeline-scrub determinism.

use std::collections::{BTreeMap, HashMap};

use glam::Mat4;
use vibe_cs_source_assets::{NativeBoneTransform, NativePoseClass};

use crate::camera::source_to_world;

use super::math::{
    PoseBlendState, angle_delta_deg, compose_skeleton, gait_stride, smoothstep,
    update_action_and_blend, wrap_deg,
};
use super::pose_eval::evaluate_animgraph_pose;
use super::{
    ActiveWeaponTracks, AnimRig, BODY_YAW_MAX_LEAD_DEG, BODY_YAW_MOVING_FOLLOW_DEG_PER_SEC,
    BODY_YAW_STANDING_DEADZONE_DEG, BODY_YAW_STANDING_FOLLOW_DEG_PER_SEC,
    BODY_YAW_STANDING_TURN_THRESHOLD_DEG, DEFAULT_BOLT_OFFSET_PHASE, EmittedClipEvent,
    EvaluatedPlayerPose, LADDER_CYCLE_DISTANCE, MAGAZINE_LIFETIME_SEC, MAX_STEP_TELEPORT,
    MOVE_START_SPEED, NativeClipEvent, PlayerActionKind, PlayerActionSample, PlayerAnimInput,
    SOURCE_TO_WORLD_MAT, WeaponActionKind, is_bolt_action_weapon, is_shell_event,
    is_staged_reload_or_revolver, reload_mag_drop_phase,
};

/// Backward timeline corrections up to this many ticks are clock resyncs (pause/resume snaps the
/// native playback clock onto the UI timeline), not seeks, so per-player state is kept.
const RESYNC_JITTER_TICKS: f64 = 4.0;

/// Persistent per-player Animgraph2 state across ticks (scrub-safe).
#[derive(Debug, Clone)]
pub struct PlayerAnimState {
    pub last_tick: f64,
    pub last_position: [f32; 3],
    pub body_yaw_deg: f32,
    pub gait_cycles: f32,
    pub ladder_phase: f32,
    pub smoothed_duck: f32,
    pub was_on_ground: bool,
    pub active_action: Option<PlayerActionKind>,
    pub action_start_tick: f64,
    pub last_weapon_clip: Option<String>,
    pub last_weapon_phase: f32,
    /// Last evaluated living local skeleton pose, used to launch ragdolls from the actual pose
    /// instead of snapping to the standing bind A-pose on death.
    pub last_live_local: Option<Vec<NativeBoneTransform>>,
    pub last_live_body_yaw: f32,
    /// Foot-IK pelvis offset (renderer-world Y == Source Z) applied to the last live render.
    pub last_live_pelvis_offset: f32,
    /// Replay tick at which `last_live_pelvis_offset` was rendered.
    pub last_live_pelvis_tick: f64,
    pub pose_blend: PoseBlendState,
    pub last_weapon_action_tag: u8,
}

impl PlayerAnimState {
    fn reset_at(input: &PlayerAnimInput<'_>) -> Self {
        Self {
            last_tick: input.tick,
            last_position: input.position,
            body_yaw_deg: input.yaw,
            gait_cycles: 0.0,
            ladder_phase: 0.0,
            smoothed_duck: input.duck.clamp(0.0, 1.0),
            was_on_ground: input.on_ground,
            active_action: None,
            action_start_tick: input.tick,
            last_weapon_clip: None,
            last_weapon_phase: 0.0,
            last_live_local: None,
            last_live_body_yaw: input.yaw,
            last_live_pelvis_offset: 0.0,
            last_live_pelvis_tick: f64::NEG_INFINITY,
            pose_blend: PoseBlendState::default(),
            last_weapon_action_tag: 0,
        }
    }
}

/// Manages per-player [`PlayerAnimState`] across frames with deterministic reset on backward seek
/// or round change.
#[derive(Debug, Default)]
pub struct PlayerAnimManager {
    round_id: Option<u32>,
    last_global_tick: Option<f64>,
    states: HashMap<String, PlayerAnimState>,
}

impl PlayerAnimManager {
    /// Backward tick corrections up to this size are clock resyncs, not seeks.
    pub const RESYNC_JITTER_TICKS: f64 = RESYNC_JITTER_TICKS;

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.states.clear();
        self.last_global_tick = None;
        self.round_id = None;
    }

    /// Synchronizes global replay tick & round ID, resetting player animation state on round changes
    /// or backward seeks so scrubbing is always clean and deterministic.
    pub fn sync_timeline(&mut self, tick: f64, round_id: Option<u32>) {
        if round_id.is_some() && self.round_id.is_some() && round_id != self.round_id {
            self.states.clear();
        }
        self.round_id = round_id;

        if let Some(prev) = self.last_global_tick
            && tick < prev - RESYNC_JITTER_TICKS
        {
            self.states.clear();
        }
        self.last_global_tick = Some(tick);
    }

    #[must_use]
    pub fn state(&self, player_id: &str) -> Option<&PlayerAnimState> {
        self.states.get(player_id)
    }

    /// Last living local bone pose and body yaw for launching a ragdoll without an A-pose snap.
    #[must_use]
    pub fn last_live_pose(&self, player_id: &str) -> Option<(&[NativeBoneTransform], f32)> {
        let st = self.states.get(player_id)?;
        let local = st.last_live_local.as_deref()?;
        Some((local, st.last_live_body_yaw))
    }

    /// Records the foot-IK pelvis offset applied to the live render of `player_id` at `tick`.
    pub fn record_live_pelvis_offset(&mut self, player_id: &str, tick: f64, offset: f32) {
        if let Some(st) = self.states.get_mut(player_id) {
            st.last_live_pelvis_offset = offset;
            st.last_live_pelvis_tick = tick;
        }
    }

    /// Foot-IK pelvis offset rendered just before `death_tick` (0 when missing or stale, e.g. after
    /// a forward scrub past the death).
    #[must_use]
    pub fn last_live_pelvis_offset(&self, player_id: &str, death_tick: f64, tick_rate: f64) -> f32 {
        self.states
            .get(player_id)
            .filter(|st| (death_tick - st.last_live_pelvis_tick).abs() <= 0.25 * tick_rate.max(1.0))
            .map_or(0.0, |st| st.last_live_pelvis_offset)
    }

    /// Evaluates a single-frame fallback live pose (stand/crouch idle + weapon delta + aim) when a
    /// player is first seen already dead after a direct timeline seek.
    #[must_use]
    pub fn fallback_live_pose(
        rig: &AnimRig,
        weapon_item: Option<u16>,
        weapon_name: Option<&str>,
        duck: f32,
        yaw: f32,
        pitch: f32,
    ) -> Vec<NativeBoneTransform> {
        let weapon_entry = rig.resolve_weapon_entry(weapon_item, weapon_name);
        let pose_class = weapon_entry.map_or(NativePoseClass::Knife, |w| w.pose_class);
        let class_set = rig
            .classes
            .get(&pose_class)
            .or_else(|| rig.classes.get(&NativePoseClass::Rifle))
            .or_else(|| rig.classes.values().next())
            .expect("AnimRig has at least one pose class");
        let mut tracks = ActiveWeaponTracks::default();
        let (local, _) = evaluate_animgraph_pose(
            rig,
            class_set,
            pose_class,
            weapon_entry,
            0.0,
            0.0,
            smoothstep(0.0, 1.0, duck.clamp(0.0, 1.0)),
            yaw,
            yaw,
            pitch,
            0.0,
            None,
            None,
            None,
            &mut tracks,
        );
        local
    }

    /// Advances state and evaluates the complete Animgraph2 pose for one player.
    pub fn update_player(
        &mut self,
        rig: &AnimRig,
        input: &PlayerAnimInput<'_>,
    ) -> EvaluatedPlayerPose {
        self.sync_timeline(input.tick, input.round_id);

        let safe_rate = input.tick_rate.max(1.0);
        let state = self
            .states
            .entry(input.player_id.to_owned())
            .or_insert_with(|| PlayerAnimState::reset_at(input));

        let dt = ((input.tick - state.last_tick) / safe_rate) as f32;
        let dx = input.position[0] - state.last_position[0];
        let dy = input.position[1] - state.last_position[1];
        let dz = input.position[2] - state.last_position[2];
        let step_dist = (dx * dx + dy * dy + dz * dz).sqrt();

        let seeked_back = input.tick < state.last_tick - RESYNC_JITTER_TICKS;
        if seeked_back || dt > 1.0 || step_dist > MAX_STEP_TELEPORT {
            *state = PlayerAnimState::reset_at(input);
        }

        let dt_clamped = ((input.tick - state.last_tick) / safe_rate).clamp(0.0, 0.25) as f32;
        let (vx, vy, vz) = if let Some(vel) = input.velocity {
            (vel[0], vel[1], vel[2])
        } else if dt_clamped > 1e-5 {
            (dx / dt_clamped, dy / dt_clamped, dz / dt_clamped)
        } else {
            (0.0, 0.0, 0.0)
        };
        let horiz_speed = vx.hypot(vy);
        // CS2 demos already record `m_flDuckAmount` smoothed by `CCSPlayer_MovementServices::Duck`
        // and linearly interpolated across brackets; avoid adding extra artificial crouch lag.
        let duck = smoothstep(0.0, 1.0, input.duck.clamp(0.0, 1.0));
        state.smoothed_duck = duck;

        let weapon_entry = rig.resolve_weapon_entry(input.weapon_item, input.weapon_name);
        let pose_class = weapon_entry.map_or(NativePoseClass::Knife, |w| w.pose_class);
        let class_set = rig
            .classes
            .get(&pose_class)
            .or_else(|| rig.classes.get(&NativePoseClass::Rifle))
            .or_else(|| rig.classes.values().next())
            .expect("AnimRig has at least one pose class");

        // Update stride phase using planted-foot calibrated stride lengths.
        if dt_clamped > 0.0 && horiz_speed > 1.0 {
            let stride = gait_stride(class_set, horiz_speed, duck).max(16.0);
            state.gait_cycles = (state.gait_cycles + horiz_speed * dt_clamped / stride).fract();
        }
        if input.on_ladder && dt_clamped > 0.0 {
            state.ladder_phase =
                (state.ladder_phase + vz * dt_clamped / LADDER_CYCLE_DISTANCE).rem_euclid(1.0);
        }

        // Update body_yaw lag and detect TurnLeft/TurnRight when standing.
        let yaw_diff = angle_delta_deg(state.body_yaw_deg, input.yaw);
        let mut turn_action: Option<PlayerActionKind> = None;

        if horiz_speed >= MOVE_START_SPEED {
            let max_step = BODY_YAW_MOVING_FOLLOW_DEG_PER_SEC * dt_clamped;
            let step = yaw_diff.clamp(-max_step, max_step);
            state.body_yaw_deg = wrap_deg(state.body_yaw_deg + step);
        } else {
            let abs_diff = yaw_diff.abs();
            if abs_diff > BODY_YAW_STANDING_TURN_THRESHOLD_DEG
                || matches!(
                    state.active_action,
                    Some(PlayerActionKind::TurnLeft | PlayerActionKind::TurnRight)
                ) && abs_diff > BODY_YAW_STANDING_DEADZONE_DEG
            {
                let max_step = BODY_YAW_STANDING_FOLLOW_DEG_PER_SEC * dt_clamped;
                let step = yaw_diff.clamp(-max_step, max_step);
                state.body_yaw_deg = wrap_deg(state.body_yaw_deg + step);
                turn_action = Some(if yaw_diff >= 0.0 {
                    PlayerActionKind::TurnLeft
                } else {
                    PlayerActionKind::TurnRight
                });
            }
        }
        // Clamp residual torso lead to CS2's 55-degree limit.
        let lead = angle_delta_deg(state.body_yaw_deg, input.yaw);
        if lead.abs() > BODY_YAW_MAX_LEAD_DEG {
            state.body_yaw_deg = wrap_deg(input.yaw - lead.signum() * BODY_YAW_MAX_LEAD_DEG);
        }

        // Determine active stance/locomotion action (mirrors CS2 Animgraph2 priority:
        // Death > Ladder > Plant/Defuse > Jump (!on_ground) > Land > Flashed > Turn).
        // Never override explicit `on_ground = true` with vertical speed so running up stairs or
        // ramps never curls the player into a mid-air jump ball.
        let land_duration_sec = f64::from(
            class_set
                .land_clip
                .as_deref()
                .and_then(|name| rig.kit.action_clips.get(name))
                .map_or(0.35, |t| t.duration.max(0.15)),
        );
        let desired_action = if !input.alive {
            Some(PlayerActionKind::Death)
        } else if input.on_ladder {
            Some(PlayerActionKind::Ladder)
        } else if input.planting {
            Some(PlayerActionKind::Plant)
        } else if input.defusing {
            Some(PlayerActionKind::Defuse)
        } else if !input.on_ground {
            Some(PlayerActionKind::Jump)
        } else if !state.was_on_ground && input.on_ground {
            Some(PlayerActionKind::Land)
        } else if input.flashed {
            Some(PlayerActionKind::Flashed)
        } else if state.active_action == Some(PlayerActionKind::Land)
            && ((input.tick - state.action_start_tick) / safe_rate) < land_duration_sec
        {
            Some(PlayerActionKind::Land)
        } else {
            turn_action
        };

        update_action_and_blend(
            state,
            desired_action,
            input.weapon_action.as_ref().map(|w| &w.kind),
            input.alive,
            input.tick,
            rig,
        );
        let action_age = if input.alive {
            ((input.tick - state.action_start_tick) / safe_rate).max(0.0) as f32
        } else {
            input.death_age_sec.max(0.0)
        };
        let action_sample = state.active_action.map(|kind| PlayerActionSample {
            kind,
            age: action_age,
            ladder_speed: vz,
            ladder_phase: state.ladder_phase,
            death_hit_zone: input.death_hit_zone,
        });

        state.was_on_ground = input.on_ground;
        state.last_tick = input.tick;
        state.last_position = input.position;

        // If dead with a baked ragdoll corpse, evaluate the corpse pose directly.
        if !input.alive
            && let Some(corpse) = input.corpse
        {
            let world_bones =
                corpse.evaluate_skeleton(&rig.world_skeleton().parents, input.death_age_sec);
            let foot = source_to_world(corpse.origin);
            let player_world = Mat4::from_translation(foot)
                * Mat4::from_rotation_y(corpse.yaw_deg.to_radians())
                * SOURCE_TO_WORLD_MAT;
            return EvaluatedPlayerPose {
                world_bones,
                local_bones: corpse.launch_local.clone(),
                player_world,
                body_yaw_deg: corpse.yaw_deg,
                weapon_tracks: ActiveWeaponTracks::default(),
                emitted_events: Vec::new(),
                active_action: Some(PlayerActionKind::Death),
            };
        }

        // Solve full Animgraph2 locomotion + stance + additive delta + weapon action + aim.
        let mut weapon_tracks = ActiveWeaponTracks::default();
        let mut emitted_events = Vec::new();
        let (mut local_bones, mut world_bones) = evaluate_animgraph_pose(
            rig,
            class_set,
            pose_class,
            weapon_entry,
            vx,
            vy,
            duck,
            state.body_yaw_deg,
            input.yaw,
            input.pitch,
            state.gait_cycles,
            action_sample,
            input.weapon_action.as_ref(),
            input.flinch,
            &mut weapon_tracks,
        );
        if input.alive && state.pose_blend.apply(dt_clamped, &mut local_bones) {
            world_bones = compose_skeleton(&rig.world_skeleton().parents, &local_bones);
        }

        // Emit clip events when weapon action phase advances across event timestamps,
        // including CS2 fallback magazine-drop (0.16 pistol / 0.24 rifle) and bolt-cycle (0.375)
        // phases when the reload/fire clip lacks explicit authored clip markers.
        if let Some(clip_name) = &weapon_tracks.first_clip
            && let Some(track) = rig.kit.action_clips.get(clip_name)
        {
            let prev_phase = if state.last_weapon_clip.as_deref() == Some(clip_name.as_str()) {
                state.last_weapon_phase
            } else {
                -1e-4
            };
            let cur_phase = weapon_tracks.first_phase;
            if cur_phase >= prev_phase {
                for ev in &track.events {
                    if ev.start > prev_phase && ev.start <= cur_phase {
                        emitted_events.push(EmittedClipEvent {
                            clip_name: clip_name.clone(),
                            event: ev.clone(),
                            normalized_phase: cur_phase,
                        });
                    }
                }

                let resolved_item = input.weapon_item.or_else(|| weapon_entry.map(|w| w.item));
                if let Some(w_act) = input.weapon_action.as_ref() {
                    if matches!(
                        w_act.kind,
                        WeaponActionKind::Reload | WeaponActionKind::ReloadEmpty
                    ) && !is_staged_reload_or_revolver(resolved_item)
                        && !track.events.iter().any(|e| e.name == "WPN_DROP_MAG")
                    {
                        let fallback_phase =
                            reload_mag_drop_phase(track, pose_class == NativePoseClass::Pistol);
                        if fallback_phase > prev_phase && fallback_phase <= cur_phase {
                            emitted_events.push(EmittedClipEvent {
                                clip_name: clip_name.clone(),
                                event: NativeClipEvent {
                                    class: "FallbackReloadMagDrop".to_owned(),
                                    name: "WPN_DROP_MAG".to_owned(),
                                    start: fallback_phase,
                                    duration: MAGAZINE_LIFETIME_SEC,
                                    strings: BTreeMap::new(),
                                },
                                normalized_phase: cur_phase,
                            });
                        }
                    }

                    let is_bolt_action = matches!(w_act.kind, WeaponActionKind::Fire)
                        || matches!(&w_act.kind, WeaponActionKind::Named(b) if b.eq_ignore_ascii_case("bolt"));
                    if is_bolt_action
                        && is_bolt_action_weapon(resolved_item)
                        && !track.events.iter().any(is_shell_event)
                        && DEFAULT_BOLT_OFFSET_PHASE > prev_phase
                        && DEFAULT_BOLT_OFFSET_PHASE <= cur_phase
                    {
                        let mut strings = BTreeMap::new();
                        strings.insert("m_attachmentPoint0".to_owned(), "shell_eject".to_owned());
                        emitted_events.push(EmittedClipEvent {
                            clip_name: clip_name.clone(),
                            event: NativeClipEvent {
                                class: "FallbackBoltCycle".to_owned(),
                                name: "WPN_BOLT_CYCLE".to_owned(),
                                start: DEFAULT_BOLT_OFFSET_PHASE,
                                duration: 0.0,
                                strings,
                            },
                            normalized_phase: cur_phase,
                        });
                    }
                }
            }
            state.last_weapon_clip = Some(clip_name.clone());
            state.last_weapon_phase = cur_phase;
        } else {
            state.last_weapon_clip = None;
            state.last_weapon_phase = 0.0;
        }

        let mut foot = source_to_world(input.position);
        // Ground-plant living standing/moving players by removing positive clip foot-sole hover
        // above `m_vecOrigin` (CS2 hull bottom Z=0), preventing boots from floating off the floor.
        if input.on_ground && input.alive && !input.on_ladder && !rig.foot_bones.is_empty() {
            let mut min_clearance = f32::INFINITY;
            for &(bone_idx, sole_z) in &rig.foot_bones {
                if let Some(m) = world_bones.get(bone_idx) {
                    let clearance = m.w_axis.z - sole_z;
                    if clearance.is_finite() {
                        min_clearance = min_clearance.min(clearance);
                    }
                }
            }
            if min_clearance.is_finite() && min_clearance > 0.2 {
                foot.y -= min_clearance.clamp(0.0, 6.5);
            }
        }
        let player_world = Mat4::from_translation(foot)
            * Mat4::from_rotation_y(state.body_yaw_deg.to_radians())
            * SOURCE_TO_WORLD_MAT;

        if input.alive {
            state.last_live_local = Some(local_bones.clone());
            state.last_live_body_yaw = state.body_yaw_deg;
        }

        EvaluatedPlayerPose {
            world_bones,
            local_bones,
            player_world,
            body_yaw_deg: state.body_yaw_deg,
            weapon_tracks,
            emitted_events,
            active_action: state.active_action,
        }
    }
}
