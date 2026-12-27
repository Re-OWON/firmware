//! The RAM loader's run loop: bring up the clock, the chip and the USB serial port, then feed every
//! received byte to the protocol `Link` and send its replies. No interrupt is enabled; the USB
//! events are serviced by polling and the watchdog is kicked on every wait.

mod usb_registers;

use crate::adc::BatteryAdc;
use crate::chip::{Chips, Internal};
use crate::clock::{self, CYCLES_PER_MS, Clock, SYSCLK_HZ};
use crate::gpio::{PortA, PortB};
use crate::spi::{self, FpgaBus, SpiBus};
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;
use gd32f3::gd32f303 as pac;
use ramloader::cdc::{DATA_PACKET_BYTES, SerialDevice, State};
use ramloader::crc::SoftUnit;
use ramloader::engine::{Engine, LoaderImage, Scratch};
use ramloader::protocol::{Handler, IDLE_MS, Kind, Link, Reply, Request};
use ramloader::runtime::{self, Deadline, IdleOff};
use ramloader::spi_flash::{Drive, FpgaFlash};
use usb_registers::UsbRegisters;

/// A reply has at most this long to leave the port before RESET or OFF acts, so a host that stays
/// configured but stops reading cannot hold the loader (and its dead power key) for ever.
const SEND_DEADLINE_CYCLES: u32 = 5 * SYSCLK_HZ;
/// After the last byte is in the hardware buffers, this window lets the final IN packet go out
/// before `send_all` returns and the action runs.
const SETTLE_CYCLES: u32 = 2 * CYCLES_PER_MS;
/// 30 minutes with no valid request switches the unit off (design 5.7), summed in cycles.
const IDLE_OFF_CYCLES: u64 = 30 * 60 * SYSCLK_HZ as u64;
/// The power key held this long switches the unit off.
type HeldKey = runtime::PowerKey<SYSCLK_HZ>;

type Device = SerialDevice<UsbRegisters>;

/// The write engine's large working buffers (`Scratch`: a 4 KB window and a 1 KB sub-chunk), placed
/// in `.loader_reserve` of `link.x`, which the start-up does not zero. Taken once at start-up as a
/// `&'static mut`.
#[unsafe(link_section = ".loader_reserve")]
static mut SCRATCH: MaybeUninit<Scratch> = MaybeUninit::uninit();

/// The write engine. It owns a 4 KB window of per-window CRC marks, too large for the loader's 1 KB
/// stack frame, so it lives in a static (set once at start-up) rather than a stack local.
static mut ENGINE: MaybeUninit<Engine<'static, Chips<'static>>> = MaybeUninit::uninit();

/// What a reply tells the run loop to do once the reply has left the port.
#[derive(Clone, Copy)]
enum Action {
    Reset,
    PowerOff,
}

/// Wraps the engine as the `Link`'s handler so the run loop learns a RESET or OFF reply: the engine
/// answers `Reply::Reset` / `Reply::Off` directly, this records which so the loop acts after the
/// reply bytes are on their way out (no action before the host has its answer).
struct Acting<'e> {
    engine: &'e mut Engine<'static, Chips<'static>>,
    pending: Option<Action>,
}

impl Handler for Acting<'_> {
    fn handle(&mut self, request: Request<'_>) -> Reply<'_> {
        let reply = self.engine.handle(request);
        let kind = reply.kind_byte();
        if kind == Kind::Reset.code() {
            self.pending = Some(Action::Reset);
        } else if kind == Kind::Off.code() {
            self.pending = Some(Action::PowerOff);
        }
        reply
    }
}

/// One look at the power key; a press held long enough lets the power hold go.
fn poll_power_key(key: &mut HeldKey, port: &PortA, now: u32) {
    if key.poll(port.power_key_pressed(), now) {
        port.release_power_hold();
    }
}

