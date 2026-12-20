use glam::Vec3;

use super::{
    GroundFireSystem,
    math::{
        FireRng, fire_curve, fire_movement, fire_step_damping, flame_seed, hash01, lerp, smoothstep,
    },
    types::{
        CLIMB_PROBE_RAYS, CLIMB_REACH, FIRE_MOTION_STEP, FireOrientation, FireParticle,
        FireShaderKind, FireSheetId, FireSite, GOLDEN_STEP, OUTLINE_RADIUS, OUTLINE_SECTORS,
    },
};
use crate::decals_gpu::WorldCollisionBvh;

// incendiary_groundfire_outline drives the manual atlas frame (field 38)
// separately from the lifetime used to move and taper each trail.
const INCENDIARY_OUTLINE_FRAMES: &[(f32, f32, f32)] = &[
    (0.0, 0.0, 2.432_308),
    (0.102_98, 0.250_48, 1.76),
    (1.0, 1.0, 0.168_235),
];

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
            // A stair riser can intersect the low probe but cannot support a
            // full wall ribbon. Keep the upper part attached to the same wall.
            let upper_probe = probe_origin + Vec3::Y * (climb_h * 0.5);
            if !bvh
                .raycast(upper_probe, dir, CLIMB_REACH)
                .is_some_and(|upper| {
                    (upper.t - hit.t).abs() < 4.0 && upper.normal.dot(hit.normal) > 0.9
                })
            {
                continue;
            }
            let climb_w = 14.0 + 8.0 * proximity;
            let t = ((time_sec + age * 0.5) * 1.45 + hash01(s)).fract();
            let seq_idx = ((hash01(s ^ 0x33) * seqs.len() as f32) as usize).min(seqs.len() - 1);
            let frame = seqs[seq_idx].sample(t);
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

    /// Sample the exposed arcs of the live inferno cells. The SNAP edge
    /// normals point outwards, but the trail head travels inwards.
    pub(super) fn emit_perimeter_outline_trails(
        &mut self,
        sites: &[FireSite],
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
        let radius = self
            .filler_template
            .as_ref()
            .and_then(|t| t.radii.first())
            .copied()
            .unwrap_or(OUTLINE_RADIUS);
        let diam_sq = (2.0 * radius).powi(2);
        let mut remaining = 400;
        let opacity = if is_ct {
            smoothstep(0.0, 0.7, life - age)
        } else {
            0.75 * smoothstep(0.0, 0.7, life - age)
        };
        if opacity <= 0.01 {
            return;
        }

        for (
            i,
            &FireSite {
                pos,
                strength,
                birth,
            },
        ) in sites.iter().enumerate()
        {
            let age = age - birth;
            let mut covered_mask = 0u32;
            for (j, &FireSite { pos: other, .. }) in sites.iter().enumerate() {
                if i == j {
                    continue;
                }
                // Source horizontal plane: dx = other.x - pos.x, dy_src = -(other.z - pos.z)
                let dx = other.x - pos.x;
                let dy = -(other.z - pos.z);
                // fire_edge is the perimeter of horizontal discs, projected
                // onto terrain afterwards. Overlapping stair treads should
                // not generate a second border inside the footprint.
                let dist_sq = if is_ct && (pos.y - other.y).abs() < radius {
                    dx * dx + dy * dy
                } else {
                    pos.distance_squared(other)
                };
                if dist_sq > diam_sq {
                    continue;
                }
                if dist_sq < 1e-4 {
                    if j < i {
                        covered_mask = u32::MAX;
                        break;
                    }
                    continue;
                }
                for s in 0..OUTLINE_SECTORS {
                    let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                    let sx = radius * heading.cos();
                    let sy = radius * heading.sin();
                    if 2.0 * (dx * sx + dy * sy) >= dist_sq {
                        covered_mask |= 1u32 << s;
                    }
                }
            }

            for s in 0..OUTLINE_SECTORS {
                if (covered_mask & (1u32 << s)) != 0 {
                    continue;
                }
                let heading = s as f32 * (std::f32::consts::TAU / OUTLINE_SECTORS as f32);
                // Source heading h -> world offset (+cos(h), 0, -sin(h))
                let normal = Vec3::new(heading.cos(), 0.0, -heading.sin());
                let raw_rim = pos + normal * radius;
                let rim_pos = if let Some(world) = bvh {
                    // The perimeter trace starts at the edge snapshot, unlike
                    // the filler trace which first offsets the particle by 40.
                    // Searching above the rim creates a second row upstairs.
                    let (lift, drop) = if is_ct { (0.0, 120.0) } else { (40.0, 80.0) };
                    let Some(hit) = world.ground_below(raw_rim, lift, drop) else {
                        continue;
                    };
                    let rim = hit.point + Vec3::Y * 2.0;
                    // Reject points reaching another room through a wall.
                    let lift = Vec3::Y * 12.0;
                    if world.segment_cast(pos + lift, rim + lift).is_some() {
                        continue;
                    }
                    rim
                } else {
                    raw_rim
                };
                let seed = flame_seed(rim_pos, fire_id, s as u32);
                let reach = radius;

                // Two overlapping rising trails per second per rim anchor (matching `molotovTrails`).
                let latest = (age.min(life * 0.9 - birth) * 2.0 + seed).floor() as i32;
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
                    let u = rng.next();
                    // PF_BIAS_TYPE_EXPONENTIAL with bias -0.052632 is a
                    // square. Only the parent uses CP6 to remap its lifetime.
                    let lifetime = lerp(0.5, 1.5, if is_ct { u * u } else { u });
                    let t = elapsed / lifetime;
                    if t >= 1.0 {
                        continue;
                    }
                    let seq_idx = ((rng.next() * seqs.len() as f32) as usize).min(seqs.len() - 1);
                    let radius = lerp(20.0, 30.0, rng.next())
                        * lerp(0.5, 1.0, t / (1.0 + (1.0 / 0.85 - 2.0) * (1.0 - t)));
                    let drift = fire_movement(elapsed, 60.0, 0.0, trail_damping).min(reach);
                    // The child inherits a horizontal snapshot normal. It does
                    // not climb back to the parent's floor as it travels. A
                    // stair riser can therefore hide the head of the trail.
                    let mut rise = fire_movement(elapsed, 0.0, 20.0, trail_damping);
                    if !is_ct {
                        rise += (pos.y - rim_pos.y) * (drift / reach);
                    }
                    let horizontal = 5.0 + drift + 0.1 * elapsed / FIRE_MOTION_STEP;
                    let distance = horizontal.hypot(rise).max(1.0);
                    let length = distance * lerp(0.75, 1.2, rng.next());
                    // RenderTrails limits radius to half the actual length.
                    // A minimum length opens a full card on the first frame.
                    let (length, radius) = if is_ct {
                        (length.min(80.0), radius)
                    } else {
                        ((1.18 * length).clamp(18.0, 80.0), 1.18 * radius)
                    };
                    let width = radius.min(length * 0.5);
                    let fade_in = smoothstep(0.0, lerp(0.05, 0.10, rng.next()), t);
                    let fade_duration = lerp(0.80, 0.90, rng.next());
                    let fade_out = 1.0 - smoothstep(1.0 - fade_duration, 1.0, t);
                    let alpha = fade_in * fade_out * opacity * strength;
                    if alpha <= 0.005 {
                        continue;
                    }
                    let warming = smoothstep(0.6, 1.0, t);
                    let color = if is_ct {
                        let tint = smoothstep(0.0, 0.1, t);
                        [tint, tint, tint, alpha]
                    } else {
                        [1.0, 1.0 - 0.74 * warming, 1.0 - warming, alpha]
                    };
                    // The previous point stays on the rim. In the incendiary
                    // trail renderer the origin is the moving head, so moving
                    // only the length would send the ribbon below the stairs.
                    let (anchor, lift) = if is_ct {
                        (
                            rim_pos - normal * drift + Vec3::Y * rise,
                            (rise / distance).clamp(-0.9, 0.9),
                        )
                    } else {
                        (rim_pos + Vec3::Y * 2.0, (rise / distance).clamp(0.45, 0.88))
                    };
                    let progress = if is_ct {
                        fire_curve(INCENDIARY_OUTLINE_FRAMES, t)
                    } else {
                        t
                    };
                    let frame = seqs[seq_idx].sample(progress);
                    self.particles.push(FireParticle {
                        pos_world: anchor,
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
                    remaining -= 1;
                    if remaining == 0 {
                        return;
                    }
                }
            }
        }
    }
}
