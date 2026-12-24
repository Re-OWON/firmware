//! The instrument setup as the user sets it (`Setup`) and what follows from it, without a bus: the
//! acquisition (`Setup::acq`), the trigger, the render rows, the display window of a record
//! (`display_window`), the written part of a taken record (`Partial`) and the per-setup record
//! rules (`stops_by_itself`, `fed_once`, `stop_abandons`, `same_record`). The bus writes of a
//! start (front end -> acquisition -> trigger -> read-out
//! window -> render, then SCAN, STOP_REQ, RUN and CMD_ARM) are fpgamap `start`.

pub use crate::acq::AcqMode;
use crate::acq::{self, Acq, Depth, Slope, Trig, TrigKind, TrigQual};
use crate::channel::ChannelId;

use crate::decode_menu::PackedOptions;
use crate::fe::{Channel, Coupling};

use crate::window::{Render, TakenRecord, Window};

use crate::acquire::RecordView;
use crate::user::{ACQ_LP_MAX, SEG_CHOICE_MAX};

use crate::acq::Sweep;

/// Instrument state as the user sets it (the subset the first trace needs).
#[derive(Clone, Copy, Debug, Eq, Hash)]
#[expect(
    clippy::derived_hash_with_manual_eq,
    reason = "Hash is derived over all fields; the manual PartialEq (kept out of line, see its doc) compares the same fields, destructured so a new field does not compile until it is compared"
)]
pub struct Setup {
    pub ch: [Channel; 2],
    pub bw_limit: [bool; 2],
    /// Timebase index (acq::TB_LABEL).
    pub tb: u8,
    pub depth: Depth,
    pub trig_source: ChannelId,
    pub slope: Slope,
    pub sweep: Sweep,
    /// Trigger level in pixels above the source channel's GND marker (25 per division).
    pub trig_level_px: i32,
    /// Horizontal (trigger) position: trigger time right of the screen centre in ps (negative = left; manual p13). Kept
    /// in time across timebase changes (the picture scales about the centre); Window::at clamps it to the record.
    pub h_pos_ps: i64,
    /// Trigger menu Coupling AC: the level is an offset from the source's running mean
    /// (TRIG_LEVEL_MODE 1), else absolute (pos + level).
    pub trig_ac: bool,
    /// Trigger type, condition, time, band and holdoff (menu TriggerType.. TriggerHoldoff; saved in the setup
    /// bytes, settings VERSION 5).
    pub trig_qual: TrigQual,
    /// The Measure > Decode options the serial trigger matches with; `PackedOptions::ZERO` for every
    /// other trigger type, so a change of them restarts the acquisition in Mode Serial only.
    pub trig_decode: PackedOptions,
    /// HOR XY mode: the FPGA xy block plots CH1 (X, right) against CH2 (Y, up) over the whole record
    /// (register 0xD0 xy_on). Not in the settings record: it follows the saved menu value (apply_menu).
    pub xy: bool,
    /// Acquisition mode in effect: the menu value with XY and the FFT view off (apply_menu: Sample
    /// there); not in the settings record (it follows the saved menu value, as `xy`). One field for Peak and HiRes: the
    /// Setup byte budget (const assert below). The FPGA PEAK row = AcqDerived::peak_active, its
    /// hires_log2 = `AcqRegs::hires_log2`.
    pub mode: AcqMode,
    /// Pre/post split (`Acq::split`) of the held record this setup shows: a record held by STOP or a
    /// finished Single keeps the split it was recorded with while h_pos pans it (`pan`); `resume_setup` (RUN) re-arms
    /// with the split of h_pos and clears it. None = the split follows h_pos_ps (`acq`); always None in the user setup.
    pub rec_split: RecSplit,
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
            xy,
            mode,
            rec_split,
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
            && xy == other.xy
            && mode == other.mode
            && rec_split == other.rec_split
            && seg_lp == other.seg_lp
    }
}

/// `Setup::rec_split`: an optional split in 4 bytes (i32::MIN = none; Option<i32> takes 8,
/// which the 56 B budget does not hold).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecSplit(i32);

impl RecSplit {
    pub const NONE: Self = Self(i32::MIN);

    pub const fn some(split: i32) -> Self {
        Self(split)
    }

    pub const fn get(self) -> Option<i32> {
        if self.0 == i32::MIN { None } else { Some(self.0) }
    }

