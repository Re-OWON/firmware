//! The texts of the spectrum view (`SpectrumTexts`): the FFT label and the readout of the cursor
//! lines on the spectrum, made before the bands of a pass, drawn by each of them.
use super::*;
use crate::Code;
use crate::draw::{Area, CELL_H, text_width};
use crate::fft_label::{Block, LEFT_NUMBERS, LabelPart, LabelText, Line, Notice};

/// The FFT view of a pass and its texts. `update` runs once per pass, before the bands: the inputs
/// repeat pass after pass, and only changed ones build the label (u64 divisions) and its lines.
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub struct SpectrumTexts {
    /// What the texts are of; None = the FFT has never been set.
    inputs: Option<LabelInputs>,
    label: LabelText,
    readout: [Line; 3],
    /// The inks of the cursor lines A and B; None = no lines on the spectrum, no readout.
    readout_inks: Option<[Code; 2]>,
    changes: Changes,
}

/// Rows of a tip that show: its colour is seen, and a level that wavers stays in view.
const TIP_ROWS: i32 = 6;

/// Columns kept free between a level at the left edge and the number of a peak right of it: nearer,
/// "-10" and "1" are read as -101.
const LEVEL_GAP: i32 = 6;

/// The width of every digit.
const DIGIT_W: i32 = crate::face::FACE_S.width_bound("1");

/// `SpectrumTexts::tips`; the last one is always None.
type Tips = [Option<(i32, i32)>; fft_label::TABLE_LINES + 1];

/// How often each part of the picture changed, for the comparison of two passes (`Drawn`); the
/// counts of two `SpectrumTexts` do not compare.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    /// `LabelPart::All`.
    pub(super) label: u16,
    /// `LabelPart::Body`.
    pub(super) body: u16,
    /// The readout of the cursor lines: its texts or inks, or whether there is one.
    pub(super) readout: u16,
    /// `LabelText::numbers`.
    pub(super) ranks: u16,
    /// The bands of the numbers at the peaks and of those at the left edge that are not in place.
    pub(super) rank_bands: crate::BandMask,
}

impl SpectrumTexts {
    /// Become the texts of `fft` at the shown setup and probes.
    #[inline(never)] // its own stack frame, beside the pass's `Screen`
    pub fn update(&mut self, shown: &Setup, probe: [Probe; 2], fft: &FftShown) {
        let inputs = LabelInputs::new(shown, probe, fft);
        let same = match (&self.inputs, &inputs) {
            (Some(old), Some(new)) => old == new,
            (old, new) => old.is_none() && new.is_none(),
        };
        if !same {
            self.renew(inputs);
        }
    }

    /// The texts of `new` as the pass after `self` has them.
    #[cfg(test)]
    pub(crate) fn then(&self, new: &SpectrumTexts) -> SpectrumTexts {
        let mut t = self.clone();
        t.renew(new.inputs);
        t
    }

    #[inline(never)] // its own frame, only with changed inputs
    #[cfg_attr(target_os = "none", optimize(size))]
    fn renew(&mut self, inputs: Option<LabelInputs>) {
        self.inputs = inputs;
        let numbers = self.label.numbers();
        let label = self.inputs.as_ref().and_then(fft_label_of);
        let count = match self.label.set(label.as_ref()) {
            Some(LabelPart::All) => Some(&mut self.changes.label),
            Some(LabelPart::Body) => Some(&mut self.changes.body),
            None => None,
        };
        if let Some(count) = count {
            *count = count.wrapping_add(1);
        }
        let (mut width, mut inks, mut changed) = (0, None, false);
        if let Some(lines) = self.inputs.as_ref().and_then(|i| i.cursors.as_ref()) {
            for (slot, line) in self.readout.iter_mut().zip(cursor::spectrum_readouts(lines)) {
                width = width.max(text_width(line.as_str()));
                changed |= fft_label::renew(slot, line);
            }
            inks = Some([lines[0].ink, lines[1].ink]);
        }
        if changed || self.readout_inks != inks {
            self.readout_inks = inks;
            self.changes.readout = self.changes.readout.wrapping_add(1);
        }
        self.place(width);
        if self.label.numbers() != numbers {
            self.changes.ranks = self.changes.ranks.wrapping_add(1);
        }
    }

