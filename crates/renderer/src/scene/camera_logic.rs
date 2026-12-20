//! Snapshot camera resolution, cutaway clipping, weapon name mapping, and player ray picking.

use glam::{Quat, Vec3};

use crate::{
    camera::{
        CameraMode, CameraRig, EyeOverride, source_angles_to_forward,
        source_horizontal_to_vertical_fov_deg, source_quat_to_forward_up, source_to_world,
    },
    ragdoll::ViewportCamera,
    viewmodel_gpu::{
        POV_UNZOOMED_FOV, pov_zoom_fov, solve_pov_camera_angles, solve_pov_eye_height,
    },
};

use super::{
    blast_shake::he_blast_shake_angles,
    player_types::RenderPlayerState,
    world_types::{RenderCameraSample, SceneFrameSnapshot},
};

/// Returns `true` when the active viewport is in first-person player POV mode
/// (`CameraMode::Pov`, or `CameraMode::Camera` with no authored camera pose).
#[must_use]
pub fn is_pov_mode(mode: CameraMode, snap: &SceneFrameSnapshot) -> bool {
    snap.deathcam().is_none()
        && (mode == CameraMode::Pov || (mode == CameraMode::Camera && snap.camera_pose.is_none()))
}

const DEATHCAM_PULLBACK_SECONDS: f32 = 0.8;
const DEATHCAM_DISTANCE: f32 = 112.0;
const DEATHCAM_LIFT: f32 = 26.0;
const DEATHCAM_WALL_MARGIN: f32 = 12.0;

pub(super) fn resolve_deathcam_eye(
    origin: Vec3,
    desired_eye: Vec3,
    clip_ray: impl FnOnce(Vec3, Vec3) -> Option<Vec3>,
) -> Vec3 {
    let ray = desired_eye - origin;
    let length = ray.length();
    if length <= f32::EPSILON {
        return desired_eye;
    }
    let direction = ray / length;
    clip_ray(origin, desired_eye).map_or(desired_eye, |point| {
        let distance = (point - origin).dot(direction);
        if distance.is_finite() {
            let safe_distance = (distance.clamp(0.0, length) - DEATHCAM_WALL_MARGIN).max(0.0);
            origin + direction * safe_distance
        } else {
            desired_eye
        }
    })
}

pub(super) fn calc_deathcam_view(
    victim: &RenderPlayerState,
    attacker_position: Option<[f32; 3]>,
    age: f32,
    corpse: Option<&crate::ragdoll::CorpsePose>,
    clip_ray: impl FnOnce(Vec3, Vec3) -> Option<Vec3>,
) -> EyeOverride {
    let origin = source_to_world(victim.position);
    let toward_attacker = attacker_position
        .map(|position| {
            (source_to_world(position) - origin)
                .with_y(0.0)
                .normalize_or_zero()
        })
        .filter(|direction| *direction != Vec3::ZERO)
        .unwrap_or_else(|| source_angles_to_forward(victim.yaw, 0.0));
    let launch_eye = follow_camera_target(victim);
    let t = (age / DEATHCAM_PULLBACK_SECONDS).clamp(0.0, 1.0);
    let pullback = t * t * (3.0 - 2.0 * t);
    let focus = corpse.map_or_else(
        || origin + Vec3::Y * (43.0 - 16.0 * victim.duck - 28.0 * pullback),
        |body| {
            source_to_world(
                body.trajectory
                    .sample_node(age, crate::ragdoll::node::CHEST),
            )
        },
    );
    let trailing_eye = focus - toward_attacker * DEATHCAM_DISTANCE + Vec3::Y * DEATHCAM_LIFT;
    let eye = resolve_deathcam_eye(focus, launch_eye.lerp(trailing_eye, pullback), clip_ray);
    let live_forward = source_angles_to_forward(victim.yaw, victim.pitch);
    let target = (eye + live_forward * 64.0).lerp(focus, pullback);
    // A wall inside the clearance margin can collapse the eye onto the focus.
    let target = if (target - eye).with_y(0.0).length_squared() <= 1e-6 {
        eye + toward_attacker
    } else {
        target
    };
    EyeOverride {
        eye,
        target,
        up: Vec3::Y,
        fov_y_deg: source_horizontal_to_vertical_fov_deg(POV_UNZOOMED_FOV),
    }
}

