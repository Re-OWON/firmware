//! What the cursor lines read on the spectrum of the FFT view (`Kind::Freq`).
use super::*;
use crate::fft_label::{LevelScale, Line};
use scope_core::fft::{self, Fft};
use scope_core::fft_peaks::PeakTable;
use scope_core::fft_view::Trace;

/// A level on the spectrum in tenths of a dBFS.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// No spectrum there: no run yet, or the line is beyond half the sample rate; of the distance
    /// of two lines: one of them has no number.
    Unknown,
    /// At or below the code floor (`fft::TRACE_FLOOR_CODE`).
    BelowFloor,
    Db(i32),
}

impl Level {
    pub(crate) fn tenth_db(self) -> Option<i32> {
        if let Level::Db(db) = self { Some(db) } else { None }
    }
}

/// What one line reads: the frequency and level of its column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Reading {
    pub milli_hz: i64,
    pub level: Level,
}

/// What both lines read, and of which spectrum.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Readings {
    pub lines: [Reading; 2],
    /// The channel of the spectrum they stand on in a CH1+CH2 view (`FftLabel::table_lane`): the
    /// labels name it. None = the view has one spectrum.
    pub channel: Option<ChannelId>,
}

impl Reading {
    /// Of the lines `cursors` on `trace` in the view `f`, whose peak table is `peaks`: in the
    /// column of a table row the row's frequency and level, else the centre of the line's column
    /// and the level there.
    #[inline(never)] // only with the lines on the spectrum
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(crate) fn of_lines(
        cursors: &Cursors,
        peaks: &PeakTable,
        trace: &Trace,
        f: &Fft,
        rate_milli_sps: u64,
    ) -> [Reading; 2] {
        let view = fft::columns(f);
        cursors.cols.map(|col| {
            let c = (col - COL_MIN) as usize;
            if let Some(row) = peaks.in_column(c) {
                return Reading { milli_hz: row.milli_hz as i64, level: Level::Db(row.tenth_db) };
            }
            let level = match trace.dbfs_code(c) {
                _ if !trace.is_valid() || c >= view.shown() => Level::Unknown,
                None => Level::BelowFloor,
                Some(code) => Level::Db(fft::code_db_tenths(code as i16)),
            };
            Reading { milli_hz: view.centre_milli_hz(c, rate_milli_sps) as i64, level }
        })
    }
}