    pub fn take(&mut self) -> Option<i32> {
        core::mem::replace(self, Self::NONE).get()
    }
}

impl From<Option<i32>> for RecSplit {
    fn from(o: Option<i32>) -> Self {
        match o {
            Some(s) => Self(s),
            None => Self::NONE,
        }
    }
}

// RAM: AcqState holds 7 copies; a growth past 56 B costs 56 B of stack.
const _: () = assert!(core::mem::size_of::<Setup>() <= 56);

impl Default for Setup {
    /// Both channels on, DC, 1 V/div at the BNC (range 10: `fe::VDIV_UV[10]`; the screen shows it x the probe factor, 10.0 V at the menu default 10X), centred; 500 us/div, 4K, CH1 rising auto at the GND level.
    fn default() -> Self {
        let ch = Channel { on: true, coupling: Coupling::Dc, range: 10, pos: 0, invert: false };
        Setup {
            ch: [ch; 2],
            bw_limit: [false; 2],
            tb: 15,
            depth: Depth::K4,
            trig_source: ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Auto,
            trig_level_px: 0,
            h_pos_ps: 0,
            trig_ac: false,
            trig_qual: TrigQual::EDGE,
            trig_decode: PackedOptions::ZERO,
            xy: false,
            mode: AcqMode::Sample,
            rec_split: RecSplit::NONE,
            seg_lp: SegLp::OFF,
        }
    }
}

/// Two small acquisition choices of `Setup` in one byte (`AcqState` and `Drawn` hold seven copies
/// of a Setup): the Segments choice in the low three bits, the low-pass above them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

    /// This setup without the split of a held record (`rec_split`), as the user setup has it.
    #[must_use]
    pub fn without_rec_split(&self) -> Setup {
        Setup { rec_split: RecSplit::NONE, ..*self }
    }

    /// The acquisition setting, with the record's pre/post split (the one place it is set): the held
    /// record's (`rec_split`), else the split of h_pos_ps (`Window::split_for`: 0 inside today's pan range); a roll
    /// ignores h_pos (split 0) and the segments choice (a roll is one scan record).
    pub fn acq(&self) -> Acq {
        let (a, roll) = self.centred_acq();
        let split = match self.rec_split.get() {
            Some(e) => e,
            None if roll => 0,
            None => Window::split_for(&a, self.h_pos_ps),
        };
        Acq { split, ..a }
    }

    /// Where the window of a take is placed (`Place`): from the trigger, in roll from the end of the record.
    pub fn place(&self) -> crate::window::Place {
        crate::window::Place::of(&self.acq(), self.roll())
    }

    /// The channel the trigger threshold and the level marker belong to: the Source item for every trigger type but
    /// Serial; there the channel the serial engine reads (`serial_rows::source_ch2`: the decode input, for I2C / SPI the
    /// data lane), which `TrigRegs::write` also sets as the source row, whatever the edge Source item says.
    pub fn trig_channel(&self) -> usize {
        if self.trig_qual.kind == TrigKind::Serial {
            usize::from(crate::serial_rows::source_ch2(self.trig_decode.get()))
        } else {
            self.trig_source.index()
        }
    }

    pub fn trig(&self) -> Trig {
        let src = self.trig_channel();
        Trig {
            source: ChannelId::of(src == 1),
            slope: self.slope,
            sweep: self.sweep,
            relative: self.trig_ac,
            // AC: offset from the running mean. HYPOTHESIS: 1 px is 1 code, as in DC; the trigger
            // point of a signal with a known mean proves it. The FPGA sum wraps modulo 256:
            // controls keeps mean + level on the screen at each change. Both couplings share one
            // level.
            level: if self.trig_ac {
                acq::trig_level(0, self.trig_level_px)
            } else {
                acq::trig_level(self.ch[src].pos, self.trig_level_px)
            },
            qual: self.trig_qual,
            decode: self.trig_decode,
        }
    }
}

/// The xy block rows of `setup`. The mapping per channel is the identity (off 0, scale 1.0, pos 0): live
/// sample codes are already screen pixels (the front-end gain carries the V/div, the offset DAC the position; module
/// doc), so X / Y show each channel at its own V/div per division (25 px) and its position moves the figure, as in the
/// time view. The FPGA plots one dot per DUAL record element; one channel off = an empty plane.
/// Live trace: the analog offset DAC carries the channel position, so render Y_POS/Y_OFF = 0 and
/// Y_SCALE = 1.0
/// HYPOTHESIS: the trace sits at its GND marker with these rows; a unit trace off its marker shows
/// it wrong.
pub fn render(setup: &Setup) -> Render {
    Render { xy: setup.xy, ..Render::default() }
}