/// Resolves the active POV player when in POV mode.
#[must_use]
pub fn active_pov_player(
    mode: CameraMode,
    snap: &SceneFrameSnapshot,
) -> Option<&RenderPlayerState> {
    if !is_pov_mode(mode, snap) {
        return None;
    }
    selected_or_first_alive(snap)
}

/// Resolved camera pose in renderer Y-up world space with CS2/HLAE vertical FOV.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraView {
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub fov_y_deg: f32,
}

/// Resolves a [`RenderCameraSample`] into a [`CameraView`] preserving roll & exact
/// CS2/HLAE 4:3 horizontal-to-vertical FOV conversion.
pub fn resolve_camera_sample(pose: &RenderCameraSample) -> CameraView {
    let eye = source_to_world(pose.position);
    let (forward, up) = if let Some(q) = pose.quaternion {
        source_quat_to_forward_up(q)
    } else {
        (source_angles_to_forward(pose.yaw, pose.pitch), Vec3::Y)
    };
    let source_fov = if pose.fov > 5.0 {
        pose.fov
    } else {
        POV_UNZOOMED_FOV
    };
    let fov_y_deg = source_horizontal_to_vertical_fov_deg(source_fov);
    CameraView {
        eye,
        forward,
        up,
        fov_y_deg,
    }
}

/// CS2 follow-camera orbit target: the player's eased eye height above the origin, so third-person
/// follow orbits the head / upper torso both standing and crouched.
#[must_use]
pub fn follow_camera_target(player: &RenderPlayerState) -> Vec3 {
    source_to_world(player.position)
        + Vec3::Y * solve_pov_eye_height(player.duck, player.eye_offset_z)
}

/// Source coordinates, QAngles and 4:3 horizontal FOV at the playhead.
/// This is also the paused free camera override sent during a drag.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayCameraPose {
    pub tick: f64,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
    pub fov: f32,
}

impl ReplayCameraPose {
    pub(crate) fn sample(self) -> RenderCameraSample {
        let rotation = Quat::from_euler(
            glam::EulerRot::ZYX,
            self.yaw.to_radians(),
            self.pitch.to_radians(),
            self.roll.to_radians(),
        );
        RenderCameraSample {
            tick: self.tick,
            position: [self.x, self.y, self.z],
            quaternion: Some(rotation.to_array()),
            yaw: self.yaw,
            pitch: self.pitch,
            fov: self.fov,
            has_issue: false,
        }
    }

    pub(crate) fn observer(
        player: &RenderPlayerState,
        tick: f64,
        shot: Option<crate::ReplayShot>,
    ) -> Self {
        let [x, y, base] = player.position;
        let z = base + solve_pov_eye_height(player.duck, player.eye_offset_z);
        let (yaw, pitch, roll) = solve_pov_camera_angles(
            player.yaw,
            player.pitch,
            player.aim_punch,
            player.view_punch,
        );
        let item_def = player
            .weapon_item_def
            .and_then(|v| u16::try_from(v).ok())
            .or_else(|| player.weapon.as_deref().and_then(weapon_name_to_item_def))
            .unwrap_or(0);
        let source_fov = pov_zoom_fov(item_def, player.zoom_level, None);
        let fov = shot
            .and_then(|s| s.pov)
            .map_or(source_fov, |pov| pov.lenses(source_fov).0);
        Self {
            tick,
            x,
            y,
            z,
            yaw,
            pitch,
            roll,
            fov,
        }
    }
}

fn build_pov_eye_override(player: &RenderPlayerState, snap: &SceneFrameSnapshot) -> EyeOverride {
    let ReplayCameraPose {
        x,
        y,
        z,
        yaw,
        pitch,
        roll,
        fov,
        ..
    } = ReplayCameraPose::observer(player, snap.tick, snap.shot);
    let eye = source_to_world([x, y, z]);
    let fwd = source_angles_to_forward(yaw, pitch);
    let up = if roll.abs() > 1e-4 {
        Quat::from_axis_angle(fwd, roll.to_radians()) * Vec3::Y
    } else {
        Vec3::Y
    };
    let fov_y_deg = source_horizontal_to_vertical_fov_deg(fov);
    EyeOverride {
        eye,
        target: eye + fwd * 256.0,
        up,
        fov_y_deg,
    }
}

