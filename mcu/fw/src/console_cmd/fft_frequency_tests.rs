//! One tone, every place that shows or sends its frequency: records of the tone go through the
//! passes of the fw (`Harness`), each reader is the fw's own. A reader that places the spectrum by
//! another rule names the user another frequency than the axis he reads it against.
use super::capture_list::Capture;
use super::host_harness::{Harness, drive_with};
use super::save_cut_tests::file;
use app::command::Command;
use scope_core::channel::ChannelId;
use scope_core::fft_mcu::COLUMNS;
use scope_core::refwave::Info;
use scope_core::spans::EMPTY;
use scope_core::user::Setting;
use std::{string::String, vec::Vec};
use ui::menu::Act;

/// The FFT view of the test: CH1, Hann, no marker (its tick would hide the column it stands in).
fn view_line(zoom: u8, start: u16) -> String {
    std::format!("FFT 1 HANN 1 4 {zoom} {start} N 0 0 0 950 7706")
}

/// Points of its spectrum (size code 4).
const POINTS: f64 = 16384.0;

/// A sample rate with the spectrum on, and the settings that give it.
struct Rate {
    hz: f64,
    time_base: &'static str,
    /// The spectrum is of a 32K record that RUN/STOP holds; else of the running records, which the
    /// view makes 16K long.
    held: bool,
}

/// The scope with records of `tone_hz` coming in at `rate`.
struct Bench {
    h: Harness,
    tone_hz: f64,
    /// Peak of the tone per channel in codes; past the i8 span the record is cut there.
    peaks: [f64; 2],
    held: bool,
}

impl Bench {
    fn new(rate: &Rate, tone_hz: f64) -> Bench {
        let mut h = Harness::boot_changed(drive_with(&[]), None, fpgamap::regs::MAP_REV_V3, |hw| {
            hw.fpga.ungated().2 = Some(Capture::by_hand());
        });
        h.adc_up(); // a link board acquires nothing before
        h.line(":ACQuire:DEPMem 32K");
        h.line(&std::format!(":HORizontal:SCALe {}", rate.time_base));
        h.passes(30);
        let mut b = Bench { h, tone_hz, peaks: [40.0; 2], held: false };
        b.records();
        if rate.held {
            b.h.line("KEY RUNSTOP");
            b.held = true;
        }
        b
    }

    fn rate_hz(&self) -> f64 {
        let setup = self.h.s.acq.app.acq_setup().expect("set up");
        setup.acq().derive().rate_milli_sps() as f64 / 1000.0
    }

    /// Records until the spectrum on the screen is one of the present view.
    fn records(&mut self) {
        if self.held {
            return self.h.passes(200);
        }
        for _ in 0..4 {
            self.record();
            self.h.passes(60);
        }
    }

    /// One more record comes in.
    fn record(&mut self) {
        let (tone_hz, peaks) = (self.tone_hz, self.peaks);
        let fpga = self.h.s.hw.fpga.ungated();
        fpga.2.as_mut().unwrap().finish(&fpga.0, |t| {
            let sine = (core::f64::consts::TAU * tone_hz * t).sin();
            peaks.map(|peak| (peak * sine).round() as i8)
        });
    }

    /// A spectrum the label, SCPI and FFT.CSV read is of a cut tone (columns of the tone and of
    /// its third harmonic, which is then less than 30 dB below it), and the notice over it.
    fn cut_and_notice(&self, tone: usize, third: usize) -> (bool, Option<ui::fft_label::Notice>) {
        let (acq, ui) = (&*self.h.s.acq, &*self.h.s.ui);
        let live = acq.app.acq_setup().expect("set up");
        let (_, fft) = crate::pass::screen::fft_shown(acq, &live, &ui.cursors);
        // 30 dB in 1/64 octave of power
        let cut = |t: &scope_core::fft_view::Trace| t.code(tone) - t.code(third) < 640;
        let mut drawn = acq.take_run.fft_traces().iter().filter(|t| t.peak().is_some());
        (drawn.any(cut), fft.notice)
    }

