//! The instrument setup as the user sets it (`Setup`) and what follows from it, without a bus: the
//! acquisition (`Setup::acq`), the trigger, the render rows, the display window of a record
//! (`display_window`), the written part of a taken record (`Partial`) and the per-setup record
//! rules (`stops_by_itself`, `fed_once`, `stop_abandons`, `same_record`). The bus writes of a
//! start (front end -> acquisition -> trigger -> read-out
//! window -> render, then SCAN, STOP_REQ, RUN and CMD_ARM) are fpgamap `start`.

pub use crate::acq::AcqMode;
use crate::acq::{self, Acq, Depth, Slope, Trig, TrigKind, TrigQual};
use crate::channel::ChannelId;
use crate::timebase::Tb;
use crate::trig_align::HeldTrace;

use crate::decode::menu::PackedOptions;
use crate::fe::{Channel, Coupling, PX_PER_DIV, vdiv_uv};

use crate::window::{Render, Samples, TakenRecord, Window};

use crate::record_view::RecordView;
use crate::user::{ACQ_LP_MAX, Probe, ProbeRatio, SEG_CHOICE_MAX};

use crate::acq::Sweep;

/// The trigger level stays on screen: |reference + level| <= 4 divisions (the screen is 8 divisions
/// tall).
pub const LEVEL_SPAN_PX: i32 = 4 * PX_PER_DIV;

/// Instrument state as the user sets it.
#[derive(Clone, Copy, Debug, Eq)]
pub struct Setup {
    pub ch: [Channel; 2],
    pub bw_limit: [bool; 2],
    pub tb: Tb,
    pub depth: Depth,
    pub trig_source: ChannelId,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Trigger level in pixels above the source channel's GND marker (25 per division).
    pub trig_level_px: i32,
    /// Horizontal (trigger) position: trigger time right of the screen centre in ps (negative =
    /// left; manual p13). Kept in time across timebase changes (the picture scales about the
    /// centre); Window::at clamps it to the record.
    pub h_pos_ps: i64,
    /// Trigger menu Coupling AC: the level is an offset from the source's running mean
    /// (TRIG_LEVEL_MODE 1), else absolute (pos + level).
    pub trig_ac: bool,
    /// Trigger type, condition, time, band and holdoff (menu TriggerType.. TriggerHoldoff; saved in
    /// the setup bytes, settings VERSION 5).
    pub trig_qual: TrigQual,
    /// The Measure > Decode options the serial trigger matches with; `PackedOptions::ZERO` for
    /// every other trigger type, so a change of them restarts the acquisition in Mode Serial only.
    pub trig_decode: PackedOptions,
    /// The probe factor of the trigger's channel over that of the other one, for `trig`;
    /// `ProbeRatio::ONE` where no threshold depends on it (`other_probe`), so that a change of a
    /// probe restarts the acquisition only where the trigger needs it.
    pub trig_other_probe: ProbeRatio,
    /// HOR XY mode: the FPGA xy block plots CH1 (X, right) against CH2 (Y, up) over the whole
    /// record (`regs::XY_ON`). Not in the settings record: it follows the saved menu value
    /// (apply_menu).
    pub xy: bool,
    /// Acquisition mode in effect: the menu value with XY and the FFT view off (apply_menu: Sample
    /// there); not in the settings record (it follows the saved menu value, as `xy`). One field for
    /// Peak and HiRes: the Setup byte budget (const assert below). The FPGA PEAK row =
    /// AcqDerived::peak_active, its hires_log2 = `AcqRegs::hires_log2`.
    pub mode: AcqMode,
    /// The Segments choice (runtime only, not in the settings record) and the acquisition low-pass
    /// (the menu value is saved).
    pub seg_lp: SegLp,
}

/// Written out because the derived one cannot be kept out of line: every compare would carry a copy
/// of all field compares.
impl PartialEq for Setup {
    #[inline(never)]
    fn eq(&self, other: &Setup) -> bool {
        // Destructured, so a new field does not compile until it is compared.
        let Setup {
            ch,
            bw_limit,
            tb,
            depth,
            trig_source,
            slope,
            sweep,
            trig_level_px,
            h_pos_ps,
            trig_ac,
            trig_qual,
            trig_decode,
            trig_other_probe,
            xy,
            mode,
            seg_lp,
        } = *self;
        ch == other.ch
            && bw_limit == other.bw_limit
            && tb == other.tb
            && depth == other.depth
            && trig_source == other.trig_source
            && slope == other.slope
            && sweep == other.sweep
            && trig_level_px == other.trig_level_px
            && h_pos_ps == other.h_pos_ps
            && trig_ac == other.trig_ac
            && trig_qual == other.trig_qual
            && trig_decode == other.trig_decode
            && trig_other_probe == other.trig_other_probe
            && xy == other.xy
            && mode == other.mode
            && seg_lp == other.seg_lp
    }
}

// RAM: AcqState holds 7 copies; a growth past 56 B costs 56 B of stack.
const _: () = assert!(core::mem::size_of::<Setup>() <= 56);

impl Default for Setup {
    /// Both channels on, DC, 1 V/div at the BNC (range 10: `fe::VDIV_UV[10]`; the screen shows it x
    /// the probe factor, 10.0 V at the menu default 10X), centred; 500 us/div, 4K, CH1 rising auto
    /// at the GND level.
    #[inline(never)] // the build of a whole struct, one copy
    fn default() -> Self {
        let ch = Channel { on: true, coupling: Coupling::Dc, range: 10, pos: 0, invert: false };
        Setup {
            ch: [ch; 2],
            bw_limit: [false; 2],
            tb: Tb::Us500,
            depth: Depth::K4,
            trig_source: ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Auto,
            trig_level_px: 0,
            h_pos_ps: 0,
            trig_ac: false,
            trig_qual: TrigQual::EDGE,
            trig_decode: PackedOptions::ZERO,
            trig_other_probe: ProbeRatio::ONE,
            xy: false,
            mode: AcqMode::Sample,
            seg_lp: SegLp::OFF,
        }
    }
}

/// Two small acquisition choices of `Setup` in one byte (`AcqState` and `Drawn` hold seven copies
/// of a Setup): the Segments choice in the low three bits, the low-pass above them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegLp(u8);

