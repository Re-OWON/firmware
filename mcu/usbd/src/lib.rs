// Derived from stm32-usbd 0.8.0 (https://github.com/stm32-rs/stm32-usbd), MIT License:
//
// Copyright (c) 2018 Matti Virkkunen
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
// associated documentation files (the "Software"), to deal in the Software without restriction,
// including without limitation the rights to use, copy, modify, merge, publish, distribute,
// sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all copies or
// substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
// NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

//! `usb-device` bus driver for the GD32F303 USBD (the STM32F103 USBFS register block; packet RAM
//! 512 B, one 16-bit half-word per 32-bit word = stm32-usbd `MemoryAccess::Word16x1`; 8 endpoint
//! registers). Derived from stm32-usbd 0.8.0, kept as our own crate.
//!
//! Register and packet-RAM access goes through the [`Hardware`] trait: [`ChipHardware`] on the
//! chip, a hardware model in the host tests (`tests/`). [`Peripheral`] is the one static object per
//! USBD block, shared by the interrupt entry and the [`UsbBus`] (`usb-device` side).

#![no_std]

mod bus;
mod interface_endpoints;
mod mmio;
pub mod registers;

use core::cell::Cell;
use core::sync::atomic::{AtomicU8, Ordering};

use critical_section::Mutex;

use registers::*;
use usb_device::endpoint::EndpointAddress;

pub use bus::UsbBus;
/// The registers of this chip as `H`. A program only names the type: `Peripheral::on_chip` builds
/// it and nothing hands it out again, so no address comes from outside this crate.
pub type ChipHardware = mmio::Mmio;

/// Register and packet-RAM access of one USBD block.
pub trait Hardware: Sync {
    /// Low 16 bits of the register at byte offset `offset` (see [`registers`]).
    fn read_register(&self, offset: usize) -> u16;
    fn write_register(&self, offset: usize, value: u16);
    /// Packet RAM half-word at USB-local byte address `address` (even, 0..512; the BTABLE address
    /// space).
    fn read_packet_ram(&self, address: usize) -> u16;
    fn write_packet_ram(&self, address: usize, value: u16);
    /// Chip specific: USBD clock on (prescaler first) and the block reset pulsed.
    fn enable_clock(&self);
    /// Waits at least 1 us: the start-up time of the analog transceiver after the power-down bit
    /// is cleared, and the step of the wait in `Peripheral::take_withdrawn`.
    fn startup_delay(&self);
}

/// A register model of the host tests: the one kind of [`Hardware`] a [`Peripheral`] hands out.
pub trait RegisterModel: Hardware {}

/// Longest IN transaction of a 64 B packet at 12 Mbit/s in us: token, 67 bytes of data packet with
/// bit stuffing, the host's turn-around and its ACK are below 720 bit times.
const IN_TRANSACTION_US: usize = 60;

/// Packet RAM size in bytes (USB-local address space).
pub const PACKET_RAM_SIZE: usize = 512;

/// Transfer and bus events captured by the interrupt entry, consumed by the bus (`poll()`,
/// `read()`, `reset()`). Both sides change them inside a critical section only
/// (`Peripheral::update`). Endpoint masks: bit n = endpoint n.
#[derive(Clone, Copy, Default)]
pub(crate) struct Latches {
    /// OUT/SETUP packet received and its CTR_RX cleared; for endpoints other than a re-armed EP0
    /// status ZLP the packet waits in packet RAM (STAT_RX NAK) until `read()` copies it and re-arms
    pub out_received: u8,
    /// IN packet collected by the host (CTR_TX cleared)
    pub in_complete: u8,
    /// IN packet withdrawn, `Peripheral::take_withdrawn` has not told yet
    pub withdrawn: u8,
    /// the latched EP0 packet is a SETUP
    pub setup_received: bool,
    /// the latched EP0 packet is a status ZLP the interrupt entry already acknowledged and re-armed
    /// (STAT_RX VALID)
    pub ep0_zlp_rearmed: bool,
    pub reset: bool,
    /// newer than a latched `reset` or `wakeup`
    pub suspend: bool,
    pub wakeup: bool,
}

/// EP0 traffic counters of the interrupt entry since boot (console `LOOP?`).
#[cfg(feature = "debug-cmds")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ep0Counters {
    /// status ZLPs acknowledged and re-armed in the interrupt entry
    pub zlp_acks: u32,
    /// SETUP packets latched
    pub setups: u32,
    /// CTR_RX without the SETUP flag and with a count != 0: control data-stage OUT packets (e.g.
    /// CDC SET_LINE_CODING) and a SETUP stored over a pending OUT packet without its SETUP flag.
    pub out_without_setup: u32,
}

