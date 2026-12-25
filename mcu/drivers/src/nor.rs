//! The one SPI NOR command core of both flash drivers (code audit): drive_flash (SPI0, user drive)
//! and config_flash (SPI1, FPGA configuration flash). Both chips share the JEDEC command set used
//! here: 0x9F read ID, 0x03 read, 0x05 read status (WIP = bit 0, WEL = bit 1), 0x06 write enable,
//! 0x02 page program (256 B); the erase command (0x20 4 KB sector / 0xD8 64 KiB block) is the
//! caller's. Mode 0, 8 bit, polled; CS is a GPIO driven through the `cs` closure. The drivers keep
//! their own rules (IDs, address ranges, bus gate, pin borrow, busy timeout, error enum).

use crate::clock::Clock;
use core::cell::Cell;
#[cfg(not(feature = "test-support"))]
use gd32f3::gd32f303 as pac;

const CMD_READ_ID: u8 = 0x9F;
const CMD_READ: u8 = 0x03;
const CMD_READ_STATUS: u8 = 0x05;
const CMD_WRITE_ENABLE: u8 = 0x06;
const CMD_PAGE_PROGRAM: u8 = 0x02;
/// Page program size of both chips (the program must not cross a page end).
pub const PAGE_BYTES: usize = 256;
const STATUS_WIP: u8 = 1 << 0;
const STATUS_WEL: u8 = 1 << 1;
/// CS high >= 100 ns between commands (tSHSL class): 16 cycles = 133 ns at 120 MHz.
#[cfg(not(feature = "test-support"))]
const CS_HIGH_CYCLES: u32 = 16;
/// Reads of an SPI flag before the block counts as stuck: at 3 cycles or more each at least 30000
/// cycles, against 128 for a byte at the slower of the two clocks (SPI1, 7.5 MHz).
#[cfg(not(feature = "test-support"))]
const FLAG_POLLS: u32 = 10_000;

/// The two core failures; each driver maps them into its own error enum (`From`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NorError {
    /// Write enable latch not set after 0x06.
    WriteEnable,
    /// WIP still set after `Nor::timeout` cycles, or an SPI flag that never came (a stuck chip or
    /// SPI block must not hang the firmware).
    Timeout,
}

/// What a write needs (`Nor::change`): a program takes bits from 1 to 0, only an erase sets them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The flash holds the data already.
    None,
    Program,
    Erase,
}

/// What carries the bytes: the SPI block.
#[cfg(not(feature = "test-support"))]
pub type Wire = pac::spi0::RegisterBlock;
/// What carries the bytes in the host tests: a chip in RAM.
#[cfg(feature = "test-support")]
pub type Wire = crate::nor_host::HostSpi;

/// The byte transfer of an SPI peripheral.
pub trait Spi {
    fn wire(&self) -> &Wire;
}
#[cfg(not(feature = "test-support"))]
impl<T: core::ops::Deref<Target = Wire>> Spi for T {
    #[inline(always)]
    fn wire(&self) -> &Wire {
        self
    }
}

/// One driver's view of its chip: the SPI block (SPI0 and SPI1 share `spi0::RegisterBlock`), the
/// busy limit and the CS pin (`cs(true)` = high = deselected).
pub struct Nor<'a, C: Fn(bool)> {
    spi: &'a Wire,
    clock: Clock,
    /// Busy-wait limit in CPU cycles (per driver: erase maxima differ).
    timeout: u32,
    cs: C,
    /// An SPI flag did not come: the rest of the command moves no byte and `deselect` reports it.
    stuck: Cell<bool>,
}

/// Waits until the last byte has left the shift register. False: it did not in `FLAG_POLLS`.
#[cfg(not(feature = "test-support"))]
#[inline]
pub fn sent(spi: &Wire) -> bool {
    (0..FLAG_POLLS).any(|_| spi.stat.read().trans().bit_is_clear())
}

/// One byte out, one in; None: an SPI flag did not come.
#[cfg(not(feature = "test-support"))]
#[inline]
fn exchange(spi: &Wire, byte: u8) -> Option<u8> {
    if !(0..FLAG_POLLS).any(|_| spi.stat.read().tbe().bit_is_set()) {
        return None;
    }
    // SAFETY: a byte widened to u16 fits the SPI data register (16-bit SPI_DATA field).
    spi.data.write(|w| unsafe { w.spi_data().bits(u16::from(byte)) });
    if !(0..FLAG_POLLS).any(|_| spi.stat.read().rbne().bit_is_set()) {
        return None;
    }
    Some(spi.data.read().spi_data().bits() as u8)
}
#[cfg(feature = "test-support")]
fn exchange(spi: &Wire, byte: u8) -> Option<u8> {
    spi.exchange(byte)
}

/// `exchange`, or 0xFF, the level of an idle bus, once the block is `stuck`. One copy for all
/// commands of both chips.
#[inline(never)]
fn transfer(spi: &Wire, stuck: &Cell<bool>, byte: u8) -> u8 {
    if !stuck.get() {
        if let Some(answer) = exchange(spi, byte) {
            return answer;
        }
        stuck.set(true);
    }
    0xFF
}