/// The display window the fw writes for `setup` (start, pan, the shadow's display takes). Triggered: the trigger
/// `h_pos_ps` right of the centre (Window::at). Roll running: the record end (Window::roll), h_pos ignored. Roll
/// `stopped` (RUN/STOP): the frozen end view panned by h_pos (positive = older samples), so STOP keeps the picture where
/// it was (roll review CHANGED: Window::at would jump it to the record centre).
pub fn display_window(setup: &Setup, rec: &RecordView) -> Window {
    let acq = setup.acq();
    match (setup.roll(), rec.stopped) {
        (false, _) => Window::at(&acq, setup.h_pos_ps),
        (true, false) => Window::roll(&acq),
        (true, true) => Window::roll(&acq).panned(&acq, setup.h_pos_ps),
    }
}

/// FFT of the shown record (review): a running roll record is written continuously (valid only up to TAKE_LEN,
/// the part before is stale), so it has no FFT (the FFT slot stays empty: 'no record'); the held (`stopped`) roll record
/// and every non-roll record have one. A roll record with fewer than N valid samples has none either (take::Plan).
pub fn fft_allowed(setup: &Setup, rec: &RecordView) -> bool {
    rec.stopped || !setup.roll()
}

/// Screenshot (Save -> Image): true = stop the running recorder for the read-back (fw acquire::shot_hold). A roll keeps
/// running: the release would restart it and clear the roll; the fw holds the screen uploads while a shot runs, so the
/// file still shows the key-press picture (roll review). A deep record (`AcqDerived::deep`, one
/// store) keeps running the same way: a stop request would cut the record in flight, so a
/// screenshot never cuts a deep record.
pub fn shot_stops(setup: &Setup) -> bool {
    let (acq, roll) = setup.centred_acq();
    !roll && !acq.derive().deep()
}

/// The written part of a taken record (one classifier for the display, the SCPI screen read-out, the
/// CSV exports and the measure / FFT plan), read once per take after its READY.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Partial {
    /// A roll record (running or held, roll review): written in its last `Acq::roll_filled(take_len)`
    /// samples (`take_len` = TAKE_LEN), the samples before are stale data of an earlier fill.
    Roll { take_len: u16 },
    /// A record that can be cut (`Acq::may_be_cut`): written in these samples [lo, hi) (`TakenRecord::samples`).
    /// `triggered` = false: its window counts from the end of the record (`Acq::zero`).
    Cut { lo: i32, hi: i32, triggered: bool },
    /// Every other record: all of it (no register read).
    Whole,
}

impl Partial {
    /// The part of a READY take of `acq` (`roll` = `Acq::roll` of its setup). `read` reads the record's rows (the bus
    /// side: fpgamap `take::read_part`); a record that is always whole reads nothing.
    pub fn of(acq: &Acq, roll: bool, read: impl FnOnce() -> TakenRecord) -> Partial {
        if roll {
            Partial::Roll { take_len: read().len }
        } else if acq.may_be_cut() {
            let r = read();
            let (lo, hi) = r.samples(acq);
            Partial::Cut { lo, hi, triggered: r.triggered }
        } else {
            Partial::Whole
        }
    }

    /// The window of the take counted from the trigger, but the record has none: the take is to be placed again
    /// (`Acq::zero(true)`, CMD_REWINDOW) before it is read.
    pub fn untriggered(self) -> bool {
        matches!(self, Partial::Cut { triggered: false, .. })
    }

    /// The points of `win` that hold no written sample, as (leading, trailing): a roll record = (`Window::roll_miss`,
    /// 0), a cut deep record = `Window::cut_mask`, a whole record (0, 0). An INTERP window of any record = `mask_at`
    /// without a trigger alignment: the window at the end of the pan range of a whole record has points after the last
    /// sample. The display lanes (fpgamap spans) and the CSV window rows (fpgamap csv `WindowRows::mask`) leave them
    /// empty.
    #[inline(never)]
    pub fn mask(self, acq: &Acq, win: &Window) -> (u32, u32) {
        if let crate::window::Mode::Interp(ratio) = win.mode {
            return self.mask_at(acq, win, crate::trig_align::nominal_skip(win, ratio));
        }
        match self {
            Partial::Roll { take_len } => (win.roll_miss(acq, take_len), 0),
            Partial::Cut { lo, hi, .. } => win.cut_mask((lo, hi)),
            Partial::Whole => (0, 0),
        }
    }

