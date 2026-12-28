//! The CHECK and WRITE streams. One `piece` entry serves both: a new stream opens at offset 0 (the
//! area is classified and the gate of a WRITE is checked), then each piece fills the RAM window and
//! acts on the flash a window at a time. CHECK reads and compares only; WRITE erases and programs.
//!
//! The order a WRITE keeps (see `ramloader/README.md`, "Write engine"):
//! - the old validity mark is erased first of all (APP record page, FPGA block 0), so a cut never
//!   leaves an old valid mark over a half-new image;
//! - a running CRC per window, recorded by CHECK, is confirmed before the window's erase or
//!   program, so a window that differs from the CHECK pass is caught before its flash is touched;
//! - a unit equal to the flash is skipped (APP page by page, drive sector by sector); a 64 KB FPGA
//!   block is erased only when one of its windows differs, and then all its windows are programmed;
//! - each erase and each program is retried up to `TRIES` times; a unit that still fails stops the
//!   stream with `FlashFault` (detail = the address);
//! - after the last window the whole range is read back and its CRC must equal the stated one; only
//!   then is the mark written last (APP record, magic last; FPGA block-0 header; the two vector
//!   words of an app of the original layout, whose first page is always written).

use super::{
    CHUNK, Checked, Device, Engine, HEADER_BYTES, Refuse, Shape, Stream, TRIES, WINDOW, Windows,
    commit::{BootImage, bootloader_starts},
    read_len, refuse, write_refusal,
};
use crate::app_start::{self, ORIGINAL_APP_BASE};
use crate::areas;
use crate::crc::Crc;
use crate::formats;
use crate::fpga_image as image;
use crate::layout::{self, Grant, Rule, Space};
use crate::protocol::{Chunk, ORIGINAL, Progress, Reason, Reply, Stage, UNFREEZE};
use crate::spi_flash::chip_answers;
use core::ops::Range;

/// The stack pointer and the reset vector at the start of an app.
const VECTOR_BYTES: usize = 8;

