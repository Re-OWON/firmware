//! Slope tables of the generator's ramp (`Ramp` in the FPGA) from `mod_step`: one table per kind
//! of modulation, written to testdata/gen_ramp.txt; the FPGA test bench of the generator plays and
//! compares them.
use super::*;
use std::string::String;

/// Fraction bits of the slopes and the largest segment count (`Ramp`).
const STEP_FRACTION: u32 = 8;
const GAIN_FRACTION: u32 = 12;
const SEGMENTS_MAX: u32 = 128;

/// One modulation period cut into `segments` of a whole number of ms; `end` = the value the last
/// one leads to.
struct Case {
    g: Gen,
    m: GenMod,
    period_ms: u32,
    segments: u32,
    end: ModStep,
}

fn case(g: Gen, m: GenMod) -> Case {
    let c = cal();
    let (period_ms, segments, end) = match m.mode {
        ModMode::Sweep => {
            // the stop frequency: the carrier values there, at the amplitude of the sweep
            let stop = Gen { f_uhz: u64::from(m.f2_hz) * 1_000_000, ..g };
            let end = mod_step(&c, &stop, &GenMod::new(), mod_amplitude(&c, &g, &m), 0, 0);
            (m.sweep_ms, 128, end)
        }
        _ => (mod_rate_period_ms(m.rate_dhz()), 125, one_step(&c, &g, &m, 0, 0)),
    };
    assert!(segments <= SEGMENTS_MAX && period_ms.is_multiple_of(segments));
    Case { g, m, period_ms, segments, end }
}

/// The slope that brings `value` (with fraction bits) to `target` in `ticks` ticks. The rounding
/// error of a segment stays in `value` and so goes into the next slope.
fn slope(value: &mut i64, target: i64, fraction: u32, ticks: i64) -> i64 {
    let slope = (2 * ((target << fraction) - *value) + ticks).div_euclid(2 * ticks);
    *value += slope * ticks;
    slope
}

impl Case {
    fn at(&self, segment: u32) -> ModStep {
        if segment == self.segments {
            self.end
        } else {
            one_step(&cal(), &self.g, &self.m, self.period_ms / self.segments * segment, 0)
        }
    }

    /// Highest minus lowest `value` over the segment ends.
    fn span(&self, value: fn(&ModStep) -> i64) -> i64 {
        let ends = (0..=self.segments).map(|k| value(&self.at(k)));
        ends.clone().max().unwrap() - ends.min().unwrap()
    }

    /// The four words and the target of each segment. Every segment end is within 0.1 % of the span
    /// (the gain: and one unit).
    fn table(&self, ticks: u32) -> Vec<([u16; 4], ModStep)> {
        let start = self.at(0);
        let (mut step, mut gain) =
            ((start.phase as i64) << STEP_FRACTION, i64::from(start.gain) << GAIN_FRACTION);
        let (step_span, gain_span) = (self.span(|s| s.phase as i64), self.span(|s| s.gain.into()));
        (1..=self.segments)
            .map(|k| {
                let to = self.at(k);
                let s = slope(&mut step, to.phase as i64, STEP_FRACTION, ticks.into());
                let g = slope(&mut gain, to.gain.into(), GAIN_FRACTION, ticks.into());
                assert!(s.abs() < 1 << 39 && g.abs() < 1 << 23, "slope fits: {s} {g}");
                let step_error = (step >> STEP_FRACTION) - to.phase as i64;
                let gain_error = (gain >> GAIN_FRACTION) - i64::from(to.gain);
                assert!(step_error.abs() * 1000 <= step_span, "segment {k}: {step_error}");
                assert!(gain_error.abs() * 1000 <= gain_span + 1000, "segment {k}: {gain_error}");
                let mid = (s >> 32 & 0xFF) as u16 | ((g & 0xFF) as u16) << 8;
                ([s as u16, (s >> 16) as u16, mid, (g >> 8) as u16], to)
            })
            .collect()
    }
}

fn cases() -> [Case; 5] {
    [
        case(mg(10), sweep(25_000_000, 12_800, false)),
        case(mg(100), sweep(25_000_000, 12_800, true)),
        case(mg(10_000_000), sweep(1000, 12_800, true)),
        case(mg(1_000_000), am(1000, 1)),
        case(mg(10_000_000), fm(5_000_000, 1)),
    ]
}

#[test]
fn the_slope_table_reaches_mod_step_at_each_segment_end_for_any_tick_count() {
    // below 64 ticks per segment the slope of a 0..25 MHz log sweep can leave the 40 bits
    for ticks in [64, 100, 625, 2048] {
        for c in cases() {
            assert_eq!(c.table(ticks).len(), c.segments as usize);
        }
    }
}

#[test]
fn the_slope_tables_of_the_testbench_are_current() {
    const TICKS: u32 = 64;
    let mut out = String::from(
        "# Slope tables of the generator's ramp, written by mcu/scope-core/src/gen_mod/tests/ramp_table.rs;\n\
         # read by fpga/verify/gen/tb_gen.v. Sweep Lin, Log up, Log down, AM, FM; all numbers are hex.\n\
         # C segments ticks step gain step_span gain_span, then per segment S word0..word3 step gain (at its end)\n",
    );
    for c in cases() {
        let (start, table) = (c.at(0), c.table(TICKS));
        out += &format!(
            "C {:x} {TICKS:x} {:x} {:x} {:x} {:x}\n",
            c.segments,
            start.phase,
            start.gain,
            c.span(|s| s.phase as i64),
            c.span(|s| s.gain.into())
        );
        for (w, to) in table {
            out += &format!(
                "S {:x} {:x} {:x} {:x} {:x} {:x}\n",
                w[0], w[1], w[2], w[3], to.phase, to.gain
            );
        }
    }
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/gen_ramp.txt");
    if std::env::var_os("GEN_RAMP_WRITE").is_some() {
        std::fs::write(path, &out).expect("testdata/gen_ramp.txt");
    } else {
        assert!(
            std::fs::read_to_string(path).unwrap_or_default() == out,
            "testdata/gen_ramp.txt is out of date: GEN_RAMP_WRITE=1 rewrites"
        );
    }
}