/// The readout lines "A:", "B:" (in a CH1+CH2 view "A1:", "B1:" or "A2:", "B2:"), `DELTA_F`:
/// "<frequency> <level>" on `scale` (None = dBFS), the difference in dB.
#[inline(never)] // only with the lines on the spectrum
pub(crate) fn readouts(r: &Readings, scale: Option<&LevelScale>) -> [Line; 3] {
    let [a, b] = &r.lines;
    let [name_a, name_b] = match r.channel {
        None => LINE_LABELS,
        Some(ChannelId::Ch1) => ["A1:", "B1:"],
        Some(ChannelId::Ch2) => ["A2:", "B2:"],
    };
    let delta = Reading {
        milli_hz: b.milli_hz - a.milli_hz,
        level: match (a.level, b.level) {
            (Level::Db(a), Level::Db(b)) => Level::Db(b - a),
            _ => Level::Unknown,
        },
    };
    let mut out = [Line::new(), Line::new(), Line::new()];
    let lines = [(name_a, a, scale), (name_b, b, scale), (DELTA_F, &delta, None)];
    for (t, (name, r, scale)) in out.iter_mut().zip(lines) {
        let _ = t
            .write_str(name)
            .and_then(|()| crate::fft_label::freq_level(t, r.milli_hz, r.level, scale));
    }
    out
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::screen::fft_read;
    use scope_core::fft::{Size, Source, Window};
    use scope_core::fft_mcu::{COLUMNS, Fold, M, Run};
    use scope_core::setup::Setup;
    use scope_core::take::{ComputeStep, FftSize};

    /// The trace of an 8K FFT over five tones of different level, at the view `f`; the strongest is
    /// between two lines.
    fn trace_of_five_tones(f: &Fft) -> Trace {
        let tones = [(301.3, 0.4), (704.0, 0.2), (503.0, 0.1), (110.0, 0.05), (907.0, 0.03)];
        let sample = |i: usize| {
            let turn = core::f64::consts::TAU * i as f64 / 8192.0;
            let v: f64 =
                tones.iter().map(|&(bin, amp): &(f64, f64)| amp * (turn * bin).sin()).sum();
            u16::from((127.0 * v).round() as i8 as u8)
        };
        let pops: std::vec::Vec<u16> = (0..8192).map(sample).collect();
        let mut arena = std::boxed::Box::new([[0i16; 2]; M]);
        let mut lines = [0; COLUMNS];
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
    /// with the table not shown. Beside the peaks a line reads the centre of its column. The first
    /// row is the peak of the label.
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
            traces[lane] = trace_of_five_tones(&f);
            let rate = shown.acq().derive().rate_milli_sps();
            let label_peak = traces[lane].peak().expect("a run");
            assert!((36..=40).contains(&label_peak.fine), "{label_peak:?}"); // 0.3 line
            let label_milli_hz = label_peak.milli_hz(rate, f.points());
            let read = |cols: [usize; 2], peaks| {
                let cols = cols.map(|c| COL_MIN + c as i32);
                let c = Cursors { cols, ..Cursors::default() };
                let cfg = Some(Fft { peaks, ..f });
                fft_read(&user, &c, &shown, cfg, &traces)
            };
            // column 290 has no row; zoom x2 has half the sample rate at column 500
            for (n, bin) in [301, 704, 503, 110, 907].into_iter().enumerate() {
                let cols = [bin * 500 / 4096, 290];
                let (table, lines) = read(cols, true);
                let table = table.expect("the Peaks item is on");
                assert_eq!(table.lane, lane);
                let row = table.table.row(n).expect("a row for each tone");
                assert!(n > 0 || row.milli_hz == label_milli_hz, "{row:?} {label_milli_hz}");
                let at = Reading { milli_hz: row.milli_hz as i64, level: Level::Db(row.tenth_db) };
                let beside = Reading {
                    milli_hz: ((2 * 290 + 1) * rate / 2000) as i64,
                    level: traces[lane]
                        .dbfs_code(290)
                        .map_or(Level::BelowFloor, |c| Level::Db(fft::code_db_tenths(c as i16))),
                };
                let both = Readings {
                    lines: [at, beside],
                    channel: source.is_both().then_some(ChannelId::Ch2),
                };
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
        let f = Fft { on: true, size: Size::K8, ..Fft::DEFAULT };
        let trace = trace_of_five_tones(&f);
        let cursors = Cursors { cols: [249, 250].map(|c| COL_MIN + c), ..Cursors::default() };
        let [last, beyond] =
            Reading::of_lines(&cursors, &PeakTable::EMPTY, &trace, &f, 1_000_000_000);
        assert_ne!(last.level, Level::Unknown);
        assert_eq!(beyond, Reading { milli_hz: 501_000_000, level: Level::Unknown });
    }

    /// A wrong sign, unit or a number where no level is known; the other channel's name; a level
    /// below the floor shown as missing or with its unit cut off.
    #[test]
    fn readout_shows_both_lines_in_the_unit_and_the_distance_in_db() {
        let at = |milli_hz, level| Reading { milli_hz, level };
        let show = |lines, channel, scale: Option<LevelScale>| {
            let t = readouts(&Readings { lines, channel }, scale.as_ref());
            t.map(|t| std::string::String::from(t.as_str()))
        };
        let pair = [at(30_000_000, Level::Db(-155)), at(10_000_000, Level::Db(-60))];
        assert_eq!(
            show(pair, None, None),
            ["A:30.00kHz -15.5dB", "B:10.00kHz -6.0dB", "\u{394}F:-20.00kHz 9.5dB"]
        );
        for (channel, a, b) in [
            (ChannelId::Ch1, "A1:30.00kHz -15.5dB", "B1:10.00kHz -6.0dB"),
            (ChannelId::Ch2, "A2:30.00kHz -15.5dB", "B2:10.00kHz -6.0dB"),
        ] {
            let want = [a, b, "\u{394}F:-20.00kHz 9.5dB"];
            assert_eq!(show(pair, Some(channel), None), want);
        }
        // 1 V/div, probe 1X: 0 dBFS = 11.2 dBV
        let range = scope_core::fe::VDIV_UV.iter().position(|&v| v == 1_000_000).unwrap() as u8;
        let dbv = LevelScale::of(range, scope_core::user::Probe::X1);
        let half = [at(30_000_000, Level::Unknown), pair[1]];
        assert_eq!(
            show(half, None, Some(dbv)),
            ["A:30.00kHz ---", "B:10.00kHz 5.2dBV", "\u{394}F:-20.00kHz ---"]
        );
        let below = [at(30_000_000, Level::BelowFloor), pair[1]];
        assert_eq!(
            show(below, None, None),
            ["A:30.00kHz <-84.3dB", "B:10.00kHz -6.0dB", "\u{394}F:-20.00kHz ---"]
        );
        // the lowest V/div: the longest line
        let lowest = LevelScale::of(scope_core::fe::RANGE_MIN, scope_core::user::Probe::X1);
        assert_eq!(show(below, Some(ChannelId::Ch1), Some(lowest))[0], "A1:30.00kHz <-113.1dBV");
    }
}
