//! Tick-clocked first-person viewmodel animation state machine.

use crate::animation_rig::{is_bolt_action_weapon, is_grenade_weapon, is_knife_weapon};

/// Demo-tick clock for the first-person viewmodel. Once the snapshot tick advances, time is
/// `tick / tick_rate` plus a constant offset fixed at the hand-off from the wall clock, so ages
/// are exactly `(tick - start_tick) / tick_rate`: frozen while paused, rewound by backward seeks.
/// The wall clock (`elapsed_sec`) is used only while the tick is static or unavailable.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewmodelClock {
    last_tick: Option<f64>,
    tick_live: bool,
    offset_sec: f64,
}

impl ViewmodelClock {
    pub(super) fn now_sec(&mut self, tick: f64, tick_rate: f64, elapsed_sec: f32) -> f64 {
        let wall = f64::from(elapsed_sec);
        if !(tick.is_finite() && tick >= 0.0 && tick_rate.is_finite() && tick_rate > 0.0) {
            *self = Self::default();
            return wall;
        }
        let tick_sec = tick / tick_rate;
        if !self.tick_live {
            if self.last_tick.is_some_and(|t| (t - tick).abs() > 1e-6) {
                self.tick_live = true;
                self.offset_sec = wall - tick_sec;
            } else {
                self.last_tick = Some(tick);
                return wall;
            }
        }
        self.last_tick = Some(tick);
        tick_sec + self.offset_sec
    }
}

/// Weapon family deciding which viewmodel branch a fire edge plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewmodelWeaponFamily {
    Gun,
    BoltAction,
    Knife,
    Grenade,
}

impl ViewmodelWeaponFamily {
    const fn of(item: Option<u16>) -> Self {
        if is_knife_weapon(item) {
            Self::Knife
        } else if is_grenade_weapon(item) {
            Self::Grenade
        } else if is_bolt_action_weapon(item) {
            Self::BoltAction
        } else {
            Self::Gun
        }
    }
}

/// Per-frame POV inputs for [`ViewmodelActionState::advance`].
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewmodelActionInput {
    pub(super) item: Option<u16>,
    pub(super) alive: bool,
    pub(super) firing: bool,
    pub(super) reloading: bool,
    pub(super) pin_pulled: bool,
    pub(super) ammo: Option<u32>,
    pub(super) round: Option<u32>,
    pub(super) position: [f32; 3],
    pub(super) now_sec: f64,
}

/// Per-viewport first-person viewmodel action state machine (port of the web
/// `viewmodelMotionAt` / `prepareViewmodelActions` scheduling). Plays `draw` on weapon switch,
/// respawn, round change, teleport and backward seek; `reload`/`reload_empty` on reload edges;
/// `shoot`/`shoot_empty` (guns, bolt-action without mid-cycle retrigger), `light_miss` (knives),
/// `pullpin` -> `throw_overhand` (grenades) on fire/pin edges; then loops `idle`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewmodelActionState {
    initialized: bool,
    item: Option<u16>,
    branch: &'static str,
    start_sec: f64,
    last_sec: f64,
    was_firing: bool,
    was_reloading: bool,
    was_pin_pulled: bool,
    was_alive: bool,
    round: Option<u32>,
    position: [f32; 3],
}

impl ViewmodelActionState {
    /// Fallback one-shot length when the weapon has no clip for the branch.
    const FALLBACK_ACTION_SEC: f32 = 0.6;
    /// Backward time steps larger than this are treated as a seek.
    const SEEK_BACK_TOLERANCE_SEC: f64 = 0.05;
    /// Per-frame displacement (Source units) treated as a teleport/respawn.
    const TELEPORT_DISTANCE: f32 = 256.0;

    /// First candidate branch the weapon actually has a clip for, else the last candidate.
    fn pick(
        clip_duration: &impl Fn(&str) -> Option<f32>,
        candidates: &[&'static str],
    ) -> &'static str {
        candidates
            .iter()
            .copied()
            .find(|b| clip_duration(b).is_some())
            .unwrap_or(candidates[candidates.len() - 1])
    }

