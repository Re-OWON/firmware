//! Host-only recording model of the FPGA register file (interface v3) for the host tests of the
//! HDS307S app: one `regs::Bus` double instead of a hand-written one per test file. Never a fw
//! dependency.
//!
//! `RegFile` does three things on every access:
//! 1. checks it against the row's kind from the generated table (`regs::ROW_KIND`, built from
//!    regmap_v3 by regs/build.rs): a write to a read / FIFO row (other than a `regs::KEYED_WRITES`
//!    key), a read of a settings / strobe / pointer / stream row, or any access to an address
//!    without a row panics with the row's address, name and kind. On the FPGA such a read returns 0
//!    and such a write is lost, so it is a program bug;
//! 2. logs it (`log`: `('w' | 'r', row, value)`, the value written or the value the read returned)
//!    and keeps the last value written to every row (`written`: what the FPGA holds, the "readback"
//!    a behaviour may use);
//! 3. hands it to the test's `Behaviour`: the scenario's FPGA (STATUS bits, FIFO words, fixed ID
//!    rows, a record / eye / take model). A read no behaviour answers returns 0.
//!
//! `RegFile<B>` dereferences to its behaviour, so a test reads and sets the scenario state as
//! fields of the model (`eye.records`, `eye.zone_a = false`).
#![forbid(unsafe_code)]
use regs::{Bus, Kind, ROW_KIND, takes_write};
use std::ops::{Deref, DerefMut};

mod burst;
mod shared;
mod take;
pub mod trigger;
pub use shared::Shared;
pub use take::{Fmt, HostState, Record, Request, Take, Window};

/// One logged bus access: `'w'` / `'r'`, the row address, the value written / the value the read
/// returned.
pub type Access = (char, u8, u16);

/// The last value written to each row address (None = never written): the state the FPGA holds from
/// the MCU's writes.
pub struct Written([Option<u16>; 256]);

impl Written {
    /// The last value written to `reg`.
    pub fn get(&self, reg: u8) -> Option<u16> {
        self.0[reg as usize]
    }
    /// The last value written to `reg`, or `default` when it was never written (the row's reset
    /// value).
    pub fn or(&self, reg: u8, default: u16) -> u16 {
        self.get(reg).unwrap_or(default)
    }
}

/// The scenario's FPGA behind the register file: it sees each access after the kind check passed.
///
/// A behaviour models what a test needs and nothing more: the rows it does not answer read 0.
/// Behaviours combine as tuples `(A, B)` / `(A, B, C)`: every write goes to all of them in order, a
/// read is answered by the first that answers (`Some`). Ready-made: `Answers` (fixed read rows:
/// image ID, map_rev, ...), `Status` (STATUS bits after a number of polls), `Events` (the events
/// row, write 1 clears), `Words` (RECORD_FIFO words per pop), `Otherwise` (every other read); a
/// stateful scenario (a take / record / eye model) implements the trait itself and keeps only its
/// scenario state: `Take` (take.rs, record take + window words, `Burst` in burst.rs), fpgamap's
/// `SpanPort` (pointer + stream rows into a span store, feature `span-port-model`). A test that
/// shares the bus by reference uses `Shared` (shared.rs).
pub trait Behaviour {
    /// A write of `value` to `reg`; `written` already holds it.
    fn write(&mut self, reg: u8, value: u16, written: &Written) {
        let _ = (reg, value, written);
    }
    /// A read of `reg` (a read, FIFO or events row): `Some(value)` answers it, `None` leaves it to
    /// the next behaviour (the model: 0).
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        let _ = (reg, written);
        None
    }
}

/// No scenario: the plain recording register file (every read 0).
impl Behaviour for () {}

impl<A: Behaviour, B: Behaviour> Behaviour for (A, B) {
    fn write(&mut self, reg: u8, value: u16, written: &Written) {
        self.0.write(reg, value, written);
        self.1.write(reg, value, written);
    }
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        self.0.read(reg, written).or_else(|| self.1.read(reg, written))
    }
}

impl<A: Behaviour, B: Behaviour, C: Behaviour> Behaviour for (A, B, C) {
    fn write(&mut self, reg: u8, value: u16, written: &Written) {
        self.0.write(reg, value, written);
        self.1.write(reg, value, written);
        self.2.write(reg, value, written);
    }
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        self.0
            .read(reg, written)
            .or_else(|| self.1.read(reg, written))
            .or_else(|| self.2.read(reg, written))
    }
}

/// Fixed read rows: `(row, value)`, e.g. the image ID (0xBE) and map_rev (0x04) of the image under
/// test.
pub struct Answers(pub Vec<(u8, u16)>);

impl Answers {
    pub fn new(rows: &[(u8, u16)]) -> Self {
        Answers(rows.to_vec())
    }
    /// The row now reads `value` (a row not yet answered is added): a test changes what the FPGA
    /// reports mid-scenario (STATUS gone to STOPPED, another image ID loaded).
    pub fn answer(&mut self, reg: u8, value: u16) {
        match self.0.iter_mut().find(|r| r.0 == reg) {
            Some(r) => r.1 = value,
            None => self.0.push((reg, value)),
        }
    }
}

