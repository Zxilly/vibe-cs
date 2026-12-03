//! A flash duration is an epoch length. Only packet writes can open an epoch.
use std::collections::HashMap;

use demoparser::second_pass::{game_events::GameEvent, variants::Variant};

use crate::replay_combat::event_field;

#[derive(Clone, Copy, Debug)]
pub(crate) struct FlashEpoch {
    pub onset: u64,
    duration: f32,
    pub max_alpha: f32,
}

impl FlashEpoch {
    #[allow(clippy::cast_precision_loss, reason = "Demo ticks are bounded to u32")]
    pub(crate) fn remaining(self, tick: u64, tick_rate: f64) -> f32 {
        #[allow(clippy::cast_possible_truncation)]
        let elapsed = (tick.saturating_sub(self.onset) as f64 / tick_rate) as f32;
        (self.duration - elapsed).max(0.0)
    }

    pub(crate) fn observe(
        previous: Option<Self>,
        tick: u64,
        duration: f32,
        max_alpha: f32,
        tick_rate: f64,
    ) -> Option<Self> {
        if !(0.0..=60.0).contains(&duration) || duration == 0.0 {
            return None;
        }
        if let Some(previous) = previous.filter(|previous| {
            previous.duration.to_bits() == duration.to_bits()
                && previous.remaining(tick, tick_rate) > 0.0
        }) {
            return Some(previous);
        }
        Some(Self {
            onset: tick,
            duration,
            max_alpha,
        })
    }
}

pub(crate) fn collect(
    events: &[GameEvent],
    tick_rate: f64,
) -> HashMap<u64, Vec<(u64, Option<FlashEpoch>)>> {
    let mut writes = events
        .iter()
        .filter(|event| event.name == "replay_flash")
        .collect::<Vec<_>>();
    writes.sort_by_key(|event| event.tick);
    let mut epochs: HashMap<u64, Vec<(u64, Option<FlashEpoch>)>> = HashMap::new();
    for event in writes {
        if let (Ok(tick), Some(Variant::U64(id)), Some(Variant::F32(duration))) = (
            u64::try_from(event.tick),
            event_field(event, "steamid"),
            event_field(event, "duration"),
        ) {
            let alpha = match event_field(event, "max_alpha") {
                Some(Variant::F32(value)) if (0.0..=255.0).contains(value) => *value,
                _ => 0.0,
            };
            let player = epochs.entry(*id).or_default();
            let previous = player.last().and_then(|&(_, epoch)| epoch);
            let epoch = FlashEpoch::observe(previous, tick, *duration, alpha, tick_rate);
            if previous.map(|e| e.onset) != epoch.map(|e| e.onset) {
                player.push((tick, epoch));
            }
        }
    }
    epochs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_duration_preserves_onset_until_an_explicit_write_after_expiry() {
        let epoch = FlashEpoch::observe(None, 100, 2.0, 255.0, 64.0).unwrap();
        let repeated = FlashEpoch::observe(Some(epoch), 132, 2.0, 255.0, 64.0).unwrap();
        assert_eq!(repeated.onset, 100);
        assert_eq!(repeated.remaining(132, 64.0).to_bits(), 1.5_f32.to_bits());
        assert_eq!(repeated.remaining(228, 64.0).to_bits(), 0);
        let reflash = FlashEpoch::observe(Some(epoch), 228, 2.0, 240.0, 64.0).unwrap();
        assert_eq!(reflash.onset, 228);
        assert!(FlashEpoch::observe(Some(reflash), 229, 0.0, 255.0, 64.0).is_none());
    }
}
