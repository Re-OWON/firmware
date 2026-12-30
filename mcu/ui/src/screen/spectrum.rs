//! The texts of the spectrum view (`SpectrumTexts`): the FFT label and the readout of the cursor
//! lines on the spectrum, made before the bands of a pass, drawn by each of them.
use super::*;
use crate::Code;
use crate::draw::{Area, CELL_H, text_width};
use crate::fft_label::{LabelPart, LabelText, Line};
use scope_core::fft_mcu::COLUMNS;

/// The FFT view of a pass and its texts. `update` runs once per pass, before the bands: the inputs
/// repeat pass after pass, and only changed ones build the label (u64 divisions) and its lines.
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
pub struct SpectrumTexts {
    /// What the texts are of; None = the FFT has never been set.
    inputs: Option<LabelInputs>,
    label: LabelText,
    readout: [Line; 3],
    changes: Changes,
}

/// `SpectrumTexts::tips`.
type Tips = [Option<(i32, i32)>; fft_label::TABLE_LINES];

/// How often each part of the picture changed, for the comparison of two passes (`Drawn`); the
/// counts of two `SpectrumTexts` do not compare.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Changes {
    /// `LabelPart::All`.
    pub(super) label: u16,
    /// `LabelPart::Body`.
    pub(super) body: u16,
    /// The readout of the cursor lines: made anew.
    pub(super) readout: u16,
    /// The numbers at the peaks: placed anew.
    pub(super) ranks: u16,
    /// The bands they stand in.
    pub(super) rank_bands: crate::BandMask,
}

