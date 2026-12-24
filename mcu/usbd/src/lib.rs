// Derived from stm32-usbd 0.8.0 (https://github.com/stm32-rs/stm32-usbd), MIT License:
//
// Copyright (c) 2018 Matti Virkkunen
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! `usb-device` bus driver for the GD32F303 USBD (the STM32F103 USBFS register block; packet RAM 512 B, one 16-bit
//! half-word per 32-bit word = stm32-usbd `MemoryAccess::Word16x1`; 8 endpoint registers). Derived from stm32-usbd
//! 0.8.0, kept as our own crate.
//!
//! Register and packet-RAM access goes through the [`Hardware`] trait: [`Mmio`] on the chip, a hardware model in the
//! host tests (`tests/`). [`Peripheral`] is the one static object per USBD block, shared by the interrupt entry and
//! the [`UsbBus`] (`usb-device` side).

#![no_std]

mod bus;
pub mod registers;
mod toggle;

// Single core: the latches are shared between the interrupt entry and main-loop code; atomic read-modify-writes
// (ldrex/strex) keep each update whole, exception entry/exit orders the interrupt entry against the main loop, and the
// main-loop accesses that must not interleave with it run in critical sections (compiler + PRIMASK barriers).
// Relaxed is enough; SeqCst only added barriers (28 dmb in the interrupt entry).
use core::sync::atomic::Ordering::Relaxed;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32};

use registers::*;

pub use bus::UsbBus;
pub use toggle::ToggleReset;

/// Register and packet-RAM access of one USBD block.
pub trait Hardware: Sync {
    /// Low 16 bits of the register at byte offset `offset` (see [`registers`]).
    fn read_register(&self, offset: usize) -> u16;
    fn write_register(&self, offset: usize, value: u16);
    /// Packet RAM half-word at USB-local byte address `address` (even, 0..512; the BTABLE address space).
    fn read_packet_ram(&self, address: usize) -> u16;
    fn write_packet_ram(&self, address: usize, value: u16);
    /// Chip specific: USBD clock on (prescaler first) and the block reset pulsed.
    fn enable_clock(&self);
    /// Analog transceiver start-up time after the power-down bit is cleared (>= 1 us).
    fn startup_delay(&self);
}

/// Packet RAM size in bytes (USB-local address space).
pub const PACKET_RAM_SIZE: usize = 512;

/// The USBD block in the GD32F303 memory map. Clock bring-up and the start-up delay are chip-glue functions of the fw.
pub struct Mmio {
    enable_clock: fn(),
    startup_delay: fn(),
}

impl Mmio {
    /// USBD register block and packet RAM (GD32F30x manual memory map).
    pub const REGISTERS: usize = 0x4000_5C00;
    pub const PACKET_RAM: usize = 0x4000_6000;

    pub const fn new(enable_clock: fn(), startup_delay: fn()) -> Self {
        Mmio { enable_clock, startup_delay }
    }
}

impl Hardware for Mmio {
    fn read_register(&self, offset: usize) -> u16 {
        // SAFETY: a USBD register address of this chip; volatile 32-bit access as the block requires.
        unsafe { ((Self::REGISTERS + offset) as *const u32).read_volatile() as u16 }
    }

    fn write_register(&self, offset: usize, value: u16) {
        // SAFETY: as read_register.
        unsafe { ((Self::REGISTERS + offset) as *mut u32).write_volatile(u32::from(value)) }
    }

    fn read_packet_ram(&self, address: usize) -> u16 {
        // SAFETY: Word16x1: the half-word at local address a sits at CPU address PACKET_RAM + 2 * a.
        unsafe { ((Self::PACKET_RAM + 2 * address) as *const u16).read_volatile() }
    }

    fn write_packet_ram(&self, address: usize, value: u16) {
        // SAFETY: as read_packet_ram.
        unsafe { ((Self::PACKET_RAM + 2 * address) as *mut u16).write_volatile(value) }
    }

    fn enable_clock(&self) {
        (self.enable_clock)();
    }

    fn startup_delay(&self) {
        (self.startup_delay)();
    }
}

