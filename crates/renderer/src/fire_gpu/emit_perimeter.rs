use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, fire_movement, fire_step_damping, flame_seed, hash01, lerp, project_to_ground,
        smoothstep,
    },
    types::{
        CLIMB_PROBE_RAYS, CLIMB_REACH, FIRE_MOTION_STEP, FireOrientation, FireParticle,
        FireShaderKind, FireSheetId, GOLDEN_STEP, OUTLINE_RADIUS, OUTLINE_SECTORS,
    },
};
use crate::{decals_gpu::WorldCollisionBvh, fx_gpu::sample_sequence_frame};

impl GroundFireSystem {
    /// Probes horizontal rays around a ground flame cell to detect adjacent walls or stair risers
    /// and emits vertical climbing flames hugging the obstacle.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_wall_climb_flames(
        &mut self,
        site_pos: Vec3,
        bvh: &WorldCollisionBvh,
        is_ct: bool,
        age: f32,
        time_sec: f32,
        strength: f32,
        seed: u32,
    ) {
        let probe_origin = site_pos + Vec3::Y * 10.0;
        let mut emitted = 0usize;
        let seqs = if is_ct {
            &self.seq_pool.incendiary_outline
        } else {
            &self.seq_pool.molotov_outline
        };
        if seqs.is_empty() {
            return;
        }
        for ray_i in 0..CLIMB_PROBE_RAYS {
            if emitted >= 2 {
                break;
            }
            let ang = (ray_i as f32 / CLIMB_PROBE_RAYS as f32) * std::f32::consts::TAU;
            let dir = Vec3::new(ang.cos(), 0.0, ang.sin());
            let Some(hit) = bvh.raycast(probe_origin, dir, CLIMB_REACH) else {
                continue;
            };
            if hit.normal.y.abs() > 0.45 || (-hit.normal).dot(dir) < 0.8 {
                continue;
            }
            let s = seed.wrapping_add(ray_i as u32 * 41);
            let proximity = (1.0 - hit.t / CLIMB_REACH).clamp(0.2, 1.0);
            let climb_h = 28.0 + 24.0 * proximity;
            let climb_w = 14.0 + 8.0 * proximity;
            let t = ((time_sec + age * 0.5) * 1.45 + hash01(s)).fract();
            let seq_idx = ((hash01(s ^ 0x33) * seqs.len() as f32) as usize).min(seqs.len() - 1);
            let frame = sample_sequence_frame(&seqs[seq_idx], t);
            let warming = smoothstep(0.65, 1.0, t);
            let col = if is_ct {
                [1.0, 1.0, 1.0, strength * proximity * 0.72]
            } else {
                [
                    1.0,
                    1.0 - 0.74 * warming,
                    1.0 - warming,
                    strength * proximity * 0.72,
                ]
            };
            self.particles.push(FireParticle {
                pos_world: hit.point + hit.normal * 2.5 + Vec3::Y * (climb_h * 0.42),
                width: climb_w,
                height: climb_h,
                roll_rad: 0.0,
                color: col,
                sheet: if is_ct {
                    FireSheetId::IncendiaryOutline
                } else {
                    FireSheetId::MolotovOutline
                },
                shader_kind: if is_ct {
                    FireShaderKind::IncendiaryOutline
                } else {
                    FireShaderKind::MolotovOutline
                },
                frame,
                orientation: FireOrientation::WallClimb { normal: hit.normal },
                extra: 0.0,
                angular_radius: 0.0,
            });
            emitted += 1;
        }
    }

    /// Reconstructs exposed 6-sector perimeter anchors and emits CS2 rising flame trail ribbons
    /// (`molotovTrails` / `incendiaryTrails`) with iconic blackbody-red (Molotov) & cyan (Incendiary)
    /// `outline_gradient` ramps!
    pub(super) fn emit_perimeter_outline_trails(
        &mut self,
        sites: &[(Vec3, f32)],
        is_ct: bool,
        age: f32,
        life: f32,
        fire_id: u64,
        bvh: Option<&WorldCollisionBvh>,
    ) {
        let seqs = if is_ct {
            &self.seq_pool.incendiary_outline
        } else {
            &self.seq_pool.molotov_outline
        };
        if seqs.is_empty() {
            return;
        }
        let trail_damping = fire_step_damping(0.99);
        let diam_sq = (2.0 * OUTLINE_RADIUS) * (2.0 * OUTLINE_RADIUS);
        let opacity = if is_ct {
            smoothstep(0.0, 0.7, life - age)
        } else {
            0.75 * smoothstep(0.0, 0.7, life - age)
        };
        if opacity <= 0.01 {
            return;
        }

        for (i, &(pos, strength)) in sites.iter().enumerate() {
            let mut covered_mask = 0u8;
            for (j, &(other, _)) in sites.iter().enumerate() {
                if i == j || (other.y - pos.y).abs() > 1.0 {
                    continue;
                }
                // Source horizontal plane: dx = other.x - pos.x, dy_src = -(other.z - pos.z)
                let dx = other.x - pos.x;
                let dy = -(other.z - pos.z);
                let dist_sq = dx * dx + dy * dy;
                if dist_sq > diam_sq {
                    continue;
                }
                if dist_sq < 1e-4 {
                    covered_mask = (1u8 << OUTLINE_SECTORS) - 1;
                    break;
                }
                for s in 0..OUTLINE_SECTORS {
                    let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                    let sx = OUTLINE_RADIUS * heading.cos();
                    let sy = OUTLINE_RADIUS * heading.sin();
                    if 2.0 * (dx * sx + dy * sy) >= dist_sq {
                        covered_mask |= 1u8 << s;
                    }
                }
            }

            for s in 0..OUTLINE_SECTORS {
                if (covered_mask & (1u8 << s)) != 0 {
                    continue;
                }
                let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                // Source heading h -> world offset (+cos(h), 0, -sin(h))
                let raw_rim = pos
                    + Vec3::new(
                        OUTLINE_RADIUS * heading.cos(),
                        0.0,
                        -OUTLINE_RADIUS * heading.sin(),
                    );
                let rim_pos = project_to_ground(raw_rim, bvh);
                let seed = flame_seed(rim_pos, fire_id, (i * 16 + s) as u32);
                let reach = 60.0;
                let inward_probe = rim_pos
                    + Vec3::new(-reach * heading.cos(), 0.0, reach * heading.sin());
                let inward_floor_y = project_to_ground(inward_probe, bvh).y;

                // Two overlapping rising trails per second per rim anchor (matching `molotovTrails`).
                let latest = (age.min(life * 0.9) * 2.0 + seed).floor() as i32;
                if latest < 1 {
                    continue;
                }
                let first_cycle = (latest - 2).max(1);
                for cycle in (first_cycle..=latest).rev() {
                    let elapsed = age - (cycle as f32 - seed) * 0.5;
                    if elapsed < 0.0 {
                        continue;
                    }
                    let mut rng = FireRng::new((seed + cycle as f32 * GOLDEN_STEP).fract());
                    let lifetime = lerp(0.5, 1.5, rng.next());
                    let t = elapsed / lifetime;
                    if t >= 1.0 {
                        continue;
                    }
                    let seq_idx =
                        ((rng.next() * seqs.len() as f32) as usize).min(seqs.len() - 1);
                    let radius = lerp(20.0, 30.0, rng.next())
                        * lerp(0.5, 1.0, t / (1.0 + (1.0 / 0.85 - 2.0) * (1.0 - t)));
                    let drift = fire_movement(elapsed, 50.0, 0.0, trail_damping).min(reach);
                    let rise = fire_movement(elapsed, 0.0, 20.0, trail_damping)
                        + (inward_floor_y - rim_pos.y) * (drift / reach);
                    let horizontal = 5.0 + drift + 0.1 * elapsed / FIRE_MOTION_STEP;
                    let distance = horizontal.hypot(rise).max(1.0);
                    let length =
                        (1.18 * distance * lerp(0.75, 1.2, rng.next())).clamp(18.0, 80.0);
                    let width = (1.18 * radius).min(length * 0.5);
                    let fade_in = smoothstep(0.0, lerp(0.05, 0.10, rng.next()), t);
                    let fade_out = 1.0 - smoothstep(1.0 - lerp(0.80, 0.90, rng.next()), 1.0, t);
                    let alpha = fade_in * fade_out * opacity * strength;
                    if alpha <= 0.005 {
                        continue;
                    }
                    let warming = smoothstep(0.6, 1.0, t);
                    let color = if is_ct {
                        [1.0, 1.0, 1.0, alpha]
                    } else {
                        [1.0, 1.0 - 0.74 * warming, 1.0 - warming, alpha]
                    };
                    // Keep perimeter trails rising visibly off sloped cobblestones/stairs.
                    let lift = (rise / distance).clamp(0.45, 0.88);
                    let frame = sample_sequence_frame(&seqs[seq_idx], t);
                    self.particles.push(FireParticle {
                        pos_world: rim_pos + Vec3::Y * 3.5,
                        width,
                        height: length,
                        roll_rad: heading,
                        color,
                        sheet: if is_ct {
                            FireSheetId::IncendiaryOutline
                        } else {
                            FireSheetId::MolotovOutline
                        },
                        shader_kind: if is_ct {
                            FireShaderKind::IncendiaryOutline
                        } else {
                            FireShaderKind::MolotovOutline
                        },
                        frame,
                        orientation: FireOrientation::Trail {
                            heading_rad: heading,
                            lift,
                            incendiary: is_ct,
                        },
                        extra: 0.0,
                        angular_radius: 0.0,
                    });
                }
            }
        }
    }
}
