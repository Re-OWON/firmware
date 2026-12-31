//! Host tests of the SCPI tree (app/src/scpi_tree/): one test per node group, the number formats,
//! the change bits.
extern crate std;
use scope_core::timebase::Tb;
use std::format;
use std::string::String;
use std::vec::Vec;

use crate::command::App;
use crate::scpi_tree::{
    Facts, Instrument, Mode, Need, Op, Remote, ScreenRead, SegFacts, Suspended,
};
use scope_core::acq::Depth;
use scope_core::setup::Setup;
use scpi::test_support::Sink;
use scpi::{Item, Run, Transport};
use ui::gen_screen::{Field, Kind};
use ui::menu::Setting;

mod bench;
mod dmm_sets;
mod paged;

/// No two sibling keywords share a long or short form (the first match would hide one).
fn forms_collide(nodes: &[scpi::Node<Instrument>], path: &str, found: &mut Vec<String>) {
    let forms = |k: &str| {
        let short = k.bytes().take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit()).count();
        [k.to_ascii_uppercase(), k[..short].to_ascii_uppercase()]
    };
    for (i, a) in nodes.iter().enumerate() {
        for b in &nodes[i + 1..] {
            if forms(a.keyword).iter().any(|f| forms(b.keyword).contains(f)) {
                found.push(format!("{path}: {} / {}", a.keyword, b.keyword));
            }
        }
        forms_collide(a.item.children(), &format!("{path}:{}", a.keyword), found);
    }
}

/// A value beyond the f64 range is no error: it picks the end of the table.
#[test]
fn a_scale_beyond_the_f64_range_picks_the_end_of_the_table() {
    let mut b = Bench::new();
    b.run(":HORizontal:SCALe 1e3");
    let top = b.run(":HORizontal:SCALe?");
    b.run("*ESR?"); // reads and clears the power-on bit
    b.run(":HORizontal:SCALe 1e-9");
    let bottom = b.run(":HORizontal:SCALe?");
    b.run(":HORizontal:SCALe 1e400");
    assert_eq!((b.run(":HORizontal:SCALe?"), b.run("*ESR?")), (top, "0".into()));
    b.run(":HORizontal:SCALe 1e-400");
    assert_eq!((b.run(":HORizontal:SCALe?"), b.run("*ESR?")), (bottom, "0".into()));
}

/// A scale past either end of the 35 steps (above 1000 s/div, below 5 ns/div) is the nearest end
/// step, without an error.
#[test]
fn a_scale_past_the_slowest_or_the_fastest_step_sets_that_step() {
    let mut b = Bench::new();
    b.run("*ESR?"); // reads and clears the power-on bit
    for (text, want) in [("1e4", Tb::SLOWEST), ("1e-10", Tb::FASTEST), ("2e3", Tb::SLOWEST)] {
        b.run(":HORizontal:SCALe 1ms");
        b.run(&format!(":HORizontal:SCALe {text}"));
        assert_eq!((b.app.user.tb, b.run("*ESR?")), (want, "0".into()), "{text}");
    }
}

#[test]
fn sibling_keywords_have_unique_forms() {
    let mut found = Vec::new();
    forms_collide(&crate::scpi_tree::TREE, "", &mut found);
    assert!(found.is_empty(), "{found:?}");
    let mut b = Bench::new();
    assert_eq!(b.run(":MODEL?"), "HDS272SE_1");
    assert_eq!(b.run(":MODe?"), "OSC");
}

use bench::{Bench, change};

/// `*IDN?` gives the name of the model, `:MODel?` its tag; the `:SYSTem:VERSion?` reply. The
/// installer and the host tools find the HDS307S by its `*IDN?` text.
#[test]
fn identify_gives_the_name_and_model_the_tag() {
    let mut b = Bench::new();
    assert_eq!(b.run(":MODel?"), "HDS272SE_1");
    assert_eq!(b.run("*IDN?"), "OWON,HDS307S,0001,Re:OWON-v1");
    assert_eq!(b.run(":SYSTem:VERSion?"), "1999.0");
    for (tag, name) in [
        ("HDS242_1", "HDS242"),
        ("HDS242S_1", "HDS242S"),
        ("HDS272_1", "HDS272"),
        ("HDS272S_1", "HDS272S"),
        ("HDS2102_LS", "HDS2102"),
        ("HDS2102S_LS", "HDS2102S"),
        ("HDS2102SE_LS", "HDS310S"),
        ("HDS2202_LS", "HDS2202"),
        ("HDS2202S_LS", "HDS2202S"),
        ("HDS2202SE_LS", "HDS3202S"),
        ("HDS2102S_1", "unknown model"),
    ] {
        b.i = crate::scpi_tree::Instrument::new("v1", scope_core::model::Model::of_tag(tag), "1");
        assert_eq!(b.run(":MODel?"), tag);
        assert_eq!(b.run("*IDN?"), std::format!("OWON,{name},1,Re:OWON-v1"));
    }
    b.no_error();
}

#[test]
fn current_probe_options_and_unit() {
    let mut b = Bench::new();
    b.set_menu(Setting::Ch1Probe, 0);
    b.run(":CH1:PROB 10MVA");
    assert_eq!(b.app.settings.values()[Setting::Ch1Probe as usize], 3);
    assert_eq!(b.run(":CH1:PROB?;PROB:UNIT?"), "10MVA;A");
    assert_eq!(b.run(":CH1:SCAL?"), "1e+02"); // 1 V/div at the BNC = 100 A/div (100 A per volt)
    assert_eq!(b.run(":CH2:PROB:UNIT?"), "V");
    b.run(":CH1:PROB:UNIT V");
    assert_eq!(b.run(":CH1:PROB?;PROB:UNIT?"), "1X;V");
    b.run(":CH2:PROB:UNIT A");
    assert_eq!(b.run(":CH2:PROB?;PROB:UNIT?"), "1000MVA;A");
    b.no_error();
}

#[test]
fn channel_nodes() {
    let mut b = Bench::new();
    b.set_menu(Setting::Ch1Probe, 0); // 1X
    assert_eq!(b.run(":CH1:DISP?;COUP?;BAND?;PROB?;PROB:UNIT?"), "ON;DC;OFF;1X;V");
    assert_eq!(b.run(":CH1:SCAL?"), "1e+00"); // range 10 = 1 V/div
    b.run(":CH1:SCAL 500mV");
    assert_eq!(b.app.user.ch[0].range, 9);
    assert_eq!(b.take_changes(), change::SETUP);
    assert_eq!(b.run(":CH1:SCALe?"), "5e-01");
    // 10X: the tip scale is ten times the range; a set picks the range for the tip value.
    b.run(":CH1:PROB 10X");
    assert_eq!(b.app.settings.values()[Setting::Ch1Probe as usize], 1);
    assert_eq!(b.run(":CH1:SCAL?"), "5e+00");
    b.run(":CH1:SCAL 2");
    assert_eq!(b.app.user.ch[0].range, 8);
    // Nearest on a log scale: 0.7 V at 1X -> 0.5 (ratio 1.4) rather than 1 (ratio 1.43).
    b.run(":CH1:PROB 1X;:CH1:SCAL 0.7");
    assert_eq!(b.app.user.ch[0].range, 9);
    b.run(":CH2:OFFS 2");
    assert_eq!(b.app.user.ch[1].pos, 50);
    assert_eq!(b.run(":CH2:OFFS?"), "2.00");
    b.run(":CH2:OFFS -10");
    assert_eq!(b.run(":CH2:OFFS?"), "-3.00");
    b.run(":CH2:DISP OFF;COUP AC;BAND ON");
    assert!(!b.app.user.ch[1].on);
    assert_eq!(b.app.user.ch[1].coupling, scope_core::fe::Coupling::Ac);
    assert!(b.app.user.bw_limit[1]);
    assert_eq!(b.run(":CH2:DISP?;COUP?;BAND?"), "OFF;AC;ON");
    b.run(":CH2:DISP 1");
    assert!(b.app.user.ch[1].on);
    b.no_error();
    b.run(":CH1:PROB:UNIT W");
    assert!(b.err().starts_with("-224,"));
    b.run(":CH1:SCAL 0");
    assert!(b.err().starts_with("-222,"));
}

#[test]
fn horizontal_and_acquire() {
    let mut b = Bench::new();
    b.run(":HOR:SCAL 1ms");
    assert_eq!(b.app.user.tb, Tb::Ms1);
    assert_eq!(b.run(":HOR:SCAL?"), "1e-03");
    b.run(":HOR:OFFS 1");
    assert_eq!(b.app.user.h_pos_ps, 1_000_000_000);
    assert_eq!(b.run(":HOR:OFFS?"), "1.00");
    b.run(":HOR:SCAL 5ns");
    assert_eq!(b.run(":HOR:SCAL?"), "5e-09");
    b.run(":HORizontal:COUNter ON;REFResh LOW;XY ON");
    assert_eq!(b.run(":HOR:COUN?;REFR?;XY?"), "ON;LOW;ON");
    b.take_changes();
    b.run(":ACQ:DEPM 8K;MOD PEAK");
    assert_eq!(b.app.user.depth, Depth::K8);
    assert_eq!(b.take_changes(), change::MENU | change::SETUP);
    assert_eq!(b.run(":ACQuire:DEPMem?;MODe?"), "8K;PEAK");
    b.no_error();
}

/// Unit (documents cause 2 of the h-pos row): at 200 us/div, 4K, both channels (250 samples per div
/// = 1.25 MSa/s: zip 10 x 25 px/div, trigger sample 2000, window half span 1500) the read-out
/// window can move 500 samples left of centre in the centred record, so :HOR:OFFS 2 is kept
/// (Window::h_range_ps): beyond that pan range the record's pre/post split moves the trigger, so 2
/// div is kept and the clamp is the range: trigger sample 2000 (the record centre, map 3.0) + split
/// max 1993 (scope-core setup.rs: split in [-2000, 1993] at K4 DUAL) = 3993, window at the record
/// start = 2493 samples = +9.972 div; trigger sample 0 with the window at the record end = -2500
/// samples = -10 div.
#[test]
fn horizontal_offset_clamps_to_the_record() {
    let mut b = Bench::new();
    assert_eq!(b.run(":HOR:SCAL 200us;:ACQ:DEPM 4K;:CH2:DISP ON;:HOR:OFFS 2;:HOR:OFFS?"), "2.00");
    assert_eq!(b.app.user.h_pos_ps, 400_000_000);
    b.run(":HOR:OFFS 50");
    assert_eq!(b.app.user.h_pos_ps, 1_994_400_000);
    assert_eq!(b.run(":HOR:OFFS?"), "9.97");
    b.run(":HOR:OFFS -50");
    assert_eq!(b.app.user.h_pos_ps, -2_000_000_000);
    assert_eq!(b.run(":HOR:OFFS?"), "-10.00");
    b.no_error();
}

#[test]
fn trigger_nodes() {
    let mut b = Bench::new();
    b.set_menu(Setting::Ch1Probe, 0);
    assert_eq!(
        b.run(":TRIG:STAT?;EDG?;EDG:SOUR?;:TRIG:COUP?;SWE?;SOUR?"),
        "AUTO;RISe;CH1;DC;AUTo;CH1"
    );
    b.run(":TRIG:EDG FALL;:TRIG:SING:EDG:SOUR CH2;:TRIG:SWE SING;COUP AC");
    assert_eq!(b.run(":TRIG:SINGle:EDGe?;:TRIG:SOUR?;SWE?;COUP?"), "FALL;CH2;SINGle;AC");
    assert_eq!(b.app.user.trig_source as u8, 1);
    assert!(b.app.user.trig_ac);
    assert_eq!(b.app.user.sweep, scope_core::acq::Sweep::Single);
    b.run(":TRIG:SOUR CH1;COUP DC");
    assert_eq!(b.run(":TRIG:EDG:LEV?"), "0.00V");
    // 1 V/div: 0.5 V = 12.5 px -> 13 px = 0.52 V.
    b.run(":TRIG:EDG:LEV 0.5");
    assert_eq!(b.app.user.trig_level_px, 13);
    assert_eq!(b.run(":TRIG:EDG:LEV?"), "520mV");
    b.run(":TRIG:EDG:LEV -40mV");
    assert_eq!(b.app.user.trig_level_px, -1);
    assert_eq!(b.run(":TRIG:EDG:LEV?"), "-40.0mV");
    // Clamped to the level span (4 div above / below the marker).
    b.run(":TRIG:EDG:LEV 100");
    assert_eq!(b.app.user.trig_level_px, 100);
    b.no_error();
}

#[test]
fn measurement_nodes() {
    let mut b = Bench::new();
    assert_eq!(b.run(":MEAS:CH1:FREQ?;:MEAS:CH2:RMS?"), "9.91e37;9.91e37");
    b.run(":MEAS:DISP ON");
    assert_eq!(b.app.settings.values()[Setting::MeasureOn as usize], 1);
    assert_eq!(b.run(":MEASurement:DISPlay?"), "ON");
    b.run(":MEAS:CH1:MAX 1");
    assert!(b.err().starts_with("-113,"));
}

/// The six level items of the Math stream answer in the unit of the choice (AxB at 1 V/div: 1 V^2
/// per div); no value while the Measure Source is a channel, without a Math run, after a `*RST`.
#[test]
fn math_level_items_answer_only_with_measure_source_math() {
    use scope_core::meas_stream::SignalLevels;
    use scope_core::measure::{Kind, Value, math_value};
    static RUN: fpgamap::take_run::MathMeas = fpgamap::take_run::MathMeas {
        run: fpgamap::take_run::RunMeas {
            levels: Some(SignalLevels {
                n: 1000,
                min: -50,
                max: 75,
                top: 50,
                base: -25,
                rest: None,
                sum: 10_000,
                sq: 400_000,
                tone: None,
                rail: scope_core::meas_stream::Rail::HIGHEST,
            }),
            timing: None,
            run_mean: None,
        },
        at_rail: false,
        variances: [0; 2],
        power: None,
    };
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    for ch in &mut setup.ch {
        (ch.on, ch.pos, ch.range) = (true, 0, 10); // 1 V/div at the BNC
    }
    b.app.acq_setup = Some(setup);
    b.facts.math = Some(&RUN);
    let ask = |b: &mut Bench| {
        ["MAX", "MIN", "PKPK", "VAMP", "AVERage", "RMS"]
            .map(|item| b.run(&std::format!(":MEASurement:MATH:{item}?")))
    };
    let none = ["9.91e37"; 6];
    for probe in [Setting::Ch1Probe, Setting::Ch2Probe] {
        b.app.settings.set(probe, 0); // 1X
    }
    b.app.settings.set_math(3);
    assert_eq!(ask(&mut b), none, "the Source is CH1");
    b.app.settings.set(Setting::MeasureSource, scope_core::user::MEASURE_SOURCE_MATH);
    let u =
        scope_core::measure::Update::of(RUN.run.levels, None, None, Default::default()).unwrap();
    let unit = b.app.settings.math_unit(&setup).unwrap();
    let got = ask(&mut b);
    assert_eq!(got[0], "3.0000e+00", "75 codes = 3 div");
    for (text, kind) in
        got.iter().zip([Kind::Max, Kind::Min, Kind::PkPk, Kind::Amp, Kind::Mean, Kind::Rms])
    {
        let Some(Value::Product(n)) = math_value(&u, &setup, unit, kind) else {
            panic!("{kind:?} is a product")
        };
        let (want, got) = (n as f64 / 1e9, text.parse::<f64>().unwrap());
        assert!((got - want).abs() <= want.abs() * 1e-4, "{kind:?} {got} {want}");
    }
    b.facts.math = None;
    assert_eq!(ask(&mut b), none, "no Math run");
    b.facts.math = Some(&RUN);
    assert_eq!(b.run("*RST;:MEASurement:MATH:MAX?"), "9.91e37");
}

/// With Measure Source Math the time items answer what the screen shows for them.
#[test]
fn math_time_items_answer_the_shown_values() {
    use crate::readout_view::{MEAS_SHOW_MS, ReadoutShown};
    use scope_core::meas_stream::{SignalLevels, Sums, TimingResult};
    use scope_core::measure::{Kind, Value};
    const fn steps(n: i64) -> Sums {
        Sums { sum: n * 256, count: 1 }
    }
    // period 40 steps, high 13, low 27, rise 4, fall 6, three rising edges
    static RUN: fpgamap::take_run::MathMeas = fpgamap::take_run::MathMeas {
        run: fpgamap::take_run::RunMeas {
            levels: Some(SignalLevels {
                n: 1000,
                min: -50,
                max: 75,
                top: 50,
                base: -25,
                rest: None,
                sum: 10_000,
                sq: 400_000,
                tone: None,
                rail: scope_core::meas_stream::Rail::HIGHEST,
            }),
            timing: Some(TimingResult {
                rising: 3,
                first_rise: 0,
                last_rise: 2 * 40 * 256,
                high: steps(13),
                low: steps(27),
                rise: steps(4),
                fall: steps(6),
                no_period: None,
            }),
            run_mean: None,
        },
        at_rail: false,
        variances: [0; 2],
        power: None,
    };
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    for ch in &mut setup.ch {
        (ch.on, ch.pos, ch.range) = (true, 0, 10); // 1 V/div at the BNC
    }
    b.app.acq_setup = Some(setup);
    b.facts.math = Some(&RUN);
    b.app.settings.set_math(1);
    b.run(":MEASurement:DISPlay ON;:MEASurement:SOURce MATH");
    for (item, kind) in [
        ("FREQuency", Kind::Freq),
        ("PERiod", Kind::Period),
        ("RTime", Kind::Rise),
        ("FTime", Kind::Fall),
        ("PWIDth", Kind::PosWidth),
        ("NWIDth", Kind::NegWidth),
        ("PDUTy", Kind::Duty),
    ] {
        b.app.settings.choose_measures(1 << kind.index());
        let mut screen = ReadoutShown::new();
        let s = &b.app.settings;
        screen.readout(s, &b.app.meas_last, Some(&RUN), &setup, MEAS_SHOW_MS, true);
        let shown = match screen.meas().values[kind.index()] {
            Some(Value::MilliHz(n)) => n as f64 / 1e3,
            Some(Value::Ps(n)) => n as f64 / 1e12,
            Some(Value::Permille(n)) => n as f64 / 10.0,
            v => panic!("{item}: the screen shows {v:?}"),
        };
        let text = b.run(&std::format!(":MEASurement:MATH:{item}?"));
        let got = text.parse::<f64>().unwrap_or_else(|_| panic!("{item} answers {text:?}"));
        assert!((got - shown).abs() <= shown * 1e-4, "{item} {got}, the screen {shown}");
    }
    b.no_error();
}