/// One USBD block: its hardware access and the latches, shared by the interrupt entry and the bus
/// (the fw keeps it in a static).
pub struct Peripheral<H> {
    hardware: H,
    latches: Mutex<Cell<Latches>>,
    /// endpoint mask, set at start-up (`withdraw_on_out`). Not in the latches: every interrupt
    /// copies those.
    withdraw_on_out: AtomicU8,
    #[cfg(feature = "debug-cmds")]
    ep0_counters: Mutex<Cell<Ep0Counters>>,
}

impl Peripheral<ChipHardware> {
    /// The USBD block of this chip; the clock bring-up and the start-up delay are the program's.
    pub const fn on_chip(enable_clock: fn(), startup_delay: fn()) -> Self {
        Self::new(mmio::Mmio::new(enable_clock, startup_delay))
    }
}

impl<H: Hardware> Peripheral<H> {
    pub const fn new(hardware: H) -> Self {
        Peripheral {
            hardware,
            latches: Mutex::new(Cell::new(Latches {
                out_received: 0,
                in_complete: 0,
                withdrawn: 0,
                setup_received: false,
                ep0_zlp_rearmed: false,
                reset: false,
                suspend: false,
                wakeup: false,
            })),
            withdraw_on_out: AtomicU8::new(0),
            #[cfg(feature = "debug-cmds")]
            ep0_counters: Mutex::new(Cell::new(Ep0Counters {
                zlp_acks: 0,
                setups: 0,
                out_without_setup: 0,
            })),
        }
    }

    /// The register model, driven by a host test. The chip's registers stay in this crate:
    /// ```compile_fail,E0277
    /// static USBD: usbd::Peripheral<usbd::ChipHardware> = usbd::Peripheral::on_chip(|| {}, || {});
    /// USBD.hardware();
    /// ```
    pub fn hardware(&self) -> &H
    where
        H: RegisterModel,
    {
        &self.hardware
    }

    #[cfg(feature = "debug-cmds")]
    pub fn ep0_counters(&self) -> Ep0Counters {
        critical_section::with(|cs| self.ep0_counters.borrow(cs).get())
    }

    /// The one way to the latches: `change` runs with interrupts off.
    pub(crate) fn update<R>(&self, change: impl FnOnce(&mut Latches) -> R) -> R {
        critical_section::with(|cs| {
            let cell = self.latches.borrow(cs);
            let mut latches = cell.get();
            let result = change(&mut latches);
            cell.set(latches);
            result
        })
    }

    /// USBD_LP interrupt entry (registers + latches only; no usb-device object). Clears every
    /// pending flag it handles so the interrupt line drops, and latches the event for `poll()`:
    /// - EP0 status ZLP: CTR_RX cleared and EP0 re-armed (STAT_RX VALID) at once, so a SETUP that
    ///   follows within the main loop's pass finds CTR_RX clear (a SETUP over a pending CTR_RX is
    ///   stored without its SETUP flag);
    /// - EP0 SETUP: CTR_RX cleared, latched (replaces a ZLP latch); STAT_RX stays NAK until
    ///   `read()`;
    /// - other OUT packets: CTR_RX cleared, latched, not re-armed (the packet waits for `read()`);
    /// - an OUT packet on an endpoint of `withdraw_on_out`: the IN packet that waits there is also
    ///   withdrawn (STAT_TX NAK), latched. The host may ask for the next IN packet some
    ///   10 us after its OUT packet, the main loop comes milliseconds later;
    /// - IN complete: CTR_TX cleared, latched;
    /// - bus RESET / SUSPEND / WAKEUP: the flag cleared, latched (WAKEUP also clears FSUSP,
    ///   datasheet). RESET and WAKEUP end a suspend that no poll has seen, so a latched suspend is
    ///   always the newest event; it keeps a latched reset, which the bus still has to answer.
    pub fn on_interrupt(&self) {
        self.update(|latches| self.capture(latches));
    }