impl SpectrumTexts {
    /// Become the texts of `fft` at the shown setup and probes.
    #[inline(never)] // its own stack frame, beside the pass's `Screen`
    pub fn update(&mut self, shown: &Setup, probe: [Probe; 2], fft: &FftShown) {
        let inputs = LabelInputs::new(shown, probe, fft);
        let same = match (&self.inputs, &inputs) {
            (Some(old), Some(new)) => old.is(new),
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

    fn renew(&mut self, inputs: Option<LabelInputs>) {
        if let (Some(old), Some(new)) = (&self.inputs, &inputs) {
            if !old.same_settings(new) {
                self.label.put(fft_label::ROW_TOP);
            }
        }
        self.inputs = inputs;
        let label = self.inputs.as_ref().and_then(fft_label_of);
        let count = match self.label.set(label.as_ref()) {
            Some(LabelPart::All) => Some(&mut self.changes.label),
            Some(LabelPart::Body) => Some(&mut self.changes.body),
            None => None,
        };
        if let Some(count) = count {
            *count = count.wrapping_add(1);
        }
        let mut width = 0;
        if let Some(lines) = self.inputs.as_ref().and_then(|i| i.cursors.as_ref()) {
            self.readout = cursor::spectrum_readouts(lines);
            self.changes.readout = self.changes.readout.wrapping_add(1);
            width = self.readout.iter().map(|l| text_width(l.as_str())).max().unwrap_or(0);
        }
        self.place_box(width);
        self.place_ranks(width);
    }

    /// The column and the row of the tip of each line of the table; None = no tip in the plot. A
    /// tip beside or above the axis numbers counts at `ROW_TOP`, where its number can stand.
    #[inline(never)] // two callers
    #[cfg_attr(target_os = "none", optimize(size))]
    fn tips(&self) -> Tips {
        let mut tips = Tips::default();
        if let Some(LabelInputs { table: Some(t), no_fft: false, .. }) = &self.inputs {
            for (slot, (column, tip)) in tips.iter_mut().zip(t.table.tips()) {
                *slot = tip.map(|tip| {
                    let row = cursor::ROW_MIN + i32::from(tip);
                    (cursor::COL_MIN + column as i32, row.max(fft_label::ROW_TOP))
                });
            }
        }
        tips
    }

    /// Move the box where it and the cursor readout (`readout` columns wide) hide the fewest listed
    /// tips: to the top or one text row below a tip. It moves only if that shows a tip more, so it
    /// stands still while the levels of a signal waver; other settings bring it back to the top.
    #[inline(never)] // its own frame, only with changed inputs
    #[cfg_attr(target_os = "none", optimize(size))]
    fn place_box(&mut self, readout: i32) {
        let Some(block) = self.label.block() else { return };
        /// Rows of a tip that show: its colour is seen, and a level that wavers stays in view.
        const TIP_ROWS: i32 = 6;
        let tips = self.tips();
        // how many tips are hidden with the first row at `first`, and the first row
        let at = |first: i32| {
            let below_readout = readout > 0 && first > fft_label::ROW_TOP;
            let low = if below_readout { fft_label::BELOW_READOUT } else { fft_label::ROW_TOP };
            let block = block.at(first.max(low));
            let places = self.label.places(block, readout);
            let mut hidden = 0;
            for &(x, y) in tips.iter().flatten() {
                for p in &places {
                    hidden += i32::from(x >= p.x0 && y + TIP_ROWS > p.y0 && y <= p.y1);
                }
            }
            (hidden, block.first_row())
        };
        let now = at(block.first_row());
        let mut best = at(fft_label::ROW_TOP);
        for &(_, tip) in tips.iter().flatten() {
            best = best.min(at(tip + CELL_H));
        }
        self.label.put(if best.0 < now.0 { best.1 } else { now.1 });
    }

    /// Place the numbers of the table's lines at their peaks, from left to right: above the tip; a
    /// number that has the axis numbers or the box there stands under them, right of the spike;
    /// one that would stand on the number before it goes right beside that. A number that would
    /// then stand below its tip or more than a text row beside it has no place: it would be read
    /// as the number of another line.
    #[inline(never)] // its own frame, only with changed inputs
    #[cfg_attr(target_os = "none", optimize(size))]
    fn place_ranks(&mut self, readout: i32) {
        self.label.ranks = Default::default();
        self.changes.ranks = self.changes.ranks.wrapping_add(1);
        self.changes.rank_bands = 0;
        let mut bands = 0;
        let Some(block) = self.label.block() else { return };
        let places = self.label.places(block, readout);
        let mut ranks = self.label.ranks;
        let tips = self.tips();
        const W: i32 = crate::face::FACE_S.width_bound("1"); // of every digit
        let mut before = (0, 0);
        for col in 0..COLUMNS {
            for (rank, &tip) in ranks.iter_mut().zip(&tips) {
                let Some((x, tip)) = tip.filter(|t| t.0 == cursor::COL_MIN + col as i32) else {
                    continue;
                };
                let above = tip - CELL_H;
                let mut top = above.max(fft_label::ROW_TOP);
                let mut x0;
                loop {
                    x0 = if top == above { x + 2 - W / 2 } else { x + 3 };
                    if x0 < before.0 + W && (top - before.1).abs() < CELL_H {
                        x0 = before.0 + W;
                    }
                    let hit = |p: &&Area| x0 + W > p.x0 && top <= p.y1 && top + CELL_H > p.y0;
                    let Some(place) = places.iter().find(hit) else { break };
                    top = place.y1 + 1;
                }
                if top > tip || x0 > x + CELL_H {
                    continue;
                }
                before = (x0, top);
                *rank = Some(before);
                bands |= crate::band_mask(top, top + CELL_H - 1);
            }
        }
        self.label.ranks = ranks;
        self.changes.rank_bands = bands;
    }

    /// The view's config; None = the FFT has never been set.
    pub fn cfg(&self) -> Option<scope_core::fft::Fft> {
        self.inputs.as_ref().map(|i| i.view)
    }

    /// The FFT view is on.
    pub fn is_on(&self) -> bool {
        self.cfg().is_some_and(|f| f.on)
    }

    /// What the plot shows; `math` = the Math trace is chosen. A record that can have no FFT keeps
    /// the time traces.
    pub(crate) fn plot(&self, math: bool) -> main_screen::Plot {
        use main_screen::Plot;
        match self.inputs.as_ref().filter(|i| i.view.on) {
            None if math => Plot::TracesMath,
            Some(i) if !i.no_fft && i.view.source.is_both() => Plot::Spectra,
            Some(i) if !i.no_fft => Plot::SpectrumCh1,
            _ => Plot::Traces,
        }
    }

    pub fn label(&self) -> &LabelText {
        &self.label
    }

    /// The readout of the cursor lines and the inks of A and B; None = no lines on the spectrum.
    pub(crate) fn readout(&self) -> Option<(&[Line; 3], [Code; 2])> {
        let [a, b] = self.inputs.as_ref()?.cursors.as_ref()?;
        Some((&self.readout, [a.ink, b.ink]))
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
    /// `fft_label::shown_peak` of the last finished run.
    peak: Option<Peak>,
    /// The peak of each CH1+CH2 view trace.
    lanes: [Option<Peak>; 2],
    /// `fft_read`; None = the Peaks item is off.
    table: Option<ShownPeaks>,
    /// `FftShown::no_fft`.
    no_fft: bool,
    /// `fft_read`; None = no cursor lines on the spectrum.
    cursors: Option<[cursor::Reading; 2]>,
}

impl LabelInputs {
    /// The user changed none of them from `self` to `new`: only a run did.
    #[inline(never)] // only with changed inputs
    #[cfg_attr(target_os = "none", optimize(size))]
    fn same_settings(&self, new: &LabelInputs) -> bool {
        let runs = LabelInputs {
            peak: new.peak,
            lanes: new.lanes,
            table: new.table,
            no_fft: new.no_fft,
            cursors: new.cursors,
            ..*self
        };
        runs.is(new)
    }

    /// `==`, one copy for its two callers.
    #[inline(never)]
    fn is(&self, other: &LabelInputs) -> bool {
        self == other
    }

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
            no_fft: fft.no_fft,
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
    l.no_fft = i.no_fft;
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