/// Transfer and bus events captured by the interrupt entry, consumed by the bus (`poll()`, `read()`, `reset()`).
/// Endpoint masks: bit n = endpoint n.
pub(crate) struct Latches {
    /// OUT/SETUP packet received and its CTR_RX cleared; for endpoints other than a re-armed EP0 status ZLP the
    /// packet waits in packet RAM (STAT_RX NAK) until `read()` copies it and re-arms
    pub out_received: AtomicU8,
    /// the latched EP0 packet is a SETUP
    pub setup_received: AtomicU8,
    /// IN packet collected by the host (CTR_TX cleared)
    pub in_complete: AtomicU8,
    /// the latched EP0 packet is a status ZLP the interrupt entry already acknowledged and re-armed (STAT_RX VALID)
    pub ep0_zlp_rearmed: AtomicBool,
    /// EVENT_* bits
    pub events: AtomicU8,
}

pub(crate) const EVENT_RESET: u8 = 1 << 0;
pub(crate) const EVENT_SUSPEND: u8 = 1 << 1;
pub(crate) const EVENT_WAKEUP: u8 = 1 << 2;

/// EP0 traffic counters of the interrupt entry since boot (console `LOOP?`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ep0Counters {
    /// status ZLPs acknowledged and re-armed in the interrupt entry
    pub zlp_acks: u32,
    /// SETUP packets latched
    pub setups: u32,
    /// CTR_RX without the SETUP flag and with a count != 0: control data-stage OUT packets (e.g. CDC SET_LINE_CODING)
    /// and a SETUP stored over a pending OUT packet without its SETUP flag (measured on a unit)
    pub out_without_setup: u32,
}

struct Counters {
    zlp_acks: AtomicU32,
    setups: AtomicU32,
    out_without_setup: AtomicU32,
}

/// One USBD block: its hardware access and the latches, shared by the interrupt entry and the bus (the fw keeps it in
/// a static).
pub struct Peripheral<H> {
    hardware: H,
    pub(crate) latches: Latches,
    counters: Counters,
}

impl<H: Hardware> Peripheral<H> {
    pub const fn new(hardware: H) -> Self {
        Peripheral {
            hardware,
            latches: Latches {
                out_received: AtomicU8::new(0),
                setup_received: AtomicU8::new(0),
                in_complete: AtomicU8::new(0),
                ep0_zlp_rearmed: AtomicBool::new(false),
                events: AtomicU8::new(0),
            },
            counters: Counters {
                zlp_acks: AtomicU32::new(0),
                setups: AtomicU32::new(0),
                out_without_setup: AtomicU32::new(0),
            },
        }
    }

    pub fn hardware(&self) -> &H {
        &self.hardware
    }

    pub fn ep0_counters(&self) -> Ep0Counters {
        Ep0Counters {
            zlp_acks: self.counters.zlp_acks.load(Relaxed),
            setups: self.counters.setups.load(Relaxed),
            out_without_setup: self.counters.out_without_setup.load(Relaxed),
        }
    }