impl SegLp {
    const SEG_BITS: u32 = 3;
    const SEG_FIELD: u8 = (1 << Self::SEG_BITS) - 1;
    pub const OFF: Self = Self(0);

    /// The Segments choice `choice` with the low-pass off.
    pub fn of_segments(choice: u8) -> Self {
        let mut s = Self::OFF;
        s.set_segments(choice);
        s
    }

    /// The Segments choice: log2 of the segment count, 0 = off .. `SEG_CHOICE_MAX`
    /// (`Acq::seg_choice`; the record's effective count is `AcqDerived::segments`).
    pub fn segments(self) -> u8 {
        self.0 & Self::SEG_FIELD
    }

    pub fn set_segments(&mut self, choice: u8) {
        self.0 = self.0 & !Self::SEG_FIELD | choice.min(SEG_CHOICE_MAX);
    }

    /// The acquisition low-pass k, 0 = off .. `ACQ_LP_MAX` (menu Low-pass; `Acq::lp`). Kept in XY
    /// and the FFT view (the FPGA filters before every view).
    pub fn lp(self) -> u8 {
        self.0 >> Self::SEG_BITS
    }

    pub fn set_lp(&mut self, k: u8) {
        self.0 = self.0 & Self::SEG_FIELD | k.min(ACQ_LP_MAX) << Self::SEG_BITS;
    }
}

impl Setup {
    /// Roll (scan) mode of this setup (`Acq::roll`: AUTO sweep, XY off, timebase >= ROLL_FROM_TB).
    #[inline(never)]
    pub fn roll(&self) -> bool {
        self.base_acq().roll(self.sweep, self.xy)
    }

    /// The acquisition fields that need no window: no split, no segments.
    fn base_acq(&self) -> Acq {
        Acq {
            tb: self.tb,
            depth: self.depth,
            ch_on: [self.ch[0].on, self.ch[1].on],
            mode: self.mode,
            split: 0,
            seg_choice: 0,
            lp: self.seg_lp.lp(),
        }
    }

    /// `acq` with the centred record (split 0), and `roll`: enough for a rule that asks for the
    /// size or the segments of the record, and without the search for the split.
    #[inline(never)] // one copy for `acq` and the rules
    fn centred_acq(&self) -> (Acq, bool) {
        let a = self.base_acq();
        let roll = a.roll(self.sweep, self.xy);
        (Acq { seg_choice: if roll { 0 } else { self.seg_lp.segments() }, ..a }, roll)
    }

    /// The record is a sequence of segments (`AcqDerived::segments` > 1).
    fn segmented(&self) -> bool {
        self.centred_acq().0.derive().segments() > 1
    }

    /// The acquisition a start with this setup records, with the pre/post split of h_pos_ps
    /// (`Window::split_for`: 0 inside the pan range of the centred record); a roll ignores h_pos
    /// (split 0)
    /// and the segments choice (a roll is one scan record). A record that exists has its own split:
    /// `record_acq`.
    pub fn acq(&self) -> Acq {
        let (a, roll) = self.centred_acq();
        let split = if roll { 0 } else { Window::split_for(&a, self.h_pos_ps) };
        Acq { split, ..a }
    }

    /// The acquisition of the shown record, taken with this setup but for a later pan of h_pos:
    /// `acq`
    /// with the split the record was written with (`RecordView::split`).
    #[inline(never)] // one copy
    pub fn record_acq(&self, split: i16) -> Acq {
        Acq { split: i32::from(split), ..self.centred_acq().0 }
    }

    /// Where the window of a take of `rec` is placed (`Place`): from the trigger, in roll from the
    /// end of the record.
    pub fn place(&self, rec: &RecordView) -> crate::window::Place {
        crate::window::Place::of(&self.record_acq(rec.split), self.roll())
    }

    /// The channel the trigger threshold and the level marker belong to: the Source item for every
    /// trigger type but Serial; there the channel the serial engine reads
    /// (`serial_rows::source_ch2`: the decode input, for I2C / SPI the data lane), which
    /// `TrigRegs::write` also sets as the source row, whatever the edge Source item says.
    pub fn trig_channel(&self) -> ChannelId {
        if self.trig_qual.kind == TrigKind::Serial {
            ChannelId::of(crate::serial_rows::source_ch2(self.trig_decode.get()))
        } else {
            self.trig_source
        }
    }

    /// `trig_other_probe` of this setup with the `probes` of the channels.
    pub fn other_probe(&self, probes: [Probe; 2]) -> ProbeRatio {
        if self.trig_ac || !self.trig_qual.reads_other(self.trig_decode.get()) {
            return ProbeRatio::ONE;
        }
        let src = self.trig_channel();
        ProbeRatio::of(probes[src.index()], probes[src.other().index()])
    }

    /// The trigger level in pixels above the GND marker of the channel that is not `src`: the same
    /// value at the probe tips, at the V/div and the probe of that channel.
    fn other_level_px(&self, src: ChannelId) -> i32 {
        let uv = |ch: ChannelId| i64::from(vdiv_uv(self.ch[ch.index()].range));
        let (over, under) = self.trig_other_probe.fraction();
        let (num, den) = (uv(src) * i64::from(over), uv(src.other()) * i64::from(under));
        let twice = 2 * i64::from(self.trig_level_px) * num;
        let px = (twice + den * twice.signum()) / (2 * den);
        px.clamp(i64::from(i16::MIN), i64::from(i16::MAX)) as i32
    }

    pub fn trig(&self) -> Trig {
        let src = self.trig_channel();
        let level = |ch: ChannelId, px| acq::trig_level(self.ch[ch.index()].pos, px);
        Trig {
            source: src,
            slope: self.slope,
            sweep: self.sweep,
            relative: self.trig_ac,
            // AC: offset from the running mean. 1 px is 1 code, as in DC. The FPGA sum saturates
            // to -128..127; controls keeps mean + level on the screen at each change. Both
            // couplings share one level.
            level: if self.trig_ac {
                acq::trig_level(0, self.trig_level_px)
            } else {
                level(src, self.trig_level_px)
            },
            other_level: if self.trig_ac {
                acq::trig_level(0, self.trig_level_px)
            } else {
                level(src.other(), self.other_level_px(src))
            },
            hyst: ChannelId::each(|ch| {
                acq::Hyst::full(self.ch[ch.index()].range, self.bw_limit[ch.index()])
            }),
            qual: self.trig_qual,
            decode: self.trig_decode,
        }
    }

