//! Saved settings of the HDS307S app: SYSTEM/NSETUP.BIN on the SPI0 user drive `1:` (through crate
//! `fat`); `no_std`. Never TABLE.BIN: that is the original firmware's calibration working copy.
//! Main items: `Store` (open / load / save / slot recall), `Saved` / `State` (what is stored),
//! `encode` / `decode`, `blocks` (the calibration values and the generator state behind the
//! record), `upgrade_record` (the bootloader's status page) and `crash_count` (restarts by the
//! watchdog, shared with the bootloader). The fw glue is
//! fw/src/settings_io.rs. Host tests (cwd `mcu/`): `cargo test -p settings --target
//! x86_64-unknown-linux-gnu` (need dosfstools + mtools). File format and load / save rules: below
//! the attributes.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

// File = 2 sectors (`fat::SECTOR`; copy A = sector 0, copy B = sector 1). Each copy is one record:
//   bytes     content
//   0..4      magic "NSET"
//   4..6      format version (LE)
//   6..8      menu value count M (LE)
//   8..12     seq (LE)
//   12        slot bitmap (bit i = S(i+1) saved)
//   13..      current state, then S1..S8 (an empty slot = zero bytes), then the CRC-32 (IEEE, LE)
//             of all bytes before it
//   CAL_AT..  the blocks (module `blocks`), each with its own CRC
// State = Setup (SETUP_LEN bytes, see `at`) + the measures mask (2 bytes) + the M menu option
// indices. The menu values own every setting they hold; the setup bytes repeat it (see `State`).
// Load: the valid copy (magic, version, stored M in `MENU_MIN..=M`, CRC, the setup bytes of the
// current state and of every used slot decode by `decode_setup`; a menu value and the measures
// mask are not judged) with the newest seq (wrapping compare) wins; none valid = defaults.
// A record of another VERSION or with more menu values than this build knows is rejected (=
// defaults). A record with fewer menu values (a build before settings were appended) loads: the
// current state and every saved slot are read at the stored count, the menu values past it take
// the caller's defaults, and the next save writes the whole record at M (the slots re-laid out,
// their appended values at the defaults).
// Save: writes the copy that does NOT hold the newest record, seq + 1, so a power cut during the
// write leaves the other copy intact (the cut copy fails its CRC). A record equal to the last
// loaded/saved one is not written again (flash wear).
// The file is created only by `Store::open(.., create = true)`, which the firmware calls only at
// boot before USB starts (the host owns the drive's metadata while it is mounted); afterwards only
// in-place sector rewrites, which fat re-checks against a host change (Error::Changed -> remount +
// lookup + re-read both headers once, never a create).
// The saved reference waveforms R1 to R4 (SYSTEM/NREF.BIN, same file rules) = module `nref`.
// `upgrade_record` is here because the app (fw/src/status_page.rs) and the bootloader
// (boot/src/update.rs) share it.

mod blocks;
pub mod calib;
pub mod crash_count;
pub(crate) mod fixed_file;
pub mod nref;
mod store;
pub mod table;
pub mod update_file;
pub mod upgrade_record;

use fat::Sector;
use scope_core::acq::Sweep;
use scope_core::acq::{Depth, Slope, TIMEBASES};
use scope_core::acq::{
    SerialValue, SerialWord, TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES, TrigKind, TrigQual,
};
use scope_core::channel::ChannelId;
use scope_core::crc::crc32;
use scope_core::fe::{Channel, Coupling, POS_SPAN, RANGE_MAX, RANGE_MIN};
pub use scope_core::gen_settings::{GEN_SAVED_LEN, GenSaved};
use scope_core::phase::Stored;
pub use scope_core::phase::{CapPhase, PhaseKey};
use scope_core::selfcal::Correction;
use scope_core::start::Setup;
pub use store::{Found, Store};

