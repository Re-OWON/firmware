//! The trigger level of AUTO on narrow pulses, whose mean is near one of their ends.

use super::*;

/// The end of AUTO on pulses of `vpp_uv` from `dc_uv` up, high for `duty` of 1 ms, on CH1 or on
/// both channels.
fn auto_on_pulses(duty: f64, dc_uv: f64, vpp_uv: f64, both: bool) -> Setup {
    let sine = Input::sine(1e3, vpp_uv);
    let pulse = Input { logic: true, duty, dc_uv, ..sine };
    auto_with(&user_at(1_000_000, TB_DEFAULT, [true, both]), [pulse; 2]).0
}

/// Catches a level so near the base that no edge starts below the hysteresis: the pulses then run
/// across the screen. With one signal on both channels AUTO ends at a larger range, with other
/// positions, than the last pass measured at: the hysteresis is more uV there.
#[test]
fn a_narrow_pulse_triggers_at_the_range_auto_ends_with() {
    for duty in [0.01, 0.05, 0.95, 0.99] {
        for (vpp_uv, dc_uv) in [(3e6, -1.5e6), (3e6, 0.0), (300e3, -150e3), (3e6, 1e6)] {
            let [one, two] = [false, true].map(|both| auto_on_pulses(duty, dc_uv, vpp_uv, both));
            let at = std::format!("{} % {vpp_uv} uV on {dc_uv} uV: {one:?} {two:?}", duty * 100.0);
            assert!(one.ch[0].range > RANGE_MIN, "{at}");
            assert!(two.ch[0].range > one.ch[0].range && two.ch[0].pos != one.ch[0].pos, "{at}");
            for n in [one, two] {
                assert!(trigger_margin(&n, (dc_uv, dc_uv + vpp_uv)) >= 4.0, "{at}");
            }
        }
    }
}

/// Catches a level that leaves the middle of a common signal: the readout of a square around GND
/// shows about 0 V, off by the part of a period the record has more on one side.
#[test]
fn a_symmetric_signal_keeps_the_level_at_its_mean() {
    for vpp_uv in [300e3, 1e6, 3e6] {
        for both in [false, true] {
            let n = auto_on_pulses(0.5, -vpp_uv / 2.0, vpp_uv, both);
            assert!(n.trig_level_px.abs() <= 5, "{vpp_uv} uV: {n:?}");
        }
    }
}

/// Small pulses on a DC part, 2.5 to 12.5 codes tall at the V/div the DC part needs: AUTO ended
/// with a level that no edge passed, and the picture ran through.
#[test]
fn a_small_narrow_pulse_on_dc_triggers() {
    for (vpp_uv, dc_uv) in [(50e3, 1.5e6), (100e3, 1e6)] {
        for both in [false, true] {
            // not the noise of the scope: with that 50 mVpp alone can end without a trigger
            let sine = Input { noise: InputNoise::Codes(3), ..Input::sine(1e3, vpp_uv) };
            let inputs = [Input { logic: true, duty: 0.05, dc_uv, ..sine }; 2];
            let n = auto_with(&user_at(1_000_000, TB_DEFAULT, [true, both]), inputs).0;
            assert!(fires_in_record(&n, inputs), "{vpp_uv} uV, both {both}: {n:?}");
        }
    }
}