    /// `trig` with the hysteresis of the source by the `heights` its records showed, for the edge
    /// and the pulse type. The others keep the full one: a write restarts the time of a timeout and
    /// the serial word, and the qualifier asks for a logic level.
    #[inline(never)] // three callers: one copy
    pub fn trig_at(&self, heights: [Option<acq::Height>; 2]) -> Trig {
        let mut trig = self.trig();
        let c = trig.source.index();
        let (range, bw_limit) = (self.ch[c].range, self.bw_limit[c]);
        let height = heights[c].and_then(|h| h.at(range, bw_limit));
        if let (Some(height), TrigKind::Edge | TrigKind::Pulse) = (height, trig.qual.kind) {
            trig.hyst[c] = acq::Hyst::of_height(range, bw_limit, height);
        }
        trig
    }
}

/// The xy block rows of `setup`. The mapping per channel is the identity (off 0, scale 1.0, pos 0):
/// live sample codes are already screen pixels (the front-end gain carries the V/div, the offset
/// DAC the position; module doc), so X / Y show each channel at its own V/div per division (25 px)
/// and its position moves the figure, as in the time view. The FPGA plots one dot per DUAL record
/// element; one channel off = an empty plane. Live trace: the analog offset DAC carries the channel
/// position, so render Y_POS/Y_OFF = 0 and Y_SCALE = 1.0.
///
/// The trace sits at its GND marker with these rows (input coupling GND).
pub fn render(setup: &Setup) -> Render {
    Render { xy: setup.xy, ..Render::default() }
}

/// The display window the fw writes for `setup` (start, pan, the take-run's display takes).
/// Triggered: the trigger `h_pos_ps` right of the centre, at the time base of the picture
/// (`RecordView::view`). Roll running: the record end
/// (Window::roll), h_pos ignored. Roll `stopped` (RUN/STOP): the frozen end view panned by h_pos
/// (positive = older samples), so STOP keeps the picture where it was (Window::at would jump it
/// to the record centre). Which readers follow it: mcu/scope-core/README.md, "setup:
/// display_window".
pub fn display_window(setup: &Setup, rec: &RecordView) -> Window {
    let acq = setup.record_acq(rec.split);
    match (setup.roll(), rec.stopped) {
        (false, _) => Window::viewed(&acq, rec.picture_tb(acq.tb), setup.h_pos_ps),
        (true, false) => Window::roll(&acq),
        (true, true) => Window::roll(&acq).panned(&acq, setup.h_pos_ps),
    }
}

/// The picture of the held record `rec` of `setup` can take the time base `tb`: no roll, one
/// record (not segmented) and inside its limits (`Window::view_fits`).
pub fn view_allowed(setup: &Setup, rec: &RecordView, tb: crate::timebase::Tb) -> bool {
    let acq = setup.record_acq(rec.split);
    !setup.roll() && acq.derive().segments() <= 1 && Window::view_fits(&acq, tb)
}

/// FFT of the shown record: a running roll record is written continuously (valid only up
/// to `regs::TAKE_LEN`, the part before is stale), so it has no FFT (the FFT slot stays empty: 'no
/// record'); the held (`stopped`) roll record and every non-roll record have one. A roll record
/// with fewer valid samples than the take reads has none either (take::Plan), nor has a PEAK
/// record: its (min, max) pairs read as samples give lines that are not in the signal, the
/// strongest at half the sample rate. With the FFT view on a run takes samples
/// (`user::values::put_choices`), so a PEAK record comes here only held.
pub fn fft_allowed(setup: &Setup, rec: &RecordView) -> bool {
    (rec.stopped || !setup.roll()) && !setup.acq().derive().peak_active()
}

/// Screenshot (Save -> Image): true = stop the running recorder for the read-back (fw
/// acquire::shot_hold). A roll keeps running: the release would restart it and clear the roll; the
/// fw holds the screen uploads while a shot runs, so the file still shows the key-press picture.
/// A deep record (`AcqDerived::deep`, one store) keeps running the same way: a stop
/// request would cut the record in flight, so a screenshot never cuts a deep record.
pub fn shot_stops(setup: &Setup) -> bool {
    let (acq, roll) = setup.centred_acq();
    !roll && !acq.derive().deep()
}

/// The written part of a taken record (one classifier for the display, the SCPI screen read-out,
/// the CSV exports and the measure / FFT plan), read once per take after its READY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Partial {
    /// A roll record (running or held): written in its last `Acq::roll_filled(take_len)` samples
    /// (`take_len` = `regs::TAKE_LEN`), the samples before are stale data of an earlier fill.
    Roll { take_len: u16 },
    /// A record that can be cut (`Acq::may_be_cut`): written in these samples
    /// (`TakenRecord::samples`). `triggered` = false: its window counts from the end of the record
    /// (`Acq::zero`).
    Cut { samples: Samples, triggered: bool },
    /// Every other record: all of it (no register read).
    Whole,
}

impl Partial {
    /// The part of a READY take of `acq` (`roll` = `Acq::roll` of its setup). `read` reads the
    /// record's rows (the bus side: fpgamap `take::read_part`); a record that is always whole reads
    /// nothing.
    pub fn of(acq: &Acq, roll: bool, read: impl FnOnce() -> TakenRecord) -> Partial {
        if roll {
            Partial::Roll { take_len: read().len }
        } else if acq.may_be_cut() {
            let r = read();
            let (lo, hi) = r.samples(acq);
            let samples = Samples::within(lo, hi, acq.depth.samples());
            Partial::Cut { samples, triggered: r.triggered }
        } else {
            Partial::Whole
        }
    }

    /// The window of the take counted from the trigger, but the record has none: the take is to be
    /// placed again (`Acq::zero(true)`, CMD_REWINDOW) before it is read.
    pub fn untriggered(self) -> bool {
        matches!(self, Partial::Cut { triggered: false, .. })
    }