/// Retry an erase up to `TRIES` times; the watchdog is kicked before each try.
fn erase_tries<D: Device>(device: &mut D, space: Space, addr: u32) -> Result<(), Refuse> {
    for _ in 0..TRIES {
        device.kick();
        if device.erase(space, addr).is_ok() {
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

impl Stream {
    /// The flash address of the current window.
    fn window_addr(&self) -> u32 {
        self.spec.start + self.start + self.window_from
    }

    /// The current window's place in the tables of `Windows`.
    fn window_index(&self) -> usize {
        ((self.start + self.window_from) / self.shape.step()) as usize
    }

    /// The piece continues this stream: the same kind, the same stream, the next offset, and no
    /// byte behind the stated length.
    fn takes(&self, chunk: &Chunk<'_>, writing: bool) -> Result<(), Refuse> {
        if self.writing != writing {
            return Err(refuse(Reason::WrongPhase, 0));
        }
        let same = self.area == chunk.area
            && self.original == (chunk.flags & ORIGINAL != 0)
            && (self.start, self.length, self.crc)
                == (chunk.start, chunk.total_length, chunk.total_crc);
        if !same || chunk.offset != self.consumed {
            return Err(refuse(Reason::BadOffset, self.consumed));
        }
        if chunk.data.len() as u32 > self.length - self.consumed {
            return Err(refuse(Reason::BadPayload, 0));
        }
        Ok(())
    }
}

impl<'a, D: Device> Engine<'a, D> {
    /// One piece of a CHECK (`writing` false) or WRITE (`writing` true) stream.
    ///
    /// The open stream is taken out of the engine here and put back only when it goes on: a piece
    /// that does not continue it is refused with the stream as it was (the host resyncs at the
    /// offset of the `BadOffset` reply), and every error after a byte was taken (a flash fault, a
    /// window that differs from the CHECK pass) ends the stream. A continuing piece then gets
    /// `WrongPhase` and a fresh CHECK or WRITE starts clean.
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
            self.stream = Some(self.open(&chunk, writing)?);
        }
        let Some(mut stream) = self.stream.take() else {
            return Err(refuse(Reason::WrongPhase, 0));
        };
        if let Err(refusal) = stream.takes(&chunk, writing) {
            self.stream = Some(stream);
            return Err(refusal);
        }
        self.feed(&mut stream, chunk.data)?;
        if stream.consumed == stream.length {
            return self.finish(&stream);
        }
        let reply = progress(writing, stream.consumed, Stage::More);
        self.stream = Some(stream);
        Ok(reply)
    }

    /// Open a new stream at offset 0: classify the area, check bounds and, for a WRITE, the whole
    /// gate (a passed CHECK of the same stream, the battery, the proof, the ids, a quiet bus and
    /// the area's write permission).
    fn open(&mut self, chunk: &Chunk<'_>, writing: bool) -> Result<Stream, Refuse> {
        let flash = match areas::flash_area(chunk.area) {
            Some(flash) => flash,
            // the whole internal flash is read only
            None => return Err(refuse(Reason::ReadOnly, 0)),
        };
        // a part of the original firmware is its app or the image of FPGA slot A
        let original = chunk.flags & ORIGINAL != 0;
        let shape = match (flash, original) {
            (layout::Area::App, false) => Shape::App,
            (layout::Area::App, true) => Shape::OriginalApp,
            (layout::Area::Drive, false) => Shape::Drive,
            (layout::Area::FpgaA, _) | (layout::Area::FpgaB, false) => Shape::Fpga,
            // the bootloader has its own two commands; every other area is read only
            (layout::Area::Boot, false) => return Err(refuse(Reason::NotReady, 0)),
            _ => return Err(refuse(Reason::ReadOnly, 0)),
        };
        let spec = areas::geometry(chunk.area);
        let start = chunk.start;
        let length = chunk.total_length;
        bounds(shape, spec.size, start, length)?;
        let grant = Grant { ours: self.ours(), unfreeze: chunk.flags & UNFREEZE != 0 };
        let equal_image = if writing {
            self.write_gate(chunk, flash, shape, grant)?;
            // A WRITE consumes its CHECK: a second WRITE needs its own CHECK, so the README's
            // "the host checks, then writes" holds without exception (no CHECK outlives a WRITE).
            self.checked = None;
            self.equal_image(shape, start, length, chunk.total_crc)
        } else {
            // CHECK writes nothing, but it precedes a WRITE: refuse a read-only area outright, and
            // forget any earlier passed CHECK (a WRITE must follow its own CHECK).
            if matches!(spec.rule, Rule::ReadOnly) {
                return Err(refuse(Reason::ReadOnly, 0));
            }
            self.checked = None;
            self.scratch.windows.forget_equal();
            false
        };
        self.boot.end_stream();
        Ok(Stream {
            writing,
            shape,
            area: chunk.area,
            spec,
            start,
            length,
            crc: chunk.total_crc,
            running: Crc::start(self.device.boot_parts().0),
            consumed: 0,
            filled: 0,
            window_from: 0,
            block_erased: false,
            equal_image,
            original,
            header: [0; HEADER_BYTES],
        })
    }

    /// A WRITE is a no-op when every unit already equals the flash and the validity mark is valid
    /// for this very length and CRC: then nothing is erased or programmed and the mark stays in
    /// place. For an APP image the record must name this length and CRC under its magic (the
    /// record as `formats` reads it); for an FPGA image the header is among the compared bytes, so
    /// a fully-equal image is enough, as are the vectors of an app of the original layout, which
    /// has no record of ours beside it. A drive has no mark and skips its equal sectors one by
    /// one, so it never needs this.
    fn equal_image(&mut self, shape: Shape, start: u32, length: u32, crc: u32) -> bool {
        all_equal(&self.scratch.windows, start, length, shape.step())
            && match shape {
                Shape::App => self.record_names(length, crc),
                Shape::OriginalApp => self.record()[0] != formats::APP_MAGIC,
                Shape::Fpga => true,
                Shape::Drive => false,
            }
    }

    /// The app record in the flash is the mark of an image of this length and CRC.
    fn record_names(&mut self, length: u32, crc: u32) -> bool {
        self.record() == [formats::APP_MAGIC, length, crc]
    }

    fn record(&mut self) -> [u32; 3] {
        formats::record(self.device.boot_parts().0)
    }

    fn write_gate(
        &mut self,
        chunk: &Chunk<'_>,
        flash: layout::Area,
        shape: Shape,
        grant: Grant,
    ) -> Result<(), Refuse> {
        let spec = areas::geometry(chunk.area);
        let (start, length) = (chunk.start, chunk.total_length);
        // a CHECK of the same stream must have passed in this session
        match self.checked {
            Some(c)
                if c.area == chunk.area
                    && c.start == start
                    && c.length == length
                    && c.crc == chunk.total_crc
                    && c.original == (chunk.flags & ORIGINAL != 0) => {}
            _ => return Err(refuse(Reason::NotChecked, 0)),
        }
        self.battery_ok()?;
        if !self.proof_ok {
            return Err(refuse(Reason::NotReady, 0));
        }
        // while page 0 starts the app itself, a cut in its write would leave nothing that starts;
        // an app that is not valid has nothing to lose, and an app of the original layout is
        // written behind a bootloader only. The CRC unit is free: this WRITE opens a stream, and
        // the one it replaces is not continued
        let (chip, _) = self.device.boot_parts();
        let loses_the_start = match shape {
            Shape::App => !bootloader_starts(chip) && formats::valid_app(chip).is_some(),
            Shape::OriginalApp => !bootloader_starts(chip),
            Shape::Drive | Shape::Fpga => false,
        };
        if loses_the_start {
            return Err(refuse(Reason::NotReady, 0));
        }
        // the chip answers, the bus is quiet, the target flash answers
        if self.device.chip_id() == 0 || !self.device.spi1_quiet() {
            return Err(refuse(Reason::FlashFault, 0));
        }
        if matches!(spec.space, Space::Spi0 | Space::Spi1)
            && !chip_answers(self.device.jedec(spec.space))
        {
            return Err(refuse(Reason::FlashFault, 0));
        }
        // the area is writable the way asked (rule, range, unfreeze); start is 0 for APP and FPGA,
        // so their permission is the whole area / slot, as the engine writes it in units
        let ok = match shape {
            Shape::App | Shape::OriginalApp | Shape::Fpga => {
                layout::erase_ok(flash, 0, spec.size, grant)
            }
            // a partly covered last sector is erased whole and keeps its old bytes
            Shape::Drive => {
                let sectors = length.next_multiple_of(layout::DRIVE_SECTOR);
                layout::erase_ok(flash, start, sectors, grant)
            }
        };
        if ok { Ok(()) } else { Err(refuse(write_refusal(spec.rule, grant), 0)) }
    }

    /// Fill the RAM window with the bytes of a piece `takes` accepted and act on each full window
    /// and on the last one of the stream.
    fn feed(&mut self, s: &mut Stream, mut data: &[u8]) -> Result<(), Refuse> {
        let step = s.shape.step() as usize;
        while !data.is_empty() {
            let take = (step - s.filled).min(data.len());
            self.scratch.buf[s.filled..s.filled + take].copy_from_slice(&data[..take]);
            data = &data[take..];
            s.filled += take;
            s.consumed += take as u32;
            if s.filled == step || s.consumed == s.length {
                self.window(s)?;
            }
        }
        Ok(())
    }

    /// One window: CHECK records its equality and running mark; WRITE confirms the mark, then
    /// erases and programs as the shape and the equality bits require.
    fn window(&mut self, s: &mut Stream) -> Result<(), Refuse> {
        let step = s.shape.step();
        let (addr, idx, filled) = (s.window_addr(), s.window_index(), s.filled);
        // the running CRC with this window, the bytes after its last whole word included
        let (unit, _) = self.device.boot_parts();
        s.running.feed(unit, &self.scratch.buf[..filled]);
        let mark = s.running.so_far(unit) as u16;
        // capture the form bytes at the first window
        if s.window_from == 0 {
            let take = match s.shape {
                Shape::App | Shape::OriginalApp => VECTOR_BYTES,
                Shape::Fpga => filled.min(HEADER_BYTES),
                Shape::Drive => 0,
            };
            s.header[..take].copy_from_slice(&self.scratch.buf[..take]);
        }
        // the bytes of a drive sector behind the end of the stream belong to the user: they are
        // read into the window, so the sector is compared and programmed whole
        let keeps_tail = s.shape == Shape::Drive && filled < step as usize;
        let valid = if keeps_tail { step as usize } else { filled };
        if keeps_tail {
            self.device.read(
                s.spec.space,
                addr + filled as u32,
                &mut self.scratch.buf[filled..valid],
            )?;
        }
        if s.writing {
            // a window that differs from the CHECK pass is caught here, before its flash is touched
            if !self.scratch.windows.confirm(idx, mark) {
                return Err(refuse(Reason::CrcMismatch, s.window_from));
            }
            if s.window_from == 0 {
                self.pre_erase_mark(s)?;
            }
            self.write_unit(s, valid)?;
            // the final read-back covers the stream only, so the kept bytes are confirmed here
            if keeps_tail && !self.unit_equals_flash(s.spec.space, addr, valid, step)? {
                return Err(refuse(Reason::FlashFault, addr));
            }
        } else {
            let equal = self.unit_equals_flash(s.spec.space, addr, valid, step)?;
            self.scratch.windows.record(idx, mark, equal);
        }
        s.window_from += step;
        s.filled = 0;
        Ok(())
    }

    /// Erase the old validity mark before any other erase: the APP record page, or FPGA block 0
    /// (block 0 is erased even when equal, as its header is the mark and is rewritten last). The
    /// area is marked unfinished before the erase: an erase that fails must not leave a
    /// half-erased unit counting as finished (a later BOOT commit relies on the set).
    fn pre_erase_mark(&mut self, s: &mut Stream) -> Result<(), Refuse> {
        if s.equal_image {
            return Ok(());
        }
        match s.shape {
            Shape::App | Shape::OriginalApp => {
                self.unfinished.insert(s.area);
                erase_tries(&mut self.device, Space::Internal, layout::RECORD_PAGE)?;
            }
            Shape::Fpga => {
                self.unfinished.insert(s.area);
                erase_tries(&mut self.device, Space::Spi1, s.spec.start)?;
                s.block_erased = true;
            }
            Shape::Drive => {}
        }
        Ok(())
    }

    /// Write the window `buf[..valid]` unless it equals the flash.
    fn write_unit(&mut self, s: &mut Stream, valid: usize) -> Result<(), Refuse> {
        let addr = s.window_addr();
        let equal = self.scratch.windows.equal(s.window_index());
        match s.shape {
            Shape::App | Shape::OriginalApp => {
                // the record page was erased with the old mark, unless the whole image is equal
                let is_record_page = addr == layout::RECORD_PAGE;
                // the first page of an app of the original layout waits for its vectors: the mark
                let vectors_last = s.shape == Shape::OriginalApp && s.window_from == 0;
                if s.equal_image || (equal && !is_record_page && !vectors_last) {
                    return Ok(());
                }
                if !is_record_page {
                    self.unfinished.insert(s.area);
                    erase_tries(&mut self.device, Space::Internal, addr)?;
                }
                let skip = if vectors_last { VECTOR_BYTES } else { 0 };
                self.program_internal(addr, skip..valid)
            }
            Shape::Drive => {
                if equal {
                    return Ok(());
                }
                self.unfinished.insert(s.area);
                erase_tries(&mut self.device, Space::Spi0, addr)?;
                self.program_pages(Space::Spi0, addr, valid, 0)
            }
            Shape::Fpga => self.write_fpga_window(s, valid),
        }
    }

    /// An FPGA window: at a new 64 KB block decide its erase (any window dirty), then program this
    /// window if the block was erased; block 0's header [0, HEADER_BYTES) is deferred to the mark.
    fn write_fpga_window(&mut self, s: &mut Stream, valid: usize) -> Result<(), Refuse> {
        let from = s.window_from;
        if from != 0 && from.is_multiple_of(image::BLOCK) {
            s.block_erased = self.block_dirty(s, from);
            if s.block_erased {
                self.unfinished.insert(s.area);
                erase_tries(&mut self.device, Space::Spi1, s.spec.start + from)?;
            }
        }
        if !s.block_erased {
            return Ok(());
        }
        let skip = if from == 0 { HEADER_BYTES } else { 0 };
        self.program_pages(Space::Spi1, s.window_addr(), valid, skip)
    }

    /// Any window of the 64 KB block at `block_off` that belongs to the image differs from the
    /// flash. Windows behind the image's end (a last block that does not fill 64 KB) are not
    /// compared: what lies there in an equal last block is left alone (README).
    fn block_dirty(&self, s: &Stream, block_off: u32) -> bool {
        let step = WINDOW as u32;
        let first = (block_off / step) as usize;
        let total = s.length.div_ceil(step) as usize;
        let end = ((block_off + image::BLOCK) / step) as usize;
        (first..end.min(total)).any(|i| !self.scratch.windows.equal(i))
    }

    /// Program `buf[bytes]` (from a word start on) into an erased internal page at `addr`, one word
    /// at a time, skipping the words that are already all ones; a last word the data does not fill
    /// is padded with ones.
    fn program_internal(&mut self, addr: u32, bytes: Range<usize>) -> Result<(), Refuse> {
        let (mut at, valid) = (bytes.start, bytes.end);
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
            self.device.read(space, addr + at, &mut self.scratch.chunk[..read])?;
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

    /// The last window is done. A CHECK passes when the whole data has the stated CRC and the form
    /// of its area. A WRITE reads its range back and writes the validity mark last; any error
    /// before that leaves the area unfinished and without a mark.
    fn finish(&mut self, s: &Stream) -> Result<Reply<'static>, Refuse> {
        let done = Progress { next_offset: s.length, stage: Stage::Done };
        if !s.writing {
            let computed = s.running.so_far(self.device.boot_parts().0);
            if computed != s.crc {
                return Err(refuse(Reason::CrcMismatch, computed));
            }
            form_check(s)?;
            self.checked = Some(Checked {
                area: s.area,
                start: s.start,
                length: s.length,
                crc: s.crc,
                original: s.original,
            });
            return Ok(Reply::Check(done));
        }
        // An equal image with a valid mark had nothing written: it is a finished area, also when
        // an earlier write of it stopped with an error (README).
        if !s.equal_image {
            let readback = self.readback_crc(s)?;
            if readback != s.crc {
                return Err(refuse(Reason::CrcMismatch, readback));
            }
            self.write_mark(s)?;
        }
        self.unfinished.remove(s.area);
        Ok(Reply::Write(done))
    }

    /// CRC-32 of the written range read back from the flash; the bytes that wait for the mark
    /// (still erased in the flash: the block-0 header of an FPGA image, the vectors of an app of
    /// the original layout) are substituted from the buffer.
    fn readback_crc(&mut self, s: &Stream) -> Result<u32, Refuse> {
        let mut crc = Crc::start(self.device.boot_parts().0);
        let base = s.spec.start + s.start;
        let header = match s.shape {
            Shape::Fpga => HEADER_BYTES,
            Shape::OriginalApp => VECTOR_BYTES,
            Shape::App | Shape::Drive => 0,
        };
        let mut at = 0u32;
        while at < s.length {
            self.device.kick();
            let want = (s.length - at).min(CHUNK as u32) as usize;
            let read = read_len(s.spec.space, want);
            self.device.read(s.spec.space, base + at, &mut self.scratch.chunk[..read])?;
            if let Some(deferred) = s.header.get(at as usize..header) {
                let n = deferred.len().min(want);
                self.scratch.chunk[..n].copy_from_slice(&deferred[..n]);
            }
            crc.feed(self.device.boot_parts().0, &self.scratch.chunk[..want]);
            at += want as u32;
        }
        Ok(crc.finish(self.device.boot_parts().0))
    }

    /// Write the validity mark last: the APP record (length, CRC, then the magic), the FPGA
    /// block-0 header buffered during the write, or the stack pointer and then the reset vector of
    /// an app of the original layout. `program` does not verify (see device.rs), so the
    /// mark is read back; one that did not take is a flash fault and the area stays unfinished.
    fn write_mark(&mut self, s: &Stream) -> Result<(), Refuse> {
        match s.shape {
            Shape::App => {
                let fields = [(4, s.length), (8, s.crc), (0, formats::APP_MAGIC)];
                for (at, word) in fields {
                    let addr = layout::RECORD + at;
                    program_tries(&mut self.device, Space::Internal, addr, &word.to_le_bytes())?;
                }
                let took = self.record_names(s.length, s.crc);
                if took { Ok(()) } else { Err(refuse(Reason::FlashFault, layout::RECORD)) }
            }
            Shape::Fpga => {
                let at = s.spec.start;
                program_tries(&mut self.device, Space::Spi1, at, &s.header)?;
                let mut back = [0u8; HEADER_BYTES];
                self.device.read(Space::Spi1, at, &mut back)?;
                if back == s.header { Ok(()) } else { Err(refuse(Reason::FlashFault, at)) }
            }
            Shape::OriginalApp => {
                let at = s.spec.start + s.start;
                let vectors = &s.header[..VECTOR_BYTES];
                for (word, bytes) in vectors.chunks(4).enumerate() {
                    program_tries(&mut self.device, Space::Internal, at + 4 * word as u32, bytes)?;
                }
                let mut back = [0u8; VECTOR_BYTES];
                self.device.read(Space::Internal, at, &mut back)?;
                if back == *vectors { Ok(()) } else { Err(refuse(Reason::FlashFault, at)) }
            }
            Shape::Drive => Ok(()),
        }
    }
}

/// The stream covers `[start, start + length)` of the area and respects the shape's alignment.
fn bounds(shape: Shape, size: u32, start: u32, length: u32) -> Result<(), Refuse> {
    let fits = length > 0 && start.checked_add(length).is_some_and(|end| end <= size);
    let aligned = match shape {
        Shape::App => start == 0 && (8..=layout::APP_MAX).contains(&length),
        // from its vectors to, at most, the record of ours that must stay erased
        Shape::OriginalApp => {
            start == ORIGINAL_APP_BASE - layout::APP_BASE
                && length >= VECTOR_BYTES as u32
                && start.saturating_add(length) <= layout::APP_MAX
        }
        Shape::Fpga => start == 0 && length >= HEADER_BYTES as u32,
        Shape::Drive => start.is_multiple_of(layout::DRIVE_SECTOR),
    };
    if fits && aligned { Ok(()) } else { Err(refuse(Reason::OutOfRange, 0)) }
}

/// The form of the area, by the first bytes of the stream: the vectors of an app (of ours or of the
/// original layout, each counted from its own base), the header of
/// an own FPGA image. An FPGA image the host flags as original has no form the loader knows: a
/// wrong one costs a slot the loader can write again.
fn form_check(s: &Stream) -> Result<(), Refuse> {
    let [sp, reset] = [0, 4].map(|at| {
        u32::from_le_bytes([s.header[at], s.header[at + 1], s.header[at + 2], s.header[at + 3]])
    });
    let ok = match s.shape {
        Shape::App => formats::vectors_ok(sp, reset, s.length),
        Shape::OriginalApp => app_start::starts_app(sp, reset, s.start + s.length),
        Shape::Fpga => s.original || image::is_own_image(&s.header),
        Shape::Drive => true,
    };
    if ok { Ok(()) } else { Err(refuse(Reason::NotReady, 0)) }
}

/// Every window the image covers (`start` for `length` bytes in `step` units) equals the flash.
fn all_equal(windows: &Windows, start: u32, length: u32, step: u32) -> bool {
    let first = (start / step) as usize;
    let count = length.div_ceil(step) as usize;
    (first..first + count).all(|i| windows.equal(i))
}
