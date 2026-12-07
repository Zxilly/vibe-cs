//! Lightweight dynamic overlay primitive geometry (selection rings, camera diagnostic frustum,
//! tracer beams, and fallback silhouettes).

use glam::Vec3;

use crate::{
    camera::{CameraMode, source_angles_to_forward, source_to_world},
    pipelines::PrimVertex,
};

use super::{
    camera_logic::{active_pov_player, resolve_camera_sample},
    world_types::SceneFrameSnapshot,
};

/// Generates opaque and alpha-blended dynamic overlay primitives (player ground selection rings,
/// camera diagnostic path/frustum wireframe, and fallback player silhouettes when CS2 models are
/// not yet loaded). Volumetric smoke, ground fire, combat FX, and 3D grenades are rendered by
/// their dedicated native GPU subsystems.
pub fn build_dynamic_primitives(
    snap: &SceneFrameSnapshot,
    camera_mode: CameraMode,
    has_actor_models: bool,
) -> (Vec<PrimVertex>, Vec<PrimVertex>) {
    let mut opaque = Vec::with_capacity(2048);
    let mut alpha = Vec::with_capacity(2048);

    let in_cinematic_or_pov = matches!(camera_mode, CameraMode::Camera | CameraMode::Pov);
    let pov_player_id = active_pov_player(camera_mode, snap).map(|p| p.id.as_str());

    if snap.show_players {
        for player in &snap.players {
            if !player.alive || pov_player_id == Some(player.id.as_str()) {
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

            if !has_actor_models {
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

            // Ground selection ring & heading arrow (outside camera/POV mode).
            if !in_cinematic_or_pov {
                let ring_col = if selected {
                    [1.0, 0.92, 0.42, 0.85]
                } else {
                    [body_col[0], body_col[1], body_col[2], 0.52]
                };
                let inner = if selected { 19.0 } else { 17.0 };
                let outer = if selected { 21.5 } else { 18.6 };
                push_ring(&mut alpha, foot + Vec3::Y * 0.4, inner, outer, 24, ring_col);
                let tip = foot + Vec3::Y * 0.45 + fwd * (outer + 7.5);
                let l = foot + Vec3::Y * 0.45 + fwd * outer - right * 3.8;
                let r = foot + Vec3::Y * 0.45 + fwd * outer + right * 3.8;
                push_tri(&mut alpha, l, r, tip, Vec3::Y, ring_col, [1.0, 0.0]);
            }
        }
    }

    // Camera diagnostic path & 3D frustum wireframe (only outside Camera/POV mode).
    if !in_cinematic_or_pov {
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
            let aspect = snap
                .camera_aspect_ratio
                .filter(|a| *a > 0.1)
                .unwrap_or(16.0 / 9.0);
            let frustum_color = if pose.has_issue {
                PATH_ISSUE_COLOR
            } else {
                PATH_OK_COLOR
            };
            push_camera_frustum(&mut alpha, eye, fwd, up, fov_y_deg, aspect, frustum_color);
        }
    }

    // Bullet tracer beams (lightweight emissive ribbons complementing CombatFxSystem impacts).
    if snap.show_utilities {
        for tracer in &snap.tracers {
            let a = source_to_world(tracer.start);
            let b = source_to_world(tracer.end);
            push_beam(
                &mut alpha,
                a,
                b,
                1.1,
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
        if !in_cinematic_or_pov {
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
    for corner in [f_tl, f_tr, f_br, f_bl] {
        push_beam(out, eye, corner, w, color);
    }
    push_beam(out, n_tl, n_tr, w, color);
    push_beam(out, n_tr, n_br, w, color);
    push_beam(out, n_br, n_bl, w, color);
    push_beam(out, n_bl, n_tl, w, color);
    push_beam(out, f_tl, f_tr, w, color);
    push_beam(out, f_tr, f_br, w, color);
    push_beam(out, f_br, f_bl, w, color);
    push_beam(out, f_bl, f_tl, w, color);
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
