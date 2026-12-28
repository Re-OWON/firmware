//! FPGA register bus on the EXMC: region 0 (NE0), async SRAM, 16-bit data, non-multiplexed,
//! A16..A23 = register number, address = 0x6000_0000 + (reg << 17), halfword access only. No
//! wait/ready line: every access completes in fixed time, so a missing FPGA never stalls the MCU.
//! Pins: AF push-pull 50 MHz; PE0/PE1 (keypad) untouched. PB12..PB15 float before the EXMC pins;
//! HYPOTHESIS: the order matters to the FPGA; swapping it would show. Register 0x49 = 1: design up.
//! Timing (GD32F30x manual Rev 2.9 §21.3): extended mode A; the address leads NOE, and NOE stays
//! high for the address setup time between reads (the FPGA filters the strobes and needs both); a
//! read takes 17 HCLK and a write 15 HCLK (see `SNTCFG0_READ`, `SNWTCFG0_WRITE`).

use crate::gpio::PinMode;
use crate::ports::{PortD, PortE};
use gd32f3::gd32f303 as pac;

const EXMC_REGION0: u32 = 0x6000_0000;
/// GPIOD pins in AF push-pull: D0 to D3, D13 to D15, A16 to A18, NOE, NWE, NE0.
const GPIOD_EXMC_PINS: u32 = 0xFFB3;
/// GPIOE pins in AF push-pull: D4 to D12, A19 to A23.
const GPIOE_EXMC_PINS: u32 = 0xFFFC;
/// SNCTL0: NRBKEN (bit 0), NRW = 16 bit (bits 5:4 = 01), bit 7 = reserved reset-1, WREN (bit 12);
/// SRAM, no mux, no async wait / burst, and EXMODEN (bit 14): writes take SNWTCFG0, the ASYNCMOD
/// fields apply.
const SNCTL0_SRAM16_EXT: u32 = 0x0000_5091;
/// SNTCFG0, reads (fields hold n-1): ASET 3 HCLK, AHLD unused, DSET 12, BUSLAT 2, ASYNCMOD A. At
/// HCLK 120 MHz: address 25 ns before NOE falls, data taken 100 ns after it falls, NOE low 2 HCLK
/// longer; 17 HCLK = 142 ns + the bus latency.
const SNTCFG0_READ: u32 = 0x0001_0B12;
/// SNWTCFG0, writes: WASET 5 HCLK, WAHLD unused, WDSET 10, WBUSLAT 1, WASYNCMOD A: address 41.7 ns
/// before NWE falls, NWE low 9 HCLK = 75 ns, NE0 low 1 HCLK longer; 15 HCLK = 125 ns + the bus
/// latency.
pub(crate) const SNWTCFG0_WRITE: u32 = 0x0000_0914;

pub struct FpgaBus {
    exmc: pac::EXMC,
}

impl FpgaBus {
    /// `release_flash_pins` runs once the GPIOB clock is on and before the EXMC pins are
    /// configured: PB12..PB15 (the SPI1 flash bus) must float, the FPGA drives them.
    pub fn new(
        exmc: pac::EXMC,
        rcu: &pac::RCU,
        gpiod: &PortD,
        gpioe: &PortE,
        release_flash_pins: impl FnOnce(),
    ) -> Self {
        rcu.apb2en.modify(|_, w| w.pben().set_bit().pden().set_bit().peen().set_bit());
        rcu.ahben.modify(|_, w| w.exmcen().set_bit());
        release_flash_pins();
        gpiod.set_modes(GPIOD_EXMC_PINS, PinMode::AlternatePushPull50MHz);
        gpioe.set_modes(GPIOE_EXMC_PINS, PinMode::AlternatePushPull50MHz);
        // Timing first, then the control word that enables the region.
        // SAFETY: SNTCFG0_READ is the complete SNTCFG0 word of the bus timing (constant of this
        // file); `new` takes the EXMC by value.
        exmc.sntcfg0.write(|w| unsafe { w.bits(SNTCFG0_READ) });
        // SAFETY: SNWTCFG0_WRITE is the complete SNWTCFG0 word of the write timing (constant of
        // this file).
        exmc.snwtcfg0.write(|w| unsafe { w.bits(SNWTCFG0_WRITE) });
        // SAFETY: SNCTL0_SRAM16_EXT is the complete SNCTL0 word of the 16-bit SRAM region (constant
        // of this file), written last.
        exmc.snctl0.write(|w| unsafe { w.bits(SNCTL0_SRAM16_EXT) });
        FpgaBus { exmc }
    }

    /// (SNCTL0, SNWTCFG0) as set now: the console `FPGA?` read-back of the write timing.
    pub fn write_timing(&self) -> (u32, u32) {
        (self.exmc.snctl0.read().bits(), self.exmc.snwtcfg0.read().bits())
    }

    /// EXMC address of a register (this module's bus access and the DMA bursts in dma.rs only).
    pub(super) fn address(reg: u8) -> *mut u16 {
        (EXMC_REGION0 + (u32::from(reg) << 17)) as *mut u16
    }
}

/// The one bus trait (`fpgamap::Bus`, also what `fpgamap::glass::display` and the host mocks
/// implement): `&mut self`, so one owner (`Hw::fpga`) lends the bus to one user at a time; there is
/// no Copy handle. Halfword access, fixed EXMC timing, never blocks.
impl fpgamap::Bus for FpgaBus {
    #[inline(always)]
    fn write_raw(&mut self, reg: u8, value: u16) {
        // SAFETY: region 0 is enabled in `new`; the address is inside the 64 MB region 0 (reg <
        // 256).
        unsafe { core::ptr::write_volatile(Self::address(reg), value) }
    }

    #[inline(always)]
    fn read_raw(&mut self, reg: u8) -> u16 {
        // SAFETY: as `write`.
        unsafe { core::ptr::read_volatile(Self::address(reg)) }
    }
}
