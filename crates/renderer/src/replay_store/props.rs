use std::collections::HashSet;

use crate::RenderPropState;

use super::{
    Result,
    frames::{optional_string_index, string},
    lerp_angle,
    supplements::ReplayBreakableTransition,
    wire::{Fidelity, MAX_PROP_STATES, MAX_PROPS, Reader, require},
};

#[derive(Debug)]
pub(super) struct Prop {
    id: u32,
    door: bool,
    name: Option<u16>,
    origin: [f32; 3],
    spawn_angles: [f32; 3],
    states: Vec<PropState>,
}

#[derive(Debug)]
struct PropState {
    tick: u32,
    intact: bool,
    angles: [f32; 3],
    interpolate: bool,
}

pub(super) fn read_props(
    reader: &mut Reader<'_>,
    fidelity: &Fidelity,
    strings: &[String],
) -> Result<Vec<Prop>> {
    let count = usize::from(reader.u16()?);
    require(count <= MAX_PROPS, "prop count")?;
    fidelity.check_table(count)?;
    let mut ids = HashSet::new();
    let mut states_read = 0;
    (0..count)
        .map(|_| {
            let id = reader.u32()?;
            require(ids.insert(id), "duplicate prop identity")?;
            let door = reader.flag()?;
            let name = optional_string_index(strings, reader.u16()?)?;
            if let Some(name) = name {
                require(!string(strings, name)?.is_empty(), "prop name")?;
            }
            let origin = reader.vector(1_000_000.0)?;
            let spawn_angles = reader.vector(360.0)?;
            let state_count = reader.count(MAX_PROP_STATES - states_read, "prop state count")?;
            require(state_count != 0, "empty prop state table")?;
            states_read += state_count;
            let mut states = Vec::<PropState>::with_capacity(state_count);
            for _ in 0..state_count {
                let tick = reader.u32()?;
                let flag = reader.flag()?;
                let angles = if door {
                    reader.vector(360.0)?
                } else {
                    spawn_angles
                };
                let interpolate = door && flag;
                let previous = states.last();
                require(
                    (fidelity.start_tick..=fidelity.end_tick).contains(&tick)
                        && previous.is_none_or(|state| state.tick < tick)
                        && (!interpolate || previous.is_some_and(|state| state.angles != angles)),
                    "prop state tick or interpolation",
                )?;
                states.push(PropState {
                    tick,
                    intact: door || flag,
                    angles,
                    interpolate,
                });
            }
            Ok(Prop {
                id,
                door,
                name,
                origin,
                spawn_angles,
                states,
            })
        })
        .collect()
}

impl Prop {
    pub(super) fn at(&self, tick: f64, strings: &[String]) -> RenderPropState {
        let after = self
            .states
            .partition_point(|state| f64::from(state.tick) <= tick);
        let mut sample = RenderPropState {
            entity_index: self.id as usize,
            kind: if self.door {
                "rotating_door"
            } else {
                "breakable"
            }
            .to_owned(),
            spawn_origin: Some(self.origin),
            name: self.name.map(|index| strings[usize::from(index)].clone()),
            visible: true,
            angles: self.spawn_angles,
        };
        if let Some(index) = after.checked_sub(1) {
            let state = &self.states[index];
            sample.visible = state.intact;
            sample.angles = state.angles;
            if let Some(next) = self.states.get(after).filter(|next| next.interpolate) {
                let alpha = (tick - f64::from(state.tick)) / f64::from(next.tick - state.tick);
                sample.angles = std::array::from_fn(|axis| {
                    lerp_angle(state.angles[axis], next.angles[axis], alpha)
                });
            }
        }
        sample
    }

    pub(super) fn breaks(&self) -> impl Iterator<Item = ReplayBreakableTransition> + '_ {
        self.states
            .windows(2)
            .filter(|pair| pair[0].intact && !pair[1].intact)
            .map(|pair| ReplayBreakableTransition {
                tick: f64::from(pair[1].tick),
                entity_index: self.id as usize,
                position: self.origin,
                half_extents: None,
            })
    }
}

#[test]
fn starting_on_broken_glass_does_not_replay_a_shatter() {
    let prop = Prop {
        id: 9,
        door: false,
        name: None,
        origin: [0.; 3],
        spawn_angles: [0.; 3],
        states: [
            (12, false),
            (18, false),
            (100, true),
            (132, false),
            (138, false),
        ]
        .into_iter()
        .map(|(tick, intact)| PropState {
            tick,
            intact,
            angles: [0.; 3],
            interpolate: false,
        })
        .collect(),
    };
    assert!(!prop.at(12., &[]).visible);
    assert!(prop.at(100., &[]).visible);
    assert_eq!(
        prop.breaks().map(|change| change.tick).collect::<Vec<_>>(),
        [132.]
    );
}
