//! The flash and chip hardware behind the RAM loader's write engine on the GD32F303, as one `Chips`
//! struct for the engine's `Memories`, `Environment` and `Crc32Stream` traits: the internal flash
//! (read, page erase and word program through the FMC, and the CRC unit), the user drive on SPI0,
//! the FPGA configuration flash on SPI1, the battery ADC and the layout check.
//!
//! `crate::fmc` holds the register steps of the flash controller; this file is its only user, and
//! every internal erase and program here first guards the address:
//! `layout::loader_app_writable` for the engine's, `bootwrite::loader_boot_writable` for
//! `swap`'s.

use crate::adc::BatteryAdc;
use crate::clock::{CYCLES_PER_MS, Clock};
use crate::fmc::{BUSY_TIMEOUT_MS, Fmc};
use crate::spi::{FpgaBus, SpiBus};
use gd32f3::gd32f303 as pac;
use ramloader::bootwrite::{BOOT_BUFFER, BOOTLOADER_MAX, loader_boot_writable};
use ramloader::crc::{Crc, CrcUnit};
use ramloader::engine::{BootParts, Crc32Stream, Environment, Memories};
use ramloader::flash::{BootFlash, FlashFault};
use ramloader::formats;
use ramloader::layout::{self, Space};
use ramloader::spi_flash::{Drive, FpgaFlash};

/// Chip identifier reported in HELLO: the DBGMCU IDCODE register.
const DBGMCU_IDCODE: *const u32 = 0xE004_2000 as *const u32;

/// `BUSY_TIMEOUT_MS` in cycles of the core clock. On the 8 MHz of a failed crystal it is 15 s,
/// still inside the 19 s of the watchdog.
const BUSY_TIMEOUT_CYCLES: u32 = BUSY_TIMEOUT_MS * CYCLES_PER_MS;

/// The RAM for a whole new bootloader.
type BootBuffer = [u8; BOOTLOADER_MAX as usize];

/// The internal flash and the GD32 CRC unit: a `BootFlash` and `CrcUnit` so the loader's
/// `formats::is_ours`, `crc::Crc` and `swap` run over it (its erase and program
/// reach the bootloader only), plus the page erase and word program of the app region the engine
/// drives through `Memories`.
pub struct Internal {
    fmc: Fmc,
    crc: pac::CRC,
    clock: Clock,
}

impl Internal {
    pub fn new(fmc: pac::FMC, crc: pac::CRC, rcu: &pac::RCU, clock: Clock) -> Self {
        rcu.ahben.modify(|_, w| w.crcen().set_bit());
        // Reset the CRC unit: its CTL reset bit clears the data register to all ones, the state a
        // fresh CRC pass expects (there is no RCU reset line for it).
        crc.ctl.write(|w| w.rst().set_bit());
        Internal { fmc: Fmc::new(fmc), crc, clock }
    }

    /// Wait for the FMC operation, kicking the watchdog on every poll, then lock again and report
    /// the result. A page erase can take up to ~800 ms while the watchdog needs a kick within
    /// ~100 ms, so unlike the bootloader's `finish` this one kicks in the busy loop.
    fn finish(&mut self) -> Result<(), FlashFault> {
        let start = self.clock.now_cycles();
        let mut status = self.fmc.status();
        while status.busy() && self.clock.now_cycles().wrapping_sub(start) < BUSY_TIMEOUT_CYCLES {
            self.clock.kick();
            status = self.fmc.status();
        }
        self.fmc.close();
        if status.busy() || status.failed() {
            return Err(FlashFault);
        }
        Ok(())
    }

    fn erase_page(&mut self, address: u32) -> Result<(), FlashFault> {
        if !layout::loader_app_writable(address) {
            return Err(FlashFault);
        }
        self.clock.kick();
        self.fmc.open();
        self.fmc.start_erase(address);
        self.finish()
    }

    fn program_word(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if !layout::loader_app_writable(address) {
            return Err(FlashFault);
        }
        self.fmc.open();
        // SAFETY: a word start inside the app range, checked by `loader_app_writable` above.
        unsafe { self.fmc.program(address, word) };
        self.finish()
    }

    /// Copy `buf.len()` bytes from the flash at `address` (whole words; the engine reads internal
    /// ranges word-rounded).
    fn read_words(&self, address: u32, buf: &mut [u8]) {
        for (index, chunk) in buf.chunks_mut(4).enumerate() {
            let word = self.word(address + index as u32 * 4).to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }
}

impl BootFlash for Internal {
    fn word(&self, address: u32) -> u32 {
        // SAFETY: a `readable` address by the trait's contract; the engine's area map allows only
        // mapped flash and the option/info block, all aligned.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }

    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        if !loader_boot_writable(page) {
            return Err(FlashFault);
        }
        self.clock.kick();
        self.fmc.open();
        self.fmc.start_erase(page);
        self.finish()
    }

    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if !loader_boot_writable(address) {
            return Err(FlashFault);
        }
        self.fmc.open();
        // SAFETY: a word start inside the bootloader's pages, checked by `loader_boot_writable`
        // above.
        unsafe { self.fmc.program(address, word) };
        self.finish()
    }

    fn kick(&mut self) {
        self.clock.kick();
    }
}

impl CrcUnit for Internal {
    fn crc_reset(&mut self) {
        self.crc.ctl.write(|w| w.rst().set_bit());
    }

