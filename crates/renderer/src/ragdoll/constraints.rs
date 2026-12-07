//! Distance, hinge, corpse-separation, map-collision, and friction PBD constraints.

use super::{
    COLLISION_REFRESH_PASSES, CONTACT_SLOP, CORPSE_CLEARANCE, CORPSE_MAX_PUSH_PER_ITER,
    CORPSE_VERTICAL_BAND, DIST_EPS, DistanceConstraint, ELBOW_HINGE_CORRECTION,
    FRICTION_COEFFICIENT, FRICTION_PUSH_EPS, HINGE_CORRECTION_MAX, HINGE_NORMAL_SQ_MIN, HINGES,
    INV_MASS, KNEE_HINGE_CORRECTION, MIN_RESPONSE_WEIGHT, RADII, RAGDOLL_NODE_COUNT,
    RagdollSurfaceQuery, SUPPORT_STEP_HEIGHT, SettledCorpse, node,
};
pub(super) fn dist_nodes(p: &[[f64; 3]; RAGDOLL_NODE_COUNT], a: usize, b: usize) -> f64 {
    let dx = p[b][0] - p[a][0];
    let dy = p[b][1] - p[a][1];
    let dz = p[b][2] - p[a][2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

pub(super) fn constrain_distance(
    pos: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    normal: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    constraint: DistanceConstraint,
    mix: f64,
) {
    let dx = pos[constraint.b][0] - pos[constraint.a][0];
    let dy = pos[constraint.b][1] - pos[constraint.a][1];
    let dz = pos[constraint.b][2] - pos[constraint.a][2];
    let length = (dx * dx + dy * dy + dz * dz).sqrt();
    let target = if length < constraint.min {
        constraint.min
    } else if length > constraint.max {
        constraint.max
    } else {
        length
    };
    if (target - length).abs() == 0.0 || length < DIST_EPS {
        return;
    }
    let ma = INV_MASS[constraint.a];
    let mb = INV_MASS[constraint.b];
    let error = length - target;
    let na = normal[constraint.a];
    let nb = normal[constraint.b];
    let an = dx * na[0] + dy * na[1] + dz * na[2];
    let bn = dx * nb[0] + dy * nb[1] + dz * nb[2];
    let an_in = if an * error < 0.0 { an } else { 0.0 };
    let bn_in = if bn * error > 0.0 { bn } else { 0.0 };
    let response = ma + mb - (ma * an_in * an_in + mb * bn_in * bn_in) / (length * length);
    let coeff = mix * constraint.weight * error / (length * response.max(MIN_RESPONSE_WEIGHT));

    pos[constraint.a][0] += (dx - na[0] * an_in) * coeff * ma;
    pos[constraint.a][1] += (dy - na[1] * an_in) * coeff * ma;
    pos[constraint.a][2] += (dz - na[2] * an_in) * coeff * ma;
    pos[constraint.b][0] -= (dx - nb[0] * bn_in) * coeff * mb;
    pos[constraint.b][1] -= (dy - nb[1] * bn_in) * coeff * mb;
    pos[constraint.b][2] -= (dz - nb[2] * bn_in) * coeff * mb;
}

pub(super) fn constrain_hinges(p: &mut [[f64; 3]; RAGDOLL_NODE_COUNT]) {
    let ux = p[node::CHEST][0] - p[node::PELVIS][0];
    let uy = p[node::CHEST][1] - p[node::PELVIS][1];
    let uz = p[node::CHEST][2] - p[node::PELVIS][2];
    let lx = p[node::HIP_L][0] - p[node::HIP_R][0];
    let ly = p[node::HIP_L][1] - p[node::HIP_R][1];
    let lz = p[node::HIP_L][2] - p[node::HIP_R][2];
    let fx = ly * uz - lz * uy;
    let fy = lz * ux - lx * uz;
    let fz = lx * uy - ly * ux;
    let forward = (fx * fx + fy * fy + fz * fz).sqrt();
    let lateral = (lx * lx + ly * ly + lz * lz).sqrt();
    if forward < DIST_EPS || lateral < DIST_EPS {
        return;
    }

    for h in HINGES {
        let dx = p[h.b][0] - p[h.a][0];
        let dy = p[h.b][1] - p[h.a][1];
        let dz = p[h.b][2] - p[h.a][2];
        let reverse = if h.side == 0.0 { 1.0 } else { -1.0 };
        let mut x = reverse * fx / forward + h.side * lx / lateral;
        let mut y = reverse * fy / forward + h.side * ly / lateral;
        let mut z = reverse * fz / forward + h.side * lz / lateral;
        let chord2 = dx * dx + dy * dy + dz * dz;
        if chord2 < DIST_EPS {
            continue;
        }
        let along = (x * dx + y * dy + z * dz) / chord2;
        x -= along * dx;
        y -= along * dy;
        z -= along * dz;
        let norm2 = x * x + y * y + z * z;
        let bend = (p[h.joint][0] - p[h.a][0]) * x
            + (p[h.joint][1] - p[h.a][1]) * y
            + (p[h.joint][2] - p[h.a][2]) * z;
        if bend >= 0.0 || norm2 < HINGE_NORMAL_SQ_MIN {
            continue;
        }
        let gain = if h.side == 0.0 {
            KNEE_HINGE_CORRECTION
        } else {
            ELBOW_HINGE_CORRECTION
        };
        let amount = (-bend / norm2).min(HINGE_CORRECTION_MAX) * gain;
        p[h.joint][0] += x * amount;
        p[h.joint][1] += y * amount;
        p[h.joint][2] += z * amount;
    }
}

pub(super) fn separate_corpse(
    pos: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    previous: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    other: &SettledCorpse,
    fallback_x: f64,
    fallback_y: f64,
) {
    let vx = other.points[node::CHEST][0] - other.points[node::PELVIS][0];
    let vy = other.points[node::CHEST][1] - other.points[node::PELVIS][1];
    let length2 = vx * vx + vy * vy;
    let mut closest = CORPSE_CLEARANCE;
    let mut away_x = 0.0;
    let mut away_y = 0.0;

    for sample_idx in 0..=2 {
        let mix = f64::from(sample_idx) * 0.5;
        let rx = pos[node::PELVIS][0] + (pos[node::CHEST][0] - pos[node::PELVIS][0]) * mix
            - other.points[node::PELVIS][0];
        let ry = pos[node::PELVIS][1] + (pos[node::CHEST][1] - pos[node::PELVIS][1]) * mix
            - other.points[node::PELVIS][1];
        let proj_t = if length2 < DIST_EPS {
            0.0
        } else {
            ((rx * vx + ry * vy) / length2).clamp(0.0, 1.0)
        };
        let rz = pos[node::PELVIS][2] + (pos[node::CHEST][2] - pos[node::PELVIS][2]) * mix;
        let other_z = other.points[node::PELVIS][2]
            + (other.points[node::CHEST][2] - other.points[node::PELVIS][2]) * proj_t;
        if (rz - other_z).abs() > CORPSE_VERTICAL_BAND {
            continue;
        }
        let dx = rx - vx * proj_t;
        let dy = ry - vy * proj_t;
        let overlap = dx.hypot(dy);
        if overlap >= closest {
            continue;
        }
        closest = overlap;
        if overlap < DIST_EPS {
            away_x = fallback_x;
            away_y = fallback_y;
        } else {
            away_x = dx / overlap;
            away_y = dy / overlap;
        }
    }

    if closest >= CORPSE_CLEARANCE {
        return;
    }
    let push = (CORPSE_CLEARANCE - closest).min(CORPSE_MAX_PUSH_PER_ITER);
    let move_x = away_x * push;
    let move_y = away_y * push;
    for idx in 0..RAGDOLL_NODE_COUNT {
        pos[idx][0] += move_x;
        pos[idx][1] += move_y;
        previous[idx][0] += move_x;
        previous[idx][1] += move_y;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn collide_node(
    p: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    contact: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    normal: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    surface: Option<&dyn RagdollSurfaceQuery>,
    floors: &mut [f64; RAGDOLL_NODE_COUNT],
    floor_anchors: &mut [f64; RAGDOLL_NODE_COUNT],
    query: bool,
    refresh: bool,
    idx: usize,
    tick: Option<f64>,
) {
    let radius = RADII[idx];
    let anchor = floor_anchors[idx];
    if let Some(surface) = surface
        && refresh
        && p[idx][2] <= anchor + radius + SUPPORT_STEP_HEIGHT
    {
        let probe = anchor.max(p[idx][2].min(anchor + SUPPORT_STEP_HEIGHT));
        let height = surface.sample_ground(p[idx][0] as f32, p[idx][1] as f32, probe as f32, tick);
        floors[idx] = height.map_or(f64::NEG_INFINITY, f64::from);
        if let Some(h) = height {
            floor_anchors[idx] = f64::from(h);
        }
    }

    let support = floors[idx] + radius + CONTACT_SLOP;
    if p[idx][2] < support {
        let dz = support - p[idx][2];
        p[idx][2] = support;
        contact[idx][2] += dz;
        normal[idx] = [0.0, 0.0, 1.0];
    }

    let Some(surface) = surface else {
        return;
    };
    if !query {
        return;
    }
    let passes = if refresh {
        COLLISION_REFRESH_PASSES
    } else {
        1
    };
    for _ in 0..passes {
        let pt = [p[idx][0] as f32, p[idx][1] as f32, p[idx][2] as f32];
        let Some(hit) = surface.resolve_collision(pt, radius as f32, tick) else {
            break;
        };
        let depth = f64::from(hit.depth);
        if depth <= 0.0 {
            break;
        }
        let nx = f64::from(hit.normal[0]);
        let ny = f64::from(hit.normal[1]);
        let nz = f64::from(hit.normal[2]);
        p[idx][0] += nx * (depth + CONTACT_SLOP);
        p[idx][1] += ny * (depth + CONTACT_SLOP);
        p[idx][2] += nz * (depth + CONTACT_SLOP);
        contact[idx][0] += nx * depth;
        contact[idx][1] += ny * depth;
        contact[idx][2] += nz * depth;
        normal[idx] = [nx, ny, nz];

        if refresh
            && (nx != 0.0 || ny != 0.0)
            && p[idx][2] <= anchor + radius + SUPPORT_STEP_HEIGHT
        {
            let probe = anchor.max(p[idx][2].min(anchor + SUPPORT_STEP_HEIGHT));
            let height =
                surface.sample_ground(p[idx][0] as f32, p[idx][1] as f32, probe as f32, tick);
            floors[idx] = height.map_or(f64::NEG_INFINITY, f64::from);
            if let Some(h) = height {
                let hf = f64::from(h);
                floor_anchors[idx] = hf;
                let dz = hf + radius + CONTACT_SLOP - p[idx][2];
                if dz > 0.0 {
                    p[idx][2] += dz;
                    contact[idx][2] += dz;
                }
            }
        }
    }
}

pub(super) fn apply_friction(
    p: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    previous: &mut [[f64; 3]; RAGDOLL_NODE_COUNT],
    contact: &[[f64; 3]; RAGDOLL_NODE_COUNT],
    idx: usize,
) {
    let cx = contact[idx][0];
    let cy = contact[idx][1];
    let cz = contact[idx][2];
    let push = (cx * cx + cy * cy + cz * cz).sqrt();
    if push < FRICTION_PUSH_EPS {
        return;
    }
    let nx = cx / push;
    let ny = cy / push;
    let nz = cz / push;
    let dx = p[idx][0] - previous[idx][0];
    let dy = p[idx][1] - previous[idx][1];
    let dz = p[idx][2] - previous[idx][2];
    let n_comp = dx * nx + dy * ny + dz * nz;
    let tx = dx - n_comp * nx;
    let ty = dy - n_comp * ny;
    let tz = dz - n_comp * nz;
    let slip = (tx * tx + ty * ty + tz * tz).sqrt();
    let keep = if slip == 0.0 {
        0.0
    } else {
        (1.0 - FRICTION_COEFFICIENT * push / slip).max(0.0)
    };
    let away = (n_comp - push).max(0.0);
    previous[idx][0] = p[idx][0] - keep * tx - away * nx;
    previous[idx][1] = p[idx][1] - keep * ty - away * ny;
    previous[idx][2] = p[idx][2] - keep * tz - away * nz;
}
