//! The offset of a tone from its line (`Peak::fine`) and how far the line is below the tone, for
//! every line that may be a peak (`Tone`): from the levels of the line and of its two neighbours,
//! by the shape of the window's main lobe. The 16K take has its even lines in read 0 and its odd
//! ones in read 1, in one arena: read 0 leaves the level of the even line beyond the strongest one
//! of each column (`Lines::beside`), so an odd line has both its neighbours. Formulas:
//! `docs/developer/45-fft.md`, section "Peak and labels".

use super::bins::{code_of, line_slot, log2_of_parts, pf_log2_parts, slot_get};
use super::{
    BESIDE_DC, COLUMNS, Columns, FLOOR_CODE, FftSize, LEVELS, LOAD_SHIFT_8K, LOAD_SHIFT_16K_READ1,
    Lines, M, Run, Strongest,
};
use crate::fft::{FINE_PER_LINE, Window};
use crate::fft_peaks::NOISE_CODES;
use crate::fft_view::amplitude;

/// The largest offset an i8 holds to both sides.
const MOST_FINE: i32 = FINE_PER_LINE as i32 - 1;
/// The strongest line of a flat lobe is at most this far from its tone (0.59 line): the lobe is so
/// flat that a line a little more than half a line away may read as high as the nearer one.
const MOST_FINE_FLAT: i32 = 76;
/// A neighbour more than this many codes (94 dB) below its line has no power.
const NO_POWER: i32 = 2000;
/// Steps of a packed `FarLine` (`FarLine::step`) that stand for the level of the column's line.
const FAR_EVEN: i32 = 64;
/// With Hann a neighbour this many codes (6 dB) or more below its line has no tone at its side: a
/// tone on its line has both neighbours there.
const HANN_HALF: i16 = 128;
/// With Rect a neighbour less than this many codes (9.5 dB) below its line has the tone at its
/// side: a tone between two lines leaves the line behind it at least so far below its strongest
/// one.
const RECT_THIRD: i32 = 203;
/// `Lines::beside` of a column read 0 kept no `FarLine` for.
const FAR_NOT_KNOWN: u8 = 0;
/// Added in `Lines::beside` to the rise of a tone (at most 82) when it is of the right column, and
/// to the level of a `FarLine` (at most 127 steps) when it is the upper line.
const RIGHT: u8 = 128;

/// Where the tone of a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tone {
    /// `Peak::fine`.
    pub fine: i8,
    /// The power codes the tone is above its line.
    pub rise: u8,
}

impl Tone {
    /// On its line, or not known.
    pub(crate) const ON_LINE: Tone = Tone { fine: 0, rise: 0 };

    /// The tone of a line whose neighbours are `below` and `above` codes lower than it.
    fn of(win: Window, below: i32, above: i32) -> Tone {
        if below.max(above) > NO_POWER {
            return Tone::ON_LINE;
        }
        if win == Window::FlatTop {
            // its lobe is flat: the line has the level of the tone
            let fine = ((below - above) * 145 + 32) >> 6;
            return Tone { fine: fine.clamp(-MOST_FINE_FLAT, MOST_FINE_FLAT) as i8, rise: 0 };
        }
        // a neighbour above the peak is a tone outside the shown span, or half a line away
        let [near, far] = [below.min(above), below.max(above)].map(|codes| amplitude(codes.max(0)));
        // The offset by each neighbour. They agree for one tone; a second tone close by moves them
        // apart, and the smaller one keeps the level from rising by a tone that is not there.
        let away = offset_towards(win, near).max(0);
        // one step: the stored far level is rounded (`FarLine`)
        let by_far = 1 - offset_towards(win, if win == Window::Hann { far } else { -far });
        let fine = if above < below { away } else { -away };
        Tone { fine: fine as i8, rise: rise_of(win, away.min(by_far).max(0)) }
    }

    /// The tone of a line of which one neighbour alone is known, `near` codes lower than it. With
    /// Hann the level of that one falls all the way from a tone at its side to one at the other
    /// side. With Rect a low level is that of a tone at either side: the tone is not known.
    fn of_one(win: Window, near: i32, is_below: bool) -> Tone {
        let is_known = match win {
            Window::Hann => true,
            Window::Rect => near < RECT_THIRD,
            Window::FlatTop => false,
        };
        if !is_known {
            return Tone::ON_LINE;
        }
        // a tone more than half a line away has another strongest line
        let towards = offset_towards(win, amplitude(near.max(0))).max(-(FINE_PER_LINE as i32) / 2);
        let fine = if is_below { -towards } else { towards };
        Tone { fine: fine as i8, rise: rise_of(win, towards) }
    }
}