/// Send a whole reply, polling the device so the packets flush and kicking the watchdog. The reply
/// bytes are first handed to the port, then `flush` drains the write buffer into the hardware
/// buffers and a short settle window lets the last packet leave, so RESET and OFF only act after
/// the reply is on its way out. Bounded by a deadline and the power key is polled in it, so a host
/// that stays configured but stops reading can neither keep the watchdog kicked for ever nor dead
/// the power key. Returns early when the port closes (the host repeats its request on reconnect).
fn send_all(device: &mut Device, clock: Clock, key: &mut HeldKey, port: &PortA, reply: &[u8]) {
    let deadline = Deadline::new(clock.now_cycles(), SEND_DEADLINE_CYCLES);
    let mut sent = 0;
    let mut settle: Option<Deadline> = None;
    loop {
        clock.kick();
        device.poll();
        let now = clock.now_cycles();
        poll_power_key(key, port, now);
        if device.state() != State::Configured || deadline.reached(now) {
            return;
        }
        if sent < reply.len() {
            if let Some(n) = device.write(&reply[sent..]) {
                sent += n;
            }
        } else if let Some(settle) = settle {
            if settle.reached(now) {
                return; // the last packet had its window to leave
            }
        } else if device.flush() {
            // every byte is now in the hardware buffers; let the last packet leave
            settle = Some(Deadline::new(now, SETTLE_CYCLES));
        }
    }
}

/// Resets the blocks the loader configures, so a state left by the program before it cannot leak
/// in. USB is reset by its clock enable; the CRC unit by its own CTL reset in
/// `Hardware::new`; GPIO is not reset (the power hold on PA1 must stay). SPI0 and both ADCs sit on
/// APB2, SPI1 on APB1: a reset pulse through the RCU reset registers for each.
fn reset_used_blocks(rcu: &pac::RCU) {
    rcu.apb2rst.modify(|_, w| w.spi0rst().set_bit().adc0rst().set_bit().adc1rst().set_bit());
    rcu.apb2rst.modify(|_, w| w.spi0rst().clear_bit().adc0rst().clear_bit().adc1rst().clear_bit());
    rcu.apb1rst.modify(|_, w| w.spi1rst().set_bit());
    rcu.apb1rst.modify(|_, w| w.spi1rst().clear_bit());
}

/// This image in RAM, from the symbols of link.x: `.data` follows the read-only sections.
fn loader_image() -> LoaderImage {
    unsafe extern "C" {
        static _sdata: u8;
        static _image_end: u8;
    }
    let base = ramloader::image_header::LINK_ADDR;
    let bytes_to = |symbol: *const u8| symbol as u32 - base;
    let read_only = bytes_to(core::ptr::addr_of!(_sdata)) as usize;
    LoaderImage {
        length: bytes_to(core::ptr::addr_of!(_image_end)),
        // SAFETY: link.x puts header, vectors, code and constants at `[LINK_ADDR, _sdata)`; the
        // loader never writes them.
        read_only: unsafe { core::slice::from_raw_parts(base as *const u8, read_only) },
    }
}

/// Build the battery ADC and the engine's device, then place the engine and its scratch in their
/// statics (`run` reads `ENGINE` back). `adc` is `(&RCU, GPIOC, ADC0)`. Called once.
fn build_engine(
    internal: Internal,
    drive: Option<Drive<SpiBus>>,
    fpga: FpgaFlash<SpiBus, FpgaBus>,
    clock: Clock,
    adc: (&pac::RCU, pac::GPIOC, pac::ADC0),
) {
    let (rcu, gpioc, adc0) = adc;
    let adc = BatteryAdc::new(adc0, &gpioc, rcu);
    let chips = Chips::new(internal, drive, fpga, adc, clock);
    // SAFETY: the only writer of SCRATCH, run once; it outlives the engine that borrows it.
    let scratch: &'static mut Scratch = unsafe { (*addr_of_mut!(SCRATCH)).write(Scratch::new()) };
    // SAFETY: the only writer of ENGINE, run once; `run` reads it back below for the run loop.
    unsafe {
        (*addr_of_mut!(ENGINE)).write(Engine::new(chips, loader_image(), scratch));
    }
}

