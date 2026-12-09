//! Deterministic Verlet / PBD ragdoll trajectory baking and scrubbing.

use super::constraints::{
    apply_friction, collide_node, constrain_distance, constrain_hinges, dist_nodes, separate_corpse,
};
use super::{
    BASE_DT, CORPSE_OVERLAP_BUFFER_SECONDS, CORPSE_SEPARATE_AFTER_SECONDS, FALLBACK_LIMB_SPREAD,
    FALLBACK_TORSO_SPREAD, GRAVITY, GROUNDED_FOOT_TOLERANCE, HEAD_CLEARANCE, HINGE_ITERATIONS,
    IMPACT_ITERATION_STEP_THRESHOLD, IMPACT_ITERATIONS, IMPACT_STEPS, LEG_SPREAD,
    LEVEL_FLOOR_TOLERANCE, LINEAR_DAMPING, NATIVE_LIMB_SPREAD, NATIVE_TORSO_SPREAD,
    OPPOSED_VELOCITY_DAMP, PHASE_SNAP_EPS, RADII, RAGDOLL_HZ, RAGDOLL_NODE_COUNT, RAGDOLL_SECONDS,
    RAGDOLL_STEPS, RELAX_DURATION_SECONDS, RELAX_START_SECONDS, REST_ITERATIONS, RagdollClock,
    RagdollHitZone, RagdollRig, RagdollSurfaceQuery, SLEEP_MAX_SLIDE_PER_STEP,
    SLEEP_MIN_AGE_SECONDS, SLEEP_REQUIRED_QUIET_FRAMES, SOLVER_ITERATIONS,
    SUPPORT_EDGE_STEP_TOLERANCE, SUPPORT_STEP_HEIGHT, TIP_FACTOR, TORSO_CLEARANCE, node,
    ragdoll_impact,
};
/// Static resting corpse obstacle used to prevent overlapping piles of dead players.
#[derive(Debug, Clone)]
pub struct SettledCorpse {
    pub points: [[f64; 3]; RAGDOLL_NODE_COUNT],
    pub active_after: f64,
}

/// Input parameters for baking one player death into a [`RagdollTrajectory`].
pub struct RagdollLaunch<'a> {
    /// World-space Source Z-up positions of the 16 ragdoll joints at the moment of death.
    pub positions: [[f32; 3]; RAGDOLL_NODE_COUNT],
    pub yaw_deg: f32,
    pub velocity: [f32; 3],
    /// Recorded CS2 force for native impacts, otherwise a synthesized velocity impulse.
    pub impulse: [f32; 3],
    pub native_impact: bool,
    pub hit_zone: RagdollHitZone,
    /// Optional explicit bone index in the skeleton receiving the primary impulse.
    pub force_bone: Option<usize>,
    pub impact_position: Option<[f32; 3]>,
    pub ground_z: f32,
    pub surface: Option<&'a dyn RagdollSurfaceQuery>,
    pub clock: Option<RagdollClock>,
    pub settled_corpses: &'a [SettledCorpse],
}

impl std::fmt::Debug for RagdollLaunch<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RagdollLaunch")
            .field("yaw_deg", &self.yaw_deg)
            .field("velocity", &self.velocity)
            .field("impulse", &self.impulse)
            .field("hit_zone", &self.hit_zone)
            .field("ground_z", &self.ground_z)
            .finish_non_exhaustive()
    }
}

/// Pre-baked deterministic ragdoll trajectory supporting O(1) scrubbing in any direction.
#[derive(Debug, Clone)]
pub struct RagdollTrajectory {
    /// Flattened `(baked_steps + 1) * 16` node positions relative to `origin`.
    pub keyframes: Vec<[[f32; 3]; RAGDOLL_NODE_COUNT]>,
    /// Launch pelvis XY and launch floor Z in Source coordinates.
    pub origin: [f32; 3],
    /// Flags steps where a node crossed a support height discontinuity (disables sub-frame lerp).
    pub support_edges: Vec<u8>,
    /// Time in seconds when the ragdoll settled to sleep.
    pub settled_at: f32,
}

