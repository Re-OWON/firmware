//! FFT view on the MCU (y path + trace state, spans + peak marker): the 300 column codes of a
//! `fft_mcu::Run` (dBFS code + `ZERO_DBFS_CODE`) -> per-column trace state (normal / average / max
//! hold, Q4) -> plot rows y (-100..99, dB or linear) -> the column spans of the composite FFT
//! trace + the peak marker tick.

use crate::fe::Channel;
use crate::fft::{
    Fft, Mode, Peak, Source, Unit, ZERO_DBFS_CODE, dbv_top_tenths, level_offset_tenths,
};
use crate::fft_mcu::{COLUMNS, Columns, LEVELS, Lines, Run, dc_bins};
use crate::fft_peaks::{self, ROWS, ROWS_OF_TWO};
use crate::setup::Setup;
use crate::spans::{EMPTY, Span};
use crate::take::FftSource;

/// Power code bits of the FPGA core (CODE = 12 for 18-bit data): column codes are clamped to
/// 0..CODE_MAX.
pub const CODE_MAX: i32 = (1 << 12) - 1;
/// Peak marker tick height above the peak column's top (1/3 div).
pub const MARK_ROWS: i32 = 8;
/// Linear map: 2^(-f/128) x 2^12 (the FPGA linear table).
const LIN_T: [u16; 128] = lin_t();

const fn lin_t() -> [u16; 128] {
    // round(4096 x 2^(-f/128)) without float in const fn: 2^(-f/128) = exp2 by repeated squaring of
    // the Q30 root R = 2^(-1/128); exact to the f64 table (test lin_t_matches_f64).
    const R_Q30: u64 = 1_067_942_999; // round(2^30 x 2^(-1/128))
    let mut t = [0u16; 128];
    let mut v: u64 = 1 << 30;
    let mut f = 0;
    while f < 128 {
        t[f] = ((v * 4096 + (1 << 29)) >> 30) as u16;
        v = (v * R_Q30 + (1 << 29)) >> 30;
        f += 1;
    }
    t
}

/// 2^(-codes / 128) x 2^12: the amplitude of a level `codes` >= 0 power codes below the one of
/// amplitude 4096.
pub(crate) fn amplitude(codes: i32) -> i32 {
    i32::from(LIN_T[(codes & 127) as usize]).checked_shr(codes as u32 >> 7).unwrap_or(0)
}

/// The line of a peak and its `Tone`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeakLine {
    /// Bin number.
    pub line: u16,
    /// `Peak::fine`.
    pub fine: i8,
    /// The power codes the tone is above the level the trace has there.
    pub rise: u8,
}

impl PeakLine {
    /// No peak: bin 0 is DC.
    pub(crate) const NONE: PeakLine = PeakLine { line: 0, fine: 0, rise: 0 };
}

/// Fraction bits of the per-column trace state (s = code x 2^4 in a u16, 12 + 4 bits; the average
/// weight k is clamped to 0..=AVG_K_MAX, so the average stalls under 1 code = 0.05 dB).
pub const FRAC_BITS: u32 = 4;
/// Largest average weight k of `Trace::update` (the fraction bits).
const AVG_K_MAX: u8 = FRAC_BITS as u8;

/// Trace state s = code x 2^4 (12 + 4 bits) of each column and of the level beside DC (`LEVELS`).
#[derive(Clone, Debug)]
pub struct Trace {
    s: [u16; LEVELS],
    /// The peak of the run that last updated this trace (Run::peak_dbfs).
    /// `peak_bin` also carries the trace state (no own bool, static RAM): NO_PEAK = no update since
    /// the restart.
    peak_bin: u16,
    peak_code: i16,
    peak_fine: i8,
    /// Bins of the DC main lobe of that run (`Run::dc_lobe`); 0 = not told, those of the window.
    dc_lobe: u8,
    /// The lines of the peak table's rows in the last run.
    peak_lines: [PeakLine; ROWS],
    /// `Run::noise` of the last run; before one the lowest.
    noise: i8,
    /// Samples of a record shorter than the take of the last run (`Run::padded`); 0 = a full one.
    pub(crate) padded: u16,
}

/// `Trace::peak_bin` of a trace without a run since its restart.
const NO_PEAK: u16 = 0xFFFF;

