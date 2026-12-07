//! Dynamic replay scene state (players, weapons, grenades, smoke, fire, tracers, C4, camera)
//! and procedural mesh generation for the native `wgpu` renderer.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    camera::{
        CameraMode, CameraRig, EyeOverride, source_angles_to_forward,
        source_horizontal_to_vertical_fov_deg, source_quat_to_forward_up, source_to_world,
    },
    pipelines::PrimVertex,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPlayerState {
    pub id: String,
    pub team: String, // "CT" | "T"
    pub alive: bool,
    pub position: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub duck: f32,
    pub health: i32,
    pub weapon: Option<String>,
    pub has_c4: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderUtilityState {
    pub kind: String, // "smoke" | "molotov" | "incendiary" | "hegrenade" | "flashbang" | "decoy"
    pub position: [f32; 3],
    pub radius: f32,
    pub alpha: f32,
    pub flying: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderTracerState {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub alpha: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderBombState {
    pub position: [f32; 3],
    pub phase: String, // "carried" | "dropped" | "planted" | "defused" | "exploded"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderCameraSample {
    pub tick: f64,
    pub position: [f32; 3],
    #[serde(default)]
    pub quaternion: Option<[f32; 4]>,
    #[serde(default)]
    pub yaw: f32,
    #[serde(default)]
    pub pitch: f32,
    pub fov: f32,
    #[serde(default)]
    pub has_issue: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderPropState {
    pub entity_index: usize,
    #[serde(default)]
    pub kind: String, // "breakable" | "rotating_door"
    #[serde(default)]
    pub spawn_origin: Option<[f32; 3]>,
    #[serde(default)]
    pub name: Option<String>,
    pub visible: bool,
    pub angles: [f32; 3],
}

/// Complete per-frame snapshot sent from the frontend / replay owner to the native renderer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneFrameSnapshot {
    pub tick: f64,
    pub tick_rate: f64,
    pub mode: Option<CameraMode>,
    pub selected_player_id: Option<String>,
    pub show_players: bool,
    pub show_utilities: bool,
    pub show_bomb: bool,
    pub cutaway: bool,
    pub camera_aspect_ratio: Option<f32>,
    pub camera_pose: Option<RenderCameraSample>,
    #[serde(default)]
    pub camera_path: Vec<RenderCameraSample>,
    pub players: Vec<RenderPlayerState>,
    pub utilities: Vec<RenderUtilityState>,
    pub tracers: Vec<RenderTracerState>,
    pub bomb: Option<RenderBombState>,
    #[serde(default)]
    pub dynamic_props: Vec<RenderPropState>,
}

/// Resolves a [`RenderCameraSample`] into `(eye, forward, up, fov_y_deg)` preserving roll & exact
/// CS2/HLAE 4:3 horizontal-to-vertical FOV conversion.
pub fn resolve_camera_sample(pose: &RenderCameraSample) -> (Vec3, Vec3, Vec3, f32) {
    let eye = source_to_world(pose.position);
    let (fwd, up) = if let Some(q) = pose.quaternion {
        source_quat_to_forward_up(q)
    } else {
        (source_angles_to_forward(pose.yaw, pose.pitch), Vec3::Y)
    };
    let source_fov = if pose.fov > 5.0 { pose.fov } else { 90.0 };
    let fov_y_deg = source_horizontal_to_vertical_fov_deg(source_fov);
    (eye, fwd, up, fov_y_deg)
}

/// Resolves the camera rig's effective pose from the active mode, selected player, or authored camera pose.
pub fn apply_camera_for_snapshot(rig: &mut CameraRig, snap: &SceneFrameSnapshot) {
    let prev_mode = rig.mode;
    if let Some(mode) = snap.mode {
        rig.mode = mode;
    }
    if rig.mode != CameraMode::Follow {
        rig.followed_player_id = None;
        rig.last_follow_pos = None;
    }
    if prev_mode == CameraMode::Camera && rig.mode != CameraMode::Camera {
        rig.eye_override = None;
    }
    rig.eye_override = None;

    match rig.mode {
        CameraMode::Free => {}
        CameraMode::Follow => {
            if let Some(player) = selected_or_first_alive(snap) {
                let foot = source_to_world(player.position);
                let follow_pos = foot + Vec3::Y * 48.0;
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
                let (eye, fwd, up, fov_y_deg) = resolve_camera_sample(pose);
                rig.eye_override = Some(EyeOverride {
                    eye,
                    target: eye + fwd * 256.0,
                    up,
                    fov_y_deg,
                });
            } else if let Some(player) = selected_or_first_alive(snap) {
                let foot = source_to_world(player.position);
                let eye_h = 64.0 - 16.0 * player.duck;
                let eye = foot + Vec3::Y * eye_h;
                let fwd = source_angles_to_forward(player.yaw, player.pitch);
                let fov_y_deg = source_horizontal_to_vertical_fov_deg(90.0);
                rig.eye_override = Some(EyeOverride {
                    eye,
                    target: eye + fwd * 256.0,
                    up: Vec3::Y,
                    fov_y_deg,
                });
            }
        }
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
/// NEVER enables cutaway in [`CameraMode::Camera`].
pub fn cutaway_clip_plane(snap: &SceneFrameSnapshot, mode: CameraMode) -> [f32; 4] {
    if !snap.cutaway || mode == CameraMode::Camera {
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
    snap.players.iter().find(|p| p.id == id && p.alive)
}

fn selected_or_first_alive(snap: &SceneFrameSnapshot) -> Option<&RenderPlayerState> {
    selected_player_alive(snap).or_else(|| snap.players.iter().find(|p| p.alive))
}

/// Ray-cylinder hit-test against living players so clicking in the native viewport selects a player.
pub fn pick_player(snap: &SceneFrameSnapshot, ray_origin: Vec3, ray_dir: Vec3) -> Option<String> {
    if !snap.show_players {
        return None;
    }
    let mut best: Option<(f32, &str)> = None;
    for player in &snap.players {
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

/// Generates opaque and alpha-blended dynamic primitive geometry for the current replay snapshot.
/// Includes camera diagnostic path segments and 3D frustum wireframe outside [`CameraMode::Camera`].
pub fn build_dynamic_primitives(
    snap: &SceneFrameSnapshot,
    camera_mode: CameraMode,
    has_actor_models: bool,
) -> (Vec<PrimVertex>, Vec<PrimVertex>) {
    let mut opaque = Vec::with_capacity(4096);
    let mut alpha = Vec::with_capacity(2048);

    let is_pov_player = |id: &str| {
        camera_mode == CameraMode::Camera
            && snap.camera_pose.is_none()
            && snap.selected_player_id.as_deref() == Some(id)
    };

    if snap.show_players {
        for player in &snap.players {
            if !player.alive || is_pov_player(&player.id) {
                continue;
            }
            let foot = source_to_world(player.position);
            let fwd = source_angles_to_forward(player.yaw, 0.0);
            let right = fwd.cross(Vec3::Y).normalize_or_zero();
            let h = 72.0 - 18.0 * player.duck;
            let is_ct = player.team.eq_ignore_ascii_case("ct");
            let body_col = if is_ct {
                [0.24, 0.52, 0.88, 1.0]
            } else {
                [0.92, 0.62, 0.18, 1.0]
            };
            let accent_col = if is_ct {
                [0.14, 0.25, 0.42, 1.0]
            } else {
                [0.42, 0.28, 0.14, 1.0]
            };
            let selected = snap.selected_player_id.as_deref() == Some(player.id.as_str());

            if has_actor_models {
                // Soft contact shadow disc directly beneath the operator's boots for grounding.
                push_ring(
                    &mut alpha,
                    foot + Vec3::Y * 0.7,
                    0.0,
                    14.5,
                    20,
                    [0.02, 0.02, 0.03, 0.34],
                );
            } else {
                // Fallback placeholder silhouette only when CS2 agent models are unavailable.
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.22) - right * 5.0,
                    Vec3::new(6.0, h * 0.44, 6.0),
                    fwd,
                    right,
                    accent_col,
                    0.0,
                );
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.22) + right * 5.0,
                    Vec3::new(6.0, h * 0.44, 6.0),
                    fwd,
                    right,
                    accent_col,
                    0.0,
                );
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.62),
                    Vec3::new(18.0, h * 0.36, 11.0),
                    fwd,
                    right,
                    body_col,
                    0.0,
                );
                push_sphere(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.89),
                    7.2,
                    10,
                    6,
                    [0.82, 0.72, 0.64, 1.0],
                    [0.0, 0.0],
                );
                let aim = source_angles_to_forward(player.yaw, player.pitch);
                let aim_right = aim.cross(Vec3::Y).normalize_or_zero();
                push_box(
                    &mut opaque,
                    foot + Vec3::Y * (h * 0.68) + aim_right * 7.0 + aim * 16.0,
                    Vec3::new(3.2, 3.8, 28.0),
                    aim,
                    aim_right,
                    [0.18, 0.19, 0.22, 1.0],
                    0.0,
                );
            }

            // Ground selection ring & heading arrow (outside camera mode).
            if camera_mode != CameraMode::Camera {
                let ring_col = if selected {
                    [1.0, 0.92, 0.42, 0.88]
                } else {
                    [body_col[0], body_col[1], body_col[2], 0.58]
                };
                let inner = if selected { 16.0 } else { 15.5 };
                let outer = if selected { 21.5 } else { 18.8 };
                push_ring(&mut alpha, foot + Vec3::Y * 1.4, inner, outer, 24, ring_col);
                let tip = foot + Vec3::Y * 1.6 + fwd * (outer + 9.0);
                let l = foot + Vec3::Y * 1.6 + fwd * outer - right * 4.8;
                let r = foot + Vec3::Y * 1.6 + fwd * outer + right * 4.8;
                push_tri(&mut alpha, l, r, tip, Vec3::Y, ring_col, [1.0, 0.0]);
            }
        }
    }

    // Camera diagnostic path & 3D frustum wireframe (only outside CameraMode::Camera).
    if camera_mode != CameraMode::Camera {
        const PATH_OK_COLOR: [f32; 4] = [0.35, 0.86, 1.0, 0.92];
        const PATH_ISSUE_COLOR: [f32; 4] = [1.0, 0.26, 0.24, 0.96];

        if snap.camera_path.len() >= 2 {
            for pair in snap.camera_path.windows(2) {
                let a = source_to_world(pair[0].position);
                let b = source_to_world(pair[1].position);
                let color = if pair[0].has_issue || pair[1].has_issue {
                    PATH_ISSUE_COLOR
                } else {
                    PATH_OK_COLOR
                };
                push_beam(&mut alpha, a, b, 1.6, color);
            }
        }

        if let Some(pose) = snap.camera_pose.as_ref().or_else(|| snap.camera_path.first()) {
            let (eye, fwd, up, fov_y_deg) = resolve_camera_sample(pose);
            let aspect = snap.camera_aspect_ratio.filter(|a| *a > 0.1).unwrap_or(16.0 / 9.0);
            let frustum_color = if pose.has_issue {
                PATH_ISSUE_COLOR
            } else {
                PATH_OK_COLOR
            };
            push_camera_frustum(&mut alpha, eye, fwd, up, fov_y_deg, aspect, frustum_color);
        }
    }

    if snap.show_utilities {
        for util in &snap.utilities {
            let pos = source_to_world(util.position);
            if util.flying {
                let col = match util.kind.as_str() {
                    "smoke" => [0.75, 0.80, 0.85, 1.0],
                    "molotov" | "incendiary" => [1.0, 0.45, 0.12, 1.0],
                    "hegrenade" => [0.35, 0.42, 0.30, 1.0],
                    "flashbang" => [0.95, 0.95, 1.0, 1.0],
                    _ => [0.7, 0.7, 0.7, 1.0],
                };
                push_sphere(&mut opaque, pos, 5.5, 8, 6, col, [0.0, 0.0]);
                continue;
            }
            match util.kind.as_str() {
                "smoke" => {
                    let r = util.radius.max(120.0);
                    let a = util.alpha.clamp(0.0, 1.0) * 0.72;
                    let offsets = [
                        Vec3::new(0.0, r * 0.42, 0.0),
                        Vec3::new(r * 0.36, r * 0.30, r * 0.22),
                        Vec3::new(-r * 0.34, r * 0.34, r * 0.26),
                        Vec3::new(r * 0.18, r * 0.32, -r * 0.38),
                        Vec3::new(-r * 0.24, r * 0.28, -r * 0.30),
                        Vec3::new(0.0, r * 0.68, 0.0),
                    ];
                    let scales = [0.68, 0.56, 0.54, 0.55, 0.52, 0.50];
                    for (off, sc) in offsets.into_iter().zip(scales) {
                        push_sphere(
                            &mut alpha,
                            pos + off,
                            r * sc,
                            14,
                            10,
                            [0.72, 0.75, 0.78, a],
                            [2.0, 1.4],
                        );
                    }
                }
                "molotov" | "incendiary" => {
                    let r = util.radius.max(70.0);
                    let a = util.alpha.clamp(0.0, 1.0);
                    push_ring(
                        &mut alpha,
                        pos + Vec3::Y * 3.0,
                        0.0,
                        r,
                        24,
                        [1.0, 0.32, 0.05, a * 0.55],
                    );
                    push_sphere(
                        &mut alpha,
                        pos + Vec3::Y * 18.0,
                        r * 0.45,
                        10,
                        8,
                        [1.8, 0.75, 0.15, a * 0.45],
                        [2.0, 1.8],
                    );
                }
                "hegrenade" => {
                    let r = util.radius.max(60.0);
                    let a = util.alpha.clamp(0.0, 1.0);
                    push_sphere(
                        &mut alpha,
                        pos + Vec3::Y * 12.0,
                        r,
                        12,
                        8,
                        [2.4, 1.25, 0.45, a * 0.65],
                        [2.0, 1.6],
                    );
                }
                _ => {}
            }
        }

        for tracer in &snap.tracers {
            let a = source_to_world(tracer.start);
            let b = source_to_world(tracer.end);
            push_beam(
                &mut alpha,
                a,
                b,
                1.35,
                [2.2, 1.8, 0.85, tracer.alpha.clamp(0.0, 1.0)],
            );
        }
    }

    if snap.show_bomb
        && let Some(bomb) = &snap.bomb
        && bomb.phase != "carried"
    {
        let pos = source_to_world(bomb.position);
        let col = match bomb.phase.as_str() {
            "planted" => [1.0, 0.22, 0.18, 1.0],
            "defused" => [0.22, 0.78, 0.95, 1.0],
            "exploded" => [1.8, 0.65, 0.15, 1.0],
            _ => [0.95, 0.82, 0.25, 1.0],
        };
        if !has_actor_models {
            push_box(
                &mut opaque,
                pos + Vec3::Y * 3.5,
                Vec3::new(11.0, 5.0, 8.0),
                Vec3::Z,
                Vec3::X,
                col,
                0.0,
            );
        }
        if camera_mode != CameraMode::Camera {
            push_ring(
                &mut alpha,
                pos + Vec3::Y * 2.0,
                18.0,
                25.0,
                24,
                [col[0], col[1], col[2], 0.85],
            );
        }
    }

    (opaque, alpha)
}

fn push_camera_frustum(
    out: &mut Vec<PrimVertex>,
    eye: Vec3,
    fwd: Vec3,
    up: Vec3,
    fov_y_deg: f32,
    aspect: f32,
    color: [f32; 4],
) {
    let f = fwd.normalize_or_zero();
    let r = f.cross(up).normalize_or_zero();
    let u = r.cross(f).normalize_or_zero();
    if f.length_squared() < 1e-6 || r.length_squared() < 1e-6 {
        return;
    }

    let tan_half_y = (fov_y_deg.clamp(10.0, 140.0) * 0.5).to_radians().tan();
    let near_d = 16.0_f32;
    let far_d = 192.0_f32; // Matches CAMERA_CONFIG.plannedFrustumFar
    let nh = near_d * tan_half_y;
    let nw = nh * aspect;
    let fh = far_d * tan_half_y;
    let fw = fh * aspect;

    let nc = eye + f * near_d;
    let fc = eye + f * far_d;

    let n_tl = nc + u * nh - r * nw;
    let n_tr = nc + u * nh + r * nw;
    let n_br = nc - u * nh + r * nw;
    let n_bl = nc - u * nh - r * nw;

    let f_tl = fc + u * fh - r * fw;
    let f_tr = fc + u * fh + r * fw;
    let f_br = fc - u * fh + r * fw;
    let f_bl = fc - u * fh - r * fw;

    let w = 1.15;
    // Rays from apex to far corners
    for corner in [f_tl, f_tr, f_br, f_bl] {
        push_beam(out, eye, corner, w, color);
    }
    // Near plane rectangle
    push_beam(out, n_tl, n_tr, w, color);
    push_beam(out, n_tr, n_br, w, color);
    push_beam(out, n_br, n_bl, w, color);
    push_beam(out, n_bl, n_tl, w, color);
    // Far plane rectangle
    push_beam(out, f_tl, f_tr, w, color);
    push_beam(out, f_tr, f_br, w, color);
    push_beam(out, f_br, f_bl, w, color);
    push_beam(out, f_bl, f_tl, w, color);
    // Up-direction chevron above top far edge
    let up_tip = fc + u * (fh * 1.38);
    let up_l = fc + u * (fh * 1.05) - r * (fw * 0.35);
    let up_r = fc + u * (fh * 1.05) + r * (fw * 0.35);
    push_beam(out, up_l, up_tip, w, color);
    push_beam(out, up_tip, up_r, w, color);
    push_beam(out, up_l, up_r, w, color);
}

fn push_tri(
    out: &mut Vec<PrimVertex>,
    a: Vec3,
    b: Vec3,
    c: Vec3,
    normal: Vec3,
    color: [f32; 4],
    extra: [f32; 2],
) {
    let n = normal.to_array();
    out.push(PrimVertex {
        pos: a.to_array(),
        normal: n,
        color,
        extra,
    });
    out.push(PrimVertex {
        pos: b.to_array(),
        normal: n,
        color,
        extra,
    });
    out.push(PrimVertex {
        pos: c.to_array(),
        normal: n,
        color,
        extra,
    });
}

fn push_box(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    size: Vec3,
    fwd: Vec3,
    right: Vec3,
    color: [f32; 4],
    mode: f32,
) {
    let up = right.cross(fwd).normalize_or_zero();
    let hx = right * (size.x * 0.5);
    let hy = up * (size.y * 0.5);
    let hz = fwd * (size.z * 0.5);

    let faces = [
        (hz, hx, hy, fwd),
        (-hz, -hx, hy, -fwd),
        (hx, -hz, hy, right),
        (-hx, hz, hy, -right),
        (hy, hx, -hz, up),
        (-hy, hx, hz, -up),
    ];
    for (n_off, u_off, v_off, normal) in faces {
        let p00 = center + n_off - u_off - v_off;
        let p10 = center + n_off + u_off - v_off;
        let p11 = center + n_off + u_off + v_off;
        let p01 = center + n_off - u_off + v_off;
        push_tri(out, p00, p10, p11, normal, color, [mode, 0.0]);
        push_tri(out, p00, p11, p01, normal, color, [mode, 0.0]);
    }
}

fn push_sphere(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    radius: f32,
    segs: u32,
    rings: u32,
    color: [f32; 4],
    extra: [f32; 2],
) {
    let pt = |ri: u32, si: u32| -> (Vec3, Vec3) {
        let phi = std::f32::consts::PI * (ri as f32 / rings as f32);
        let theta = std::f32::consts::TAU * (si as f32 / segs as f32);
        let n = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
        (center + n * radius, n)
    };
    for r in 0..rings {
        for s in 0..segs {
            let (p00, n00) = pt(r, s);
            let (p10, n10) = pt(r + 1, s);
            let (p11, n11) = pt(r + 1, s + 1);
            let (p01, n01) = pt(r, s + 1);
            out.push(PrimVertex {
                pos: p00.to_array(),
                normal: n00.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p10.to_array(),
                normal: n10.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p11.to_array(),
                normal: n11.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p00.to_array(),
                normal: n00.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p11.to_array(),
                normal: n11.to_array(),
                color,
                extra,
            });
            out.push(PrimVertex {
                pos: p01.to_array(),
                normal: n01.to_array(),
                color,
                extra,
            });
        }
    }
}

fn push_ring(
    out: &mut Vec<PrimVertex>,
    center: Vec3,
    inner: f32,
    outer: f32,
    segs: u32,
    color: [f32; 4],
) {
    for i in 0..segs {
        let a0 = std::f32::consts::TAU * (i as f32 / segs as f32);
        let a1 = std::f32::consts::TAU * ((i + 1) as f32 / segs as f32);
        let d0 = Vec3::new(a0.cos(), 0.0, a0.sin());
        let d1 = Vec3::new(a1.cos(), 0.0, a1.sin());
        let i0 = center + d0 * inner;
        let o0 = center + d0 * outer;
        let o1 = center + d1 * outer;
        let i1 = center + d1 * inner;
        push_tri(out, i0, o0, o1, Vec3::Y, color, [1.0, 0.0]);
        push_tri(out, i0, o1, i1, Vec3::Y, color, [1.0, 0.0]);
    }
}

fn push_beam(out: &mut Vec<PrimVertex>, start: Vec3, end: Vec3, radius: f32, color: [f32; 4]) {
    let dir = (end - start).normalize_or_zero();
    if dir.length_squared() < 1e-6 {
        return;
    }
    let up = if dir.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let side = dir.cross(up).normalize_or_zero() * radius;
    let ortho = side.cross(dir).normalize_or_zero() * radius;
    for off in [side, ortho] {
        let p0 = start - off;
        let p1 = start + off;
        let p2 = end + off;
        let p3 = end - off;
        push_tri(out, p0, p1, p2, Vec3::Y, color, [1.0, 0.0]);
        push_tri(out, p0, p2, p3, Vec3::Y, color, [1.0, 0.0]);
    }
}
