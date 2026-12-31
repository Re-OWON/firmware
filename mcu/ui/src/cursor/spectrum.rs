//! What the cursor lines read on the spectrum of the FFT view (`Kind::Freq`).
use super::*;
use crate::fft_label::{LevelScale, Line, MATH_INK, on_scale};
use crate::menu::UserSettings;
use scope_core::fft::{self, Fft, Source, Unit};
use scope_core::fft_peaks::{MAX_ROWS, ShownPeaks};
use scope_core::fft_view::{self, Trace};
use scope_core::setup::Setup;

/// A level on the spectrum in tenths of a dBFS.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// No spectrum is drawn there: no run yet, a level below the shown range, or the line is beyond
    /// half the sample rate; of the distance of two lines: one of them has no number.
    Unknown,
    /// At or below the code floor (`fft::TRACE_FLOOR_CODE`).
    BelowFloor,
    Db(i32),
}

/// What one line reads: a frequency and the level there.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reading {
    pub milli_hz: i64,
    pub level: Level,
    /// The channel of the spectrum the line reads in a CH1+CH2 view. None = the view has one
    /// spectrum.
    pub channel: Option<ChannelId>,
    /// The colour of that spectrum, as its rows of the peak table have it.
    pub ink: Code,
    /// The scale of that spectrum's levels; None = dBFS.
    pub scale: Option<LevelScale>,
}

/// The channel of trace `lane` in the view `f`.
fn channel_of(f: &Fft, lane: usize) -> ChannelId {
    ChannelId::of(if f.source.is_both() { lane == 1 } else { f.source == Source::Ch2 })
}

/// The peaks of the drawn spectrum with the scales their levels are shown on: which of them a
/// cursor line reads, and the keys that walk the line over them.
#[derive(Clone, Copy)]
pub struct ScaledPeaks<'a> {
    peaks: &'a ShownPeaks,
    /// The scale of each trace; None = dBFS.
    scales: [Option<LevelScale>; 2],
}

impl<'a> ScaledPeaks<'a> {
    /// `peaks` of the spectrum drawn with the view `f` over the record of `shown`.
    pub fn of(
        peaks: &'a ShownPeaks,
        f: &Fft,
        shown: &Setup,
        user: &UserSettings,
    ) -> ScaledPeaks<'a> {
        let in_dbv = f.unit == Unit::DbV && !f.source.is_math();
        let scales = [0, 1].map(|lane| {
            let c = channel_of(f, lane);
            in_dbv.then(|| LevelScale::of(shown.ch[c.index()].range, user.probe(c)))
        });
        ScaledPeaks { peaks, scales }
    }

    /// The level shown of row `n` in tenths; None = no such peak.
    fn shown_tenths(&self, n: usize) -> Option<i32> {
        let row = self.peaks.table.row(n)?;
        Some(on_scale(row.tenth_db, self.scales[self.peaks.lane_of(n)].as_ref()))
    }

    /// The order of the walk, the strongest first: by the level shown, of equal ones by the row.
    fn rank(&self, n: usize) -> Option<(i32, usize)> {
        Some((-self.shown_tenths(n)?, n))
    }

    /// The row a line at the view column `c` reads: within one column of a peak that one, of
    /// several the first by `rank`.
    fn row_at(&self, c: usize) -> Option<usize> {
        let near = |&n: &usize| self.peaks.table.column(n).is_some_and(|top| top.abs_diff(c) <= 1);
        (0..MAX_ROWS).filter(near).min_by_key(|&n| self.rank(n))
    }

    /// The column of the peak `step` from the one a line at column `c` reads, from no peak that of
    /// the strongest; None = no further one. Only a peak that a line on its top reads is a step: a
    /// line on another would read its stronger neighbour, and the next press start from there. So
    /// each press goes strictly down or up the one order of `rank`.
    pub(super) fn column_from(&self, c: usize, step: PeakStep) -> Option<usize> {
        let top = |n: usize| self.peaks.table.column(n);
        let steps =
            (0..MAX_ROWS).filter(|&n| top(n).is_some_and(|top| self.row_at(top) == Some(n)));
        let from = self.row_at(c).and_then(|n| self.rank(n));
        let to = match (from, step) {
            (None, _) => steps.min_by_key(|&n| self.rank(n)),
            (from, PeakStep::Weaker) => {
                steps.filter(|&n| self.rank(n) > from).min_by_key(|&n| self.rank(n))
            }
            (from, PeakStep::Stronger) => {
                steps.filter(|&n| self.rank(n) < from).max_by_key(|&n| self.rank(n))
            }
        };
        top(to?)
    }
}