pub const DIR: &str = "SYSTEM";
pub const PATH: &str = "SYSTEM/NSETUP.BIN";
const FILE: fixed_file::Fixed = fixed_file::Fixed { path: PATH, name: "NSETUP.BIN" };
/// Copies A and B.
const COPIES: u32 = 2;
/// Saved setups S1..S8 (manual 'Save Settings').
pub const SLOTS: usize = 8;
const MAGIC: [u8; 4] = *b"NSET";
/// Bump on any change of the setup bytes or the header: a record of another VERSION fails validation and the app
/// starts from defaults. Appending menu values needs no bump (stored M, see `MENU_MIN`).
const VERSION: u16 = 6;
/// Menu value count of the first VERSION 6 record: the least stored M that loads (appended settings
/// only grow M). The app's menu table (`ui::menu::SETTINGS`) never holds fewer: the fw asserts it.
pub const MENU_MIN: usize = 37;
const HEADER: usize = 13;
pub const SETUP_LEN: usize = 35;
/// First byte of the blocks behind the record in a copy (module `blocks`); the record must end before
/// it.
const CAL_AT: usize = 3072;

/// What a self-cal correction was measured on: the FPGA image (id 0xBE, build 0x06) and the revision of the fw's
/// arithmetic (`scope_core::selfcal::ARITH_REV`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalOn {
    pub image: u16,
    pub build: u16,
    pub rev: u16,
}

impl CalOn {
    /// This fw on the loaded image.
    pub fn now(image: u16, build: u16) -> CalOn {
        CalOn { image, build, rev: scope_core::selfcal::ARITH_REV }
    }
}

/// What the stored correction is worth on the running system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalCheck {
    /// No stored correction: the master record alone applies, no note (as before).
    NoneStored,
    /// Measured on this FPGA build and arithmetic: applied, no note.
    Fits,
    /// Measured on another build or arithmetic, or not known on which (a record of an older fw): applied, and the note
    /// "Self-cal needed" is shown.
    Repeat,
}

impl CalCheck {
    /// The stored correction is put in force. Also for `Repeat`: its cells are mostly the offsets of the analog front end
    /// (up to several codes), which no build changes; the digital part of an image or of the fw's rounding moves the
    /// level by about one code. Dropping it would leave the larger error until the next Self-cal.
    pub const fn applies(self) -> bool {
        !matches!(self, CalCheck::NoneStored)
    }
    /// The note "Self-cal needed" is shown (once per boot).
    pub const fn note(self) -> bool {
        matches!(self, CalCheck::Repeat)
    }
}

/// `stored` = a correction is stored, `on` = what it was measured on (None = not known), `now` = the running system.
pub fn selfcal_check(stored: bool, on: Option<CalOn>, now: CalOn) -> CalCheck {
    match (stored, on) {
        (false, _) => CalCheck::NoneStored,
        (true, Some(on)) if on == now => CalCheck::Fits,
        (true, _) => CalCheck::Repeat,
    }
}

/// The identity of a unit's calibration master for the self-cal block: CRC-32 over its offset DAC tables, dac_lo then
/// dac_hi, channel 1 then 2, 16 ranges each, u16 LE (the order of `fe::Cal`).
pub fn master_crc(cal: &scope_core::fe::Cal) -> u32 {
    /// Two tables (dac_lo, dac_hi) x 2 channels x 16 ranges x 2 bytes.
    const TABLE_BYTES: usize = 2 * 2 * 16 * 2;
    let mut bytes = [0u8; TABLE_BYTES];
    let cells = cal.dac_lo.iter().chain(cal.dac_hi.iter()).flatten();
    for (i, v) in cells.enumerate() {
        bytes[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
    }
    crc32(0, &bytes)
}

/// The stored phase is used only when all three key fields equal the loaded configuration's.
pub fn stored_phase_for(stored: Option<CapPhase>, loaded: PhaseKey) -> Stored {
    match stored {
        None => Stored::NoneStored,
        Some(p) if p.key == loaded => Stored::Match(p.phase),
        Some(_) => Stored::Mismatch,
    }
}

/// What the user set: the instrument setup + the menu option indices (ui::menu values, M =
/// ui::menu::SETTINGS) + the chosen measurement types (ui::menu measures mask; the loader's
/// Menu::set_measures drops bits past the known types).
///
/// A setting of a menu is in both: channel on, coupling and bandwidth, depth and the trigger but
/// its level. The menu value is its owner. The copy in `setup` is range-checked and no loader puts
/// it in force: `App::new` and `App::load_state` (app/src/command.rs) derive it from the menu.
/// Invert has no menu value: `setup` owns it (`UserSettings::load_setup_choices`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State<const M: usize> {
    pub setup: Setup,
    pub menu: [u8; M],
    pub measures: u16,
}