/// The apparent power and the power factor of 1 V RMS in CH1 and 1 V RMS of a current probe in CH2:
/// numbers in VA and as a plain ratio, no value with two voltages, and no node under a channel.
#[test]
fn math_power_items_answer_for_a_voltage_and_a_current() {
    use scope_core::meas_stream::{SignalLevels, TimingResult};
    use scope_core::measure::{StatsRaw, Update};
    // a square wave of +-1 div: mean square 625 codes, 10 full periods
    const SQUARE: SignalLevels = SignalLevels {
        n: 1000,
        min: -25,
        max: 25,
        top: 25,
        base: -25,
        rest: None,
        sum: 0,
        sq: 625_000,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    // the product of both, mean 24.5 of 25 codes
    static RUN: fpgamap::take_run::MathMeas = fpgamap::take_run::MathMeas {
        run: fpgamap::take_run::RunMeas {
            levels: Some(SignalLevels { sum: 24_500, ..SQUARE }),
            timing: None,
            run_mean: None,
        },
        at_rail: false,
        variances: [0; 2],
        power: Some(scope_core::measure::Power { rms: [25_000; 2], mean: 24_500, seq: 1 }),
    };
    let timing = TimingResult { rising: 11, last_rise: 10 * 100 * 256, ..Default::default() };
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    for ch in &mut setup.ch {
        (ch.on, ch.pos, ch.range) = (true, 0, 10); // 1 V/div at the BNC
    }
    b.app.acq_setup = Some(setup);
    b.app.meas_last =
        [(); 2].map(|()| Update::of(Some(SQUARE), Some(timing), None, StatsRaw::default()));
    b.facts.math = Some(&RUN);
    b.app.settings.set(Setting::Ch1Probe, 0); // 1X
    b.app.settings.set(Setting::Ch2Probe, 5); // a current probe of 1 V/A
    b.app.settings.set_math(3);
    b.app.settings.set(Setting::MeasureSource, scope_core::user::MEASURE_SOURCE_MATH);
    const ASK: &str = ":MEAS:MATH:APP?;:MEASurement:MATH:PFACtor?";
    assert_eq!(b.run(ASK), "1.0000e+00;9.8000e-01");
    b.app.settings.set(Setting::Ch2Probe, 0);
    assert_eq!(b.run(ASK), "9.91e37;9.91e37", "two voltages");
    b.no_error();
    b.run(":MEAS:CH1:PFAC?");
    assert!(b.err().starts_with("-113,"));
}

/// Every one of the 16 `:MEASurement` items answers in SI units at the probe tip, each with a
/// number of its own formula: 1 V/div = 25 codes of 40 mV, a time of N steps = N / rate seconds.
/// CH2 at 2 V/div and 10X reads 20 times the level items of CH1, the same time items, and the pair
/// items follow both channels' scale.
#[test]
#[expect(
    clippy::needless_range_loop,
    reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
)]
fn measurement_items_answer_in_si_units() {
    use scope_core::meas_stream::{SignalLevels, Sums, TimingResult};
    use scope_core::measure::{StatsRaw, Update};
    use scope_core::tone::Bin;
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    for c in 0..2 {
        setup.ch[c].on = true;
        setup.ch[c].pos = 0;
        setup.ch[c].range = 10; // 1 V/div at the BNC
    }
    b.app.acq_setup = Some(setup);
    let rate = setup.acq().derive().rate_milli_sps() as f64 / 1000.0; // Sa/s
    let step = core::num::NonZeroU32::new(scope_core::bode::step_of(
        10_000_000_000,
        setup.acq().derive().rate_milli_sps(),
    ))
    .unwrap();
    // 1000 samples: top 50, base -25, max 75, min -50, mean 10 codes (sum 10 000), mean square 400
    // (sq 400 000)
    let mut levels = SignalLevels {
        n: 1000,
        min: -50,
        max: 75,
        top: 50,
        base: -25,
        rest: None,
        sum: 10_000,
        sq: 400_000,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    // period 40 steps, high 13, low 27, rise 4, fall 6, three rising edges
    let sums = |steps: i64| Sums { sum: steps * 256, count: 1 };
    let t = TimingResult {
        rising: 3,
        first_rise: 0,
        last_rise: 2 * 40 * 256,
        high: sums(13),
        low: sums(27),
        rise: sums(4),
        fall: sums(6),
        no_period: None,
    };
    let upd = |levels| Update::of(Some(levels), Some(t), None, StatsRaw::default());
    // CH2 half the amplitude of CH1 at 90 degrees ahead (re, im of the 10 kHz bin)
    let bin = |re, im| Some(Bin { re, im, step });
    let num = |b: &mut Bench, q: &str| -> f64 {
        b.run(q).parse::<f64>().unwrap_or_else(|_| panic!("{q} is no number"))
    };
    let near = |b: &mut Bench, q: &str, want: f64, tol: f64| {
        let got = num(b, q);
        assert!(
            (got - want).abs() <= tol * want.abs().max(1e-12) + 1e-12,
            "{q} = {got}, want {want}"
        );
    };
    // channel, level factor, GAIN in dB
    let scenes: [(usize, f64, f64); 2] = [(0, 1.0, 13.98), (1, 20.0, 20.0)];
    b.run(":CH1:PROBe 1X;:CH2:PROBe 10X");
    levels.tone = bin(16384, 0);
    let l1 = levels;
    levels.tone = bin(0, 8192);
    let l2 = levels;
    for (c, k, gain_db) in scenes {
        let mut s = setup;
        s.ch[1].range = if c == 1 { 11 } else { 10 }; // 2 V/div at the BNC
        b.app.acq_setup = Some(s);
        b.app.meas_last = [upd(l1), upd(l2)];
        let n = c + 1;
        let q = |item: &str| std::format!(":MEAS:CH{n}:{item}?");
        // the levels of the channel: codes x 40 mV x V/div factor x probe (CH2: 2 V/div x 10X = 20)
        near(&mut b, &q("MAX"), 3.0 * k, 1e-4);
        near(&mut b, &q("MIN"), -2.0 * k, 1e-4);
        near(&mut b, &q("PKPK"), 5.0 * k, 1e-4);
        near(&mut b, &q("VAMP"), 3.0 * k, 1e-4);
        near(&mut b, &q("AVERage"), 0.4 * k, 1e-4);
        near(&mut b, &q("RMS"), 0.8 * k, 1e-4);
        // the times: steps / rate; the frequency: rate / period steps
        near(&mut b, &q("FREQuency"), rate / 40.0, 1e-4);
        near(&mut b, &q("PERiod"), 40.0 / rate, 1e-4);
        near(&mut b, &q("PWIDth"), 13.0 / rate, 1e-4);
        near(&mut b, &q("NWIDth"), 27.0 / rate, 1e-4);
        near(&mut b, &q("RTime"), 4.0 / rate, 1e-4);
        near(&mut b, &q("FTime"), 6.0 / rate, 1e-4);
        // the pair items: CH2 against CH1, 20 log10 (0.5 x 10 X x its V/div in 1 V steps) dB, +90
        // deg, a quarter of the 100 us period early
        near(&mut b, &q("GAIN"), gain_db, 0.1 / gain_db.abs());
        near(&mut b, &q("PHASe"), 90.0, 0.02);
        near(&mut b, &q("DELay"), -25e-6, 0.04);
        // duty in percent: 13 / 40 steps = 32.5 % (the mean widths round to a permille: 325)
        near(&mut b, &q("PDUTy"), 32.5, 1e-3);
    }
    b.no_error();
}

/// Gain, Phase, Delay (CH2 against CH1 from the tone bins, whatever the channel node) and PDUTy
/// (percent) read like the other items; no bin / no timing = 9.91e37.
#[test]
fn measurement_pair_and_duty_nodes() {
    use scope_core::meas_stream::{SignalLevels, Sums, TimingResult};
    use scope_core::measure::{StatsRaw, Update};
    use scope_core::tone::Bin;
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    setup.ch[0].on = true;
    setup.ch[1].on = true;
    b.app.acq_setup = Some(setup);
    let step = core::num::NonZeroU32::new(scope_core::bode::step_of(
        10_000_000_000,
        setup.acq().derive().rate_milli_sps(),
    ))
    .unwrap();
    let upd = |re, im, timing| {
        let levels = SignalLevels {
            n: 1000,
            min: -10,
            max: 10,
            top: 8,
            base: -8,
            rest: None,
            sum: 0,
            sq: 0,
            tone: Some(Bin { re, im, step }),
            rail: scope_core::meas_stream::Rail::HIGHEST,
        };
        Some(Update {
            aliased: false,
            aliased_in_math: false,
            levels,
            timing,
            run_mean: None,
            stats: StatsRaw::default(),
        })
    };
    let num = |b: &mut Bench, q: &str| b.run(q).parse::<f64>().unwrap();
    b.run(":MEAS:CH2:PDUT?");
    assert!(!b.i.pair_asked, "a single-channel item does not ask for the tone bin");
    assert_eq!(
        b.run(":MEAS:CH1:GAIN?;:MEAS:CH2:PHAS?;:MEAS:CH1:DEL?;:MEAS:CH2:PDUT?"),
        "9.91e37;9.91e37;9.91e37;9.91e37"
    );
    assert!(b.i.pair_asked, "GAIN? asks the fw to bin the generator tone (App::tone_uhz)");
    b.run("*RST");
    assert!(!b.i.pair_asked, "*RST clears the ask");
    b.run(":MEAS:CH1:PHAS?");
    assert!(b.i.pair_asked);
    // SIN 10 kHz on both channels, the same amplitude, in phase: 0 dB, 0 deg, 0 s
    b.app.meas_last = [upd(16384, 0, None), upd(16384, 0, None)];
    assert!(num(&mut b, ":MEASurement:CH1:GAIN?").abs() <= 0.5);
    assert!(num(&mut b, ":MEASurement:CH1:PHASe?").abs() <= 2.0);
    assert!(num(&mut b, ":MEASurement:CH1:DELay?").abs() <= 1e-6);
    assert_eq!(
        b.run(":MEAS:CH2:GAIN?"),
        b.run(":MEAS:CH1:GAIN?"),
        "the pair items do not depend on the channel node"
    );
    // CH2 half the amplitude, 90 degrees ahead: -6.02 dB, +90 deg, -25 us (a quarter of the 100 us
    // period)
    b.app.meas_last = [upd(16384, 0, None), upd(0, 8192, None)];
    assert!((num(&mut b, ":MEAS:CH1:GAIN?") + 6.02).abs() <= 0.1);
    assert!((num(&mut b, ":MEAS:CH1:PHAS?") - 90.0).abs() <= 1.0);
    assert!((num(&mut b, ":MEAS:CH1:DEL?") + 25e-6).abs() <= 1e-6);
    // a channel off: no value
    setup.ch[1].on = false;
    b.app.acq_setup = Some(setup);
    assert_eq!(b.run(":MEAS:CH1:GAIN?"), "9.91e37");
    // PULS duty 25 %: high 25 steps, low 75 steps of 1/256
    let sums = |n: i64| Sums { sum: n * 256, count: 1 };
    let t = TimingResult {
        rising: 2,
        first_rise: 0,
        last_rise: 25600,
        high: sums(25),
        low: sums(75),
        rise: sums(1),
        fall: sums(1),
        no_period: None,
    };
    b.app.meas_last = [upd(16384, 0, Some(t)), None];
    assert!((num(&mut b, ":MEAS:CH1:PDUTy?") - 25.0).abs() <= 1.0);
    assert_eq!(b.run(":MEAS:CH2:PDUTy?"), "9.91e37");
    b.no_error();
}

/// An edge shorter than two sample intervals answers them, the limit the screen shows with "<": its
/// own time would read as a measured rise time. A longer edge answers its time, and so does a short
/// pulse.
#[test]
fn an_edge_too_short_for_the_record_answers_the_limit() {
    use scope_core::meas_stream::{SignalLevels, Sums, TimingResult};
    use scope_core::measure::{StatsRaw, Update};
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    setup.ch[0].on = true;
    b.app.acq_setup = Some(setup);
    let sample_s = setup.acq().derive().sample_ps() as f64 / 1e12;
    let levels = SignalLevels {
        n: 1000,
        min: -50,
        max: 50,
        top: 50,
        base: -50,
        rest: None,
        sum: 0,
        sq: 400_000,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    // in 1/256 sample intervals
    let one = |sum: i64| Sums { sum, count: 1 };
    let t = TimingResult {
        rising: 2,
        first_rise: 0,
        last_rise: 40 * 256,
        high: one(256),
        low: one(39 * 256),
        rise: one(128),
        fall: one(3 * 256),
        no_period: None,
    };
    b.app.meas_last = [Update::of(Some(levels), Some(t), None, StatsRaw::default()), None];
    for (item, samples) in [("RTime", 2.0), ("FTime", 3.0), ("PWIDth", 1.0)] {
        let got: f64 = b.run(&std::format!(":MEAS:CH1:{item}?")).parse().unwrap();
        assert!((got / (samples * sample_s) - 1.0).abs() < 1e-3, "{item} = {got}");
    }
    b.no_error();
}

/// `:FUNCtion FILE1..FILE8` select the file slots (Type ARB1..ARB8 = 16..23) and `:FUNCtion?`
/// prints FILE<n>; the built-in arbs keep their names.
#[test]
fn function_file_slots() {
    let mut b = Bench::new();
    for n in 1..=8 {
        b.run(&std::format!(":FUNCtion FILE{n}"));
        assert_eq!(
            (b.app.gen.kind, b.app.gen.get(Field::Type), b.app.gen.file_slot()),
            (Kind::Arb, 15 + n, Some(n as u8))
        );
        assert_eq!(b.run(":FUNCtion?"), std::format!("FILE{n}"));
    }
    b.run(":FUNCtion X2");
    assert_eq!((b.app.gen.get(Field::Type), b.app.gen.file_slot()), (15, None));
    assert_eq!(b.run(":FUNCtion?"), "X2");
    b.run(":FUNCtion FILE9");
    assert!(b.err().starts_with("-224,"), "FILE9 is no function");
    assert_eq!(b.app.gen.get(Field::Type), 15);
}

/// `:FUNCtion UART / LIN / CAN / BITS2 / BITS4` select the serial test frames (Type 24..28,
/// frequency = the pattern's table_hz) and `:FUNCtion?` returns the name.
#[test]
fn function_serial_frames() {
    let mut b = Bench::new();
    for (name, ty, hz, p) in [
        ("UART", 24, 100, 0),
        ("LIN", 25, 100, 1),
        ("CAN", 26, 1000, 3),
        ("BITS2", 27, 100, 2),
        ("BITS4", 28, 1000, 4),
    ] {
        b.run(&std::format!(":FUNCtion {name}"));
        assert_eq!(
            (b.app.gen.kind, b.app.gen.get(Field::Type), b.app.gen.file_slot()),
            (Kind::Arb, ty, None)
        );
        assert_eq!(
            (b.app.gen.gen().shape, b.app.gen.f_uhz()),
            (scope_core::gen::Shape::Bits(p), hz * 1_000_000)
        );
        assert_eq!(b.run(":FUNCtion?"), name);
    }
    b.run(":FUNCtion LN");
    assert_eq!((b.app.gen.get(Field::Type), b.run(":FUNCtion?").as_str()), (14, "LN"));
}

#[test]
fn generator_nodes() {
    let mut b = Bench::new();
    assert_eq!(b.run(":FUNC?"), "SINe");
    b.run(":FUNC SQU");
    assert_eq!(b.app.gen.kind, Kind::Square);
    assert_eq!(b.take_changes(), change::GEN);
    b.run(":FUNCtion STAIRUD");
    assert_eq!(b.app.gen.kind, Kind::Arb);
    assert_eq!(b.app.gen.get(Field::Type), 3);
    assert_eq!(b.run(":FUNC?"), "STairUD");
    b.run(":FUNC LORENTZ");
    assert_eq!(b.run(":FUNC?"), "LORentz");
    // all 34 words: each reads back itself from a start word 13 places away, DC (the last) included
    const WORDS: [&str; 34] = [
        "SINe", "SQUare", "RAMP", "PULSe", "AMPalt", "ATTalt", "STairD", "STairUD", "STairUp",
        "BESSelJ", "BESSelY", "SINC", "EXPFall", "EXPRise", "GAUSs", "HSINe", "LOG", "LORentz",
        "LN", "X2", "FILE1", "FILE2", "FILE3", "FILE4", "FILE5", "FILE6", "FILE7", "FILE8", "UART",
        "LIN", "CAN", "BITS2", "BITS4", "DC",
    ];
    for (n, word) in WORDS.into_iter().enumerate() {
        b.run(&format!(":FUNC {}", WORDS[(n + 13) % 34]));
        b.run(&format!(":FUNC {word}"));
        assert_eq!(b.run(":FUNC?"), word, "start {}", WORDS[(n + 13) % 34]);
        assert_eq!(b.app.gen.kind == Kind::Dc, word == "DC", "{word}");
    }
    b.no_error();
    b.run(":FUNC SIN;:FUNC:FREQ 2kHz");
    assert_eq!(b.run(":FUNC:FREQ?"), "2.000000e+03");
    assert_eq!(b.run(":FUNC:PER?"), "5.000000e-04");
    b.run(":FUNC:HIGH 1;LOW -1");
    assert_eq!(
        b.run(":FUNC:AMPL?;OFFS?;HIGH?;LOW?"),
        "2.000000e+00;0.000000e+00;1.000000e+00;-1.000000e+00"
    );
    b.run(":FUNC PULS;:FUNC:DTYC 250");
    assert_eq!(b.run(":FUNC:DTYC?"), "250.000");
    b.run(":FUNC RAMP;:FUNC:SYMM 25");
    assert_eq!(b.run(":FUNC:SYMM?"), "25.0");
    b.run(":FUNC:LOAD 50");
    assert!(!b.app.gen.high_z());
    assert_eq!(b.run(":FUNC:LOAD?"), "50");
    b.run(":FUNC:LOAD INF");
    assert_eq!(b.run(":FUNC:LOAD?"), "INF");
    assert!(b.app.gen.high_z());
    b.run(":CHAN ON");
    assert!(b.app.gen.on);
    assert_eq!(b.run(":CHANnel?"), "ON");
    b.no_error();
    b.run(":FUNC:LOAD FOO");
    assert!(b.err().starts_with("-224,"));
}

/// A suffix a numeric item has no unit for is -131, on an item without any unit -138, and changes
/// nothing (`LOAD 1k` is 1 kilohm, not 1 ohm); LOAD takes OHM with multipliers; `%` / `DIV` stay
/// accepted where the item is a percentage / a division count.
#[test]
fn suffix_without_a_unit_is_refused() {
    let mut b = Bench::new();
    b.run(":FUNC:LOAD 50");
    for (m, load) in [
        ("1k", "1000"),
        ("1kOHM", "1000"),
        ("2 kOHM", "2000"),
        ("2 MOHM", "10000"),
        ("75", "75"),
        ("50 OHM", "50"),
    ] {
        b.run(&format!(":FUNC:LOAD {m}"));
        assert_eq!(b.run(":FUNC:LOAD?"), load, "{m}");
    }
    b.no_error();
    b.run(":FUNC:LOAD INF");
    assert_eq!(b.run(":FUNC:LOAD?"), "INF");
    b.run(":FUNC:LOAD 50V");
    assert!(b.err().starts_with("-131,"));
    b.run(":FUNC:LOAD 1m");
    assert!(b.err().starts_with("-224,"), "milli ohm is below 0.5 ohm");
    assert_eq!(b.run(":FUNC:LOAD?"), "INF", "refused loads change nothing");
    b.run(":FUNC RAMP;:FUNC:SYMM 25%");
    assert_eq!(b.run(":FUNC:SYMM?"), "25.0");
    b.run(":FUNC:SYMM 30k");
    assert!(b.err().starts_with("-131,"));
    b.run(":FUNC:SYMM 30 DIV");
    assert!(b.err().starts_with("-131,"));
    assert_eq!(b.run(":FUNC:SYMM?"), "25.0");
    b.run(":FUNC PULS;:FUNC:DTYC 250%");
    assert!(b.err().starts_with("-138,"), "duty is permille: no percent");
    b.run(":CH2:OFFS 2 DIV");
    assert_eq!(b.run(":CH2:OFFS?"), "2.00");
    b.run(":CH2:OFFS 500mV");
    assert!(b.err().starts_with("-131,"));
    assert_eq!(b.run(":CH2:OFFS?"), "2.00");
    b.run(":HOR:OFFS 1 div");
    assert_eq!(b.run(":HOR:OFFS?"), "1.00");
    b.run(":HOR:OFFS 1ms");
    assert!(b.err().starts_with("-131,"));
    b.run(":DISP:BRIG 60%");
    assert_eq!(b.run(":DISP:BRIG?"), "60%");
    b.run(":DISP:BRIG 40k");
    assert!(b.err().starts_with("-131,"));
    assert_eq!(b.run(":DISP:BRIG?"), "60%");
    b.no_error();
}

#[test]
fn system_nodes() {
    let mut b = Bench::new();
    b.run(":MODe DMM");
    assert_eq!(b.app.mode, Mode::Dmm);
    assert_eq!(b.take_changes(), change::MODE);
    assert_eq!(b.run(":MODe?"), "DMM");
    b.run(":MODE DMM");
    assert_eq!(b.take_changes(), 0);
    b.run(":RUNN STOP");
    assert!(b.facts.stopped);
    assert_eq!(b.take_changes(), change::RUN);
    assert_eq!(b.run(":RUNNing?"), "STOP");
    // AUToseton / Selfcorrec only in scope mode (-221), STOP / Selfcorrec only with an acquisition
    // (-241); RUN / AUToseton try the start again
    b.run(":AUToseton");
    assert!(b.err().starts_with("-221,"));
    b.run(":Selfcorrec");
    assert!(b.err().starts_with("-221,"));
    assert_eq!(b.take_changes(), 0);
    b.run(":MODe OSC;:AUToseton");
    assert_eq!(b.take_changes(), change::MODE | change::AUTOSET);
    b.run(":Selfcorrec");
    assert_eq!(b.take_changes(), change::SELFCAL);
    b.app.acq_setup = None;
    for (set, tried) in [(":RUNN RUN", change::RUN), (":AUToseton", change::AUTOSET)] {
        b.run(set);
        assert_eq!(b.take_changes(), tried, "{set}");
    }
    for set in [":RUNN STOP", ":Selfcorrec"] {
        b.run(set);
        assert!(b.err().starts_with("-241,"), "{set}");
    }
    assert_eq!(b.take_changes(), 0);
    b.run("*RST");
    assert!(b.app.acq_setup.is_none(), "*RST keeps the fw's acquisition state");
    b.take_changes();
    b.app.acq_setup = Some(*b.app.user);
    b.run(":DISP:BRIG 30");
    assert_eq!(b.run(":DISP:BRIG?"), "30%");
    b.run(":DISP:BRIG 60%"); // the query's own form sets back
    assert_eq!(b.run(":DISP:BRIG?"), "60%");
    b.run(":DISP:BACK 60s;MEN 20s;:SHUT:TIM UNLIMITED");
    assert_eq!(b.run(":DISP:BACK?;MEN?;:SHUT:TIM?"), "60s;20s;Unlimited");
    b.no_error();
    // Set-only nodes answer an error instead of freezing (memory scpi-hash-freezes-scope).
    assert_eq!(b.run(":AUToseton?"), "");
    assert!(!b.err().starts_with("0,"));
    b.run(":DISP:BRIG 200");
    assert!(b.err().starts_with("-222,"));
}

#[test]
fn reset_keeps_system_settings() {
    let mut b = Bench::new();
    b.run(":DISP:BRIG 30;:CH1:SCAL 50mV;:FUNC SQU;:MODe AG;:RUNN STOP");
    b.take_changes();
    b.run("*RST");
    assert_eq!(b.run(":DISP:BRIG?"), "30%");
    assert_eq!(*b.app.user, scope_core::setup::Setup::default());
    assert_eq!(b.app.gen.kind, Kind::Sine);
    assert_eq!(b.app.mode, Mode::Osc);
    assert!(!b.facts.stopped);
    let c = b.take_changes();
    assert_eq!(c, change::MENU | change::SETUP | change::GEN | change::MODE | change::RUN);
}

#[test]
fn number_formats() {
    let f = |g: &dyn Fn(&mut String) -> core::fmt::Result| {
        let mut s = String::new();
        g(&mut s).unwrap();
        s
    };
    use crate::scpi_tree::fmt_test::{eng3, fixed, sci};
    assert_eq!(f(&|s| sci(s, 1, 0, 0)), "1e+00");
    assert_eq!(f(&|s| sci(s, 0, 0, 4)), "0.0000e+00");
    assert_eq!(f(&|s| sci(s, -2_000_000, -6, 4)), "-2.0000e+00");
    assert_eq!(f(&|s| sci(s, 999_995, -5, 4)), "1.0000e+01");
    assert_eq!(f(&|s| sci(s, 1_953_120, -12, 6)), "1.953120e-06");
    assert_eq!(f(&|s| sci(s, 12345, 100, 1)), "1.2e+104");
    assert_eq!(f(&|s| fixed(s, -50, 25, 2)), "-2.00");
    assert_eq!(f(&|s| fixed(s, 1, 1000, 2)), "0.00");
    assert_eq!(f(&|s| fixed(s, 5, 1000, 2)), "0.01");
    assert_eq!(f(&|s| eng3(s, -125, -6, "V")), "-125uV");
    assert_eq!(f(&|s| eng3(s, 1, 3, "V")), "1.00kV");
    assert_eq!(f(&|s| eng3(s, 9996, -4, "V")), "1.00V");
}

/// Golden strings of the rest of the number formats (`eng3`, `eng_sig` with its two shipped shapes,
/// `sci` / `fixed` edges), recorded from the code as it stands; SCPI replies are tool-facing. One
/// row = the rule it pins, the form call and the reply.
#[test]
fn number_formats_golden() {
    use crate::scpi_tree::fmt_test::{eng_sig, eng3, fixed, sci};
    type Form = fn(&mut String) -> core::fmt::Result;
    let rows: [(&str, Form, &str); 36] = [
        ("zero keeps 3 digits and the unit", |s| eng3(s, 0, -6, "V"), "0.00V"),
        ("the smallest prefix f", |s| eng3(s, 1, -15, "s"), "1.00fs"),
        ("from 100 up no decimal", |s| eng3(s, 123, -12, "s"), "123ps"),
        ("under 10 of the prefix 2 decimals", |s| eng3(s, 1_234, -9, "s"), "1.23us"),
        ("from 10 of the prefix 1 decimal", |s| eng3(s, 12_345, -9, "s"), "12.3us"),
        ("rounding up carries into the next prefix", |s| eng3(s, 999_500, -9, "s"), "1.00ms"),
        (
            "negative: the sign stays, no carry below the half",
            |s| eng3(s, -999_400, -9, "s"),
            "-999us",
        ),
        ("a positive exponent picks the prefix M", |s| eng3(s, 5, 6, "Hz"), "5.00MHz"),
        (
            "the prefix range ends at G (was clamped at M: 5 GHz printed 500MHz)",
            |s| eng3(s, 5, 9, "Hz"),
            "5.00GHz",
        ),
        ("past the top prefix the value stays in G", |s| eng3(s, 123_456, 6, "Hz"), "123GHz"),
        ("2 digits, zero: no prefix", |s| eng_sig(s, 0, -9, 2, "", "s"), "0.0s"),
        ("2 digits: one decimal under 10", |s| eng_sig(s, 2, -9, 2, "", "s"), "2.0ns"),
        ("2 digits: no decimal from 10", |s| eng_sig(s, 50, -9, 2, "", "s"), "50ns"),
        ("the next prefix at 1000", |s| eng_sig(s, 1_000, -9, 2, "", "s"), "1.0us"),
        ("prefix m", |s| eng_sig(s, 5_000_000, -9, 2, "", "s"), "5.0ms"),
        (
            "rounding to 100 stays in the lower prefix",
            |s| eng_sig(s, 99_999_999, -9, 2, "", "s"),
            "100ms",
        ),
        (
            "no prefix: unit directly after the digits",
            |s| eng_sig(s, 1_000_000_000, -9, 2, "", "s"),
            "1.0s",
        ),
        ("no prefix, no decimal from 10", |s| eng_sig(s, 50_000_000_000, -9, 2, "", "s"), "50s"),
        ("3 digits with a prefix: no separator", |s| eng_sig(s, 2_000, -6, 3, " ", "V"), "2.00mV"),
        (
            "3 digits, no prefix: the separator before the unit",
            |s| eng_sig(s, 1_000_000, -6, 3, " ", "V"),
            "1.00 V",
        ),
        (
            "3 digits, no prefix: the separator again",
            |s| eng_sig(s, 5_000_000, -6, 3, " ", "V"),
            "5.00 V",
        ),
        ("3 digits: from 100 no decimal", |s| eng_sig(s, 100_000, -6, 3, " ", "V"), "100mV"),
        (
            "3 digits, no prefix: one decimal from 10",
            |s| eng_sig(s, 10_000_000, -6, 3, " ", "V"),
            "10.0 V",
        ),
        ("3 digits, zero: no separator", |s| eng_sig(s, 0, -6, 3, " ", "V"), "0.00V"),
        ("negative keeps the sign and the prefix", |s| eng_sig(s, -5, -6, 3, " ", "V"), "-5.00uV"),
        ("sci: exponent below zero", |s| sci(s, 1, -3, 3), "1.000e-03"),
        ("sci: negative, digits cut to 3 decimals", |s| sci(s, -1_953_125, -9, 3), "-1.953e-03"),
        (
            "sci: the mantissa rounds up into the next exponent",
            |s| sci(s, 99_999, 0, 2),
            "1.00e+05",
        ),
        ("sci: no decimals, no point", |s| sci(s, 5, 15, 0), "5e+15"),
        ("fixed: zero without decimals", |s| fixed(s, 0, 1, 0), "0"),
        ("fixed: the half rounds away from zero", |s| fixed(s, 7, 2, 0), "4"),
        ("fixed: the half rounds away from zero, negative", |s| fixed(s, -7, 2, 0), "-4"),
        ("fixed: a third", |s| fixed(s, 1, 3, 3), "0.333"),
        ("fixed: negative two thirds", |s| fixed(s, -2, 3, 3), "-0.667"),
        (
            "fixed: a negative value that rounds to zero prints no sign",
            |s| fixed(s, -1, 1000, 2),
            "0.00",
        ),
        ("fixed: one decimal", |s| fixed(s, 123_456, 1000, 1), "123.5"),
    ];
    for (rule, form, want) in rows {
        let mut s = String::new();
        form(&mut s).unwrap();
        assert_eq!(s, want, "{rule}");
    }
}

// ---- DMM ----

fn reading(
    func: dmm::Func,
    input: dmm::Input,
    range: u8,
    unit: dmm::Unit,
    count: u16,
    exp: u8,
    auto: bool,
) -> dmm::Reading {
    // code 2 = a V-input voltage code here (range_index: codes 1 / 7 / 5 are the single-range
    // inputs)
    dmm::Reading {
        code: 2,
        range,
        func: Some(func),
        input: Some(input),
        unit,
        count,
        exp,
        negative: false,
        auto,
        rel: false,
    }
}

fn dmm_bench(r: dmm::Reading) -> Bench {
    let mut b = Bench::new();
    b.app.mode = Mode::Dmm;
    b.i.dmm.set_link(dmm::Link::Running);
    b.i.dmm.set_frames(1); // chip_up() = a frame since the entry (start fix)
    b.i.dmm.set_last(Some(r));
    b.i.dmm.set_hold(false);
    b
}

/// A program that polls `:DMM:MEAS?` gets no old value from a chip that stopped sending, and no
/// error.
#[test]
fn dmm_meas_of_a_silent_chip_is_no_value() {
    use dmm::{Func, Input, Unit};
    let mut b = dmm_bench(reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false));
    assert_ne!(b.run(":DMM:MEAS?"), "9.91e37");
    b.i.dmm.chip_silent();
    assert_eq!(b.run(":DMM:MEAS?"), "9.91e37");
    b.no_error();
}

/// A DMM function / range set outside DMM mode or with the link down is refused (-221 / -241).
#[test]
fn dmm_refused_outside_dmm_mode_and_without_link() {
    // not in DMM mode: -221, no reply
    let mut b = Bench::new();
    assert_eq!(b.run(":DMM:MEAS?"), "");
    assert!(b.err().starts_with("-221"));
    // DMM mode, link not running: -241
    b.app.mode = Mode::Dmm;
    b.run(":DMM:CONF RES");
    assert!(b.err().starts_with("-241"));
}

/// The DMM queries answer from the last frame and change nothing.
#[test]
fn dmm_queries_answer_from_the_last_frame() {
    use dmm::{Func, Input, Unit};
    let dcv = reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false);
    let mut b = dmm_bench(dcv);
    assert_eq!(b.run(":DMM:MEAS?"), "1.2340e+00");
    assert_eq!(
        b.run(":DMM:CONF?;:DMM:CONF:VOLT?;:DMM:AUTo?;:DMM:REL?;:DMM:RANG?"),
        "VOLT;DC;OFF;OFF;2V"
    );
    b.no_error();
    assert_eq!(b.run(":DMM:CONF:CURR?"), "");
    assert!(b.err().starts_with("-221"));
    assert_eq!(b.take_changes(), 0, "queries change nothing");
}

