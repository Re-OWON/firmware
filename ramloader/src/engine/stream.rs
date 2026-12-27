//! The CHECK and WRITE streams. One `piece` entry serves both: a new stream opens at offset 0 (the
//! area is classified and the gate of a WRITE is checked), then each piece fills the RAM window and
//! acts on the flash a window at a time. CHECK reads and compares only; WRITE erases and programs.
//!
//! The order a WRITE keeps (see `ramloader/README.md`, "Write engine"):
//! - the old validity mark is erased first of all (APP record page, FPGA block 0), so a cut never
//!   leaves an old valid mark over a half-new image;
//! - a running CRC per window, recorded by CHECK, is confirmed before the window's erase or
//!   program,
//!   so data that differs from the CHECK pass is caught before any flash is touched;
//! - a unit equal to the flash is skipped (APP page by page, drive sector by sector); a 64 KB FPGA
//!   block is erased only when one of its windows differs, and then all its windows are programmed;
//! - each erase and each program is retried up to `TRIES` times; a unit that still fails stops the
//!   stream with `FlashFault` (detail = the address);
//! - after the last window the whole range is read back and its CRC must equal the stated one; only
//!   then is the mark written last (APP record, magic last; FPGA block-0 header).

use super::{
    CHUNK, Checked, Device, Engine, HEADER_BYTES, Refuse, Shape, Stream, TRIES, WINDOW, WindowBits,
    commit::{BootImage, bootloader_starts},
    read_len, refuse, write_refusal,
};
use crate::areas::{self, Geo};
use crate::formats;
use crate::fpga_image as image;
use crate::layout::{self, Grant, Rule, Space};
use crate::protocol::{Area, Chunk, Phase, Progress, Reason, Reply, Stage, UNFREEZE};

/// Retry an erase up to `TRIES` times; the watchdog is kicked before each try.
fn erase_tries<D: Device>(
    device: &mut D,
    space: Space,
    addr: u32,
    unit: u32,
) -> Result<(), Refuse> {
    for _ in 0..TRIES {
        device.kick();
        if device.erase(space, addr, unit).is_ok() {
            return Ok(());
        }
    }
    Err(refuse(Reason::FlashFault, addr))
}

/// Retry one program (a word of the internal flash, up to a page otherwise) up to `TRIES` times.
fn program_tries<D: Device>(
    device: &mut D,
    space: Space,
    addr: u32,
    data: &[u8],
) -> Result<(), Refuse> {
    for _ in 0..TRIES {
        device.kick();
        if device.program(space, addr, data).is_ok() {
            return Ok(());
        }
    }
    Err(refuse(Reason::FlashFault, addr))
}

/// The program page of a SPI space (the drive page, the FPGA page).
fn page_unit(space: Space) -> u32 {
    match space {
        Space::Spi0 => layout::PROGRAM_PAGE,
        _ => image::PAGE,
    }
}

fn progress(writing: bool, next: u32, stage: Stage) -> Reply<'static> {
    let p = Progress { next_offset: next, stage };
    if writing { Reply::Write(p) } else { Reply::Check(p) }
}