/// The offset of a tone towards a neighbour of the amplitude `neighbour`, by the main lobe of Hann
/// or Rect; below 0 = away from it. With Rect the neighbour behind the tone counts negative.
fn offset_towards(win: Window, neighbour: i32) -> i32 {
    let line = amplitude(0);
    let part = if win == Window::Hann { 2 * neighbour - line } else { neighbour };
    let sum = (line + neighbour).max(1);
    (part * FINE_PER_LINE as i32 + sum / 2).div_euclid(sum)
}

/// The power codes (at most 82) a tone is above its line, `offset` (at most half a line) from it:
/// the lobe falls by offset^2 x 5.6 dB (Hann) or 15.4 dB (Rect), within 0.08 dB.
fn rise_of(win: Window, offset: i32) -> u8 {
    ((offset * offset * if win == Window::Hann { 30 } else { 82 } + (1 << 11)) >> 12) as u8
}

/// What read 0 leaves of a column in `Lines::beside`: the stronger one of the even lines two below
/// and two above the strongest even one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FarLine {
    /// The power codes it is below the strongest even line, in whole `FarLine::step`.
    pub below: i32,
    /// It is the upper one of the two.
    pub is_upper: bool,
}

impl FarLine {
    /// Power codes of one step of the packed level, which holds 63 steps to both sides. Hann and
    /// Rect: 17.8 dB, and one tone has the two lines at most 14 dB apart. Flat top: 63 codes, and
    /// 34 already give `MOST_FINE_FLAT`; one code is 1/56 line there.
    pub(super) fn step(win: Window) -> i32 {
        if win == Window::FlatTop { 1 } else { 6 }
    }

    pub(super) fn pack(self, step: i32) -> u8 {
        let steps = (self.below + step * FAR_EVEN + step / 2) / step;
        steps.clamp(1, 127) as u8 + RIGHT * u8::from(self.is_upper)
    }

    pub(super) fn unpack(beside: u8, step: i32) -> Option<FarLine> {
        let below = step * (i32::from(beside % RIGHT) - FAR_EVEN);
        (beside != FAR_NOT_KNOWN).then_some(FarLine { below, is_upper: beside >= RIGHT })
    }
}

/// What the fold of the odd lines overwrites: of each column the strongest even line and its level.
pub(super) struct EvenLines {
    in_column: [u8; COLUMNS],
    levels: [i16; LEVELS],
}

/// The strongest line of a column.
#[derive(Clone, Copy)]
pub(crate) struct ColumnLine {
    pub bin: usize,
    /// Where the column has the level of its lines outside the DC lobe: in `levels` or in a trace.
    pub index: usize,
}

