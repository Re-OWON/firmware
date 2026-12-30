//! The blocks behind the settings record in a copy of SYSTEM/NSETUP.BIN: values of the hardware
//! (the Self-cal correction in four parts, the trims, the capture phase) and the generator state.
//! A block is its magic, a payload and the CRC32 (IEEE, LE) of both; `Block` alone reads and writes
//! that form. One constant per block, in the order of the copy, gives its place. A new hardware
//! block is a constant at the end, its name in `BLOCKS`, a line in `put_all` and `get_all` (a part
//! of the correction: in `put_correction` and `get_cal`) and its newest-copy pick in `Store::scan`
//! (store.rs: a `newest` line, a field of `Cleared`, a line in the loop).
use super::{CAL_AT, CalOn, CapPhase, Saved};
use crc32::crc32;
use fat::{SECTOR, Sector};
use scope_core::fe::{HalfMatch, RANGE_MIN, RANGES};
use scope_core::gen_settings::{GEN_SAVED_LEN, GenSaved};
use scope_core::phase::PhaseKey;
use scope_core::selfcal::{Correction, ZERO};

/// In the place of a block's magic: the value was none when the record was written.
const CLEARED: [u8; 4] = *b"NONE";

/// One block of a copy.
pub(crate) struct Block {
    /// Its first byte in the copy.
    pub(crate) at: usize,
    pub(crate) magic: [u8; 4],
    /// Bytes between the magic and the CRC.
    payload: usize,
}

impl Block {
    /// The block right behind this one.
    const fn then(&self, magic: &[u8; 4], payload: usize) -> Block {
        Block { at: self.end(), magic: *magic, payload }
    }

    /// Place of the CRC.
    pub(crate) const fn crc_at(&self) -> usize {
        self.at + 4 + self.payload
    }

    /// The first byte behind the block.
    pub(crate) const fn end(&self) -> usize {
        self.crc_at() + 4
    }

    /// CRC32 of the magic and the payload as they stand in the copy.
    pub(crate) fn crc(&self, copy: &Sector) -> u32 {
        crc32(0, &copy[self.at..self.crc_at()])
    }

    /// The record says that this value is none (`clear`). An erased block (0xFF) does not say it:
    /// the blocks stand in later flash pages than the record, so a power cut during the write
    /// leaves a valid record in front of erased blocks.
    pub(crate) fn is_cleared(&self, copy: &Sector) -> bool {
        copy[self.at..self.at + 4] == CLEARED
    }

    /// Store "none": the mark in the place of the magic, no payload.
    fn clear(&self, copy: &mut Sector) {
        copy[self.at..self.at + 4].copy_from_slice(&CLEARED);
    }

    /// The payload of a sound block; None = absent, torn or of another magic.
    fn get<'a>(&self, copy: &'a Sector) -> Option<&'a [u8]> {
        (copy[self.at..self.at + 4] == self.magic
            && copy[self.crc_at()..self.end()] == self.crc(copy).to_le_bytes())
        .then(|| &copy[self.at + 4..self.crc_at()])
    }

    /// Write the block; `fill` gets the payload to write.
    fn put(&self, copy: &mut Sector, fill: impl FnOnce(&mut [u8])) {
        fill(&mut copy[self.at + 4..self.crc_at()]);
        self.seal(copy);
    }

    /// The magic and the CRC around the payload in the copy.
    fn seal(&self, copy: &mut Sector) {
        copy[self.at..self.at + 4].copy_from_slice(&self.magic);
        let crc = self.crc(copy);
        copy[self.crc_at()..self.end()].copy_from_slice(&crc.to_le_bytes());
    }
}