impl<'a, D: Device> Engine<'a, D> {
    /// One piece of a CHECK (`writing` false) or WRITE (`writing` true) stream.
    pub(super) fn piece(
        &mut self,
        chunk: Chunk<'_>,
        writing: bool,
    ) -> Result<Reply<'static>, Refuse> {
        // an accepted COMMIT writes before anything else does
        if let BootImage::Committed { .. } = self.boot {
            return Err(refuse(Reason::WrongPhase, 0));
        }
        if chunk.offset == 0 {
            self.open(&chunk, writing)?;
        }
        self.feed(&chunk)
    }

    /// Open a new stream at offset 0: classify the area, check bounds and, for a WRITE, the whole
    /// gate (a passed CHECK of the same stream, the battery, the proof, the ids, a quiet bus and
    /// the area's write permission).
    fn open(&mut self, chunk: &Chunk<'_>, writing: bool) -> Result<(), Refuse> {
        let flash = match areas::flash_area(chunk.area) {
            Some(flash) => flash,
            // the whole internal flash is read only
            None => return Err(refuse(Reason::ReadOnly, 0)),
        };
        let shape = match flash {
            layout::Area::App => Shape::App,
            layout::Area::Drive => Shape::Drive,
            layout::Area::FpgaA | layout::Area::FpgaB => Shape::Fpga,
            // the bootloader has its own two commands; every other area is read only
            layout::Area::Boot => return Err(refuse(Reason::NotReady, 0)),
            _ => return Err(refuse(Reason::ReadOnly, 0)),
        };
        let spec = areas::geometry(chunk.area);
        let start = chunk.start;
        let length = chunk.total_length;
        self.bounds(shape, spec.size, start, length)?;
        let grant = Grant { ours: self.ours(), unfreeze: chunk.flags & UNFREEZE != 0 };
        let equal_image = if writing {
            self.write_gate(chunk, flash, spec, shape, grant)?;
            // A WRITE consumes its CHECK: a second WRITE needs its own CHECK, so the README's
            // "the host checks, then writes" holds without exception (no CHECK outlives a WRITE).
            self.checked = None;
            self.equal_image(shape, start, length, chunk.total_crc)?
        } else {
            // CHECK writes nothing, but it precedes a WRITE: refuse a read-only area outright, and
            // forget any earlier passed CHECK (a WRITE must follow its own CHECK).
            if matches!(spec.rule, Rule::ReadOnly) {
                return Err(refuse(Reason::ReadOnly, 0));
            }
            self.checked = None;
            self.equal = WindowBits::new();
            false
        };
        self.boot.end_stream();
        self.device.crc_begin();
        self.phase = if writing { Phase::Writing } else { Phase::Checking };
        self.stream = Some(Stream {
            writing,
            shape,
            area: chunk.area,
            spec,
            start,
            length,
            crc: chunk.total_crc,
            consumed: 0,
            filled: 0,
            window_from: 0,
            mark_erased: false,
            block_erased: false,
            equal_image,
            header: [0; HEADER_BYTES],
        });
        Ok(())
    }

    /// A WRITE is a no-op when every unit already equals the flash and the validity mark is valid
    /// for this very length and CRC: then nothing is erased or programmed and the mark stays in
    /// place. For an APP image the reader of `formats` is the judge (the record's magic, length and
    /// CRC); for an FPGA image the header is among the compared bytes, so a fully-equal image is
    /// enough. A drive has no mark and skips its equal sectors one by one, so it never needs this.
    fn equal_image(
        &mut self,
        shape: Shape,
        start: u32,
        length: u32,
        crc: u32,
    ) -> Result<bool, Refuse> {
        if !all_equal(&self.equal, start, length, shape.step()) {
            return Ok(false);
        }
        match shape {
            Shape::App => {
                let mut rec = [0u8; 12];
                self.device
                    .read(Space::Internal, layout::RECORD, &mut rec)
                    .map_err(|_| refuse(Reason::FlashFault, layout::RECORD))?;
                let magic = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
                let len = u32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]);
                let stored = u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]);
                Ok(magic == formats::APP_MAGIC && len == length && stored == crc)
            }
            Shape::Fpga => Ok(true),
            Shape::Drive => Ok(false),
        }
    }

    /// The stream covers `[start, start + length)` of the area and respects the shape's alignment.
    fn bounds(&self, shape: Shape, size: u32, start: u32, length: u32) -> Result<(), Refuse> {
        let fits = length > 0 && start.checked_add(length).is_some_and(|end| end <= size);
        let aligned = match shape {
            Shape::App => start == 0 && (8..=layout::APP_MAX).contains(&length),
            Shape::Fpga => start == 0 && length >= HEADER_BYTES as u32,
            Shape::Drive => start.is_multiple_of(layout::DRIVE_SECTOR),
        };
        if fits && aligned { Ok(()) } else { Err(refuse(Reason::OutOfRange, 0)) }
    }

    fn write_gate(
        &mut self,
        chunk: &Chunk<'_>,
        flash: layout::Area,
        spec: Geo,
        shape: Shape,
        grant: Grant,
    ) -> Result<(), Refuse> {
        let (start, length) = (chunk.start, chunk.total_length);
        // a CHECK of the same stream must have passed in this session
        match self.checked {
            Some(c)
                if c.area == chunk.area
                    && c.start == start
                    && c.length == length
                    && c.crc == chunk.total_crc => {}
            _ => return Err(refuse(Reason::NotChecked, 0)),
        }
        self.battery_ok()?;
        if !self.proof_ok {
            return Err(refuse(Reason::NotReady, 0));
        }
        // while page 0 starts the app itself, a cut in its write would leave nothing that starts;
        // an app that is not valid has nothing to lose. The CRC unit is free: a passed CHECK, asked
        // for above, leaves no stream open
        let (chip, _) = self.device.boot_parts();
        let alone = shape == Shape::App && !bootloader_starts(chip);
        if alone && formats::valid_app(chip).is_some() {
            return Err(refuse(Reason::NotReady, 0));
        }
        // the chip answers, the bus is quiet, the target flash answers
        if self.device.chip_id() == 0 || !self.device.spi1_quiet() {
            return Err(refuse(Reason::FlashFault, 0));
        }
        if matches!(spec.space, Space::Spi0 | Space::Spi1)
            && self.device.jedec(spec.space) == [0; 3]
        {
            return Err(refuse(Reason::FlashFault, 0));
        }
        // the area is writable the way asked (rule, range, unfreeze); start is 0 for APP and FPGA,
        // so their permission is the whole area / slot, as the engine writes it in units
        let ok = match shape {
            Shape::App | Shape::Fpga => layout::erase_ok(flash, 0, spec.size, grant),
            // a partly covered last sector is erased whole and keeps its old bytes
            Shape::Drive => {
                let sectors = length.next_multiple_of(layout::DRIVE_SECTOR);
                layout::erase_ok(flash, start, sectors, grant)
            }
        };
        if ok { Ok(()) } else { Err(refuse(write_refusal(spec.rule, grant), 0)) }
    }

    fn feed(&mut self, chunk: &Chunk<'_>) -> Result<Reply<'static>, Refuse> {
        let (consumed, length, step) = {
            let s = match &self.stream {
                Some(s) => s,
                None => return Err(refuse(Reason::WrongPhase, 0)),
            };
            if s.area != chunk.area
                || s.start != chunk.start
                || s.length != chunk.total_length
                || s.crc != chunk.total_crc
            {
                return Err(refuse(Reason::BadOffset, s.consumed));
            }
            (s.consumed, s.length, s.shape.step() as usize)
        };
        if chunk.offset != consumed {
            return Err(refuse(Reason::BadOffset, consumed));
        }
        let mut data = chunk.data;
        while !data.is_empty() {
            let filled = self.stream.as_ref().unwrap().filled;
            let take = (step - filled).min(data.len());
            self.scratch.buf[filled..filled + take].copy_from_slice(&data[..take]);
            data = &data[take..];
            {
                let s = self.stream.as_mut().unwrap();
                s.filled += take;
                s.consumed += take as u32;
            }
            let s = self.stream.as_ref().unwrap();
            if s.filled == step || s.consumed == length {
                // an error after `consumed` has moved (a flash fault, a window that differs from
                // the CHECK pass) ends the stream here: a continuing piece then gets a clear
                // `WrongPhase`, a fresh CHECK or WRITE starts clean -- never a hang or a write at
                // the wrong place. A `BadOffset` above leaves the stream open to be resynced.
                if let Err(e) = self.process_unit() {
                    self.abort();
                    return Err(e);
                }
            }
        }
        if self.stream.as_ref().unwrap().consumed == length {
            self.finalize()
        } else {
            let s = self.stream.as_ref().unwrap();
            Ok(progress(s.writing, s.consumed, Stage::More))
        }
    }

    /// One window: CHECK records its equality and running mark; WRITE confirms the mark, then
    /// erases and programs as the shape and the equality bits require.
    fn process_unit(&mut self) -> Result<(), Refuse> {
        let (shape, writing, spec, start, window_from, filled) = {
            let s = self.stream.as_ref().unwrap();
            (s.shape, s.writing, s.spec, s.start, s.window_from, s.filled)
        };
        let step = shape.step();
        let addr = spec.start + start + window_from;
        let idx = ((start + window_from) / step) as usize;
        // feed this window into the one accumulator and read its running value
        self.device.crc_feed(&self.scratch.buf[..filled]);
        let mark = (self.device.crc_running() & 0xFFFF) as u16;
        // capture the form bytes at the first window
        if window_from == 0 {
            let take = match shape {
                Shape::App => 8,
                Shape::Fpga => filled.min(HEADER_BYTES),
                Shape::Drive => 0,
            };
            self.stream.as_mut().unwrap().header[..take].copy_from_slice(&self.scratch.buf[..take]);
        }
        // the bytes of a drive sector behind the end of the stream belong to the user: they are
        // read into the window, so the sector is compared and programmed whole
        let keeps_tail = shape == Shape::Drive && filled < step as usize;
        let valid = if keeps_tail { step as usize } else { filled };
        if keeps_tail {
            self.device
                .read(spec.space, addr + filled as u32, &mut self.scratch.buf[filled..valid])
                .map_err(|_| refuse(Reason::FlashFault, addr))?;
        }
        if writing {
            // data that differs from the CHECK pass is caught here, before any flash is touched
            if self.marks[idx] != mark {
                return Err(refuse(Reason::CrcMismatch, window_from));
            }
            if window_from == 0 {
                self.pre_erase_mark(shape, spec)?;
            }
            self.write_unit(shape, spec, start, window_from, valid, idx)?;
            // the final read-back covers the stream only, so the kept bytes are confirmed here
            if keeps_tail && !self.unit_equals_flash(spec.space, addr, valid, step)? {
                return Err(refuse(Reason::FlashFault, addr));
            }
        } else {
            self.marks[idx] = mark;
            let equal = self.unit_equals_flash(spec.space, addr, valid, step)?;
            self.equal.set(idx, equal);
        }
        let s = self.stream.as_mut().unwrap();
        s.window_from += step;
        s.filled = 0;
        Ok(())
    }

    /// Erase the old validity mark before any other erase: the APP record page, or FPGA block 0
    /// (block 0 is erased even when equal, as its header is the mark and is rewritten last).
    fn pre_erase_mark(&mut self, shape: Shape, spec: Geo) -> Result<(), Refuse> {
        if self.stream.as_ref().unwrap().equal_image {
            return Ok(());
        }
        match shape {
            Shape::App => {
                // the area is marked unfinished before the first erase: an erase that fails must
                // not leave a half-erased unit counting as finished (a later BOOT commit relies on
                // the set).
                self.mark_unfinished();
                erase_tries(&mut self.device, Space::Internal, layout::RECORD_PAGE, layout::PAGE)?;
                self.stream.as_mut().unwrap().mark_erased = true;
            }
            Shape::Fpga => {
                self.mark_unfinished();
                erase_tries(&mut self.device, Space::Spi1, spec.start, image::BLOCK)?;
                let s = self.stream.as_mut().unwrap();
                s.mark_erased = true;
                s.block_erased = true;
            }
            Shape::Drive => {}
        }
        Ok(())
    }

    fn write_unit(
        &mut self,
        shape: Shape,
        spec: Geo,
        start: u32,
        window_from: u32,
        valid: usize,
        idx: usize,
    ) -> Result<(), Refuse> {
        let addr = spec.start + start + window_from;
        match shape {
            Shape::App => {
                // the record page was erased with the old mark, unless the whole image is equal
                let is_record_page = addr == layout::RECORD_PAGE;
                let s = self.stream.as_ref().unwrap();
                if s.equal_image || (self.equal.get(idx) && !is_record_page) {
                    return Ok(());
                }
                if !is_record_page {
                    self.mark_unfinished();
                    erase_tries(&mut self.device, Space::Internal, addr, layout::PAGE)?;
                }
                self.program_internal(addr, valid)
            }
            Shape::Drive => {
                if self.equal.get(idx) {
                    return Ok(());
                }
                self.mark_unfinished();
                erase_tries(&mut self.device, Space::Spi0, addr, layout::DRIVE_SECTOR)?;
                self.program_pages(Space::Spi0, addr, valid, 0)
            }
            Shape::Fpga => self.write_fpga_window(spec, window_from, valid),
        }
    }

    /// An FPGA window: at a new 64 KB block decide its erase (any window dirty), then program this
    /// window if the block was erased; block 0's header [0, HEADER_BYTES) is deferred to the mark.
    fn write_fpga_window(
        &mut self,
        spec: Geo,
        window_from: u32,
        valid: usize,
    ) -> Result<(), Refuse> {
        let block_off = window_from - window_from % image::BLOCK;
        if window_from != 0 && window_from.is_multiple_of(image::BLOCK) {
            if self.block_dirty(block_off) {
                self.mark_unfinished();
                erase_tries(&mut self.device, Space::Spi1, spec.start + block_off, image::BLOCK)?;
                self.stream.as_mut().unwrap().block_erased = true;
            } else {
                self.stream.as_mut().unwrap().block_erased = false;
            }
        }
        if !self.stream.as_ref().unwrap().block_erased {
            return Ok(());
        }
        let addr = spec.start + window_from;
        let skip = if window_from == 0 { HEADER_BYTES } else { 0 };
        self.program_pages(Space::Spi1, addr, valid, skip)
    }

    /// Any window of this 64 KB block that belongs to the image differs from the flash. Windows
    /// behind the image's end (a last block that does not fill 64 KB) are not compared: what lies
    /// there in an equal last block is left alone (README).
    fn block_dirty(&self, block_off: u32) -> bool {
        let step = WINDOW as u32;
        let s = self.stream.as_ref().unwrap();
        let first = (block_off / step) as usize;
        let total = s.length.div_ceil(step) as usize;
        let end = ((block_off + image::BLOCK) / step) as usize;
        let last = end.min(total);
        (first..last).any(|i| !self.equal.get(i))
    }

    /// Program `buf[0..valid]` into an erased internal page, one word at a time, skipping the words
    /// that are already all ones (as the loader programs the app).
    fn program_internal(&mut self, addr: u32, valid: usize) -> Result<(), Refuse> {
        let mut at = 0;
        while at < valid {
            let mut word = [0xFF; 4];
            let n = (valid - at).min(4);
            word[..n].copy_from_slice(&self.scratch.buf[at..at + n]);
            if word != [0xFF; 4] {
                program_tries(&mut self.device, Space::Internal, addr + at as u32, &word)?;
            }
            at += 4;
        }
        Ok(())
    }

    /// Program `buf[skip..valid]` at `addr + skip` into an erased SPI area, page by page.
    fn program_pages(
        &mut self,
        space: Space,
        addr: u32,
        valid: usize,
        skip: usize,
    ) -> Result<(), Refuse> {
        let unit = page_unit(space);
        let mut at = skip;
        while at < valid {
            let page_left = unit - (addr + at as u32) % unit;
            let n = ((valid - at) as u32).min(unit).min(page_left) as usize;
            program_tries(
                &mut self.device,
                space,
                addr + at as u32,
                &self.scratch.buf[at..at + n],
            )?;
            at += n;
        }
        Ok(())
    }

    /// The whole erase unit at `addr` equals what a fresh write would leave: the data bytes match
    /// and the tail of the unit is erased (all ones). The APP record is no image byte (`APP_MAX`
    /// ends below it): it is not compared here, `equal_image` judges it.
    fn unit_equals_flash(
        &mut self,
        space: Space,
        addr: u32,
        valid: usize,
        step: u32,
    ) -> Result<bool, Refuse> {
        let mut at = 0u32;
        while at < step {
            let want = (step - at).min(CHUNK as u32) as usize;
            let read = read_len(space, want);
            self.device
                .read(space, addr + at, &mut self.scratch.chunk[..read])
                .map_err(|_| refuse(Reason::FlashFault, addr + at))?;
            for i in 0..want {
                let pos = at as usize + i;
                if space == Space::Internal && addr + pos as u32 >= layout::RECORD {
                    break;
                }
                let expect = if pos < valid { self.scratch.buf[pos] } else { 0xFF };
                if self.scratch.chunk[i] != expect {
                    return Ok(false);
                }
            }
            at += want as u32;
        }
        Ok(true)
    }

    fn finalize(&mut self) -> Result<Reply<'static>, Refuse> {
        let (writing, shape, spec, start, length, crc, area) = {
            let s = self.stream.as_ref().unwrap();
            (s.writing, s.shape, s.spec, s.start, s.length, s.crc, s.area)
        };
        if !writing {
            let computed = self.device.crc_end();
            if computed != crc {
                self.abort();
                return Err(refuse(Reason::CrcMismatch, computed));
            }
            if let Err(bad) = self.form_check(shape, length) {
                self.abort();
                return Err(bad);
            }
            self.checked = Some(Checked { area, start, length, crc });
            self.stream = None;
            self.phase = Phase::Checked;
            Ok(Reply::Check(Progress { next_offset: length, stage: Stage::Done }))
        } else {
            // close the data accumulator
            let _ = self.device.crc_end();
            if self.stream.as_ref().unwrap().equal_image {
                // nothing was written: an equal image with a valid mark is a finished area, also
                // when an earlier write of it stopped with an error (README).
                self.unfinished.remove(area);
                self.stream = None;
                self.phase = Phase::Idle;
                return Ok(Reply::Write(Progress { next_offset: length, stage: Stage::Done }));
            }
            // read the whole range back and confirm it before the mark is written
            let readback = match self.readback_crc(shape, spec, start, length) {
                Ok(readback) => readback,
                Err(e) => {
                    // the mark is not written: the area stays unfinished
                    self.stream = None;
                    self.phase = Phase::Idle;
                    return Err(e);
                }
            };
            if readback != crc {
                self.stream = None;
                self.phase = Phase::Idle;
                return Err(refuse(Reason::CrcMismatch, readback));
            }
            if let Err(e) = self.write_mark(shape, spec, length, crc) {
                // the mark did not read back equal: the area stays unfinished (not removed)
                self.stream = None;
                self.phase = Phase::Idle;
                return Err(e);
            }
            self.unfinished.remove(area);
            self.stream = None;
            self.phase = Phase::Idle;
            Ok(Reply::Write(Progress { next_offset: length, stage: Stage::Done }))
        }
    }

    fn abort(&mut self) {
        self.stream = None;
        self.phase = Phase::Idle;
    }

    fn form_check(&self, shape: Shape, length: u32) -> Result<(), Refuse> {
        match shape {
            Shape::App => {
                let h = &self.stream.as_ref().unwrap().header;
                let sp = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
                let reset = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
                if formats::vectors_ok(sp, reset, length) {
                    Ok(())
                } else {
                    Err(refuse(Reason::NotReady, 0))
                }
            }
            Shape::Fpga => {
                let head = &self.stream.as_ref().unwrap().header;
                if image::is_own_image(head) { Ok(()) } else { Err(refuse(Reason::NotReady, 0)) }
            }
            Shape::Drive => Ok(()),
        }
    }

    /// CRC-32 of the written range read back from the flash; for an FPGA image the deferred block-0
    /// header (still erased in the flash) is substituted from the buffer.
    fn readback_crc(
        &mut self,
        shape: Shape,
        spec: Geo,
        start: u32,
        length: u32,
    ) -> Result<u32, Refuse> {
        self.device.crc_begin();
        let base = spec.start + start;
        let fpga = shape == Shape::Fpga;
        let mut at = 0u32;
        while at < length {
            self.device.kick();
            let want = (length - at).min(CHUNK as u32) as usize;
            let read = read_len(spec.space, want);
            self.device
                .read(spec.space, base + at, &mut self.scratch.chunk[..read])
                .map_err(|_| refuse(Reason::FlashFault, base + at))?;
            if fpga && at < HEADER_BYTES as u32 {
                let end = (at + want as u32).min(HEADER_BYTES as u32);
                for pos in at..end {
                    self.scratch.chunk[(pos - at) as usize] =
                        self.stream.as_ref().unwrap().header[pos as usize];
                }
            }
            self.device.crc_feed(&self.scratch.chunk[..want]);
            at += want as u32;
        }
        Ok(self.device.crc_end())
    }

    /// Write the validity mark last: the APP record (length, CRC, then the magic) or the FPGA
    /// block-0 header buffered during the write.
    fn write_mark(&mut self, shape: Shape, spec: Geo, length: u32, crc: u32) -> Result<(), Refuse> {
        match shape {
            Shape::App => {
                program_tries(
                    &mut self.device,
                    Space::Internal,
                    layout::RECORD + 4,
                    &length.to_le_bytes(),
                )?;
                program_tries(
                    &mut self.device,
                    Space::Internal,
                    layout::RECORD + 8,
                    &crc.to_le_bytes(),
                )?;
                program_tries(
                    &mut self.device,
                    Space::Internal,
                    layout::RECORD,
                    &formats::APP_MAGIC.to_le_bytes(),
                )?;
                // `program` does not verify (see device.rs): read the record back and judge it by
                // the same reader the bootloader uses. A mark that did not take is a flash fault;
                // the area is left unfinished.
                let mut rec = [0u8; 12];
                self.device
                    .read(Space::Internal, layout::RECORD, &mut rec)
                    .map_err(|_| refuse(Reason::FlashFault, layout::RECORD))?;
                let ok = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) == formats::APP_MAGIC
                    && u32::from_le_bytes([rec[4], rec[5], rec[6], rec[7]]) == length
                    && u32::from_le_bytes([rec[8], rec[9], rec[10], rec[11]]) == crc;
                if ok { Ok(()) } else { Err(refuse(Reason::FlashFault, layout::RECORD)) }
            }
            Shape::Fpga => {
                let head = self.stream.as_ref().unwrap().header;
                program_tries(&mut self.device, Space::Spi1, spec.start, &head)?;
                // read the header back and confirm it, as `program` does not verify (see device.rs)
                let mut back = [0u8; HEADER_BYTES];
                self.device
                    .read(Space::Spi1, spec.start, &mut back)
                    .map_err(|_| refuse(Reason::FlashFault, spec.start))?;
                if back == head { Ok(()) } else { Err(refuse(Reason::FlashFault, spec.start)) }
            }
            Shape::Drive => Ok(()),
        }
    }

    fn mark_unfinished(&mut self) {
        let area: Area = self.stream.as_ref().unwrap().area;
        self.unfinished.insert(area);
    }
}

/// Every window the image covers (`start` for `length` bytes in `step` units) equals the flash.
fn all_equal(equal: &WindowBits, start: u32, length: u32, step: u32) -> bool {
    let first = (start / step) as usize;
    let count = length.div_ceil(step) as usize;
    (first..first + count).all(|i| equal.get(i))
}