    /// `mask` of an INTERP window whose trace starts after `skip` outputs (`Window::interp_mask`; `skip` of the trigger
    /// alignment).
    #[inline(never)]
    pub fn mask_at(self, acq: &Acq, win: &Window, skip: u16) -> (u32, u32) {
        let (lo, hi) = self.samples(acq);
        win.interp_mask((lo as i32, hi as i32), skip)
    }

    /// The written samples [lo, hi) of the record of `acq` (0 .. depth): a roll record = its last
    /// `Acq::roll_filled` samples, a cut deep record = `window::cut_samples` clamped to the record (a complete one =
    /// all of it), a whole record = all of it. The same rule as take::Plan::set_partial.
    pub fn samples(self, acq: &Acq) -> (u32, u32) {
        let depth = acq.depth.samples();
        match self {
            Partial::Roll { take_len } => (depth - acq.roll_filled(take_len).min(depth), depth),
            Partial::Cut { lo, hi, .. } => {
                let hi = hi.clamp(0, depth as i32);
                (lo.clamp(0, hi) as u32, hi as u32)
            }
            Partial::Whole => (0, depth),
        }
    }
}

/// Screen points of `setup`'s read-out (`window::SCREEN_POINTS`) to leave out, as (leading, trailing), from the
/// written part `part` of the taken record: a RUNNING roll record = the screen points of the
/// stale part before its last `Acq::roll_filled(take_len)` samples (`Window::screen_skip`, the same part the display
/// leaves empty), trailing 0; a held (`stopped`) roll record 0, all 600 points; a cut deep record = `Window::screen_cut`
/// of its display window; a complete or whole record (0, 0): always 600 points, those after its last sample (INTERP
/// window at the end of the pan range) hold the value of that one. A complete deep SINGLE record counts without its last
/// sample (`TakenRecord::samples`), so it is cut there.
pub fn screen_cut(setup: &Setup, rec: &RecordView, part: Partial) -> (usize, usize) {
    let points = crate::window::SCREEN_POINTS;
    match part {
        Partial::Roll { take_len } if !rec.stopped => {
            (display_window(setup, rec).screen_skip(&setup.acq(), take_len, points), 0)
        }
        Partial::Cut { lo, hi, .. } => {
            let acq = setup.acq();
            if part.samples(&acq) == (0, acq.depth.samples()) {
                (0, 0)
            } else {
                display_window(setup, rec).screen_cut((lo, hi), points)
            }
        }
        _ => (0, 0),
    }
}

/// The acquisition ends by itself: a Single record, or a segmented one (`AcqDerived::segments` > 1:
/// the recorder
/// fills every segment, then holds, status [0] stopped = 1). Its finished state is the finished-Single hold
/// (`fpgamap::start::held`; RUN/STOP re-arms), and the hold modes feed a record generation once (`hold::Feed::single`).
pub fn stops_by_itself(setup: &Setup) -> bool {
    setup.sweep == Sweep::Single || setup.segmented()
}

/// The hold modes feed one record generation once (`hold::Feed::single`): a Single record, and a held
/// segmented record (`held` = its generation is held, `fpgamap::start::held`), whose every segment step is one
/// generation (playback; `stepped`: each step restarts Persist / Envelope); a segmented record still filling feeds
/// every frame (each shows the newest finished segment), as a running acquisition.
pub fn fed_once(setup: &Setup, held: bool) -> bool {
    setup.sweep == Sweep::Single || stepped(setup, held)
}

/// A held segmented record: its record generations are the stepped segments (playback), each shown alone
/// (`hold::Feed::stepped`): Persist / Envelope restart on a segment change, also on a RUN/STOP-held sequence.
pub fn stepped(setup: &Setup, held: bool) -> bool {
    held && setup.segmented()
}

/// The record in flight is abandoned at a stop: slot mode with a triggered (non-roll) run. A
/// segmented record is a slot-mode record (never deep, never roll: `acq::seg_log2_of`): a stop abandons the
/// segment in flight and the finished segments stay (0x1C seg_count). Deep mode
/// has one store (`AcqDerived::deep`): abandoning its record would leave nothing to show, so it
/// keeps the STOP_REQ-first order
/// and the recorder ends the record at the stop request as far as written; a roll keeps its frozen
/// scan record (abandoning it would leave nothing to show either).
pub fn stop_abandons(setup: &Setup) -> bool {
    shot_stops(setup) // the same rule: neither a roll nor a deep record is stopped / abandoned
}