impl Trace {
    /// Empty state (the first update is a first run).
    #[expect(
        clippy::new_without_default,
        reason = "the constructor is const and the value is built once into a static; no caller needs Default, and the impl would be dead code in the image"
    )]
    pub const fn new() -> Self {
        Trace {
            s: [0; LEVELS],
            peak_bin: NO_PEAK,
            peak_code: 0,
            peak_fine: 0,
            dc_lobe: 0,
            peak_lines: [PeakLine::NONE; ROWS],
            noise: i8::MIN,
            padded: 0,
        }
    }

    /// Restart the state (the next update is a first run): settings bits 0-7 / 9-14 or start
    /// changed, after a skip. A marker or linear toggle does not restart.
    pub fn restart(&mut self) {
        self.peak_bin = NO_PEAK;
    }

    /// Level of column `c` as a dBFS power code (1/64 octave, 0 = 0 dBFS); None = at or below the
    /// code floor (`update` clamps the column code at 0).
    pub fn dbfs_code(&self, c: usize) -> Option<i32> {
        let code = self.code(c);
        (code > 0).then(|| code - i32::from(ZERO_DBFS_CODE))
    }

    /// The bin of the last run's peak and its column in the view `f`; None without a run or a peak
    /// (bin 0 is DC), and for a bin outside the shown span.
    pub fn peak_column(&self, f: &Fft) -> Option<(u16, usize)> {
        let bin = self.peak().filter(|p| p.bin != 0)?.bin;
        Some((bin, crate::fft::columns(f).column(bin)?))
    }

    /// The peak of the last run of this trace; None before the first run after a restart.
    pub const fn peak(&self) -> Option<Peak> {
        if self.peak_bin == NO_PEAK {
            None
        } else {
            Some(Peak { bin: self.peak_bin, code: self.peak_code, fine: self.peak_fine })
        }
    }

    /// One run's columns (`Run::cols`): first / normal s = c x 16; average s += (c x 16 - s) >>
    /// avg_k (arithmetic, k clamped to 0..=AVG_K_MAX); max hold s = max(s, c x 16). `peak` = the
    /// run's (bin, dBFS code) (`Run::peak_dbfs`; the code is FLOOR_CODE with no bin above the
    /// floor). `cols` without the level beside DC: DC is alone in its columns.
    pub fn update(&mut self, cols: &[i16], mode: Mode, avg_k: u8, peak: Peak) {
        let first = !self.is_valid();
        for (s, &c) in self.s.iter_mut().zip(cols) {
            let c4 = (i32::from(c).clamp(0, CODE_MAX) as u16) << FRAC_BITS;
            *s = match mode {
                _ if first => c4,
                Mode::Average => {
                    (i32::from(*s) + ((i32::from(c4) - i32::from(*s)) >> avg_k.min(AVG_K_MAX)))
                        as u16
                }
                Mode::MaxHold => (*s).max(c4),
                Mode::Normal => c4,
            };
        }
        self.peak_bin = peak.bin.min(NO_PEAK - 1);
        self.peak_code = peak.code;
        self.peak_fine = peak.fine;
    }

    /// `update` with the columns, the peak, the DC lobe and the peak lines of `run` of the view
    /// `f`; `lines` = those the run computed.
    pub fn update_from(&mut self, run: &Run, lines: &Lines, f: &Fft) {
        self.update(&run.levels, f.mode, f.avg_k, run.peak_dbfs());
        self.dc_lobe = run.dc_lobe();
        self.noise = run.noise();
        self.padded = run.padded();
        let view = crate::fft::columns(f);
        self.keep_lines(f, &|trace, c| {
            let (at, fine, level) = run.tone(view, lines, c);
            let shown = match f.mode {
                Mode::Average => i32::from(run.levels[at.index]),
                // the held level may be of a run with the tone on its line
                Mode::MaxHold | Mode::Normal => trace.code(at.index),
            };
            PeakLine { line: at.bin as u16, fine, rise: (level - shown).clamp(0, 255) as u8 }
        });
    }

    /// Keeps the lines of the table's rows out of `line_of` (of the run): one per column would be
    /// 300 B of static RAM for each trace. With average and max hold the line is the last run's
    /// strongest in the column of the peak.
    pub(crate) fn keep_lines(&mut self, f: &Fft, line_of: &dyn Fn(&Trace, usize) -> PeakLine) {
        let peaks = fft_peaks::find(self, f, &|c| i32::from(line_of(self, c).rise));
        let mut kept = [PeakLine::NONE; ROWS];
        for (peak, &c) in kept.iter_mut().zip(peaks.columns()) {
            *peak = line_of(self, c);
        }
        self.peak_lines = kept;
    }

    /// The line of a peak in column `c` of `view`. The view may have turned since the last run and
    /// have other peaks: one without a kept line in its column has the middle bin of the column.
    #[inline(never)] // one copy: the choice of the rows and the table
    pub(crate) fn peak_line(&self, c: usize, view: Columns) -> PeakLine {
        let mut kept = self.peak_lines.iter().filter(|peak| peak.line != 0);
        kept.find(|peak| view.column(peak.line) == Some(c)).copied().unwrap_or_else(|| {
            let middle = (view.first_bin(c) + view.first_bin(c + 1)) / 2;
            PeakLine { line: middle as u16, ..PeakLine::NONE }
        })
    }

    /// The DC main lobe in the bins of the view `f`: the wider one of a short record.
    pub fn dc_bins(&self, f: &Fft) -> usize {
        dc_bins(f.window, f.size.shift()).max(usize::from(self.dc_lobe))
    }

    /// The column code of the noise in the record of the last run (`Run::noise`).
    pub(crate) fn noise_code(&self) -> i32 {
        i32::from(self.noise) * 16
    }

    /// True once an update ran since the last `restart` (a lane of a CH1+CH2 view draws only a
    /// valid trace).
    pub const fn is_valid(&self) -> bool {
        self.peak_bin != NO_PEAK
    }

    /// Column code (s >> 4) of column `c`, or of `BESIDE_DC`.
    pub fn code(&self, c: usize) -> i32 {
        i32::from(self.s[c] >> FRAC_BITS)
    }

    /// Plot rows -100..99 of every column, `BELOW` for a level under them.
    pub fn rows(&self, f: &Fft) -> [i8; COLUMNS] {
        let mut y = [0i8; COLUMNS];
        for (c, y) in y.iter_mut().enumerate() {
            *y = row(self.code(c), f);
        }
        y
    }
}

/// The plot row of a level below the shown range in dB.
pub const BELOW: i8 = -101;

/// Plot row of a column code: dB y = clamp(((code - ref_code) x gain) >> 16, BELOW, 99); linear e =
/// ref_code - code, lin = LIN_T[e mod 128] >> (e div 128) (e < 0 -> 4096, shift >= 13 -> 0), y =
/// min((lin x gain) >> 16, 199) - 100.
pub fn row(code: i32, f: &Fft) -> i8 {
    let gain = i64::from(f.gain & 0x1_FFFF);
    let r = i32::from(f.ref_code);
    if f.unit.is_linear() {
        let e = r - code;
        let lin = if e < 0 {
            4096
        } else if e >> 7 >= 13 {
            0
        } else {
            i64::from(LIN_T[(e & 127) as usize] >> (e >> 7))
        };
        (((lin * gain) >> 16).min(199) - 100) as i8
    } else {
        ((i64::from(code - r) * gain) >> 16).clamp(i64::from(BELOW), 99) as i8
    }
}