    /// The text of body line `i` of the FFT label: the peak line or row `i` of the peak table.
    fn label_line(&self, i: usize) -> String {
        let (acq, ui) = (&*self.h.s.acq, &*self.h.s.ui);
        let live = acq.app.acq_setup().expect("set up");
        let (shown, fft) = crate::pass::screen::fft_shown(acq, &live, &ui.cursors);
        let probe = ChannelId::each(|c| acq.app.settings().probe(c));
        let inputs = ui::screen::LabelInputs::new(shown, probe, &fft).expect("a view");
        let mut text = String::new();
        ui::screen::fft_label_of(&inputs).expect("on").body_line(i, &mut text).unwrap();
        text
    }

    /// The first column of the highest span drawn.
    fn drawn(&self) -> usize {
        let spans = &self.h.s.acq.take_run.shown_trace(ChannelId::Ch2)[..COLUMNS];
        let top = spans.iter().map(|s| s.top).max().unwrap();
        spans.iter().position(|s| *s != EMPTY && s.top == top).unwrap()
    }

    fn set(&mut self, setting: Setting, value: u8) {
        let acq = &mut *self.h.s.acq;
        let mut v = acq.app.settings().values();
        v[setting as usize] = value;
        let (app, mut ports) = acq.app_view(&mut self.h.s.hw.fpga);
        assert!(app.apply(Command::MenuValues(&v), &mut ports).is_ok());
    }

    /// The Peaks item of the view on.
    fn peaks_on(&mut self) {
        let f = self.h.s.acq.take_run.fft_view_cfg().unwrap();
        self.view(scope_core::fft::Fft { peaks: true, ..f });
    }

    fn view(&mut self, f: scope_core::fft::Fft) {
        let (app, mut ports) = self.h.s.acq.app_view(&mut self.h.s.hw.fpga);
        app.apply_fft_view(&mut ports, &mut self.h.s.ui.menu, &f);
    }

    /// A peak of the spectrum on the screen has its tip in orange.
    fn has_tips(&self) -> bool {
        files::refs::TakeRunView::tips(&self.h.s.acq.take_run).iter().any(|tip| !tip.is_empty())
    }

    /// The Math item of the CH1 menu stepped to the option `index` (`chan_math::MATH_OPTIONS`).
    fn math(&mut self, index: u8) {
        for key in ["KEY CH1", "KEY F4"] {
            self.h.line(key);
        }
        for _ in 0..scope_core::chan_math::MATH_OPTIONS.count() {
            if self.h.s.acq.app.settings().math() == index {
                return;
            }
            self.h.line("KEY F2");
        }
        panic!("no Math option {index}");
    }

    /// Save > Reference of CH2 (the lane of the spectrum) into `slot`.
    fn save_reference(&mut self, slot: u8) {
        self.set(Setting::RefSource, 1);
        self.set(Setting::RefSlot, slot);
        self.h.s.ui.act = Some(Act::SaveReference);
        self.h.passes(100);
    }

    /// The slots the FPGA draws (bit n = R(n+1)), and the info line of `slot`.
    fn reference(&mut self, slot: usize) -> (u16, String) {
        let ref_show = self.h.s.hw.fpga.ungated().0.written().get(fpgamap::regs::addr::REF_SHOW);
        let refs = self.h.s.files.ref_io.shown();
        let mut text = scope_core::text::Text24::new();
        let info = refs.slot(slot).expect("Display On");
        ui::main_screen::ref_info_line(&mut text, slot, &info).unwrap();
        (ref_show.expect("written"), text.as_str().into())
    }

    /// The rows of an FFT.CSV exported now: frequency and level (an empty one = below the floor).
    fn csv(&mut self) -> Vec<(f64, f64)> {
        self.h.s.ui.act = Some(Act::FftExport);
        self.h.passes(200);
        let text = String::from_utf8(file("FFT.CSV").expect("exported")).unwrap();
        let rows = text.lines().skip(1).take_while(|l| !l.starts_with("Peak"));
        rows.map(|l| {
            let (hz, level) = l.trim().split_once(',').unwrap();
            (hz.parse().unwrap(), level.parse().unwrap_or(f64::MIN))
        })
        .collect()
    }
}

