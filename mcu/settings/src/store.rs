//! The two copies of the settings file: the newest valid values of both are read, a save goes to
//! the older copy, so a cut write leaves the other one whole.

use crate::blocks::{self, get_cal, get_cal_on, get_gz, get_hg, get_ph};
use crate::{
    COPIES, CalOn, CapPhase, Context, DIR, Error, FILE, MAGIC, PATH, SLOTS, Saved, SlotOp, Slots,
    State, VERSION, check, decode_slot, decode_valid, encode, fixed_file, record_len, stored_m,
};
use fat::{Disk, Entry, SECTOR, Sector, Volume};
use scope_core::crc::crc32;
use scope_core::selfcal::Correction;

/// `slot` takes the value of a copy, if it has one, when `seq` is newer than the seq it holds (or
/// it holds none).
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

/// `newest` for the self-cal block of the copy in `b`. Own frame: the decoded correction is not
/// held in `Store::scan`'s.
#[inline(never)]
fn newest_cal(slot: &mut Option<(u32, CalBlock)>, seq: u32, b: &Sector, master: u32) {
    if let Some(c) = get_cal(b, master) {
        take_newest(slot, seq, (c, get_cal_on(b)));
    }
}

/// `a` is newer than `b` (wrapping sequence numbers).
pub(crate) fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// The open settings file.
#[derive(Debug)]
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
/// excluded), then every block (a change of a block alone is written too) as magic and payload,
/// without its own CRC: a CRC-32 over data and its CRC is a constant, every sound block would look
/// the same.
pub(crate) fn content_crc(copy: &Sector, n: usize) -> u32 {
    blocks::BLOCKS.iter().fold(crc32(0, &copy[12..n]), |h, b| crc32(h, &copy[b.at..b.crc_at()]))
}

/// What `Store::open` found in the two copies of the file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    /// The newest valid copy was decoded.
    Loaded,
    /// No valid copy and the first 4 bytes of every copy are zero: a file made at this start.
    Fresh,
    /// No valid copy; every copy with the magic is of another VERSION or holds more menu values
    /// than this build: a planned reset after an update, not damage.
    OtherVersion,
    /// No valid copy for any other reason (torn, bad CRC, a field out of range, stray bytes).
    Damaged,
}

/// A copy with the magic that `check` refuses only because this build does not read its format.
fn other_format<const M: usize>(b: &Sector) -> bool {
    u16::from_le_bytes([b[4], b[5]]) != VERSION || stored_m(b) > M
}

/// What `Store::scan` saw in the copies, for its result without a valid one.
#[derive(Clone, Copy, Default)]
struct Seen {
    /// A copy whose first 4 bytes are not zero.
    nonzero: bool,
    /// A copy with the magic in another format (`other_format`).
    other_format: bool,
    /// A copy with the magic in the format of this build.
    this_format: bool,
}

/// The values that the newest valid record stores as none.
#[derive(Clone, Copy, Default)]
struct Cleared {
    selfcal: bool,
    gen_zero: bool,
    half_gain: bool,
    phase: bool,
}

impl Cleared {
    fn of(copy: &Sector) -> Cleared {
        Cleared {
            selfcal: blocks::ENDS.is_cleared(copy),
            gen_zero: blocks::GEN_ZERO.is_cleared(copy),
            half_gain: blocks::HALF_GAIN.is_cleared(copy),
            phase: blocks::PHASE.is_cleared(copy),
        }
    }
}

impl Store {
    /// Mount the drive and open SYSTEM/NSETUP.BIN; with `create` (boot, before USB starts only)
    /// make SYSTEM and the file when absent (both copies zeroed = invalid, so stale clusters never
    /// load). The newest valid content is decoded into `out` (`Found::Loaded`; any other result =
    /// no valid copy, `out` keeps the caller's settings). On Err `out` may already hold a valid
    /// record read before the error. `master` = `master_crc` of this unit: a stored self-cal
    /// measured against another master loads as no correction (`get_cal`), and every save binds the
    /// block to it.
    pub fn open<D: Disk, const M: usize>(
        disk: &mut D,
        buf: &mut Sector,
        create: bool,
        master: u32,
        out: &mut Saved<M>,
    ) -> Result<(Store, Found), Error<D::Error>> {
        let (vol, entry) =
            fixed_file::open_readable(disk, buf, &FILE, COPIES * SECTOR as u32, create)?;
        let mut store = Store::unread(vol, entry, master);
        let found = store.scan(disk, buf, Some(out))?;
        Ok((store, found))
    }

