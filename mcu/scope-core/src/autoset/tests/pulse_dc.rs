//! AUTO on narrow pulses on a DC part: the mean is near one end of the signal, not in its middle.

use super::*;

/// Pulses at 1 kHz between 0.5 V and 1.5 V (`dc_v` 1) or below GND (-1), high for `duty` of the
/// period.
fn pulses(duty: f64, dc_v: f64, noise_codes: u8) -> Input {
    let dc_uv = dc_v * 1e6 - 500e3;
    Input { logic: true, duty, dc_uv, noise_codes, ..Input::sine(1e3, 1e6) }
}

/// The start of the tests: 1 V/div, 1 ms/div.
fn end(input: Input, both: bool) -> (Setup, u8) {
    let (n, passes, _) = auto_with(&user_at(1_000_000, TB_DEFAULT, [true, both]), [input; 2]);
    (n, passes)
}

/// The pulse on both channels. Sized around its mean it fits a V/div where its top clips: AUTO goes
/// between that one and 1 V/div until no pass is left, and ends with the top off the screen or two
/// V/div for one signal, at the timebase it started from.
#[test]
fn a_narrow_pulse_on_dc_ends_complete_at_one_range_on_both_channels() {
    for (duty, dc_v) in [(0.05, 1.0), (0.05, -1.0), (0.95, 1.0), (0.95, -1.0)] {
        for noise in [0, 3] {
            let (n, passes) = end(pulses(duty, dc_v, noise), true);
            let at = std::format!("{duty} on {dc_v} V, noise {noise}: {passes} passes {n:?}");
            assert_eq!(n.ch.map(|c| c.range), [range_of(500_000); 2], "{at}");
            assert_eq!(n.tb, Tb::Us200, "{at}");
            let uv = (dc_v * 1e6 - 500e3, dc_v * 1e6 + 500e3);
            assert!(shown_apart(&n, [uv; 2]) && passes < MAX_PASSES, "{at}");
        }
    }
}

/// The pulse on one channel. Around its mean it is shown at one edge of the screen, or beyond it.
#[test]
fn a_narrow_pulse_on_dc_alone_ends_in_the_middle_of_the_screen() {
    for (duty, dc_v) in [(0.05, 1.0), (0.05, -1.0), (0.95, 1.0), (0.95, -1.0)] {
        let (n, passes) = end(pulses(duty, dc_v, 3), false);
        let at = std::format!("{duty} on {dc_v} V: {passes} passes {n:?}");
        let code_uv = f64::from(vdiv_uv(n.ch[0].range)) / f64::from(PX_PER_DIV);
        let middle_px = dc_v * 1e6 / code_uv + f64::from(n.ch[0].pos);
        assert!(middle_px.abs() <= 3.0 && n.tb == Tb::Us200, "{middle_px} px, {at}");
    }
}