    /// The column and the row of the tip of each line of the table; None = no tip in the plot. A
    /// tip beside or above the axis numbers counts at `ROW_TOP`, where its number can stand.
    #[inline(always)] // one caller
    fn tips(&self) -> Tips {
        let mut tips = Tips::default();
        if let Some(LabelInputs { table: Some(t), notice: None, .. }) = &self.inputs {
            for (slot, (column, tip)) in tips.iter_mut().zip(t.table.tips()) {
                *slot = tip.map(|tip| {
                    let row = cursor::ROW_MIN + i32::from(tip);
                    (cursor::COL_MIN + column as i32, row.max(fft_label::ROW_TOP))
                });
            }
        }
        tips
    }

    /// Place the box and the numbers of the table; the cursor readout is `readout` columns wide
    /// (0 = none).
    #[inline(never)] // its own frame, only with changed inputs
    #[cfg_attr(target_os = "none", optimize(size))]
    fn place(&mut self, readout: i32) {
        self.label.ranks = Default::default();
        self.changes.rank_bands = 0;
        let Some(block) = self.label.block() else { return };
        let tips = self.tips();
        let block = self.free_place(block, &tips, readout);
        self.label.put(block);
        let ends = core::array::from_fn(|i| self.label.left_cell(i).x1);
        self.place_ranks(self.label.places(block, readout), &ends, &tips);
        self.place_left(&ends, &tips);
    }

    /// The levels at the left edge: one that would hide a tip of the table or the number of a peak,
    /// or stand between the two, is left out. Its rows are drawn again: the pass before may
    /// have it.
    #[inline(always)] // one caller
    fn place_left(&mut self, ends: &[i32; LEFT_NUMBERS], tips: &Tips) {
        for (i, (&end, left)) in ends.iter().zip(&mut self.label.left).enumerate() {
            let cell = fft_label::level_cell(i, end);
            let clear = tips.iter().zip(&self.label.ranks).all(|(&tip, &rank)| {
                let Some((x, y)) = tip else { return true };
                let (x0, top) = rank.unwrap_or((x, y));
                // the levels begin at the left edge: how far right the number reaches is no matter
                let (x0, x1) = (x.min(x0), x + DIGIT_W);
                !cell.meets(Area { x0, x1, y0: top.min(y - 1), y1: y + TIP_ROWS - 1 })
            });
            *left = clear;
            if !clear {
                self.changes.rank_bands |= crate::band_mask(cell.y0, cell.y1);
            }
        }
    }

    /// The box where it and the cursor readout hide the fewest listed tips: at the top or, as high
    /// as that allows, a text row below one of them. It moves only if that shows a tip more, so it
    /// stands still while the levels of a signal waver; another head brings it back to the top
    /// (`LabelText::set`).
    #[inline(always)] // one caller
    fn free_place(&self, now: Block, tips: &Tips, readout: i32) -> Block {
        let mut best = now;
        // the tips hidden, then the row: that where the box stands goes before all others
        let mut least = (i32::MAX, 0);
        let mut row = 0;
        let mut first = now.first_row();
        let mut next = tips.iter();
        loop {
            if readout > 0 && first > fft_label::ROW_TOP {
                first = first.max(fft_label::BELOW_READOUT);
            }
            let block = now.at(first);
            let places = self.label.places(block, readout);
            let mut hidden = 0;
            for tip in tips {
                let &Some((x, y)) = tip else { continue };
                for p in &places {
                    hidden += i32::from(x >= p.x0 && y + TIP_ROWS > p.y0 && y <= p.y1);
                }
            }
            if (hidden, row) < least {
                (least, best) = ((hidden, row), block);
            }
            let Some(tip) = next.next() else { return best };
            row = tip.map_or(fft_label::ROW_TOP, |(_, y)| y + CELL_H);
            first = row;
        }
    }

