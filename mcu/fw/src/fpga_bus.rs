//! FPGA register bus on the EXMC (../docs/10 'EXMC bus' + 'Bus configuration', both taken from the stock app):
//! region 0 (NE0), async SRAM access, 16-bit data, non-multiplexed, A16..A23 = register number,
//! register address = 0x6000_0000 + (reg << 17), halfword access only. No wait/ready line: every access completes
//! in fixed time, so a missing or unconfigured FPGA can never stall the MCU (USB/MSC never waits on the FPGA).
//!
//! Pins (stock board_gpio_init 0x080394DC: gpio_init AF push-pull 50 MHz per mask):
//!   GPIOD 0xC703 (D0-D3, D13-D15) | 0x3800 (A16-A18) | 0x30 (NOE, NWE) | 0x80 (NE0) = 0xFFB3
//!   GPIOE 0xFF80 (D4-D12) | 0x7C (A19-A23) = 0xFFFC; PE0/PE1 = keypad GPIOs, not touched.
//! Stock floats PB12..PB15 (inputs) before the EXMC pins; kept in the same order (their FPGA role: HYPOTHESIS, ../docs/10).
//! Stock then polls register 0x49 until it reads 1 ('design up' flag, ../docs/10) - here a single read on request.
//!
//! Timing (docs/41 §2, GD32F30x user manual Rev 2.9 §21.3): extended mode A, set once at boot. The stock app uses mode 1
//! (SNCTL0 0x1091), where a read lowers NOE together with the address. In mode A the address leads NOE, and NOE is high
//! for at least the address setup time between two reads; the FPGA needs both (it filters the strobes). A read takes
//! as many HCLK as in the stock timing (address setup + data phase = 15), a write has the stock strobe. No faster write
//! setting is adopted (full-sweep DSET 10 26755 us vs DSET 6 26736 us = 0.07 %). The console `DSET <d>` measurement
//! (another write timing, SNWTCFG0) is console_cmd/dset.rs: a guard that holds the exclusive bus and restores
//! SNWTCFG0_WRITE on drop. `write_timing()` reads (SNCTL0, SNWTCFG0) back (`FPGA?`).

use crate::ports::{PortB, PortD, PortE};
use gd32f3::gd32f303 as pac;

const EXMC_REGION0: u32 = 0x6000_0000;
const GPIOD_EXMC_PINS: u32 = 0xFFB3;
const GPIOE_EXMC_PINS: u32 = 0xFFFC;
/// GPIO CTL nibble: MD = 0b11 (output 50 MHz), CTL = 0b10 (AF push-pull).
const CFG_AF_PP_50MHZ: u32 = 0b1011;
/// SNCTL0: NRBKEN (bit 0), NRW = 16 bit (bits 5:4 = 01), bit 7 = reserved reset-1, WREN (bit 12); SRAM, no mux,
/// no async wait / burst (stock exmc_norsram_init, ../docs/10 'Bus configuration'), and EXMODEN (bit 14): writes take
/// SNWTCFG0, the ASYNCMOD fields apply.
const SNCTL0_SRAM16_EXT: u32 = 0x0000_5091;
/// SNTCFG0, reads (fields hold n-1): ASET 3 HCLK, AHLD unused, DSET 12, BUSLAT 2, ASYNCMOD A. At HCLK 120 MHz: address
/// 25 ns before NOE falls, data taken 100 ns after it falls, NOE low 2 HCLK longer; 17 HCLK = 142 ns + the bus latency.
const SNTCFG0_READ: u32 = 0x0001_0B12;
/// SNWTCFG0, writes: WASET 5 HCLK, WAHLD unused, WDSET 10, WBUSLAT 1, WASYNCMOD A: address 41.7 ns before NWE falls, NWE low
/// 9 HCLK = 75 ns, NE0 low 1 HCLK longer; 15 HCLK = 125 ns + the bus latency.
pub(crate) const SNWTCFG0_WRITE: u32 = 0x0000_0914;

pub struct FpgaBus {
    exmc: pac::EXMC,
}

impl FpgaBus {
    pub fn new(exmc: pac::EXMC, rcu: &pac::RCU, gpiob: &PortB, gpiod: &PortD, gpioe: &PortE) -> Self {
        rcu.apb2en.modify(|_, w| w.pben().set_bit().pden().set_bit().peen().set_bit());
        rcu.ahben.modify(|_, w| w.exmcen().set_bit());
        crate::spi1_flash::release_pins(gpiob); // PB12..PB15 floating inputs first (stock order)
        gpiod.set_pins_config(GPIOD_EXMC_PINS, CFG_AF_PP_50MHZ);
        gpioe.set_pins_config(GPIOE_EXMC_PINS, CFG_AF_PP_50MHZ);
        // Timing first, then the control word that enables the region.
        exmc.sntcfg0.write(|w| unsafe { w.bits(SNTCFG0_READ) });
        exmc.snwtcfg0.write(|w| unsafe { w.bits(SNWTCFG0_WRITE) });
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

/// The one bus trait (`fpgamap::Bus`, also what `fpgamap::glass::display` and the host mocks implement): `&mut self`, so one owner
/// (`Hw::fpga`) lends the bus to one user at a time; there is no Copy handle. Halfword access, fixed EXMC timing, never blocks.
impl fpgamap::Bus for FpgaBus {
    #[inline(always)]
    fn write_raw(&mut self, reg: u8, value: u16) {
        // Safety: region 0 is enabled in `new`; the address is inside the 16 MB NE0 window (reg < 256).
        unsafe { core::ptr::write_volatile(Self::address(reg), value) }
    }

    #[inline(always)]
    fn read_raw(&mut self, reg: u8) -> u16 {
        // Safety: as `write`.
        unsafe { core::ptr::read_volatile(Self::address(reg)) }
    }
}
