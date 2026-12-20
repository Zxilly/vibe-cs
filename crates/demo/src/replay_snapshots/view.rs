//! Read camera evidence after the entity deltas, in the same pass as ragdolls.
//! World snapshots can be several ticks apart. Preserve the intervening eye
//! positions and sub-tick impulses without replicating loadouts or effects.
#![allow(
    clippy::float_cmp,
    reason = "packet transitions and zero sentinels require exact comparisons"
)]
use std::collections::HashMap;

use source2_demo::prelude::{
    Context, Entity, EntityEvents, FieldValue, Interests, Observer, ObserverResult,
};
use vibe_cs_domain::{REPLAY_VIEW_TICKS, ReplayEyeSample, ReplayKickSample};

use super::PlayerSnapshot;
use crate::entity_fields::{exact_handle, precise_angle, skeleton_position, unsigned, vector3};

mod punch;
mod stride;
use punch::Impulse;

pub(crate) struct ViewCapture<'a> {
    players: &'a mut [PlayerSnapshot],
    controllers: HashMap<u64, u32>,
    weapons: HashMap<u64, ActiveWeapon>,
    start: usize,
    end: usize,
    tick_rate: f64,
    previous: Option<u32>,
}

impl<'a> ViewCapture<'a> {
    pub(crate) fn new(players: &'a mut [PlayerSnapshot], tick_rate: f64) -> Self {
        Self {
            players,
            controllers: HashMap::new(),
            weapons: HashMap::new(),
            start: 0,
            end: 0,
            tick_rate,
            previous: None,
        }
    }
}

/// Keep observing between sparse world samples. Seeing a weapon for the
/// first time (e.g. joining mid-round) is not evidence of a draw.
#[derive(Default)]
struct ActiveWeapon {
    pawn: u32,
    handle: u32,
    switched: Option<u64>,
    animation: WeaponAnimation,
    stride: stride::Stride,
}

/// The inspect button is usually released during the intro. The weapon's
/// gameplay state persists through the loop (1000) and the outro (1001).
#[derive(Default)]
struct WeaponAnimation {
    previous: Option<(u64, f32)>,
    active: Option<(u64, u16)>,
}

impl WeaponAnimation {
    // A hand change can redeploy the same knife one packet after switching
    // weapons. Require the deploy and hand-change clocks to agree exactly.
    fn hand_redeploy(
        &self,
        tick: u64,
        state: Option<u64>,
        timestamp: Option<f32>,
        hand_change: Option<f32>,
    ) -> bool {
        let (Some((last, old)), Some(time)) = (self.previous, timestamp) else {
            return false;
        };
        state == Some(11) && last + 1 == tick && old != time && hand_change == Some(time)
    }

    fn observe(
        &mut self,
        tick: u64,
        state: Option<u64>,
        timestamp: Option<f32>,
        intro_step: impl FnOnce() -> Option<u16>,
    ) -> Option<(u64, u16)> {
        let previous = self.previous;
        self.previous = timestamp.map(|time| (tick, time));
        match (state, previous, timestamp) {
            (Some(1000), Some((last, old)), Some(time)) if time != old && last + 1 == tick => {
                self.active = intro_step()
                    .filter(|&step| step > 0)
                    .map(|step| (tick, step));
            }
            (Some(1000), Some((_, old)), Some(time)) if time == old => {}
            (Some(1001), _, _) => {}
            _ => self.active = None,
        }
        self.active
            .filter(|(start, _)| u16::try_from(tick - start).is_ok())
    }
}

// The first networkAnimTiming triplet is the sync event index and a
// little-endian UNORM16 fraction of that event. On the first inspect tick
// this is one tick of the selected clip's WPN_INSPECT_INTRO.
fn inspect_intro_step(pawn: &Entity) -> Option<u16> {
    let byte = |name| u8::try_from(uint(pawn, name)?).ok();
    if byte("m_pWeaponServices.m_networkAnimTiming.0000")? != 0 {
        return None;
    }
    Some(u16::from_le_bytes([
        byte("m_pWeaponServices.m_networkAnimTiming.0001")?,
        byte("m_pWeaponServices.m_networkAnimTiming.0002")?,
    ]))
}