    /// Place the numbers of the table's lines at their peaks, the strongest first: above the
    /// tip and right of it, so that neither the spike nor a cursor line on it runs through the
    /// number; a number that has the axis numbers or the box there stands under them; one that
    /// would stand on the number of a tip left of its own goes right beside that, and one of a
    /// tip right of a level at the left edge keeps `LEVEL_GAP` from it. One that would then cut
    /// the spike of a listed peak, be more than a text row beside its tip or not stand in the
    /// order of the tips goes to the left of its tip. Where that is no place either, or below
    /// its tip, it is left out: it would be read as the number of another line. Two spectra
    /// with a peak of one number in one column share it, above the higher tip
    /// (`fft_label::draw`: white). `ends` = the last columns of the levels.
    #[inline(always)] // one caller
    fn place_ranks(&mut self, places: [Area; 2], ends: &[i32; LEFT_NUMBERS], tips: &Tips) {
        let Some(LabelInputs { table: Some(shown), .. }) = &self.inputs else { return };
        let ranks = &mut self.label.ranks;
        let first_len = shown.table.first_len();
        for i in 0..ranks.len() {
            let Some((x, mut tip)) = tips[i] else { continue };
            if ranks[i].is_some() {
                continue; // placed with the peak of the first spectrum
            }
            // the peak of the second spectrum with this number; one spectrum has no two peaks in a
            // column
            let twin = i + first_len;
            let shared = tips.get(twin).copied().flatten().filter(|t| t.0 == x);
            if let Some((_, second)) = shared {
                tip = tip.min(second);
            }
            let mut top = (tip - CELL_H).max(fft_label::ROW_TOP);
            // the first column free of the levels and of the numbers of tips left of this one, the
            // first of the numbers of tips right of it, and the place right of the tip
            let (mut first, mut end, mut x0);
            loop {
                (first, end) = (cursor::COL_MIN, i32::MAX);
                for (of, placed) in tips.iter().zip(ranks.iter()) {
                    let (&Some((of, _)), &Some((at, row))) = (of, placed) else { continue };
                    if (top - row).abs() >= CELL_H {
                        continue;
                    }
                    if of <= x {
                        first = first.max(at + DIGIT_W);
                    } else {
                        end = end.min(at);
                    }
                }
                for (i, &last) in ends.iter().enumerate() {
                    let level = fft_label::level_cell(i, last);
                    // the linear Unit has no levels: empty cells
                    if (level.x0..x).contains(&level.x1) && (top - level.y0).abs() < CELL_H {
                        first = first.max(level.x1 + 1 + LEVEL_GAP);
                    }
                }
                x0 = first.max(x + 3);
                let hit = |p: &&Area| x0 + DIGIT_W > p.x0 && top <= p.y1 && top + CELL_H > p.y0;
                let Some(place) = places.iter().find(hit) else { break };
                top = place.y1 + 1;
            }
            let free = |&x0: &i32| {
                // a spike is two columns wide: it falls in the one after its tip
                let cut =
                    |&(x, y): &(i32, i32)| (x0 - 1..x0 + DIGIT_W).contains(&x) && y < top + CELL_H;
                top <= tip
                    && (first..=x + CELL_H).contains(&x0)
                    && x0 + DIGIT_W <= end
                    && !tips.iter().flatten().any(cut)
            };
            let Some(x0) = [x0, x - 1 - DIGIT_W].into_iter().find(free) else { continue };
            let place = Some((x0, top));
            ranks[i] = place;
            if shared.is_some() {
                ranks[twin] = place;
            }
            self.changes.rank_bands |= crate::band_mask(top, top + CELL_H - 1);
        }
    }

    /// The view's config; None = the FFT has never been set.
    pub fn cfg(&self) -> Option<scope_core::fft::Fft> {
        self.inputs.as_ref().map(|i| i.view)
    }

    /// The FFT view is on.
    pub fn is_on(&self) -> bool {
        self.cfg().is_some_and(|f| f.on)
    }

    /// What the plot shows with the settings `user` and the setup `shown`: an X-Y figure takes the
    /// place of every trace. A record that can have no FFT keeps the time traces.
    pub(crate) fn plot(
        &self,
        user: &crate::menu::UserSettings,
        shown: &Setup,
    ) -> main_screen::Plot {
        use main_screen::Plot;
        if shown.xy {
            return Plot::Xy;
        }
        match self.inputs.as_ref().filter(|i| i.view.on) {
            None if user.math() != 0 => Plot::TracesMath,
            Some(LabelInputs { notice: Some(Notice::NoFft), .. }) | None => Plot::Traces,
            Some(i) if i.view.source.is_both() => Plot::Spectra,
            Some(_) => Plot::SpectrumCh1,
        }
    }