    /// USBD_LP interrupt entry (registers + atomics only; no usb-device object). Clears every pending flag it handles
    /// so the interrupt line drops, and latches the event for `poll()`:
    /// - EP0 status ZLP: CTR_RX cleared and EP0 re-armed (STAT_RX VALID) at once, so a SETUP that follows within the
    ///   main loop's pass finds CTR_RX clear (a SETUP over a pending CTR_RX is stored without
    ///   its SETUP flag, measured on a unit);
    /// - EP0 SETUP: CTR_RX cleared, latched (replaces a ZLP latch); STAT_RX stays NAK until `read()`;
    /// - other OUT packets: CTR_RX cleared, latched, not re-armed (the packet waits for `read()`);
    /// - IN complete: CTR_TX cleared, latched;
    /// - bus RESET / SUSPEND / WAKEUP: the flag cleared, latched (WAKEUP also clears FSUSP, datasheet). RESET and
    ///   WAKEUP end a suspend that no poll has seen, so a latched suspend is always the newest event; a suspend keeps
    ///   a latched reset, which the bus still has to answer.
    pub fn on_interrupt(&self) {
        let hw = &self.hardware;
        let flags = hw.read_register(INTERRUPT_FLAGS);
        // Suspend first: of a suspend and a wakeup or reset in one entry the live bus wins. A live bus taken for
        // suspended stops the peripheral, the other mistake only leaves it running.
        if flags & FLAG_SUSPEND != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_SUSPEND));
            self.latches.events.fetch_or(EVENT_SUSPEND, Relaxed);
        }
        if flags & FLAG_WAKEUP != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_WAKEUP));
            hw.write_register(CONTROL, hw.read_register(CONTROL) & !CONTROL_FORCE_SUSPEND);
            self.latches.events.fetch_and(!EVENT_SUSPEND, Relaxed);
            self.latches.events.fetch_or(EVENT_WAKEUP, Relaxed);
        }
        if flags & FLAG_RESET != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_RESET));
            self.latches.events.fetch_and(!EVENT_SUSPEND, Relaxed);
            self.latches.events.fetch_or(EVENT_RESET, Relaxed);
        }
        // one endpoint per step, the one ISTR EP_ID names (hardware priority order); every step clears that endpoint's
        // CTR flags, so the bound is never reached unless the hardware re-flags endpoints faster than this loop runs
        let mut flags = flags;
        for _ in 0..2 * ENDPOINT_COUNT {
            if flags & FLAG_TRANSFER == 0 {
                break;
            }
            self.capture_endpoint(usize::from(flags & FLAG_ENDPOINT_ID));
            flags = hw.read_register(INTERRUPT_FLAGS);
        }
    }

    fn capture_endpoint(&self, index: usize) {
        let hw = &self.hardware;
        let register = endpoint_register(index);
        let bit = 1u8 << index;
        let epr = hw.read_register(register);
        if epr & EP_TRANSFER_RX != 0 {
            hw.write_register(register, epr_clear_transfer_rx(epr));
            let latches = &self.latches;
            if index != 0 {
                latches.out_received.fetch_or(bit, Relaxed);
            } else if epr & EP_SETUP != 0 {
                latches.ep0_zlp_rearmed.store(false, Relaxed);
                latches.setup_received.fetch_or(1, Relaxed);
                latches.out_received.fetch_or(1, Relaxed);
                self.counters.setups.fetch_add(1, Relaxed);
            } else {
                let count = hw.read_packet_ram(descriptor_count_rx(0)) & COUNT_RX_RECEIVED;
                let setup_waiting = latches.setup_received.load(Relaxed) & 1 != 0;
                if count == 0 && !setup_waiting {
                    // status ZLP: acknowledge and re-arm now (the main loop may not poll for milliseconds)
                    let epr = hw.read_register(register);
                    hw.write_register(register, epr_set_status_rx(epr, EndpointStatus::Valid));
                    latches.ep0_zlp_rearmed.store(true, Relaxed);
                    latches.out_received.fetch_or(1, Relaxed);
                    self.counters.zlp_acks.fetch_add(1, Relaxed);
                } else if count != 0 {
                    // data-stage packet: waits for read() (STAT_RX stays NAK)
                    latches.ep0_zlp_rearmed.store(false, Relaxed);
                    latches.out_received.fetch_or(1, Relaxed);
                    self.counters.out_without_setup.fetch_add(1, Relaxed);
                }
                // (a ZLP while a SETUP latch waits cannot arrive: STAT_RX is NAK after the SETUP until read(); if it
                // did, the SETUP latch is kept and the ZLP dropped)
            }
        }
        if epr & EP_TRANSFER_TX != 0 {
            let epr = hw.read_register(register);
            hw.write_register(register, epr_clear_transfer_tx(epr));
            self.latches.in_complete.fetch_or(bit, Relaxed);
        }
    }

    /// The data toggles `toggles` (`EP_TOGGLE_RX` and / or `EP_TOGGLE_TX`) of the endpoints `endpoints` back to DATA0
    /// (USB 2.0 9.4.5, CLEAR_FEATURE(ENDPOINT_HALT), and 9.1.1.5, SET_CONFIGURATION; stm32-usbd does neither; called by
    /// [`ToggleReset`]). Writing the current DTOG value as the toggle mask flips it to 0.
    pub fn reset_data_toggles(&self, endpoints: core::ops::Range<usize>, toggles: u16) {
        critical_section::with(|_| {
            for index in endpoints {
                let offset = endpoint_register(index);
                let epr = self.hardware.read_register(offset);
                self.hardware.write_register(offset, epr_unchanged(epr) | (epr & toggles));
            }
        });
    }

    /// A packet waits in the IN endpoint `ep`'s buffer (STAT_TX == VALID: loaded, not yet collected by the host; the
    /// peripheral sets NAK when the host ACKs it).
    pub fn in_packet_waiting(&self, ep: usb_device::endpoint::EndpointAddress) -> bool {
        // one register read: atomic by itself
        let epr = self.hardware.read_register(endpoint_register(ep.index()));
        status_tx(epr) == EndpointStatus::Valid
    }
}