/// The whole saved file content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saved<const M: usize> {
    pub current: State<M>,
    /// Self-cal result (None = never run: the master record alone).
    pub selfcal: Option<Correction>,
    /// What `selfcal` was measured on (None = not known: a record without the block).
    pub selfcal_on: Option<CalOn>,
    /// Generator zero trim in band-ref counts (None = never set: the master record alone).
    pub gen_zero: Option<i16>,
    /// Per channel the gain of the other ADC half measured with a signal (`HalfMatch::gain`, console SCAL GAIN; 0 = not
    /// measured: the correction keeps the gain of the Self-cal sweep).
    pub half_gain: [i16; 2],
    /// Stored capture phase (None = never scanned clean: the first start() scans).
    pub phase: Option<CapPhase>,
    /// Generator state (GN_AT; None = a record without the block: the generator's power-up state).
    pub gen: Option<GenSaved>,
}

impl<const M: usize> Saved<M> {
    /// `current` and no stored value of the hardware or the generator (every block none).
    pub const fn new(current: State<M>) -> Self {
        Saved {
            current,
            selfcal: None,
            selfcal_on: None,
            gen_zero: None,
            half_gain: [0; 2],
            phase: None,
            gen: None,
        }
    }

    /// Stores a Self-cal result; a gain of the halves measured with a signal replaces the one of its sweep.
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    pub fn set_selfcal(&mut self, mut c: Correction, on: Option<CalOn>) {
        for ch in 0..2 {
            put_half_gain(&mut c, ch, self.half_gain[ch]);
        }
        (self.selfcal, self.selfcal_on) = (Some(c), on);
    }

    /// Stores the gain of the halves of channel `ch` (0-based) measured with a signal; true = the stored correction takes it
    /// too. False: there is none, or it has no match of the halves (its trim is missing), so the gain waits for the next
    /// Self-cal.
    pub fn set_half_gain(&mut self, ch: usize, gain: i16) -> bool {
        self.half_gain[ch] = gain;
        self.selfcal.as_mut().is_some_and(|c| put_half_gain(c, ch, gain))
    }

    /// Stores the offset trim of the halves of channel `ch` (0-based; console `SCAL TRIM`) into the stored correction, as
    /// the Self-cal's own sweep gives it; gain of the halves, the other channel and every cell stay. True = stored. False: there
    /// is no stored correction, or it has no match of the halves (gain 0), so nothing changed.
    pub fn set_half_trim(&mut self, ch: usize, trim: i16) -> bool {
        match self.selfcal.as_mut() {
            Some(c) if c.halves[ch].gain() != 0 => {
                c.halves[ch] = c.halves[ch].with_trim(trim);
                true
            }
            _ => false,
        }
    }

    /// The running state of one pass (fw settings_io `Saver::note`): true = `now` differs from the current state (the
    /// caller arms a save). The generator state `gen` is taken silently: a generator change alone arms no write (flash
    /// wear); it rides the next save.
    pub fn take(&mut self, now: State<M>, gen: GenSaved) -> bool {
        self.gen = Some(gen);
        let changed = now != self.current;
        self.current = now;
        changed
    }
}

/// `gain` (0 = none) into the measured match of the halves of channel `ch`; false = nothing changed hands.
fn put_half_gain(c: &mut Correction, ch: usize, gain: i16) -> bool {
    let put = gain != 0 && c.halves[ch].gain() != 0;
    if put {
        c.halves[ch] = c.halves[ch].with_gain(gain);
    }
    put
}