/// Span of column `c` of the trace rows (as the FPGA): column c draws y(c - 1) -> y(c), top = max,
/// bottom = min; column 0 = y. A line that ends below the shown range is drawn to the bottom
/// row, one wholly below it not at all.
#[inline(always)]
pub fn column_span(y: &[i8; COLUMNS], c: usize) -> Span {
    let p = if c == 0 { y[0] } else { y[c - 1] };
    let (top, bottom) = (y[c].max(p), y[c].min(p));
    if top == BELOW { EMPTY } else { Span { top, bottom: bottom.max(BELOW + 1) } }
}

/// Peak marker in the column `peak` of the run's peak: the column and its tick span (min(top + 8,
/// 99), bottom), replacing that column's span; None with the marker off or the peak not drawn.
pub fn marker(y: &[i8; COLUMNS], peak: Option<usize>, f: &Fft) -> Option<(usize, Span)> {
    let c = peak.filter(|_| f.marker)?;
    let s = column_span(y, c);
    let top = (i32::from(s.top) + MARK_ROWS).min(99) as i8;
    (!s.is_empty()).then_some((c, Span { top, ..s }))
}

/// True when `b` restarts the trace state vs `a`: settings bits 0-7 / 9-14 (on, window, source,
/// size, zoom, mode, average k) or the start bin changed; marker (bit 8), linear (bit 15), ref and
/// gain do not.
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub fn restarts(a: &Fft, b: &Fft) -> bool {
    // with CH1+CH2 the channel bit is the alternating turn, not a setting (`Source::setting`)
    let key = |f: &Fft| {
        (
            f.on,
            f.window,
            f.source.setting(),
            f.size,
            f.zoom.min(3),
            f.mode,
            f.avg_k.min(AVG_K_MAX),
            f.start_bin,
        )
    };
    key(a) != key(b)
}

/// The spectrum of `source` depends on nothing in which the setups `a` and `b` differ: neither the
/// record length (a record shorter than the FFT has wider lines) nor the sample rate nor the
/// acquisition low-pass, nor the range, coupling, invert and bandwidth limit of its channels. The
/// trigger, the positions and the other channel may differ. The probe factor is not asked: a level
/// is held in dBFS and drawn with the factor of now (`lanes_lower`).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // once per finished run
pub fn same_signal(source: Source, a: &Setup, b: &Setup) -> bool {
    let rate = |s: &Setup| s.record_acq(0).derive().rate_index;
    let channel = |s: &Setup, c: usize| {
        let Channel { on: _, coupling, range, pos: _, invert } = s.ch[c];
        (coupling, range, invert, s.bw_limit[c])
    };
    let same =
        |c, take| !(source.draws(take) || source == Source::Math) || channel(a, c) == channel(b, c);
    a == b
        || (a.depth == b.depth
            && rate(a) == rate(b)
            && a.seg_lp.lp() == b.seg_lp.lp()
            && same(0, FftSource::Ch1)
            && same(1, FftSource::Ch2))
}

/// The composite's CH2 spans while the FFT is on (the FFT replaces the CH2 trace): the plot columns
/// with a bin = `spans` of the trace rows, `lower` codes lower (`lanes_lower`), with the marker
/// tick in its column, the columns from half the sample rate on and those past the plot EMPTY.
/// Returns the marker column.
pub fn view_spans(trace: &Trace, f: &Fft, lower: u16, out: &mut [Span]) -> Option<usize> {
    let f = &Fft { ref_code: f.ref_code + lower, ..*f };
    let y = trace.rows(f);
    let m = marker(&y, trace.peak_column(f).map(|(_, c)| c), f);
    let shown = crate::fft::columns(f).shown();
    for (c, o) in out.iter_mut().enumerate() {
        *o = match m {
            Some((mc, tick)) if mc == c => tick,
            _ if c < shown => column_span(&y, c),
            _ => EMPTY,
        };
    }
    m.map(|(c, _)| c)
}

/// The config a kept / deferred result is DRAWN with: the trace-defining fields (window, source,
/// size, zoom, mode, avg k, start) stay those the result was taken with (`captured`), while marker,
/// peaks, unit, ref and gain come from the current view config: none of those five restarts the
/// trace (`restarts`) or needs a new FFT. `current` None or off = `captured`.
/// The label has a change of one of them at once, also while no run finishes. The frame follows it
/// by the redraw of `TakeRunner::follow_view` (`fpgamap/src/take_run/fft_state.rs`), for each of
/// marker, peaks, unit, ref_code and gain: `ViewState::set` there compares these five.
pub fn drawn_cfg(captured: &Fft, current: Option<&Fft>) -> Fft {
    match current.filter(|c| c.on) {
        Some(c) => {
            let Fft { marker, peaks, unit, ref_code, gain, .. } = *c;
            Fft { marker, peaks, unit, ref_code, gain, ..*captured }
        }
        None => *captured,
    }
}

/// A key of everything that shapes the trace drawn with `drawn_cfg(captured, current)`: two configs
/// of one key draw the same record the same way. dBV (its effect on the trace is `lanes_lower`),
/// the CH1+CH2 turn and the peak table are not in it: the tips go out of the held picture.
/// Two successive views with the same 32 bits would keep the old trace on the screen (no hold
/// restart); the device check over a list of set-ups found no such pair.
#[inline(never)] // two callers in fast flash, once per finished frame: size over speed
#[cfg_attr(target_os = "none", optimize(size))]
pub fn drawn_key(captured: &Fft, current: Option<&Fft>) -> u32 {
    let f = drawn_cfg(captured, current);
    let trace = f.window as u32
        | u32::from(f.source.option()) << 2
        | (f.size as u32) << 4
        | u32::from(f.zoom.min(3)) << 7
        | (f.mode as u32) << 9
        | u32::from(f.avg_k.min(AVG_K_MAX)) << 11
        | u32::from(f.unit.is_linear()) << 14
        | u32::from(f.marker) << 15
        | u32::from(f.start_bin) << 16;
    let level = u32::from(f.ref_code) | (f.gain & 0x1_FFFF) << 12;
    (trace.wrapping_mul(0x9E37_79B1).rotate_left(16) ^ level).wrapping_mul(0x9E37_79B1)
}