    /// The points of `win` that hold no written sample, as (leading, trailing): a roll record =
    /// (`Window::roll_miss`, 0), a cut deep record = `Window::cut_mask`, a whole record (0, 0). An
    /// INTERP window of any record = `mask_at` without a trigger alignment: the window at the end
    /// of the pan range of a whole record has points after the last sample. The display lanes
    /// (fpgamap spans) and the CSV window rows (fpgamap csv `WindowRows::mask`) leave them empty.
    #[inline(never)]
    pub fn mask(self, acq: &Acq, win: &Window) -> (u32, u32) {
        if let crate::window::Mode::Interp(ratio) = win.mode {
            return self.mask_at(acq, win, crate::trig_align::nominal_skip(win, ratio));
        }
        match self {
            Partial::Roll { take_len } => (win.roll_miss(acq, take_len), 0),
            Partial::Cut { samples, .. } => win.cut_mask(samples),
            Partial::Whole => (0, 0),
        }
    }

    /// `mask` of an INTERP window whose trace starts after `skip` outputs (`Window::interp_mask`;
    /// `skip` of the trigger alignment).
    #[inline(never)]
    pub fn mask_at(self, acq: &Acq, win: &Window, skip: u16) -> (u32, u32) {
        win.interp_mask(self.samples(acq), skip)
    }

    /// The written samples [lo, hi) of the record of `acq` (0 .. depth): a roll record = its last
    /// `Acq::roll_filled` samples, a cut deep record = its `Samples` (a complete one = all of it),
    /// a whole record = all of it. The same rule as take::Plan::set_partial.
    pub fn samples(self, acq: &Acq) -> Samples {
        let depth = acq.depth.samples();
        match self {
            Partial::Roll { take_len } => {
                Samples { lo: depth - acq.roll_filled(take_len).min(depth), hi: depth }
            }
            Partial::Cut { samples, .. } => samples,
            Partial::Whole => Samples::whole(depth),
        }
    }
}

/// Screen points of `setup`'s read-out (`window::SCREEN_POINTS`) to leave out, as (leading,
/// trailing), from the written part `part` of the taken record: a roll record, running or held, =
/// the screen points of the stale part before its last `Acq::roll_filled(take_len)` samples
/// (`Window::screen_skip`, the same part the display leaves empty), trailing 0; a cut deep record =
/// `Window::screen_cut` of its display window; a complete or whole record (0, 0): always 600
/// points, those after its last sample (INTERP window at the end of the pan range) hold the value
/// of that one. A complete deep SINGLE record counts without its last sample
/// (`TakenRecord::samples`), so it is cut there. `trace` = the place of the trace in the picture of
/// a held record: an INTERP window leaves out the points that are empty in that picture.
#[cfg_attr(target_os = "none", optimize(size))] // off the hot path: size
pub fn screen_cut(
    setup: &Setup,
    rec: &RecordView,
    part: Partial,
    trace: Option<HeldTrace>,
) -> (usize, usize) {
    let points = crate::window::SCREEN_POINTS;
    if let Some(trace) = trace {
        let (win, acq) = (display_window(setup, rec), setup.record_acq(rec.split));
        if let Some(skip) = trace.known_skip(&win, &acq, part.samples(&acq)) {
            return win.to_screen_cut(part.mask_at(&acq, &win, skip), points);
        }
    }
    match part {
        Partial::Roll { take_len } => (
            display_window(setup, rec).screen_skip(&setup.record_acq(rec.split), take_len, points),
            0,
        ),
        Partial::Cut { samples, .. } if samples != Samples::whole(setup.depth.samples()) => {
            display_window(setup, rec).screen_cut(samples, points)
        }
        _ => (0, 0),
    }
}

/// The acquisition ends by itself: a Single record, or a segmented one (`AcqDerived::segments` > 1:
/// the recorder
/// fills every segment, then holds, status [0] stopped = 1). Its finished state is the
/// finished-Single hold (`fpgamap::start::held`; RUN/STOP re-arms), and the hold modes feed a
/// record generation once (`hold::Feed::single`).
pub fn stops_by_itself(setup: &Setup) -> bool {
    setup.sweep == Sweep::Single || setup.segmented()
}

/// The hold modes feed one record generation once (`hold::Feed::single`): a Single record, and a
/// held segmented record (`held` = its generation is held, `fpgamap::start::held`), whose every
/// segment step is one generation (playback; `stepped`: each step restarts Persist / Envelope); a
/// segmented record still filling feeds every frame (each shows the newest finished segment), as a
/// running acquisition.
pub fn fed_once(setup: &Setup, held: bool) -> bool {
    setup.sweep == Sweep::Single || stepped(setup, held)
}

/// A held segmented record: its record generations are the stepped segments (playback), each shown
/// alone (`hold::Feed::stepped`): Persist / Envelope restart on a segment change, also on a
/// RUN/STOP-held sequence.
pub fn stepped(setup: &Setup, held: bool) -> bool {
    held && setup.segmented()
}

/// The record in flight is abandoned at a stop: slot mode with a triggered (non-roll) run. A
/// segmented record is a slot-mode record (never deep, never roll: `acq::seg_log2_of`): a stop
/// abandons the segment in flight and the finished segments stay (`regs::SEG_COUNT`). Deep mode has
/// one store (`AcqDerived::deep`): the start of a record takes the finished one away, so an
/// abandoned record would leave nothing to show. It keeps the STOP_REQ-first order: no record in
/// flight (`stop_waits`), and the finished one stays whole; else the recorder ends the record in
/// flight as far as written. A roll keeps its frozen scan record (abandoning it would leave nothing
/// to show either).
pub fn stop_abandons(setup: &Setup) -> bool {
    shot_stops(setup) // the same rule: neither a roll nor a deep record is stopped / abandoned
}

/// RUN/STOP on the running record waits until the read-out owns a finished one: a deep record that
/// is not a roll. While the host owns the one ring the recorder starts no record, so a stop then
/// cuts none.
pub fn stop_waits(setup: &Setup) -> bool {
    !setup.roll() && setup.acq().derive().deep()
}

