use std::collections::HashSet;

use demoparser::second_pass::{game_events::GameEvent, variants::Variant};
use vibe_cs_domain::{ReplayBulletTrace, first_bullet_trace_tick};

fn field<'a>(event: &'a GameEvent, name: &str) -> Option<&'a Variant> {
    event.fields.iter().find(|f| f.name == name)?.data.as_ref()
}

/// The effect dispatch carries a finite segment. Accept it only when another
/// network message records that exact shot origin on the same server tick.
pub(crate) fn collect(
    events: &[GameEvent],
    first: u64,
    last: u64,
    tick_rate: f64,
) -> Vec<ReplayBulletTrace> {
    let earliest = first_bullet_trace_tick(first, tick_rate);
    let in_range =
        |event: &GameEvent| u64::try_from(event.tick).is_ok_and(|t| (earliest..=last).contains(&t));
    let bits = |p: [f32; 3]| p.map(f32::to_bits);
    let origins: HashSet<_> = events
        .iter()
        .filter(|e| e.name == "bullet_trace_origin" && in_range(e))
        .filter_map(|e| {
            let Variant::VecXYZ(start) = field(e, "start")? else {
                return None;
            };
            Some((e.tick, bits(*start)))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut traces: Vec<_> = events
        .iter()
        .filter(|e| e.name == "bullet_trace" && in_range(e))
        .filter_map(|e| {
            let (Variant::VecXYZ(start), Variant::VecXYZ(end)) =
                (field(e, "start")?, field(e, "end")?)
            else {
                return None;
            };
            let origin = bits(*start);
            (origins.contains(&(e.tick, origin)) && seen.insert((e.tick, origin, bits(*end))))
                .then_some(ReplayBulletTrace {
                    tick: u64::try_from(e.tick).ok()?,
                    start: *start,
                    end: *end,
                })
        })
        .collect();
    traces.sort_by_key(|trace| trace.tick);
    traces
}

#[cfg(test)]
mod tests {
    use super::*;
    use demoparser::second_pass::game_events::EventField;

    fn event(tick: i32, name: &str, values: Vec<(&str, Variant)>) -> GameEvent {
        GameEvent {
            tick,
            name: name.into(),
            fields: values
                .into_iter()
                .map(|(name, data)| EventField {
                    name: name.into(),
                    data: Some(data),
                })
                .collect(),
        }
    }

    #[test]
    fn retains_only_finite_effects_with_a_matching_shot_and_window() {
        let origin = [10.0, -3.0, 0.5];
        let shot = |tick| {
            event(
                tick,
                "bullet_trace_origin",
                vec![("start", Variant::VecXYZ(origin))],
            )
        };
        let impact = |tick, start, end| {
            event(
                tick,
                "bullet_trace",
                vec![
                    ("start", Variant::VecXYZ(start)),
                    ("end", Variant::VecXYZ(end)),
                ],
            )
        };
        let a = [80.0, 30.0, -0.5];
        let b = [90.0, 40.0, 30.0];
        let mut events = Vec::new();
        for tick in [181, 36, 35, 180] {
            events.extend([impact(tick, origin, a), shot(tick)]);
        }
        events.extend([
            impact(180, origin, a),
            impact(180, origin, b),
            impact(179, origin, a),
            impact(
                180,
                [
                    f32::from_bits(origin[0].to_bits() + 1),
                    origin[1],
                    origin[2],
                ],
                a,
            ),
        ]);
        assert_eq!(
            collect(&events, 100, 180, 64.0),
            vec![
                ReplayBulletTrace {
                    tick: 36,
                    start: origin,
                    end: a
                },
                ReplayBulletTrace {
                    tick: 180,
                    start: origin,
                    end: a
                },
                ReplayBulletTrace {
                    tick: 180,
                    start: origin,
                    end: b
                },
            ]
        );
    }
}