/// The correction of the first format: the ends without the master they belong to. Never written,
/// never read (it could come from another unit); its place stays reserved, it gives the places
/// behind it.
pub(crate) const ENDS_V1: Block = Block { at: CAL_AT, magic: *b"SCAL", payload: 128 };
/// Generator zero trim (counts on the band reference, console GENZ): i16.
pub(crate) const GEN_ZERO: Block = ENDS_V1.then(b"GZER", 2);
/// Capture phase: the key (image id, build, image kind: u16 each), the phase. "PHAS" (a key that
/// cannot tell two builds of one image) and "PHA2" (a phase chosen by the longest clean run, which
/// can draw CH2 one ADC sample ahead of CH1) are older formats: another magic, so the next start
/// scans again.
pub(crate) const PHASE: Block = GEN_ZERO.then(b"PHA3", 7);
/// `Correction::bw_on`: `[channel][range]` i16. Not there: the ends hold with the 20 MHz limit too.
pub(crate) const BW_ON: Block = PHASE.then(b"SCBW", 2 * 16 * 2);
/// The correction: `master_crc` of the master it was measured against (u32), then
/// `Correction::ends` (`[channel][range][end]` i16). With another master than the unit's: no
/// correction.
pub(crate) const ENDS: Block = BW_ON.then(b"SCA2", 4 + 2 * 16 * 2 * 2);
/// Generator state (`scope_core::gen_settings::GenSettings::saved_bytes`). A change of it alone
/// arms no save: it is written with the next record.
pub(crate) const GEN: Block = ENDS.then(b"GENS", GEN_SAVED_LEN);
/// `Correction::halves`: per channel gain, trim, i16. Not there: the master's words hold.
pub(crate) const HALVES: Block = GEN.then(b"ADHV", 2 * 2 * 2);
/// What the correction was measured on (`CalOn`: image, build, revision, u16 each; revision 0 = not
/// known), then `Correction::mid` (`[channel][range_slot]` i8).
pub(crate) const MID: Block = HALVES.then(b"SCMC", 3 * 2 + 2 * RANGES);
/// `Saved::half_gain`: per channel i16. It belongs to the hardware, not to the correction, which a
/// Self-cal replaces.
pub(crate) const HALF_GAIN: Block = MID.then(b"HGSG", 2 * 2);
const _: () = assert!(HALF_GAIN.end() <= SECTOR);

// A block that is not there (the file of a build before it, a torn block, another magic) loads as
// "not measured" and costs nothing else. VERSION of the record does not count blocks: a build
// without a block drops it at its next save. Which copy a value comes from:
// - hardware (`ENDS`, `GEN_ZERO`, `PHASE`, `HALF_GAIN`): the newest copy that has it, also behind a
//   record that does not load; a factory reset keeps them.
// - the other parts of the correction: the copy its `ENDS` came from, never another one.
// - `GEN`: the record that loads.

/// Every block that is written, in the order of the copy.
pub(crate) const BLOCKS: [&Block; 8] =
    [&GEN_ZERO, &PHASE, &BW_ON, &ENDS, &GEN, &HALVES, &MID, &HALF_GAIN];

/// The ranges the stored `ENDS` and `BW_ON` blocks are wide in (a word per range 0..16, the ranges
/// below RANGE_MIN and above RANGE_MAX are zero); `Correction` holds RANGE_MIN..=RANGE_MAX.
const STORED_RANGES: usize = 16;

fn put_words(words: &[i16], out: &mut [u8]) {
    for (o, v) in out.as_chunks_mut().0.iter_mut().zip(words) {
        *o = v.to_le_bytes();
    }
}

fn get_words(b: &[u8], words: &mut [i16]) {
    for (v, o) in words.iter_mut().zip(b.as_chunks().0) {
        *v = i16::from_le_bytes(*o);
    }
}

/// Three u16 at the start of a payload (`PHASE`, `MID`).
fn put_ids(ids: [u16; 3], out: &mut [u8]) {
    let [a, b, c] = ids;
    put_words(&[a.cast_signed(), b.cast_signed(), c.cast_signed()], out);
}

fn get_ids(b: &[u8]) -> [u16; 3] {
    let mut v = [0; 3];
    get_words(b, &mut v);
    let [a, b, c] = v;
    [a.cast_unsigned(), b.cast_unsigned(), c.cast_unsigned()]
}

/// The blocks of `s` into a copy whose block area is erased (0xFF): a value that is not there
/// leaves its place erased.
pub(crate) fn put_all<const M: usize>(s: &Saved<M>, master: u32, copy: &mut Sector) {
    match &s.selfcal {
        Some(c) => put_correction(c, s.selfcal_on, master, copy),
        None => ENDS.clear(copy),
    }
    match s.gen_zero {
        Some(v) => GEN_ZERO.put(copy, |p| put_words(&[v], p)),
        None => GEN_ZERO.clear(copy),
    }
    if s.half_gain == [0; 2] {
        HALF_GAIN.clear(copy);
    } else {
        HALF_GAIN.put(copy, |p| put_words(&s.half_gain, p));
    }
    if let Some(CapPhase { key, phase }) = s.phase {
        PHASE.put(copy, |p| {
            put_ids([key.image, key.build, key.kind], p);
            p[6] = phase;
        });
    } else {
        PHASE.clear(copy);
    }
    if let Some(g) = &s.gen {
        GEN.put(copy, |p| p.copy_from_slice(g));
    }
}

