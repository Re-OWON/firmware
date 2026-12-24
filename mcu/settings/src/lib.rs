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

// File = 2 clusters (copy A = cluster 0, copy B = cluster 1). Each copy is one whole record:
//   0..4 magic "NSET", 4..6 format version (LE), 6..8 menu value count M, 8..12 seq (LE), 12 slot
//   bitmap (bit i = S(i+1) saved), 13.. current state, then S1..S8 (an empty slot = zero bytes),
//   then CRC-32 (IEEE, LE) of bytes 0..that point.
//   State = Setup (SETUP_LEN bytes, see `encode_setup`) + the M menu option indices. The menu values
//   own every setting they hold; the setup bytes repeat it (see `State`).
//   From CAL_AT on: the blocks (module `blocks`), each with its own CRC.
// Load: the valid copy (magic, version, stored M in `MENU_MIN..=M`, CRC, every setup field in range;
// a menu value is not judged) with the newest seq (wrapping compare) wins; none valid = defaults.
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
// in-place cluster rewrites, which fat re-checks against a host change (Error::Changed -> remount +
// lookup + re-read both headers once, never a create).
// The saved reference waveforms R1 to R4 (SYSTEM/NREF.BIN, same file rules) = module `nref`.
// `upgrade_record` is here because the app (fw/src/status_page.rs) and the bootloader
// (boot/src/update.rs) share it.

mod blocks;
pub mod calib;
pub mod crash_count;
pub mod nref;
pub mod table;
pub mod update_file;
pub mod upgrade_record;

use blocks::{get_cal, get_cal_on, get_gz, get_hg, get_ph};
use fat::{Disk, Entry, SECTOR, Sector, Volume};
use scope_core::acq::Sweep;
use scope_core::acq::{Depth, Slope, TIMEBASES};
use scope_core::acq::{
    SerialValue, SerialWord, TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES, TrigKind, TrigQual,
};
use scope_core::crc::crc32;
use scope_core::fe::{Channel, Coupling, POS_SPAN, RANGE_MAX, RANGE_MIN};
pub use scope_core::gen_settings::{GEN_SAVED_LEN, GenSaved};
pub use scope_core::phase::PhaseKey;
use scope_core::phase::Stored;
use scope_core::selfcal::Correction;
use scope_core::start::Setup;

pub const DIR: &str = "SYSTEM";
pub const PATH: &str = "SYSTEM/NSETUP.BIN";
const NAME: &str = "NSETUP.BIN";
/// Copies A and B.
const COPIES: u32 = 2;
/// Saved setups S1..S8 (manual 'Save Settings').
pub const SLOTS: usize = 8;
const MAGIC: [u8; 4] = *b"NSET";
/// Bump on any change of the setup bytes or the header: a record of another VERSION fails validation and the app
/// starts from defaults. Appending menu values needs no bump (stored M, see `MENU_MIN`).
const VERSION: u16 = 6; // 2 = h_pos_ps (horizontal position), 3 = trig_ac (trigger coupling), 4 = measures (chosen
// measurement types), 5 = trigger type / condition / time / band / holdoff (setup bytes 28..33 + 5 menu values);
// 6 = serial trigger value (setup bytes 33..35 + 3 menu values)
/// Menu value count of the first VERSION 6 record: the least stored M that loads (appended settings only grow M).
const MENU_MIN: usize = 37;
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
    let mut bytes = [0u8; 2 * 16 * 2 * 2];
    let cells = cal.dac_lo.iter().chain(cal.dac_hi.iter()).flatten();
    for (i, v) in cells.enumerate() {
        bytes[2 * i..2 * i + 2].copy_from_slice(&v.to_le_bytes());
    }
    crc32(0, &bytes)
}

/// A stored capture phase: the phase scanned on the configuration `key` (0..PERIOD-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapPhase {
    pub key: PhaseKey,
    pub phase: u8,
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
    /// Factory reset: Default Setting; S1..S8 are cleared by the save (SlotOp::ClearAll); the self-cal result stays
    /// (it belongs to the hardware).
    pub fn factory(&mut self, defaults: State<M>) {
        self.current = defaults;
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
            Some(c) if c.halves[ch].gain != 0 => {
                c.halves[ch].trim = trim;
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
    let put = gain != 0 && c.halves[ch].gain != 0;
    if put {
        c.halves[ch].gain = gain;
    }
    put
}

/// S1..S8 live on the drive only (not in RAM, to save RAM). A save carries the slots of the newest valid copy over and
/// applies one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotOp<const M: usize> {
    Keep,
    /// Save Setting: slot i = the state.
    Put(usize, State<M>),
    /// Console `SLOT CLR n`: slot i empty, the other slots stay.
    Clear(usize),
    /// Factory Setting: every slot empty.
    ClearAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    Fat(fat::Error<E>),
    /// NSETUP.BIN exists but is not a file of exactly 2 clusters (a host put it there): never written.
    BadFile,
    /// The encoded record fails its own validation (a state field out of range): nothing written.
    Invalid,
}