    pub fn label(&self) -> &LabelText {
        &self.label
    }

    /// The readout of the cursor lines and the inks of A and B; None = no lines on the spectrum.
    pub(crate) fn readout(&self) -> Option<(&[Line; 3], [Code; 2])> {
        Some((&self.readout, self.readout_inks?))
    }

    pub(super) fn changes(&self) -> Changes {
        self.changes
    }
}

/// Everything the texts of the spectrum view are built from. The label functions read nothing else,
/// so `SpectrumTexts` compares this whole value and cannot miss an input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LabelInputs {
    /// The view config; a CH1+CH2 source always with the same turn (the turn changes with every
    /// take and is not shown).
    view: scope_core::fft::Fft,
    /// What the sample rate follows from (`rate_milli_sps`), as the shown setup holds it: the rate
    /// itself is built only when the label is.
    tb: Tb,
    depth: scope_core::acq::Depth,
    ch_on: [bool; 2],
    /// The channels' ranges and probes: the dBV level offset.
    range: [u8; 2],
    probe: [Probe; 2],
    /// `fft_label::shown_peak` of the spectrum on the screen.
    peak: Option<Peak>,
    /// The peak of each CH1+CH2 view trace.
    lanes: [Option<Peak>; 2],
    /// `fft_read`; None = the Peaks item is off.
    table: Option<ShownPeaks>,
    /// `FftShown::notice`.
    notice: Option<Notice>,
    /// `fft_read`; None = no cursor lines on the spectrum.
    cursors: Option<[cursor::Reading; 2]>,
}

impl LabelInputs {
    /// The label's inputs at the shown setup and probes; None = the FFT has never been set: no
    /// label.
    pub fn new(shown: &Setup, probe: [Probe; 2], fft: &FftShown) -> Option<LabelInputs> {
        use scope_core::fft::Source;
        let mut view = fft.cfg?;
        if view.source.is_both() {
            view.source = Source::Both { next_ch2: false };
        }
        Some(LabelInputs {
            view,
            tb: shown.tb,
            depth: shown.depth,
            ch_on: [shown.ch[0].on, shown.ch[1].on],
            range: [shown.ch[0].range, shown.ch[1].range],
            probe,
            peak: fft_label::shown_peak(fft.peak),
            lanes: fft.lanes,
            table: fft.table,
            notice: fft.notice,
            cursors: fft.cursors,
        })
    }

    /// The sample rate of the shown setup (`AcqDerived::rate_index`: the time base, the depth and
    /// the channels on; the other fields do not enter it).
    fn rate_milli_sps(&self) -> u64 {
        scope_core::acq::Acq {
            tb: self.tb,
            depth: self.depth,
            ch_on: self.ch_on,
            mode: scope_core::acq::AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps()
    }
}

/// The FFT label (label, range text and `FFT?`) with the peak table when `fft_read` built one; None
/// = FFT off.
pub fn fft_label_of(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    let rate = i.rate_milli_sps();
    let mut l = fft_label::FftLabel::new(&i.view, rate, i.peak)?;
    l.notice = i.notice;
    // A CH1+CH2 view reads one peak per shown spectrum (the channels that are on, CH1 first)
    l.set_lanes(&i.view, rate, i.ch_on, i.lanes);
    if i.view.unit == Unit::DbV {
        dbv_label(&mut l, i);
    }
    if let Some(t) = i.table {
        l.set_table(t.lane, t.table);
    }
    Some(l)
}

/// The dBV Unit's level scales of the shown ranges and probes into `l` (`FftLabel::set_dbv`). Out
/// of line: the label stays in memory in `fft_label_of` instead of being rebuilt field by field
/// around this step.
#[inline(never)]
fn dbv_label(l: &mut fft_label::FftLabel, i: &LabelInputs) {
    let scale = |c: usize| fft_label::LevelScale::of(i.range[c], i.probe[c]);
    l.set_dbv([scale(0), scale(1)]);
}
