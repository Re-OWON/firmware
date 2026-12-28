//! What the light of the Run/Stop key says on each screen: live (green) or held (red). Pure logic;
//! the fw calls `live` once per main-loop pass and owns the colours.
use scope_core::instrument::Mode;
use ui::screen::RunMarks;

/// The states the light follows, each from its owner.
#[derive(Clone, Copy)]
pub struct Facts {
    pub mode: Mode,
    /// The marks the top bar shows RUN / STOP from: light and screen cannot disagree.
    pub run: RunMarks,
    pub meter_hold: bool,
    pub generator_on: bool,
}

/// True = the instrument of the shown screen is live: the scope runs, the meter is not held, the
/// generator output is on.
pub fn live(facts: &Facts) -> bool {
    match facts.mode {
        Mode::Osc => facts.run.running(),
        Mode::Dmm => !facts.meter_hold,
        Mode::Gen => facts.generator_on,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wrong entry shows a green key on a stopped scope, a held reading or a dead output.
    #[test]
    fn the_light_is_live_by_the_state_of_the_shown_screen_alone() {
        for mode in [Mode::Osc, Mode::Dmm, Mode::Gen] {
            for bits in 0..16u8 {
                let [started, held, meter_hold, generator_on] =
                    [0, 1, 2, 3].map(|bit| bits >> bit & 1 != 0);
                let expected = match mode {
                    Mode::Osc => started && !held,
                    Mode::Dmm => !meter_hold,
                    Mode::Gen => generator_on,
                };
                let run = RunMarks { started, held, triggered: false };
                let facts = Facts { mode, run, meter_hold, generator_on };
                assert_eq!(live(&facts), expected, "{mode:?} {bits:04b}");
            }
        }
    }
}