    fn crc_word(&mut self, word: u32) {
        // SAFETY: any word is valid input to the CRC data register.
        self.crc.data.write(|w| unsafe { w.bits(word) });
    }

    fn crc_state(&self) -> u32 {
        self.crc.data.read().bits()
    }
}

/// Every memory and sensor the engine reaches, behind the three engine traits. The drive and the
/// ADC are `Option`: a missing chip answers `FlashFault` or no battery reading, never a panic.
pub struct Chips<'a> {
    internal: Internal,
    crc_run: Option<Crc>,
    drive: Option<Drive<SpiBus>>,
    fpga: FpgaFlash<SpiBus, FpgaBus>,
    adc: Option<BatteryAdc>,
    clock: Clock,
    boot_buffer: &'a mut BootBuffer,
}

impl<'a> Chips<'a> {
    /// Called once: it takes the RAM of `BOOT_BUFFER`.
    pub fn new(
        internal: Internal,
        drive: Option<Drive<SpiBus>>,
        fpga: FpgaFlash<SpiBus, FpgaBus>,
        adc: Option<BatteryAdc>,
        clock: Clock,
    ) -> Chips<'a> {
        Chips {
            internal,
            crc_run: None,
            drive,
            fpga,
            adc,
            clock,
            // SAFETY: RAM between the loader's image and its working memory (compile-time assert
            // beside `BOOT_BUFFER`), so no section of the loader lies in it. `internal` holds the
            // one FMC peripheral, so this runs once and the borrow is the only one. Any byte is a
            // valid `u8`, and only what a BOOT stream stored is used.
            boot_buffer: unsafe { &mut *(BOOT_BUFFER.start as *mut BootBuffer) },
        }
    }
}

impl Memories for Chips<'_> {
    fn read(&mut self, space: Space, addr: u32, buf: &mut [u8]) -> Result<(), FlashFault> {
        match space {
            Space::Internal => {
                self.internal.read_words(addr, buf);
                Ok(())
            }
            Space::Spi0 => self.drive.as_mut().ok_or(FlashFault)?.read(addr, buf),
            // The FPGA read fills 0xFF on a bus fault and never errs.
            Space::Spi1 => {
                self.fpga.read(addr, buf);
                Ok(())
            }
        }
    }

    fn erase(&mut self, space: Space, addr: u32, _unit: u32) -> Result<(), FlashFault> {
        match space {
            // The address guard is inside `erase_page`.
            Space::Internal => self.internal.erase_page(addr),
            Space::Spi0 => self.drive.as_mut().ok_or(FlashFault)?.erase_sector(addr),
            Space::Spi1 => self.fpga.erase_block(addr),
        }
    }

    fn program(&mut self, space: Space, addr: u32, data: &[u8]) -> Result<(), FlashFault> {
        match space {
            Space::Internal => {
                // The engine programs the internal flash one word at a time.
                if data.len() != 4 {
                    return Err(FlashFault);
                }
                let word = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
                self.internal.program_word(addr, word)
            }
            Space::Spi0 => self.drive.as_mut().ok_or(FlashFault)?.program_page(addr, data),
            Space::Spi1 => self.fpga.program_page(addr, data),
        }
    }
}

impl BootParts for Chips<'_> {
    fn boot_parts(&mut self) -> (&mut (impl BootFlash + CrcUnit), &mut BootBuffer) {
        (&mut self.internal, self.boot_buffer)
    }
}

impl Environment for Chips<'_> {
    fn battery_reading_mv(&mut self) -> Option<u32> {
        // A failed reading counts as no reading (too low); `battery` owns the floor.
        self.adc.as_ref().and_then(BatteryAdc::reading_mv)
    }

    fn kick(&mut self) {
        self.clock.kick();
    }

    fn spi1_quiet(&mut self) -> bool {
        self.fpga.is_bus_quiet()
    }

    fn chip_id(&mut self) -> u32 {
        // SAFETY: the DBGMCU IDCODE register is always readable.
        unsafe { DBGMCU_IDCODE.read_volatile() }
    }

    #[inline(never)] // its bus code would enlarge the stack frame of every request
    fn jedec(&mut self, space: Space) -> [u8; 3] {
        match space {
            Space::Internal => [0; 3],
            Space::Spi0 => self.drive.as_ref().map_or([0; 3], Drive::id),
            Space::Spi1 => self.fpga.read_id(),
        }
    }

    fn is_ours(&mut self) -> bool {
        formats::is_ours(&self.internal)
    }
}

impl Crc32Stream for Chips<'_> {
    fn crc_begin(&mut self) {
        self.crc_run = Some(Crc::start(&mut self.internal));
    }

    fn crc_feed(&mut self, bytes: &[u8]) {
        if let Some(crc) = self.crc_run.as_mut() {
            crc.feed(&mut self.internal, bytes);
        }
    }

    fn crc_running(&self) -> u32 {
        // The running value `crc::Crc::so_far` reports: the data register, bit-reversed.
        !self.internal.crc_state().reverse_bits()
    }

    fn crc_end(&mut self) -> u32 {
        match self.crc_run.take() {
            Some(crc) => crc.finish(&mut self.internal),
            None => !self.internal.crc_state().reverse_bits(),
        }
    }
}