impl Run {
    /// The strongest line of column `c`; `in_column` = `Lines::in_column` of the run, `dc` =
    /// `Run::dc_lobe`.
    #[inline(never)] // one copy: size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    fn column_line(view: Columns, dc: usize, in_column: &[u8; COLUMNS], c: usize) -> ColumnLine {
        let first = view.first_bin(c);
        let index = if first < dc { BESIDE_DC } else { c };
        ColumnLine { bin: first + usize::from(in_column[c]), index }
    }

    /// The strongest line of column `c`, the offset of its tone (`Peak::fine`) and the column code
    /// of the tone, after the last read; `lines` = the run's. A tone between the lines of two
    /// columns is kept once, for the higher one of them in this run.
    pub(crate) fn tone(&self, view: Columns, lines: &Lines, c: usize) -> (ColumnLine, i8, i32) {
        let (kept, rise) = (lines.beside[c & !1] as i8, lines.beside[c | 1]);
        let of = (c & !1) + usize::from(rise / RIGHT);
        let dc = usize::from(self.dc_lobe());
        let [own, at] = [c, of].map(|c| Self::column_line(view, dc, &lines.in_column, c));
        let fine = (at.bin as i32 - own.bin as i32) * FINE_PER_LINE as i32 + i32::from(kept);
        let level = |line: ColumnLine| i32::from(self.levels[line.index]);
        // `Tone::ON_LINE` may be a tone that is not known: it is of its own line alone. Half a line
        // of the 8K take is a bin of the 16K view, one step more than an i8 holds.
        if (kept, rise % RIGHT) == (0, 0) || fine.abs() > FINE_PER_LINE as i32 + 1 {
            return (own, 0, level(own));
        }
        (own, fine.clamp(-MOST_FINE, MOST_FINE) as i8, level(at) + i32::from(rise % RIGHT))
    }

    /// The power of the line `line` of the take, which the read in `arena` holds, as a
    /// pseudo-float; 0 = none.
    #[inline(never)] // one copy: size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    fn power_of_line(&self, line: usize, arena: &[[i16; 2]; M]) -> u32 {
        // its output k, whether that is a mirrored one (`Run::post`)
        let (k, flip) = match (self.size, line % 4) {
            (FftSize::K8, _) => (line, 0),
            (FftSize::K16, 1) => (line / 4, 0),
            (FftSize::K16, 3) => (line / 4, M - 1),
            (FftSize::K16, _) => (line / 2, 0),
        };
        // the line at half the sample rate has no slot
        if k < M { slot_get(&arena[line_slot(k) ^ flip]) } else { 0 }
    }

    /// After the fold of 16K read 0: the `FarLine` of each column; it may be above the column's own
    /// line if it lies in the next column. A tone whose strongest line is an odd one has that line
    /// between these two. A column keeps none where its even lines tell nothing of a tone: below
    /// the noise of the record, and with Hann more than 6 dB below every line that may be a row of
    /// the peak table.
    #[inline(never)] // once per run: size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn keep_far(&self, arena: &[[i16; 2]; M], lines: &mut Lines) {
        let (view, base) = (self.shown_columns(), self.level_base(LOAD_SHIFT_8K));
        let (dc, noise) = (usize::from(self.dc_lobe()), i16::from(self.noise) * 16);
        let least = match self.win {
            Window::Hann => noise + NOISE_CODES as i16 - HANN_HALF,
            _ => noise,
        };
        let step = FarLine::step(self.win);
        for (c, beside) in lines.beside.iter_mut().enumerate() {
            // the level of a column is at least that of its lines outside the DC lobe
            if self.levels[c] < least {
                *beside = FAR_NOT_KNOWN;
                continue;
            }
            let ColumnLine { bin, index } = Self::column_line(view, dc, &lines.in_column, c);
            // below line 0 there is none, as above half the sample rate
            let [lower, upper] =
                [bin.wrapping_sub(2), bin + 2].map(|line| self.power_of_line(line, arena));
            let below = i32::from(self.levels[index]) - code_of_power(lower.max(upper), base);
            *beside = FarLine { below, is_upper: upper > lower }.pack(step);
        }
    }

    /// The folds of 16K read 1, and the tones of the run.
    #[inline(never)] // its frame holds `EvenLines`
    pub(super) fn post_odd(&mut self, arena: &[[i16; 2]; M], lines: &mut Lines) {
        let even = EvenLines { in_column: lines.in_column, levels: self.levels };
        self.fold_bins(arena, lines, 1, 0);
        self.fold_bins(arena, lines, 3, M - 1);
        self.find_tones(arena, lines, Some(&even));
    }

    /// After the last fold: the tone of the strongest line of every column that may be a row of the
    /// peak table, and the peak of the run: its strongest tone. A tone is on its line where the
    /// lobe is not the window's (a padded record), beside the DC lobe, and with 16K for an odd line
    /// without the strongest even one of its column beside it; there the peak stays the strongest
    /// line.
    #[inline(never)] // once per run: size over speed
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(super) fn find_tones(
        &mut self,
        arena: &[[i16; 2]; M],
        lines: &mut Lines,
        even: Option<&EvenLines>,
    ) {
        if self.samples < FftSize::K8.n() {
            lines.beside = Lines::EMPTY.beside;
            return;
        }
        let (view, dc) = (self.shown_columns(), usize::from(self.dc_lobe()));
        // a line of the 8K take is two of the 16K view; a bin of a smaller view is 2^`merged` lines
        let (halves, merged) = (u8::from(self.half_bins()), self.fold_shift());
        let shift = if even.is_some() { LOAD_SHIFT_16K_READ1 } else { LOAD_SHIFT_8K };
        let base = self.level_base(shift);
        // the least level of a row of the peak table
        let clear = i16::from(self.noise) * 16 + NOISE_CODES as i16;
        let step = FarLine::step(self.win);
        // the level of the strongest tone so far
        let mut top = i32::MIN;
        for pair in 0..COLUMNS / 2 {
            // the level of a column is at least that of its lines outside the DC lobe
            if self.levels[2 * pair].max(self.levels[2 * pair + 1]) < clear {
                (lines.beside[2 * pair], lines.beside[2 * pair + 1]) = (0, 0); // `Tone::ON_LINE`
                continue;
            }
            // The one of the two columns that may be a peak: two peaks never touch. It is the
            // higher one, the left one of equal ones. With both beside DC the left one is in the
            // lobe.
            let at =
                [2 * pair, 2 * pair + 1].map(|c| Self::column_line(view, dc, &lines.in_column, c));
            let [left, right] = at.map(|line| self.levels[line.index]);
            let is_right = right > left || at[0].index == at[1].index;
            let c = 2 * pair + usize::from(is_right);
            let ColumnLine { bin, index } = at[usize::from(is_right)];
            let level = i32::from(self.levels[index]);
            let mut tone = Tone::ON_LINE;
            // the bin's strongest line
            let first = (bin << merged) >> halves;
            let line = (first..first + (1 << merged))
                .max_by_key(|&line| self.power_of_line(line, arena))
                .unwrap_or(first);
            if line > self.dc_bins_8k() {
                let lower = |line| level - code_of_power(self.power_of_line(line, arena), base);
                tone = match even.filter(|_| line % 2 == 1) {
                    None => Tone::of(self.win, lower(line - 1), lower(line + 1)),
                    Some(even) => {
                        let near = level - i32::from(even.levels[index]);
                        let first = bin - usize::from(lines.in_column[c]);
                        let ahead = (first + usize::from(even.in_column[c])).wrapping_sub(line);
                        // the odd line is above the even one, or below it
                        let is_upper = ahead == usize::MAX;
                        match FarLine::unpack(lines.beside[c], step) {
                            Some(far) if ahead == 1 || is_upper => {
                                let beyond = near + far.below;
                                match (far.is_upper == is_upper, is_upper) {
                                    // a far line at the other side of the even one is of a second
                                    // tone
                                    (false, _) => Tone::of_one(self.win, near, is_upper),
                                    (true, true) => Tone::of(self.win, near, beyond),
                                    (true, false) => Tone::of(self.win, beyond, near),
                                }
                            }
                            _ => Tone::ON_LINE,
                        }
                    }
                };
            }
            // in 1 / `FINE_PER_LINE` bin of the view
            let fine = (line - first) as i32 * FINE_PER_LINE as i32 + i32::from(tone.fine);
            let fine = (((fine << halves) + (1 << merged >> 1)) >> merged)
                .clamp(-MOST_FINE, MOST_FINE) as i8;
            lines.beside[2 * pair] = fine as u8;
            lines.beside[2 * pair + 1] = tone.rise + RIGHT * u8::from(is_right);
            // The peak of the run is its strongest tone, the lowest one of equal ones: the first
            // row of the peak table. A column with lines of the DC lobe alone has none, and the
            // level of the lobe tells nothing of the line beside it.
            let of_tone = level + i32::from(tone.rise);
            if bin >= dc && of_tone > top && level >= i32::from(clear) {
                top = of_tone;
                // 1 code = 2^10 of the Q16 level
                self.peak = Some(Strongest { bin: bin as u16, fine, level: level << 10 });
                self.rise = tone.rise;
            }
        }
    }
}

/// The column code of the line power `e` (pseudo-float; 0 = none); `base` = `Run::level_base` of
/// the read that has the line.
fn code_of_power(e: u32, base: i32) -> i32 {
    match e {
        0 => i32::from(FLOOR_CODE),
        e => {
            let (msb, m) = pf_log2_parts(e);
            i32::from(code_of(log2_of_parts(msb, m) + base))
        }
    }
}