/// A record taken (or a result computed) for `setup` in record generation `gen` (fw
/// acquire::record_gen, bumped by every start and RUN/STOP press) still belongs to the shown
/// acquisition `now` of generation `now_gen`: same setup and no restart / since. A same-setup
/// restart holds a new record, so the setup alone does not decide.
pub fn same_record(setup: &Setup, gen: u32, now: Option<&Setup>, now_gen: u32) -> bool {
    now == Some(setup) && gen == now_gen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::SerialValue;
    use crate::decode::menu::{self as dm, DecodeItem, Protocol};

    /// CH1 pos 25, CH2 pos 0, Source CH1, level 12 px, trigger type Serial with decode options `o`.
    fn serial_setup(o: dm::DecodeOptions) -> Setup {
        let mut s = Setup::default();
        s.ch[0].pos = 25;
        s.ch[1].pos = 0;
        s.trig_source = ChannelId::Ch1;
        s.trig_level_px = 12;
        s.trig_qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE };
        s.trig_decode = PackedOptions::new(o);
        s
    }

    /// A noisy slow edge must not trigger in the wrong direction: at 10 mV/div without the
    /// bandwidth limit the re-arm threshold is 24 codes from the level, else 12; each lane by its
    /// own channel.
    #[test]
    fn edge_hysteresis_follows_the_noise_of_each_channel() {
        let words = |range, limited, slope, trig_source| {
            let mut s = Setup { slope, trig_source, ..Setup::default() };
            s.ch[0].range = range;
            s.bw_limit[0] = limited;
            let r = s.trig().regs();
            [r.hi, r.lo, r.clock_hi, r.clock_lo].map(|w| w as i16)
        };
        use ChannelId::{Ch1, Ch2};
        use Slope::{Falling, Rising};
        // CH2 stays at 1 V/div without the limit
        assert_eq!(words(4, false, Rising, Ch1), [0, -24, 0, -12], "10 mV/div");
        assert_eq!(words(4, false, Falling, Ch1), [24, 0, 12, 0], "10 mV/div, falling");
        assert_eq!(words(4, true, Rising, Ch1), [0, -12, 0, -12], "10 mV/div, limited");
        assert_eq!(words(5, false, Rising, Ch1), [0, -12, 0, -12], "20 mV/div");
        assert_eq!(words(4, false, Rising, Ch2), [0, -12, 0, -24], "10 mV/div on the other lane");
    }

    /// The layout of AUTO, CH1 two divisions up and CH2 two down: the qualifier compares CH2 at the
    /// voltage of the trigger level, wherever CH2 stands and whatever its V/div and probe are. On
    /// the screen line of the level CH2 would always be low.
    #[test]
    fn the_other_channel_is_compared_at_the_voltage_of_the_level() {
        use crate::user::{Setting, UserSettings, put_choices};
        // CH1 1 V/div with a 10X probe, level 10 px = 4 V above its GND
        let setup = |range, probe_ch2, qualifier| {
            let mut user = UserSettings::new();
            user.set(Setting::Ch2Probe, probe_ch2);
            user.set(Setting::TriggerQualifier, qualifier);
            let mut s = Setup { trig_level_px: 10, ..Setup::default() };
            (s.ch[0].pos, s.ch[1].pos, s.ch[1].range) = (50, -50, range);
            put_choices(&mut s, &user.acq_choices());
            s
        };
        let words = |range, probe_ch2| {
            let r = setup(range, probe_ch2, 1).trig().regs();
            [r.hi, r.lo, r.clock_hi, r.clock_lo].map(|w| w as i16)
        };
        let [x1, x10] = [0, 1];
        let got = [(10, x10), (9, x10), (11, x10), (13, x1), (10, x1)].map(|(r, p)| words(r, p));
        let want = [
            [60, 48, -40, -52], // 1 V/div too: 10 px above the GND of CH2
            [60, 48, -30, -42], // 500 mV/div: 20 px
            [60, 48, -45, -57], // 2 V/div: 5 px
            [60, 48, -40, -52], // 10 V/div at 1X
            [60, 48, 50, 38],   // 1 V/div at 1X: 100 px
        ];
        assert_eq!(got, want);
        // without the qualifier a probe changes nothing, so it restarts nothing
        assert_eq!(setup(10, x1, 0), setup(10, x10, 0));
    }

    /// A ripple of 6 codes at 500 mV/div with the level at its middle triggers, a tall signal keeps
    /// the full hysteresis (with less, its noise triggers on both edges). A timeout and the other
    /// channel keep the full one.
    #[test]
    fn the_hysteresis_follows_the_height_of_the_signal() {
        use ChannelId::{Ch1, Ch2};
        let words = |range, seen_at, codes, slope, kind| {
            let mut s = Setup { slope, ..Setup::default() };
            s.ch[0].range = range;
            s.trig_qual.kind = kind;
            let seen = acq::RecordHeight::of(seen_at, false, codes, false);
            let trig = s.trig_at([seen.map(|r| acq::Height::after(None, r, false)); 2]);
            assert_eq!(trig.levels_within(Ch2, 127, 0), s.trig().levels_within(Ch2, 127, 0));
            trig.levels_within(Ch1, 127, 0)
        };
        use Slope::{Falling, Rising};
        use TrigKind::{Edge, Pulse, Timeout};
        assert_eq!(words(9, 9, 6, Rising, Edge), [2, -3], "ripple");
        assert_eq!(words(9, 9, 6, Falling, Pulse), [3, -2], "ripple, falling");
        assert_eq!(words(9, 9, 18, Rising, Edge), [4, -5], "taller or noisier: more");
        assert_eq!(words(6, 6, 9, Rising, Edge), [4, -4], "50 mV/div: more noise");
        assert_eq!(words(9, 9, 24, Rising, Edge), [0, -12], "a division tall");
        assert_eq!(words(9, 9, 4, Rising, Edge), [0, -12], "noise alone");
        assert_eq!(words(9, 9, 6, Rising, Timeout), [0, -12], "timeout");
    }

    /// At 10 and 20 mV/div a sine of 10 mVpp with the level at its middle triggers on its own edge:
    /// its noise carries it over both thresholds, and they are further apart than the noise alone
    /// is tall. The noise alone and a tall signal keep the full hysteresis before the level.
    #[test]
    fn a_sine_of_10_mvpp_passes_both_thresholds_at_the_smallest_ranges() {
        // range, limit, height of 10 mVpp, of the noise alone in a record, the full hysteresis
        for (range, limit, sine, noise, full) in [
            (4, false, 25, 28, 24),
            (4, true, 25, 9, 12),
            (5, false, 13, 16, 12),
            (5, true, 13, 6, 12),
        ] {
            let words = |codes| {
                let mut s = Setup::default();
                s.ch[0].range = range;
                s.bw_limit[0] = limit;
                let seen = acq::RecordHeight::of(range, limit, codes, false);
                let trig = s.trig_at([seen.map(|r| acq::Height::after(None, r, false)), None]);
                trig.levels_within(ChannelId::Ch1, 127, 0)
            };
            let what = (range, limit);
            // the noise adds from half to all of its height to a low sine
            for codes in [sine + noise / 2, sine + noise] {
                let ([hi, lo], top) = (words(codes), i16::from(codes) / 2);
                assert!(hi <= top && lo >= -top, "{what:?} {codes}: {hi} {lo}");
                assert!(hi - lo >= i16::from(noise), "{what:?} {codes}: {hi} {lo}");
            }
            assert_eq!(words(noise), [0, -full], "{what:?}, noise alone");
            assert_eq!(words(60), [0, -full], "{what:?}, tall");
        }
    }

    /// After a V/div step the height of the last record serves the new range: in Normal sweep a low
    /// signal gets no other record, and with the full hysteresis it stays without a trigger. A
    /// height that says too little there keeps the full one.
    #[test]
    fn a_low_signal_keeps_its_hysteresis_over_a_vdiv_step() {
        let hyst_of = |range, codes, clipped, to| {
            let mut s = Setup::default();
            s.ch[0].range = to;
            let seen = acq::RecordHeight::of(range, false, codes, clipped);
            let trig = s.trig_at([seen.map(|r| acq::Height::after(None, r, false)), None]);
            (trig.hyst[0].codes, trig.hyst[0].past)
        };
        let hyst = |seen_at, codes, range| hyst_of(seen_at, codes, false, range);
        let clipped = |seen_at, codes, range| hyst_of(seen_at, codes, true, range);
        let full = (12, 0);
        assert_eq!(hyst(7, 22, 8), (6, 3), "one step up: 100 to 200 mV/div");
        assert_eq!(hyst(8, 12, 7), (11, 5), "one step down: 200 to 100 mV/div");
        assert_eq!(hyst(7, 142, 10), (8, 4), "three steps up: 100 mV/div to 1 V/div");
        assert_eq!(hyst(10, 5, 7), full, "three steps down: a division tall");
        assert_eq!(hyst(7, 8, 9), full, "under the floor of 500 mV/div");
        assert_eq!(clipped(6, 254, 10), full, "clipped at both ends, its height a lower bound");
        assert_eq!(clipped(7, 40, 8), full, "clipped at one end");
        assert_eq!(hyst(7, 40, 8), (10, 5), "as low inside the codes");
        assert_eq!(clipped(7, 20, 7), (10, 5), "clipped, no V/div step");
        assert_eq!(hyst(6, 200, 10), (5, 2), "a tall record inside the codes");
        assert_eq!(clipped(10, 254, 6), full, "a clipped record at a smaller V/div");
    }

    /// A time that runs over a write of the thresholds is measured with the old and the new ones:
    /// a noisy height and a burst that some records miss write nothing, a signal that stays lower
    /// does after a few records.
    #[test]
    fn the_height_does_not_swing() {
        let after = |start: u8, records: &[u8]| {
            let see = |h, &codes: &u8| {
                let seen = acq::RecordHeight::of(9, false, codes, false);
                seen.map(|r| acq::Height::after(h, r, false)).or(h)
            };
            records.iter().fold(see(None, &start), see).unwrap().at(9, false).unwrap()
        };
        assert_eq!(after(22, &[25, 19, 26, 18, 24, 20, 18, 18, 18, 18]), 22, "noise");
        assert_eq!(after(100, &[6, 6, 6, 100, 6, 6, 6]), 100, "bursts");
        assert_eq!(after(100, &[6, 6, 6, 6]), 6, "a lower signal");
        assert_eq!(after(6, &[100]), 100, "a taller one at once");
        assert_eq!(after(100, &[3; 9]), 100, "no signal");
    }

    /// Serial I2C (SCL1 SDA2, Source CH1): the threshold counts from the data lane's (CH2)
    /// position, not from the edge Source's (CH1 pos 25 + 12 = 37 on a wave around 0 never
    /// started).
    #[test]
    fn serial_trigger_level_follows_the_engine_lane() {
        let i2c = dm::with_protocol(dm::DEFAULT, Protocol::I2c);
        let s = serial_setup(i2c);
        assert_eq!(s.trig_channel(), ChannelId::Ch2);
        let t = s.trig();
        assert_eq!((t.source, t.level), (ChannelId::Ch2, acq::trig_level(0, 12)));
        assert_eq!(t.level, acq::trig_level(s.ch[1].pos, 12));
        // lanes swapped (SDA1 SCL2): the data lane is CH1
        let s = serial_setup(dm::with_lanes_swapped(i2c, true));
        assert_eq!(s.trig_channel(), ChannelId::Ch1);
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch1, acq::trig_level(25, 12)));
        // SPI follows the same swap bit
        let spi = dm::with_protocol(dm::DEFAULT, Protocol::Spi);
        assert_eq!(serial_setup(spi).trig_channel(), ChannelId::Ch2);
        assert_eq!(serial_setup(dm::with_lanes_swapped(spi, true)).trig_channel(), ChannelId::Ch1);
        // a one-lane protocol: the Input item (bit 1), here UART Input CH2 under Source CH1
        let uart = dm::with_protocol(dm::DEFAULT, Protocol::Uart);
        let on_ch2 = DecodeItem::Input.put(uart, 1);
        let ch2 = serial_setup(on_ch2);
        assert!(on_ch2.input_ch2);
        assert_eq!(ch2.trig_channel(), ChannelId::Ch2);
        assert_eq!(ch2.trig().level, acq::trig_level(0, 12));
        assert_eq!(serial_setup(uart).trig_channel(), ChannelId::Ch1);
        // one home: the channel is the one the register writer puts in the source row
        assert_eq!(
            crate::serial_rows::trigger_rows(i2c, SerialValue::default()).source_ch2,
            serial_setup(i2c).trig_channel() == ChannelId::Ch2
        );
    }

    /// Every other trigger type keeps the Source item's channel, whatever the decode options say.
    #[test]
    fn edge_trigger_level_keeps_the_source_channel() {
        let mut s = serial_setup(dm::with_protocol(dm::DEFAULT, Protocol::I2c));
        s.trig_qual.kind = TrigKind::Edge;
        assert_eq!(s.trig_channel(), ChannelId::Ch1);
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch1, acq::trig_level(25, 12)));
        s.trig_source = ChannelId::Ch2;
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch2, acq::trig_level(0, 12)));
        s.trig_qual.kind = TrigKind::Pulse;
        assert_eq!(s.trig_channel(), ChannelId::Ch2);
    }

    /// A same-setup restart (generation bumped) is another record; another setup or none too.
    #[test]
    fn same_record_needs_setup_and_generation() {
        let s = Setup::default();
        let other = Setup { tb: s.tb.slower(1), ..s };
        assert!(same_record(&s, 7, Some(&s), 7));
        assert!(!same_record(&s, 7, Some(&s), 8));
        assert!(!same_record(&s, 7, Some(&other), 7));
        assert!(!same_record(&s, 7, None, 7));
    }

    /// The effective segment count of every `Depth` x channel count x
    /// Peak x timebase x choice (0..=5) = min(2^choice, the most that fit the record format),
    /// written out per (depth, format) here, not derived from `seg_log2_of`. A segmented record is
    /// a slot record (never deep), its ring is one segment, its arming need stays below that ring
    /// at both split ends, it ends by itself (held like a finished Single) and a STOP abandons the
    /// segment in flight. Roll is 1 at every choice.
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    /// Most segments (log2) per (depth, format): format 0 DUAL, 1 SINGLE (interleave), 2 PEAK; deep
    /// = 0.
    fn most_segments_log2(d: Depth, fmt: usize) -> u8 {
        match d {
            Depth::K4 => [3, 4, 3][fmt],
            Depth::K8 => [2, 3, 2][fmt],
            Depth::S8K => [2, 3, 2][fmt],
            Depth::S16K => [1, 2, 1][fmt],
            Depth::K32 => [0, 1, 0][fmt], // DUAL / PEAK 32K are deep
            Depth::K64 => 0,              // deep, one channel SINGLE
        }
    }

    /// The record of a setup with `want` > 0 segments: a slot record that STOP abandons, its ring
    /// one segment, its split bounds inside the ring.
    fn assert_segment_record_fits(s: &Setup, depth: Depth, want: u8) {
        let a = s.acq();
        let r = a.derive().regs;
        let elem = if r.mode.is_peak() { 4 } else { 2 };
        assert!(!r.deep() && stop_abandons(s), "{depth:?}: a slot record, STOP abandons");
        assert_eq!(
            r.ring_elems() * elem,
            acq::STORE_BYTES >> want,
            "{depth:?}: ring = one segment"
        );
        assert!(r.record_bytes() <= acq::STORE_BYTES >> want, "{depth:?}: record fits its segment");
        let dom = r.sample_dom();
        let (lo, hi) = a.derive().split_bounds;
        for split in [lo, 0, hi] {
            let e = acq::Acq { split, ..a }.derive().regs;
            assert!(
                u32::from(e.pre) + u32::from(e.post) < e.ring_elems()
                    && dom * u32::from(e.pre) <= e.samples,
                "{depth:?} split {split}"
            );
        }
    }

    #[test]
    fn effective_segments_per_depth_format_and_choice() {
        let mut seen = [[false; 3]; 6];
        for (di, depth) in Depth::ALL.into_iter().enumerate() {
            for ch in [[true, false], [false, true], [true, true]] {
                for peak in [false, true] {
                    for tb in Tb::ALL.into_iter().take(acq::ROLL_FROM_TB.index()) {
                        for choice in 0..=5u8 {
                            let base = Setup {
                                depth,
                                tb,
                                mode: if peak { AcqMode::Peak } else { AcqMode::Sample },
                                sweep: Sweep::Normal,
                                seg_lp: SegLp::of_segments(choice),
                                ..Setup::default()
                            };
                            let s = Setup {
                                ch: [
                                    Channel { on: ch[0], ..base.ch[0] },
                                    Channel { on: ch[1], ..base.ch[1] },
                                ],
                                ..base
                            };
                            let a = s.acq();
                            let r = a.derive().regs;
                            let fmt = if r.mode.is_peak() {
                                2
                            } else if r.interleave {
                                1
                            } else {
                                0
                            };
                            seen[di][fmt] = true;
                            let want =
                                choice.min(acq::SEG_LOG2_MAX).min(most_segments_log2(depth, fmt));
                            assert_eq!(
                                r.seg_log2, want,
                                "{depth:?} fmt {fmt} ch {ch:?} tb {tb:?} choice {choice}"
                            );
                            assert_eq!(
                                (a.derive().segments(), r.segments()),
                                (1 << want, 1 << want),
                                "{depth:?}"
                            );
                            assert_eq!(
                                acq::seg_log2_of(&r, choice),
                                want,
                                "the rule ignores the written seg_log2"
                            );
                            assert_eq!(
                                stops_by_itself(&s),
                                want > 0,
                                "{depth:?} fmt {fmt} choice {choice}"
                            );
                            if want == 0 {
                                continue;
                            }
                            assert_segment_record_fits(&s, depth, want);
                        }
                    }
                }
            }
        }
        // every format the table names is reached (K64 SINGLE only; K32 DUAL / PEAK deep); the
        // HDS2202 has SINGLE at no other depth, and its settings refuse K64
        let formats = [true, !crate::is_hds2202(), true];
        assert!(seen[..5] == [formats; 5] && seen[5][1], "{seen:?}");
        // roll: one scan record whatever the choice; deep: the choice is inert
        let roll = Setup {
            tb: acq::ROLL_FROM_TB,
            sweep: Sweep::Auto,
            seg_lp: SegLp::of_segments(4),
            ..Setup::default()
        };
        let rolled = roll.acq().derive();
        assert_eq!(
            (rolled.segments(), rolled.regs.seg_log2, stops_by_itself(&roll)),
            (1, 0, false)
        );
        let deep = Setup { depth: Depth::K32, seg_lp: SegLp::of_segments(4), ..Setup::default() };
        let d = deep.acq().derive();
        assert!(d.deep() && d.segments() == 1 && !stops_by_itself(&deep));
    }

    /// Stepping the segments of a held sequence with Persist on shows segment k alone,
    /// RUN/STOP-held or not: each step is one record generation (`stepped`: `Feed::stepped`) and
    /// restarts the hold; the re-runs of one held segment do not feed again. The fill feeds every
    /// frame (each shows the newest finished segment), as a running acquisition.
    #[test]
    fn persist_over_stepped_segments() {
        use crate::hold::{Feed, Hold, HoldMode};
        use crate::spans::LaneOwner;
        use crate::spans::{EMPTY, SPAN_COLS, Span};
        let s = Setup { sweep: Sweep::Normal, seg_lp: SegLp::of_segments(3), ..Setup::default() };
        assert_eq!(s.acq().derive().segments(), 8);
        let mut h = Hold::new();
        h.set_mode(HoldMode::Persist);
        let mut feed_row = |y: i8, gen: u32, stopped: bool, held: bool, ms: u32| {
            let mut fr = [[EMPTY; SPAN_COLS]; 2];
            fr[0] = [Span { top: y, bottom: y }; SPAN_COLS];
            let feed = Feed {
                setup: &s,
                gen,
                stopped,
                shot_hold: false,
                single: fed_once(&s, held),
                stepped: stepped(&s, held),
                ms,
                lane1: LaneOwner::Ch2,
                fft: None,
            };
            h.apply(&mut fr, feed);
            fr[0][0]
        };
        let span = |top: i8, bottom: i8| Span { top, bottom };
        assert!(
            !fed_once(&s, false)
                && fed_once(&s, true)
                && fed_once(&Setup { sweep: Sweep::Single, ..Setup::default() }, false)
        );
        assert!(
            stepped(&s, true)
                && !stepped(&s, false)
                && !stepped(&Setup { sweep: Sweep::Single, ..Setup::default() }, true)
        );
        // the fill (generation 1, running): each pass shows the newest finished segment and feeds
        assert_eq!(feed_row(0, 1, false, false, 0), span(0, 0));
        assert_eq!(feed_row(10, 1, false, false, 100), span(10, 0));
        // the sequence ends (held, same generation): no further feed
        assert_eq!(feed_row(20, 1, false, true, 200), span(10, 0));
        // step to a segment (generation 2): it replaces the picture; its re-runs do not feed again
        assert_eq!(feed_row(30, 2, false, true, 300), span(30, 30));
        assert_eq!(feed_row(40, 2, false, true, 400), span(30, 30));
        assert_eq!(feed_row(-20, 3, false, true, 500), span(-20, -20));
        // RUN/STOP held: the stop (generation 4) and each step (generation 5, 6) show their own
        // segment
        assert_eq!(feed_row(50, 4, true, true, 600), span(50, 50));
        assert_eq!(
            feed_row(60, 5, true, true, 700),
            span(60, 60),
            "stopped: a stepped segment shows segment k"
        );
        assert_eq!(feed_row(70, 5, true, true, 800), span(60, 60));
        assert_eq!(feed_row(-30, 6, true, true, 900), span(-30, -30));
    }

    /// FFT of a running roll record is off; held roll and every non-roll record keep it.
    #[test]
    fn fft_follows_the_record_state() {
        let roll = Setup { tb: acq::ROLL_FROM_TB, sweep: Sweep::Auto, ..Setup::default() };
        assert!(roll.roll());
        assert!(!fft_allowed(&roll, &RecordView::RUNNING), "running roll: no FFT");
        assert!(fft_allowed(&roll, &RecordView::STOPPED), "held roll record");
        for setup in [
            Setup { tb: Tb::Ms20, ..roll },
            Setup { sweep: Sweep::Normal, ..roll },
            Setup { xy: true, ..roll },
        ] {
            assert!(!setup.roll());
            assert!(
                fft_allowed(&setup, &RecordView::RUNNING)
                    && fft_allowed(&setup, &RecordView::STOPPED),
                "{setup:?}"
            );
        }
    }

    /// At K4 DUAL (any timebase): split in [-2000, 1993] = post in [TRIG_LATENCY, 3999], pre +
    /// post + 1 = 4000; inside the pan range the words stay the centred ones.
    #[test]
    fn k4_dual_split_bounds() {
        let a = Setup { tb: Tb::Us200, ..Setup::default() }.acq();
        assert_eq!(a.derive().split_bounds, (-2000, 1993));
        for (split, post) in [(-2000, 3999), (0, 1999), (1993, 6)] {
            let r = acq::Acq { split, ..a }.derive().regs;
            assert_eq!((r.post, r.pre + r.post + 1), (post, 4000), "split {split}");
        }
        let div = Tb::Us200.ns() as i64 * 1000;
        for h in [-2 * div, 0, div] {
            assert_eq!(
                Setup { tb: Tb::Us200, h_pos_ps: h, ..Setup::default() }.acq(),
                a,
                "inside the pan range: split 0"
            );
        }
        let (lo, hi) = Window::h_range_ps(&a);
        assert_eq!((lo, hi), (-10 * div, 1_994_400_000), "-10.00 / +9.972 div");
    }

    /// Segments and the low-pass share `Setup::seg_lp` without touching each other, and a value
    /// above its last option is kept inside its field.
    #[test]
    fn seg_lp_byte_holds_both_choices() {
        let mut s = Setup::default();
        for seg in 0..=4u8 {
            for lp in 0..=4u8 {
                s.seg_lp.set_segments(seg);
                s.seg_lp.set_lp(lp);
                assert_eq!((s.seg_lp.segments(), s.seg_lp.lp()), (seg, lp));
                s.seg_lp.set_segments(0);
                assert_eq!((s.seg_lp.segments(), s.seg_lp.lp()), (0, lp));
                s.seg_lp.set_lp(0);
                assert_eq!(s.seg_lp, SegLp::OFF);
            }
        }
        assert_eq!(
            Setup { seg_lp: SegLp::of_segments(3), ..Setup::default() }.acq().lp,
            0,
            "a literal sets Segments only"
        );
        let mut s = Setup::default();
        s.seg_lp.set_segments(u8::MAX);
        s.seg_lp.set_lp(u8::MAX);
        assert_eq!((s.seg_lp.segments(), s.seg_lp.lp()), (SEG_CHOICE_MAX, ACQ_LP_MAX));
        let mut s = Setup::default();
        s.seg_lp.set_lp(2);
        assert_eq!((s.acq().lp, s.acq().derive().regs.lp, s.acq().derive().segments()), (2, 2, 1));
    }
}
