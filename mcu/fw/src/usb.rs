//! USB device peripheral (USBD) binding for the own usbd crate (derived from stm32-usbd). The
//! GD32F30x USBD has the STM32F103 USBFS register block. USBDPSC = 0b010 (/2.5: 120 MHz -> 48 MHz);
//! the D+ pull-up is switched by PB1 (push-pull out, set before USBD init, cleared after; low =
//! connected; confirmed on the device: enumerated with this polarity).

use crate::clock;
use crate::gpio::PinMode;
use crate::ports::{PortB, Rcu};
use gd32f3::gd32f303 as pac;
use pac::interrupt;

/// The USBD block: shared by the bus (main) and the USBD_LP interrupt entry. Packet RAM 512 B,
/// Word16x1 (address = 0x40006000 + offset*2, ldrh with a 4-byte step).
// static: ISR-shared: the USB peripheral handle used by the USB interrupt and the main loop
#[cfg(not(test))]
pub static USBD: usbd::Peripheral<UsbHw> =
    usbd::Peripheral::on_chip(enable_clock, clock::usb_startup_delay);
/// The register access of the USBD block (`USBD`, state.rs `UsbBusT`).
#[cfg(not(test))]
pub(crate) type UsbHw = usbd::ChipHardware;
// static: static-lifetime: names the thread's register model (`host::ThreadUsbd`); no state of its
// own
#[cfg(test)]
pub static USBD: host::ThreadUsbd = host::ThreadUsbd;
#[cfg(test)]
pub(crate) type UsbHw = crate::usbd_model::UsbdModel;

/// The USBD clock set-up of the drivers, inside a critical section: no interrupt handler
/// interleaves with its read-modify-writes of the RCU.
fn enable_clock() {
    cortex_m::interrupt::free(|_| clock::enable_usb_clock());
}

/// USBD low-priority interrupt (transfer complete, bus reset, suspend, wakeup): captures the events
/// into the usbd latches (registers + atomics only; no usb-device or class object here).
/// `UsbDevice::poll` in the main loop reads the latches (a status ZLP is acknowledged here within
/// the interrupt latency, so a SETUP that follows within a long main pass is not stored unflagged;
/// seen in an ep0 probe on the unit).
#[cfg(not(test))] // target only
#[interrupt]
fn USBD_LP_CAN0_RX0() {
    USBD.on_interrupt();
}

/// Unmask the USBD interrupt and enable interrupts (PRIMASK, set by handover `__pre_init`, is
/// cleared here: this is the app's first interrupt source). Call after the `UsbDevice` build (bus
/// enabled, CTL interrupt enables set) and before the pull-up attach. Every other NVIC line stays
/// disabled (handover::quiesce).
pub fn enable_interrupt() {
    // SAFETY: the handler only touches the USBD registers and the usbd atomics; no main-loop
    // critical section relies on PRIMASK staying set (all use interrupt::free / critical_section).
    unsafe {
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::USBD_LP_CAN0_RX0);
        cortex_m::interrupt::enable();
    }
}

const PULL_UP_PIN: u8 = 1;
const PULL_UP_PIN_MASK: u16 = 1 << PULL_UP_PIN;

/// PB1 = D+ pull-up switch. Set the level before configuring the pin so it never glitches.
pub fn pull_up_init_disconnected(rcu: &Rcu, gpiob: &PortB) {
    rcu.enable_gpiob();
    gpiob.set_pins(PULL_UP_PIN_MASK);
    gpiob.set_mode(PULL_UP_PIN, PinMode::OutputPushPull50MHz);
}

/// Pull-up on: the host sees the device attach.
pub fn pull_up_connect(gpiob: &PortB) {
    gpiob.clear_pins(PULL_UP_PIN_MASK);
}

/// Pull-up off: the host sees the device detach.
pub fn pull_up_disconnect(gpiob: &PortB) {
    gpiob.set_pins(PULL_UP_PIN_MASK);
}

/// Hold the pull-up released 100 ms (kicking the watchdog before and after) so the host sees a
/// disconnect.
pub fn hold_detached(kick: &mut dyn FnMut()) {
    kick();
    #[cfg(not(test))] // host: no time passes
    cortex_m::asm::delay(100 * clock::CYCLES_PER_MS);
    kick();
}

/// Detach: pull-up off, held released 100 ms (`hold_detached`).
pub fn detach(gpiob: &PortB, kick: &mut dyn FnMut()) {
    pull_up_disconnect(gpiob);
    hold_detached(kick);
}

/// The PC sees the device detach; `detached` runs before it attaches again.
pub fn reattach(gpiob: &PortB, kick: &mut dyn FnMut(), detached: impl FnOnce()) {
    detach(gpiob, kick);
    detached();
    pull_up_connect(gpiob);
}