/// Resolves the camera rig's effective pose from the active mode, selected player, or authored camera pose.
pub fn apply_camera_for_snapshot(camera: &mut ViewportCamera, snap: &SceneFrameSnapshot) {
    camera.apply_snapshot_with_deathcam_clip(snap, |_, _| None);
}

impl ViewportCamera {
    /// Resolves snapshot camera state with a map cast for the deathcam.
    ///
    /// The callback receives a segment and returns its first hit point in renderer Y-up space.
    pub fn apply_snapshot_with_deathcam_clip(
        &mut self,
        snap: &SceneFrameSnapshot,
        clip_ray: impl FnOnce(Vec3, Vec3) -> Option<Vec3>,
    ) {
        let players = self.recorded_deaths.apply(snap, &mut self.ragdoll_manager);
        let mode = snap.mode.unwrap_or(self.rig.mode);
        let watched = snap
            .selected_player_id
            .as_deref()
            .or(self.watched_player_id.as_deref());
        let deathcam = watched
            .filter(|_| matches!(mode, CameraMode::Pov | CameraMode::Follow))
            .and_then(|id| {
                let death = self.recorded_deaths.players.get(id)?;
                let victim = death.player.as_ref()?;
                let age = death.age(snap.tick, snap.tick_rate);
                let corpse = self
                    .ragdoll_manager
                    .get(id)
                    .filter(|c| c.death_tick == death.tick);
                (age < 2.5).then(|| {
                    calc_deathcam_view(victim, death.attacker_position, age, corpse, clip_ray)
                })
            });
        if !players.is_empty() {
            let _ = snap.resolved_deaths.0.set((players, deathcam));
        }

        apply_resolved_camera(&mut self.rig, snap);
        if deathcam.is_none() {
            self.watched_player_id = if mode == CameraMode::Follow {
                self.rig.followed_player_id.clone()
            } else {
                active_pov_player(mode, snap).map(|player| player.id.clone())
            };
        }
    }
}

fn apply_resolved_camera(rig: &mut CameraRig, snap: &SceneFrameSnapshot) {
    let prev_mode = rig.mode;
    if let Some(mode) = snap.mode {
        rig.mode = mode;
    }
    if rig.mode != CameraMode::Follow {
        rig.followed_player_id = None;
        rig.last_follow_pos = None;
    }
    if matches!(prev_mode, CameraMode::Camera | CameraMode::Pov)
        && !matches!(rig.mode, CameraMode::Camera | CameraMode::Pov)
    {
        rig.eye_override = None;
    }
    rig.eye_override = None;

    if let Some(view) = snap.deathcam()
        && matches!(rig.mode, CameraMode::Pov | CameraMode::Follow)
    {
        rig.eye_override = Some(view);
    } else {
        apply_live_camera(rig, snap);
    }
    // HE blast screen-shake applies to every camera mode.
    let eye = rig.matrices(1.0).eye;
    rig.blast_shake = he_blast_shake_angles(eye, &snap.events, snap.tick, snap.tick_rate);
    #[cfg(test)]
    if rig.mode == CameraMode::Pov
        && let Some(pose) = &snap.camera_pose
        && std::env::var_os("VIBE_ALIGNMENT_CAM").is_some()
    {
        let view = resolve_camera_sample(pose);
        rig.eye_override = Some(EyeOverride {
            eye: view.eye,
            target: view.eye + view.forward * 1024.0,
            up: view.up,
            fov_y_deg: view.fov_y_deg,
        });
        rig.blast_shake = Vec3::ZERO;
    }
}