    fn start(&mut self, branch: &'static str, now: f64) {
        self.branch = branch;
        self.start_sec = now;
    }

    pub(super) fn advance(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: impl Fn(&str) -> Option<f32>,
    ) -> (&'static str, f32) {
        let now = input.now_sec;
        let d = [
            input.position[0] - self.position[0],
            input.position[1] - self.position[1],
            input.position[2] - self.position[2],
        ];
        let teleported =
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > Self::TELEPORT_DISTANCE;
        let redeploy = !self.initialized
            || self.item != input.item
            || now + Self::SEEK_BACK_TOLERANCE_SEC < self.last_sec
            || (input.alive && !self.was_alive)
            || (input.round.is_some() && self.round.is_some() && input.round != self.round)
            || teleported;
        if redeploy {
            *self = Self {
                initialized: true,
                item: input.item,
                branch: "draw",
                start_sec: now,
                last_sec: now,
                was_firing: input.firing,
                was_reloading: input.reloading,
                was_pin_pulled: input.pin_pulled,
                was_alive: input.alive,
                round: input.round,
                position: input.position,
            };
        } else {
            self.trigger(input, &clip_duration);
        }
        self.was_firing = input.firing;
        self.was_reloading = input.reloading;
        self.was_pin_pulled = input.pin_pulled;
        self.was_alive = input.alive;
        self.round = input.round;
        self.position = input.position;
        self.last_sec = now;

        let age = (now - self.start_sec).max(0.0) as f32;
        if self.branch != "idle" {
            let dur = clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);
            if age >= dur {
                if self.branch == "pullpin" && input.pin_pulled {
                    // Hold the cocked grenade on the last pullpin frame until release.
                    return ("pullpin", dur);
                }
                self.branch = "idle";
            }
        }
        if self.branch == "idle" {
            let idle_dur = f64::from(clip_duration("idle").unwrap_or(0.0));
            let idle_age = if idle_dur > 1e-3 {
                now.rem_euclid(idle_dur)
            } else {
                now.max(0.0)
            };
            return ("idle", idle_age as f32);
        }
        (self.branch, age)
    }

    /// Starts one-shot branches on reload / fire / pin edges.
    fn trigger(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) {
        let now = input.now_sec;
        let age = (now - self.start_sec) as f32;
        let finished = self.branch == "idle"
            || age >= clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);
        let fire_edge = input.firing && !self.was_firing;
        if input.reloading && !self.was_reloading {
            let branch = if input.ammo == Some(0) {
                Self::pick(clip_duration, &["reload_empty", "reload"])
            } else {
                "reload"
            };
            self.start(branch, now);
            return;
        }
        let reload_busy = self.branch.starts_with("reload") && !finished;
        match ViewmodelWeaponFamily::of(input.item) {
            ViewmodelWeaponFamily::Grenade => {
                let throwing = self.branch.starts_with("throw") && !finished;
                if input.pin_pulled && !self.was_pin_pulled {
                    self.start("pullpin", now);
                } else if !throwing
                    && ((!input.pin_pulled && self.was_pin_pulled) || fire_edge)
                {
                    self.start(
                        Self::pick(clip_duration, &["throw_overhand", "throw"]),
                        now,
                    );
                }
            }
            ViewmodelWeaponFamily::Knife => {
                if fire_edge || (input.firing && finished) {
                    self.start(
                        Self::pick(clip_duration, &["light_miss", "light_hit", "shoot"]),
                        now,
                    );
                }
            }
            family @ (ViewmodelWeaponFamily::Gun | ViewmodelWeaponFamily::BoltAction) => {
                let shooting = self.branch.starts_with("shoot");
                // Bolt-action shoot clips include the bolt cycle: never restart them mid-cycle.
                let bolt_blocked =
                    family == ViewmodelWeaponFamily::BoltAction && shooting && !finished;
                if input.firing
                    && !reload_busy
                    && !bolt_blocked
                    && (fire_edge || (shooting && finished))
                {
                    let branch = if input.ammo == Some(0) {
                        Self::pick(clip_duration, &["shoot_empty", "shoot"])
                    } else {
                        "shoot"
                    };
                    self.start(branch, now);
                }
            }
        }
    }
}