impl Reading {
    /// The level on the shown scale in tenths; None = no number.
    pub(crate) fn shown_tenths(&self) -> Option<i32> {
        let Level::Db(db) = self.level else { return None };
        Some(on_scale(db, self.scale.as_ref()))
    }

    /// Of the lines `cursors` in the view `f` of `traces`, whose peaks are `peaks`: on a peak
    /// (`ScaledPeaks::row_at`) the frequency and level of its table row. Else the centre of the
    /// line's column and the level of the spectrum drawn there, of two the first.
    #[inline(never)] // only with the lines on the spectrum
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(crate) fn of_lines(
        cursors: &Cursors,
        peaks: &ShownPeaks,
        traces: Option<&[Trace; 2]>,
        f: &Fft,
        shown: &Setup,
        user: &UserSettings,
    ) -> [Reading; 2] {
        let (view, rate) = (fft::columns(f), shown.acq().derive().rate_milli_sps());
        let scaled = ScaledPeaks::of(peaks, f, shown, user);
        let inks = if f.source.is_math() { [MATH_INK; 2] } else { [carbon::CH1, carbon::CH2] };
        let lower =
            fft_view::lanes_lower(f, shown, ChannelId::BOTH.map(|c| user.probe(c).factor()));
        cursors.cols.map(|col| {
            let c = (col - COL_MIN) as usize;
            let level_of = |lane: usize| {
                let Some(t) = traces.map(|t| &t[lane]) else { return Level::Unknown };
                let code = t.code(c);
                let row = fft_view::row(code - i32::from(lower[lane]), f);
                match t.dbfs_code(c) {
                    _ if c >= view.shown() || !t.is_valid() || row == fft_view::BELOW => {
                        Level::Unknown
                    }
                    None => Level::BelowFloor,
                    Some(code) => Level::Db(fft::code_db_tenths(code as i16)),
                }
            };
            let (mut lane, mut level) = (peaks.lane, level_of(peaks.lane));
            if peaks.both && level == Level::Unknown {
                // of two spectra CH1's is the first
                level = level_of(1);
                lane = usize::from(level != Level::Unknown);
            }
            let mut milli_hz = view.centre_milli_hz(c, rate);
            if let Some((n, row)) = scaled.row_at(c).and_then(|n| Some((n, peaks.table.row(n)?))) {
                lane = peaks.lane_of(n);
                (milli_hz, level) = (row.milli_hz, Level::Db(row.tenth_db));
            }
            Reading {
                milli_hz: milli_hz as i64,
                level,
                channel: f.source.is_both().then_some(channel_of(f, lane)),
                ink: inks[channel_of(f, lane).index()],
                scale: scaled.scales[lane],
            }
        })
    }
}