/// S1..S8 live on the drive only (not in RAM, to save RAM). A save carries the slots of the newest valid copy over and
/// applies one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotOp<const M: usize> {
    Keep,
    /// Save Setting: slot i = the state (i < SLOTS; `Store::save` answers Invalid for more).
    Put(usize, State<M>),
    /// Console `SLOT CLR n`: slot i empty, the other slots stay.
    Clear(usize),
    /// Factory Setting: every slot empty.
    ClearAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    Fat(fat::Error<E>),
    /// NSETUP.BIN exists but is not a file of exactly 2 sectors (a host put it there): never written.
    BadFile,
    /// What the caller asked to store is out of range (a state field, a slot index): nothing
    /// written.
    Invalid,
    /// The copy that holds the newest record reads as damaged, also after the file was found again:
    /// nothing written, nothing recalled.
    Damaged,
}

impl<E> From<fat::Error<E>> for Error<E> {
    fn from(e: fat::Error<E>) -> Self {
        Error::Fat(e)
    }
}

/// Byte places in the setup bytes (`SETUP_LEN`): the one table `encode_setup` and `decode_setup`
/// share. Per channel `CH_LEN` bytes from `CH`: on and Invert, coupling, range, position (i16 LE),
/// bandwidth limit.
mod at {
    pub(super) const CH: usize = 0;
    pub(super) const CH_LEN: usize = 6;
    /// Bit 0 = on, bit 1 = Invert.
    pub(super) const ON: usize = 0;
    pub(super) const COUPLING: usize = 1;
    pub(super) const RANGE: usize = 2;
    pub(super) const POS: usize = 3;
    pub(super) const BW_LIMIT: usize = 5;
    pub(super) const TB: usize = 12;
    pub(super) const DEPTH: usize = 13;
    pub(super) const TRIG_SOURCE: usize = 14;
    pub(super) const SLOPE: usize = 15;
    pub(super) const SWEEP: usize = 16;
    /// i16 LE.
    pub(super) const TRIG_LEVEL: usize = 17;
    /// i64 LE.
    pub(super) const H_POS: usize = 19;
    pub(super) const TRIG_AC: usize = 27;
    pub(super) const TRIG_KIND: usize = 28;
    pub(super) const TRIG_SHORTER: usize = 29;
    pub(super) const TRIG_TIME: usize = 30;
    pub(super) const TRIG_BAND: usize = 31;
    pub(super) const TRIG_HOLDOFF: usize = 32;
    /// u16 LE, 12 bits.
    pub(super) const SERIAL: usize = 33;
}