/// The blocks of one copy into `out`.
pub(crate) fn get_all<const M: usize>(copy: &Sector, master: u32, out: &mut Saved<M>) {
    out.selfcal = get_cal(copy, master);
    out.selfcal_on = out.selfcal.and_then(|_| get_cal_on(copy));
    out.gen_zero = get_gz(copy);
    out.half_gain = get_hg(copy).unwrap_or([0; 2]);
    out.phase = get_ph(copy);
    out.gen = get_gn(copy);
}

fn put_correction(c: &Correction, on: Option<CalOn>, master: u32, copy: &mut Sector) {
    ENDS.put(copy, |p| {
        p[..4].copy_from_slice(&master.to_le_bytes());
        let mut wide = [[[0; 2]; STORED_RANGES]; 2];
        for (w, e) in wide.iter_mut().zip(&c.ends) {
            w[RANGE_MIN as usize..][..RANGES].copy_from_slice(e);
        }
        put_words(wide.as_flattened().as_flattened(), &mut p[4..]);
    });
    BW_ON.put(copy, |p| {
        let mut wide = [[0; STORED_RANGES]; 2];
        for (w, b) in wide.iter_mut().zip(&c.bw_on) {
            w[RANGE_MIN as usize..][..RANGES].copy_from_slice(b);
        }
        put_words(wide.as_flattened(), p);
    });
    HALVES.put(copy, |p| put_words(c.halves.map(HalfMatch::stored).as_flattened(), p));
    let on = on.unwrap_or(CalOn { image: 0, build: 0, rev: 0 });
    MID.put(copy, |p| {
        put_ids([on.image, on.build, on.rev], p);
        for (o, v) in p[6..].iter_mut().zip(c.mid.as_flattened()) {
            *o = v.cast_unsigned();
        }
    });
}

/// The correction of a copy with its other parts from the same copy (a part that is not there:
/// zero, the halves not measured). None: no sound `ENDS`, or measured against another master than
/// `master` (`master_crc` of this unit).
#[cfg_attr(target_os = "none", optimize(size))] // at the start alone
pub(crate) fn get_cal(copy: &Sector, master: u32) -> Option<Correction> {
    let ends = ENDS.get(copy)?.strip_prefix(&master.to_le_bytes())?;
    let mut c = ZERO;
    let mut wide = [[[0; 2]; STORED_RANGES]; 2];
    get_words(ends, wide.as_flattened_mut().as_flattened_mut());
    for (e, w) in c.ends.iter_mut().zip(&wide) {
        e.copy_from_slice(&w[RANGE_MIN as usize..][..RANGES]);
    }
    if let Some(p) = BW_ON.get(copy) {
        let mut wide = [[0; STORED_RANGES]; 2];
        get_words(p, wide.as_flattened_mut());
        for (b, w) in c.bw_on.iter_mut().zip(&wide) {
            b.copy_from_slice(&w[RANGE_MIN as usize..][..RANGES]);
        }
    }
    if let Some(p) = HALVES.get(copy) {
        let mut h = [[0; 2]; 2];
        get_words(p, h.as_flattened_mut());
        c.halves = h.map(HalfMatch::from_stored);
    }
    if let Some(p) = MID.get(copy) {
        for (v, o) in c.mid.as_flattened_mut().iter_mut().zip(&p[6..]) {
            *v = o.cast_signed();
        }
    }
    Some(c)
}

/// What the correction of a copy was measured on (None = not known).
pub(crate) fn get_cal_on(copy: &Sector) -> Option<CalOn> {
    let [image, build, rev] = get_ids(MID.get(copy)?);
    (rev != 0).then_some(CalOn { image, build, rev })
}

pub(crate) fn get_hg(copy: &Sector) -> Option<[i16; 2]> {
    let mut v = [0; 2];
    get_words(HALF_GAIN.get(copy)?, &mut v);
    Some(v)
}

pub(crate) fn get_gz(copy: &Sector) -> Option<i16> {
    let mut v = [0];
    get_words(GEN_ZERO.get(copy)?, &mut v);
    Some(v[0])
}

pub(crate) fn get_gn(copy: &Sector) -> Option<GenSaved> {
    GEN.get(copy)?.try_into().ok()
}

/// The capture phases the sampling clock has: a stored phase of this value or more cannot come from
/// a scan. The number is `fpgamap::phase::PERIOD`; `app::scangate` holds the two together, as this
/// crate does not depend on fpgamap.
pub const PHASE_PERIOD: u8 = 64;

pub(crate) fn get_ph(copy: &Sector) -> Option<CapPhase> {
    let p = PHASE.get(copy)?;
    let [image, build, kind] = get_ids(p);
    let phase = p[6];
    (phase < PHASE_PERIOD).then_some(CapPhase { key: PhaseKey { image, build, kind }, phase })
}
