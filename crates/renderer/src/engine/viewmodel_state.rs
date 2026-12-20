//! Tick-clocked first-person viewmodel animation state machine.

use crate::animation_rig::{is_bolt_action_weapon, is_grenade_weapon, is_knife_weapon};

/// Paused shots start on the demo clock, even on the first redraw after
/// loading a model. Only a scene without a replay uses the viewport clock.
pub(super) fn viewmodel_time(tick: f64, rate: f64, elapsed: f32) -> f64 {
    if tick.is_finite() && tick > 0.0 && rate.is_finite() && rate > 0.0 {
        tick / rate
    } else {
        f64::from(elapsed)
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

const fn is_staged_shotgun(item: Option<u16>) -> bool {
    matches!(item, Some(25 | 29 | 35))
}

fn is_idle_branch(branch: &str) -> bool {
    matches!(branch, "idle" | "idle_slide_back")
}

/// Match the first packet's normalized progress to the intro of the
/// installed clip. The three butterfly takes share a loop length but
/// have distinct intro lengths. One UNORM step covers rounding.
pub(super) fn inspect_take(
    step: u16,
    tick_rate: f64,
    intro_sec: impl Fn(&str) -> Option<f32>,
) -> Option<&'static str> {
    ["lookat01", "lookat02", "lookat03", "lookat"]
        .into_iter()
        .find(|&name| {
            intro_sec(name).is_some_and(|duration| {
                let expected = f64::from(u16::MAX) / (tick_rate * f64::from(duration));
                (expected - f64::from(step)).abs() <= 1.0
            })
        })
}

/// Per-frame POV inputs for [`ViewmodelActionState::advance`].
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewmodelActionInput {
    pub(super) item: Option<u16>,
    pub(super) weapon_entity: Option<u64>,
    pub(super) weapon_switch_tick: Option<f64>,
    pub(super) weapon_draw_alt: bool,
    pub(super) inspect: Option<(f64, &'static str)>,
    pub(super) alive: bool,
    pub(super) firing: bool,
    pub(super) secondary_fire: bool,
    pub(super) reloading: bool,
    pub(super) pin_pulled: bool,
    pub(super) pin_transition_tick: Option<f64>,
    pub(super) planting: bool,
    pub(super) silencer_on: Option<bool>,
    pub(super) throw_strength: Option<f32>,
    pub(super) needs_bolt_action: bool,
    pub(super) ammo: Option<u32>,
    pub(super) round: Option<u32>,
    pub(super) position: [f32; 3],
    pub(super) tick: f64,
    pub(super) tick_rate: f64,
    pub(super) shot: Option<crate::ReplayShot>,
    /// Latest `RenderCombatEvent::Fire` tick (`<= tick`) for the POV player, driving exact
    /// per-shot retriggering during full-auto sprays and direct timeline scrubs.
    pub(super) last_fire_tick: Option<f64>,
    pub(super) now_sec: f64,
}

/// Per-viewport first-person viewmodel action state machine aligned with CS2 `viewmodel_*.vnmgraph`.
/// Resumes a recorded draw even when starting or scrubbing into a weapon switch,
/// retriggers `shoot` / Dual Berettas alternation on every `Fire` event tick during full-auto
/// sprays, handles staged shotgun reloads, silencer attach/detach, grenade pullpin/charge/throw,
/// C4 plant, knife primary/secondary swings, and empty slide-back idle.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ViewmodelActionState {
    initialized: bool,
    item: Option<u16>,
    weapon_entity: Option<u64>,
    weapon_switch_tick: Option<f64>,
    branch: &'static str,
    start_sec: f64,
    last_sec: f64,
    last_fire_tick: Option<f64>,
    was_firing: bool,
    was_reloading: bool,
    was_pin_pulled: bool,
    was_planting: bool,
    was_alive: bool,
    was_silencer_on: Option<bool>,
    last_ammo: Option<u32>,
    dual_left: bool,
    round: Option<u32>,
    position: [f32; 3],
}

impl ViewmodelActionState {
    /// Fallback one-shot length when the weapon has no clip for the branch.
    const FALLBACK_ACTION_SEC: f32 = 0.6;
    // A single-frame seek can cross a fire edge.
    const SEEK_BACK_TOLERANCE_SEC: f64 = 1e-6;
    /// Per-frame displacement (Source units) treated as a teleport/respawn.
    pub(super) const TELEPORT_DISTANCE: f32 = 256.0;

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

    fn pick_idle(
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> &'static str {
        if input.ammo == Some(0) && clip_duration("idle_slide_back").is_some() {
            "idle_slide_back"
        } else {
            "idle"
        }
    }

    fn pick_charge(
        throw_strength: Option<f32>,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> &'static str {
        match throw_strength {
            Some(s) if s < 0.35 => Self::pick(clip_duration, &["throwcharge_low", "pullpin"]),
            Some(s) if s < 0.72 => Self::pick(clip_duration, &["throwcharge_mid", "pullpin"]),
            _ => Self::pick(clip_duration, &["throwcharge_high", "pullpin"]),
        }
    }

    fn pick_reload(
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> &'static str {
        if is_staged_shotgun(input.item) {
            return Self::pick(clip_duration, &["reload_start", "reload"]);
        }
        if input.silencer_on == Some(true) && clip_duration("reload_silent").is_some() {
            return "reload_silent";
        }
        if input.ammo == Some(0) {
            return Self::pick(clip_duration, &["reload_empty", "reload"]);
        }
        "reload"
    }

    fn pick_shoot(
        input: &ViewmodelActionInput,
        dual_left: bool,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> &'static str {
        match ViewmodelWeaponFamily::of(input.item) {
            ViewmodelWeaponFamily::Grenade => {
                if input.throw_strength.is_some_and(|s| s <= 0.33) {
                    Self::pick(
                        clip_duration,
                        &["throw_underhand", "throw_overhand", "throw"],
                    )
                } else {
                    Self::pick(
                        clip_duration,
                        &["throw_overhand", "throw_underhand", "throw"],
                    )
                }
            }
            ViewmodelWeaponFamily::Knife => {
                if input.secondary_fire {
                    Self::pick(
                        clip_duration,
                        &["heavy_miss", "heavy_hit", "light_miss", "shoot"],
                    )
                } else {
                    Self::pick(clip_duration, &["light_miss", "light_hit", "shoot"])
                }
            }
            ViewmodelWeaponFamily::Gun | ViewmodelWeaponFamily::BoltAction => {
                if input.item == Some(2) {
                    if input.ammo == Some(0) {
                        if dual_left {
                            Self::pick(clip_duration, &["shoot_leftlast", "shoot_left", "shoot"])
                        } else {
                            Self::pick(clip_duration, &["shoot_rightlast", "shoot_right", "shoot"])
                        }
                    } else if dual_left {
                        Self::pick(clip_duration, &["shoot_left", "shoot"])
                    } else {
                        Self::pick(clip_duration, &["shoot_right", "shoot"])
                    }
                } else if input.ammo == Some(0) {
                    Self::pick(clip_duration, &["shoot_empty", "shoot"])
                } else {
                    "shoot"
                }
            }
        }
    }

    fn start(&mut self, branch: &'static str, at_sec: f64) {
        self.branch = branch;
        self.start_sec = at_sec;
    }

    fn pick_draw(
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> &'static str {
        if input.weapon_draw_alt {
            Self::pick(clip_duration, &["draw2", "draw"])
        } else {
            "draw"
        }
    }

    pub(super) fn inspection_draw(
        input: &ViewmodelActionInput,
        clip_duration: impl Fn(&str) -> Option<f32>,
    ) -> Option<(&'static str, f32)> {
        let (inspect, _) = input.inspect?;
        let draw = input.weapon_switch_tick?;
        let branch = Self::pick_draw(input, &clip_duration);
        // Compare the two presentation clocks before narrowing to f32.
        // Subtracting rounded ages can toggle a draw event on later frames.
        let at = Self::action_age_sec(input, draw) - Self::action_age_sec(input, inspect);
        (inspect >= draw && at < f64::from(clip_duration(branch)?))
            .then_some((branch, at.max(0.0) as f32))
    }

    fn action_age_sec(input: &ViewmodelActionInput, event_tick: f64) -> f64 {
        let rate = if input.tick_rate.is_finite() && input.tick_rate > 0.0 {
            input.tick_rate
        } else {
            64.0
        };
        let age = ((input.tick - event_tick) / rate).max(0.0);
        // In a fixed-rate capture the client advances the action once
        // before presenting the first frame that contains the event. Recover
        // that interval from the shot clock even on a seek into a burst.
        match input.shot {
            // Observer warm-up runs one client frame per server tick
            // until the capture clock takes over at the first output.
            Some(shot) if event_tick < shot.start_tick as f64 => age + 1.0 / rate,
            Some(shot) if shot.fps > 0 => {
                let fps = f64::from(shot.fps);
                ((age * fps + 1e-7).floor() + 1.) / fps
            }
            _ => age,
        }
    }

    fn set_baseline(&mut self, input: &ViewmodelActionInput, branch: &'static str, start_sec: f64) {
        *self = Self {
            initialized: true,
            item: input.item,
            weapon_entity: input.weapon_entity,
            weapon_switch_tick: input.weapon_switch_tick,
            branch,
            start_sec,
            last_sec: input.now_sec,
            last_fire_tick: input.last_fire_tick,
            was_firing: input.firing,
            was_reloading: input.reloading,
            was_pin_pulled: input.pin_pulled,
            was_planting: input.planting,
            was_alive: input.alive,
            was_silencer_on: input.silencer_on,
            last_ammo: input.ammo,
            dual_left: false,
            round: input.round,
            position: input.position,
        };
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
        let teleported = self.initialized
            && (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > Self::TELEPORT_DISTANCE;
        let reset_to_live = !self.initialized
            || now + Self::SEEK_BACK_TOLERANCE_SEC < self.last_sec
            || (input.round.is_some() && self.round.is_some() && input.round != self.round)
            || teleported;
        let entity_switched = input.weapon_entity.is_some()
            && self.weapon_entity.is_some()
            && self.weapon_entity != input.weapon_entity;
        let redeploy = !reset_to_live
            && ((input.alive && !self.was_alive) || self.item != input.item || entity_switched);

        let new_draw = input.weapon_switch_tick.is_some()
            && self.weapon_switch_tick != input.weapon_switch_tick;
        if input.alive
            && let Some(at) = input.pin_transition_tick
            && at <= input.tick
            && is_grenade_weapon(input.item)
        {
            let branch = if input.pin_pulled {
                "pullpin"
            } else {
                Self::pick_shoot(input, false, &clip_duration)
            };
            self.set_baseline(input, branch, now - Self::action_age_sec(input, at));
        } else if input.alive
            && let Some((at, branch)) = input.inspect
            && at <= input.tick
            && input
                .weapon_switch_tick
                .is_none_or(|switched| at >= switched)
            && input.last_fire_tick.is_none_or(|shot| shot < at)
            && !input.reloading
        {
            self.set_baseline(input, branch, now - Self::action_age_sec(input, at));
        } else if reset_to_live || new_draw || (redeploy && input.weapon_switch_tick.is_some()) {
            self.reset_into_live_state(input, &clip_duration);
        } else if redeploy {
            self.set_baseline(input, Self::pick_draw(input, &clip_duration), now);
        } else {
            if self.branch.starts_with("lookat") {
                self.start(Self::pick_idle(input, &clip_duration), now);
            }
            self.trigger(input, &clip_duration);
        }

        self.weapon_switch_tick = input.weapon_switch_tick;
        self.was_firing = input.firing;
        self.was_reloading = input.reloading;
        self.was_pin_pulled = input.pin_pulled;
        self.was_planting = input.planting;
        self.was_alive = input.alive;
        self.was_silencer_on = input.silencer_on;
        self.last_ammo = input.ammo;
        self.round = input.round;
        self.position = input.position;
        self.last_sec = now;

        self.resolve_output(input, &clip_duration)
    }

    /// Initializes cleanly on cold start, backward seek, round change, or teleport directly into
    /// the live pose (active shot/reload/pullpin/plant or idle) without playing a fake `draw`.
    fn reset_into_live_state(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) {
        let now = input.now_sec;
        let mut branch = Self::pick_idle(input, clip_duration);
        let mut start_sec = now;

        if input.reloading {
            branch = Self::pick_reload(input, clip_duration);
        } else if input.planting && input.item == Some(49) {
            branch = Self::pick(clip_duration, &["plant", "idle"]);
        } else if input.pin_pulled
            && ViewmodelWeaponFamily::of(input.item) == ViewmodelWeaponFamily::Grenade
        {
            branch = Self::pick_charge(input.throw_strength, clip_duration);
            if branch == "pullpin" {
                start_sec =
                    now - f64::from(clip_duration("pullpin").unwrap_or(Self::FALLBACK_ACTION_SEC));
            }
        } else if let Some(ft) = input
            .last_fire_tick
            .filter(|&ft| input.weapon_switch_tick.is_none_or(|switch| ft >= switch))
        {
            let fire_age = Self::action_age_sec(input, ft);
            let shoot = Self::pick_shoot(input, false, clip_duration);
            let dur = f64::from(clip_duration(shoot).unwrap_or(Self::FALLBACK_ACTION_SEC));
            start_sec = now - fire_age;
            if fire_age < dur {
                branch = shoot;
            } else {
                // Continuous playback entered idle when this shot ended.
                start_sec += dur;
            }
        } else if input.alive
            && let Some(switched) = input.weapon_switch_tick
        {
            let age = Self::action_age_sec(input, switched);
            let take = Self::pick_draw(input, clip_duration);
            let draw = f64::from(clip_duration(take).unwrap_or(0.0));
            start_sec = now - age;
            if age < draw {
                branch = take;
            } else {
                // Continuous playback entered idle when the draw ended.
                start_sec += draw;
            }
        }

        self.set_baseline(input, branch, start_sec);
    }

    /// Starts or advances one-shot branches on fire events, reload, silencer, plant, or pin edges.
    fn trigger(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) {
        let now = input.now_sec;
        let age = (now - self.start_sec).max(0.0) as f32;
        let finished = is_idle_branch(self.branch)
            || age >= clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);

        // Silencer attach / detach edge on the same weapon (M4A1-S, USP-S).
        if let (Some(prev_sil), Some(cur_sil)) = (self.was_silencer_on, input.silencer_on)
            && prev_sil != cur_sil
        {
            let branch = if cur_sil {
                "silencer_attach"
            } else {
                "silencer_detach"
            };
            if clip_duration(branch).is_some() {
                self.start(branch, now);
                return;
            }
        }

        // Reload start & staged shotgun shell-by-shell loop / exit.
        if input.reloading && !self.was_reloading {
            self.start(Self::pick_reload(input, clip_duration), now);
            return;
        }
        if is_staged_shotgun(input.item) {
            if input.reloading
                && self.branch == "reload_loop"
                && input
                    .ammo
                    .zip(self.last_ammo)
                    .is_some_and(|(cur, prev)| cur > prev)
            {
                self.start("reload_loop", now);
                return;
            }
            if !input.reloading
                && self.was_reloading
                && matches!(self.branch, "reload_start" | "reload_loop")
            {
                self.start(Self::pick(clip_duration, &["reload_end", "idle"]), now);
                return;
            }
        }

        // C4 planting animation.
        if input.item == Some(49) && input.planting && !self.was_planting {
            self.start(Self::pick(clip_duration, &["plant", "idle"]), now);
            return;
        }

        // Authoritative Fire event: retriggers every shot of a full-auto spray at exact tick age.
        if let Some(ft) = input.last_fire_tick
            && self.last_fire_tick.is_none_or(|prev| ft > prev + 1e-4)
        {
            self.last_fire_tick = Some(ft);
            if input.item == Some(2) {
                self.dual_left = !self.dual_left;
            }
            let fire_start = now - Self::action_age_sec(input, ft);
            let branch = Self::pick_shoot(input, self.dual_left, clip_duration);
            self.start(branch, fire_start);
            return;
        }

        let fire_edge = input.firing && !self.was_firing;
        let reload_busy = self.branch.starts_with("reload") && !finished;
        match ViewmodelWeaponFamily::of(input.item) {
            ViewmodelWeaponFamily::Grenade => {
                let throwing = self.branch.starts_with("throw_") && !finished;
                if input.pin_pulled && !self.was_pin_pulled {
                    self.start("pullpin", now);
                } else if !throwing && ((!input.pin_pulled && self.was_pin_pulled) || fire_edge) {
                    let branch = Self::pick_shoot(input, false, clip_duration);
                    self.start(branch, now);
                }
            }
            ViewmodelWeaponFamily::Knife => {
                if fire_edge || (input.firing && finished) {
                    let branch = Self::pick_shoot(input, false, clip_duration);
                    self.start(branch, now);
                }
            }
            family @ (ViewmodelWeaponFamily::Gun | ViewmodelWeaponFamily::BoltAction) => {
                if input.last_fire_tick.is_some() {
                    return;
                }
                let shooting = self.branch.starts_with("shoot");
                let bolt_blocked = family == ViewmodelWeaponFamily::BoltAction
                    && ((shooting && !finished) || input.needs_bolt_action);
                if input.firing
                    && !reload_busy
                    && !bolt_blocked
                    && (fire_edge || (shooting && finished))
                {
                    if input.item == Some(2) {
                        self.dual_left = !self.dual_left;
                    }
                    let branch = Self::pick_shoot(input, self.dual_left, clip_duration);
                    self.start(branch, now);
                }
            }
        }
    }

    fn resolve_output(
        &mut self,
        input: &ViewmodelActionInput,
        clip_duration: &impl Fn(&str) -> Option<f32>,
    ) -> (&'static str, f32) {
        let now = input.now_sec;
        let age = (now - self.start_sec).max(0.0) as f32;
        if !is_idle_branch(self.branch) {
            let dur = clip_duration(self.branch).unwrap_or(Self::FALLBACK_ACTION_SEC);
            if self.branch == "pullpin" && input.pin_pulled {
                let ready = (dur - crate::viewmodel_gpu::GRENADE_READY_BLEND_SEC).max(0.);
                if age >= ready {
                    let charge = Self::pick_charge(input.throw_strength, clip_duration);
                    if charge != "pullpin" {
                        let charge_age = age - ready;
                        self.start(charge, now - f64::from(charge_age));
                        return (charge, charge_age.min(clip_duration(charge).unwrap()));
                    }
                }
                return ("pullpin", age.min(dur));
            }
            if self.branch.starts_with("throwcharge_") {
                if input.pin_pulled {
                    let charge = Self::pick_charge(input.throw_strength, clip_duration);
                    if charge != self.branch {
                        self.start(charge, now);
                        return (self.branch, 0.0);
                    }
                    return (self.branch, age.min(dur));
                }
                self.start(Self::pick_idle(input, clip_duration), now);
            } else if age >= dur {
                if self.branch == "reload_start" && input.reloading && is_staged_shotgun(input.item)
                {
                    self.start(Self::pick(clip_duration, &["reload_loop", "reload"]), now);
                    return (self.branch, 0.0);
                }
                if self.branch == "plant" && input.planting {
                    return ("plant", dur);
                }
                // Idle starts where the clip ended, not on the frame that noticed it,
                // so its phase is independent of frame rate and seek history.
                let ended = self.start_sec + f64::from(dur);
                self.start(Self::pick_idle(input, clip_duration), ended);
            }
        }
        if is_idle_branch(self.branch) {
            let idle_branch = Self::pick_idle(input, clip_duration);
            if idle_branch != self.branch {
                self.start(idle_branch, now);
            }
            let idle_dur = f64::from(clip_duration(self.branch).unwrap_or(0.0));
            let elapsed = (now - self.start_sec).max(0.0);
            let idle_age = if idle_dur > 1e-3 {
                elapsed.rem_euclid(idle_dur)
            } else {
                elapsed
            };
            return (self.branch, idle_age as f32);
        }
        (self.branch, age)
    }
}