/// The readout lines "A:", "B:", `DELTA`: "<frequency> <level>", and the distance in frequency and
/// in dB, of the levels shown.
#[inline(never)] // only with the lines on the spectrum
pub(crate) fn readouts([a, b]: &[Reading; 2]) -> [Line; 3] {
    let delta = Reading {
        milli_hz: b.milli_hz - a.milli_hz,
        level: match (a.shown_tenths(), b.shown_tenths()) {
            (Some(a), Some(b)) => Level::Db(b - a),
            _ => Level::Unknown,
        },
        channel: None,
        ink: colour(Kind::Freq),
        scale: None,
    };
    let mut out = [Line::new(), Line::new(), Line::new()];
    let [label_a, label_b] = LINE_LABELS;
    for (t, (name, r)) in out.iter_mut().zip([(label_a, a), (label_b, b), (DELTA, &delta)]) {
        let _ = t
            .write_str(name)
            .and_then(|()| crate::fft_label::freq_level(t, r.milli_hz, r.level, r.scale.as_ref()));
    }
    out
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use scope_core::fft::{Size, Window};
    use scope_core::fft_mcu::{Fold, Lines, M, Run};
    use scope_core::fft_view::lanes_lower;
    use scope_core::take::{ComputeStep, FftSize};

    /// `screen::fft_read` with the peaks of `traces` as they are drawn.
    fn fft_read(
        user: &UserSettings,
        cursors: &Cursors,
        shown: &Setup,
        f: Fft,
        traces: &[Trace; 2],
    ) -> (Option<ShownPeaks>, Option<[Reading; 2]>) {
        let probe = ChannelId::BOTH.map(|c| user.probe(c).factor());
        let peaks = ShownPeaks::of(traces, &f, shown, lanes_lower(&f, shown, probe));
        crate::screen::fft_read(user, cursors, shown, Some(f), Some(traces), &peaks)
    }

    /// Five tones of different level (line, amplitude); the strongest is between two lines.
    const FIVE: [(f64, f64); 5] =
        [(301.3, 0.4), (704.0, 0.2), (503.0, 0.1), (110.0, 0.05), (907.0, 0.03)];

    /// The trace of an 8K FFT over `tones` at the view `f`.
    fn trace_of(tones: &[(f64, f64)], f: &Fft) -> Trace {
        let sample = |i: usize| {
            let turn = core::f64::consts::TAU * i as f64 / 8192.0;
            let v: f64 =
                tones.iter().map(|&(bin, amp): &(f64, f64)| amp * (turn * bin).sin()).sum();
            u16::from((127.0 * v).round() as i8 as u8)
        };
        let pops: std::vec::Vec<u16> = (0..8192).map(sample).collect();
        let mut arena = std::boxed::Box::new([[0i16; 2]; M]);
        let mut lines = Lines::EMPTY;
        let mut run = Run::view(FftSize::K8, f.window, Fold { start: 0, zoom: f.zoom });
        for (i, chunk) in pops.chunks(2048).enumerate() {
            run.load(0, i * 2048, chunk, &mut arena);
        }
        for step in ComputeStep::ALL {
            run.compute(0, step, &mut arena, &mut lines);
        }
        let mut trace = Trace::new();
        trace.update_from(&run, &lines, f);
        trace
    }

    /// A line on a peak reads another frequency or level than the peak's row of the table: the user
    /// sees two values for one signal. CH1, and CH1+CH2 with CH2 as the spectrum shown; the same
    /// with the table not shown, and one column beside the top, where the line still stands on the
    /// peak on the screen. Off the peaks a line reads the centre of its column. The first row is
    /// the peak of the label.
    #[test]
    fn a_line_on_a_peak_reads_as_its_row_of_the_peak_table() {
        let (ch1, mut ch2) = (Setup::default(), Setup::default());
        (ch2.ch[0].on, ch2.ch[1].on) = (false, true);
        let mut user = crate::menu::UserSettings::new();
        user.set(Setting::CursorType, 4);
        for (shown, source, lane) in
            [(ch1, Source::Ch1, 0), (ch2, Source::Both { next_ch2: false }, 1)]
        {
            let f = Fft {
                on: true,
                peaks: true,
                zoom: 1,
                size: Size::K8,
                window: Window::Hann,
                source,
                ..Fft::DEFAULT
            };
            let mut traces = [Trace::new(), Trace::new()];
            traces[lane] = trace_of(&FIVE, &f);
            let rate = shown.acq().derive().rate_milli_sps();
            let label_peak = traces[lane].peak().expect("a run");
            assert!((36..=40).contains(&label_peak.fine), "{label_peak:?}"); // 0.3 line
            let label_milli_hz = label_peak.milli_hz(rate, f.points());
            let read = |cols: [usize; 2], peaks| {
                let cols = cols.map(|c| COL_MIN + c as i32);
                let c = Cursors { cols, ..Cursors::default() };
                fft_read(&user, &c, &shown, Fft { peaks, ..f }, &traces)
            };
            // column 290 has no row; zoom x2 has half the sample rate at column 500
            for (n, bin) in [301, 704, 503, 110, 907].into_iter().enumerate() {
                let cols = [bin * 500 / 4096 + n % 3 - 1, 290];
                let (table, lines) = read(cols, true);
                let table = table.expect("the Peaks item is on");
                assert_eq!(table.lane, lane);
                let row = table.table.row(n).expect("a row for each tone");
                assert!(n > 0 || row.milli_hz == label_milli_hz, "{row:?} {label_milli_hz}");
                let channel = source.is_both().then_some(ChannelId::Ch2);
                let level = Level::Db(row.tenth_db);
                let ink = [carbon::CH1, carbon::CH2][lane];
                let milli_hz = row.milli_hz as i64;
                let at = Reading { milli_hz, level, channel, ink, scale: None };
                let beside = Reading {
                    milli_hz: ((2 * 290 + 1) * rate / 2000) as i64,
                    level: Level::Unknown, // below the range
                    channel,
                    ink,
                    scale: None,
                };
                let both = [at, beside];
                assert_eq!(lines, Some(both), "{source:?} row {n}");
                let (table, lines) = read(cols, false);
                assert!(table.is_none() && lines == Some(both), "{source:?} row {n}");
            }
        }
    }

    /// A line beyond half the sample rate reads as below the floor: a level of a spectrum that is
    /// not there. The last column with a bin has a level.
    #[test]
    fn a_line_beyond_half_the_sample_rate_has_no_level() {
        // the linear unit draws a level however low
        let f = Fft { on: true, size: Size::K8, unit: Unit::Linear, ..Fft::DEFAULT };
        let traces = [trace_of(&FIVE, &f), Trace::new()];
        let cursors = Cursors { cols: [249, 250].map(|c| COL_MIN + c), ..Cursors::default() };
        let (shown, mut user) = (Setup::default(), crate::menu::UserSettings::new());
        user.set(Setting::CursorType, 4);
        let [last, beyond] =
            fft_read(&user, &cursors, &shown, f, &traces).1.expect("on the spectrum");
        assert_ne!(last.level, Level::Unknown);
        let milli_hz = (501 * shown.acq().derive().rate_milli_sps() / 1000) as i64;
        let none = Reading {
            milli_hz,
            level: Level::Unknown,
            channel: None,
            ink: carbon::CH1,
            scale: None,
        };
        assert_eq!(beyond, none);
    }

    /// A line on a peak of CH2 reads the noise of CH1 under it; where peaks of both channels meet,
    /// the one that is lower on the screen is read. CH1 at 1 V/div and CH2 at 100 mV/div: the 0.4
    /// of CH2 is less than the 0.2 of CH1 in volts, so in dBV CH1's peak is the higher one.
    #[test]
    fn a_line_reads_the_peak_of_either_channel_it_stands_on() {
        let mut shown = Setup::default();
        ((shown.ch[0].on, shown.ch[0].range), (shown.ch[1].on, shown.ch[1].range)) =
            ((true, 9), (true, 6));
        let mut user = crate::menu::UserSettings::new();
        user.set(Setting::CursorType, 4);
        let source = Source::Both { next_ch2: false };
        let f = Fft { on: true, zoom: 1, size: Size::K8, source, ..Fft::DEFAULT };
        let traces = [trace_of(&[(301.0, 0.2)], &f), trace_of(&[(308.0, 0.4), (704.0, 0.3)], &f)];
        let rate = shown.acq().derive().rate_milli_sps();
        let [ch1, ch2] = [0, 1].map(|i| scope_core::fft_peaks::build(&traces[i], &f, rate));
        let column = |bin: usize| bin * 500 / 4096;
        assert_eq!(column(301) + 1, column(308), "one column apart");
        for (unit, near, of) in
            [(Unit::DbV, &ch1, ChannelId::Ch1), (Unit::Db, &ch2, ChannelId::Ch2)]
        {
            let cols = [column(301), column(704)].map(|c| COL_MIN + c as i32);
            let cursors = Cursors { cols, ..Cursors::default() };
            let cfg = Fft { unit, ..f };
            let lines = fft_read(&user, &cursors, &shown, cfg, &traces).1.expect("on the spectrum");
            let scale = |c| LevelScale::of(shown.ch[c as usize].range, user.probe(c));
            let want = [(near, 0, of), (&ch2, 1, ChannelId::Ch2)].map(|(table, n, channel)| {
                let row = table.row(n).expect("a peak");
                let level = Level::Db(row.tenth_db);
                let scale = (unit == Unit::DbV).then(|| scale(channel));
                let ink = [carbon::CH1, carbon::CH2][channel.index()];
                let milli_hz = row.milli_hz as i64;
                Reading { milli_hz, level, channel: Some(channel), ink, scale }
            });
            assert_eq!(lines, want, "{unit:?}");
        }
    }

    /// With two spectra a line stands on the one channel's spectrum and reads the level of the
    /// other, that is not drawn there, or a level where neither is.
    #[test]
    fn a_line_reads_the_spectrum_that_is_drawn_at_its_column() {
        let mut shown = Setup::default();
        (shown.ch[0].on, shown.ch[1].on) = (true, true);
        let mut user = crate::menu::UserSettings::new();
        user.set(Setting::CursorType, 4);
        let source = Source::Both { next_ch2: false };
        let f = Fft { on: true, zoom: 1, size: Size::K8, source, ..Fft::DEFAULT };
        let trace = |drawn: &[(usize, i16)]| {
            let mut cols = [0i16; scope_core::fft_mcu::COLUMNS];
            for &(c, code) in drawn {
                cols[c] = code;
            }
            let mut t = Trace::new();
            t.update(&cols, fft::Mode::Normal, 0, fft::Peak::NONE);
            t
        };
        // beside a peak, more than one column from its top: both drawn, CH2 alone, none
        let traces = [
            trace(&[(100, 3000), (102, 2900)]),
            trace(&[(100, 2950), (102, 2900), (200, 3000), (202, 2900)]),
        ];
        for (col, ink, drawn) in
            [(102, carbon::CH1, true), (202, carbon::CH2, true), (280, carbon::CH1, false)]
        {
            let cursors = Cursors { cols: [COL_MIN + col; 2], ..Cursors::default() };
            let [line, _] =
                fft_read(&user, &cursors, &shown, f, &traces).1.expect("on the spectrum");
            assert_eq!((line.ink, matches!(line.level, Level::Db(_))), (ink, drawn), "{col}");
            assert_eq!(line.level == Level::Unknown, !drawn, "{col}: {:?}", line.level);
        }
    }

    /// A wrong sign, unit or a number where no level is known; a level below the
    /// floor shown as missing or with its unit cut off.
    #[test]
    fn readout_shows_both_lines_in_the_unit_and_the_distance_in_db() {
        let ink = Code::WHITE;
        let at = |milli_hz, level| Reading { milli_hz, level, channel: None, ink, scale: None };
        let show = |lines: [Reading; 2], channel, scale: Option<LevelScale>| {
            let t = readouts(&lines.map(|r| Reading { channel, scale, ..r }));
            t.map(|t| std::string::String::from(t.as_str()))
        };
        let pair = [at(30_000_000, Level::Db(-155)), at(10_000_000, Level::Db(-60))];
        assert_eq!(
            show(pair, None, None),
            ["A:30.00kHz -15.5dB", "B:10.00kHz -6.0dB", "\u{394}:-20.00kHz 9.5dB"]
        );
        // 1 V/div, probe 1X: 0 dBFS = 11.2 dBV
        let range = scope_core::fe::VDIV_UV.iter().position(|&v| v == 1_000_000).unwrap() as u8;
        let dbv = LevelScale::of(range, scope_core::user::Probe::X1);
        let half = [at(30_000_000, Level::Unknown), pair[1]];
        assert_eq!(
            show(half, None, Some(dbv)),
            ["A:30.00kHz ---", "B:10.00kHz 5.2dBV", "\u{394}:-20.00kHz ---"]
        );
        let below = [at(30_000_000, Level::BelowFloor), pair[1]];
        assert_eq!(
            show(below, None, None),
            ["A:30.00kHz <-84.3dB", "B:10.00kHz -6.0dB", "\u{394}:-20.00kHz ---"]
        );
        // each line on the scale of its channel, CH2 at 100 mV/div: the distance is that of the
        // levels shown
        let mut two = pair;
        (two[0].channel, two[0].scale) = (Some(ChannelId::Ch1), Some(dbv));
        let ch2 = LevelScale::of(range - 3, scope_core::user::Probe::X1);
        (two[1].channel, two[1].scale) = (Some(ChannelId::Ch2), Some(ch2));
        assert_eq!(
            readouts(&two).map(|t| std::string::String::from(t.as_str())),
            ["A:30.00kHz -4.3dBV", "B:10.00kHz -14.8dBV", "\u{394}:-20.00kHz -10.5dB"]
        );
        // the lowest V/div: the longest line
        let lowest = LevelScale::of(scope_core::fe::RANGE_MIN, scope_core::user::Probe::X1);
        assert_eq!(show(below, Some(ChannelId::Ch1), Some(lowest))[0], "A:30.00kHz <-113.1dBV");
    }
}