impl RagdollTrajectory {
    /// Samples the 16 world-space node positions (Source Z-up) at `seconds` since death.
    #[must_use]
    pub fn sample(&self, seconds: f32) -> [[f32; 3]; RAGDOLL_NODE_COUNT] {
        let age = f64::from(seconds * RAGDOLL_HZ).clamp(0.0, RAGDOLL_STEPS as f64);
        let phase = age + age.min(IMPACT_STEPS as f64);
        let boundary = phase.round();
        let frame = if (phase - boundary).abs() < PHASE_SNAP_EPS {
            boundary
        } else {
            phase
        };
        let max_frame = self.keyframes.len().saturating_sub(1);
        let start = (frame.floor() as usize).min(max_frame);
        let end = (start + 1).min(max_frame);
        let mix = if self.support_edges.get(start).copied().unwrap_or(0) == 1 {
            0.0
        } else {
            (frame - start as f64) as f32
        };

        let ka = &self.keyframes[start];
        let kb = &self.keyframes[end];
        std::array::from_fn(|i| {
            [
                self.origin[0] + ka[i][0] + (kb[i][0] - ka[i][0]) * mix,
                self.origin[1] + ka[i][1] + (kb[i][1] - ka[i][1]) * mix,
                self.origin[2] + ka[i][2] + (kb[i][2] - ka[i][2]) * mix,
            ]
        })
    }

    /// Returns a [`SettledCorpse`] obstacle snapshot from the final settled frame.
    #[must_use]
    pub fn as_settled_corpse(&self, launch_delay_sec: f64) -> SettledCorpse {
        let sampled = self.sample(RAGDOLL_SECONDS);
        let points = std::array::from_fn(|i| {
            [
                f64::from(sampled[i][0]),
                f64::from(sampled[i][1]),
                f64::from(sampled[i][2]),
            ]
        });
        let active_after = (f64::from(self.settled_at) - launch_delay_sec)
            .min(f64::from(RAGDOLL_SECONDS) - CORPSE_OVERLAP_BUFFER_SECONDS);
        SettledCorpse {
            points,
            active_after,
        }
    }
}

fn baked_step_time(step: usize) -> f64 {
    if step <= IMPACT_STEPS * 2 {
        step as f64 * 0.5
    } else {
        (step - IMPACT_STEPS) as f64
    }
}

