//! Accumulate travel on server packets before reducing to world samples.
//! A fractional cycle can be re-based at any observer cut without a scan.

#[derive(Default)]
pub(super) struct Stride {
    last: Option<u64>,
    turns: f64,
}

impl Stride {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "at most 16 steps, unsigned fixed-point fraction of one cycle"
    )]
    pub(super) fn advance(
        &mut self,
        tick: u64,
        rate: f64,
        speed: f32,
        item: Option<u16>,
        scoped: bool,
    ) -> u16 {
        const CYCLE_SEC: f64 = 0.64;
        let previous = self.last.replace(tick);
        let steps = previous.map_or(1, |t| tick.saturating_sub(t)).min(16);
        let speed = (speed / run_speed(item, scoped)).min(1.0);
        self.turns = (self.turns + f64::from(speed) * steps as f64 / (rate * CYCLE_SEC)).fract();
        (self.turns * 65536.0) as u16
    }
}

// scripts/weapons.vdata m_flMaxSpeed, selected with the current zoom mode.
fn run_speed(item: Option<u16>, scoped: bool) -> f32 {
    match item {
        Some(9) if scoped => 100.,
        Some(11 | 38) if scoped => 120.,
        Some(8 | 39) if scoped => 150.,
        Some(28) => 150.,
        Some(64) => 180.,
        Some(14) => 195.,
        Some(9) => 200.,
        Some(29 | 39) => 210.,
        Some(7 | 11 | 13 | 25 | 38) => 215.,
        Some(8 | 10 | 33 | 35) => 220.,
        Some(16 | 27 | 60) => 225.,
        Some(1 | 19 | 24 | 40) => 230.,
        Some(23) => 235.,
        Some(2..=4 | 17 | 26 | 30 | 32 | 34 | 36 | 61 | 63) => 240.,
        Some(43..=48) => 245.,
        _ => 250.,
    }
}

#[test]
fn stride_survives_weapon_changes_stops_and_wraps() {
    let mut gait = Stride::default();
    let mut phase = 0;
    for tick in 1..=16 {
        phase = gait.advance(tick, 64., 215., Some(7), false);
    }
    assert_eq!(phase, 25600);
    assert_eq!(gait.advance(17, 64., 0., Some(43), false), phase);
    assert_eq!(gait.advance(18, 64., 245., Some(43), false), 27200);
    assert_eq!(gait.advance(19, 64., 50., Some(9), true), 28000);
    assert_eq!(gait.advance(35, 64., 250., Some(515), false), 53600);
    assert_eq!(gait.advance(43, 64., 215., Some(7), false), 864);
}