/// A function set is a plan for the fw (DMM_PENDING): the chip keys it needs, none when already
/// there.
#[test]
fn dmm_function_sets_queue_the_chip_keys() {
    use dmm::{ChipKey, Func, Input, Pattern, Step, Unit};
    let dcv = reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false);
    let mut b = dmm_bench(dcv);
    b.run(":DMM:CONFigure RESistance");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[Step::Pattern(Pattern::Ohm)]);
    assert_eq!(b.take_changes(), change::DMM);
    b.i.dmm.drop_sets();
    b.run(":DMM:CONF:VOLT AC");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[ChipKey::Select.step()]);
    b.i.dmm.drop_sets();
    b.run(":DMM:CONF:VOLT DC");
    assert!(b.i.dmm.queued().is_none(), "already DCV: nothing to press");
    b.no_error();
    // The literal long forms (:DMM:CONFigure:VOLTage DC / ?) parse like the short ones (no -113)
    assert_eq!(b.run(":DMM:CONFigure:VOLTage?"), "DC");
    b.run(":DMM:CONFigure:VOLTage DC");
    assert!(b.i.dmm.queued().is_none(), "already DCV: nothing to press");
    b.no_error();
    b.run(":DMM:CONFigure:VOLTage AC");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[ChipKey::Select.step()]);
    b.i.dmm.drop_sets();
    b.no_error();
}

/// RANGe: an input switch, or a manual range = a goal the frames reach (a press, the settle frames)
/// or give up with a note; a short form that matches two ranges is refused.
#[test]
fn dmm_range_is_a_goal_reached_frame_by_frame() {
    use dmm::{ChipKey, Func, Input, Pattern, Step, Unit};
    let dcv = reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false);
    let mut b = dmm_bench(dcv);
    b.run(":DMM:RANGe 200mV");
    assert_eq!(b.i.dmm.queued().unwrap().steps()[0], Step::Pattern(Pattern::MilliV));
    assert!(b.i.dmm.range_goal().is_none());
    b.i.dmm.drop_sets();
    b.run(":DMM:RANG 20V");
    assert!(b.i.dmm.queued().is_none());
    let g = b.i.dmm.range_goal().unwrap();
    assert_eq!((g.index, g.wait), (2, 0));
    let press = b.i.dmm.goal_step(&dcv).unwrap();
    assert_eq!(press.steps(), &[ChipKey::Range.step()]);
    assert!(
        b.i.dmm.goal_step(&dcv).is_none() && b.i.dmm.goal_step(&dcv).is_none(),
        "settle frames"
    );
    let at20 = reading(Func::Dcv, Input::V, 2, Unit::V, 1234, 2, false);
    assert!(b.i.dmm.goal_step(&at20).is_none());
    assert!(b.i.dmm.range_goal().is_none(), "reached");
    // a goal that never arrives gives up with a note
    b.run(":DMM:RANG 1000V");
    let mut presses = 0;
    for _ in 0..100 {
        presses += u32::from(b.i.dmm.goal_step(&dcv).is_some());
    }
    assert_eq!(
        (presses, b.i.dmm.range_goal(), b.i.dmm.note()),
        (10, None, Some(dmm::Note::RangeNotReached))
    );
    b.run(":DMM:RANG 200");
    assert!(b.err().starts_with("-224"), "no short form match");
    b.run(":DMM:RANG 2");
    assert!(b.err().starts_with("-224"), "'2' is neither '2V' nor '2.4V'");
}

/// AUTo and REL are chip key presses; HOLD freezes the reading MEAS? answers.
#[test]
fn dmm_auto_rel_hold_keys_and_the_held_reading() {
    use dmm::{ChipKey, Func, Input, Step, Unit};
    let dcv = reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false);
    let mut b = dmm_bench(dcv);
    b.run(":DMM:AUTo ON");
    assert_eq!(b.i.dmm.queued().unwrap().steps()[0], ChipKey::Auto.step());
    b.run(":DMM:REL ON");
    let (wait, auto, rel) =
        (Step::WaitMs(dmm::AUTO_WAIT_MS), ChipKey::Auto.step(), ChipKey::Rel.step());
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[auto, wait, rel]);
    b.run(":DMM:HOLD ON");
    b.i.dmm.set_last(Some(reading(Func::Dcv, Input::V, 2, Unit::V, 1234, 2, false)));
    assert_eq!(b.run(":DMM:HOLD?;:DMM:MEAS?"), "ON;1.2340e+00", "held = the frozen reading");
    b.i.dmm.drop_sets(); // no key of a set is on its way: the latest frame is the reading
    b.run(":DMM:HOLD OFF");
    assert_eq!(b.run(":DMM:MEAS?"), "1.2340e+01");
    b.no_error();
}

#[test]
fn dmm_rel_is_refused_on_ac() {
    use dmm::{Func, Input, Unit};
    let acv = reading(Func::Acv, Input::V, 1, Unit::V, 1, 3, true);
    let mut b = dmm_bench(acv);
    b.run(":DMM:REL ON");
    assert!(b.err().starts_with("-221"), "REL refused on AC");
    assert!(b.i.dmm.queued().is_none(), "no REL key queued");
}

#[test]
fn dmm_meas_overload_and_scaled_unit() {
    use dmm::{Func, Input, Unit};
    let ol = reading(Func::Dcv, Input::V, 4, Unit::V, 1500, 0, false);
    let mut b = dmm_bench(ol);
    assert_eq!(b.run(":DMM:MEAS?"), "9.91e37");
    let kohm = reading(Func::Ohm, Input::Res, 2, Unit::KOhm, 4700, 3, false);
    let mut b = dmm_bench(kohm);
    assert_eq!(b.run(":DMM:MEAS?;:DMM?"), "4.7000e+03;RES");
}

/// The HEAD reply of the original firmware (recorded; 589 B JSON behind a 4-byte length prefix).
const REFERENCE_HEAD: &str = concat!(
    r#"{"TIMEBASE":{"SCALE":"1.0ms","HOFFSET":0},"SAMPLE":{"FULLSCREEN":600,"SLOWMOVE":-1,"DATALEN":600,"#,
    r#""SAMPLERATE":"250KSa/s","TYPE":"SAMPle","DEPMEM":"4K"},"CHANNEL":[{"NAME":"CH1","DISPLAY":"ON","COUPLING":"DC","#,
    r#""PROBE":"10X","SCALE":"1.00 V","OFFSET":50,"FREQUENCE":0.00000},{"NAME":"CH2","DISPLAY":"ON","COUPLING":"DC","#,
    r#""PROBE":"10X","SCALE":"1.00 V","OFFSET":-50,"FREQUENCE":0.00000}],"DATATYPE":"SCREEN","RUNSTATUS":"READy","#,
    r#""IDN":"owon_v1.2","MODEL":"HDS272SE_1","Trig":{"Mode":"SINGle","Type":"Edge","Items":{"Channel":"CH1","#,
    r#""Level":"0.00pV","Edge":"RISe","Coupling":"DC","Sweep":"AUTo"}}}"#
);