/// Simulates and bakes a 16-node humanoid ragdoll trajectory deterministically.
#[must_use]
pub fn simulate_ragdoll(rig: &RagdollRig, launch: &RagdollLaunch<'_>) -> RagdollTrajectory {
    let mut p: [[f64; 3]; RAGDOLL_NODE_COUNT] = std::array::from_fn(|i| {
        [
            f64::from(launch.positions[i][0]),
            f64::from(launch.positions[i][1]),
            f64::from(launch.positions[i][2]),
        ]
    });
    let mut previous = p;
    let mut contact = [[0.0f64; 3]; RAGDOLL_NODE_COUNT];
    let mut normal = [[0.0f64; 3]; RAGDOLL_NODE_COUNT];
    let mut floors = [f64::from(launch.ground_z); RAGDOLL_NODE_COUNT];
    let feet = p[node::ANKLE_L][2].min(p[node::ANKLE_R][2]);
    let launch_floor_probe = f64::from(launch.ground_z).max(feet);
    let mut floor_anchors = [launch_floor_probe; RAGDOLL_NODE_COUNT];
    let pelvis_z = p[node::PELVIS][2];
    let origin = [
        launch.positions[node::PELVIS][0],
        launch.positions[node::PELVIS][1],
        launch.ground_z,
    ];
    let baked_steps = RAGDOLL_STEPS + IMPACT_STEPS;
    let mut keyframes = vec![[[0.0f32; 3]; RAGDOLL_NODE_COUNT]; baked_steps + 1];
    let mut support_edges = vec![0u8; baked_steps];

    let mut tick = launch.clock.map(|c| c.start_tick);
    let mut previous_floors = launch.surface.map(|_| floors);

    let struck_idx = launch
        .force_bone
        .and_then(|fb| rig.nodes.iter().position(|n| n.bone == fb));
    let impact_node = struck_idx.unwrap_or(match launch.hit_zone {
        RagdollHitZone::Head => node::HEAD,
        RagdollHitZone::Stomach => node::PELVIS,
        RagdollHitZone::Chest => node::CHEST,
    });

    // Lift frame 0 slightly if any contact sphere penetrates the floor plane at launch.
    let mut lift = 0.0f64;
    for i in 0..RAGDOLL_NODE_COUNT {
        if let Some(surface) = launch.surface {
            let probe_z = p[i][2].min(launch_floor_probe + SUPPORT_STEP_HEIGHT);
            let h = surface.sample_ground(p[i][0] as f32, p[i][1] as f32, probe_z as f32, tick);
            floors[i] = h.map_or(f64::NEG_INFINITY, f64::from);
            if let Some(hv) = h {
                floor_anchors[i] = f64::from(hv);
            }
        }
        lift = lift.max(floors[i] + RADII[i] - p[i][2]);
    }
    for pos in &mut p {
        pos[2] += lift;
    }

    let yaw = f64::from(launch.yaw_deg).to_radians();
    let (iy, ix) = yaw.sin_cos();
    let imp = if launch.native_impact {
        ragdoll_impact(launch.impulse, false, 0.0)
    } else {
        launch.impulse
    }
    .map(f64::from);
    let vel = [
        f64::from(launch.velocity[0]),
        f64::from(launch.velocity[1]),
        f64::from(launch.velocity[2]),
    ];
    let horiz_force = imp[0].hypot(imp[1]);
    let (fx, fy) = if horiz_force > 0.0 {
        (imp[0] / horiz_force, imp[1] / horiz_force)
    } else {
        (0.0, 0.0)
    };
    let opposed =
        if launch.native_impact && feet <= f64::from(launch.ground_z) + GROUNDED_FOOT_TOLERANCE {
            (vel[0] * fx + vel[1] * fy).min(0.0) * OPPOSED_VELOCITY_DAMP
        } else {
            0.0
        };

    let impact_center = glam::DVec3::from_array(p[impact_node]);
    let spin = launch.impact_position.map_or(glam::DVec3::ZERO, |point| {
        // Approximate the extra rotation from an impact offset from the receiving joint.
        (glam::Vec3::from_array(point).as_dvec3() - impact_center)
            .clamp_length_max(24.0)
            .cross(glam::DVec3::from_array(imp))
            / 576.0
    });
    for (i, point) in p.iter().enumerate() {
        let tangential = spin
            .cross(glam::DVec3::from_array(*point) - impact_center)
            .clamp_length_max(35.0)
            .to_array();
        let is_torso = matches!(i, node::CHEST | node::PELVIS | node::NECK);
        let spread = if i == impact_node {
            1.0
        } else if launch.native_impact {
            if is_torso {
                NATIVE_TORSO_SPREAD
            } else {
                NATIVE_LIMB_SPREAD
            }
        } else if is_torso {
            FALLBACK_TORSO_SPREAD
        } else {
            FALLBACK_LIMB_SPREAD
        };
        let tip = (p[i][2] - pelvis_z) * TIP_FACTOR;
        let half_dt = BASE_DT * 0.5;
        previous[i][0] = p[i][0]
            - (vel[0] - opposed * fx + spread * imp[0] - tip * ix + tangential[0]) * half_dt;
        previous[i][1] = p[i][1]
            - (vel[1] - opposed * fy + spread * imp[1] - tip * iy + tangential[1]) * half_dt;
        previous[i][2] = p[i][2] - (vel[2] + spread * imp[2] + tangential[2]) * half_dt;
    }
    for i in 0..RAGDOLL_NODE_COUNT {
        collide_node(
            &mut p,
            &mut contact,
            &mut normal,
            launch.surface,
            &mut floors,
            &mut floor_anchors,
            true,
            false,
            i,
            tick,
        );
    }

    let mut quiet = 0usize;
    let mut settled_at = RAGDOLL_SECONDS;
    let mut last_step = baked_steps;

    for step in 0..=baked_steps {
        let age = baked_step_time(step) * BASE_DT;
        if let Some(clock) = launch.clock {
            tick = Some(clock.start_tick + age * clock.tick_rate);
        }

        if step != 0 {
            let impact_phase = step <= IMPACT_STEPS * 2;
            let dt = if impact_phase { BASE_DT * 0.5 } else { BASE_DT };
            let step_scale = if step == IMPACT_STEPS * 2 + 1 {
                2.0
            } else {
                1.0
            };
            let damping = if impact_phase {
                LINEAR_DAMPING.sqrt()
            } else {
                LINEAR_DAMPING
            } * step_scale;
            let iterations = if step <= IMPACT_ITERATION_STEP_THRESHOLD {
                IMPACT_ITERATIONS
            } else {
                SOLVER_ITERATIONS
            };
            let relax = ((age - RELAX_START_SECONDS) / RELAX_DURATION_SECONDS).clamp(0.0, 1.0);

            let pelvis_floor = floors[node::PELVIS];
            let grounded_torso = p[node::PELVIS][2] <= pelvis_floor + TORSO_CLEARANCE
                && p[node::CHEST][2] <= floors[node::CHEST] + TORSO_CLEARANCE
                && p[node::HEAD][2] <= floors[node::HEAD] + HEAD_CLEARANCE
                && floors
                    .iter()
                    .all(|&f| (f - pelvis_floor).abs() < LEVEL_FLOOR_TOLERANCE);

            contact = [[0.0; 3]; RAGDOLL_NODE_COUNT];
            normal = [[0.0; 3]; RAGDOLL_NODE_COUNT];

            // Verlet integration step.
            for i in 0..RAGDOLL_NODE_COUNT {
                let cur = p[i];
                p[i][0] = cur[0] + (cur[0] - previous[i][0]) * damping;
                p[i][1] = cur[1] + (cur[1] - previous[i][1]) * damping;
                p[i][2] = cur[2] + (cur[2] - previous[i][2]) * damping - GRAVITY * dt * dt;
                previous[i] = cur;
            }

            // PBD constraint projection loop.
            for iter in 0..iterations {
                if iter < HINGE_ITERATIONS {
                    constrain_hinges(&mut p);
                    if relax > 0.0 {
                        for limit in &rig.resting_limits {
                            constrain_distance(&mut p, &normal, *limit, relax);
                        }
                    }
                    for limit in &rig.limb_limits {
                        constrain_distance(&mut p, &normal, *limit, 1.0);
                    }
                }
                if grounded_torso {
                    let excess = dist_nodes(&p, node::ANKLE_L, node::ANKLE_R) - LEG_SPREAD.max;
                    if excess > 0.0 {
                        constrain_distance(
                            &mut p,
                            &normal,
                            LEG_SPREAD,
                            (LEG_SPREAD.weight / excess).min(1.0),
                        );
                    }
                }
                for link in &rig.distances {
                    constrain_distance(&mut p, &normal, *link, 1.0);
                }
                if age >= CORPSE_SEPARATE_AFTER_SECONDS {
                    for body in launch.settled_corpses {
                        if age >= body.active_after {
                            separate_corpse(&mut p, &mut previous, body, -ix, -iy);
                        }
                    }
                }
                let is_last = iter == iterations - 1;
                for i in 0..RAGDOLL_NODE_COUNT {
                    collide_node(
                        &mut p,
                        &mut contact,
                        &mut normal,
                        launch.surface,
                        &mut floors,
                        &mut floor_anchors,
                        iter == 0 || is_last,
                        is_last,
                        i,
                        tick,
                    );
                }
            }

            for i in 0..RAGDOLL_NODE_COUNT {
                apply_friction(&p, &mut previous, &contact, i);
            }
        }

        for i in 0..RAGDOLL_NODE_COUNT {
            keyframes[step][i] = [
                (p[i][0] - f64::from(origin[0])) as f32,
                (p[i][1] - f64::from(origin[1])) as f32,
                (p[i][2] - f64::from(origin[2])) as f32,
            ];
        }

        if let Some(prev_floors) = previous_floors.as_mut() {
            if step > 0 {
                for j in 0..RAGDOLL_NODE_COUNT {
                    let before = prev_floors[j];
                    let after = floors[j];
                    if (before - after).abs() <= SUPPORT_EDGE_STEP_TOLERANCE {
                        continue;
                    }
                    let prev_z = f64::from(origin[2] + keyframes[step - 1][j][2]);
                    if prev_z.min(p[j][2])
                        < before.max(after) + RADII[j] - SUPPORT_EDGE_STEP_TOLERANCE
                    {
                        support_edges[step - 1] = 1;
                        break;
                    }
                }
            }
            *prev_floors = floors;
        }

        if age < SLEEP_MIN_AGE_SECONDS
            || contact[node::PELVIS][2] <= 0.0
            || contact[node::HEAD][2] <= 0.0
        {
            quiet = 0;
            continue;
        }
        let mut max_slide = 0.0f64;
        for i in 0..RAGDOLL_NODE_COUNT {
            for axis in 0..3 {
                max_slide = max_slide.max((p[i][axis] - previous[i][axis]).abs());
            }
        }
        quiet = if max_slide < SLEEP_MAX_SLIDE_PER_STEP {
            quiet + 1
        } else {
            0
        };
        if quiet < SLEEP_REQUIRED_QUIET_FRAMES
            || launch
                .settled_corpses
                .iter()
                .any(|body| age < body.active_after)
        {
            continue;
        }
        settled_at = age as f32;
        last_step = step;
        break;
    }

    // Final resting link polish against converged contacts.
    let pelvis_floor = floors[node::PELVIS];
    let level = floors
        .iter()
        .all(|&f| (f - pelvis_floor).abs() < LEVEL_FLOOR_TOLERANCE);
    for iter in 0..REST_ITERATIONS {
        if iter < REST_ITERATIONS / 2 {
            for limit in &rig.resting_limits {
                constrain_distance(&mut p, &normal, *limit, 1.0);
            }
            if level {
                constrain_distance(&mut p, &normal, LEG_SPREAD, 1.0);
            }
        }
        for link in &rig.distances {
            constrain_distance(&mut p, &normal, *link, 1.0);
        }
        let is_last = iter == REST_ITERATIONS - 1;
        for i in 0..RAGDOLL_NODE_COUNT {
            collide_node(
                &mut p,
                &mut contact,
                &mut normal,
                launch.surface,
                &mut floors,
                &mut floor_anchors,
                is_last,
                is_last,
                i,
                tick,
            );
        }
    }

    for i in 0..RAGDOLL_NODE_COUNT {
        keyframes[last_step][i] = [
            (p[i][0] - f64::from(origin[0])) as f32,
            (p[i][1] - f64::from(origin[1])) as f32,
            (p[i][2] - f64::from(origin[2])) as f32,
        ];
    }
    let final_frame = keyframes[last_step];
    for frame in &mut keyframes[(last_step + 1)..] {
        *frame = final_frame;
    }

    RagdollTrajectory {
        keyframes,
        origin,
        support_edges,
        settled_at,
    }
}