    /// The store of a file whose copies are not read yet: only `scan` may follow.
    fn unread(vol: Volume, entry: Entry, master: u32) -> Store {
        Store { vol, entry, seq: 0, next: 0, last: None, valid: None, master }
    }

    /// Read both copies into an `unread` store: seq/next/last from the newest valid one (decoded
    /// into `out` when given); `Found::Loaded` = one found. Nothing valid: seq 0, next = copy A,
    /// last None. After an Err the store is not to be used: a save would take the file as empty
    /// and drop S1..S8.
    // cold: runs per key press, SCPI message or settings load, never per pass
    fn scan<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        mut out: Option<&mut Saved<M>>,
    ) -> Result<Found, Error<D::Error>> {
        let mut found = false;
        let mut seen = Seen::default();
        // The newest self-cal block by header seq, valid settings or not (another VERSION keeps the
        // calibration), with what that same copy says it was measured on; with no valid record the
        // seq still continues from the highest header so the next save is newest.
        let mut cal: Option<(u32, CalBlock)> = None;
        let mut gz: Option<(u32, i16)> = None;
        let mut hg: Option<(u32, [i16; 2])> = None;
        let mut ph: Option<(u32, CapPhase)> = None;
        let mut raw: Option<(u32, u32)> = None;
        let mut cleared = Cleared::default();
        // the caller's factory menu values: what a record with fewer menu values gets for the rest
        let defaults = out.as_deref().map_or([0; M], |o| o.current.menu);
        for i in 0..COPIES {
            self.vol.read(disk, &self.entry, i * SECTOR as u32, buf)?;
            seen.nonzero |= buf[0..4] != [0; 4];
            if buf[0..4] == MAGIC {
                let other = other_format::<M>(buf);
                seen.other_format |= other;
                seen.this_format |= !other;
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
                        decode_valid(buf, self.master, &defaults, o);
                    }
                    self.seq = seq;
                    self.next = (i + 1) % COPIES;
                    self.last = Some(content_crc(buf, record_len(stored_m(buf))));
                    self.valid = Some(i);
                    cleared = Cleared::of(buf);
                    found = true;
                }
            }
        }
        if let Some(o) = out {
            // A value that the newest valid record stored as none (a cleared correction) does not
            // come back from the block of an older copy; a block that is torn or missing there (a
            // power cut during the write) still does. Without a valid record (another VERSION,
            // damage) the newest copy with the block wins.
            let seq = self.seq;
            let keep = |s: u32, cleared: bool| !(found && cleared && newer(seq, s));
            (o.selfcal, o.selfcal_on) = (None, None);
            if let Some((_, (c, on))) = cal.filter(|&(s, _)| keep(s, cleared.selfcal)) {
                (o.selfcal, o.selfcal_on) = (Some(c), on);
            }
            o.gen_zero = gz.filter(|&(s, _)| keep(s, cleared.gen_zero)).map(|(_, g)| g);
            o.half_gain =
                hg.filter(|&(s, _)| keep(s, cleared.half_gain)).map_or([0; 2], |(_, g)| g);
            o.phase = ph.filter(|&(s, _)| keep(s, cleared.phase)).map(|(_, p)| p);
        }
        if let (false, Some((seq, i))) = (found, raw) {
            self.seq = seq;
            self.next = (i + 1) % COPIES;
        }
        Ok(if found {
            Found::Loaded
        } else if seen.other_format && !seen.this_format {
            Found::OtherVersion
        } else if !seen.nonzero {
            Found::Fresh
        } else {
            Found::Damaged
        })
    }

    /// seq of the newest record on the drive (0 before the first save of a fresh file).
    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// Write `s` as the next record into the older copy. Ok(false) = equal to the newest record,
    /// nothing written. Both look at the file on the drive first (`read_valid`): after a host
    /// change the file is found again and both headers re-read, so the record continues from the
    /// highest seq on the drive (a restored file with a higher seq must not win over this newer
    /// save) and keeps the slots of that file. A file that is gone = Err(NotFound), never created
    /// here (USB runs).
    pub fn save<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        defaults: &[u8; M],
        s: &Saved<M>,
        op: &SlotOp<M>,
    ) -> Result<bool, Error<D::Error>> {
        let from = self.read_valid::<D, M>(disk, buf, true)?;
        self.encode_checked(s, op, from, defaults, buf)?;
        let crc = content_crc(buf, record_len(M));
        if self.last == Some(crc) {
            return Ok(false);
        }
        self.vol.write_block(disk, DIR, &self.entry, self.next, buf)?;
        self.valid = Some(self.next);
        self.seq = self.seq.wrapping_add(1);
        self.next = (self.next + 1) % COPIES;
        self.last = Some(crc);
        Ok(true)
    }

    /// Encode `s` as the next record into `buf`; Err(Invalid) when the result fails `check`
    /// (never write a record that a load would reject); also Err(Invalid) for a slot index of `op`
    /// past S8, which `encode` would index with.
    // cold: runs per key press, SCPI message or settings load, never per pass
    fn encode_checked<E, const M: usize>(
        &self,
        s: &Saved<M>,
        op: &SlotOp<M>,
        from: Slots,
        defaults: &[u8; M],
        buf: &mut Sector,
    ) -> Result<(), Error<E>> {
        if matches!(op, SlotOp::Put(i, _) | SlotOp::Clear(i) if *i >= SLOTS) {
            return Err(Error::Invalid);
        }
        let ctx = Context { seq: self.seq.wrapping_add(1), master: self.master, defaults };
        encode(s, op, from, ctx, buf);
        if check::<M>(buf).is_some() { Ok(()) } else { Err(Error::Invalid) }
    }

    /// Mount the volume again and find the file (the host changed the drive over USB), then re-scan
    /// both copies. On Err the store is as before, so the next save or recall looks again.
    // cold: runs per key press, SCPI message or settings load, never per pass
    fn refind<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        write: bool,
    ) -> Result<(), Error<D::Error>> {
        let mut vol = self.vol;
        let entry = fixed_file::refind(&mut vol, disk, buf, PATH, COPIES * SECTOR as u32, write)?;
        let mut found = Store::unread(vol, entry, self.master);
        found.scan::<D, M>(disk, buf, None)?;
        *self = found;
        Ok(())
    }

    /// The newest valid copy of the file on the drive now into `buf` (`Slots::Kept`; `Slots::Empty`
    /// = the drive holds none). The file is found again and re-scanned, once, when its entry or
    /// chain changed, when the copy is not the record this store knows (a PC can write another file
    /// into the same clusters), and when the store knows no record; so a recall never gives, and a
    /// save never drops, slots by an old view of the drive. Still not that record = Err(Damaged).
    // cold: runs per key press, SCPI message or settings load, never per pass
    fn read_valid<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        write: bool,
    ) -> Result<Slots, Error<D::Error>> {
        let mut searched = match self.vol.check_entry(disk, DIR, &self.entry) {
            Err(fat::Error::Changed) => {
                self.refind::<D, M>(disk, buf, write)?;
                true
            }
            r => {
                r?;
                // The host can share the chain by changing the other file's entry only, and a
                // `load_slot` before stored an entry that was not checked for it.
                if write && !self.vol.owns_chain(disk, buf, &self.entry)? {
                    return Err(Error::BadFile);
                }
                false
            }
        };
        loop {
            if let Some(i) = self.valid {
                self.vol.read(disk, &self.entry, i * SECTOR as u32, buf)?;
                if check::<M>(buf) == Some(self.seq)
                    && self.last == Some(content_crc(buf, record_len(stored_m(buf))))
                {
                    return Ok(Slots::Kept);
                }
                if searched {
                    return Err(Error::Damaged);
                }
            } else if searched {
                return Ok(Slots::Empty);
            }
            self.refind::<D, M>(disk, buf, write)?;
            searched = true;
        }
    }

    /// Recall: slot i (0 = S1) from the newest valid copy of the file on the drive now; None =
    /// empty or no valid record.
    pub fn load_slot<D: Disk, const M: usize>(
        &mut self,
        disk: &mut D,
        buf: &mut Sector,
        defaults: &[u8; M],
        i: usize,
    ) -> Result<Option<State<M>>, Error<D::Error>> {
        Ok(match self.read_valid::<D, M>(disk, buf, false)? {
            Slots::Kept => decode_slot::<M>(buf, defaults, i),
            Slots::Empty => None,
        })
    }
}
