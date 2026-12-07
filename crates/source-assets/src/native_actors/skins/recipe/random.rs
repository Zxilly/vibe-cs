//! Shuffled Park–Miller PRNG stream used by CS2 paint kit seed rolls.

/// Shuffled Park–Miller stream used by the CS Fade seed calculator, with the
/// draw order supplied by the installed composite material.
pub(super) struct PaintRandom {
    state: u32,
    previous: u32,
    table: [u32; 32],
}

impl PaintRandom {
    const MODULUS: u32 = 2_147_483_647;

    pub(super) fn new(seed: u32) -> Self {
        let mut state = (seed % Self::MODULUS).max(1);
        for _ in 0..8 {
            state = Self::advance(state);
        }
        let mut table = [0; 32];
        for value in table.iter_mut().rev() {
            state = Self::advance(state);
            *value = state;
        }
        Self {
            state,
            previous: table[0],
            table,
        }
    }

    fn advance(state: u32) -> u32 {
        u32::try_from((16_807 * u64::from(state)) % u64::from(Self::MODULUS))
            .expect("the remainder fits in u32")
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "the paint parameter is f32"
    )]
    pub(super) fn draw(&mut self) -> f32 {
        self.state = Self::advance(self.state);
        let index = (self.previous / (1 + (Self::MODULUS - 1) / 32)) as usize;
        self.previous = std::mem::replace(&mut self.table[index], self.state);
        (f64::from(self.previous) / f64::from(Self::MODULUS)).min(1.0 - 1.2e-7) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::PaintRandom;

    #[test]
    fn paint_stream_matches_reference_draws_and_aliases_seed_zero_to_one() {
        let mut zero = PaintRandom::new(0);
        let mut one = PaintRandom::new(1);
        for expected in [0.415_999_35_f32, 0.091_964_89, 0.756_410_5, 0.529_700_2] {
            assert_eq!(zero.draw().to_bits(), expected.to_bits());
            assert_eq!(one.draw().to_bits(), expected.to_bits());
        }
    }
}