impl Behaviour for Answers {
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        self.0.iter().find(|r| r.0 == reg).map(|r| r.1)
    }
}

/// Every read the behaviours before it leave answers `self.0` (last in a tuple; e.g. 0xDEAD = a
/// read the scenario does not expect, so a result built on it shows).
pub struct Otherwise(pub u16);

impl Behaviour for Otherwise {
    fn read(&mut self, _reg: u8, _: &Written) -> Option<u16> {
        Some(self.0)
    }
}

/// STATUS (0x0E): the first `after` reads return 0, every later read `bits` (e.g.
/// `status::TAKE_READY` after the take's polls). `polls` counts the reads.
pub struct Status {
    pub after: u32,
    pub bits: u16,
    pub polls: u32,
}

impl Status {
    /// `bits` from the first read on.
    pub fn ready(bits: u16) -> Self {
        Status::after(0, bits)
    }
    /// `bits` from read `after + 1` on.
    pub fn after(after: u32, bits: u16) -> Self {
        Status { after, bits, polls: 0 }
    }
}

impl Behaviour for Status {
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        (reg == regs::addr::STATUS).then(|| {
            self.polls += 1;
            if self.polls > self.after { self.bits } else { 0 }
        })
    }
}

/// The events register (EVENTS 0x0F): a read returns the `pending` bits, a write of 1 clears them.
/// The test sets bits as the block would (`pending |= bit`), also between a read and the clearing
/// write.
pub struct Events {
    pub pending: u16,
}

impl Behaviour for Events {
    fn write(&mut self, reg: u8, value: u16, _: &Written) {
        if reg == regs::addr::EVENTS {
            self.pending &= !value;
        }
    }
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        (reg == regs::addr::EVENTS).then_some(self.pending)
    }
}

/// The record FIFO (RECORD_FIFO 0x5E) without a record behind it: pop `k` returns `word(k)`; `pops`
/// counts the pops.
pub struct Words<F: FnMut(usize) -> u16> {
    pub word: F,
    pub pops: usize,
}

impl<F: FnMut(usize) -> u16> Words<F> {
    pub fn new(word: F) -> Self {
        Words { word, pops: 0 }
    }
}

impl<F: FnMut(usize) -> u16> Behaviour for Words<F> {
    fn read(&mut self, reg: u8, _: &Written) -> Option<u16> {
        (reg == regs::addr::RECORD_FIFO).then(|| {
            self.pops += 1;
            (self.word)(self.pops - 1)
        })
    }
}

/// The recording register file over the scenario `B` (module doc).
pub struct RegFile<B: Behaviour = ()> {
    /// The scenario's FPGA (also reachable through `Deref`).
    pub rows: B,
    log: Vec<Access>,
    written: Written,
}

impl Default for RegFile<()> {
    fn default() -> Self {
        RegFile::with(())
    }
}

/// The row at `reg`: (name, kind); an address without a row fails.
fn row(reg: u8, access: &str) -> (&'static str, Kind) {
    ROW_KIND[reg as usize].unwrap_or_else(|| {
        panic!("fpga-model: {access} of 0x{reg:02X}: no row at this address (docs/46)")
    })
}

impl<B: Behaviour> RegFile<B> {
    pub fn with(rows: B) -> Self {
        RegFile { rows, log: Vec::new(), written: Written([None; 256]) }
    }
    /// Every access since the start / the last `clear_log`, in order.
    pub fn log(&self) -> &[Access] {
        &self.log
    }
    pub fn clear_log(&mut self) {
        self.log.clear();
    }
    /// The writes of the log: (row, value).
    pub fn writes(&self) -> Vec<(u8, u16)> {
        self.log.iter().filter(|a| a.0 == 'w').map(|a| (a.1, a.2)).collect()
    }
    /// The log without values: ('w' | 'r', row).
    pub fn ops(&self) -> Vec<(char, u8)> {
        self.log.iter().map(|a| (a.0, a.1)).collect()
    }
    /// Reads of `reg` in the log (a FIFO row: its pops).
    pub fn reads_of(&self, reg: u8) -> usize {
        self.log.iter().filter(|a| a.0 == 'r' && a.1 == reg).count()
    }
    /// Writes to `reg` in the log.
    pub fn writes_to(&self, reg: u8) -> usize {
        self.log.iter().filter(|a| a.0 == 'w' && a.1 == reg).count()
    }
    /// The last value written to each row.
    pub fn written(&self) -> &Written {
        &self.written
    }
}

impl<B: Behaviour> Deref for RegFile<B> {
    type Target = B;
    fn deref(&self) -> &B {
        &self.rows
    }
}

impl<B: Behaviour> DerefMut for RegFile<B> {
    fn deref_mut(&mut self) -> &mut B {
        &mut self.rows
    }
}

