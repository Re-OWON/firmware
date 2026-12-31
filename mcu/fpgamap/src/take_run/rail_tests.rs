//! An overdriven channel through a start with the calibration of a scope and a whole take run.

use super::*;
use crate::acquire::Acquire;
use crate::acquire::Outcome as Start;
use crate::acquire::tests::{fpga, port};
use scope_core::autoset::{Autoset, Seen, Step};
use scope_core::channel::ChannelId;
use scope_core::fe::HalfMatch;
use scope_core::measure::{Kind, Update, value};

/// CH2 alone with an ADC trim of -3 ends at 115 codes, with 8 at 111: there it has no voltages
/// that look right, and AUTO goes to a larger range. A code below the rail is a signal: the rail is
/// at most one code before the end.
#[test]
fn a_channel_that_ends_early_by_its_trim_is_overdriven_at_its_end() {
    for (trim, end, below) in [(-3i16, 115i8, 114i8), (8, 111, 109), (-8, 111, 109)] {
        let mut s = setup();
        (s.ch[0].on, s.ch[1].on, s.trig_source) = (false, true, ChannelId::Ch2);
        let mut p = port();
        let one = HalfMatch::ONE as i16;
        p.cal.as_mut().unwrap().halves = [HalfMatch::measured(one, trim); 2];
        let mut a = Acquire::new();
        let mut bus = fpga();
        a.set_phase(&mut bus, 0);
        assert!(matches!(a.start(&mut bus, &p, &s), Start::Started));
        let view = RecordView { stopped: true, ..a.record() };
        for (code, overdriven) in [(end, true), (below, false)] {
            let square: Vec<i8> =
                (0..65536).map(|k| if k / 50 % 2 == 0 { code } else { -code }).collect();
            let (mut sh, _) = fresh();
            let mut m = model_of(&s, [&square, &square]);
            let record = RunRecord { setup: Some(&s), view };
            sh.start(&mut m, record, RunReads::default(), 0, Holder::TakeRun).unwrap();
            while sh.active() {
                sh.poll(&mut m, Some(&s), 0, view, &mut ());
            }
            let ch2 = sh.latest_meas(Some(&s), view).unwrap().ch[1];
            let u = Update::of(ch2.levels, ch2.timing, ch2.run_mean, Default::default()).unwrap();
            let volts = value(&u, &s, ChannelId::Ch2, Kind::PkPk);
            assert_eq!(volts.is_none(), overdriven, "trim {trim}, +-{code} codes: {volts:?}");
            assert!(value(&u, &s, ChannelId::Ch2, Kind::Freq).is_some());

            let seen = Seen { max: code, min: -code, milli_hz: Some(1_000_000) };
            let (mut auto, _) = Autoset::begin(&s, false);
            let next = match auto.step(&s, view.rail, [None, Some(seen)], 0) {
                Step::Again(n) | Step::Done(n, _) => n.ch[1].range,
            };
            // a clipped look goes a decade up, a seen height to the range it needs
            let up = next - s.ch[1].range;
            assert_eq!(up == 3, overdriven, "trim {trim}, +-{code} codes: {up} ranges up");
        }
    }
}