impl<'a, C: Fn(bool)> Nor<'a, C> {
    #[inline]
    pub fn new(spi: &'a Wire, clock: Clock, timeout: u32, cs: C) -> Self {
        Nor { spi, clock, timeout, cs, stuck: Cell::new(false) }
    }

    #[inline]
    pub fn read_id(&self) -> Result<u32, NorError> {
        self.select();
        self.transfer(CMD_READ_ID);
        let id = (0..3).fold(0u32, |v, _| (v << 8) | u32::from(self.transfer(0)));
        self.deselect()?;
        Ok(id)
    }

    #[inline]
    pub fn read(&self, address: u32, buf: &mut [u8]) -> Result<(), NorError> {
        self.select();
        self.command_with_address(CMD_READ, address);
        for byte in buf.iter_mut() {
            *byte = self.transfer(0);
        }
        self.deselect()
    }

    /// True when the flash at `address` holds `data`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    pub fn equals(&self, address: u32, data: &[u8]) -> Result<bool, NorError> {
        self.select();
        self.command_with_address(CMD_READ, address);
        let mut same = true;
        for &byte in data {
            // Clock every byte out even after a mismatch: the read command ends only at CS high.
            same &= self.transfer(0) == byte;
        }
        self.deselect()?;
        Ok(same)
    }

    /// The least work that brings the flash at `address` to `data`.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    pub fn change(&self, address: u32, data: &[u8]) -> Result<Change, NorError> {
        self.select();
        self.command_with_address(CMD_READ, address);
        // Bits that differ, and of them the bits that would have to go from 0 to 1.
        let (mut differ, mut set) = (0, 0);
        for &byte in data {
            let held = self.transfer(0);
            differ |= held ^ byte;
            set |= !held & byte;
        }
        self.deselect()?;
        Ok(match (differ, set) {
            (0, _) => Change::None,
            (_, 0) => Change::Program,
            _ => Change::Erase,
        })
    }

    /// Write enable, `command` (the driver's erase opcode) at `address`, wait until the chip is
    /// idle.
    #[inline]
    pub fn erase(&self, command: u8, address: u32, kick: &mut dyn FnMut()) -> Result<(), NorError> {
        self.write_enable()?;
        self.select();
        self.command_with_address(command, address);
        self.deselect()?;
        self.wait_idle(kick)
    }

    /// Write enable, page program `data` at `address` (inside one erased page: the data must end
    /// within the page of `address`, else the chip wraps inside it), wait until the chip is idle.
    #[inline]
    pub fn program(
        &self,
        address: u32,
        data: &[u8],
        kick: &mut dyn FnMut(),
    ) -> Result<(), NorError> {
        debug_assert!(data.len() <= PAGE_BYTES - address as usize % PAGE_BYTES);
        self.write_enable()?;
        self.select();
        self.command_with_address(CMD_PAGE_PROGRAM, address);
        for &byte in data {
            self.transfer(byte);
        }
        self.deselect()?;
        self.wait_idle(kick)
    }

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    fn write_enable(&self) -> Result<(), NorError> {
        self.select();
        self.transfer(CMD_WRITE_ENABLE);
        self.deselect()?;
        if self.status()? & STATUS_WEL == 0 {
            return Err(NorError::WriteEnable);
        }
        Ok(())
    }

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    fn status(&self) -> Result<u8, NorError> {
        self.select();
        self.transfer(CMD_READ_STATUS);
        let status = self.transfer(0);
        self.deselect()?;
        Ok(status)
    }

    /// Poll WIP; the watchdog is kicked on every poll.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    fn wait_idle(&self, kick: &mut dyn FnMut()) -> Result<(), NorError> {
        let start = self.clock.now_cycles();
        while self.status()? & STATUS_WIP != 0 {
            kick();
            if self.clock.now_cycles().wrapping_sub(start) > self.timeout {
                return Err(NorError::Timeout);
            }
        }
        Ok(())
    }

    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline]
    fn command_with_address(&self, command: u8, address: u32) {
        self.transfer(command);
        self.transfer((address >> 16) as u8);
        self.transfer((address >> 8) as u8);
        self.transfer(address as u8);
    }

    #[inline]
    fn select(&self) {
        (self.cs)(false);
    }

    /// CS high after the last byte. Every command ends here, so its error is the command's.
    #[inline]
    fn deselect(&self) -> Result<(), NorError> {
        let sent = self.finish();
        (self.cs)(true);
        #[cfg(not(feature = "test-support"))]
        cortex_m::asm::delay(CS_HIGH_CYCLES);
        if sent && !self.stuck.get() { Ok(()) } else { Err(NorError::Timeout) }
    }

    #[inline]
    fn transfer(&self, byte: u8) -> u8 {
        transfer(self.spi, &self.stuck, byte)
    }

    #[cfg(not(feature = "test-support"))]
    #[inline]
    fn finish(&self) -> bool {
        sent(self.spi)
    }

    #[cfg(feature = "test-support")]
    fn finish(&self) -> bool {
        self.spi.end();
        true
    }
}