    fn capture(&self, latches: &mut Latches) {
        let hw = &self.hardware;
        let flags = hw.read_register(INTERRUPT_FLAGS);
        // Suspend first: of a suspend and a wakeup or reset in one entry the live bus wins. A live
        // bus taken for suspended stops the peripheral, the other mistake only leaves it running.
        if flags & FLAG_SUSPEND != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_SUSPEND));
            latches.suspend = true;
        }
        if flags & FLAG_WAKEUP != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_WAKEUP));
            hw.write_register(CONTROL, hw.read_register(CONTROL) & !CONTROL_FORCE_SUSPEND);
            latches.suspend = false;
            latches.wakeup = true;
        }
        if flags & FLAG_RESET != 0 {
            hw.write_register(INTERRUPT_FLAGS, clear_flag(FLAG_RESET));
            latches.suspend = false;
            latches.reset = true;
        }
        // one endpoint per step, the one ISTR EP_ID names (hardware priority order); every step
        // clears that endpoint's CTR flags, so the bound is never reached unless the hardware
        // re-flags endpoints faster than this loop runs
        let mut flags = flags;
        for _ in 0..2 * ENDPOINT_COUNT {
            if flags & FLAG_TRANSFER == 0 {
                break;
            }
            self.capture_endpoint(usize::from(flags & FLAG_ENDPOINT_ID), latches);
            flags = hw.read_register(INTERRUPT_FLAGS);
        }
    }

    fn capture_endpoint(&self, index: usize, latches: &mut Latches) {
        let hw = &self.hardware;
        let register = endpoint_register(index);
        let bit = 1u8 << index;
        let epr = hw.read_register(register);
        if epr & EP_TRANSFER_RX != 0 {
            hw.write_register(register, epr_clear_transfer_rx(epr));
            if index != 0 {
                latches.out_received |= bit;
                if self.withdraws_on_out(bit) && self.withdraw_in_packet(index, epr) {
                    latches.withdrawn |= bit;
                }
            } else if epr & EP_SETUP != 0 {
                latches.ep0_zlp_rearmed = false;
                latches.setup_received = true;
                latches.out_received |= 1;
                #[cfg(feature = "debug-cmds")]
                self.count(|counters| &mut counters.setups);
            } else {
                let count = hw.read_packet_ram(descriptor_count_rx(0)) & COUNT_RX_RECEIVED;
                if count == 0 && !latches.setup_received {
                    // status ZLP: acknowledge and re-arm now (the main loop may not poll for
                    // milliseconds)
                    let epr = hw.read_register(register);
                    hw.write_register(register, epr_set_status_rx(epr, EndpointStatus::Valid));
                    latches.ep0_zlp_rearmed = true;
                    latches.out_received |= 1;
                    #[cfg(feature = "debug-cmds")]
                    self.count(|counters| &mut counters.zlp_acks);
                } else if count != 0 {
                    // data-stage packet: waits for read() (STAT_RX stays NAK)
                    latches.ep0_zlp_rearmed = false;
                    latches.out_received |= 1;
                    #[cfg(feature = "debug-cmds")]
                    self.count(|counters| &mut counters.out_without_setup);
                }
                // (a ZLP while a SETUP latch waits cannot arrive: STAT_RX is NAK after the SETUP
                // until read(); if it did, the SETUP latch is kept and the ZLP dropped)
            }
        }
        if epr & EP_TRANSFER_TX != 0 {
            let epr = hw.read_register(register);
            hw.write_register(register, epr_clear_transfer_tx(epr));
            latches.in_complete |= bit;
        }
    }

    /// One more of the EP0 events `which`; the counter wraps.
    #[cfg(feature = "debug-cmds")]
    fn count(&self, which: impl FnOnce(&mut Ep0Counters) -> &mut u32) {
        critical_section::with(|cs| {
            let cell = self.ep0_counters.borrow(cs);
            let mut counters = cell.get();
            let counter = which(&mut counters);
            *counter = counter.wrapping_add(1);
            cell.set(counters);
        });
    }

    /// The data toggles `toggles` (`EP_TOGGLE_RX` and / or `EP_TOGGLE_TX`) of the endpoints
    /// `endpoints` back to DATA0 (USB 2.0 9.4.5, CLEAR_FEATURE(ENDPOINT_HALT), and 9.1.1.5,
    /// SET_CONFIGURATION and SET_INTERFACE; stm32-usbd does none of them; called by the bus at the
    /// SETUP read). Writing the current DTOG value as the toggle mask flips it to 0.
    pub fn reset_data_toggles(&self, endpoints: core::ops::Range<usize>, toggles: u16) {
        critical_section::with(|_| {
            for index in endpoints.start..endpoints.end.min(ENDPOINT_COUNT) {
                let offset = endpoint_register(index);
                let epr = self.hardware.read_register(offset);
                self.hardware.write_register(offset, epr_unchanged(epr) | (epr & toggles));
            }
        });
    }

    /// From now on an OUT packet on the number of the IN endpoint `ep` takes the packet waiting in
    /// `ep` back (`take_withdrawn`): the host sends there only what ends its interest in an answer
    /// it has not read. Kept over a bus reset. Not for EP0.
    pub fn withdraw_on_out(&self, ep: EndpointAddress) {
        critical_section::with(|_| {
            let mask = self.withdraw_on_out.load(Ordering::Relaxed) | endpoint_bit(ep);
            self.withdraw_on_out.store(mask, Ordering::Relaxed);
        });
    }

    pub(crate) fn withdraws_on_out(&self, bit: u8) -> bool {
        self.withdraw_on_out.load(Ordering::Relaxed) & bit != 0
    }

    /// A packet waits in the IN endpoint `ep`'s buffer (STAT_TX == VALID: loaded, not yet collected
    /// by the host; the peripheral sets NAK when the host ACKs it), or it did when the interrupt
    /// entry withdrew it and `take_withdrawn` has not told yet.
    pub fn in_packet_waiting(&self, ep: EndpointAddress) -> bool {
        let status = |index| status_tx(self.hardware.read_register(endpoint_register(index)));
        // the register first: if it reads NAK for a withdrawal, the latch is set already
        ep.index() < ENDPOINT_COUNT && status(ep.index()) == EndpointStatus::Valid
            || self.update(|latches| latches.withdrawn & endpoint_bit(ep) != 0)
    }

    /// The interrupt entry took the packet of the IN endpoint `ep` back since the last call: the
    /// next `write` may load another one. Waits then until a transaction that had begun is over,
    /// for the core still reads the buffer.
    pub fn take_withdrawn(&self, ep: EndpointAddress) -> bool {
        let bit = endpoint_bit(ep);
        let withdrawn = self.update(|latches| {
            let withdrawn = latches.withdrawn & bit != 0;
            latches.withdrawn &= !bit;
            withdrawn
        });
        if withdrawn {
            for _ in 0..IN_TRANSACTION_US {
                self.hardware.startup_delay();
            }
        }
        withdrawn
    }

    /// Takes the packet waiting in the IN direction of endpoint `index` back (the endpoint register
    /// reads `epr`); interrupts are off. False = none waited.
    ///
    /// GD32F30x User Manual Rev 2.9, 24.6.2 "Operation procedure" (USBD, the core of this block):
    /// an endpoint that is not VALID answers an IN token with NAK; after the host's ACK the core
    /// toggles TX_DTG, sets TX_STA to NAK and sets TX_ST. The manual has no sequence for a
    /// withdrawal and asks software to leave an enabled endpoint alone, for the core changes the
    /// register itself and reads the buffer. So TX_STA alone is written, and the buffer rests until
    /// a transaction that had begun is over (`take_withdrawn`):
    /// - TX_STA goes VALID -> NAK. Its bits flip on a written 1: if the host's ACK came between
    ///   read and write, the write makes NAK VALID again; the second round sees that and puts it
    ///   right, before a further IN token (3 us) is complete.
    /// - The data toggle is left alone. A packet nobody took leaves it as the host expects it for
    ///   the next one; a packet the host takes at that moment is ACKed and toggles it on both
    ///   sides, and the host has the old packet. Only if that ACK is damaged on the wire do the
    ///   sides differ: the host then drops the next packet as a repeat, as after any lost ACK that
    ///   is not followed by the same packet.
    ///
    /// HYPOTHESIS: a transaction that has begun runs to its end after TX_STA leaves VALID; a bus
    /// capture of a withdrawal during an IN transaction would prove it.
    fn withdraw_in_packet(&self, index: usize, mut epr: u16) -> bool {
        let register = endpoint_register(index);
        let waited = status_tx(epr) == EndpointStatus::Valid;
        for _ in 0..2 {
            if status_tx(epr) != EndpointStatus::Valid {
                break;
            }
            let nak = epr_set_status_tx(epr, EndpointStatus::Nak);
            self.hardware.write_register(register, nak);
            epr = self.hardware.read_register(register);
        }
        waited
    }
}

/// The bit of `ep` in the endpoint masks of [`Latches`]; no bit for a number the block has not.
fn endpoint_bit(ep: EndpointAddress) -> u8 {
    1u8.checked_shl(ep.index() as u32).unwrap_or(0)
}