/// (key, value kind: '"' string, '{' object, '[' array, '0' number) in order; brackets must
/// balance.
fn shape(json: &str) -> Vec<(String, char)> {
    let b = json.as_bytes();
    let (mut v, mut depth, mut i) = (Vec::new(), 0i32, 0);
    while i < b.len() {
        match b[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let end = i + 1 + json[i + 1..].find('"').unwrap();
                if b.get(end + 1) == Some(&b':') {
                    let kind = match b[end + 2] {
                        b'"' | b'{' | b'[' => b[end + 2] as char,
                        b'-' | b'0'..=b'9' => '0',
                        c => panic!("value kind {}", c as char),
                    };
                    v.push((json[i + 1..end].into(), kind));
                }
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    assert_eq!(depth, 0, "{json}");
    v
}

/// The s/div labels of the 35 timebases against `Tb::ns`, checked once (the labels are the original
/// firmware's: 2 significant digits, prefix by size, but the top steps stay in seconds: tb 34 is
/// "1000s", not "1.0ks").
#[test]
fn timebase_labels_follow_ns() {
    use crate::scpi_tree::fmt_test::eng_sig;
    for tb in Tb::ALL {
        let mut want = String::new();
        eng_sig(&mut want, tb.ns() as i64, -9, 2, "", "s").unwrap();
        if tb == Tb::SLOWEST {
            // the one label that is not the formatter's: no kilo prefix
            assert_eq!((want.as_str(), tb.label()), ("1.0ks", "1000s"));
        } else {
            assert_eq!(tb.label(), want, "tb {tb:?}");
        }
    }
}

/// HEAD TIMEBASE SCALE = the label of the shown timebase, for all 35: tb 0 "5.0ns", tb 16 "1.0ms"
/// (as in REFERENCE_HEAD), tb 34 "1000s". The labels themselves are checked once against `Tb::ns`
/// (`timebase_labels_follow_ns`), so the literals here pin the three ends of the table.
#[test]
fn head_json_timebase_is_the_reference_label() {
    let mut b = Bench::new();
    let mut head_label = |tb: Tb| {
        b.take_changes();
        b.app.user.tb = tb;
        b.app.acq_setup = Some(*b.app.user);
        let h = b.head();
        let from = h.find(r#""TIMEBASE":{"SCALE":""#).unwrap() + r#""TIMEBASE":{"SCALE":""#.len();
        String::from(&h[from..from + h[from..].find('"').unwrap()])
    };
    for tb in Tb::ALL {
        assert_eq!(head_label(tb), tb.label(), "tb {tb:?}");
    }
    for (tb, label) in [(Tb::FASTEST, "5.0ns"), (Tb::Ms1, "1.0ms"), (Tb::SLOWEST, "1000s")] {
        assert_eq!(head_label(tb), label);
    }
}

/// HEAD = 4-byte LE length + JSON with the keys, order and value kinds of REFERENCE_HEAD; values
/// follow the model.
#[test]
fn head_json_has_the_reference_shape() {
    let mut b = Bench::new();
    let h = b.head();
    assert_eq!(shape(&h), shape(REFERENCE_HEAD));
    assert!(h.contains(r#""TIMEBASE":{"SCALE":"500us","HOFFSET":0}"#), "{h}");
    assert!(h.contains(r#""SAMPLERATE":"500KSa/s""#), "{h}");
    assert!(h.contains(r#""SCALE":"10.0 V","OFFSET":0,"FREQUENCE":0.000}"#), "{h}");
    assert!(h.contains(r#""RUNSTATUS":"AUTO""#), "{h}");
    b.run(":CH1:SCALe 200mV;:CH1:OFFSet 2;:CH1:COUPling AC;:CH2:DISPlay OFF;:CH2:PROBe 1X;:HORizontal:SCALe 10us");
    b.run(":HORizontal:OFFSet 2;:TRIGger:SWEep NORMal;:TRIGger:EDGe FALL;:ACQuire:MODe PEAK");
    b.run(":ACQuire:DEPMem 8K");
    b.no_error();
    let h = b.head();
    assert_eq!(shape(&h), shape(REFERENCE_HEAD));
    // HOFFSET = :HORizontal:OFFSet? (after the record clamp) x 25 px/div
    let div: f64 = b.run(":HORizontal:OFFSet?").parse().unwrap();
    assert!(div > 0.0);
    assert!(
        h.contains(&std::format!(
            r#""TIMEBASE":{{"SCALE":"10us","HOFFSET":{}}}"#,
            (div * 25.0).round()
        )),
        "{h}"
    );
    for part in [
        r#""SAMPLERATE":"62.5MSa/s","TYPE":"PEAK""#,
        r#""TYPE":"PEAK","DEPMEM":"8K""#,
        r#""NAME":"CH1","DISPLAY":"ON","COUPLING":"AC","PROBE":"10X","SCALE":"200mV","OFFSET":50,"#,
        r#""NAME":"CH2","DISPLAY":"OFF","COUPLING":"DC","PROBE":"1X","SCALE":"1.00 V","OFFSET":0,"#,
        r#""Channel":"CH1","Level":"0.00V","Edge":"FALL","Coupling":"DC","Sweep":"NORMal""#,
    ] {
        assert!(h.contains(part), "{part} in {h}");
    }
    b.run(":CH2:DISPlay ON;:TRIGger:SOURce CH2");
    b.no_error();
    let h = b.head();
    assert!(h.contains(r#""Channel":"CH2","Level":"0.00V","Edge":"FALL""#), "{h}");
    b.run(":CH2:DISPlay OFF");
    // without a pending set the header is the shown acquisition's (fw: meas_setup; an autoset pass
    // differs from the user's setup) in every field, not a mix.
    b.take_changes();
    b.app.acq_setup = Some(*b.app.user);
    b.app.user.tb = b.app.user.tb.slower(3);
    b.app.user.ch[0].pos = 7;
    b.app.user.ch[0].range += 1;
    let h = b.head();
    for part in
        [r#""SCALE":"10us""#, r#""SAMPLERATE":"62.5MSa/s""#, r#""SCALE":"200mV","OFFSET":50,"#]
    {
        assert!(h.contains(part), "{part} in {h}");
    }
    b.run(":CH1:OFFSet 1"); // a pending set: the user's setup (the next acquisition)
    let h = b.head();
    assert!(
        h.contains(
            r#""CH1","DISPLAY":"ON","COUPLING":"AC","PROBE":"10X","SCALE":"500mV","OFFSET":25,"#
        ),
        "{h}"
    );
}

/// The whole Trig object of HEAD is the shown acquisition's, as SCALE is; Type names every type.
#[test]
fn head_trigger_is_of_the_shown_acquisition() {
    let trig = |h: &str| String::from(&h[h.find(r#""Trig""#).unwrap()..]);
    let mut b = Bench::new();
    b.run(":CH1:PROBe 1X;:CH1:SCALe 1;:TRIGger:EDGe:LEVel 2");
    b.no_error();
    let set = trig(&b.head());
    assert!(set.contains(r#""Type":"Edge","Items":{"Channel":"CH1","Level":"2.00V""#), "{set}");
    let shown = b.app.acq_setup;
    b.run(":CH1:SCALe 5;:CH2:SCALe 5;:TRIGger:SOURce CH2;:TRIGger:EDGe FALL");
    b.run(":TRIGger:COUPling AC;:TRIGger:TYPE PULSe;:TRIGger:SWEep NORMal");
    b.no_error();
    let next = concat!(
        r#""Type":"PULSe","Items":{"Channel":"CH2","Level":"10.0V","#,
        r#""Edge":"FALL","Coupling":"AC","Sweep":"NORMal""#
    );
    assert!(trig(&b.head()).contains(next));
    // held, or an autoset pass: the user's setup is another one
    b.app.acq_setup = shown;
    assert_eq!(trig(&b.head()), set);
    // but a set of the same message is of the next acquisition
    let same = b.bytes(":CH1:OFFSet 1;:DATa:WAVe:SCReen:HEAD?");
    assert!(trig(&String::from_utf8_lossy(&same)).contains(next));
    for word in ["PULSe", "TIMeout", "RUNT", "SLOPe", "WINDow", "EDGE"] {
        b.run(&std::format!(":TRIGger:TYPE {word}"));
        b.no_error();
        assert_eq!(b.run(":TRIGger:TYPE?"), word);
        let want = if word == "EDGE" { "Edge" } else { word };
        let h = b.head();
        assert!(h.contains(&std::format!(r#""Type":"{want}","Items""#)), "{want} in {h}");
    }
}

/// TYPE, DEPMEM, DISPLAY and COUPLING of HEAD are the shown acquisition's, as its sample rate is.
#[test]
fn head_record_and_channel_fields_are_of_the_shown_acquisition() {
    let fields = |h: &str| {
        let after = |from: &str, key: &str| {
            let rest = &h[h.find(from).unwrap()..];
            let value = &rest[rest.find(key).unwrap() + key.len()..];
            String::from(&value[..value.find('"').unwrap()])
        };
        [("SAMPLE", "TYPE"), ("SAMPLE", "DEPMEM")]
            .into_iter()
            .chain(["CH1", "CH2"].into_iter().flat_map(|c| [(c, "DISPLAY"), (c, "COUPLING")]))
            .map(|(from, key)| after(from, &std::format!("\"{key}\":\"")))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut b = Bench::new();
    b.run(":ACQuire:MODe HRES;:ACQuire:DEPMem 32K;:CH1:COUPling AC");
    b.no_error();
    let shown = b.app.acq_setup;
    assert_eq!(fields(&b.head()), "HRES 32K ON AC ON DC");
    b.run(":ACQuire:MODe PEAK;:ACQuire:DEPMem 8K;:CH1:COUPling GND;:CH2:DISPlay OFF");
    b.no_error();
    assert_eq!(fields(&b.head()), "PEAK 8K ON GND OFF DC");
    // held, or an autoset pass: the user's setup is another one
    b.app.acq_setup = shown;
    assert_eq!(fields(&b.head()), "HRES 32K ON AC ON DC");
    // but a set of the same message is of the next acquisition
    let same = b.bytes(":CH1:OFFSet 1;:DATa:WAVe:SCReen:HEAD?");
    assert_eq!(fields(&String::from_utf8_lossy(&same)), "PEAK 8K ON GND OFF DC");
    // the ETS picture is built from Sample records
    b.run(":ACQuire:MODe ETS");
    b.no_error();
    assert_eq!(fields(&b.head()), "ETS 8K ON GND OFF DC");
    b.app.acq_setup = shown;
    assert_eq!(fields(&b.head()), "HRES 32K ON AC ON DC");
    // every record length, the ones of the FFT view and the console too, as the top bar writes it
    assert_eq!(scope_core::acq::Depth::ALL.len(), 6, "a new depth needs its word below");
    for (depth, word) in
        scope_core::acq::Depth::ALL.into_iter().zip(["4K", "8K", "8192", "16K", "32K", "64K"])
    {
        b.app.acq_setup = Some(Setup { depth, ..shown.unwrap() });
        assert_eq!(fields(&b.head()), std::format!("HRES {word} ON AC ON DC"));
    }
}

/// HEAD FREQUENCE = the channel's measured frequency in Hz with 3 decimals (0.000 = no value), per
/// channel; RUNSTATUS = the run state word of every state.
#[test]
fn head_json_reports_the_measured_frequency_and_the_run_state() {
    use scope_core::instrument::Status;
    use scope_core::meas_stream::{SignalLevels, Sums, TimingResult};
    use scope_core::measure::{StatsRaw, Update};
    let mut b = Bench::new();
    let mut setup = b.app.acq_setup.unwrap();
    for ch in &mut setup.ch {
        ch.on = true;
    }
    b.app.acq_setup = Some(setup);
    let rate = setup.acq().derive().rate_milli_sps() as f64 / 1000.0; // Sa/s
    let levels = SignalLevels {
        n: 1000,
        min: -50,
        max: 75,
        top: 50,
        base: -25,
        rest: None,
        sum: 0,
        sq: 0,
        tone: None,
        rail: scope_core::meas_stream::Rail::HIGHEST,
    };
    let sums = |steps: i64| Sums { sum: steps * 256, count: 1 };
    // period 40 steps (three rising edges 40 steps apart): the frequency is rate / 40
    let timing = TimingResult {
        rising: 3,
        first_rise: 0,
        last_rise: 2 * 40 * 256,
        high: sums(13),
        low: sums(27),
        rise: sums(4),
        fall: sums(6),
        no_period: None,
    };
    let upd = |timing| {
        Some(Update {
            aliased: false,
            aliased_in_math: false,
            levels,
            timing,
            run_mean: None,
            stats: StatsRaw::default(),
        })
    };
    // CH1 has a period, CH2 none (no edges): 0.000
    b.app.meas_last = [upd(Some(timing)), upd(None)];
    let h = b.head();
    let freq = std::format!(r#""FREQUENCE":{:.3}}}"#, rate / 40.0);
    assert!(h.contains(&freq), "{freq} in {h}");
    assert_eq!(h.matches(r#""FREQUENCE":0.000}"#).count(), 1, "only CH2 has no value: {h}");
    let at = |h: &str, pat: &str| h.find(pat).unwrap_or_else(|| panic!("{pat} in {h}"));
    assert!(at(&h, &freq) < at(&h, r#""FREQUENCE":0.000}"#), "CH1 first: {h}");
    for (status, word) in [
        (Status::Auto, "AUTO"),
        (Status::Ready, "READy"),
        (Status::Trig, "TRIG"),
        (Status::Scan, "SCAN"),
        (Status::Stop, "STOP"),
    ] {
        b.facts.status = status;
        let h = b.head();
        assert!(h.contains(&std::format!(r#""RUNSTATUS":"{word}""#)), "{word} in {h}");
    }
}

/// Every channel value is answered at the probe tip: 1X 1 V/div, then PROBe 10X (range kept) ->
/// :CH1:SCALe? 1e+01, HEAD SCALE "10.0 V"; SCALe 1V at 10X -> 1e+00 and "1.00 V". Host tools scale
/// HEAD SCALE without the probe factor.
#[test]
fn probe_tip_convention() {
    let mut b = Bench::new();
    b.run(":CH1:PROBe 1X;:CH1:SCALe 1V;:CH1:PROBe 10X");
    assert_eq!(b.run(":CH1:SCALe?"), "1e+01");
    let h = b.head();
    assert!(h.contains(r#""PROBE":"10X","SCALE":"10.0 V""#), "{h}");
    b.run(":CH1:SCALe 1V");
    assert_eq!(b.run(":CH1:SCALe?"), "1e+00");
    let h = b.head();
    assert!(h.contains(r#""PROBE":"10X","SCALE":"1.00 V""#), "{h}");
    b.no_error();
}

/// Fake read-out: codes -50.. (wrapping).
fn ramp_codes(ch: usize) -> Vec<i8> {
    (0..scope_core::window::SCREEN_POINTS).map(|k| (k as i32 - 50 + ch as i32 * 7) as i8).collect()
}

/// Fake read-out of a roll record with 150 written points (the last 150 of the ramp) / none.
fn roll_partial_codes(_: usize) -> Vec<i8> {
    (0..150).map(|k| k as i8).collect()
}
fn roll_empty_codes(_: usize) -> Vec<i8> {
    Vec::new()
}

/// The fw facts are read when a handler first asks, all of them in one sample: none for `*IDN?` and
/// the App's own values, one for a message of several queries, one more for the run a CHn? record
/// resumes, whose HEAD gives the popped points.
#[test]
fn fw_facts_are_read_on_demand_and_once_per_run() {
    use core::cell::{Cell, LazyCell};
    let mut b = Bench::new();
    let reads = Cell::new(0);
    let sample = || {
        reads.set(reads.get() + 1);
        // a unit that changes between two reads: a second sample would show
        let n = reads.get();
        let seg = SegFacts { count: n, index: n, time_clocks: 0 };
        Facts { screen_available: true, stopped: n == 1, seg, ..Facts::new() }
    };
    let mut run = |msg: &str, read: Option<ScreenRead>| {
        reads.set(0);
        let mut out = Sink::new();
        let facts = LazyCell::new(sample);
        let end = match read {
            None => {
                let mut remote = Remote::new(&mut b.i, &b.app, &facts);
                b.engine.execute(Transport::Usbtmc, &mut remote, msg.as_bytes(), &mut out)
            }
            Some(read) => {
                let mut remote = Remote::resumed(&mut b.i, &b.app, &facts, read);
                b.engine.resume(&mut remote, msg.as_bytes(), &mut out)
            }
        };
        (end.unwrap(), reads.get(), out.0)
    };
    for msg in ["*IDN?", ":CH1:SCALe?", ":MEASurement:CH1:MAX?"] {
        let (end, count, _) = run(msg, None);
        assert_eq!((end, count), (Run::Complete, 0), "{msg}");
    }
    let two = ":ACQuire:SEGMents:COUNt?;:ACQuire:SEGMents:INDex?;:ACQuire:SEGMents:COUNt?";
    assert_eq!(run(two, None), (Run::Complete, 1, b"1;1;1\n".to_vec()));
    let held = ":ACQuire:SEGMents:TIME?;:ACQuire:SEGMents:COUNt?";
    assert_eq!(run(held, None).1, 1);
    let record = ":DATa:WAVe:SCReen:CH1?;:DATa:WAVe:SCReen:HEAD?;:ACQuire:SEGMents:COUNt?";
    assert_eq!(run(record, None).0, Run::Suspended);
    let (end, count, reply) = run(record, Some(ScreenRead::Ready(&[1, 2, 3])));
    assert_eq!((end, count), (Run::Complete, 1), "a resumed run takes its own sample");
    let datalen = b"\"DATALEN\":3,";
    assert!(reply.windows(datalen.len()).any(|w| w == datalen), "the popped points");
}

/// HEAD DATALEN = `screen_len`, FULLSCREEN stays 600; a full record is 600 again.
#[test]
fn screen_record_roll_partial() {
    let mut b = Bench::new();
    b.facts.screen_available = true;
    b.facts.screen_len = 150;
    let h = b.head();
    assert!(h.contains(r#""FULLSCREEN":600,"SLOWMOVE":-1,"DATALEN":150,"#), "{h}");
    (b.fake, b.fake_codes) = (ScreenRead::Ready(&[]), roll_partial_codes);
    let r = b.bytes(":DATa:WAVe:SCReen:CH1?");
    assert_eq!(r.len(), 4 + 150);
    assert_eq!(r[..4], [150, 0, 0, 0]);
    assert!(r[4..].iter().enumerate().all(|(k, &c)| c == k as u8));
    (b.fake, b.fake_codes) = (ScreenRead::Ready(&[]), roll_empty_codes);
    assert_eq!(b.bytes(":DATa:WAVe:SCReen:CH2?"), [0u8, 0, 0, 0]);
    b.no_error();
    b.facts.screen_len = scope_core::window::SCREEN_POINTS;
    assert!(b.head().contains(r#""FULLSCREEN":600,"SLOWMOVE":-1,"DATALEN":600,"#));
}

/// CHn? = 4-byte LE 600 + 600 signed bytes of that channel; SCReen? = CH1; no record = -230, no
/// reply. Each CHn? suspends the message once (a compound takes one record per query).
#[test]
fn screen_record_framing() {
    let mut b = Bench::new();
    assert_eq!(b.bytes(":DATa:WAVe:SCReen:CH1?"), b"\n", "only the query terminator");
    assert!(b.err().starts_with("-230,"));
    assert_eq!(b.suspensions, 0, "no record path: no suspension");
    b.facts.screen_available = true;
    (b.fake, b.fake_codes) = (ScreenRead::Ready(&[]), ramp_codes);
    for (q, ch) in
        [(":DATa:WAVe:SCReen:CH1?", 0), (":DATA:WAVE:SCR:CH2?", 1), (":DATa:WAVe:SCReen?", 0)]
    {
        let r = b.bytes(q);
        assert_eq!(r.len(), 604, "{q}");
        assert_eq!(r[..4], [0x58, 0x02, 0, 0], "{q}");
        for (k, &c) in r[4..].iter().enumerate() {
            assert_eq!(c, (k as i32 - 50 + ch * 7) as i8 as u8, "{q} {k}");
        }
    }
    assert_eq!(b.suspensions, 3);
    b.no_error();
    // compound: relative CH2? after CH1?, two read-outs, then a text query
    let r = b.bytes(":DAT:WAV:SCR:CH1?;CH2?;:CH1:DISPlay?");
    assert_eq!((r.len(), b.suspensions), (604 + 604 + 3, 5));
    assert_eq!(r[604..608], [0x58, 0x02, 0, 0]);
    assert_eq!(r[604 + 4], (-50i32 + 7) as i8 as u8);
    assert_eq!(&r[1208..], b"ON\n");
    b.no_error();
    b.fake = ScreenRead::NoRecord;
    assert_eq!(b.bytes(":DATa:WAVe:SCReen:CH2?"), b"\n");
    assert!(b.err().starts_with("-230,"));
    // *RST keeps the fw's read-out state
    (b.fake, b.fake_codes) = (ScreenRead::Ready(&[]), ramp_codes);
    assert_eq!(b.bytes("*RST;:DATa:WAVe:SCReen:CH1?").len(), 604);
}

#[test]
fn head_rate_text_keeps_slow_fractions() {
    let text = |milli: u64| {
        let mut s = String::new();
        crate::scpi_tree::rate_text(&mut s, milli).unwrap();
        s
    };
    assert_eq!(text(125_000_000_000), "125MSa/s");
    assert_eq!(text(62_500_000_000), "62.5MSa/s");
    assert_eq!(text(250_000_000), "250KSa/s");
    assert_eq!(text(2_500), "2.5Sa/s");
    assert_eq!(text(1_000), "1Sa/s");
    assert_eq!(text(250), "250mSa/s", "not '0Sa/s'");
}

/// Roll: the trigger status answers the scan token SCAN while rolling, STOP once stopped.
#[test]
fn trigger_status_answers_scan_in_roll() {
    let mut b = Bench::new();
    for (stopped, word) in [(false, "SCAN"), (true, "STOP")] {
        b.facts.status = crate::scpi_tree::Status::of(scope_core::instrument::StatusFacts {
            stopped,
            auto_sweep: true,
            roll: true,
            ..Default::default()
        });
        assert_eq!(b.run(":TRIGger:STATus?"), word);
    }
}

/// Deep-depth `:ACQuire:DEPMem 32K` sets K32, the query and HEAD answer 32K with the K32 rate;
/// screen sizes stay 600; an unknown token (16K) is refused (value unchanged).
#[test]
fn depmem_32k_set_query_head() {
    let mut b = Bench::new();
    b.run(":HORizontal:SCALe 1ms;:ACQuire:DEPMem 32K");
    b.no_error();
    assert_eq!(b.app.user.depth, Depth::K32);
    assert_eq!(b.run(":ACQuire:DEPMem?"), "32K");
    let h = b.head();
    assert!(h.contains(r#""DEPMEM":"32K""#), "{h}");
    assert!(h.contains(r#""SAMPLERATE":"2.5MSa/s""#), "{h}");
    assert!(h.contains(r#""DATALEN":600"#), "{h}");
    b.run(":ACQuire:DEPMem 16K");
    assert!(b.err().starts_with("-224,"));
    assert_eq!(b.app.user.depth, Depth::K32);
}

/// With Acquisition Peak, 64K is refused (-224) and a stored 64K becomes 32K: one channel at 64K,
/// then `:ACQ:MOD PEAK;DEPM 64K` -> DEPM? 32K (Peak coerced the stored 64K, the 64K set is
/// refused); the Setup is PEAK at K32. With the fw's FFT view on (`Facts::fft`) the SCPI menu apply
/// keeps Sample. The HDS2202 starts at 32K, its longest record.
#[test]
fn depmem_64k_not_with_peak() {
    let mut b = Bench::new();
    let (longest, word) = crate::board_facts::longest_record();
    b.run(&format!(":CH2:DISPlay OFF;:HORizontal:SCALe 1ms;:ACQuire:DEPMem {word}"));
    b.no_error();
    assert_eq!(b.app.user.depth, longest);
    b.run(":ACQ:MOD PEAK;DEPM 64K");
    assert!(b.err().starts_with("-224,"), "64K refused with Peak");
    assert_eq!(b.run(":ACQ:DEPM?"), "32K");
    assert_eq!(b.run(":ACQ:MOD?"), "PEAK");
    assert_eq!(b.app.user.depth, Depth::K32);
    assert!(
        b.app.user.mode.is_peak() && b.app.user.acq().derive().peak_active(),
        "{:?}",
        *b.app.user
    );
    assert!(b.head().contains(r#""TYPE":"PEAK","DEPMEM":"32K""#));
    // FFT view on: a menu apply keeps Sample; off again: Peak back
    b.facts.fft.on = true;
    b.run(":ACQ:MOD PEAK");
    assert!(!b.app.user.mode.is_peak());
    b.facts.fft.on = false;
    b.run(":ACQ:MOD PEAK");
    assert!(b.app.user.mode.is_peak());
}

/// `:ACQuire:MODe HRES` is the third Acquisition option (not Peak, the longest record still
/// allowed).
#[test]
fn acquire_mode_hres_set_query() {
    let mut b = Bench::new();
    b.run(":ACQ:MOD HRES");
    b.no_error();
    assert_eq!(b.run(":ACQ:MOD?"), "HRES");
    assert_eq!(b.app.user.mode, scope_core::setup::AcqMode::HiRes);
    assert!(
        !b.app.user.mode.is_peak()
            && !b.app.user.acq().derive().peak_active()
            && b.app.user.acq().derive().regs.mode == scope_core::setup::AcqMode::HiRes
    );
    assert!(b.head().contains(r#""TYPE":"HRES""#), "{}", b.head());
    let (longest, word) = crate::board_facts::longest_record();
    b.run(&format!(":CH2:DISPlay OFF;:HORizontal:SCALe 1ms;:ACQuire:DEPMem {word}"));
    b.no_error();
    assert_eq!(b.app.user.depth, longest, "HiRes is a Sample record: {word} stays");
    b.run(":ACQ:MOD HRES");
    b.no_error();
    assert_eq!(b.run(":ACQ:MOD?"), "HRES");
}

/// `:ACQuire:MODe ETS` reaches the 4th Acquisition option (hold::ACQ_ETS): the user setting is ETS,
/// the bus runs as Sample (the Setup mode), the query answers ETS; a Hold mode then sets
/// Acquisition back to Sample.
#[test]
fn acquire_mode_ets_set_query() {
    let mut b = Bench::new();
    b.run(":ACQ:MOD ETS");
    b.no_error();
    assert_eq!(b.run(":ACQ:MOD?"), "ETS");
    assert!(b.app.settings.ets());
    assert_eq!(b.app.user.mode, scope_core::setup::AcqMode::Sample, "ETS runs the bus as Sample");
    b.app.settings.set_hold(1);
    assert_eq!(b.run(":ACQ:MOD?"), "SAMPle");
    b.run(":ACQ:MOD SAMP");
    b.no_error();
    assert!(!b.app.settings.ets());
    b.app.settings.set_hold(2);
    b.run(":ACQ:MOD ETS");
    b.no_error();
    assert_eq!(
        (b.run(":ACQ:MOD?").as_str(), b.app.settings.hold()),
        ("ETS", 0),
        "a remote ETS sets Hold to Normal, as the key does"
    );
}

/// `:ACQuire:LPASs OFF|1|2|3|4` = the acquisition low-pass k (menu Low-pass), query = the word; the
/// Setup carries it into the 0x23 row (`AcqRegs::lp`) in every mode; an out-of-range word is a
/// -224/-108 style parameter error and changes nothing.
#[test]
fn acquire_lpass_set_query() {
    let mut b = Bench::new();
    assert_eq!(b.run(":ACQ:LPAS?"), "OFF");
    b.run(":ACQ:LPAS 3");
    b.no_error();
    assert_eq!(b.run(":ACQ:LPAS?"), "3");
    assert_eq!(b.app.user.seg_lp.lp(), 3);
    assert_eq!(b.app.user.acq().derive().regs.lp, 3);
    b.run(":ACQ:MOD HRES");
    assert_eq!(b.app.user.acq().derive().regs.lp, 3, "combines with HiRes");
    b.run(":ACQ:LPAS OFF");
    b.no_error();
    assert_eq!((b.run(":ACQ:LPAS?"), b.app.user.seg_lp.lp()), ("OFF".into(), 0));
    b.run(":ACQ:LPAS 5");
    assert!(!b.err().starts_with("0,"), "5 is not an option");
    assert_eq!(b.app.user.seg_lp.lp(), 0);
    b.run(":ACQ:LPAS 2");
    b.no_error();
    b.run(":ACQ:LPAS OFF");
    b.no_error();
}

/// Math acquires both channels: with one channel on, 64K is refused and the query and HEAD name the
/// record that runs. The HDS2202 starts at 32K, its longest record.
#[test]
fn depth_64k_with_math_on() {
    let mut b = Bench::new();
    let (_, word) = crate::board_facts::longest_record();
    b.run(&format!(":CH2:DISPlay OFF;:HORizontal:SCALe 1ms;:ACQuire:DEPMem {word}"));
    b.no_error();
    b.app.settings.set_math(1);
    assert_eq!(b.run(":ACQuire:DEPMem?"), "32K", "Math on at 64K");
    b.run(":ACQuire:DEPMem 64K");
    assert!(b.err().starts_with("-224,"), "refused with Math on");
    b.run(":DISPlay:MENutime 5S");
    b.no_error();
    assert_eq!((b.run(":ACQuire:DEPMem?").as_str(), b.app.user.depth), ("32K", Depth::K32));
}

/// Deep-depth `:ACQuire:DEPMem 64K` only with exactly one channel on (else -224, value unchanged);
/// at 64K switching CH2 on stores 32K (DEPMem? and HEAD answer 32K), switching it off again keeps
/// 32K. The HDS2202 refuses it with one channel on too.
#[test]
fn depmem_64k_one_channel_only() {
    let mut b = Bench::new();
    b.run(":ACQuire:DEPMem 64K");
    assert!(b.err().starts_with("-224,"), "two channels on");
    assert_eq!(b.app.user.depth, Depth::K4);
    b.run(":CH2:DISPlay OFF;:HORizontal:SCALe 1ms;:ACQuire:DEPMem 64K");
    if crate::board_facts::is_hds2202() {
        assert!(b.err().starts_with("-224,"), "no 64K on this board");
        assert_eq!((b.app.user.depth, b.run(":ACQuire:DEPMem?").as_str()), (Depth::K4, "4K"));
        return;
    }
    b.no_error();
    assert_eq!(b.app.user.depth, Depth::K64);
    assert_eq!(b.run(":ACQuire:DEPMem?"), "64K");
    let h = b.head();
    assert!(h.contains(r#""DEPMEM":"64K""#) && h.contains(r#""SAMPLERATE":"5MSa/s""#), "{h}");
    b.run(":CH2:DISPlay ON");
    b.no_error();
    assert_eq!((b.app.user.depth, b.run(":ACQuire:DEPMem?").as_str()), (Depth::K32, "32K"));
    assert!(b.head().contains(r#""DEPMEM":"32K""#));
    b.run(":CH2:DISPlay OFF");
    assert_eq!((b.app.user.depth, b.run(":ACQuire:DEPMem?").as_str()), (Depth::K32, "32K"));
}

/// With the console `SHADOW DEPTH` override set (fw remote_facts -> `depth_override`), an SCPI menu
/// write applies the override as the key path does (Setup unchanged, no SETUP change = no restart
/// ending a STOP).
#[test]
fn menu_write_keeps_depth_override() {
    let mut b = Bench::new();
    b.facts.depth_override = Some(Depth::S8K);
    b.app.user.depth = Depth::S8K; // the fw's Setup after `SHADOW DEPTH 8192`
    b.take_changes();
    b.run(":DISPlay:MENutime 60S");
    b.no_error();
    assert_eq!(b.app.user.depth, Depth::S8K);
    assert_eq!(b.take_changes() & change::SETUP, 0, "no restart");
    b.facts.depth_override = None;
    b.run(":DISPlay:MENutime 10S");
    assert_eq!(b.app.user.depth, Depth::K4, "menu depth back without the override");
}

/// A query sees the sets before it in the same message (the view overlays the pending ops); the App
/// changes only after the message (fold = `scpi_link::apply_ops`).
#[test]
fn query_sees_earlier_set_of_the_message() {
    let mut b = Bench::new();
    b.run(":CH1:PROBe 1X");
    b.take_changes();
    assert_eq!(b.run(":CH1:SCALe 1V;:CH1:SCALe?"), "1e+00");
    assert_eq!(b.run(":CH1:SCALe 2V;:CH1:SCALe?;:CH1:SCALe 5V;:CH1:SCALe?"), "2e+00;5e+00");
    assert_eq!(b.run(":FUNCtion SQUare;:FUNCtion?"), "SQUare");
    assert_eq!(b.run(":MODe AG;:MODe?"), "AG");
    b.no_error();
}

/// The ops keep message order (Run/Stop before or after a setup change as written); state ops (menu
/// values, user Setup, generator) merge into one per kind while only state ops follow (one
/// acquisition restart).
#[test]
fn ops_keep_message_order() {
    let mut b = Bench::new();
    assert_eq!(b.ops(":RUNning STOP;:CH1:SCALe 1V"), [change::RUN, change::SETUP]);
    assert_eq!(b.ops(":CH1:SCALe 2V;:RUNning STOP"), [change::SETUP, change::RUN]);
    assert_eq!(b.ops(":CH1:SCALe 1V;:CH1:OFFSet 1;:HORizontal:SCALe 1ms"), [change::SETUP]);
    assert_eq!(
        b.ops(":CH1:SCALe 1V;:RUNning STOP;:CH1:SCALe 2V"),
        [change::SETUP, change::RUN, change::SETUP]
    );
    assert_eq!(b.ops(":CH1:COUPling AC;:CH2:COUPling AC"), [change::MENU, change::SETUP]);
    b.no_error();
}

/// `DATA2` is two menu sets (high and low nibble): with the op queue one slot short or full a set
/// of it stages both or neither (the second nibble merges into the op of the first), never the high
/// nibble alone.
#[test]
fn data2_with_the_queue_nearly_full_stages_both_nibbles_or_neither() {
    for runs in crate::scpi_tree::PENDING - 4..=crate::scpi_tree::PENDING {
        let mut b = Bench::new();
        let msg = (0..runs)
            .map(|k| if k % 2 == 0 { ":RUNning STOP" } else { ":RUNning RUN" })
            .chain([":TRIG:SER:DATA2 90", ":TRIG:SER:DATA2?"])
            .collect::<Vec<_>>()
            .join(";");
        let full = runs == crate::scpi_tree::PENDING;
        assert_eq!(b.run(&msg), if full { "0" } else { "90" }, "{runs} ops before it");
        assert_eq!(b.err().starts_with("-223,"), full, "{runs}");
    }
}

/// More than PENDING ops in one message = -223 (Too much data) once, the ops before it kept.
#[test]
fn too_many_ops_is_too_much_data() {
    let mut b = Bench::new();
    let n = crate::scpi_tree::PENDING + 1;
    let msg = (0..n)
        .map(|k| if k % 2 == 0 { ":RUNning STOP" } else { ":RUNning RUN" })
        .collect::<Vec<_>>()
        .join(";");
    let ops = b.ops(&msg);
    assert_eq!(ops.len(), crate::scpi_tree::PENDING);
    assert!(ops.iter().all(|&c| c == change::RUN));
    assert!(b.err().starts_with("-223,"));
    b.no_error();
}

/// The op queue is small tags (the state payloads staged once in Pending), so the fw frames that
/// hold an Instrument or walk the queue stay small. 24 B of the limit are the generator record's
/// noise scale per band (`gen::FlatLimit::band_uv`), 8 B the trigger qualifier and its image flag
/// (two bytes in `UserSettings`; the generator record rounds the size up to a multiple of 8), 16 B
/// the staged FFT view.
#[test]
fn op_queue_is_small() {
    use core::mem::size_of;
    let (op, pending) = (size_of::<Op>(), size_of::<crate::scpi_tree::Pending>());
    assert!(op <= 2, "Op {op}");
    assert!(pending <= 304, "Pending {pending}");
}

#[test]
fn serial_trigger_nodes_round_trip() {
    let mut b = Bench::new();
    assert_eq!(b.run(":TRIG:TYPE?"), "EDGE");
    assert_eq!(b.run(":TRIG:SER:DATA?"), "0");
    b.run(":TRIG:TYPE SER");
    b.run(":TRIG:SERial:DATA 167");
    assert_eq!(b.run(":TRIGger:TYPE?"), "SERial");
    assert_eq!(b.run(":TRIGger:SERial:DATA?"), "167");
    assert_eq!(b.app.settings.get(Setting::TriggerDigit2), 0);
    assert_eq!(
        (b.app.settings.get(Setting::TriggerDigit1), b.app.settings.get(Setting::TriggerDigit0)),
        (0xA, 7)
    );
    assert_eq!(b.app.user().trig_qual.serial(), 167);
    assert_eq!(b.app.user().trig_qual.kind, scope_core::acq::TrigKind::Serial);
    b.no_error();
    // UART: a byte; 256 is out of range
    b.run(":TRIG:SER:DATA 256");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    // I2C: the 7-bit address 0..127 (the saved address byte reads as its low 7 bits)
    use scope_core::decode::menu::{Protocol, with_protocol};
    let set_proto = |b: &mut Bench, p: Protocol| {
        let decode = with_protocol(b.app.settings.decode(), p);
        b.app.settings.set_decode(decode);
    };
    set_proto(&mut b, Protocol::I2c);
    b.run(":TRIG:SER:DATA 127");
    assert_eq!(b.run(":TRIG:SER:DATA?"), "127");
    b.no_error();
    b.run(":TRIG:SER:DATA 128");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    b.run(":TRIG:SER:RW WRIT");
    assert_eq!(b.run(":TRIG:SER:RW?"), "WRITe");
    // CAN: 0..0x7FF, with :EXTended ON 0..0x1FFFFFFF over Digit 7..3
    set_proto(&mut b, Protocol::Can);
    b.run(":TRIG:SER:DATA 2048");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    b.run(":TRIG:SER:EXT ON");
    b.fold(); // the range of DATA follows the applied Ext
    b.run(":TRIG:SER:DATA 305418506");
    assert_eq!(b.run(":TRIG:SER:EXTended?"), "ON");
    assert_eq!(b.run(":TRIG:SER:DATA?"), "305418506");
    assert_eq!(b.app.settings.get(Setting::TriggerDigit7), 1);
    b.run(":TRIG:SER:DATA 536870912");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    b.run(":TRIG:SER:DATA2 90");
    b.run(":TRIG:SER:DATA2:STAT ON");
    assert_eq!(
        (b.run(":TRIG:SER:DATA2?"), b.run(":TRIG:SER:DATA2:STATe?")),
        ("90".into(), "ON".into())
    );
    b.run(":TRIG:SER:DATA2 256");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    b.no_error();
}

/// `:TRIGger:TYPE` takes every word of its vocabulary (short or long form) and answers the long
/// one; a word outside it is -224 and the type stays.
#[test]
fn trigger_type_vocabulary_round_trips() {
    let mut b = Bench::new();
    for (set, reply) in [
        ("EDGE", "EDGE"),
        ("PULS", "PULSe"),
        ("TIM", "TIMeout"),
        ("RUNT", "RUNT"),
        ("SLOP", "SLOPe"),
        ("WIND", "WINDow"),
        ("SER", "SERial"),
        ("SERial", "SERial"),
        ("EDGE", "EDGE"),
    ] {
        b.run(&std::format!(":TRIG:TYPE {set}"));
        b.no_error();
        assert_eq!(b.run(":TRIG:TYPE?"), reply, "{set}");
    }
    b.run(":TRIG:TYPE PULS");
    b.run(":TRIG:TYPE NOPE");
    assert!(b.err().starts_with("-224"));
    assert_eq!(b.run(":TRIG:TYPE?"), "PULSe", "a refused word keeps the type");
}

/// `:TRIGger:SERial:DATA` tops out by the decode protocol (`serial_data_top`): one row per limit,
/// the top is taken and reads back, the next value is -222 and the value stays.
#[test]
fn serial_trigger_data_range_per_protocol() {
    // (messages that make the protocol current, the top, its name for the failure text)
    let rows: [(&str, i64, &str); 12] = [
        (":DEC:TYPE OFF", 255, "no decode"),
        (":DEC:TYPE UART", 255, "UART byte"),
        (":DEC:TYPE SPI", 255, "SPI word"),
        (":DEC:TYPE I2C", 127, "I2C 7-bit address"),
        (":DEC:TYPE CAN", 0x7FF, "CAN standard ID"),
        (":DEC:TYPE CAN;:TRIG:SER:EXT ON", 0x1FFF_FFFF, "CAN extended ID"),
        (":DEC:TYPE LIN", 63, "LIN ID"),
        (":DEC:TYPE DMX", 255, "DMX"),
        (":DEC:TYPE ONEW", 255, "1-Wire"),
        (":DEC:TYPE NEC", 255, "NEC"),
        (":DEC:TYPE MODB", 255, "Modbus"),
        (":DEC:TYPE DALI", 255, "DALI"),
    ];
    for (protocol, top, what) in rows {
        let mut b = Bench::new();
        b.run(":TRIG:TYPE SER");
        b.run(protocol);
        b.fold(); // the range of DATA follows the applied Ext
        b.no_error();
        b.run(&std::format!(":TRIG:SER:DATA {top}"));
        b.no_error();
        assert_eq!(b.run(":TRIG:SER:DATA?"), std::format!("{top}"), "{what}");
        b.run(&std::format!(":TRIG:SER:DATA {}", top + 1));
        assert_eq!(b.err(), "-222,\"Data out of range\"", "{what}");
        assert_eq!(b.run(":TRIG:SER:DATA?"), std::format!("{top}"), "{what}: the value stays");
    }
}

/// DALI has an input channel, no rate and no serial trigger; switched off with 7 data bits kept,
/// the trigger runs as a 7-bit UART.
#[test]
fn dali_is_set_and_read() {
    use scope_core::decode::menu::DecodeItem;
    let mut b = Bench::new();
    b.run(":DEC:TYPE DALI;:DEC:INP CH2");
    b.no_error();
    assert_eq!(b.run(":DEC:TYPE?;:DEC:INP?;:DEC:BAUD?"), "DALI;CH2;0");
    b.run(":TRIG:TYPE SER");
    assert_ne!(b.run(":TRIG:TYPE?"), "SERial");
    b.err();
    let o = DecodeItem::Bits.put(b.app.settings.decode(), 1);
    assert_eq!(scope_core::user::serial_data_top(o, false), 127);
}

/// UART with 7 data bits: the trigger matches the low 7 bits of the byte, so `:TRIGger:SERial:DATA`
/// tops out at 127 (the Bits item has no SCPI word: the menu / a loaded setup sets it); with 8 bits
/// 255 is taken. A Bits change clears the digits above the top, as a change of the protocol does.
#[test]
fn serial_trigger_data_top_follows_the_uart_bits() {
    use scope_core::decode::menu::DecodeItem;
    let mut b = Bench::new();
    b.run(":TRIG:TYPE SER");
    b.run(":DEC:TYPE UART");
    b.fold();
    b.run(":TRIG:SER:DATA 255");
    b.no_error();
    assert_eq!(b.run(":TRIG:SER:DATA?"), "255", "8 bits: the byte");
    let d = b.app.settings.decode();
    b.app.settings.set_decode(DecodeItem::Bits.put(d, 1));
    b.fold();
    assert_eq!(b.run(":TRIG:SER:DATA?"), "127", "7 bits: the digits above the top are cleared");
    b.run(":TRIG:SER:DATA 128");
    assert_eq!(b.err(), "-222,\"Data out of range\"", "7 bits: 128 refused");
    b.run(":TRIG:SER:DATA 127");
    b.no_error();
    let d = b.app.settings.decode();
    b.app.settings.set_decode(DecodeItem::Bits.put(d, 0));
    b.fold();
    b.run(":TRIG:SER:DATA 128");
    b.no_error();
    assert_eq!(b.run(":TRIG:SER:DATA?"), "128", "8 bits: taken");
}

/// The decode protocol of the same message counts for the serial trigger: its range, its lanes and
/// the Setup.
#[test]
fn serial_trigger_follows_the_staged_protocol() {
    use scope_core::acq::TrigKind;
    let mut b = Bench::new();
    b.run(":TRIG:TYPE SER");
    b.run(":DEC:TYPE CAN;:TRIG:SER:DATA 2047");
    b.no_error();
    assert_eq!(b.run(":TRIG:SER:DATA?"), "2047");
    assert_eq!(b.app.user().trig_qual.serial_value().id, 2047);
    assert_eq!(b.app.user().trig_qual, b.app.settings.choices().trig_qual);
    assert_eq!(b.app.user().trig_decode, b.app.settings.choices().trig_decode);
    b.run(":DEC:TYPE UART;:TRIG:SER:DATA 256");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    // LIN IDs are 0..63: 63 is taken, 64 is refused and the value stays
    b.run(":DEC:TYPE LIN");
    b.no_error();
    b.run(":TRIG:SER:DATA 63");
    b.no_error();
    assert_eq!(b.run(":TRIG:SER:DATA?"), "63");
    b.run(":TRIG:SER:DATA 64");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    assert_eq!(b.run(":TRIG:SER:DATA?"), "63");
    b.run(":DEC:TYPE UART");
    b.no_error();
    // the protocol or the rate alone, no trigger command: the Setup follows
    b.run(":TRIG:SER:DATA 85");
    for m in [":DEC:TYPE CAN", ":DEC:TYPE UART", ":DEC:BAUD 19200"] {
        let trigger = |s: &Setup| (s.trig_qual, s.trig_decode);
        let before = trigger(b.app.user());
        b.run(m);
        assert_ne!(trigger(b.app.user()), before, "{m}");
        let c = b.app.settings.choices();
        assert_eq!(trigger(b.app.user()), (c.trig_qual, c.trig_decode), "{m}");
    }
    // I2C with CH2 off ends Mode Serial, in the menu and in the Setup
    b.run(":CH2:DISP OFF");
    b.run(":DEC:TYPE I2C");
    assert_eq!(b.run(":TRIG:TYPE?"), "EDGE");
    assert_eq!(b.app.user().trig_qual.kind, TrigKind::Edge);
    b.no_error();
    b.run(":TRIG:TYPE SER");
    assert!(b.err().starts_with("-221,"));
    // a menu change ahead of the protocol in the message: the values are checked against the new
    // protocol
    b.run(":TRIG:SER:DATA 7;:DEC:TYPE UART;:TRIG:TYPE SER");
    b.no_error();
    assert_eq!(b.run(":TRIG:TYPE?"), "SERial");
    assert_eq!(b.app.user().trig_qual, b.app.settings.choices().trig_qual);
}

/// An I2C serial trigger needs both channels: `:CH2:DISPlay OFF` ends Mode Serial as Edge in the
/// menu, the query and the Setup.
#[test]
fn channel_off_ends_an_i2c_serial_trigger_as_edge() {
    use scope_core::acq::TrigKind;
    for ch in ["CH1", "CH2"] {
        let mut b = Bench::new();
        b.run(":DEC:TYPE I2C;:TRIG:TYPE SER");
        b.no_error();
        assert_eq!(b.app.user().trig_qual.kind, TrigKind::Serial);
        b.run(&format!(":{ch}:DISP OFF"));
        b.no_error();
        assert_eq!(b.run(":TRIG:TYPE?"), "EDGE", "{ch}");
        assert_eq!(b.app.user().trig_qual.kind, TrigKind::Edge, "{ch}");
        assert_eq!(b.app.user().trig_qual, b.app.settings.choices().trig_qual, "{ch}");
    }
}

/// A sweep Stop set while FM runs is the Stop of the next sweep: FM limits its Deviation only.
#[test]
fn a_sweep_stop_set_under_fm_is_the_stop_of_the_sweep() {
    let mut b = Bench::new();
    b.run(":FUNC:FREQ 1000");
    b.run(":FUNC:MOD FM");
    b.run(":FUNC:SWE:STOP 20000");
    assert_eq!(b.run(":FUNC:FM:DEV?"), "9.990000e+02");
    b.run(":FUNC:MOD SWE");
    assert_eq!(b.run(":FUNC:SWE:STOP?"), "2.000000e+04");
    b.no_error();
}

#[test]
fn gen_mod_nodes_round_trip() {
    use scope_core::gen_settings::ModMode;
    let mut b = Bench::new();
    assert_eq!(b.run(":FUNC:MOD?"), "OFF");
    for (set, q, mode) in [
        ("SWEep", "SWE", ModMode::Sweep),
        ("AM", "AM", ModMode::Am),
        ("FM", "FM", ModMode::Fm),
        ("BURSt", "BURS", ModMode::Burst),
        ("off", "OFF", ModMode::Off),
        ("BURS", "BURS", ModMode::Burst),
        ("OFF", "OFF", ModMode::Off),
    ] {
        b.run(&format!(":FUNCtion:MODulation {set}"));
        assert_eq!(b.run(":FUNCtion:MODulation?"), q);
        assert_eq!(b.app.gen.modulation().mode(), mode);
    }
    assert_eq!(b.take_changes(), change::GEN);
    b.run(":FUNC:MOD SINE");
    assert_eq!(b.err(), "-224,\"Illegal parameter value\"");
    b.no_error();
    // sweep
    b.run(":FUNC:SWE:STOP 2.5kHz");
    b.run(":FUNC:SWE:TIME 2.5");
    b.run(":FUNC:SWE:SPAC LOG");
    assert_eq!(b.run(":FUNC:SWE:STOP?;TIME?;SPAC?"), "2.500000e+03;2.500000e+00;LOG");
    assert_eq!(
        (b.app.gen.modulation().stop_hz(), b.app.gen.modulation().sweep_time_ms()),
        (2500, 2500)
    );
    b.run(":FUNC:SWE:SPAC LINear");
    b.run(":FUNC:SWE:TIME 0.01");
    assert_eq!(b.run(":FUNC:SWEep:SPACing?;TIME?"), "LIN;1.000000e-02");
    b.run(":FUNC:SWE:TIME 0.0001"); // clamps at 1 ms
    assert_eq!(b.run(":FUNC:SWE:TIME?"), "1.000000e-03");
    assert_eq!(b.run(":FUNC:SWE:STOP 1MHZ;STOP?"), "1.000000e+06");
    // AM
    b.run(":FUNC:AM:DEPT 37.5");
    b.run(":FUNC:AM:FREQ 2.5");
    assert_eq!(b.run(":FUNC:AM:DEPT?;FREQ?"), "37.5;2.500000e+00");
    b.run(":FUNC:AM:DEPT 250");
    b.run(":FUNC:AM:FREQ 12345.6");
    assert_eq!(b.run(":FUNC:AM:DEPT?;FREQ?"), "100.0;1.234560e+04");
    b.run(":FUNC:AM:FREQ 50000"); // clamps at 20 kHz
    assert_eq!(b.run(":FUNC:AM:FREQ?"), "2.000000e+04");
    b.run(":FUNC:AM:FREQ 0.01");
    assert_eq!(b.run(":FUNC:AM:FREQ?"), "1.000000e-01");
    // FM
    b.run(":FUNC:FM:DEV 500");
    b.run(":FUNC:FM:FREQ 3");
    assert_eq!(b.run(":FUNC:FM:DEV?;FREQ?"), "5.000000e+02;3.000000e+00");
    // AM and FM share the one modulating rate (GenMod::rate_dhz)
    assert_eq!(b.run(":FUNC:AM:FREQ?"), "3.000000e+00");
    b.no_error();
}

/// The sweep time and the burst period are two settings. Defect 1: `:FUNC:BURS:PER` in Sweep mode
/// does not overwrite the sweep time. Defect 2: Burst -> Sweep with a sub-ms (or over-max) burst
/// period keeps the sweep time. The burst period is kept >= its carrier minimum in every mode
/// (`:BURS:NCYC`, the carrier), so Burst entry reads it valid.
#[test]
fn gen_mod_sweep_time_and_burst_period_split() {
    let mut b = Bench::new();
    b.run(":FUNC:FREQ 1000");
    b.run(":FUNC:MOD SWE");
    b.run(":FUNC:SWE:TIME 2.5");
    // defect 1: a burst period set in Sweep mode (clamped against the carrier: 5 cycles at 1 kHz =
    // 5.001 ms)
    b.run(":FUNC:BURS:NCYC 5");
    b.run(":FUNC:BURS:PER 0.001");
    assert_eq!(b.run(":FUNC:SWE:TIME?"), "2.500000e+00");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "5.001000e-03");
    // defect 2: a sub-ms burst period, then Burst -> Sweep
    b.run(":FUNC:BURS:NCYC 1");
    b.run(":FUNC:FREQ 10000");
    b.run(":FUNC:MOD BURS");
    b.run(":FUNC:BURS:PER 0.0002");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "2.000000e-04");
    b.run(":FUNC:MOD SWE");
    assert_eq!(b.run(":FUNC:SWE:TIME?"), "2.500000e+00");
    // ... and an over-max (> 100 s sweep range) one
    b.run(":FUNC:MOD BURS");
    b.run(":FUNC:BURS:PER 1000");
    b.run(":FUNC:MOD SWE");
    assert_eq!(b.run(":FUNC:SWE:TIME?"), "2.500000e+00");
    // the sweep time does not leak into the burst period either
    b.run(":FUNC:SWE:TIME 0.1");
    b.run(":FUNC:MOD BURS");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "3.435974e+01"); // BURST_US_MAX (2^32-1 clocks at 125 MHz)
    // more cycles in Sweep mode push the (hidden) burst period up: Burst entry reads it valid
    b.run(":FUNC:BURS:PER 0.0002");
    b.run(":FUNC:MOD SWE");
    b.run(":FUNC:BURS:NCYC 3");
    b.run(":FUNC:MOD BURS");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "3.010000e-04");
    b.no_error();
}

#[test]
fn gen_mod_burst_count_is_cut_to_the_period_register() {
    let mut b = Bench::new();
    b.run(":FUNC:FREQ 1");
    b.run(":FUNC:BURS:NCYC 100");
    let n: u32 = b.run(":FUNC:BURS:NCYC?").parse().unwrap();
    let per: f64 = b.run(":FUNC:BURS:PER?").parse().unwrap();
    assert!(n < 100, "NCYC {n}");
    assert!(per >= f64::from(n), "PER {per} holds {n} cycles of 1 s");
}

/// `:FUNC <built-in Arb>` after a serial test frame as the Type: the frequency stays, the frame's
/// bit rate is not applied.
#[test]
fn function_builtin_arb_keeps_the_frequency_after_a_serial_type() {
    let mut b = Bench::new();
    let serial = "CAN";
    b.run(&format!(":FUNC {serial}"));
    assert_eq!(b.run(":FUNC?"), serial);
    // the frame is still the Type when the Arb is set: its bit rate is not applied to the frequency
    let f = b.run(":FUNC:FREQ?");
    let builtin = "AMPalt";
    b.run(&format!(":FUNC {builtin}"));
    assert_eq!(b.run(":FUNC?"), builtin);
    assert_eq!(b.run(":FUNC:FREQ?"), f);
    // the frame held as the Type under another shape: the user's frequency stays
    b.run(&format!(":FUNC {serial}"));
    b.run(":FUNC SINE");
    b.run(":FUNC:FREQ 1234");
    let f = b.run(":FUNC:FREQ?");
    b.run(&format!(":FUNC {builtin}"));
    assert_eq!(b.run(":FUNC:FREQ?"), f);
    b.no_error();
}

/// A period that rounds to 0 us or is negative is out of range, the burst stays periodic.
#[test]
fn gen_burst_period_rounding_to_zero_or_negative_is_refused() {
    let mut b = Bench::new();
    b.run(":FUNC:BURS:PER 0.02");
    for bad in ["1E-7", "-0.01"] {
        b.run(&format!(":FUNC:BURS:PER {bad}"));
        assert_eq!(b.err(), "-222,\"Data out of range\"", "{bad}");
        assert_eq!(b.run(":FUNC:BURS:PER?"), "2.000000e-02", "{bad}");
    }
    b.run(":FUNC:BURS:PER -0");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "MAN"); // a literal zero stays manual
}

#[test]
fn gen_mod_burst_and_trigger() {
    let mut b = Bench::new();
    b.run(":FUNC:FREQ 1000");
    b.run(":FUNC:BURS:NCYC 5");
    b.run(":FUNC:BURS:PER 0.01");
    assert_eq!(b.run(":FUNC:BURS:NCYC?;PER?"), "5;1.000000e-02");
    b.run(":FUNC:BURS:NCYC 0");
    assert_eq!(b.run(":FUNC:BURS:NCYC?"), "1");
    b.run(":FUNC:BURS:NCYC 99999");
    assert_eq!(b.run(":FUNC:BURS:NCYC?"), "34359"); // the most cycles of 1 kHz in BURST_US_MAX
    b.run(":FUNC:BURS:NCYC 3");
    b.run(":FUNC:BURS:PER MANual");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "MAN");
    assert!(b.app.gen.modulation().manual());
    b.run(":FUNC:BURS:PER 0.02");
    assert_eq!(
        (b.run(":FUNC:BURS:PER?"), b.app.gen.modulation().manual()),
        ("2.000000e-02".into(), false)
    );
    b.run(":FUNC:BURS:PER 0");
    assert_eq!(b.run(":FUNC:BURS:PER?"), "MAN");
    b.run(":FUNC:BURS:PER BOGUS");
    assert_eq!(b.err(), "-224,\"Illegal parameter value\"");
    b.no_error();
    // trigger: only Burst + manual
    b.take_changes();
    b.run(":FUNC:BURS:TRIG");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.run("*TRG");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.run(":FUNC:MOD BURS");
    b.run(":FUNC:BURS:PER 0.02"); // periodic start: no manual trigger
    b.run("*TRG");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.run(":FUNC:BURS:PER MAN");
    b.take_changes();
    b.run(":FUNC:BURS:TRIG");
    assert_eq!((b.trigs, b.take_changes()), (1, change::GEN_TRIG));
    b.run("*TRG");
    assert_eq!(b.trigs, 2);
    // one message: the mode set and the trigger both apply, in message order (mode first)
    b.run(":FUNC:MOD OFF");
    b.run(":FUNC:MOD BURS;:FUNC:BURS:TRIG;*TRG");
    // (Bench::run folds the message: the mode set is visible to the trigger of the same message)
    assert_eq!(b.trigs, 4);
    b.run(":FUNC:BURS:TRIG 1");
    assert_eq!(b.err(), "-108,\"Parameter not allowed\"");
    b.no_error();
}

#[test]
fn gen_mod_off_and_reset() {
    use scope_core::gen_settings::ModMode;
    let mut b = Bench::new();
    b.run(":FUNC:MOD AM;:FUNC:AM:DEPT 20");
    // Off and *RST work, queries answer the settings
    b.run(":FUNC:MOD OFF");
    assert_eq!(b.run(":FUNC:MOD?;:FUNC:AM:DEPT?"), "OFF;20.0");
    b.no_error();
    // *RST: mode Off again, the values default
    b.run(":FUNC:MOD FM;:FUNC:FM:DEV 77");
    assert_eq!(b.app.gen.modulation().mode(), ModMode::Fm);
    b.run("*RST");
    assert_eq!(b.app.gen.modulation().mode(), ModMode::Off);
    assert_eq!(b.run(":FUNC:MOD?;:FUNC:FM:DEV?"), "OFF;1.000000e+04");
    b.run("*RST");
    b.no_error();
}

/// The host learns that the output is out of the model's specification: its frequency is played.
#[test]
fn specification_says_out_above_the_top_frequency_of_the_model() {
    let mut b = Bench::new();
    b.app.set_generator(scope_core::model::Model::of_tag("HDS272S_1").profile.generator);
    assert_eq!(b.run(":FUNC:FREQ 25e6;SPEC?"), "IN");
    assert_eq!(b.run(":FUNC:FREQ 26e6;SPEC?;FREQ?"), "OUT;2.600000e+07");
    b.app.set_generator(scope_core::model::Model::of_tag("HDS272SE_1").profile.generator);
    assert_eq!(b.run(":FUNC:FREQ 30e6;SPEC?"), "IN");
    b.no_error();
}

/// `:FUNCtion:NOISe` 0..=7 (0 = off): set / query, clamping, any mode, *RST = 0.
#[test]
fn gen_noise_level_set_query_gate_reset() {
    let mut b = Bench::new();
    assert_eq!(b.run(":FUNC:NOIS?"), "0");
    b.run(":FUNC:NOIS 5");
    assert_eq!((b.run(":FUNC:NOIS?"), b.app.gen.noise()), ("5".into(), 5));
    assert_eq!(b.take_changes(), change::GEN);
    // the level rides along with a modulation mode and keeps its value across a mode change
    b.run(":FUNC:MOD AM");
    assert_eq!(b.run(":FUNC:NOIS?"), "5");
    b.run(":FUNC:NOIS 9");
    assert_eq!(b.run(":FUNC:NOIS?"), "7");
    b.run(":FUNC:NOIS -3");
    assert_eq!(b.run(":FUNC:NOIS?"), "0");
    b.no_error();
    b.run(":FUNC:NOIS");
    assert!(b.err().starts_with("-109"));
    // *RST sets 0
    b.run(":FUNC:NOIS 3");
    b.run("*RST");
    assert_eq!(b.run(":FUNC:NOIS?"), "0");
}

/// `:ACQuire:SEGMents` is the user's choice (Off|2|4|8|16 = `SegLp::segments` 0..4), a Setup change
/// that restarts the acquisition; the saved menu values are not touched (runtime only).
#[test]
fn segments_choice_set_and_query() {
    let mut b = Bench::new();
    assert_eq!(b.run(":ACQuire:SEGMents?"), "OFF");
    // (word, log2 of the count, change bits): OFF again stages nothing
    let rows = [
        ("2", 1, change::SETUP),
        ("4", 2, change::SETUP),
        ("8", 3, change::SETUP),
        ("16", 4, change::SETUP),
        ("OFF", 0, change::SETUP),
        ("off", 0, 0),
    ];
    for (word, log2, bits) in rows {
        b.run(&format!(":ACQ:SEGM {word}"));
        assert_eq!(b.take_changes(), bits, "{word}");
        assert_eq!(b.app.user.seg_lp.segments(), log2, "{word}");
        assert_eq!(b.run(":ACQ:SEGM?"), ["OFF", "2", "4", "8", "16"][log2 as usize], "{word}");
    }
    b.no_error();
    // not a choice: -224 / -104, the setting stays
    b.run(":ACQ:SEGM 4");
    b.take_changes();
    b.run(":ACQ:SEGM 3");
    assert_eq!(b.err(), "-224,\"Illegal parameter value\"");
    b.run(":ACQ:SEGM");
    assert!(b.err().starts_with("-109"));
    assert_eq!((b.run(":ACQ:SEGM?"), b.take_changes()), ("4".into(), 0));
    // a *RST restores Off
    b.run("*RST");
    assert_eq!(b.run(":ACQ:SEGM?"), "OFF");
    // the other ACQuire nodes are untouched
    assert_eq!(b.run(":ACQuire:MODe?"), "SAMPle");
    b.no_error();
}

/// `:ACQuire:SEGMents:COUNt?` / `INDex?` read the fw facts (SEG_COUNT, the shown segment); COUNt
/// takes no value.
#[test]
fn segments_count_and_index_queries() {
    let mut b = Bench::new();
    assert_eq!((b.run(":ACQ:SEGM:COUN?"), b.run(":ACQ:SEGM:IND?")), ("0".into(), "0".into()));
    b.facts.seg = SegFacts { count: 5, index: 3, time_clocks: 0 };
    assert_eq!((b.run(":ACQ:SEGM:COUN?"), b.run(":ACQ:SEGM:IND?")), ("5".into(), "3".into()));
    b.run(":ACQ:SEGM:COUN 4");
    assert!(b.err().starts_with("-113,"), "COUNt is query only");
    b.no_error();
}

/// `:ACQuire:SEGMents:INDex k` (0-based) selects segment k of the held sequence: one `Op::Segment`;
/// refused with no op when not held / not segmented (-221) or k outside 0..COUNt-1 (-222, also
/// negative).
#[test]
fn segments_index_set_and_refusals() {
    let mut b = Bench::new();
    b.facts.seg = SegFacts { count: 4, index: 3, time_clocks: 0 };
    // running (not held): refused
    b.run(":ACQ:SEGM:IND 1");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    assert_eq!((b.segs.len(), b.take_changes()), (0, 0));
    // held, no finished segment (not segmented): refused
    b.facts.stopped = true;
    b.facts.seg = SegFacts { count: 0, index: 0, time_clocks: 0 };
    b.run(":ACQ:SEGM:IND 0");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    // held with 4 finished segments: 0..3 accepted, 4 and -1 out of range
    b.facts.seg = SegFacts { count: 4, index: 3, time_clocks: 0 };
    for k in [0u8, 1, 3] {
        b.run(&format!(":ACQ:SEGM:IND {k}"));
        assert_eq!(b.take_changes(), change::SEGMENT);
    }
    assert_eq!(b.segs, [0, 1, 3]);
    b.no_error();
    for bad in ["4", "-1", "16"] {
        b.run(&format!(":ACQ:SEGM:IND {bad}"));
        assert_eq!(b.err(), "-222,\"Data out of range\"", "{bad}");
    }
    b.run(":ACQ:SEGM:IND 1.6"); // rounds to 2 as the other integer parameters
    assert_eq!(b.segs, [0, 1, 3, 2]);
    b.run(":ACQ:SEGM:IND MAX");
    assert!(b.err().starts_with("-1"), "a word is a data error");
    assert_eq!(b.segs.len(), 4, "no op for a refused set");
    // RUN/STOP in the same message holds first: the pending stop counts
    let mut r = Bench::new();
    r.facts.seg = SegFacts { count: 2, index: 1, time_clocks: 0 };
    r.run(":RUNNing STOP;:ACQ:SEGM:IND 0");
    assert_eq!((r.segs.clone(), r.take_changes()), (std::vec![0], change::RUN | change::SEGMENT));
    r.no_error();
}

/// `:ACQuire:SEGMents:TIME?` = the shown segment's trigger time after segment 0's in seconds (8 ns
/// core clocks, %.9e as the other times), 0 for segment 0; -221 while running or with no finished
/// segment.
#[test]
fn segments_time_query() {
    let mut b = Bench::new();
    b.facts.seg = SegFacts { count: 3, index: 1, time_clocks: 125_000_001 };
    b.run(":ACQ:SEGM:TIME?");
    assert_eq!(b.err(), "-221,\"Settings conflict\"", "running");
    b.facts.stopped = true;
    assert_eq!(b.run(":ACQ:SEGM:TIME?"), "1.000000008e+00");
    b.facts.seg = SegFacts { count: 3, index: 0, time_clocks: 0 };
    assert_eq!(b.run(":ACQ:SEGM:TIME?"), "0.000000000e+00");
    // the 40-bit maximum: 2^40 x 8 ns = 8796.093022208 s
    b.facts.seg = SegFacts { count: 16, index: 15, time_clocks: (1 << 40) - 1 };
    assert_eq!(b.run(":ACQ:SEGM:TIME?"), "8.796093022e+03");
    b.facts.seg = SegFacts { count: 0, index: 0, time_clocks: 0 };
    b.run(":ACQ:SEGM:TIME?");
    assert_eq!(b.err(), "-221,\"Settings conflict\"", "no finished segment");
    b.run(":ACQ:SEGM:TIME 1");
    assert!(b.err().starts_with("-113,"), "TIME is query only");
    b.no_error();
}

/// `:ACQuire:SEGMents:TIME?` follows a Run / Stop sent earlier in the same message, as `INDex?`
/// does.
#[test]
fn segments_time_query_follows_run_stop_of_the_message() {
    let mut b = Bench::new();
    b.facts.seg = SegFacts { count: 3, index: 1, time_clocks: 125_000_001 };
    assert_eq!(b.run(":RUNN STOP;:ACQ:SEGM:TIME?"), "1.000000008e+00");
    b.no_error();
    b.facts.stopped = true;
    b.run(":RUNN RUN;:ACQ:SEGM:TIME?");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
}

/// A SCPI menu write of a value already set gives the user Setup the key path computes from the
/// same menu (`controls::apply_menu` over `menu_choices` with the take-run view), with the FFT view
/// on and with a depth override set, and with Math on (CH2 off in the menu: both paths switch it
/// on, `UserSettings::choices_of`).
mod menu_write_probe {
    use super::*;
    use crate::command::FftView;
    use crate::controls::{apply_menu, menu_choices};
    use scope_core::fft::Fft;

    /// The take-run's view as the key path reads it (`FftView`): the view config and the depth
    /// override.
    struct View(Option<Fft>, Option<Depth>);
    impl FftView for View {
        fn fft_view(&self) -> Option<Fft> {
            self.0
        }
        fn set_fft_view(&mut self, view: &Fft) {
            self.0 = Some(*view);
        }
        fn depth(&self) -> Option<Depth> {
            self.1
        }
    }

    /// The key path's Setup for the bench's menu, then the SCPI write of an already set value: both
    /// Setups.
    fn both(b: &mut Bench, view: &View) -> (Setup, Setup) {
        let mut key = *b.app.user;
        apply_menu(&mut key, &menu_choices(&b.app.settings, view), b.facts.means, None);
        let before = b.app.settings.values();
        b.run(":DISPlay:MENutime 10S");
        b.no_error();
        assert_eq!(b.app.settings.values(), before, "the written value was already set");
        (key, *b.app.user)
    }

    #[test]
    fn fft_view_on() {
        let mut b = Bench::new();
        let fft = Fft { on: true, ..Default::default() };
        b.facts.fft = fft;
        let (key, scpi) = both(&mut b, &View(Some(fft), None));
        assert_eq!(scpi, key);
    }

    #[test]
    fn math_on() {
        let mut b = Bench::new();
        b.app.settings.set(Setting::Ch2Switch, 1); // Off: the Math stream reads both lanes
        b.app.settings.set_math(1);
        let (key, scpi) = both(&mut b, &View(None, None));
        assert!(key.ch[1].on, "the key path switches CH2 on under Math");
        assert!(scpi.ch[1].on, "so does the SCPI menu write");
        assert_eq!(scpi, key);
    }

    #[test]
    fn depth_override_set() {
        let mut b = Bench::new();
        b.facts.depth_override = Some(Depth::S8K);
        let (key, scpi) = both(&mut b, &View(None, Some(Depth::S8K)));
        assert_eq!(key.depth, Depth::S8K, "the key path puts the override in the Setup");
        assert_eq!(scpi, key);
    }
}

// ---- :DECode:DATA? / :DECode:COUNt? ----

/// UART frames at `SPB` samples per bit (the decoder's 9600 baud default at `DEC_RATE`): 20 idle
/// bits, then per byte start, 8 data bits LSB first, stop and 5 idle bits; codes +-50, `n` samples
/// at `rate` Sa/s.
const SPB: usize = 8;
const DEC_RATE: u32 = 9600 * SPB as u32;

fn uart_record(bytes: &[u8], n: usize, rate: u32) -> Vec<u16> {
    let mut bits = std::vec![true; 20];
    for &b in bytes {
        bits.push(false);
        bits.extend((0..8).map(|i| b >> i & 1 == 1));
        bits.push(true);
        bits.extend([true; 5]);
    }
    (0..n)
        .map(|s| {
            // the bit of sample s = s x 9600 / rate
            let level = *bits.get((s as u64 * 9600 / u64::from(rate)) as usize).unwrap_or(&true);
            i16::from(if level { 50i8 } else { -50 }) as u16
        })
        .collect()
}

/// The job after the held runs of `key` over `rec` (the fw's run reads: Range, then decode; one
/// read after a page change).
fn decoded(
    job: &mut scope_core::decode::job::DecodeJob,
    key: scope_core::decode::job::Key,
    rec: &[u16],
) {
    while let Some(t) = job.run_take(Some(key), 0, false) {
        job.run_begin(t, 0);
        for p in rec[t.first as usize..(t.first + t.len) as usize].chunks(64) {
            job.feed(p);
        }
        job.run_end(0, 0);
    }
}

fn leak(j: scope_core::decode::job::DecodeJob) -> &'static scope_core::decode::job::DecodeJob {
    std::boxed::Box::leak(std::boxed::Box::new(j))
}

#[test]
fn decode_data_pages_the_held_list_as_export_rows() {
    use scope_core::decode::job::{DecodeJob, Key};
    use scope_core::decode::menu::{DEFAULT, DecodeItem};
    use scope_core::window::{Mode as WMode, Window};
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let win = Window::new(WMode::Pass, 0, 8000);
    let mut b = Bench::new();
    b.app.settings.set_decode(on);
    b.facts.stopped = true;
    // list off: the key holds the window and rate of its setup; this record's (9600 baud, 8 samples
    // a bit) is not one a setup gives: no shown setup = no window to compare (see paged.rs)
    b.app.acq_setup = None;

    // list off: the window's decode is page 0 (the console DECODE? list 'A' 'B'), later pages empty
    let rec = uart_record(b"AB", 8000, DEC_RATE);
    let mut j = DecodeJob::new();
    decoded(&mut j, Key::new(1, on, win, DEC_RATE), &rec);
    assert_eq!(j.entries().0.iter().map(|e| e.byte()).collect::<Vec<_>>(), b"AB");
    b.facts.decode = leak(j);
    b.facts.record_gen = 1;
    assert_eq!(b.run(":DEC:COUN?"), "2");
    let page0 = b.run(":DEC:DATA? 0");
    let rows: Vec<&str> = page0.split("\r\n").collect();
    assert_eq!(rows.len(), 3, "two rows, each CRLF ended: {page0:?}");
    assert!(rows[0].starts_with("1,") && rows[0].ends_with(",Data,41,"), "{}", rows[0]);
    assert!(rows[1].starts_with("2,") && rows[1].ends_with(",Data,42,"), "{}", rows[1]);
    assert_eq!(b.run(":DEC:DATA? 1"), "");
    b.no_error();
    b.run(":DEC:DATA? 256");
    assert_eq!(b.err(), "-222,\"Data out of range\"");
    // RUN (or a pending Run) = -221; the decode off = -221
    b.facts.stopped = false;
    b.run(":DEC:DATA? 0");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.run(":DEC:COUN?");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.facts.stopped = true;
    b.app.settings.set_decode(DEFAULT);
    b.run(":DEC:DATA? 0");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    b.app.settings.set_decode(on);
    b.run(":DEC:DATA? 0;:DEC:DATA 1");
    assert_eq!(
        b.err(),
        "-113,\"Undefined header\"",
        "no setter, no `#` block: DATA takes no set form"
    );

    b.app.acq_setup = Some(Setup::default());
    // list on: 70 frames = pages of 64 and 6; another page: -230 + the table moves, then it answers
    let bytes: Vec<u8> = (0..70u8).map(|k| 0x20 + k).collect();
    let rec = uart_record(&bytes, 32768, DEC_RATE);
    let key = Key::new(2, on, win, DEC_RATE).listing(scope_core::acq::Depth::K32);
    b.app.settings.set_decode_list(true);
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    b.facts.decode = leak(j);
    b.facts.record_gen = 2;
    assert_eq!(b.run(":DEC:COUN?"), "70");
    let page0 = b.run(":DEC:DATA? 0");
    assert_eq!(page0.matches("\r\n").count(), 64);
    assert!(
        page0.len() < 4080,
        "a page reply (with the final LF) fits one 4080 B tx buffer: {}",
        page0.len() + 1
    );
    assert!(page0.starts_with("1,") && page0.contains("\r\n64,"), "{}", &page0[..60]);
    assert_eq!(b.table_page, None);
    // the fw's deadline passes before the job holds the page (no fake job): -230, the table moved
    b.run(":DEC:DATA? 1");
    assert_eq!(b.err(), "-230,\"Data corrupt or stale\"");
    assert_eq!(b.table_page.take(), Some(1));
    // page 1 answers first time: the query suspends, the table moves, the job re-decodes, resumes
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    assert!(j.set_page(1));
    decoded(&mut j, key, &rec);
    b.fake_decode = Some(leak(j));
    let before = b.suspensions;
    let page1 = b.run(":DEC:DATA? 1");
    assert_eq!(b.suspensions, before + 1, "one suspension, one resume");
    assert_eq!(b.table_page.take(), Some(1));
    b.no_error();
    assert_eq!(page1.matches("\r\n").count(), 6);
    assert!(
        page1.starts_with("65,") && page1.contains(",Data,61,") && page1.contains("\r\n70,"),
        "{page1}"
    );
    assert_eq!(b.run(":DEC:COUN?"), "70");
    // page 0 while page 1 is held likewise: the table moves back, the first ask answers rows 1..64
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    b.fake_decode = Some(leak(j));
    let page0 = b.run(":DEC:DATA? 0");
    assert_eq!(page0.matches("\r\n").count(), 64);
    assert!(page0.starts_with("1,") && page0.contains("\r\n64,"), "{}", &page0[..60]);
    assert_eq!(b.table_page, Some(0));
    b.no_error();
}

/// The reply of `msg` through a reply buffer of `cap` bytes, as the fw sends it: the chunks that
/// leave while the query is suspended (fw usb_resume_read), joined, and how many leave.
fn stream_page(b: &mut Bench, msg: &str, cap: usize) -> (String, u32) {
    let mut out = Sink::with_cap(cap);
    let mut parts = b.exec(msg, &mut out);
    let chunks = parts.len() as u32;
    parts.push(out.0);
    (String::from_utf8(parts.concat()).unwrap(), chunks)
}

/// A new message never meets the wait of a dropped one: a CHn? suspends for its record only, and a
/// `:DECode:DATA?` asks for its page from the start.
#[test]
fn a_dropped_decode_wait_does_not_reach_the_next_message() {
    let old = Suspended::Waiting { need: Need::Page { page: 3, list: true }, since_ms: 0 };
    let on = scope_core::decode::menu::DecodeItem::Decode.put(scope_core::decode::menu::DEFAULT, 1);
    let new = Suspended::Asked(Need::Page { page: 1, list: false });
    let record = Suspended::Asked(Need::Record { ch: scope_core::channel::ChannelId::Ch2 });
    for (msg, wait) in [(":DATa:WAVe:SCReen:CH2?", record), (":DEC:DATA? 1", new)] {
        let mut b = Bench::new();
        b.app.settings.set_decode(on);
        b.facts.stopped = true;
        b.facts.screen_available = true;
        b.i.suspended = old;
        let mut remote = Remote::new(&mut b.i, &b.app, &b.facts);
        let run =
            b.engine.execute(Transport::Usbtmc, &mut remote, msg.as_bytes(), &mut Sink::new());
        assert_eq!(run, Ok(Run::Suspended), "{msg}");
        assert_eq!(b.i.suspended, wait, "{msg}");
    }
}

/// `:DECode:DATA?` of a 261-frame UART record at 50 ms/div 32K (GEN BITS0, bytes 55 A7 3C E1, 9600
/// 8N1; 32768 samples at 50 kSa/s = 655 ms) through the fw's 1024 B reply buffer (fw tmc
/// OUTPUT_SIZE, console TxQueue): a full 64-row page (~1.9 KB) answered -400 with an empty reply.
/// Every page 0..4 now arrives whole in chunks of <= 1024 B (the partial reply leaves while the
/// query is suspended, `Need::Room`), each page <= 4080 B.
#[test]
fn decode_data_pages_stream_through_the_1024_byte_reply_buffer() {
    use scope_core::decode::job::{DecodeJob, Key};
    use scope_core::decode::menu::{DEFAULT, DecodeItem};
    use scope_core::window::{Mode as WMode, Window};
    const RATE: u32 = 50_000;
    const CAP: usize = 1024;
    let bytes: Vec<u8> = (0..261).map(|k| [0x55, 0xA7, 0x3C, 0xE1][k % 4]).collect();
    let rec = uart_record(&bytes, 32768, RATE);
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let win = Window::new(WMode::Pass, 0, 8000);
    let key = Key::new(3, on, win, RATE).listing(scope_core::acq::Depth::K32);
    let mut b = Bench::new();
    b.app.settings.set_decode(on);
    b.app.settings.set_decode_list(true);
    b.facts.stopped = true;
    let mut j = DecodeJob::new();
    decoded(&mut j, key, &rec);
    b.facts.decode = leak(j);
    b.facts.record_gen = 3;
    assert_eq!(b.run(":DEC:COUN?"), "261");
    let mut rows_seen = 0;
    for page in 0..=4u8 {
        if page > 0 {
            // the table moves to the page: the query suspends once (`Need::Page`), the job holds
            // the page, it resumes
            let mut j = DecodeJob::new();
            decoded(&mut j, key, &rec);
            assert!(j.set_page(page));
            decoded(&mut j, key, &rec);
            b.fake_decode = Some(leak(j));
        }
        let msg = format!(":DEC:DATA? {page}");
        let (reply, chunks) = stream_page(&mut b, &msg, CAP);
        b.no_error();
        let want = if page < 4 { 64 } else { 261 - 4 * 64 };
        assert_eq!(reply.matches("\r\n").count(), want, "page {page}: {reply:?}");
        assert!(reply.ends_with("\r\n\n"), "page {page}: one final LF");
        assert!(reply.len() <= 4080, "page {page}: {} B", reply.len());
        if page < 4 {
            assert!(chunks >= 1, "page {page}: a 64-row page does not fit one {CAP} B buffer");
        }
        for (k, row) in reply.trim_end_matches('\n').split_terminator("\r\n").enumerate() {
            let n = page as usize * 64 + k;
            let f: Vec<&str> = row.split(',').collect();
            assert_eq!(f.len(), 5, "{row}");
            assert_eq!(
                f[0],
                format!("{}", n + 1),
                "page {page} row {k}: rows in order, none lost or repeated"
            );
            assert_eq!(f[3], format!("{:02X}", bytes[n]), "{row}");
            rows_seen += 1;
        }
    }
    assert_eq!(rows_seen, 261);
    assert_eq!(b.i.suspended, Suspended::Idle);
    // every buffer size from the longest row + 1 B (room for the final LF) to that + 64 B streams
    // each page whole: the joined chunks equal the reply of an unbounded buffer
    let held = |b: &mut Bench, page: u8| {
        let mut j = DecodeJob::new();
        decoded(&mut j, key, &rec);
        if page > 0 {
            assert!(j.set_page(page));
            decoded(&mut j, key, &rec);
        }
        b.facts.decode = leak(j);
    };
    let mut pages = Vec::new();
    for page in 0..=4u8 {
        held(&mut b, page);
        pages.push(stream_page(&mut b, &format!(":DEC:DATA? {page}"), usize::MAX).0);
    }
    let longest = pages
        .iter()
        .flat_map(|p| p.trim_end_matches('\n').split_terminator("\r\n"))
        .map(|r| r.len() + 2)
        .max()
        .unwrap();
    for cap in longest + 1..=longest + 64 {
        for (page, want) in pages.iter().enumerate() {
            held(&mut b, page as u8);
            let (got, chunks) = stream_page(&mut b, &format!(":DEC:DATA? {page}"), cap);
            assert_eq!(&got, want, "page {page} in {cap} B");
            // a page of 64 rows (about 1.9 KB) takes many drains at about 30 B of buffer
            assert!(page == 4 || chunks >= 2, "page {page} in {cap} B: {chunks} drains");
        }
    }
    b.no_error();
}

/// DC has no amplitude, High or Low: a script that sets one gets an error, not an output that
/// silently stays at the old level.
#[test]
fn a_level_dc_does_not_have_is_a_settings_conflict() {
    let mut b = Bench::new();
    b.run(":FUNCtion DC");
    b.run(":FUNCtion:OFFSet 1");
    b.no_error();
    let before = *b.app.gen;
    b.take_changes();
    for set in [":FUNCtion:AMPLitude 2", ":FUNCtion:HIGHt 2", ":FUNCtion:LOW -2"] {
        b.run(set);
        assert_eq!(b.run(":SYSTem:ERRor?"), "-221,\"Settings conflict\"", "{set}");
        assert_eq!(*b.app.gen, before, "{set}");
        assert_eq!(b.take_changes(), 0, "{set}: nothing staged");
    }
}

/// The saved generator form restores the shape set over `:FUNCtion` after a serial test frame left
/// its Type (`:FUNCtion UART`, then `SINe`): a non-Arb shape never plays the Type, so the stale
/// file / bits Type must not drop the shape at restore.
#[test]
fn gen_saved_shape_after_bits_type() {
    use scope_core::gen::Shape;
    let mut b = Bench::new();
    b.run(":FUNCtion UART;:FUNCtion SINe");
    assert!(
        b.app.gen.get(Field::Type) >= i64::from(scope_core::gen_settings::FILE_FIRST),
        "the bits Type stays under the Sine"
    );
    b.run(":FUNCtion SQUare;:FUNCtion:FREQuency 12345;:FUNCtion:AMPLitude 1.5");
    b.no_error();
    let saved = b.app.gen.saved_bytes();
    let mut boot = App::new(Setup::default(), ui::menu::UserSettings::new());
    assert!(boot.restore_gen(&saved, None));
    let g = boot.gen_settings();
    assert_eq!(
        (g.kind, g.gen().shape, g.f_uhz()),
        (Kind::Square, Shape::Square { duty: 500 }, 12_345_000_000)
    );
    assert_eq!(g.saved_bytes()[2..], saved[2..], "frequency, levels, load as saved");
}

// ---- :DECode:TYPE / :BAUD / :INPut ----

/// TYPE UART; BAUD 115200; INPut CH2 in one message set the options word the menu edits
/// (`DecodeItem::put` on the App's word), and the three queries read it back, in the message itself
/// (the staged word) and after it (the App's).
#[test]
fn decode_set_type_baud_input_roundtrip() {
    use scope_core::decode::menu::{self as dm, DecodeItem};
    let mut b = Bench::new();
    assert_eq!(b.run(":DEC:TYPE?;BAUD?;INP?"), "OFF;9600;CH1");
    assert_eq!(b.run(":DEC:TYPE UART;BAUD 115200;INP CH2;TYPE?;BAUD?;INP?"), "UART;115200;CH2");
    b.no_error();
    assert_eq!(b.take_changes(), change::DECODE);
    // the word the menu's three fields produce, from the same default
    let menu =
        DecodeItem::Input.put(DecodeItem::Baud.put(DecodeItem::Decode.put(dm::DEFAULT, 1), 7), 1);
    assert_eq!(b.app.settings.decode(), menu);
    assert_eq!(
        (DecodeItem::Decode.get(menu), DecodeItem::Baud.get(menu), DecodeItem::Input.get(menu)),
        (1, 7, 1)
    );
    assert!(menu.on && menu.input_ch2 && dm::baud(menu) == 115_200);
    // later messages read the App's word; a protocol and the rate of its own list
    assert_eq!(b.run(":DEC:TYPE?;BAUD?;INP?"), "UART;115200;CH2");
    assert_eq!(b.run(":DEC:INP CH1"), "");
    assert_eq!(b.run(":DEC:INP?"), "CH1");
    assert_eq!(b.run(":DEC:TYPE CAN"), "");
    assert_eq!(b.run(":DEC:BAUD 500000;BAUD?;:DEC:TYPE?"), "500000;CAN");
    assert_eq!(dm::can_bit_rate(b.app.settings.decode()), 500_000);
    assert_eq!(b.run(":DEC:TYPE MODBUS;TYPE?"), "MODBus");
    assert_eq!(b.run(":DEC:TYPE OFF;TYPE?"), "OFF");
    assert!(!b.app.settings.decode().on);
    b.no_error();
}

/// A rate outside the protocol's list = -222 (data out of range), the word unchanged; a protocol
/// without a rate list too.
#[test]
fn decode_set_baud_out_of_list() {
    let mut b = Bench::new();
    b.run(":DEC:TYPE UART;BAUD 19200");
    b.no_error();
    let word = b.app.settings.decode();
    b.run(":DEC:BAUD 1234");
    assert!(b.err().starts_with("-222,"));
    // a CAN rate, not a UART one (UART lists 1000000 since the 16-rate list)
    b.run(":DEC:BAUD 125000");
    assert!(b.err().starts_with("-222,"));
    assert_eq!(b.app.settings.decode(), word);
    assert_eq!(b.run(":DEC:BAUD?"), "19200");
    b.run(":DEC:TYPE I2C;BAUD 9600");
    assert!(b.err().starts_with("-222,"));
    assert_eq!(b.run(":DEC:BAUD?"), "0");
    b.run(":DEC:TYPE FOO");
    assert!(b.err().starts_with("-224,"));
}

/// LIN offers the first 8 rates of `BAUDS`: 230400 (a UART / Modbus entry) is -222 with the word
/// unchanged (`DecodeItem::put` would clamp it to 115200 silently); UART and Modbus take the whole
/// 16-rate list (921600 reads back).
#[test]
fn decode_set_baud_lin_list_and_uart_high_rates() {
    let mut b = Bench::new();
    b.run(":DEC:TYPE LIN;BAUD 19200");
    b.no_error();
    let word = b.app.settings.decode();
    assert_eq!(b.run(":DEC:BAUD?"), "19200");
    b.run(":DEC:BAUD 230400");
    assert!(b.err().starts_with("-222,"));
    assert_eq!(b.app.settings.decode(), word);
    assert_eq!(b.run(":DEC:BAUD?"), "19200");
    assert_eq!(b.run(":DEC:BAUD 115200;BAUD?"), "115200");
    b.no_error();
    assert_eq!(b.run(":DEC:TYPE UART;BAUD 921600;BAUD?"), "921600");
    b.no_error();
    assert_eq!(b.run(":DEC:BAUD?"), "921600");
    assert_eq!(b.run(":DEC:TYPE MODBUS;BAUD?"), "921600");
    assert_eq!(b.run(":DEC:BAUD 230400;BAUD?"), "230400");
    b.no_error();
}

/// A setter sending the value the options word already has stages no `Op::Decode` (no change flag,
/// no `Command::SetDecode`: a polling script must not apply / save again); a changed value does.
#[test]
fn decode_set_same_value_stages_nothing() {
    let mut b = Bench::new();
    b.run(":DEC:TYPE UART;BAUD 19200;INP CH2");
    b.no_error();
    assert_eq!(b.take_changes(), change::DECODE);
    let word = b.app.settings.decode();
    assert_eq!(b.run(":DEC:TYPE UART;BAUD 19200;INP CH2;TYPE?;BAUD?;INP?"), "UART;19200;CH2");
    b.no_error();
    assert_eq!(b.take_changes(), 0);
    assert_eq!(b.app.settings.decode(), word);
    // inside one message too: a value staged by an earlier setter, set again
    assert_eq!(b.run(":DEC:BAUD 38400;BAUD 38400"), "");
    assert_eq!(b.take_changes(), change::DECODE);
    assert_eq!(b.run(":DEC:BAUD 38400"), "");
    assert_eq!(b.take_changes(), 0);
}

/// With a current probe the unit of `CHn:SCALe` and `TRIGger:EDGe:LEVel` is A: "1A" is one ampere,
/// "500MA" half an ampere (not atto / mega), and a V suffix is refused there; a voltage probe keeps
/// V.
#[test]
fn current_probe_takes_ampere_suffix() {
    let mut b = Bench::new();
    b.set_menu(Setting::Ch1Probe, 0);
    b.run(":CH1:PROB:UNIT A;:CH1:SCAL 1A");
    assert_eq!(b.run(":CH1:SCAL?"), "1e+00", "1000MVA = 1 V per A: 1 A/div is the 1 V/div range");
    assert_eq!(b.app.user.ch[0].range, 10);
    b.run(":CH1:SCAL 500MA");
    assert_eq!(b.run(":CH1:SCAL?"), "5e-01");
    b.run(":CH1:SCAL 2");
    assert_eq!(b.run(":CH1:SCAL?"), "2e+00", "no suffix stays the unit of the probe");
    b.no_error();
    b.run(":CH1:SCAL 1V");
    assert!(b.err().starts_with("-131,"), "V on a current probe");
    // level: 1 A at 1 A/div = 25 px
    b.run(":CH1:SCAL 1;:TRIG:EDGE:SOUR CH1;:TRIG:EDGE:LEV 1A");
    assert_eq!(b.run(":TRIG:EDGE:LEV?"), "1.00A");
    b.no_error();
    b.run(":CH1:PROB:UNIT V;:CH1:SCAL 1V");
    b.no_error();
}

/// A query behind `SEGMents:INDex k` in the same message sees the pending index: `INDex?` answers
/// k, `TIME?` is -221 (the time of the new segment is not known before the fw applied the set).
#[test]
fn segments_index_query_sees_the_pending_set() {
    let mut b = Bench::new();
    b.facts.stopped = true;
    b.facts.seg = SegFacts { count: 4, index: 1, time_clocks: 125_000_001 };
    assert_eq!(b.run(":ACQ:SEGM:IND 3;IND?"), "3");
    b.no_error();
    assert_eq!(b.run(":ACQ:SEGM:IND 2;:ACQ:SEGM:IND 0;:ACQ:SEGM:IND?"), "0", "the last set wins");
    b.run(":ACQ:SEGM:IND 3;TIME?");
    assert_eq!(b.err(), "-221,\"Settings conflict\"");
    // the next message sees the applied state again
    assert_eq!(b.run(":ACQ:SEGM:IND?"), "1");
    assert_eq!(b.run(":ACQ:SEGM:TIME?"), "1.000000008e+00");
    b.no_error();
}

/// `*RST` returns the Measure > Decode options (type, input, baud ..) to their defaults, though
/// they live outside the menu values, and drops a pending decode page request.
#[test]
fn reset_restores_decode_options() {
    let mut b = Bench::new();
    b.run(":DEC:TYPE UART;BAUD 19200;INP CH2");
    b.no_error();
    b.take_changes();
    b.i.suspended = Suspended::Asked(Need::Room { row: 5 });
    b.run("*RST");
    // before the query: a fresh message may end Idle itself
    assert_eq!(b.i.suspended, Suspended::Idle);
    assert_eq!(b.app.settings.decode(), scope_core::decode::menu::DEFAULT);
    assert_eq!(b.run(":DEC:TYPE?;BAUD?;INP?"), "OFF;9600;CH1");
    // already default: a *RST stages no decode op
    b.take_changes();
    b.run("*RST");
    assert_eq!(b.take_changes() & change::DECODE, 0);
    b.no_error();
}

/// The link takes the queued chip keys and is done with them (fw pass/dmm.rs).
fn link_sends(b: &mut Bench) {
    assert!(b.i.dmm.next_plan(false).is_some());
    assert!(b.i.dmm.next_plan(false).is_none());
}

/// REL and AUTO-off are key presses the chip shows some frames later: a set repeated before a frame
/// shows the first presses nothing more, and the query answers the asked state; a frame that shows
/// it, a refusing chip (frames pass without the flag) and a new DMM start end the ask.
#[test]
fn dmm_rel_and_auto_off_keep_the_asked_state_until_a_frame_shows_it() {
    use dmm::{ChipKey, Func, Input, Unit};
    let mut b = dmm_bench(reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, false));
    b.run(":DMM:REL ON;REL ON");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[ChipKey::Rel.step()], "one press");
    assert_eq!(b.run(":DMM:REL?"), "ON", "asked, no frame yet");
    link_sends(&mut b);
    b.run(":DMM:REL ON"); // a later message, still no frame
    assert!(b.i.dmm.queued().is_none(), "no second press");
    b.no_error();
    // the frame shows REL: the flag is the state again; OFF presses once
    let mut last = b.i.dmm.last().unwrap();
    last.rel = true;
    b.i.dmm.set_last(Some(last));
    b.i.dmm.set_frames(b.i.dmm.frames() + 1);
    assert_eq!(b.run(":DMM:REL?"), "ON");
    b.run(":DMM:REL OFF;REL OFF;REL?");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[ChipKey::Rel.step()]);
    link_sends(&mut b);
    // the chip refused: frames pass with the old flag, the ask expires and the next set presses
    // again
    for _ in 0..dmm::SET_END_FRAMES {
        b.i.dmm.set_frames(b.i.dmm.frames() + 1);
    }
    assert_eq!(b.run(":DMM:REL?"), "ON");
    b.run(":DMM:REL OFF");
    assert!(b.i.dmm.queued().is_some());
    link_sends(&mut b);

    // AUTo OFF steps the range once; the second OFF waits for the frame
    let mut b = dmm_bench(reading(Func::Dcv, Input::V, 1, Unit::V, 1234, 3, true));
    b.run(":DMM:AUTo OFF;AUTo OFF;AUTo?");
    assert_eq!(b.i.dmm.queued().unwrap().steps(), &[ChipKey::Range.step()]);
    assert_eq!(b.run(":DMM:AUTo?"), "OFF");
    link_sends(&mut b);
    b.run(":DMM:AUTo OFF");
    assert!(b.i.dmm.queued().is_none());
    let manual = dmm::Reading { auto: false, ..b.i.dmm.last().unwrap() };
    b.i.dmm.set_last(Some(manual));
    b.i.dmm.set_frames(b.i.dmm.frames() + 1);
    b.run(":DMM:AUTo ON");
    assert_eq!(b.i.dmm.queued().unwrap().steps()[0], ChipKey::Auto.step());
    assert_eq!(b.run(":DMM:AUTo?"), "ON");
    b.no_error();
}

/// `:DMM:RANGe?` answers ASCII for every function, a word `RANGe` takes back: the ohm sign reads
/// OHM, the manual ranges asked reach the same range index; diode and continuity (no range) answer
/// -221, a frame without a function -241. Capacitance has names to read only (its chip range is
/// always auto).
#[test]
fn dmm_range_query_is_ascii_and_round_trips() {
    use dmm::{Func, Input, Unit};
    // (function, input, frame code) of each range-bearing function; the A input is one range (10A),
    // the mA input one
    let funcs = [
        (Func::Dcv, Input::V, 2u8, 5u8),
        (Func::Acv, Input::V, 2, 5),
        (Func::Ohm, Input::Res, 2, 7),
        (Func::Cap, Input::Cap, 2, 8),
        (Func::Dca, Input::MilliA, 1, 1),
        (Func::Aca, Input::A, 5, 1),
    ];
    for (func, input, code, ranges) in funcs {
        for range in 0..ranges {
            let mut r = reading(func, input, range, Unit::V, 1234, 3, false);
            r.code = code;
            let mut b = dmm_bench(r);
            let word = b.run(":DMM:RANG?");
            b.no_error();
            assert!(!word.is_empty() && word.is_ascii(), "{func:?} {range}: {word:?}");
            if func == Func::Cap {
                continue;
            }
            b.run(&format!(":DMM:RANG {word}"));
            b.no_error();
            // the low volt and current words (200mV, 200mA, 10A) switch the input and queue no
            // goal; every other word does
            let no_goal = matches!(func, Func::Dca | Func::Aca)
                || (matches!(func, Func::Dcv | Func::Acv) && range == 0);
            match b.i.dmm.range_goal() {
                None => assert!(no_goal, "{func:?} {range} {word}: no goal"),
                Some(g) => {
                    assert!(!no_goal, "{func:?} {range} {word}: goal {g:?}");
                    assert_eq!(g.index, r.range_index(), "{word}");
                }
            }
        }
    }
    assert_eq!(
        dmm_bench(reading(Func::Ohm, Input::Res, 1, Unit::KOhm, 1, 3, false)).run(":DMM:RANG?"),
        "2kOHM"
    );
    for func in [Func::Diode, Func::Cont] {
        let mut b = dmm_bench(reading(func, Input::Res, 0, Unit::V, 1, 3, false));
        assert_eq!(b.run(":DMM:RANG?"), "");
        assert_eq!(b.err(), "-221,\"Settings conflict\"", "{func:?}");
    }
    let mut none = reading(Func::Dcv, Input::V, 0, Unit::None, 0, 0, false);
    none.func = None;
    let mut b = dmm_bench(none);
    assert_eq!(b.run(":DMM:RANG?"), "");
    assert!(b.err().starts_with("-241"));
}

/// `:DMM:RANGe?` writes the micro sign of the screen as an ASCII `u`.
#[test]
fn dmm_range_query_of_a_capacitance_says_uf() {
    use dmm::{Func, Input, Unit};
    let words = [3, 4, 5].map(|range| {
        let mut r = reading(Func::Cap, Input::Cap, range, Unit::MicroF, 1234, 3, true);
        r.code = 8;
        dmm_bench(r).run(":DMM:RANG?")
    });
    assert_eq!(words, ["2uF", "20uF", "200uF"]);
}

/// A unit that is not the channel's is refused: `1A` on a voltage probe is no atto.
#[test]
fn channel_scale_refuses_the_other_probe_unit() {
    let mut b = Bench::new();
    b.set_menu(Setting::Ch1Probe, 0);
    b.run(":CH1:SCAL 500mV");
    b.no_error();
    let range = b.app.user.ch[0].range;
    for bad in [":CH1:SCAL 1A", ":CH1:SCAL 1mA"] {
        b.run(bad);
        assert_eq!(b.err(), "-131,\"Invalid suffix\"", "{bad}");
    }
    assert_eq!(b.app.user.ch[0].range, range);
    b.run(":CH1:PROB 10MVA;:CH1:SCAL 100mA");
    b.no_error();
}

/// `:TRIGger:EDGe:LEVel?` names the unit of the trigger source's probe.
#[test]
fn trigger_level_unit_follows_the_source_probe() {
    let mut b = Bench::new();
    b.run(":CH2:PROB:UNIT A;:TRIG:EDG:SOUR CH2");
    b.no_error();
    let level = b.run(":TRIG:EDG:LEV?");
    assert!(level.ends_with('A'), "{level}");
    b.run(":TRIG:EDG:SOUR CH1");
    let level = b.run(":TRIG:EDG:LEV?");
    assert!(level.ends_with('V'), "{level}");
}

/// Every word of every `:FFT` option reads back; the Source MATH only while Math is on.
#[test]
fn fft_words_read_back() {
    let mut b = Bench::new();
    assert_eq!(b.run(":FFT:SOUR MATH;:FFT:SOUR?"), "CH1");
    assert!(b.err().starts_with("-221,"));
    let fft = crate::scpi_tree::TREE.iter().find(|n| n.keyword == "FFT").expect("the FFT node");
    let mut seen = 0;
    for n in fft.item.children() {
        let crate::scpi_tree::TreeItem::Fft(item, vocab) = n.item else { continue };
        seen += 1;
        assert_eq!(vocab.split(' ').count(), usize::from(item.options()), "{}", n.keyword);
        for word in vocab.split(' ') {
            b.app.settings.set_math(1);
            b.run(&format!(":FFT:{} {word}", n.keyword));
            assert_eq!(b.run(&format!(":FFT:{}?", n.keyword)), word, "{}", n.keyword);
            b.no_error();
        }
    }
    assert_eq!(seen, 6);
}

/// `:FFT:PEAK?` gives the rows of the peak table on the screen, and no number of an old or a
/// missing spectrum.
#[test]
fn fft_peak_query_gives_the_peak_table() {
    use scope_core::fft::{self, Fft, Mode, Peak, Source, Unit};
    use scope_core::fft_view::Trace;
    const NO_PEAK: &str = "9.91e37,9.91e37";
    let mut b = Bench::new();
    assert_eq!(b.run(":FFT:PEAK?"), "");
    assert!(b.err().starts_with("-221,"));
    b.facts.fft = Fft { on: true, source: Source::Ch2, ..Fft::DEFAULT };
    let shown = b.app.acq_setup.expect("an acquisition");
    let shown_ref = &*std::boxed::Box::leak(std::boxed::Box::new(shown));
    b.facts.fft_drawn = Some((b.facts.fft, shown_ref));
    assert_eq!(b.run(":FFT:PEAK?"), NO_PEAK, "no finished run");

    let mut cols = [100i16; scope_core::fft_mcu::COLUMNS];
    (cols[100], cols[200]) = (1700, 1500);
    let mut trace = Trace::new();
    trace.update(&cols, Mode::Normal, 0, Peak { bin: 2731, code: -92, fine: 0 });
    b.facts.fft_traces = std::boxed::Box::leak(std::boxed::Box::new([trace, Trace::new()]));
    let offset = fft::level_offset_tenths(
        shown.ch[1].range,
        b.app.settings.probe(scope_core::channel::ChannelId::Ch2).factor(),
    );
    for (unit, offset) in [(Unit::Db, 0), (Unit::DbV, offset)] {
        b.facts.fft.unit = unit;
        b.facts.fft_drawn = Some((b.facts.fft, shown_ref));
        let (view, rate) = (b.facts.fft, shown.acq().derive().rate_milli_sps());
        let table = scope_core::fft_peaks::build(&b.facts.fft_traces[0], &view, rate);
        let reply = b.run(":FFT:PEAK?");
        std::println!("{unit:?} {reply}");
        let got: Vec<f64> = reply.split(',').map(|v| v.parse().expect("a number")).collect();
        assert_eq!(got.len(), 4, "two peaks: {reply}");
        for (n, pair) in got.chunks(2).enumerate() {
            let row = table.row(n).expect("a row");
            let hz = row.milli_hz as f64 / 1e3;
            assert!((pair[0] - hz).abs() <= hz * 1e-6, "row {n}: {reply}");
            assert_eq!(pair[1], f64::from(row.tenth_db + offset) / 10.0, "row {n}: {reply}");
        }
    }
    assert_eq!(b.run(":FFT:WIND FLAT;:FFT:PEAK?"), NO_PEAK, "the spectrum of the old window");
    b.no_error();
}