/// Host double of `reboot`: the harness catches the panic (console_cmd/save_cut_tests.rs).
#[cfg(test)]
pub fn reboot(_: &PortB, _: &mut dyn FnMut()) -> ! {
    panic!("restart")
}

/// Detach, then reset the chip (console REBOOT after the reply went out, the end of the unsafe
/// drive). Not by the watchdog: the bootloader does not count this restart.
#[cfg(not(test))]
pub fn reboot(gpiob: &PortB, kick: &mut dyn FnMut()) -> ! {
    detach(gpiob, kick);
    cortex_m::peripheral::SCB::sys_reset();
}

/// The USBD block of the host tests: the register model of the usbd crate's tests, one per harness,
/// and the PC's side of the bus. The USBD interrupt runs after every bus event.
#[cfg(test)]
pub(crate) mod host {
    use super::{USBD, UsbHw};
    use crate::usbd_model::{
        Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant, leaked_peripheral,
    };
    use core::cell::Cell;

    pub(crate) const VARIANT: Variant = Variant {
        setup: SetupWhileRxPending::AcceptUnflagged,
        blocked_when: SetupBlockedWhen::RxPending,
    };

    type Block = &'static usbd::Peripheral<UsbHw>;
    std::thread_local!(static BLOCK: Cell<Block> = Cell::new(leaked_peripheral(VARIANT)));

    /// Stands for the block of the thread's newest harness (`power_up`).
    pub struct ThreadUsbd;
    impl core::ops::Deref for ThreadUsbd {
        type Target = usbd::Peripheral<UsbHw>;
        fn deref(&self) -> &Self::Target {
            BLOCK.get()
        }
    }

    /// A block after power-up for the next `boot` of this thread; no PC attached.
    pub(crate) fn power_up() {
        BLOCK.set(leaked_peripheral(VARIANT));
    }

    /// `event` on the bus, then the interrupt it raises.
    fn event<R>(event: impl FnOnce(&UsbHw) -> R) -> R {
        let result = event(USBD.hardware());
        if USBD.hardware().interrupt_requested() {
            USBD.on_interrupt();
        }
        result
    }

    /// The bus reset of the PC.
    pub(crate) fn port_reset() {
        event(UsbHw::host_bus_reset);
    }
    pub(crate) fn resets_answered() -> u32 {
        USBD.hardware().resets_answered()
    }
    /// SET_CONFIGURATION(1): its SETUP packet; the status stage is `receive(0)`.
    pub(crate) fn configure() -> Handshake {
        USBD.hardware().host_set_configuration();
        event(|usbd| usbd.host_setup(0, [0x00, 0x09, 1, 0, 0, 0, 0, 0]))
    }
    /// SET_CONTROL_LINE_STATE of the CDC communication interface (1: pass/boot.rs allocates the
    /// USBTMC interface first): `lines` bit 0 = DTR; its SETUP packet, the status stage is
    /// `receive(0)`.
    pub(crate) fn set_control_lines(lines: u8) -> Handshake {
        event(|usbd| usbd.host_setup(0, [0x21, 0x22, lines, 0, 1, 0, 0, 0]))
    }
    /// GET_DESCRIPTOR(STRING `index`), at most 64 bytes: its SETUP packet; the data stage is
    /// `receive(0)`.
    pub(crate) fn get_string(index: u8) -> Handshake {
        event(|usbd| usbd.host_setup(0, [0x80, 0x06, index, 0x03, 0x09, 0x04, 64, 0]))
    }
    /// One OUT packet of the PC.
    pub(crate) fn send(ep: usize, packet: &[u8]) -> Handshake {
        event(|usbd| usbd.host_out(ep, packet))
    }
    /// One OUT packet the PC repeats until the endpoint takes it.
    pub(crate) fn send_repeated(ep: usize, packet: &[u8]) {
        USBD.hardware().host_out_repeated(ep, packet);
    }
    /// CLEAR_FEATURE(ENDPOINT_HALT) of an OUT endpoint: its SETUP packet; the status stage is
    /// `receive(0)`.
    pub(crate) fn clear_out_halt(ep: usize) -> Handshake {
        USBD.hardware().host_clear_halt(ep, false);
        event(|usbd| usbd.host_setup(0, [0x02, 0x01, 0, 0, ep as u8, 0, 0, 0]))
    }
    /// INITIATE_ABORT_BULK_IN of the USBTMC transfer `tag` on `ep`: its SETUP packet; the two bytes
    /// of the reply are `receive(0)`.
    pub(crate) fn abort_bulk_in(ep: usize, tag: u8) -> Handshake {
        event(|usbd| usbd.host_setup(0, [0xA2, 3, tag, 0, 0x80 | ep as u8, 0, 2, 0]))
    }
    /// One IN packet asked for by the PC.
    pub(crate) fn receive(ep: usize) -> Handshake {
        event(|usbd| usbd.host_in(ep))
    }
}