/// How far each lane of the view `f` of the setup `s` is drawn lower, in power codes: in dBV the
/// spectra stand on the axis of `dbv_top_tenths`, with CH1+CH2 both on that of the channel with the
/// higher full-scale level (V/div and probe factor `probe`), so equal voltages have equal height.
/// 0 in another Unit and of Math (no volt scale); a lane without a spectrum has the value of the
/// other.
#[inline(never)] // once per finished frame: size over speed
#[cfg_attr(target_os = "none", optimize(size))]
pub fn lanes_lower(f: &Fft, s: &Setup, probe: [u16; 2]) -> [u16; 2] {
    let lanes = match f.source {
        _ if f.unit != Unit::DbV => return [0; 2],
        Source::Math => return [0; 2],
        Source::Both { .. } if s.ch[0].on && s.ch[1].on => [0, 1],
        Source::Both { .. } if s.ch[1].on => [1; 2],
        Source::Ch2 => [1; 2],
        _ => [0; 2],
    };
    let level = lanes.map(|c: usize| level_offset_tenths(s.ch[c].range, probe[c]));
    let top = dbv_top_tenths(level[0].max(level[1]));
    // 64 codes per 3.0103 dB = 2177 / 1024 codes per tenth of a dB
    level.map(|l| (((top - l) * 2177) >> 10) as u16)
}

/// The composite's lanes 0 and 1 of a CH1+CH2 view: lane i = the spectrum of trace i in its own
/// channel colour, `lower[i]` codes lower (`lanes_lower`), EMPTY while that channel is off or its
/// trace has no run yet. The peak marker (one marker) is on the first shown lane. Returns the
/// marker column.
pub fn view_spans_both(
    traces: &[Trace; 2],
    f: &Fft,
    ch_on: [bool; 2],
    lower: [u16; 2],
    out: &mut [[Span; crate::spans::SPAN_COLS]; 2],
) -> Option<usize> {
    let shown = [0, 1].map(|i| ch_on[i] && traces[i].is_valid());
    let first = first_shown(traces, f, ch_on);
    let mut marker = None;
    for (i, lane) in out.iter_mut().enumerate() {
        if !shown[i] {
            lane.fill(EMPTY);
            continue;
        }
        let marker_here = f.marker && i == first;
        let m = view_spans(&traces[i], &Fft { marker: marker_here, ..*f }, lower[i], lane);
        marker = marker.or(m);
    }
    marker
}

/// The rows the peak table of the view `f` has for each trace: `ROWS` of the one shown spectrum,
/// `ROWS_OF_TWO` of each with both shown.
#[inline(never)] // one copy: the spans and the label
#[cfg_attr(target_os = "none", optimize(size))]
pub fn table_rows(traces: &[Trace; 2], f: &Fft, ch_on: [bool; 2]) -> [usize; 2] {
    let ch1 = !f.source.is_both() || (ch_on[0] && traces[0].is_valid());
    let ch2 = f.source.is_both() && ch_on[1];
    match (ch1, ch2) {
        (true, true) if traces[1].is_valid() => [ROWS_OF_TWO; 2],
        (false, true) => [0, ROWS],
        _ => [ROWS, 0],
    }
}

