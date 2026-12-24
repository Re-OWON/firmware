//! USB device peripheral (USBD) binding for the own usbd crate (derived from stm32-usbd). The
//! GD32F30x USBD has the STM32F103 USBFS register block. USBDPSC = 0b010 (/2.5: 120 MHz -> 48 MHz);
//! the D+ pull-up is switched by PB1 (push-pull out, set before USBD init, cleared after; low =
//! connected; confirmed on the device: enumerated with this polarity).

use crate::clock;
use crate::ports::{PortB, Rcu};
use gd32f3::gd32f303 as pac;
use pac::interrupt;

/// The USBD block: shared by the bus (main) and the USBD_LP interrupt entry. Packet RAM 512 B,
/// Word16x1 (address = 0x40006000 + offset*2, ldrh with a 4-byte step).
// static: ISR-shared: the USB peripheral handle used by the USB interrupt and the main loop
#[cfg(not(test))]
pub static USBD: usbd::Peripheral<UsbHw> =
    usbd::Peripheral::new(usbd::Mmio::new(enable_clock, startup_delay));
/// The register access of the USBD block (`USBD`, state.rs `UsbBusT`).
#[cfg(not(test))]
pub(crate) type UsbHw = usbd::Mmio;
// static: static-lifetime (UsbBusT borrows it as &'static, like the target ISR-shared one); FWHOST host test double: no host attached (registers read 0, writes are dropped); built, never polled
#[cfg(test)]
pub static USBD: usbd::Peripheral<UsbHw> = usbd::Peripheral::new(HostUsbd);
#[cfg(test)]
pub(crate) type UsbHw = HostUsbd;
/// FWHOST host test double of the USBD block (console_cmd/host_harness.rs builds the USB classes on it, polls them only in a command that holds the pass).
#[cfg(test)]
pub(crate) struct HostUsbd;
#[cfg(test)]
impl usbd::Hardware for HostUsbd {
    fn read_register(&self, offset: usize) -> u16 {
        if offset == usbd::registers::INTERRUPT_FLAGS {
            host::FLAGS.load(core::sync::atomic::Ordering::Relaxed)
        } else {
            0
        }
    }
    fn write_register(&self, offset: usize, value: u16) {
        if offset == usbd::registers::DEVICE_ADDRESS && value == usbd::registers::DEVICE_ENABLE {
            host::RESETS_ANSWERED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
    }
    fn read_packet_ram(&self, _address: usize) -> u16 {
        0
    }
    fn write_packet_ram(&self, _address: usize, _value: u16) {}
    fn enable_clock(&self) {}
    fn startup_delay(&self) {}
}

/// FWHOST: a port reset of the host on the double (one test only: `USBD` is shared by the test threads).
#[cfg(test)]
pub(crate) mod host {
    use core::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
    /// Interrupt flags the double reports (static-lifetime: state of the static `USBD` double, host tests only).
    pub(super) static FLAGS: AtomicU16 = AtomicU16::new(0);
    /// static-lifetime: state of the static `USBD` double, host tests only.
    /// `UsbBus::reset` runs (DADDR = enabled, address 0): from here on the device answers the host again
    pub(super) static RESETS_ANSWERED: AtomicU32 = AtomicU32::new(0);