/// The setup as `SETUP_LEN` bytes, laid out by `at`: both channels, then the timebase, depth and
/// trigger fields.
pub fn encode_setup(s: &Setup, out: &mut [u8; SETUP_LEN]) {
    for (i, ch) in s.ch.iter().enumerate() {
        let o = &mut out[at::CH + at::CH_LEN * i..at::CH + at::CH_LEN * (i + 1)];
        o[at::ON] = u8::from(ch.on) | u8::from(ch.invert) << 1;
        o[at::COUPLING] = match ch.coupling {
            Coupling::Dc => 0,
            Coupling::Ac => 1,
            Coupling::Gnd => 2,
        };
        o[at::RANGE] = ch.range;
        o[at::POS..at::POS + 2].copy_from_slice(
            &(ch.pos.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes(),
        );
        o[at::BW_LIMIT] = u8::from(s.bw_limit[i]);
    }
    out[at::TB] = s.tb;
    out[at::DEPTH] = match s.depth {
        Depth::K4 => 0,
        // take-run depths (MCU-side analysis records, console only) are test settings: stored as
        // the menu's 8K (the menu sets the depth again at boot)
        Depth::K8 | Depth::S8K | Depth::S16K => 1,
        Depth::K32 => 2,
        Depth::K64 => 3,
    };
    out[at::TRIG_SOURCE] = s.trig_source as u8;
    out[at::SLOPE] = match s.slope {
        Slope::Rising => 0,
        Slope::Falling => 1,
    };
    out[at::SWEEP] = s.sweep as u8;
    out[at::TRIG_LEVEL..at::TRIG_LEVEL + 2].copy_from_slice(
        &(s.trig_level_px.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes(),
    );
    out[at::H_POS..at::H_POS + 8].copy_from_slice(&s.h_pos_ps.to_le_bytes());
    out[at::TRIG_AC] = u8::from(s.trig_ac);
    let q = s.trig_qual;
    out[at::TRIG_KIND] = q.kind as u8;
    out[at::TRIG_SHORTER] = u8::from(q.shorter);
    out[at::TRIG_TIME] = q.time;
    out[at::TRIG_BAND] = q.band;
    out[at::TRIG_HOLDOFF] = q.holdoff;
    out[at::SERIAL..at::SERIAL + 2].copy_from_slice(&q.serial().to_le_bytes());
}

fn flag(b: u8) -> Option<bool> {
    match b {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The setup in `b`; None when any field is out of its range (the record is then invalid). Not the
/// exact inverse of `encode_setup`: a 64K depth with another channel count than one loads as 32K
/// (`scope_core::focus::coerce_depth`).
pub fn decode_setup(b: &[u8; SETUP_LEN]) -> Option<Setup> {
    let mut s = Setup::default();
    for i in 0..2 {
        let o = &b[at::CH + at::CH_LEN * i..at::CH + at::CH_LEN * (i + 1)];
        let pos = i32::from(i16::from_le_bytes([o[at::POS], o[at::POS + 1]]));
        if !(RANGE_MIN..=RANGE_MAX).contains(&o[at::RANGE])
            || !(-POS_SPAN..=POS_SPAN).contains(&pos)
        {
            return None;
        }
        let coupling = match o[at::COUPLING] {
            0 => Coupling::Dc,
            1 => Coupling::Ac,
            2 => Coupling::Gnd,
            _ => return None,
        };
        s.ch[i] = Channel {
            on: o[at::ON] & 1 != 0,
            coupling,
            range: o[at::RANGE],
            pos,
            // a build that knows bit 0 alone rejects a copy with Invert On
            invert: flag(o[at::ON] >> 1)?,
        };
        s.bw_limit[i] = flag(o[at::BW_LIMIT])?;
    }
    if b[at::TB] as usize >= TIMEBASES {
        return None;
    }
    s.tb = b[at::TB];
    s.depth = match b[at::DEPTH] {
        0 => Depth::K4,
        1 => Depth::K8,
        // deep record (deep-depth review, no version bump: an older firmware rejects the record -> defaults)
        2 => Depth::K32,
        // one-channel 64K (deep-depth): loaded with another channel count it becomes 32K
        3 => scope_core::focus::coerce_depth([s.ch[0].on, s.ch[1].on], Depth::K64, false),
        _ => return None,
    };
    s.trig_source = ChannelId::from_index(usize::from(b[at::TRIG_SOURCE]))?;
    s.slope = match b[at::SLOPE] {
        0 => Slope::Rising,
        1 => Slope::Falling,
        _ => return None,
    };
    s.sweep = match b[at::SWEEP] {
        0 => Sweep::Auto,
        1 => Sweep::Normal,
        2 => Sweep::Single,
        _ => return None,
    };
    s.trig_level_px = i32::from(i16::from_le_bytes([b[at::TRIG_LEVEL], b[at::TRIG_LEVEL + 1]]));
    // Any value: the controls re-clamp it to the record at the next change, Window::at at every start.
    s.h_pos_ps = i64::from_le_bytes(b[at::H_POS..at::H_POS + 8].try_into().unwrap());
    s.trig_ac = flag(b[at::TRIG_AC])?;
    let serial = u16::from_le_bytes([b[at::SERIAL], b[at::SERIAL + 1]]);
    if b[at::TRIG_KIND] > TrigKind::Serial as u8
        || serial > 0xFFF
        || b[at::TRIG_TIME] as usize >= TRIG_TIMES
        || b[at::TRIG_BAND] as usize >= TRIG_BANDS
        || b[at::TRIG_HOLDOFF] as usize >= TRIG_HOLDOFFS
    {
        return None;
    }
    s.trig_qual = TrigQual {
        kind: TrigKind::from_index(b[at::TRIG_KIND]),
        shorter: flag(b[at::TRIG_SHORTER])?,
        time: b[at::TRIG_TIME],
        band: b[at::TRIG_BAND],
        holdoff: b[at::TRIG_HOLDOFF],
        serial_word: SerialWord::ZERO,
    }
    .with_serial_value(SerialValue { id: u32::from(serial), ..SerialValue::default() });
    Some(s)
}

/// Bytes of the measures mask, right after the setup.
const MEAS_LEN: usize = 2;

const fn state_len(m: usize) -> usize {
    SETUP_LEN + MEAS_LEN + m
}

/// Menu value count stored in a copy's header.
fn stored_m(b: &[u8]) -> usize {
    u16::from_le_bytes([b[6], b[7]]) as usize
}

/// Record length without the CRC.
pub const fn record_len(m: usize) -> usize {
    HEADER + (1 + SLOTS) * state_len(m)
}

#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn put_state<const M: usize>(s: &State<M>, out: &mut [u8]) {
    let mut sb = [0u8; SETUP_LEN];
    encode_setup(&s.setup, &mut sb);
    out[..SETUP_LEN].copy_from_slice(&sb);
    out[SETUP_LEN..SETUP_LEN + MEAS_LEN].copy_from_slice(&s.measures.to_le_bytes());
    let m0 = SETUP_LEN + MEAS_LEN;
    out[m0..m0 + M].copy_from_slice(&s.menu);
}

/// One stored state `b` (its length says the stored menu value count, at most M); the menu values past it = `defaults`.
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn get_state<const M: usize>(b: &[u8], defaults: &[u8; M]) -> Option<State<M>> {
    let setup = decode_setup(b[..SETUP_LEN].try_into().unwrap())?;
    let measures = u16::from_le_bytes([b[SETUP_LEN], b[SETUP_LEN + 1]]);
    let mut menu = *defaults;
    let m = b.len() - SETUP_LEN - MEAS_LEN;
    menu[..m].copy_from_slice(&b[SETUP_LEN + MEAS_LEN..]);
    Some(State { setup, menu, measures })
}

/// `out` holds a valid copy stored with fewer menu values (`old`): lay S1..S8 out at the stride of M, last slot first
/// (the new stride is larger, so no slot is overwritten before it moved); every slot's appended values take
/// `defaults` (an empty slot too: its bitmap bit keeps `check` from reading it).
fn widen_slots<const M: usize>(out: &mut Sector, old: usize, defaults: &[u8; M]) {
    let (lo, l) = (state_len(old), state_len(M));
    for slot in (1..=SLOTS).rev() {
        let (from, to) = (HEADER + slot * lo, HEADER + slot * l);
        out.copy_within(from..from + lo, to);
        out[to + lo..to + l].copy_from_slice(&defaults[old..]);
    }
}

/// Where the slots S1..S8 of an encoded copy come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slots {
    /// None is taken over: every slot empty before the `SlotOp`.
    Empty,
    /// The buffer holds the newest valid copy: its slot bitmap and slot area stay.
    Kept,
}

/// What a copy is written with beside its content.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a, const M: usize> {
    pub seq: u32,
    /// `master_crc` of this unit: the self-cal block is bound to it.
    pub master: u32,
    /// The menu values of a factory state: kept slots of a record stored with fewer menu values
    /// (see `widen_slots`) take them for the appended values.
    pub defaults: &'a [u8; M],
}

/// One copy: the record, then 0xFF to the sector end. A record that does not fit one sector is a
/// compile error.
pub fn encode<const M: usize>(
    s: &Saved<M>,
    op: &SlotOp<M>,
    from: Slots,
    ctx: Context<M>,
    out: &mut Sector,
) {
    const { assert!(record_len(M) + 4 <= CAL_AT && M <= u16::MAX as usize) }
    let n = record_len(M);
    let l = state_len(M);
    let slots = HEADER + l..HEADER + (1 + SLOTS) * l;
    let kept = from == Slots::Kept;
    if kept && stored_m(out) < M {
        widen_slots(out, stored_m(out), ctx.defaults);
    }
    let mut bits = if kept { out[12] } else { 0 };
    if !kept || matches!(op, SlotOp::ClearAll) {
        bits = 0;
        out[slots.clone()].fill(0);
    }
    out[..slots.start].fill(0xFF);
    out[slots.end..].fill(0xFF);
    blocks::put_all(s, ctx.master, out);
    out[0..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    out[6..8].copy_from_slice(&(M as u16).to_le_bytes());
    out[8..12].copy_from_slice(&ctx.seq.to_le_bytes());
    put_state(&s.current, &mut out[HEADER..HEADER + l]);
    if let SlotOp::Put(i, st) = op {
        bits |= 1 << i;
        put_state(st, &mut out[HEADER + (1 + i) * l..HEADER + (2 + i) * l]);
    }
    if let SlotOp::Clear(i) = op {
        bits &= !(1 << i);
        out[HEADER + (1 + i) * l..HEADER + (2 + i) * l].fill(0);
    }
    out[12] = bits;
    let crc = crc32(0, &out[..n]);
    out[n..n + 4].copy_from_slice(&crc.to_le_bytes());
}

/// seq of a valid copy (magic, version, stored M in `MENU_MIN..=M`, CRC, and `decode_setup` accepts
/// the setup bytes of the current state and of the used slots); None for anything else (erased,
/// torn, other version, more menu values than M). Menu values and measures are not judged: their
/// readers clamp them.
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
pub fn check<const M: usize>(b: &Sector) -> Option<u32> {
    if b[0..4] != MAGIC {
        return None;
    }
    let m = stored_m(b);
    if u16::from_le_bytes([b[4], b[5]]) != VERSION || !(MENU_MIN..=M).contains(&m) {
        return None;
    }
    let n = record_len(m);
    if n + 4 > CAL_AT || u32::from_le_bytes(b[n..n + 4].try_into().unwrap()) != crc32(0, &b[..n]) {
        return None;
    }
    let l = state_len(m);
    for i in 0..1 + SLOTS {
        let used = i == 0 || b[12] & (1 << (i - 1)) != 0;
        if used
            && decode_setup(b[HEADER + i * l..HEADER + i * l + SETUP_LEN].try_into().unwrap())
                .is_none()
        {
            return None;
        }
    }
    Some(u32::from_le_bytes(b[8..12].try_into().unwrap()))
}

/// Decode a copy into `out` (written only when the copy is valid, see `check`); returns its seq. In place: the fw
/// stack guard allows no frame > 1 KB and a Saved is ~0.7 KB. `master` = `master_crc` of this unit (see `get_cal`).
/// `defaults` = the menu values past the copy's stored count.
pub fn decode_into<const M: usize>(
    b: &Sector,
    master: u32,
    defaults: &[u8; M],
    out: &mut Saved<M>,
) -> Option<u32> {
    let seq = check::<M>(b)?;
    decode_valid(b, master, defaults, out)?;
    Some(seq)
}

/// `decode_into` of a copy `check` already accepted: the caller's check is the only one.
pub(crate) fn decode_valid<const M: usize>(
    b: &Sector,
    master: u32,
    defaults: &[u8; M],
    out: &mut Saved<M>,
) -> Option<()> {
    out.current = get_state(&b[HEADER..HEADER + state_len(stored_m(b))], defaults)?;
    blocks::get_all(b, master, out);
    Some(())
}

/// By value (host tests, tools): (seq, content) of a valid copy.
pub fn decode<const M: usize>(
    b: &Sector,
    master: u32,
    defaults: &[u8; M],
) -> Option<(u32, Saved<M>)> {
    let mut out = Saved::new(State { setup: Setup::default(), menu: [0; M], measures: 0 });
    decode_into(b, master, defaults, &mut out).map(|seq| (seq, out))
}

/// Slot i (0 = S1) of a valid copy; None = empty slot or not a valid copy.
pub fn decode_slot<const M: usize>(b: &Sector, defaults: &[u8; M], i: usize) -> Option<State<M>> {
    check::<M>(b)?;
    let l = state_len(stored_m(b));
    if i >= SLOTS || b[12] & (1 << i) == 0 {
        return None;
    }
    get_state(&b[HEADER + (1 + i) * l..HEADER + (2 + i) * l], defaults)
}

#[cfg(test)]
use blocks::{get_cal, get_cal_on, get_gz, get_hg, get_ph};
#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_blocks;

#[cfg(test)]
mod tests_calib;

#[cfg(test)]
mod tests_found;

#[cfg(test)]
mod tests_table;

#[cfg(test)]
mod tests_garbage;

#[cfg(test)]
#[path = "../../testdata/drive.rs"]
mod test_drive;