pub extern "C" fn run() -> ! {
    // SAFETY: the only owner of the peripherals; called once, from the start-up code.
    let (p, mut core) = unsafe { (pac::Peripherals::steal(), cortex_m::Peripherals::steal()) };
    // Power hold first (PA1), then the watchdog, then the 120 MHz clock the USB needs.
    let port_a = PortA::take(p.GPIOA, &p.RCU);
    let clock = Clock::start(p.FWDGT, &mut core);
    reset_used_blocks(&p.RCU);

    // If the external crystal fails, the core keeps its 8 MHz IRC8M: USB needs the 48 MHz PLL and
    // cannot enumerate, so no host connects, but the watchdog, the power key and the 30-minute
    // idle-off still run (slower, but monotonic), so nothing hangs and the result is dropped.
    let _ = clock::setup_120mhz(&p.RCU, &p.PMU);

    let internal = Internal::new(p.FMC, p.CRC, &p.RCU, clock);
    let drive = Drive::open(spi::drive_bus(p.SPI0, &p.RCU, &port_a, clock)).ok();
    // The host sees no device until it is ready to answer.
    let port_b = PortB::take(p.GPIOB, &p.RCU);
    let (bus, hold) = spi::fpga_bus(p.SPI1, &p.RCU, &port_b, clock);
    let fpga = FpgaFlash::new(bus, hold);
    build_engine(internal, drive, fpga, clock, (&p.RCU, p.GPIOC, p.ADC0));
    // SAFETY: `build_engine` set ENGINE just above; this is its only reader, for the run loop.
    let engine = unsafe { (*addr_of_mut!(ENGINE)).assume_init_mut() };

    let usb = UsbRegisters::new(p.USBD, clock::enable_usb_clock, clock::usb_startup_delay);
    let device = SerialDevice::new(usb);

    cortex_m::asm::delay(SYSCLK_HZ / 10); // the host sees the detach
    port_b.attach_usb();

    serve_loop(engine, port_a, clock, device)
}

/// The run loop: poll the USB device, feed received bytes to the `Link` with the engine as its
/// handler, send the replies, and act on a RESET / OFF reply or the 30-minute idle-off. Never
/// returns; it borrows the engine for good and owns the USB device.
fn serve_loop(
    engine: &mut Engine<'static, Chips<'static>>,
    port_a: PortA,
    clock: Clock,
    mut device: Device,
) -> ! {
    let mut frame_crc = SoftUnit::new();
    let mut link = Link::new();
    let mut key = HeldKey::default();
    let idle_cycles = IDLE_MS * CYCLES_PER_MS;
    let start = clock.now_cycles();
    let mut last_rx = start;
    let mut was_open = false;
    let mut idle_off = IdleOff::new(start, IDLE_OFF_CYCLES);
    let mut buf = [0u8; DATA_PACKET_BYTES];

    loop {
        clock.kick();
        device.poll();
        let now = clock.now_cycles();
        idle_off.advance(now);

        // The port is open only while configured AND the host holds DTR; a close drops a partial
        // frame (the sequence state stays). The state is read on its own: `poll` is true only on an
        // event, so it must not gate this.
        let open = runtime::port_open(device.state() == State::Configured, device.dtr());
        if runtime::port_closed(was_open, open) {
            link.reset();
        }
        was_open = open;

        // Reborrow the engine as the handler for this pass; `acting` records a RESET or OFF reply.
        let mut acting = Acting { engine: &mut *engine, pending: None };
        if let Some(n) = device.read(&mut buf) {
            last_rx = now;
            let mut served = false;
            link.receive(&buf[..n], &mut frame_crc, &mut acting, |reply| {
                served = true;
                send_all(&mut device, clock, &mut key, &port_a, reply);
            });
            if served {
                idle_off.seen_request(now); // a valid request answered: restart the 30-minute count
            }
        } else if now.wrapping_sub(last_rx) >= idle_cycles {
            last_rx = now;
            link.idle(&mut frame_crc, &mut acting, |reply| {
                send_all(&mut device, clock, &mut key, &port_a, reply);
            });
        }
        let pending = acting.pending;
        engine.run_commit(); // an accepted COMMIT: its reply left the port above

        poll_power_key(&mut key, &port_a, now);
        if idle_off.expired() {
            port_a.release_power_hold(); // 30 minutes with no valid request: switch off
        }
        match pending {
            // The reply left the port above (send_all drains it) before the action runs.
            Some(Action::Reset) => cortex_m::peripheral::SCB::sys_reset(),
            Some(Action::PowerOff) => port_a.release_power_hold(),
            None => {}
        }
    }
}