/// The number after `name` in a console reply.
fn field(reply: &str, name: &str) -> f64 {
    let mut words = reply.split_whitespace().skip_while(|w| *w != name);
    words.nth(1).unwrap_or_else(|| panic!("no {name} in {reply:?}")).parse().unwrap()
}

/// The first frequency in a label line, in Hz.
fn label_hz(text: &str) -> f64 {
    for (unit, factor) in [("MHz", 1e6), ("kHz", 1e3), ("Hz", 1.0)] {
        if let Some((number, _)) = text.split_once(unit) {
            let from = number.rfind(' ').map_or(0, |at| at + 1);
            return number[from..].parse::<f64>().unwrap() * factor;
        }
    }
    panic!("no frequency in {text:?}")
}

/// `tone_hz` in the view of `zoom` from bin `start` on, drawn at column `column`: every reader
/// names it within one line of the spectrum (a text also within half its last digit).
fn every_reader_names(rate: &Rate, tone_hz: f64, (zoom, start): (u8, u16), column: usize) {
    let mut b = Bench::new(rate, tone_hz);
    b.h.line(&view_line(zoom, start));
    b.set(Setting::CursorType, 4);
    b.records();
    assert_eq!(b.rate_hz(), rate.hz);
    let line_hz = rate.hz / POINTS;
    let mut wrong = Vec::new();
    let mut check = |reader: &str, hz: f64, text_hz: f64| {
        if (hz - tone_hz).abs() > line_hz + text_hz {
            wrong.push(std::format!("{reader} {hz}"));
        }
    };

    let drawn = b.drawn();
    assert!(drawn.abs_diff(column) <= 1, "drawn at {drawn}, not {column}");
    // line A on the tone, line B three columns below it
    b.h.s.ui.cursors.cols = [drawn, drawn - 3].map(|c| ui::cursor::COL_MIN + c as i32);

    let peak = b.label_line(0);
    // four digits
    let last_digit = 10f64.powf(tone_hz.log10().floor() - 3.0);
    check("peak line", label_hz(&peak), last_digit / 2.0);
    let reply = b.h.line("FFT?");
    check("FFT? peak", field(&reply, "peak_hz"), 0.0);
    check("FFT? cursor A", field(&reply, "cur_a_hz"), 0.0);
    let line_b = field(&reply, "cur_b_hz");
    let scpi = b.h.line(":FFT:PEAK?");
    check("SCPI", scpi.split(',').next().unwrap().trim().parse().unwrap(), tone_hz * 1e-6);

    let rows = b.csv();
    let strongest = (0..rows.len()).max_by(|&i, &k| rows[i].1.total_cmp(&rows[k].1)).unwrap();
    assert_eq!(strongest, drawn, "the strongest row of FFT.CSV is the drawn column");
    let column_hz = rows[1].0 - rows[0].0;
    check("FFT.CSV", rows[drawn].0, column_hz / 2.0);
    // a line steps onto a peak of the table within one column
    let off = (line_b - rows[drawn - 3].0).abs();
    assert!(off <= 1.5 * column_hz + line_hz, "cursor B {line_b}, {:?}", rows[drawn - 3]);
    // the ends the axis is numbered from
    let (from, to) = (field(&reply, "start_hz"), field(&reply, "stop_hz"));
    let by_axis = from + (to - from) * (drawn as f64 + 0.5) / rows.len() as f64;
    check("axis", by_axis, column_hz / 2.0);

    let f = b.h.s.acq.take_run.fft_view_cfg().unwrap();
    let with_table = scope_core::fft::Fft { peaks: true, ..f };
    let acq = &mut *b.h.s.acq;
    let (app, mut ports) = acq.app_view(&mut b.h.s.hw.fpga);
    app.apply_fft_view(&mut ports, &mut b.h.s.ui.menu, &with_table);
    b.records();
    check("peak table", label_hz(&b.label_line(0)), last_digit / 2.0);
    assert!(wrong.is_empty(), "{tone_hz} Hz: {wrong:?}");
}