impl<E> From<fat::Error<E>> for Error<E> {
    fn from(e: fat::Error<E>) -> Self {
        Error::Fat(e)
    }
}

/// Setup bytes: per channel (CH1, CH2) on, coupling, range, pos (i16 LE), bandwidth limit; then timebase, depth,
/// trigger source, slope, sweep, trigger level (i16 LE), h_pos_ps (i64 LE), trig_ac; VERSION 5: trigger type,
/// condition, time index, band index, holdoff index (one byte each, 28..33).
pub fn encode_setup(s: &Setup, out: &mut [u8; SETUP_LEN]) {
    for (i, ch) in s.ch.iter().enumerate() {
        let o = &mut out[6 * i..6 * i + 6];
        o[0] = u8::from(ch.on);
        o[1] = match ch.coupling {
            Coupling::Dc => 0,
            Coupling::Ac => 1,
            Coupling::Gnd => 2,
        };
        o[2] = ch.range;
        o[3..5].copy_from_slice(
            &(ch.pos.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes(),
        );
        o[5] = u8::from(s.bw_limit[i]);
    }
    out[12] = s.tb;
    out[13] = match s.depth {
        Depth::K4 => 0,
        // shadow depths (MCU-side analysis records, console only) are test settings: stored as the menu's 8K (the
        // menu sets the depth again at boot)
        Depth::K8 | Depth::S8K | Depth::S16K => 1,
        Depth::K32 => 2,
        Depth::K64 => 3,
    };
    out[14] = s.trig_source;
    out[15] = match s.slope {
        Slope::Rising => 0,
        Slope::Falling => 1,
    };
    out[16] = s.sweep as u8;
    out[17..19].copy_from_slice(
        &(s.trig_level_px.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes(),
    );
    out[19..27].copy_from_slice(&s.h_pos_ps.to_le_bytes());
    out[27] = u8::from(s.trig_ac);
    let q = s.trig_qual;
    out[28] = q.kind as u8;
    out[29] = u8::from(q.shorter);
    out[30] = q.time;
    out[31] = q.band;
    out[32] = q.holdoff;
    out[33..35].copy_from_slice(&q.serial().to_le_bytes());
}

fn flag(b: u8) -> Option<bool> {
    match b {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Inverse of `encode_setup`; None when any field is out of its range (the record is then invalid).
pub fn decode_setup(b: &[u8; SETUP_LEN]) -> Option<Setup> {
    let mut s = Setup::default();
    for i in 0..2 {
        let o = &b[6 * i..6 * i + 6];
        let pos = i32::from(i16::from_le_bytes([o[3], o[4]]));
        if !(RANGE_MIN..=RANGE_MAX).contains(&o[2]) || !(-POS_SPAN..=POS_SPAN).contains(&pos) {
            return None;
        }
        let coupling = match o[1] {
            0 => Coupling::Dc,
            1 => Coupling::Ac,
            2 => Coupling::Gnd,
            _ => return None,
        };
        s.ch[i] = Channel { on: flag(o[0])?, coupling, range: o[2], pos, invert: false };
        s.bw_limit[i] = flag(o[5])?;
    }
    if b[12] as usize >= TIMEBASES || b[14] > 1 {
        return None;
    }
    s.tb = b[12];
    s.depth = match b[13] {
        0 => Depth::K4,
        1 => Depth::K8,
        // deep record (deep-depth review, no version bump: an older firmware rejects the record -> defaults)
        2 => Depth::K32,
        // one-channel 64K (deep-depth): loaded with another channel count it becomes 32K
        3 => scope_core::focus::coerce_depth([s.ch[0].on, s.ch[1].on], Depth::K64, false),
        _ => return None,
    };
    s.trig_source = b[14];
    s.slope = match b[15] {
        0 => Slope::Rising,
        1 => Slope::Falling,
        _ => return None,
    };
    s.sweep = match b[16] {
        0 => Sweep::Auto,
        1 => Sweep::Normal,
        2 => Sweep::Single,
        _ => return None,
    };
    s.trig_level_px = i32::from(i16::from_le_bytes([b[17], b[18]]));
    // Any value: the controls re-clamp it to the record at the next change, Window::at at every start.
    s.h_pos_ps = i64::from_le_bytes(b[19..27].try_into().unwrap());
    s.trig_ac = flag(b[27])?;
    let serial = u16::from_le_bytes([b[33], b[34]]);
    if b[28] > TrigKind::Serial as u8
        || serial > 0xFFF
        || b[30] as usize >= TRIG_TIMES
        || b[31] as usize >= TRIG_BANDS
        || b[32] as usize >= TRIG_HOLDOFFS
    {
        return None;
    }
    s.trig_qual = TrigQual {
        kind: TrigKind::from_index(b[28]),
        shorter: flag(b[29])?,
        time: b[30],
        band: b[31],
        holdoff: b[32],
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
/// `defaults` (an empty slot too: its bitmap bit keeps `check` from reading it). One flat loop over the new slot area,
/// last byte first (a `copy_within` per slot would add its slice panic paths for the one small copy).
fn widen_slots<const M: usize>(out: &mut Sector, old: usize, defaults: &[u8; M]) {
    let (lo, l) = (state_len(old), state_len(M));
    for d in (HEADER + l..HEADER + (1 + SLOTS) * l).rev() {
        let (slot, k) = ((d - HEADER) / l, (d - HEADER) % l);
        out[d] = if k < lo { out[HEADER + slot * lo + k] } else { defaults[old + k - lo] };
    }
}

/// One copy: the record, then 0xFF to the cluster end. A record that does not fit one cluster is a compile error.
/// `master` = `master_crc` of this unit: the self-cal block is bound to it. `defaults` = the menu values of a factory
/// state: kept slots of a record stored with fewer menu values (see `widen_slots`) take them for the appended values.
pub fn encode<const M: usize>(
    s: &Saved<M>,
    op: &SlotOp<M>,
    keep_slots: bool,
    seq: u32,
    master: u32,
    defaults: &[u8; M],
    out: &mut Sector,
) {
    const { assert!(record_len(M) + 4 <= CAL_AT && M <= u16::MAX as usize) }
    let n = record_len(M);
    let l = state_len(M);
    let slots = HEADER + l..HEADER + (1 + SLOTS) * l;
    if keep_slots && stored_m(out) < M {
        widen_slots(out, stored_m(out), defaults);
    }
    // keep_slots: `out` holds the newest valid copy (Store::save read it): its bitmap out[12] + slot area stay.
    let mut bits = if keep_slots { out[12] } else { 0 };
    if !keep_slots || matches!(op, SlotOp::ClearAll) {
        bits = 0;
        out[slots.clone()].fill(0);
    }
    out[..slots.start].fill(0xFF);
    out[slots.end..].fill(0xFF);
    blocks::put_all(s, master, out);
    out[0..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    out[6..8].copy_from_slice(&(M as u16).to_le_bytes());
    out[8..12].copy_from_slice(&seq.to_le_bytes());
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

/// seq of a valid copy (magic, version, stored M in `MENU_MIN..=M`, CRC, every setup field of the
/// current state and the used slots in range); None for anything else (erased, torn, other version,
/// more menu values than M). Menu values and measures are not judged: their readers clamp them.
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
    out.current = get_state(&b[HEADER..HEADER + state_len(stored_m(b))], defaults)?;
    blocks::get_all(b, master, out);
    Some(seq)
}

/// By value (host tests, tools): (seq, content) of a valid copy.
pub fn decode<const M: usize>(
    b: &Sector,
    master: u32,
    defaults: &[u8; M],
) -> Option<(u32, Saved<M>)> {
    let mut out = Saved {
        current: State { setup: Setup::default(), menu: [0; M], measures: 0 },
        selfcal: None,
        selfcal_on: None,
        gen_zero: None,
        half_gain: [0; 2],
        phase: None,
        gen: None,
    };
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

/// `slot` takes the value of a copy, if it has one, when `seq` is newer than the seq it holds (or it
/// holds none).
fn newest<T>(slot: &mut Option<(u32, T)>, seq: u32, v: Option<T>) {
    if let Some(v) = v {
        take_newest(slot, seq, v);
    }
}

fn take_newest<T>(slot: &mut Option<(u32, T)>, seq: u32, v: T) {
    if slot.as_ref().is_none_or(|&(s, _)| newer(seq, s)) {
        *slot = Some((seq, v));
    }
}

/// A stored correction with what its own copy says it was measured on.
type CalBlock = (Correction, Option<CalOn>);

/// `newest` for the self-cal block of the copy in `b`. Own frame: the decoded correction is not held in `Store::scan`'s.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold as its caller
fn newest_cal(slot: &mut Option<(u32, CalBlock)>, seq: u32, b: &Sector, master: u32) {
    if let Some(c) = get_cal(b, master) {
        take_newest(slot, seq, (c, get_cal_on(b)));
    }
}

/// `a` is newer than `b` (wrapping sequence numbers).
fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// The open settings file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Store {
    vol: Volume,
    entry: Entry,
    /// seq of the newest record on the drive (0 = none).
    seq: u32,
    /// Copy index the next save writes.
    next: u32,
    /// CRC of the newest record's content (seq excluded), to skip rewriting an unchanged record.
    last: Option<u32>,
    /// Copy index of the newest valid record (the slots are read from it), None = no valid record.
    valid: Option<u32>,
    /// `master_crc` of this unit: the self-cal block is read and written bound to it.
    master: u32,
}

/// CRC of the content of an encoded copy: slot bitmap + states (magic, version and M are fixed; seq
/// excluded), mixed with every block (a change of a block alone is written too), each without its own
/// CRC: a CRC-32 over data and its CRC is a constant, every sound block would look the same.
fn content_crc(copy: &Sector, n: usize) -> u32 {
    blocks::BLOCKS.iter().fold(crc32(0, &copy[12..n]), |h, b| h.rotate_left(3) ^ b.crc(copy))
}

/// The fixed-size files under SYSTEM/ (NSETUP.BIN, NREF.BIN, CALIB.BIN, TABLE.BIN): one open (mount, find, create at boot) and one
/// refind (the host changed the drive), shared by `Store`, `nref::RefStore`, `calib::keep` and `table::keep`.
pub(crate) mod fixed_file {
    use super::{DIR, Error};
    use fat::{Disk, Entry, SECTOR, Sector, Volume};

    /// What `open` does with an absent file: nothing, or make it and fill it. The value is the fill byte.
    #[derive(Clone, Copy, PartialEq, Eq)]
    #[repr(u8)]
    pub(crate) enum Create {
        Zeros = 0,
        No = 1,
        Ones = 0xFF,
    }

    impl Create {
        pub(crate) fn zeros(create: bool) -> Create {
            if create { Create::Zeros } else { Create::No }
        }
    }

    /// A plain file of exactly `len` bytes (a directory or another size = BadFile, never written).
    fn usable(e: &Entry, len: u32) -> bool {
        !e.is_dir() && e.size == len
    }

    /// Mount the drive and open `path` (= DIR/`name`); with `create` (boot, before USB starts, or with the drive
    /// lent) make DIR and the file when absent: `len` bytes, every cluster filled as it says.
    pub(crate) fn open<D: Disk>(
        disk: &mut D,
        buf: &mut Sector,
        path: &str,
        name: &str,
        len: u32,
        create: Create,
    ) -> Result<(Volume, Entry), Error<D::Error>> {
        let vol = Volume::mount(disk)?;
        let entry = match vol.lookup(disk, path)? {
            Some(e) => e,
            None => {
                if create == Create::No {
                    return Err(Error::Fat(fat::Error::NotFound));
                }
                if vol.lookup(disk, DIR)?.is_none() {
                    vol.mkdir(disk, buf, "", DIR)?;
                }
                let e = vol.create_len(disk, buf, DIR, name, len)?;
                buf.fill(create as u8);
                for i in 0..len.div_ceil(SECTOR as u32) {
                    vol.write_cluster(disk, path, &e, i, buf)?;
                }
                e
            }
        };
        if !usable(&entry, len) {
            return Err(Error::BadFile);
        }
        Ok((vol, entry))
    }

    /// Mount again (into `vol`) and find the file (the host changed the drive over USB); never creates it.
    pub(crate) fn refind<D: Disk>(
        vol: &mut Volume,
        disk: &mut D,
        path: &str,
        len: u32,
    ) -> Result<Entry, Error<D::Error>> {
        *vol = Volume::mount(disk)?;
        let e = vol.lookup(disk, path)?.ok_or(Error::Fat(fat::Error::NotFound))?;
        if !usable(&e, len) {
            return Err(Error::BadFile);
        }
        Ok(e)
    }
}

/// What `Store::open` found in the two copies of the file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    /// The newest valid copy was decoded.
    Loaded,
    /// No valid copy and the first 4 bytes of every copy are zero: a file made at this start.
    Fresh,
    /// No valid copy; every copy with the magic is of another VERSION or holds more menu values than this build: a planned
    /// reset after an update, not damage.
    OtherVersion,
    /// No valid copy for any other reason (torn, bad CRC, a field out of range, stray bytes).
    Damaged,
}

/// A copy with the magic that `check` refuses only because this build does not read its format.
fn other_format<const M: usize>(b: &Sector) -> bool {
    u16::from_le_bytes([b[4], b[5]]) != VERSION || stored_m(b) > M
}

impl Store {
    /// Mount the drive and open SYSTEM/NSETUP.BIN; with `create` (boot, before USB starts only) make SYSTEM and the
    /// file when absent (both copies zeroed = invalid, so stale clusters never load). The newest
    /// valid content is decoded into `out` (`Found::Loaded`; any other result = no valid copy, `out` keeps the caller's settings).
    /// On Err `out` may already hold a valid record read before the error. `master` = `master_crc` of this unit: a stored
    /// self-cal measured against another master loads as no correction (`get_cal`), and every save binds the block to it.
    pub fn open<D: Disk, const M: usize>(
        disk: &mut D,
        buf: &mut Sector,
        create: bool,
        master: u32,
        out: &mut Saved<M>,
    ) -> Result<(Store, Found), Error<D::Error>> {
        let (vol, entry) = fixed_file::open(
            disk,
            buf,
            PATH,
            NAME,
            COPIES * SECTOR as u32,
            fixed_file::Create::zeros(create),
        )?;
        let mut store = Store { vol, entry, seq: 0, next: 0, last: None, valid: None, master };
        let found = store.scan(disk, buf, Some(out))?;
        Ok((store, found))
    }

    /// Read both copies: seq/next/last from the newest valid one (decoded into `out` when given); `Found::Loaded` = one found.
    /// Nothing valid: seq 0, next = copy A, last None.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    fn scan<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        mut out: Option<&mut Saved<M>>,
    ) -> Result<Found, Error<D::Error>> {
        (self.seq, self.next, self.last, self.valid) = (0, 0, None, None);
        let mut found = false;
        // for the result without a valid copy, bits: 0 = a copy with a nonzero first 4 bytes, 1 = a copy with the magic of
        // another format, 2 = a copy with the magic of this format
        let mut seen = 0u8;
        // The newest self-cal block by header seq, valid settings or not (another VERSION keeps the
        // calibration), with what that same copy says it was measured on; with no valid record the seq still continues
        // from the highest header so the next save is newest.
        let mut cal: Option<(u32, CalBlock)> = None;
        let mut gz: Option<(u32, i16)> = None;
        let mut hg: Option<(u32, [i16; 2])> = None;
        let mut ph: Option<(u32, CapPhase)> = None;
        let mut raw: Option<(u32, u32)> = None;
        // the caller's factory menu values: what a record with fewer menu values gets for the rest
        let defaults = out.as_deref().map_or([0; M], |o| o.current.menu);
        for i in 0..COPIES {
            self.vol.read(disk, &self.entry, i * SECTOR as u32, buf)?;
            seen |= u8::from(buf[0..4] != [0; 4]);
            if buf[0..4] == MAGIC {
                seen |= 2 << u8::from(!other_format::<M>(buf));
                let seq = u32::from_le_bytes(buf[8..12].try_into().unwrap());
                take_newest(&mut raw, seq, i);
                newest_cal(&mut cal, seq, buf, self.master);
                newest(&mut gz, seq, get_gz(buf));
                newest(&mut hg, seq, get_hg(buf));
                newest(&mut ph, seq, get_ph(buf));
            }
            if let Some(seq) = check::<M>(buf) {
                if !found || newer(seq, self.seq) {
                    if let Some(o) = out.as_deref_mut() {
                        decode_into(buf, self.master, &defaults, o);
                    }
                    self.seq = seq;
                    self.next = (i + 1) % COPIES;
                    self.last = Some(content_crc(buf, record_len(stored_m(buf))));
                    self.valid = Some(i);
                    found = true;
                }
            }
        }
        if let Some(o) = out {
            (o.selfcal, o.selfcal_on) = (None, None);
            if let Some((_, (c, on))) = &cal {
                (o.selfcal, o.selfcal_on) = (Some(*c), *on);
            }
            o.gen_zero = gz.map(|(_, g)| g);
            o.half_gain = hg.map_or([0; 2], |(_, g)| g);
            o.phase = ph.map(|(_, p)| p);
        }
        if let (false, Some((seq, i))) = (found, raw) {
            self.seq = seq;
            self.next = (i + 1) % COPIES;
        }
        Ok(if found {
            Found::Loaded
        } else if seen & 6 == 2 {
            Found::OtherVersion
        } else if seen & 1 == 0 {
            Found::Fresh
        } else {
            Found::Damaged
        })
    }

    /// seq of the newest record on the drive (0 before the first save of a fresh file).
    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// Write `s` as the next record into the older copy. Ok(false) = equal to the newest record, nothing written.
    /// Every write re-checks the file on the drive (fat::Volume::write_cluster: volume, path, entry, chain); after a
    /// host change the file is found again and both headers re-read, so the record continues from the highest seq on
    /// the drive (a restored file with a higher seq must not win over this newer save).
    pub fn save<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        defaults: &[u8; M],
        s: &Saved<M>,
        op: &SlotOp<M>,
    ) -> Result<bool, Error<D::Error>> {
        let keep = self.read_valid::<D, M>(disk, buf)?;
        if !Self::encode_checked(s, op, keep, self.seq.wrapping_add(1), self.master, defaults, buf)?
        {
            return Err(Error::Invalid);
        }
        let mut crc = content_crc(buf, record_len(M));
        if self.last == Some(crc) {
            return Ok(false);
        }
        match self.vol.write_cluster(disk, PATH, &self.entry, self.next, buf) {
            Err(fat::Error::Changed) => {
                // The host changed the drive over USB: find the file again (never create it while USB runs).
                self.refind::<D, M>(disk, buf)?;
                let keep = self.read_valid::<D, M>(disk, buf)?;
                Self::encode_checked(
                    s,
                    op,
                    keep,
                    self.seq.wrapping_add(1),
                    self.master,
                    defaults,
                    buf,
                )?;
                crc = content_crc(buf, record_len(M));
                if self.last == Some(crc) {
                    return Ok(false);
                }
                self.vol.write_cluster(disk, PATH, &self.entry, self.next, buf)?;
            }
            r => r?,
        }
        self.valid = Some(self.next);
        self.seq = self.seq.wrapping_add(1);
        self.next = (self.next + 1) % COPIES;
        self.last = Some(crc);
        Ok(true)
    }

    /// Encode `s` with `seq` into `buf`; false when the result fails `check` (never write a record that a
    /// load would reject).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    fn encode_checked<E, const M: usize>(
        s: &Saved<M>,
        op: &SlotOp<M>,
        keep: bool,
        seq: u32,
        master: u32,
        defaults: &[u8; M],
        buf: &mut Sector,
    ) -> Result<bool, Error<E>> {
        encode(s, op, keep, seq, master, defaults, buf);
        Ok(check::<M>(buf).is_some())
    }

    /// Mount the volume again and find the file (the host changed the drive over USB), then re-scan both copies.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    fn refind<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
    ) -> Result<(), Error<D::Error>> {
        self.entry = fixed_file::refind(&mut self.vol, disk, PATH, COPIES * SECTOR as u32)?;
        self.scan::<D, M>(disk, buf, None)?;
        Ok(())
    }

    /// The newest valid copy into `buf` (true; false = the drive holds none). A copy that does not
    /// check any more (the host changed the file) -> find the file again and re-scan once, so a
    /// save never drops S1..S8 by mistake.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
    fn read_valid<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
    ) -> Result<bool, Error<D::Error>> {
        for attempt in 0..2 {
            let Some(i) = self.valid else {
                return Ok(false);
            };
            self.vol.read(disk, &self.entry, i * SECTOR as u32, buf)?;
            if check::<M>(buf).is_some() {
                return Ok(true);
            }
            if attempt == 0 {
                self.refind::<D, M>(disk, buf)?;
            }
        }
        Err(Error::Invalid)
    }

    /// Recall: slot i (0 = S1) from the newest valid copy on the drive; None = empty or no valid record.
    pub fn load_slot<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        defaults: &[u8; M],
        i: usize,
    ) -> Result<Option<State<M>>, Error<D::Error>> {
        Ok(if self.read_valid::<D, M>(disk, buf)? {
            decode_slot::<M>(buf, defaults, i)
        } else {
            None
        })
    }
}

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