fn apply_live_camera(rig: &mut CameraRig, snap: &SceneFrameSnapshot) {
    match rig.mode {
        CameraMode::Free => {}
        CameraMode::Follow => {
            if let Some(player) = selected_or_first_alive(snap) {
                let follow_pos = follow_camera_target(player);
                if rig.followed_player_id.as_deref() != Some(player.id.as_str()) {
                    // First entry into Follow (or switched player): position camera behind & above target.
                    let fwd = source_angles_to_forward(player.yaw, 0.0);
                    let back = -fwd;
                    let behind_yaw = back.x.atan2(back.z);
                    rig.set_orbit_target(follow_pos, behind_yaw, 0.48, 280.0, rig.has_framed);
                    rig.followed_player_id = Some(player.id.clone());
                    rig.last_follow_pos = Some(follow_pos);
                } else if let Some(prev_pos) = rig.last_follow_pos {
                    // Track player displacement cleanly while preserving user's interactive orbit/zoom.
                    let delta = follow_pos - prev_pos;
                    if delta.length_squared() > 0.0 {
                        rig.target += delta;
                        rig.desired_target += delta;
                    }
                    rig.last_follow_pos = Some(follow_pos);
                } else {
                    rig.last_follow_pos = Some(follow_pos);
                }
            }
        }
        CameraMode::Camera => {
            if let Some(pose) = &snap.camera_pose {
                let view = resolve_camera_sample(pose);
                rig.eye_override = Some(EyeOverride {
                    eye: view.eye,
                    target: view.eye + view.forward * 256.0,
                    up: view.up,
                    fov_y_deg: view.fov_y_deg,
                });
            } else if let Some(player) = selected_or_first_alive(snap) {
                rig.eye_override = Some(build_pov_eye_override(player, snap));
            }
        }
        CameraMode::Pov => {
            if let Some(player) = selected_or_first_alive(snap) {
                rig.eye_override = Some(build_pov_eye_override(player, snap));
            }
        }
    }
}

/// Maps common CS2 weapon names to their canonical econ item definition IDs.
#[must_use]
pub fn weapon_name_to_item_def(name: &str) -> Option<u16> {
    let lower = name.to_ascii_lowercase();
    let trimmed = lower.strip_prefix("weapon_").unwrap_or(&lower);
    match trimmed {
        "deagle" | "desert eagle" => Some(1),
        "elite" | "dual berettas" => Some(2),
        "fiveseven" | "five-seven" => Some(3),
        "glock" | "glock-18" => Some(4),
        "ak47" | "ak-47" => Some(7),
        "aug" => Some(8),
        "awp" => Some(9),
        "famas" => Some(10),
        "g3sg1" => Some(11),
        "galilar" => Some(13),
        "m249" => Some(14),
        "m4a1" | "m4a4" => Some(16),
        "mac10" => Some(17),
        "p90" => Some(19),
        "mp5sd" | "mp5-sd" => Some(23),
        "ump45" => Some(24),
        "xm1014" => Some(25),
        "bizon" => Some(26),
        "mag7" => Some(27),
        "negev" => Some(28),
        "sawedoff" => Some(29),
        "tec9" | "tec-9" => Some(30),
        "taser" | "zeus" => Some(31),
        "hkp2000" => Some(32),
        "mp7" => Some(33),
        "mp9" => Some(34),
        "nova" => Some(35),
        "p250" => Some(36),
        "scar20" => Some(38),
        "sg556" | "sg553" => Some(39),
        "ssg08" => Some(40),
        "knife" | "knife_ct" => Some(42),
        "flashbang" => Some(43),
        "hegrenade" => Some(44),
        "smokegrenade" => Some(45),
        "molotov" => Some(46),
        "decoy" => Some(47),
        "incgrenade" | "incendiary" => Some(48),
        "c4" => Some(49),
        "knife_t" => Some(59),
        "m4a1_silencer" | "m4a1-s" => Some(60),
        "usp_silencer" | "usp-s" => Some(61),
        "cz75a" => Some(63),
        "revolver" => Some(64),
        _ => None,
    }
}

/// Resets the camera rig using priority: `selectedPlayer -> cameraSamples[0] -> map bounds`.
pub fn reset_camera_for_snapshot(
    rig: &mut CameraRig,
    snap: &SceneFrameSnapshot,
    map_bounds: Option<(Vec3, Vec3)>,
) {
    if let Some(player) = selected_player_alive(snap) {
        let target = source_to_world(player.position) + Vec3::Y * 32.0;
        rig.reset_to_point(target, true);
    } else if let Some(first) = snap.camera_path.first().or(snap.camera_pose.as_ref()) {
        let target = source_to_world(first.position);
        rig.reset_to_point(target, true);
    } else if let Some((min, max)) = map_bounds {
        rig.frame_bounds(min, max);
    } else {
        rig.reset_to_point(Vec3::ZERO, true);
    }
}