const MSPS_1: Rate = Rate { hz: 1e6, time_base: "500us", held: false };
const MSPS_1_25: Rate = Rate { hz: 1.25e6, time_base: "2ms", held: true };

#[test]
fn every_reader_names_a_tone_in_the_whole_spectrum() {
    every_reader_names(&MSPS_1, 160e3, (0, 0), 80);
    every_reader_names(&MSPS_1_25, 160e3, (0, 0), 64);
}

/// The last view of x10: 440 to 500 kHz and 550 to 625 kHz.
#[test]
fn every_reader_names_a_tone_near_half_the_sample_rate_at_the_closest_zoom() {
    every_reader_names(&MSPS_1, 490.1e3, (3, 8191), 250);
    every_reader_names(&MSPS_1_25, 612.6e3, (3, 8191), 250);
}

/// Save > Reference of the spectrum: the slot holds the drawn columns, and nothing where the
/// spectrum has none. Else the magenta trace shows a level at frequencies that do not exist.
#[test]
fn a_saved_spectrum_has_the_columns_of_the_drawn_one() {
    let mut b = Bench::new(&MSPS_1, 160e3);
    b.h.line(&view_line(0, 0));
    b.records();
    b.save_reference(0);
    let slots = file("SYSTEM/NREF.BIN").expect("made at the start");
    let (slot, _) = slots.split_first_chunk().unwrap();
    assert!(scope_core::refwave::decode(slot).is_some(), "saved");
    let saved: Vec<u16> = scope_core::refwave::words(slot).collect();
    let spans = b.h.s.acq.take_run.shown_trace(ChannelId::Ch2);
    let drawn: Vec<u16> = spans[..COLUMNS].iter().map(|s| scope_core::refwave::word(*s)).collect();
    assert_eq!(saved, drawn);
    assert!(saved[250..].iter().all(|w| *w == scope_core::refwave::EMPTY_RECORD_WORD));
}

/// The spectrum of channel 1 with channel 2 off stands in the place of channel 2 and is saved from
/// there, with the scales of channel 1. Else the only spectrum on the screen ends in "No wave".
#[test]
fn a_spectrum_is_saved_while_only_its_source_is_on() {
    let mut b = Bench::new(&MSPS_1, 160e3);
    for line in [":CH2:DISPlay OFF", ":CH1:PROBe 10X", ":CH2:PROBe 1X", &view_line(0, 0)] {
        b.h.line(line);
    }
    b.records();
    let setup = b.h.s.acq.app.acq_setup().expect("set up");
    assert_eq!(setup.ch.map(|c| c.on), [true, false]);
    b.save_reference(0);
    let slots = file("SYSTEM/NREF.BIN").expect("made at the start");
    let saved = scope_core::refwave::decode(slots.first_chunk().unwrap());
    let header = Info { source: 0, range: setup.ch[0].range, tb: setup.tb, probe: 1 };
    assert_eq!(saved, Some(header));
    assert_eq!(b.reference(0), (0b01, String::from("R1 FFT 50.0kHz/div")));
}

/// A saved spectrum is drawn over a spectrum of its own view only: over another one its tone stands
/// at a frequency it does not have. A time trace saved before stays.
#[test]
fn a_saved_spectrum_is_drawn_only_over_its_own_view() {
    let mut b = Bench::new(&MSPS_1, 160e3);
    b.save_reference(1);
    let (_, time_trace) = b.reference(1);
    assert!(!time_trace.contains("FFT"), "{time_trace}");
    b.h.line(&view_line(0, 0));
    b.records();
    b.save_reference(0);
    let shown = |text: &str| (0b11, String::from(text));
    let hidden = (0b10, String::from("R1 hidden 50.0kHz/div"));
    assert_eq!(b.reference(0), shown("R1 FFT 50.0kHz/div"));
    let column = b.drawn();
    for (what, line) in [
        ("zoom", view_line(3, 0)),
        ("start", view_line(1, 8191)),
        ("dB per division", view_line(0, 0).replace("7706", "3853")),
        ("FFT off", String::from(":FFT:DISPlay OFF")),
    ] {
        b.h.line(&line);
        b.records();
        assert_eq!(b.reference(0), hidden, "{what}");
        b.h.line(&view_line(0, 0));
        b.records();
        assert_eq!((b.reference(0), b.drawn()), (shown("R1 FFT 50.0kHz/div"), column), "{what}");
    }
    assert_eq!(b.reference(1), (0b11, time_trace));
}