/// A record taken (or a result computed) for `setup` in record generation `gen` (fw acquire::record_gen, bumped by
/// every start and RUN/STOP press) still belongs to the shown acquisition `now` of generation `now_gen`: same setup and
/// no restart / since. A same-setup restart holds a new record, so the setup alone does not decide.
pub fn same_record(setup: &Setup, gen: u32, now: Option<&Setup>, now_gen: u32) -> bool {
    now == Some(setup) && gen == now_gen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acq::SerialValue;
    use crate::decode_menu::{self as dm, DecodeItem, Protocol};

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

    /// Serial I2C (SCL1 SDA2, Source CH1): the threshold counts from the data lane's (CH2)
    /// position, not from the edge Source's (CH1 pos 25 + 12 = 37 on a wave around 0 never
    /// started).
    #[test]
    fn serial_trigger_level_follows_the_engine_lane() {
        let i2c = dm::with_protocol(dm::DEFAULT, Protocol::I2c);
        let s = serial_setup(i2c);
        assert_eq!(s.trig_channel(), 1);
        let t = s.trig();
        assert_eq!((t.source, t.level), (ChannelId::Ch2, acq::trig_level(0, 12)));
        assert_eq!(t.level, acq::trig_level(s.ch[1].pos, 12));
        // lanes swapped (SDA1 SCL2): the data lane is CH1
        let s = serial_setup(dm::with_lanes_swapped(i2c, true));
        assert_eq!(s.trig_channel(), 0);
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch1, acq::trig_level(25, 12)));
        // SPI follows the same swap bit
        let spi = dm::with_protocol(dm::DEFAULT, Protocol::Spi);
        assert_eq!(serial_setup(spi).trig_channel(), 1);
        assert_eq!(serial_setup(dm::with_lanes_swapped(spi, true)).trig_channel(), 0);
        // a one-lane protocol: the Input item (bit 1), here UART Input CH2 under Source CH1
        let uart = dm::with_protocol(dm::DEFAULT, Protocol::Uart);
        let on_ch2 = DecodeItem::Input.put(uart, 1);
        let ch2 = serial_setup(on_ch2);
        assert!(dm::input_ch2(on_ch2));
        assert_eq!(ch2.trig_channel(), 1);
        assert_eq!(ch2.trig().level, acq::trig_level(0, 12));
        assert_eq!(serial_setup(uart).trig_channel(), 0);
        // one home: the channel is the one the register writer puts in the source row
        assert_eq!(
            crate::serial_rows::trigger_rows(i2c, SerialValue::default()).source_ch2,
            serial_setup(i2c).trig_channel() == 1
        );
    }

    /// Every other trigger type keeps the Source item's channel, whatever the decode options say.
    #[test]
    fn edge_trigger_level_keeps_the_source_channel() {
        let mut s = serial_setup(dm::with_protocol(dm::DEFAULT, Protocol::I2c));
        s.trig_qual.kind = TrigKind::Edge;
        assert_eq!(s.trig_channel(), 0);
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch1, acq::trig_level(25, 12)));
        s.trig_source = ChannelId::Ch2;
        assert_eq!((s.trig().source, s.trig().level), (ChannelId::Ch2, acq::trig_level(0, 12)));
        s.trig_qual.kind = TrigKind::Pulse;
        assert_eq!(s.trig_channel(), 1);
    }

    /// A same-setup restart (generation bumped) is another record; another setup or none too.
    #[test]
    fn same_record_needs_setup_and_generation() {
        let s = Setup::default();
        let other = Setup { tb: s.tb + 1, ..s };
        assert!(same_record(&s, 7, Some(&s), 7));
        assert!(!same_record(&s, 7, Some(&s), 8));
        assert!(!same_record(&s, 7, Some(&other), 7));
        assert!(!same_record(&s, 7, None, 7));
    }

    /// Review table (section 2): the effective segment count of every `Depth` x channel count x Peak x
    /// timebase x choice (0..=5) = min(2^choice, the most that fit the record format), written out per (depth, format)
    /// here, not derived from `seg_log2_of`. A segmented record is a slot record (never deep), its ring is one segment,
    /// its arming need stays below that ring at both split ends, it ends by itself (held like a finished Single) and a
    /// STOP abandons the segment in flight. Roll is 1 at every choice.
    #[test]
    #[expect(
        clippy::match_same_arms,
        reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
    )]
    fn effective_segments_per_depth_format_and_choice() {
        // most segments (log2) per (depth, format): format 0 DUAL, 1 SINGLE (interleave), 2 PEAK; deep = 0
        let most = |d: Depth, fmt: usize| -> u8 {
            match d {
                Depth::K4 => [3, 4, 3][fmt],
                Depth::K8 => [2, 3, 2][fmt],
                Depth::S8K => [2, 3, 2][fmt],
                Depth::S16K => [1, 2, 1][fmt],
                Depth::K32 => [0, 1, 0][fmt], // DUAL / PEAK 32K are deep
                Depth::K64 => 0,              // deep, one channel SINGLE
            }
        };
        let mut seen = [[false; 3]; 6];
        for (di, depth) in Depth::ALL.into_iter().enumerate() {
            for ch in [[true, false], [false, true], [true, true]] {
                for peak in [false, true] {
                    for tb in 0..acq::ROLL_FROM_TB {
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
                            let want = choice.min(acq::SEG_LOG2_MAX).min(most(depth, fmt));
                            assert_eq!(
                                r.seg_log2, want,
                                "{depth:?} fmt {fmt} ch {ch:?} tb {tb} choice {choice}"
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
                            let elem = if r.mode.is_peak() { 4 } else { 2 };
                            assert!(
                                !r.deep() && stop_abandons(&s),
                                "{depth:?}: a slot record, STOP abandons"
                            );
                            assert_eq!(
                                r.ring_elems() * elem,
                                acq::STORE_BYTES >> want,
                                "{depth:?}: ring = one segment"
                            );
                            assert!(
                                r.record_bytes() <= acq::STORE_BYTES >> want,
                                "{depth:?}: record fits its segment"
                            );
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
                    }
                }
            }
        }
        // every format the table names is reached (K64 SINGLE only; K32 DUAL / PEAK deep)
        assert!(
            seen[0] == [true; 3] && seen[1] == [true; 3] && seen[4] == [true; 3] && seen[5][1],
            "{seen:?}"
        );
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
        use crate::chan_math::LaneOwner;
        use crate::hold::{Feed, Hold, HoldMode, setup_key};
        use crate::spans::{EMPTY, SPAN_COLS, Span};
        let s = Setup { sweep: Sweep::Normal, seg_lp: SegLp::of_segments(3), ..Setup::default() };
        assert_eq!(s.acq().derive().segments(), 8);
        let mut h = Hold::new();
        h.set_mode(HoldMode::Persist);
        let mut feed_row = |y: i8, gen: u32, stopped: bool, held: bool, ms: u32| {
            let mut fr = [[EMPTY; SPAN_COLS]; 2];
            fr[0] = [Span { top: y, bottom: y }; SPAN_COLS];
            let feed = Feed {
                key: setup_key(&s),
                gen,
                stopped,
                single: fed_once(&s, held),
                stepped: stepped(&s, held),
                ms,
                lane1: LaneOwner::Ch2,
                fft: 0,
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
        // RUN/STOP held: the stop (generation 4) and each step (generation 5, 6) show their own segment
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
            Setup { tb: acq::ROLL_FROM_TB - 1, ..roll },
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

    /// At K4 DUAL (any timebase): split in [-2000, 1993] = post in [TRIG_LATENCY, 3999], pre + post + 1 =
    /// 4000; inside today's pan range the words stay the centred ones.
    #[test]
    fn k4_dual_split_bounds() {
        let a = Setup { tb: 14, ..Setup::default() }.acq();
        assert_eq!(a.derive().split_bounds, (-2000, 1993));
        for (split, post) in [(-2000, 3999), (0, 1999), (1993, 6)] {
            let r = acq::Acq { split, ..a }.derive().regs;
            assert_eq!((r.post, r.pre + r.post + 1), (post, 4000), "split {split}");
        }
        let div = acq::tb_ns(14) as i64 * 1000;
        for h in [-2 * div, 0, div] {
            assert_eq!(
                Setup { tb: 14, h_pos_ps: h, ..Setup::default() }.acq(),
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
