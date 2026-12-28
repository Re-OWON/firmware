//! Rescue mode: a USB serial port that takes a RAM loader image and starts it (`loader_port`), no
//! app needed. Nothing here writes to the screen: after a cold start it is dark (the FPGA starts
//! with the backlight off), after a restart of this chip alone the FPGA runs on and shows the last
//! picture and backlight. The light of the Run/Stop key changes between red and green about once a
//! second, and stays red for the loader. The power key switches the unit off.

use crate::chip::Hardware;
use crate::clock::{Clock, SYSCLK_HZ};
use crate::gpio::{PinMode, PortA};
use crate::loader_port::LoaderPort;
use crate::ports::{Light, PortB, RunLight};
use crate::power::PowerKey;
use gd32f3::gd32f303 as pac;
use usb_device::prelude::{StringDescriptors, UsbDeviceBuilder, UsbDeviceState, UsbVidPid};

static USBD: usbd::Peripheral<usbd::ChipHardware> =
    usbd::Peripheral::on_chip(drivers::clock::enable_usb_clock, drivers::clock::usb_startup_delay);

/// The USB product: the app is 0x1235, the RAM loader 0x1236.
const PRODUCT_ID: u16 = 0x1237;

/// D+ pull-up switch PB1: high = off, low = attached.
const PULL_UP: u8 = 1;

/// The bit of the cycle counter that picks the colour of the light: 0.56 s each at 120 MHz.
const LIGHT_BIT: u32 = 1 << 26;

/// The PC sees no device from here on (the clock of port B is on).
fn detach(port_b: &PortB) {
    port_b.set_pins(1 << PULL_UP);
    port_b.set_mode(PULL_UP, PinMode::OutputPushPull50MHz);
}

pub fn run(mut chip: Hardware, port_a: &PortA, port_b: &PortB, rcu: &pac::RCU, clock: Clock) -> ! {
    let light = RunLight::take(port_b, rcu, Light::Red);
    detach(port_b);

    let bus = usbd::UsbBus::new(&USBD);
    let mut loader = LoaderPort::new(&bus);
    let builder = UsbDeviceBuilder::new(&bus, UsbVidPid(0x5345, PRODUCT_ID)).composite_with_iads();
    let Ok(builder) = builder.strings(&[StringDescriptors::default()
        .manufacturer("Re:OWON")
        .product("HDS307S rescue")
        .serial_number("RESCUE")])
    else {
        cortex_m::peripheral::SCB::sys_reset()
    };
    let mut device = builder.build();
    let mut key = PowerKey::new();
    cortex_m::asm::delay(SYSCLK_HZ / 10); // the host sees the detach
    port_b.clear_pins(1 << PULL_UP);

    loop {
        clock.kick();
        USBD.on_interrupt(); // no interrupt is enabled: the bus events are latched here
        device.poll(&mut [loader.class()]);
        let now = clock.now_cycles();
        key.poll(port_a, now);
        light.set(port_b, if now & LIGHT_BIT == 0 { Light::Red } else { Light::Green });
        let configured = device.state() == UsbDeviceState::Configured;
        if let Some(entry) = loader.poll(configured, &mut chip) {
            port_b.set_pins(1 << PULL_UP);
            light.set(port_b, Light::Red);
            crate::start::jump_loader(entry);
        }
    }
}