/// Computes the cutaway clip plane `[nx, ny, nz, d]` in renderer Y-up space.
/// NEVER enables cutaway in [`CameraMode::Camera`] or [`CameraMode::Pov`].
pub fn cutaway_clip_plane(snap: &SceneFrameSnapshot, mode: CameraMode) -> [f32; 4] {
    if !snap.cutaway
        || snap.deathcam().is_some()
        || matches!(mode, CameraMode::Camera | CameraMode::Pov)
    {
        return [0.0, -1.0, 0.0, 1e9];
    }
    if let Some(player) = selected_or_first_alive(snap) {
        let head_height = 72.0 - 18.0 * player.duck;
        let cut_y = player.position[2] + head_height + 8.0;
        return [0.0, -1.0, 0.0, cut_y];
    }
    [0.0, -1.0, 0.0, 1e9]
}

fn selected_player_alive(snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    let id = snap.selected_player_id.as_deref()?;
    snap.render_players().find(|p| p.id == id && p.alive)
}

fn selected_or_first_alive(snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    selected_player_alive(snap).or_else(|| snap.render_players().find(|p| p.alive))
}

/// Ray-cylinder hit-test against living players so clicking in the native viewport selects a player.
pub fn pick_player(snap: &SceneFrameSnapshot, ray_origin: Vec3, ray_dir: Vec3) -> Option<String> {
    if !snap.show_players {
        return None;
    }
    let mut best: Option<(f32, &str)> = None;
    for player in snap.render_players() {
        if !player.alive {
            continue;
        }
        let foot = source_to_world(player.position);
        let h = 72.0 - 18.0 * player.duck;
        let center = foot + Vec3::Y * (h * 0.5);
        let radius = 22.0;
        let oc = center - ray_origin;
        let t = oc.dot(ray_dir);
        if t <= 0.0 {
            continue;
        }
        let closest = ray_origin + ray_dir * t;
        let dx = closest.x - center.x;
        let dz = closest.z - center.z;
        let dy = (closest.y - center.y).abs();
        if dx * dx + dz * dz <= radius * radius
            && dy <= h * 0.55
            && best.is_none_or(|(best_t, _)| t < best_t)
        {
            best = Some((t, player.id.as_str()));
        }
    }
    best.map(|(_, id)| id.to_owned())
}

impl super::RenderPovPresentation {
    /// Horizontal Source angles, before the 4:3 to viewport conversion.
    /// CS2 adds the unscoped camera delta to the viewmodel lens. The
    /// recorder leaves the zoomed weapon view alone below minUnzoomedFov.
    pub(crate) fn lenses(self, source_fov: f32) -> (f32, f32) {
        if source_fov < POV_UNZOOMED_FOV {
            (source_fov, self.viewmodel_fov)
        } else {
            (
                self.camera_fov,
                self.viewmodel_fov + (self.camera_fov - POV_UNZOOMED_FOV),
            )
        }
    }
}

#[test]
fn pov_lens_override_preserves_the_scoped_weapon_projection() {
    let mut player = RenderPlayerState {
        weapon_item_def: Some(9),
        ..Default::default()
    };
    let mut snap = SceneFrameSnapshot::default();
    let check = |player: &RenderPlayerState, snap: &SceneFrameSnapshot, horizontal| {
        let actual = build_pov_eye_override(player, snap).fov_y_deg;
        assert!((actual - source_horizontal_to_vertical_fov_deg(horizontal)).abs() < 1e-5);
    };
    check(&player, &snap, 90.0);
    snap.shot = Some(crate::ReplayShot {
        start_tick: 1,
        fps: 60,
        pov: Some(super::RenderPovPresentation {
            camera_fov: 105.0,
            viewmodel_fov: 60.0,
            flash_alpha: 96,
        }),
    });
    check(&player, &snap, 105.0);
    let mut pov = snap.shot.and_then(|shot| shot.pov).unwrap();
    assert_eq!(pov.lenses(90.), (105., 75.));
    assert_eq!(pov.lenses(40.), (40., 60.));
    pov.camera_fov = 100.;
    assert_eq!(pov.lenses(90.), (100., 70.));
    pov.camera_fov = 90.;
    pov.viewmodel_fov = 68.;
    assert_eq!(pov.lenses(90.), (90., 68.));
    player.zoom_level = 1;
    check(&player, &snap, 40.0);
}