impl ActiveWeapon {
    fn observe(&mut self, pawn: u32, handle: u32, tick: u64) {
        if pawn != self.pawn || handle != self.handle {
            self.animation = WeaponAnimation::default();
        }
        if pawn != self.pawn {
            self.switched = None;
            self.stride = stride::Stride::default();
        } else if handle != self.handle {
            self.switched = Some(tick);
        }
        self.pawn = pawn;
        self.handle = handle;
        self.switched = self
            .switched
            .filter(|&at| u8::try_from(tick.saturating_sub(at)).is_ok());
    }
}

impl Observer for ViewCapture<'_> {
    fn interests(&self) -> Interests {
        Interests::ENTITY_STATE | Interests::ENTITY_EVENTS | Interests::TICK_END
    }

    fn on_entity(&mut self, _: &Context, event: EntityEvents, entity: &Entity) -> ObserverResult {
        if entity.class().name() == "CCSPlayerController"
            && event != EntityEvents::Deleted
            && let Some(id) = uint(entity, "m_steamID").filter(|id| *id != 0)
        {
            self.controllers.insert(id, entity.handle());
        }
        Ok(())
    }

    fn on_tick_end(&mut self, ctx: &Context) -> ObserverResult {
        let tick = ctx.tick();
        if self.previous.replace(tick) == Some(tick) {
            return Ok(());
        }
        let now = u64::from(tick);
        while self.end < self.players.len() && self.players[self.end].tick <= now {
            self.start = self.end;
            let base = self.players[self.start].tick;
            while self.end < self.players.len() && self.players[self.end].tick == base {
                self.end += 1;
            }
        }
        if self.start == self.end {
            return Ok(());
        }
        let base = self.players[self.start].tick;
        let next = self.players.get(self.end).map_or(base, |p| p.tick);
        let offset = now.saturating_sub(base);
        let continuous = next > base && next - base <= u64::from(REPLAY_VIEW_TICKS);
        if now < base || (offset != 0 && !continuous) {
            return Ok(());
        }
        for player in &mut self.players[self.start..self.end] {
            if player.life_state != 0 || player.health == 0 {
                self.weapons.remove(&player.steam_id);
                continue;
            }
            let Some(controller) = self
                .controllers
                .get(&player.steam_id)
                .and_then(|&handle| exact_handle(ctx, handle))
                .filter(|ct| uint(ct, "m_steamID") == Some(player.steam_id))
            else {
                continue;
            };
            let Some(pawn) = uint(controller, "m_hPlayerPawn")
                .and_then(|h| u32::try_from(h).ok())
                .filter(|h| {
                    player
                        .motion
                        .pawn_entity
                        .is_none_or(|expected| expected == *h)
                })
                .and_then(|h| exact_handle(ctx, h))
                .filter(|p| {
                    p.class().name() == "CCSPlayerPawn" && uint(p, "m_lifeState") == Some(0)
                })
            else {
                continue;
            };
            // The skeleton can stay planted as the eyes turn. Sample it at
            // the world pose tick, independently of weapon and eye packets.
            if offset == 0 {
                player.body_yaw = vector(pawn, "CBodyComponent.m_skeletonInstance.m_angRotation")
                    .map(|angles| precise_angle(angles[1]))
                    .filter(|yaw| yaw.abs() <= 180.0);
            }
            if let Some(weapon) = uint(pawn, "m_pWeaponServices.m_hActiveWeapon")
                .and_then(|h| u32::try_from(h).ok())
                .filter(|&h| vibe_cs_domain::valid_replay_weapon_entity(h))
            {
                let active = self.weapons.entry(player.steam_id).or_default();
                active.observe(pawn.handle(), weapon, now);
                let inspect = exact_handle(ctx, weapon).and_then(|entity| {
                    let state = uint(entity, "m_iWeaponGameplayAnimState");
                    let timestamp = scalar(entity, "m_flWeaponGameplayAnimStateTimestamp");
                    if entity.class().name() == "CKnife"
                        && active.animation.hand_redeploy(
                            now,
                            state,
                            timestamp,
                            scalar(pawn, "m_fSwitchedHandednessTime"),
                        )
                    {
                        active.switched = Some(now);
                    }
                    active
                        .animation
                        .observe(now, state, timestamp, || inspect_intro_step(pawn))
                });
                if offset == 0 && player.motion.active_weapon_entity == Some(weapon) {
                    player.motion.weapon_switch_tick = active.switched;
                    player.motion.weapon_inspect = inspect;
                }
                if let (Some(x), Some(y)) = (
                    scalar(pawn, "m_vecVelocity.m_vecX"),
                    scalar(pawn, "m_vecVelocity.m_vecY"),
                ) {
                    let phase = active.stride.advance(
                        now,
                        self.tick_rate,
                        x.hypot(y),
                        player.weapon_item,
                        player.motion.scoped,
                    );
                    if offset == 0 {
                        player.motion.stride_phase = Some(phase);
                    }
                }
            }
            let offset = u8::try_from(offset).expect("bounded view segment");
            if let Some(z) =
                scalar(pawn, "m_vecViewOffset.m_vecZ").filter(|z| (1.0..=128.0).contains(z))
            {
                if offset == 0 {
                    player.motion.eye_offset_z = Some(z);
                } else if let Some(eye) = eye_sample(pawn, offset, z) {
                    player.view.get_or_insert_with(Box::default).eyes.push(eye);
                }
            }
            if let Some(clock) = uint(controller, "m_nTickBase").and_then(|n| u32::try_from(n).ok())
            {
                record_punch(player, pawn, clock, offset, continuous, self.tick_rate);
            }
        }
        Ok(())
    }
}