/// The trace with the marker and the cursor lines, the first with rows in the peak table: CH1's,
/// CH2's only in a CH1+CH2 view with CH1 off or without a run and CH2 on.
pub fn first_shown(traces: &[Trace; 2], f: &Fft, ch_on: [bool; 2]) -> usize {
    usize::from(table_rows(traces, f, ch_on)[0] == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fft::{Source, Window};
    use crate::fft_mcu::Fold;

    /// The run peak of a test that has none (`Run::peak_dbfs` of an empty spectrum).
    const NO_BIN: Peak = Peak::NONE;

    /// A run peak in column `c` of the whole 16K span (8192 bins).
    fn peak_in(c: usize) -> Peak {
        Peak { bin: crate::fft::columns(&Fft::default()).first_bin(c) as u16 + 1, code: 0, fine: 0 }
    }

    fn fft(window: Window, ref_code: u16, gain: u32, linear: bool) -> Fft {
        let unit = if linear { Unit::Linear } else { Unit::Db };
        Fft { window, ref_code, gain, unit, marker: true, ..Fft::default() }
    }

    #[test]
    fn lin_t_matches_f64() {
        for (f, &t) in LIN_T.iter().enumerate() {
            assert_eq!(f64::from(t), (4096.0 * 2f64.powf(-(f as f64) / 128.0)).round(), "f {f}");
        }
    }

    /// dB rows vs the f64 map: floor((code - ref) x gain / 2^16) clamped, the same reference in
    /// every window.
    #[test]
    fn db_rows() {
        for (win, gain) in
            [(Window::Rect, 1u32 << 16), (Window::Hann, 0x0_8000), (Window::FlatTop, 0x1_4CCD)]
        {
            let f = fft(win, 3000, gain, false);
            let r = 3000;
            for code in (0..=CODE_MAX).step_by(7) {
                let want =
                    (f64::from(code - r) * f64::from(gain) / 65536.0).floor().clamp(-101.0, 99.0);
                assert_eq!(f64::from(row(code, &f)), want, "{win:?} code {code}");
            }
            assert_eq!(row(r, &f), 0);
        }
    }

    /// Linear rows vs floor(4096 x 2^(-(ref - code)/128) x gain / 2^16): within 1 row (LIN_T
    /// rounding + the shift); above the ref = full (4096).
    #[test]
    fn linear_rows() {
        let gain = 199 * 16; // 4096 x gain >> 16 = 199 rows at the ref
        let f = fft(Window::Hann, 2500, gain, true);
        for code in 0..=CODE_MAX {
            let e = f64::from(2500 - code);
            let lin = if e < 0.0 { 4096.0 } else { 4096.0 * 2f64.powf(-e / 128.0) };
            // >> 16 floors, as the FPGA
            let want = (lin * f64::from(gain) / 65536.0).floor().min(199.0) - 100.0;
            assert!(
                (f64::from(row(code, &f)) - want).abs() <= 1.0,
                "code {code}: {} vs {want:.2}",
                row(code, &f)
            );
        }
        assert_eq!(row(2500, &f), 99);
        assert_eq!(row(2500 - 13 * 128, &f), -100);
    }

    fn cols(v: i16) -> [i16; COLUMNS] {
        [v; COLUMNS]
    }

    /// Average: the state follows s += (c - s) / 2^k as the f64 recursion within 1/16 code per step
    /// (floor); k above AVG_K_MAX acts as AVG_K_MAX; first run = c; restart = c again.
    #[test]
    fn average_tracks_f64() {
        for k in 0..=AVG_K_MAX {
            let mut t = Trace::new();
            let mut want = 1000.0f64;
            t.update(&cols(1000), Mode::Average, k, NO_BIN);
            assert_eq!(t.code(0), 1000);
            for i in 0..40 {
                let c = if i < 20 { 2000 } else { 1500 };
                t.update(&cols(c), Mode::Average, k, NO_BIN);
                want += (f64::from(c) - want) / 2f64.powi(i32::from(k));
                let got = f64::from(t.s[5]) / 16.0;
                assert!(
                    (got - want).abs() <= f64::from(i + 1) / 16.0 + 1e-9,
                    "k {k} step {i}: {got} vs {want}"
                );
            }
            t.restart();
            t.update(&cols(300), Mode::Average, k, NO_BIN);
            assert_eq!(t.code(299), 300);
        }
    }

    /// The Average mode (k 3, the menu's) over 32 runs of noisy columns has a smaller column spread
    /// than Normal of the same runs, and a k above the state's fraction bits acts as AVG_K_MAX.
    #[test]
    fn average_has_smaller_spread_than_normal() {
        let mut x = 12345u32;
        let mut noise = move || {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            1000 + ((x >> 16) % 201) as i16 - 100
        };
        let (mut avg, mut norm) = (Trace::new(), Trace::new());
        for _ in 0..32 {
            let mut c = [0i16; COLUMNS];
            c.iter_mut().for_each(|v| *v = noise());
            avg.update(&c, Mode::Average, 3, NO_BIN);
            norm.update(&c, Mode::Normal, 0, NO_BIN);
        }
        let spread = |t: &Trace| {
            let v: Vec<f64> = (0..COLUMNS).map(|c| f64::from(t.s[c]) / 16.0).collect();
            let m = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
        };
        assert!(
            spread(&avg) < spread(&norm) / 2.0,
            "average {} normal {}",
            spread(&avg),
            spread(&norm)
        );
        // a k above the fraction bits acts as AVG_K_MAX: the same inputs give the same state
        let (mut k4, mut k7) = (Trace::new(), Trace::new());
        let mut x = 777u32;
        for _ in 0..8 {
            let mut c = [0i16; COLUMNS];
            c.iter_mut().for_each(|v| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *v = 1000 + ((x >> 16) % 201) as i16;
            });
            k4.update(&c, Mode::Average, AVG_K_MAX, NO_BIN);
            k7.update(&c, Mode::Average, 7, NO_BIN);
        }
        assert!((0..COLUMNS).all(|c| k4.s[c] == k7.s[c]));
    }

    /// A trace keeps the peak of its own runs; a restart drops it.
    #[test]
    fn trace_peak_per_trace_and_restart() {
        let mut t = [Trace::new(), Trace::new()];
        assert_eq!(t[0].peak(), None);
        t[0].update(&[5; COLUMNS], Mode::Normal, 0, Peak { bin: 100, code: -64, fine: 0 });
        t[1].update(&[5; COLUMNS], Mode::Normal, 0, Peak { bin: 0, code: -1000, fine: 0 });
        assert_eq!(
            (t[0].peak(), t[1].peak()),
            (
                Some(Peak { bin: 100, code: -64, fine: 0 }),
                Some(Peak { bin: 0, code: -1000, fine: 0 })
            )
        );
        t[0].restart();
        assert_eq!((t[0].peak(), t[1].peak().is_some()), (None, true));
    }

    /// A CH1+CH2 view draws trace 0 on lane 0 and trace 1 on lane 1; an off channel or a trace
    /// restarted (no run yet) gives an EMPTY lane; the one marker sits on the first shown lane.
    #[test]
    fn both_lanes_and_one_marker() {
        let f = Fft { source: Source::Both { next_ch2: false }, marker: true, ..Fft::default() };
        let mut t = [Trace::new(), Trace::new()];
        let mut c0 = cols(500);
        c0[10] = 900;
        t[0].update(&c0, Mode::Normal, 0, peak_in(10));
        t[1].update(&cols(700), Mode::Normal, 0, peak_in(20));
        let mut out = [[EMPTY; crate::spans::SPAN_COLS]; 2];
        let m = view_spans_both(&t, &f, [true, true], [0; 2], &mut out);
        assert_eq!(m, Some(10));
        let mut want0 = [EMPTY; crate::spans::SPAN_COLS];
        let mut want1 = [EMPTY; crate::spans::SPAN_COLS];
        view_spans(&t[0], &f, 0, &mut want0);
        view_spans(&t[1], &Fft { marker: false, ..f }, 0, &mut want1);
        assert!(out[0] == want0 && out[1] == want1);
        assert_ne!(out[0][0], out[1][0]);
        // CH1 off: lane 0 EMPTY, the marker moves to lane 1 (its peak = column 20)
        let m = view_spans_both(&t, &f, [false, true], [0; 2], &mut out);
        assert!(out[0].iter().all(|s| *s == EMPTY) && out[1][0] != EMPTY);
        assert_eq!(m, Some(20));
        // both traces restarted by a view change (restarts): nothing shown
        t.iter_mut().for_each(Trace::restart);
        let _ = Trace::restart;
        view_spans_both(&t, &f, [true, true], [0; 2], &mut out);
        assert!(out.iter().all(|l| l.iter().all(|s| *s == EMPTY)));
    }

    /// The trace of an 8K FFT of a sine of `amp` codes at line 1000.
    fn trace_of_sine(f: &Fft, amp: f64) -> Trace {
        let sample = |i: usize| (amp * (core::f64::consts::TAU * i as f64 / 8.192).sin()).round();
        let pops: Vec<u16> = (0..8192).map(|i| u16::from(sample(i) as i8 as u8)).collect();
        let mut arena = Box::new([[0i16; 2]; crate::fft_mcu::M]);
        let mut lines = Lines::EMPTY;
        let mut run = Run::view(crate::take::FftSize::K8, f.window, Fold::default());
        for (i, chunk) in pops.chunks(2048).enumerate() {
            run.load(0, i * 2048, chunk, &mut arena);
        }
        for step in crate::take::ComputeStep::ALL {
            run.compute(0, step, &mut arena, &mut lines);
        }
        let mut trace = Trace::new();
        trace.update_from(&run, &lines, f);
        trace
    }

    /// In dBV the top grid line stands on a multiple of 10 dBV at every V/div and probe factor,
    /// alone and beside another channel, less than 10 dB above the higher full-scale level: else
    /// the numbers at the grid lines are not the levels drawn there.
    #[test]
    fn the_grid_lines_of_dbv_are_round() {
        use crate::fft::dbv_top_tenths;
        let both = Source::Both { next_ch2: false };
        for (a, b) in (0..14).flat_map(|a| (0..14).map(move |b| (a, b))) {
            for (i, source) in [Source::Ch1, Source::Ch2, both].into_iter().enumerate() {
                for probe in [[1, 1], [10, 1], [1, 100], [1000, 10]] {
                    let f = Fft { on: true, source, unit: Unit::DbV, ..Fft::default() };
                    let mut s = Setup::default();
                    ((s.ch[0].on, s.ch[0].range), (s.ch[1].on, s.ch[1].range)) =
                        ((true, a), (true, b));
                    let level =
                        [level_offset_tenths(a, probe[0]), level_offset_tenths(b, probe[1])];
                    let highest = [level[0], level[1], level[0].max(level[1])][i];
                    let top = dbv_top_tenths(highest);
                    assert!(top % 100 == 0 && (0..100).contains(&(top - highest)), "{highest}");
                    let lower = lanes_lower(&f, &s, probe);
                    // a view of one spectrum draws it from the first lane
                    let lanes = [&level[..1], &level[1..], &level[..]][i];
                    for (lower, level) in lower.into_iter().zip(lanes) {
                        let tenths = f64::from(lower) * 30.103 / 64.0;
                        let want = f64::from(top - level);
                        assert!(
                            (tenths - want).abs() < 0.6,
                            "{source:?} {a} {b} {probe:?}: {tenths} {want}"
                        );
                    }
                }
            }
        }
        // Math has no volt scale
        let math = Fft { source: Source::Math, unit: Unit::DbV, ..Fft::default() };
        assert_eq!(lanes_lower(&math, &Setup::default(), [1; 2]), [0; 2]);
    }

    /// The same 1 Vpp sine on CH1 at 500 mV/div and on CH2 at 1 V/div or 100 mV/div with a 10X
    /// probe: in dBV both peaks have one height, as both levels read -9 dBV, on an axis that begins
    /// at the next 10 dBV above the higher full-scale level. In dB no lane moves.
    #[test]
    fn equal_voltages_have_equal_height_in_dbv() {
        let source = Source::Both { next_ch2: false };
        let dbv = Fft { on: true, source, unit: Unit::DbV, ..Fft::default() };
        let t = [trace_of_sine(&dbv, 25.0), trace_of_sine(&dbv, 12.5)];
        for (range, probe) in [(10, [1, 1]), (7, [1, 10])] {
            let mut s = Setup::default();
            ((s.ch[0].on, s.ch[0].range), (s.ch[1].on, s.ch[1].range)) = ((true, 9), (true, range));
            let lower = lanes_lower(&dbv, &s, probe);
            let mut out = [[EMPTY; crate::spans::SPAN_COLS]; 2];
            view_spans_both(&t, &dbv, [true; 2], lower, &mut out);
            let top = |lane: &[Span]| lane[..COLUMNS].iter().map(|s| s.top).max().unwrap();
            let tops = [top(&out[0]), top(&out[1])];
            assert!(tops[0].abs_diff(tops[1]) <= 1, "peak tops {tops:?}");
            assert_eq!(lanes_lower(&Fft { unit: Unit::Db, ..dbv }, &s, probe), [0; 2]);
        }
    }

    /// Five rows of the one shown spectrum, three of each of two; the table, the marker and the
    /// cursor lines never stand on a channel that is off or has no run beside one that has.
    #[test]
    fn the_table_has_rows_of_the_shown_spectra() {
        let both = Fft { source: Source::Both { next_ch2: false }, ..Fft::default() };
        let mut run = Trace::new();
        run.update(&cols(500), Mode::Normal, 0, peak_in(100));
        let (none, ch1, two) =
            ([Trace::new(), Trace::new()], [run.clone(), Trace::new()], [run.clone(), run]);
        for (traces, on, want) in [
            (&two, [true, true], [3, 3]),
            (&two, [true, false], [5, 0]),
            (&two, [false, true], [0, 5]),
            (&ch1, [true, true], [5, 0]),
            (&none, [true, false], [5, 0]),
            (&none, [true, true], [0, 5]),
        ] {
            assert_eq!(table_rows(traces, &both, on), want, "{on:?}");
            assert_eq!(first_shown(traces, &both, on), usize::from(want[0] == 0), "{on:?}");
        }
        assert_eq!(table_rows(&two, &Fft::default(), [true, true]), [5, 0], "one spectrum");
    }

    /// With CH1+CH2 the turn (`Source::Both::next_ch2`) alternates per finished run and is no trace
    /// setting; the other source switches (and the CH1+CH2 option itself) restart.
    #[test]
    fn turn_is_no_trace_setting() {
        let a = Fft { source: Source::Both { next_ch2: false }, ..Fft::default() };
        let b = a.next_turn();
        assert!(
            b.source == Source::Both { next_ch2: true }
                && !restarts(&a, &b)
                && !restarts(&b, &b.next_turn())
        );
        assert!(restarts(&a, &Fft { source: Source::Ch1, ..a }));
        assert!(restarts(
            &Fft { source: Source::Ch1, ..Fft::default() },
            &Fft { source: Source::Ch2, ..Fft::default() }
        ));
    }

    /// Two sources that do not restart the trace (`restarts` false) draw the same finished takes
    /// (the take-run keeps its trace across them), for every pair of `Source` values and every
    /// `FftSource`.
    #[test]
    fn no_restart_means_same_draws() {
        use crate::take::FftSource;
        let all = [
            Source::Ch1,
            Source::Ch2,
            Source::Math,
            Source::Both { next_ch2: false },
            Source::Both { next_ch2: true },
        ];
        let mut quiet = 0;
        for a in all {
            for b in all {
                let (fa, fb) =
                    (Fft { source: a, ..Fft::default() }, Fft { source: b, ..Fft::default() });
                if !restarts(&fa, &fb) {
                    quiet += 1;
                    for t in [FftSource::Ch1, FftSource::Ch2, FftSource::Math] {
                        assert_eq!(a.draws(t), b.draws(t), "{a:?} -> {b:?}, {t:?}");
                    }
                }
            }
        }
        assert_eq!(quiet, 5 + 2, "5 identical pairs plus the two CH1+CH2 turns");
    }

    /// A held spectrum of Math is of both channels, and Invert changes the signal: held over either
    /// change, Average and Max hold would show levels that signal never had.
    #[test]
    fn the_signal_of_math_is_of_both_channels() {
        let a = Setup::default();
        let mut b = a;
        b.ch[1].invert = true;
        let same = [Source::Ch1, Source::Ch2, Source::Math].map(|s| same_signal(s, &a, &b));
        assert_eq!(same, [true, false, false]);
    }

    /// Max hold keeps the column maximum; normal follows; negative / over-range codes clamp to 0 /
    /// 4095.
    #[test]
    fn max_hold_normal_clamp() {
        let mut t = Trace::new();
        let mut a = cols(100);
        a[7] = 900;
        t.update(&a, Mode::MaxHold, 0, NO_BIN);
        t.update(&cols(400), Mode::MaxHold, 0, NO_BIN);
        assert_eq!((t.code(7), t.code(8)), (900, 400));
        t.update(&cols(50), Mode::Normal, 0, NO_BIN);
        assert_eq!((t.code(7), t.code(8)), (50, 50));
        t.update(&cols(-4252), Mode::Normal, 0, NO_BIN);
        assert_eq!(t.code(0), 0);
        t.update(&cols(i16::MAX), Mode::Normal, 0, NO_BIN);
        assert_eq!(t.code(0), CODE_MAX);
    }

    /// Spans join neighbours; a level below the range is no line on the bottom row, and a peak
    /// falling to it ends there; the marker in the peak column, tick top + 8 clamped at 99; off or
    /// no peak -> None.
    #[test]
    fn spans_and_marker() {
        let mut y = [BELOW; COLUMNS];
        y[10] = 40;
        y[11] = 20;
        y[200] = 40;
        y[250] = 95;
        y[251] = 95;
        let s = |c| column_span(&y, c);
        let span = |top, bottom| Span { top, bottom };
        let want = [EMPTY, EMPTY, span(40, -100), span(40, 20), span(20, -100), EMPTY];
        assert_eq!([0, 9, 10, 11, 12, 13].map(s), want);
        let f = fft(Window::Hann, 0, 0, false);
        assert_eq!(marker(&y, Some(250), &f), Some((250, span(99, -100))));
        y[250] = 30;
        y[251] = 30;
        assert_eq!(marker(&y, Some(10), &f), Some((10, span(48, -100))));
        assert_eq!(marker(&y, Some(10), &Fft { marker: false, ..f }), None);
        assert_eq!(marker(&y, None, &f), None);
        assert_eq!(marker(&y, Some(100), &f), None, "a peak below the range has no tick");
    }

    /// The marker stands on the peak of the run: not on the first of the columns clipped at the top
    /// row and not on the DC lobe. No peak in the shown span: no marker.
    #[test]
    fn the_marker_is_on_the_peak_column() {
        let f = Fft { marker: true, ..fft(Window::Hann, 0, 1 << 16, false) };
        let mut cols = [0i16; COLUMNS];
        cols[0] = 3000; // DC
        cols[99..102].copy_from_slice(&[2000, 2500, 2000]);
        let mut t = Trace::new();
        let column = |t: &Trace, f: &Fft| view_spans(t, f, 0, &mut [EMPTY; 320]);
        t.update(&cols, Mode::Normal, 0, peak_in(100));
        assert_eq!(column(&t, &f), Some(100));
        assert_eq!(column(&t, &Fft { zoom: 2, start_bin: 4096, ..f }), None);
    }

    /// Composite CH2 spans: trace rows -> spans, marker tick in its column, EMPTY past the plot;
    /// restart rule.
    #[test]
    fn view_spans_and_restart() {
        let f = Fft { ref_code: 0, gain: 1 << 16, marker: true, ..Fft::default() };
        let mut cols = [0i16; COLUMNS];
        cols[7] = 50;
        cols[8] = 20;
        let mut t = Trace::new();
        t.update(&cols, Mode::Normal, 0, peak_in(7));
        let mut out = [EMPTY; 320];
        assert_eq!(view_spans(&t, &f, 0, &mut out), Some(7));
        assert_eq!((out[0], out[6]), (Span { top: 0, bottom: 0 }, Span { top: 0, bottom: 0 }));
        assert_eq!(
            (out[7], out[8], out[9]),
            (
                Span { top: 58, bottom: 0 },
                Span { top: 50, bottom: 20 },
                Span { top: 20, bottom: 0 }
            )
        );
        // zoom x1: half the sample rate is at column 250
        assert!(out[..250].iter().all(|s| *s != EMPTY) && out[250..].iter().all(|s| *s == EMPTY));
        let zoomed = Fft { zoom: 1, start_bin: 8191, ..f };
        view_spans(&t, &zoomed, 0, &mut out);
        assert!(out[..300].iter().all(|s| *s != EMPTY) && out[300..].iter().all(|s| *s == EMPTY));
        view_spans(&t, &f, 0, &mut out);
        assert_eq!(view_spans(&t, &Fft { marker: false, ..f }, 0, &mut out), None);
        assert_eq!(out[7], Span { top: 50, bottom: 0 });
        for g in [
            Fft { marker: false, ..f },
            Fft { unit: Unit::Linear, ..f },
            Fft { ref_code: 9, gain: 5, ..f },
        ] {
            assert!(!restarts(&f, &g), "{g:?}");
        }
        for g in [
            Fft { on: true, ..f },
            Fft { window: Window::Rect, ..f },
            Fft { source: Source::Ch2, ..f },
            Fft { size: crate::fft::Size::K4, ..f },
            Fft { size: crate::fft::Size::K8, ..f },
            Fft { zoom: 1, ..f },
            Fft { mode: Mode::Average, ..f },
            Fft { avg_k: 2, ..f },
            Fft { start_bin: 1, ..f },
        ] {
            assert!(restarts(&f, &g), "{g:?}");
        }
    }

    /// A kept / deferred result is drawn with the CURRENT marker, linear / dB, ref and gain (one
    /// test per field); the trace-defining fields stay those of the capture.
    fn kept_cols() -> Trace {
        let mut cols = [0i16; COLUMNS];
        for (c, v) in cols.iter_mut().enumerate() {
            *v = 1500 + (c as i16 * 7) % 400;
        }
        cols[120] = 2400;
        let mut t = Trace::new();
        t.update(&cols, Mode::Normal, 0, peak_in(120));
        t
    }

    fn base_cfg() -> Fft {
        Fft {
            on: true,
            window: Window::Hann,
            marker: true,
            unit: Unit::Db,
            ref_code: 2500,
            gain: 0x1_0000,
            ..Fft::default()
        }
    }

    /// Draw `captured` with `current` and compare with a fresh draw by the current config (what a
    /// new FFT would show).
    fn check_current(captured: Fft, current: Fft) {
        let t = kept_cols();
        let (mut kept, mut fresh) = ([EMPTY; 320], [EMPTY; 320]);
        let m_kept = view_spans(&t, &drawn_cfg(&captured, Some(&current)), 0, &mut kept);
        let m_fresh = view_spans(&t, &current, 0, &mut fresh);
        assert_eq!(m_kept, m_fresh);
        assert!(kept == fresh, "spans differ from the current-config draw");
        // the premise: the capture's own draw differs (the test can fail)
        let mut old = [EMPTY; 320];
        let m_old = view_spans(&t, &captured, 0, &mut old);
        assert!(
            m_old != m_fresh || old != fresh,
            "capture and current draw equal: the field has no visible effect"
        );
    }

    #[test]
    fn kept_draw_takes_marker_from_current() {
        let a = base_cfg();
        check_current(a, Fft { marker: false, ..a });
        check_current(Fft { marker: false, ..a }, a);
    }

    #[test]
    fn kept_draw_takes_linear_from_current() {
        let a = base_cfg();
        check_current(a, Fft { unit: Unit::Linear, ..a });
        check_current(Fft { unit: Unit::Linear, ..a }, a);
    }

    #[test]
    fn kept_draw_takes_ref_from_current() {
        let a = base_cfg();
        check_current(a, Fft { ref_code: 2200, ..a });
    }

    #[test]
    fn kept_draw_takes_gain_from_current() {
        let a = base_cfg();
        check_current(a, Fft { gain: 0x0_8000, ..a });
    }

    /// Trace-defining fields of the current config never leak into a kept draw; no current config =
    /// the capture.
    #[test]
    fn kept_draw_keeps_capture_for_the_rest() {
        let a = base_cfg();
        let cur = Fft {
            window: Window::FlatTop,
            mode: Mode::MaxHold,
            avg_k: 3,
            zoom: 2,
            start_bin: 40,
            marker: false,
            ..a
        };
        let d = drawn_cfg(&a, Some(&cur));
        assert_eq!(
            (d.window, d.mode, d.avg_k, d.zoom, d.start_bin, d.marker),
            (a.window, a.mode, a.avg_k, a.zoom, a.start_bin, false)
        );
        assert_eq!(drawn_cfg(&a, None), a);
    }
}