    /// The bus reset interrupt.
    pub(crate) fn port_reset() {
        FLAGS.store(usbd::registers::FLAG_RESET, Relaxed);
        super::USBD.on_interrupt();
        FLAGS.store(0, Relaxed);
    }
    pub(crate) fn resets_answered() -> u32 {
        RESETS_ANSWERED.load(Relaxed)
    }
}

/// USBDPSC[2:0] = 0b010: PLL clock / 2.5 (120 MHz -> 48 MHz).
const USBDPSC_DIV2_5_LOW_BITS: u8 = 0b10;

/// The USBD clock prescaler must be set while the USBD clock is still off, then the clock is enabled and the block reset.
fn enable_clock() {
    // SAFETY: a shared reference to the fixed RCU register block, always valid; the read-modify-
    // writes below run inside `interrupt::free`, so no interrupt handler interleaves with them
    // (single core).
    let rcu = unsafe { &*pac::RCU::ptr() };
    cortex_m::interrupt::free(|_| {
        // SAFETY: USBDPSC_DIV2_5_LOW_BITS = 0b10 is a constant of this file and fits the 2-bit
        // USBDPSC[1:0] field.
        rcu.cfg0.modify(|_, w| unsafe {
            w.usbdpsc_1_0().bits(USBDPSC_DIV2_5_LOW_BITS).usbdpsc_2().clear_bit()
        });
        rcu.apb1en.modify(|_, w| w.usbden().set_bit());
        rcu.apb1rst.modify(|_, w| w.usbdrst().set_bit());
        rcu.apb1rst.modify(|_, w| w.usbdrst().clear_bit());
    });
}

/// Analog transceiver start-up time after the power-down bit is cleared (>= 1 us; 2 us are used).
fn startup_delay() {
    cortex_m::asm::delay(2 * clock::CYCLES_PER_US);
}

/// USBD low-priority interrupt (transfer complete, bus reset, suspend, wakeup): captures the events into the usbd
/// latches (registers + atomics only; no usb-device or class object here). `UsbDevice::poll` in the main loop reads
/// the latches (a status ZLP is acknowledged here within the interrupt latency, so a SETUP that
/// follows within a long main pass is not stored unflagged; seen in an ep0 probe on the unit).
#[cfg(not(test))] // FWHOST: target only
#[interrupt]
fn USBD_LP_CAN0_RX0() {
    USBD.on_interrupt();
}

/// Unmask the USBD interrupt and enable interrupts (PRIMASK, set by handover `__pre_init`, is cleared here: this is the
/// app's first interrupt source). Call after the `UsbDevice` build (bus enabled, CTL interrupt enables set) and before
/// the pull-up attach. Every other NVIC line stays disabled (handover::quiesce_bootloader_state).
pub fn enable_interrupt() {
    // SAFETY: the handler only touches the USBD registers and the usbd atomics; no main-loop critical section relies
    // on PRIMASK staying set (all use interrupt::free / critical_section).
    unsafe {
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::USBD_LP_CAN0_RX0);
        cortex_m::interrupt::enable();
    }
}

const PULL_UP_PIN: u32 = 1;
const PULL_UP_PIN_MASK: u32 = 1 << PULL_UP_PIN;
/// Configuration nibble MD = 0b11 (output 50 MHz), CTL = 0b00 (push-pull).
const PULL_UP_CONFIG: u32 = 0b0011;

/// PB1 = D+ pull-up switch. Set the level before configuring the pin so it never glitches.
/// PB1 = GPIOB CTL0 bits 7:4, MD = 0b11 (output 50 MHz), CTL = 0b00 (push-pull).
pub fn pull_up_init_disconnected(rcu: &Rcu, gpiob: &PortB) {
    rcu.enable_gpiob();
    gpiob.set_pins(PULL_UP_PIN_MASK);
    gpiob.set_pin_config(PULL_UP_PIN, PULL_UP_CONFIG);
}

/// Pull-up on: the host sees the device attach.
pub fn pull_up_connect(gpiob: &PortB) {
    gpiob.clear_pins(PULL_UP_PIN_MASK);
}

/// Pull-up off: the host sees the device detach.
pub fn pull_up_disconnect(gpiob: &PortB) {
    gpiob.set_pins(PULL_UP_PIN_MASK);
}

/// Hold the pull-up released 100 ms (kicking the watchdog before and after) so the host sees a disconnect.
pub fn hold_detached(kick: &mut dyn FnMut()) {
    kick();
    cortex_m::asm::delay(100 * clock::CYCLES_PER_MS);
    kick();
}

/// Detach: pull-up off, held released 100 ms (`hold_detached`).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn detach(gpiob: &PortB, kick: &mut dyn FnMut()) {
    pull_up_disconnect(gpiob);
    hold_detached(kick);
}

/// Host double of `reboot`: the harness catches the panic (console_cmd/save_cut_tests.rs).
#[cfg(test)]
pub fn reboot(_: &PortB, _: &mut dyn FnMut(), _: bool) -> ! {
    panic!("restart")
}

/// Detach, then reset the chip (console REBOOT after the reply went out); `rescue`: by the
/// watchdog, into the bootloader's USB drive.
#[cfg(not(test))]
pub fn reboot(gpiob: &PortB, kick: &mut dyn FnMut(), rescue: bool) -> ! {
    detach(gpiob, kick);
    // under a debugger there is no watchdog to count: a plain restart
    if rescue && !crate::fault::debugger_used() {
        crate::fault::restart_into_rescue();
    }
    cortex_m::peripheral::SCB::sys_reset();
}