fn uint(entity: &Entity, name: &str) -> Option<u64> {
    unsigned(entity.get_property(name).ok()?)
}

fn scalar(entity: &Entity, name: &str) -> Option<f32> {
    match entity.get_property(name).ok()? {
        FieldValue::Float(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

fn vector(entity: &Entity, name: &str) -> Option<[f32; 3]> {
    vector3(entity.get_property(name).ok()?).filter(|v| v.iter().all(|x| x.is_finite()))
}

fn eye_sample(pawn: &Entity, offset: u8, eye_z: f32) -> Option<ReplayEyeSample> {
    let [pitch, yaw, _] = vector(pawn, "m_angEyeAngles")?.map(precise_angle);
    if pitch.abs() > 180.0 || yaw.abs() > 180.0 {
        return None;
    }
    Some(ReplayEyeSample {
        offset,
        position: skeleton_position(pawn)?,
        eye_z,
        pitch,
        yaw,
    })
}

/// If a full-body frame is dropped for the worker budget, its eye packet
/// becomes an intermediate sample. Preserve the remaining packet curve as
/// well, including the two distinct sides of an instantaneous recoil step.
#[allow(
    clippy::cast_possible_truncation,
    reason = "networked eye packets and world coordinates use f32"
)]
pub(super) fn append_sample(
    anchor: &mut vibe_cs_domain::ReplayPlayer,
    sample: &vibe_cs_domain::ReplayPlayer,
    offset: u8,
) {
    let Some((a, b)) = anchor.motion.zip(sample.motion) else {
        return;
    };
    if !anchor.alive || !sample.alive || a.pawn_entity.is_none() || a.pawn_entity != b.pawn_entity {
        return;
    }
    let Some(eye_z) = b.eye_offset_z else { return };
    let view = anchor.view.get_or_insert_with(Box::default);
    view.eyes.push(ReplayEyeSample {
        offset,
        position: sample.position.map(|value| value as f32),
        eye_z,
        pitch: sample.pitch as f32,
        yaw: sample.yaw as f32,
    });
    let time = u16::from(offset) * 256;
    let next = sample.view.as_deref();
    if view.kicks.last().is_some_and(|k| k.angles != [0.0; 5])
        && next
            .and_then(|v| v.kicks.first())
            .is_none_or(|k| k.time != 0)
    {
        view.kicks.push(ReplayKickSample {
            time,
            angles: [0.0; 5],
        });
    }
    if let Some(next) = next {
        view.eyes
            .extend(next.eyes.iter().map(|eye| ReplayEyeSample {
                offset: offset + eye.offset,
                ..*eye
            }));
        view.kicks
            .extend(next.kicks.iter().map(|key| ReplayKickSample {
                time: time + key.time,
                ..*key
            }));
    }
    debug_assert!(view.valid());
}

fn record_punch(
    player: &mut PlayerSnapshot,
    pawn: &Entity,
    clock: u32,
    offset: u8,
    continuous: bool,
    rate: f64,
) {
    let time = u16::from(offset) * 256;
    let impulse = Impulse::read(pawn, clock, rate);
    let angles = impulse.at(0);
    if offset == 0 {
        let [pitch, yaw, x, y, z] = angles;
        player.motion.aim_punch_pitch = pitch;
        player.motion.aim_punch_yaw = yaw;
        player.motion.view_punch = ([x, y, z] != [0.0; 3]).then_some([x, y, z]);
    }
    if !continuous {
        return;
    }
    if !impulse.active() {
        if let Some(view) = player.view.as_deref_mut()
            && let Some(last) = view.kicks.last()
            && last.angles != [0.0; 5]
        {
            view.kicks.push(ReplayKickSample {
                time,
                angles: [0.0; 5],
            });
        }
        return;
    }
    let keys = &mut player.view.get_or_insert_with(Box::default).kicks;
    if time > 0 && keys.last().is_none_or(|s| s.time < time) {
        keys.push(ReplayKickSample {
            time,
            angles: [0.0; 5],
        });
    }
    if keys.last().is_none_or(|prev| prev.angles != angles) {
        keys.push(ReplayKickSample { time, angles });
    }
    impulse.sample_segment(time, keys);
}

#[test]
fn capture_switch_between_samples_in_the_same_life() {
    let mut weapon = ActiveWeapon::default();
    let mut observe = |pawn, handle, tick| {
        weapon.observe(pawn, handle, tick);
        weapon.switched
    };
    assert_eq!(observe(52, 23, 100), None);
    assert_eq!(observe(52, 23, 101), None);
    assert_eq!(observe(52, 23 + 0x4000, 102), Some(102));
    assert_eq!(observe(52, 23 + 0x4000, 108), Some(102));
    assert_eq!(observe(52, 23 + 0x4000, 358), None);
    assert_eq!(observe(52, 24, 359), Some(359));
    assert_eq!(observe(57, 25, 360), None);
}

#[test]
fn inspection_uses_the_first_sync_step_until_outro_or_a_weapon_change() {
    let mut weapon = ActiveWeapon::default();
    weapon.observe(52, 23, 100);
    let capture = |weapon: &mut ActiveWeapon, tick, state, time, step| {
        weapon
            .animation
            .observe(tick, Some(state), Some(time), || step)
    };
    assert_eq!(capture(&mut weapon, 100, 11, 2.0, None), None);
    assert_eq!(
        capture(&mut weapon, 101, 1000, 2.5, Some(991)),
        Some((101, 991))
    );
    assert_eq!(
        capture(&mut weapon, 102, 1000, 2.5, Some(1982)),
        Some((101, 991))
    );
    assert_eq!(
        capture(&mut weapon, 103, 1000, 2.6, Some(714)),
        Some((103, 714))
    );
    assert_eq!(capture(&mut weapon, 104, 1001, 2.7, None), Some((103, 714)));
    assert_eq!(capture(&mut weapon, 105, 50, 2.9, None), None);
    assert_eq!(
        capture(&mut weapon, 106, 1000, 3.0, Some(580)),
        Some((106, 580))
    );
    weapon.observe(52, 25, 107);
    assert_eq!(capture(&mut weapon, 107, 1000, 3.0, Some(1160)), None);
}

#[test]
fn inspection_needs_a_contiguous_observed_start_and_valid_intro() {
    let mut inspect = WeaponAnimation::default();
    for (tick, stamp, step) in [
        (10, 1.0, Some(991)),
        (13, 2.0, Some(991)),
        (14, 3.0, None),
        (15, 4.0, Some(0)),
    ] {
        assert_eq!(
            inspect.observe(tick, Some(1000), Some(stamp), || step),
            None
        );
    }
}

#[test]
fn hand_change_restarts_an_observed_deployment_once() {
    let mut anim = WeaponAnimation::default();
    anim.observe(100, Some(11), Some(2.0), || None);
    assert!(!anim.hand_redeploy(101, Some(11), Some(2.1), Some(1.0)));
    assert!(!anim.hand_redeploy(101, Some(50), Some(2.1), Some(2.1)));
    assert!(anim.hand_redeploy(101, Some(11), Some(2.1), Some(2.1)));
    anim.observe(101, Some(11), Some(2.1), || None);
    assert!(!anim.hand_redeploy(102, Some(11), Some(2.1), Some(2.1)));
}