impl<B: Behaviour> Bus for RegFile<B> {
    fn write_raw(&mut self, reg: u8, value: u16) {
        let (name, kind) = row(reg, "write");
        if !takes_write(kind, reg) {
            panic!(
                "fpga-model: write 0x{value:04X} to 0x{reg:02X} {name}: a {kind:?} row takes no write"
            );
        }
        self.written.0[reg as usize] = Some(value);
        self.log.push(('w', reg, value));
        self.rows.write(reg, value, &self.written);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        let (name, kind) = row(reg, "read");
        if !kind.readable() {
            panic!(
                "fpga-model: read of 0x{reg:02X} {name}: a {kind:?} row is write-only (reads 0 on the FPGA)"
            );
        }
        let value = self.rows.read(reg, &self.written).unwrap_or(0);
        self.log.push(('r', reg, value));
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use regs::addr;

    /// A write to a read row fails, naming the row and its kind.
    #[test]
    #[should_panic(expected = "write 0x0001 to 0x0E status: a Read row takes no write")]
    fn write_to_a_read_row_fails() {
        RegFile::default().write_raw(addr::STATUS, 1);
    }

    /// A read of a strobe fails, naming the row and its kind.
    #[test]
    #[should_panic(expected = "read of 0x10 cmd_arm: a Strobe row is write-only")]
    fn read_of_a_strobe_fails() {
        RegFile::default().read_raw(addr::CMD_ARM);
    }

    #[test]
    #[should_panic(expected = "a Setting row is write-only")]
    fn read_of_a_setting_fails() {
        RegFile::default().read_raw(addr::FE_CH1);
    }

    #[test]
    #[should_panic(expected = "a Fifo row takes no write")]
    fn write_to_a_fifo_fails() {
        RegFile::default().write_raw(addr::RECORD_FIFO, 0);
    }

    #[test]
    #[should_panic(expected = "no row at this address")]
    fn access_without_a_row_fails() {
        let free = (0..=255u8).find(|&a| ROW_KIND[a as usize].is_none()).unwrap();
        RegFile::default().read_raw(free);
    }

    /// The typed methods pass the check; the reload key write reaches the image ID read row; the
    /// log keeps the values, `written` the last write per row.
    #[test]
    fn typed_access_logged() {
        let mut b = RegFile::with((
            Answers::new(&[(addr::IMAGE_ID, 0x53C3)]),
            Status::after(1, regs::status::TAKE_READY),
        ));
        b.strobe(regs::CMD_ARM);
        b.set(regs::FE_CH1, 7);
        b.write_reload(regs::RELOAD_KEY);
        b.write_reload(0);
        assert_eq!(b.read_row(regs::IMAGE_ID), 0x53C3);
        assert_eq!(b.read_row(regs::STATUS), 0);
        assert_eq!(b.read_row(regs::STATUS), regs::status::TAKE_READY);
        assert_eq!(b.pop(regs::RECORD_FIFO), 0);
        assert_eq!(
            b.log(),
            [
                ('w', addr::CMD_ARM, 0),
                ('w', addr::FE_CH1, 7),
                ('w', addr::IMAGE_ID, regs::RELOAD_KEY),
                ('w', addr::IMAGE_ID, 0),
                ('r', addr::IMAGE_ID, 0x53C3),
                ('r', addr::STATUS, 0),
                ('r', addr::STATUS, regs::status::TAKE_READY),
                ('r', addr::RECORD_FIFO, 0)
            ]
        );
        assert_eq!((b.written().get(addr::FE_CH1), b.written().get(addr::FE_CH2)), (Some(7), None));
        assert_eq!(b.1.polls, 2);
    }

    /// A mutable answer replaces or adds a row; the events row reads the pending bits and a write
    /// of 1 clears them.
    #[test]
    fn answer_changes_a_row_and_events_clear_on_write() {
        let mut b = RegFile::with((Answers::new(&[(addr::STATUS, 0)]), Events { pending: 0b1011 }));
        b.0.answer(addr::STATUS, regs::status::STOPPED);
        b.0.answer(addr::MAP_REV, 5);
        assert_eq!(
            (b.read_row(regs::STATUS), b.read_row(regs::MAP_REV)),
            (regs::status::STOPPED, 5)
        );
        assert_eq!(b.read_events(regs::EVENTS), 0b1011);
        b.1.pending |= 1 << 4;
        b.clear_events(regs::EVENTS, 0b1011);
        assert_eq!((b.1.pending, b.read_events(regs::EVENTS)), (1 << 4, 1 << 4));
        assert_eq!(b.writes(), [(addr::EVENTS, 0b1011)]);
    }

    #[test]
    fn words_count_pops() {
        let mut b = RegFile::with(Words::new(|k| 100 + k as u16));
        assert_eq!([b.pop(regs::RECORD_FIFO), b.pop(regs::RECORD_FIFO)], [100, 101]);
        assert_eq!((b.pops, b.reads_of(addr::RECORD_FIFO)), (2, 2));
    }
}
