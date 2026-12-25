//! The two NOR chips of the host tests (feature `test-support`), on the byte transfer of `nor`:
//! the drivers run unchanged down to the bytes on the wire. A chip answers the commands of `nor`
//! like the JEDEC parts: an erase or a program needs the write enable before it, starts when CS
//! rises and ends at once; a program only clears bits and wraps inside its page. Each test thread
//! has its own chips.

use crate::nor::{PAGE_BYTES, Spi};
use gd32f3::gd32f303 as pac;
use std::{cell::RefCell, vec::Vec};

/// Which chip a driver talks to; what `nor::Nor` holds in place of the SPI block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostSpi {
    /// SPI0: the user drive.
    Drive,
    /// SPI1: the FPGA configuration flash.
    Configuration,
}

impl Spi for pac::SPI0 {
    fn wire(&self) -> &HostSpi {
        &HostSpi::Drive
    }
}
impl Spi for pac::SPI1 {
    fn wire(&self) -> &HostSpi {
        &HostSpi::Configuration
    }
}

/// Erases and programs a chip has run since its cells were loaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wear {
    pub erases: u32,
    pub programs: u32,
}

struct Chip {
    cells: Vec<u8>,
    id: u32,
    /// The bytes since CS fell; of a read only the first four.
    sent: Vec<u8>,
    read_at: usize,
    write_enabled: bool,
    wear: Wear,
    /// Bytes until the SPI flags stop coming (`HostSpi::stall_after`).
    bytes_left: Option<usize>,
    /// A program changes no cell (`HostSpi::wear_out`).
    worn_out: bool,
}

impl Chip {
    const fn new(id: u32) -> Self {
        Chip {
            cells: Vec::new(),
            id,
            sent: Vec::new(),
            read_at: 0,
            write_enabled: false,
            wear: Wear { erases: 0, programs: 0 },
            bytes_left: None,
            worn_out: false,
        }
    }

    fn address(&self) -> usize {
        self.sent[1..4].iter().fold(0, |at, &byte| at << 8 | usize::from(byte))
    }

    /// None: the SPI block is stuck, the byte does not move.
    fn transfer(&mut self, byte: u8) -> Option<u8> {
        if let Some(left) = &mut self.bytes_left {
            *left = left.checked_sub(1)?;
        }
        Some(self.exchange(byte))
    }

    fn exchange(&mut self, byte: u8) -> u8 {
        let at = self.sent.len();
        if at == 4 && self.sent[0] == 0x03 {
            self.read_at += 1;
            return self.cells[self.read_at - 1];
        }
        self.sent.push(byte);
        match (self.sent[0], at) {
            (0x9F, 1..=3) => (self.id >> (8 * (3 - at))) as u8,
            (0x05, 1) => u8::from(self.write_enabled) << 1,
            (0x03, 3) => {
                self.read_at = self.address();
                0xFF
            }
            _ => 0xFF,
        }
    }

    /// CS rises: a write command starts, and is done.
    fn end(&mut self) {
        if self.bytes_left == Some(0) {
            self.sent.clear();
            return; // cut inside the command: the chip starts nothing
        }
        match self.sent.first() {
            Some(0x06) => self.write_enabled = true,
            Some(0x20) => self.erase(4096),
            Some(0xD8) => self.erase(65536),
            Some(0x02) => self.program(),
            Some(0x9F | 0x05 | 0x03) | None => {}
            Some(other) => panic!("the chip double knows no command {other:#04x}"),
        }
        self.sent.clear();
    }

    fn erase(&mut self, block: usize) {
        assert!(core::mem::take(&mut self.write_enabled), "erase without write enable");
        let start = self.address() / block * block;
        self.cells[start..start + block].fill(0xFF);
        self.wear.erases += 1;
    }

    fn program(&mut self) {
        assert!(core::mem::take(&mut self.write_enabled), "program without write enable");
        let at = self.address();
        let page = at / PAGE_BYTES * PAGE_BYTES;
        if !self.worn_out {
            for (index, &byte) in self.sent[4..].iter().enumerate() {
                self.cells[page + (at + index) % PAGE_BYTES] &= byte;
            }
        }
        self.wear.programs += 1;
    }
}

std::thread_local! {
    static DRIVE: RefCell<Chip> =
        const { RefCell::new(Chip::new(crate::drive_flash::JEDEC_GD25Q64)) };
    static CONFIGURATION: RefCell<Chip> = const { RefCell::new(Chip::new(0x00EF_4016)) };
}

impl HostSpi {
    fn with<R>(self, f: impl FnOnce(&mut Chip) -> R) -> R {
        match self {
            HostSpi::Drive => DRIVE.with_borrow_mut(f),
            HostSpi::Configuration => CONFIGURATION.with_borrow_mut(f),
        }
    }

    /// New cells that take programs, the wear starts at 0.
    pub fn load(self, cells: Vec<u8>) {
        self.with(|chip| (chip.cells, chip.wear, chip.worn_out) = (cells, Wear::default(), false));
    }

    pub fn cells(self) -> Vec<u8> {
        self.with(|chip| chip.cells.clone())
    }

    pub fn wear(self) -> Wear {
        self.with(|chip| chip.wear)
    }

    /// The SPI flags stop coming after `bytes` more bytes; None: they always come.
    pub fn stall_after(self, bytes: Option<usize>) {
        self.with(|chip| chip.bytes_left = bytes);
    }

    /// From now on every program fails: it changes no cell, the read-back differs.
    pub fn wear_out(self) {
        self.with(|chip| chip.worn_out = true);
    }

    pub(crate) fn exchange(self, byte: u8) -> Option<u8> {
        self.with(|chip| chip.transfer(byte))
    }

    pub(crate) fn end(self) {
        self.with(Chip::end);
    }
}