/// FFT on, FFT off, then a stopped Peak record and FFT on again: that record has no FFT, and the
/// tone of the earlier spectrum is not read at the rate of the shown record, where nobody can tell
/// it from a signal. RUN gives the next spectrum.
#[test]
fn no_reader_names_a_tone_of_an_earlier_spectrum() {
    let mut b = Bench::new(&MSPS_1, 160e3);
    b.h.line(&view_line(0, 0));
    let f = b.h.s.acq.take_run.fft_view_cfg().unwrap();
    let with_table = scope_core::fft::Fft { peaks: true, ..f };
    let (app, mut ports) = b.h.s.acq.app_view(&mut b.h.s.hw.fpga);
    app.apply_fft_view(&mut ports, &mut b.h.s.ui.menu, &with_table);
    b.records();
    b.h.s.ui.cursors.cols = [b.drawn(); 2].map(|c| ui::cursor::COL_MIN + c as i32);
    // the FFT view keeps the acquisition at Sample
    for line in [":FFT:DISPlay OFF", ":ACQuire:MODE PEAK", "KEY RUNSTOP", ":FFT:DISPlay ON"] {
        b.held |= line.contains("RUNSTOP");
        b.h.line(line);
        b.records();
    }
    b.set(Setting::CursorType, 4); // FFT off takes the cursors off the spectrum

    let mut wrong = Vec::new();
    let scpi = b.h.line(":FFT:PEAK?");
    if scpi.trim() != "9.91e37,9.91e37" {
        wrong.push(std::format!("SCPI {scpi:?}"));
    }
    let (acq, ui) = (&*b.h.s.acq, &*b.h.s.ui);
    let live = acq.app.acq_setup().expect("set up");
    let (_, fft) = crate::pass::screen::fft_shown(acq, &live, &ui.cursors);
    assert_eq!(fft.notice, Some(ui::fft_label::Notice::NoFft), "a record with an FFT");
    if let Some(peak) = fft.table.expect("Peaks On").table.row(0) {
        wrong.push(std::format!("table {peak:?}"));
    }
    let cursor = fft.cursors.expect("on the spectrum")[0];
    if cursor.level != ui::cursor::Level::Unknown {
        wrong.push(std::format!("cursor A {} mHz {:?}", cursor.milli_hz, cursor.level));
    }
    b.h.s.ui.act = Some(Act::FftExport);
    b.h.passes(200);
    if let Some(csv) = file("FFT.CSV") {
        let text = String::from_utf8(csv).unwrap();
        let peak = text.lines().skip_while(|l| !l.starts_with("Peak")).nth(1);
        wrong.push(std::format!("FFT.CSV {peak:?}"));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");

    b.h.line("KEY RUNSTOP");
    b.held = false;
    b.records();
    let next = b.h.line(":FFT:PEAK?");
    let hz: f64 = next.split(',').next().unwrap().trim().parse().unwrap();
    assert!((hz - 160e3).abs() < 1.0, "the next spectrum: {next}");
}

/// A signal past the end of its range has peaks that are not its own: no reader gives them, and the
/// label says which signal is cut. A channel the spectrum is not made of does not count. With Peaks
/// on the orange tips go too, and come back with a signal in range; the Math trace leaves none. The
/// first records in range come in while the spectrum of the cut signal is still kept: in every pass
/// the label is of the spectrum its readers have, not of the newest measurement.
#[test]
fn a_cut_signal_has_no_peaks_and_the_label_names_it() {
    const ADD: u8 = 1;
    const LPF1: u8 = 4;
    let whole = "Pk 160.0kHz";
    for (source, math, peaks, text) in [
        (1, 0, [40.0, 400.0], whole),
        (1, 0, [400.0, 40.0], "CH1 too large"),
        (4, 0, [40.0, 400.0], "CH2 too large"),
        (3, ADD, [40.0, 40.0], whole),
        (3, ADD, [100.0, 100.0], "Math too large"),
        (3, LPF1, [40.0, 400.0], whole),
    ] {
        let at = std::format!("source {source} Math {math} peaks {peaks:?}");
        let mut b = Bench::new(&MSPS_1, 160e3);
        if math != 0 {
            b.math(math);
        }
        b.peaks = peaks;
        b.h.line(&view_line(0, 0).replacen("HANN 1", &std::format!("HANN {source}"), 1));
        b.records();
        let label = b.label_line(0);
        assert!(label.starts_with(text), "{at}: {label:?}");
        let scpi = b.h.line(":FFT:PEAK?");
        assert_eq!(scpi.trim() == "9.91e37,9.91e37", text != whole, "{at}: {scpi:?}");
        b.csv();
        let csv = String::from_utf8(file("FFT.CSV").expect("exported")).unwrap();
        assert_eq!(csv.lines().any(|l| l.starts_with("Peak")), text == whole, "{at}");
        // started again without a new record: the spectrum of the cut signal is still on the screen
        for _ in 0..2 {
            b.h.line("KEY RUNSTOP");
            b.h.passes(100);
        }
        let label = b.label_line(0);
        assert!(text == whole || label.starts_with(text), "{at}: started again {label:?}");
        b.peaks_on();
        b.records();
        assert_eq!(b.has_tips(), text == whole && math == 0, "{at}: tips");
        b.peaks = [40.0; 2];
        let mut wrong = Vec::new();
        for pass in 0..240 {
            if pass % 60 == 0 {
                b.record();
            }
            b.h.passes(1);
            let (cut, notice) = b.cut_and_notice(80, 240);
            if cut != notice.is_some() {
                wrong.push((pass, cut, notice));
            }
        }
        assert!(wrong.is_empty(), "{at}: (pass, cut, notice) {wrong:?}");
        assert_eq!(b.has_tips(), math == 0, "{at}: tips in range again");
    }
}

/// The signal goes away after a record: the spectrum of that record is on the screen, though no
/// further trigger comes. Else the trace stays that of the record before, under a label that names
/// the frequency of the last one.
#[test]
fn the_spectrum_of_the_last_record_is_drawn_without_a_further_trigger() {
    for size in [3, 4] {
        let mut b = Bench::new(&MSPS_1, 160e3);
        b.h.line(":TRIGger:SWEep NORMal");
        b.h.line(&view_line(0, 0).replacen("1 4", &std::format!("1 {size}"), 1));
        b.records();
        assert!((79..=80).contains(&b.drawn()), "size {size}: the first tone");
        b.tone_hz = 320e3;
        b.record();
        b.h.passes(60);
        let scpi = b.h.line(":FFT:PEAK?");
        let hz: f64 = scpi.split(',').next().unwrap().trim().parse().unwrap();
        let csv = b.csv().into_iter().max_by(|x, y| x.1.total_cmp(&y.1)).unwrap().0;
        for (reader, hz) in [("label", label_hz(&b.label_line(0))), ("SCPI", hz), ("CSV", csv)] {
            assert!((hz - 320e3).abs() < 2e3, "size {size}: {reader} {hz}");
        }
        assert!((159..=160).contains(&b.drawn()), "size {size}: column {}", b.drawn());
    }
}

/// Level, Unit or probe changed while the run waits for a trigger: the trace is at once where the
/// next record draws it. Else the numbers at the grid lines are those of the new setting and the
/// peaks read off them are wrong, by 20 dB for the probe.
#[test]
fn a_change_of_level_unit_or_probe_moves_the_trace_without_a_further_trigger() {
    use scope_core::fft::{Fft, Source, Unit};
    type Change = fn(&mut Bench, Fft);
    let changes: [(&str, Change); 3] = [
        ("level", |b, f| b.view(Fft { ref_code: f.ref_code + 250, ..f })),
        ("Unit", |b, f| b.view(Fft { unit: Unit::Linear, ..f })),
        ("probe", |b, _| drop(b.h.line(":CH1:PROBe 1X"))),
    ];
    for (what, change) in changes {
        let mut b = Bench::new(&MSPS_1, 160e3);
        b.h.line(":TRIGger:SWEep NORMal");
        b.h.line(&view_line(0, 0));
        let f = b.h.s.acq.take_run.fft_view_cfg().unwrap();
        // two spectra in dBV: the probe of one channel moves its trace against the other one
        let f = Fft { source: Source::Both { next_ch2: false }, unit: Unit::DbV, ..f };
        b.view(f);
        b.records();
        let lanes = |b: &Bench| {
            ChannelId::BOTH.map(|ch| b.h.s.acq.take_run.shown_trace(ch)[..COLUMNS].to_vec())
        };
        let before = lanes(&b);
        change(&mut b, f);
        b.h.passes(60);
        let changed = lanes(&b);
        b.records();
        assert!(changed != before && changed == lanes(&b), "{what}");
    }
}

/// A stopped record moved by a step, and a running scope whose view is zoomed while no trigger
/// comes: the label names the peak of the picture until the next one is drawn. Else it reads
/// `Pk ---` beside a spectrum with a peak, without a trigger for good.
#[test]
fn the_label_keeps_the_peak_as_long_as_the_picture() {
    let zoomed = view_line(1, 0);
    for (rate, line) in [(&MSPS_1_25, ":HORizontal:OFFSet 1.5"), (&MSPS_1, &zoomed)] {
        let mut b = Bench::new(rate, 160e3);
        b.h.line(&view_line(0, 0));
        b.records();
        let picture = |b: &Bench| b.h.s.acq.take_run.shown_trace(ChannelId::Ch2).to_vec();
        let before = picture(&b);
        b.h.type_unread(line);
        let mut wrong = Vec::new();
        for pass in 0..200 {
            b.h.passes(1);
            let label = b.label_line(0);
            if !label.starts_with("Pk 160.0kHz") {
                wrong.push((pass, label));
            }
        }
        assert_eq!(picture(&b) != before, rate.held, "{line}: only the stopped record is redrawn");
        assert!(wrong.is_empty(), "{line}: (pass, label) {wrong:?}");
    }
}

/// The spectrum of the Math trace, records of changing tones, and the PC reads the screen out in
/// the middle of the last run: in every pass the label names the tone of the picture. Else a
/// frequency stands beside the trace of another record, without a further trigger for good.
#[test]
fn the_label_and_the_trace_of_a_math_spectrum_change_together() {
    const ADD: u8 = 1;
    /// Passes from record to record: the next one comes in while the FFT of the last one runs.
    const APART: u32 = 6;
    for asked in 0..APART {
        let mut b = Bench::new(&MSPS_1, 160e3);
        b.math(ADD);
        b.h.line(":TRIGger:SWEep NORMal");
        b.h.line(&view_line(0, 0).replacen("HANN 1", "HANN 3", 1));
        b.records();
        let (mut wrong, mut seen) = (Vec::new(), [false; 2]);
        for pass in 0..200 {
            if pass % APART == 0 && pass <= 5 * APART {
                b.tone_hz = [320e3, 160e3][(pass / APART % 2) as usize];
                b.record();
            }
            if pass == 5 * APART + asked {
                b.h.type_unread(":DATA:WAVE:SCREEN:CH1?");
            }
            b.h.passes(1);
            let (label, drawn) = (b.label_line(0), b.drawn());
            // the view has a column for 2 kHz
            if (label_hz(&label) / 2e3 - drawn as f64).abs() > 2.0 {
                wrong.push((pass, label, drawn));
            }
            seen[usize::from(drawn > 120)] = true;
        }
        assert!(wrong.is_empty(), "asked {asked}: (pass, label, column) {wrong:?}");
        assert_eq!(seen, [true; 2], "asked {asked}: both tones");
    }
}
