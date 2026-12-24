//! Baked rigid-body transforms and static obstacles for later deaths.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use glam::{Quat, Vec3};
use rapier3d::prelude::{Pose, Rotation, SharedShape, Vector};

use super::{RAGDOLL_HZ, RAGDOLL_NODE_COUNT, RAGDOLL_SECONDS};

pub(super) const IMPACT_STEPS: usize = 18;
const INTERVAL_STEPS: usize = (RAGDOLL_HZ * RAGDOLL_SECONDS) as usize;
pub(super) const FRAME_STEPS: usize = INTERVAL_STEPS + IMPACT_STEPS / 2;
pub(super) const MAX_FRAME_STEPS: usize = FRAME_STEPS + INTERVAL_STEPS;

pub(super) fn step_time(step: usize) -> f32 {
    (step as f32 - step.min(IMPACT_STEPS) as f32 * 0.5) / RAGDOLL_HZ
}

/// A rigid body's Source-space bone pose.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RagdollBodyPose {
    pub position: Vec3,
    pub rotation: Quat,
}

impl RagdollBodyPose {
    pub(super) fn from_rapier(pose: Pose) -> Self {
        Self {
            position: Vec3::from_array(pose.translation.to_array()),
            rotation: Quat::from_array(pose.rotation.to_array()),
        }
    }

    pub(super) fn rapier_pose(self) -> Pose {
        Pose::from_parts(
            Vector::from_array(self.position.to_array()),
            Rotation::from_array(self.rotation.to_array()),
        )
    }
}

type Frame = Vec<RagdollBodyPose>;

#[derive(Debug)]
struct Prefix {
    frames: Vec<Frame>,
    finished: bool,
    failed: bool,
}

/// One writer publishes whole steps. A distant seek or a later death waiting on
/// the tail must never hold a lock that prevents sampling an earlier frame.
#[derive(Debug)]
pub(super) struct Frames {
    prefix: Mutex<Prefix>,
    advanced: Condvar,
}

impl Frames {
    pub(super) fn new(launch: Frame) -> Arc<Self> {
        let mut frames = Vec::with_capacity(FRAME_STEPS + 1);
        frames.push(launch);
        Arc::new(Self {
            prefix: Mutex::new(Prefix {
                frames,
                finished: false,
                failed: false,
            }),
            advanced: Condvar::new(),
        })
    }

    pub(super) fn publish(&self, frame: Frame) {
        self.prefix.lock().unwrap().frames.push(frame);
        self.advanced.notify_all();
    }

    pub(super) fn finish(&self, failed: bool) {
        let mut prefix = self.prefix.lock().unwrap();
        prefix.finished = true;
        prefix.failed = failed;
        self.advanced.notify_all();
    }

    fn through(&self, step: usize) -> MutexGuard<'_, Prefix> {
        let prefix = self
            .advanced
            .wait_while(self.prefix.lock().unwrap(), |p| {
                !p.finished && p.frames.len() <= step
            })
            .unwrap();
        if prefix.failed {
            drop(prefix);
            panic!("ragdoll worker failed");
        }
        prefix
    }
}

/// Static colliders are resolved by the next solver, never by the presentation thread.
#[derive(Debug, Clone)]
pub struct SettledCorpse {
    frames: Arc<Frames>,
    shapes: Vec<SharedShape>,
    pub(super) launch_delay_sec: f64,
}

impl SettledCorpse {
    pub(super) fn active_after(&self) -> f64 {
        let prefix = self.frames.through(MAX_FRAME_STEPS);
        f64::from(step_time(prefix.frames.len() - 1)) - self.launch_delay_sec
    }

    pub(super) fn for_each_collider(&self, mut insert: impl FnMut(Pose, SharedShape)) {
        let prefix = self.frames.through(MAX_FRAME_STEPS);
        for (pose, shape) in prefix.frames.last().unwrap().iter().zip(&self.shapes) {
            insert(pose.rapier_pose(), shape.clone());
        }
    }
}

