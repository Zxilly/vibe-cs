//! Unparented weapon entities keep their own transforms after a death. Decode
//! each trajectory once, independently of camera cuts and frame delivery.
use super::{
    RemoteTime, ReplayFrames, Result,
    combat::death_weapon,
    interpolation::flight_angles,
    lerp_vec, tick_window,
    wire::{Reader, require},
};
use crate::RenderDroppedWeapon;

#[derive(Debug)]
struct Sample {
    tick: u32,
    position: [f32; 3],
    angles: [f32; 3],
}

#[derive(Debug)]
struct Drop {
    entity: u32,
    end: Option<u32>,
    samples: Box<[Sample]>,
    weapon: RenderDroppedWeapon,
}

impl Drop {
    fn start(&self) -> f64 {
        f64::from(self.samples[0].tick)
    }

    fn at(&self, tick: f64) -> RenderDroppedWeapon {
        let after = self.samples.partition_point(|s| f64::from(s.tick) <= tick);
        let a = &self.samples[after.saturating_sub(1)];
        let mut weapon = self.weapon.clone();
        if after > 0
            && let Some(b) = self.samples.get(after)
        {
            let alpha = (tick - f64::from(a.tick)) / f64::from(b.tick - a.tick);
            weapon.position = lerp_vec(a.position, b.position, alpha);
            weapon.angles = flight_angles(a.angles, b.angles, alpha);
        } else {
            weapon.position = a.position;
            weapon.angles = a.angles;
        }
        weapon
    }
}

#[derive(Debug, Default)]
pub(super) struct Drops(Vec<Drop>);

impl Drops {
    pub(super) fn read(
        &mut self,
        reader: &mut Reader<'_>,
        replay: &ReplayFrames,
        victim: u8,
        tick: f64,
    ) -> Result<()> {
        let count = reader.u8()?;
        require((1..=3).contains(&count), "dropped weapon count")?;
        let start = self.0.len();
        let last = replay.fidelity.end_tick;
        for _ in 0..count {
            let item = reader.u16()?;
            let entity = reader.u32()?;
            let end = Some(reader.u32()?).filter(|&end| end != 0);
            let len = usize::from(reader.u16()?);
            require(
                matches!(item, 1..=4 | 7..=11 | 13..=14 | 16..=17 | 19 | 23..=36 | 38..=40 | 43..=48 | 60..=61 | 63..=64)
                    && entity < 0xff_ffff
                    && entity & 0x3fff != 0
                    && self.0[start..].iter().all(|d| d.entity != entity)
                    && end.is_none_or(|end| end <= last)
                    && (1..=4096).contains(&len),
                "dropped weapon fields",
            )?;
            let mut samples = Vec::<Sample>::with_capacity(len);
            for _ in 0..len {
                let at = reader.u32()?;
                require(
                    samples
                        .last()
                        .map_or(f64::from(at) == tick, |p| p.tick < at)
                        && at <= last
                        && end.is_none_or(|end| at < end),
                    "dropped weapon sample tick",
                )?;
                samples.push(Sample {
                    tick: at,
                    position: reader.vector(16384.0)?,
                    angles: reader.vector(180.0)?,
                });
            }
            let mut weapon = RenderDroppedWeapon {
                id: Some(format!("drop:{entity}:{tick}")),
                weapon: death_weapon(item).map(|name| format!("weapon_{name}")),
                item_def: Some(u32::from(item)),
                ..Default::default()
            };
            // The pawn can die with a knife, grenade, bomb or sidearm out.
            // Use the last live inventory containing THIS item, not the hand.
            for frame in replay.frames[..=replay.frame_index(tick)]
                .iter()
                .rev()
                .take_while(|frame| tick - f64::from(frame.tick) <= replay.fidelity.tick_rate)
            {
                let Some(p) = frame.player(victim).filter(|p| p.alive) else {
                    continue;
                };
                let look = replay.look(p);
                let item = look
                    .inventory
                    .iter()
                    .find(|i| i.item_def == u32::from(item));
                if let Some(inv) = item {
                    weapon.paint.clone_from(&inv.paint);
                    weapon.stickers.clone_from(&inv.stickers);
                    weapon.stattrak = inv.stattrak;
                    weapon.nametag.clone_from(&inv.nametag);
                    weapon.charm.clone_from(&inv.charm);
                }
                if look.weapon_item_def == weapon.item_def {
                    weapon.paint = look.weapon_paint.clone().or(weapon.paint);
                    break;
                }
                if item.is_some() {
                    break;
                }
            }
            self.0.push(Drop {
                entity,
                end,
                samples: samples.into_boxed_slice(),
                weapon,
            });
        }
        Ok(())
    }

    pub(super) fn at(
        &self,
        round_start: Option<f64>,
        tick: f64,
        remote: RemoteTime,
    ) -> Vec<RenderDroppedWeapon> {
        let Some(start) = round_start else {
            return Vec::new();
        };
        // Handoff must match the final held draw. Pickup is an event edge,
        // while airborne movement shares the remote pawn interpolation clock.
        self.0[tick_window(&self.0, start, tick, Drop::start)]
            .iter()
            .filter(|d| {
                remote.received_tick >= d.start() && d.end.is_none_or(|end| tick < f64::from(end))
            })
            .map(|d| d.at(remote.visual_tick))
            .collect()
    }
}