/// Rigid-body frames indexed directly by time at 120 Hz during impact and 60 Hz afterward.
#[derive(Debug, Clone)]
pub struct RagdollTrajectory {
    pub(super) frames: Arc<Frames>,
    pub(super) body_by_bone: Vec<Option<usize>>,
    pub(super) shapes: Vec<SharedShape>,
    pub(super) canonical: [Option<(usize, Vec3)>; RAGDOLL_NODE_COUNT],
    pub(super) canonical_launch: [[f32; 3]; RAGDOLL_NODE_COUNT],
}

impl RagdollTrajectory {
    #[must_use]
    pub fn settled_at(&self) -> f32 {
        step_time(self.frames.through(MAX_FRAME_STEPS).frames.len() - 1)
    }

    #[cfg(test)]
    pub(super) fn frames(&self) -> Vec<Frame> {
        self.frames.through(MAX_FRAME_STEPS).frames.clone()
    }

    fn with_pair<T>(&self, seconds: f32, sample: impl FnOnce(&Frame, &Frame, f32) -> T) -> T {
        let time = seconds.max(0.0) * RAGDOLL_HZ;
        let index = time + time.min(IMPACT_STEPS as f32 * 0.5);
        let prefix = self.frames.through(index.ceil() as usize);
        let last = prefix.frames.len() - 1;
        let start = (index as usize).min(last);
        let end = (start + 1).min(last);
        sample(
            &prefix.frames[start],
            &prefix.frames[end],
            if start == end { 0.0 } else { index.fract() },
        )
    }

    /// Samples a body by kit skeleton bone index.
    #[must_use]
    pub fn sample_bone(&self, seconds: f32, bone: usize) -> Option<RagdollBodyPose> {
        let body = self.body_by_bone.get(bone).copied().flatten()?;
        Some(self.with_pair(seconds, |a, b, t| interpolate(a[body], b[body], t)))
    }

    /// Writes all driven bones for one playback time using a single frame lookup.
    pub(super) fn sample_into(
        &self,
        seconds: f32,
        mut set_bone: impl FnMut(usize, RagdollBodyPose),
    ) {
        self.with_pair(seconds, |a, b, t| {
            for (bone, &body) in self.body_by_bone.iter().enumerate() {
                if let Some(body) = body {
                    set_bone(bone, interpolate(a[body], b[body], t));
                }
            }
        });
    }

    /// Samples one of the canonical Source-space bone positions by its humanoid slot.
    #[must_use]
    pub fn sample_node(&self, seconds: f32, slot: usize) -> [f32; 3] {
        self.canonical[slot].map_or(self.canonical_launch[slot], |(body, local)| {
            let pose = self.with_pair(seconds, |a, b, t| interpolate(a[body], b[body], t));
            (pose.position + pose.rotation * local).to_array()
        })
    }

    /// Samples all canonical humanoid bone positions (Source Z-up).
    #[must_use]
    pub fn sample(&self, seconds: f32) -> [[f32; 3]; RAGDOLL_NODE_COUNT] {
        std::array::from_fn(|slot| self.sample_node(seconds, slot))
    }

    /// Makes the final body shapes available to later ragdolls as static colliders.
    #[must_use]
    pub fn as_settled_corpse(&self, launch_delay_sec: f64) -> SettledCorpse {
        SettledCorpse {
            frames: Arc::clone(&self.frames),
            shapes: self.shapes.clone(),
            launch_delay_sec,
        }
    }
}

fn interpolate(a: RagdollBodyPose, b: RagdollBodyPose, t: f32) -> RagdollBodyPose {
    if t == 0.0 {
        return a;
    }
    RagdollBodyPose {
        position: a.position.lerp(b.position, t),
        rotation: a.rotation.slerp(b.rotation, t),
    }
}
