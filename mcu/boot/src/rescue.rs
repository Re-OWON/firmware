//! Rescue mode (variant R): the user drive as USB mass storage, no app needed. The host copies
//! REOWON.UPP onto it; once the drive has been quiet for a moment and holds a good package that is
//! new (`host_brought_package`), the package is flashed and the unit restarts. The copy
//! itself is the only write to the drive.
//! Beside the drive the bootloader's own rescue is a serial port: rows with a RAM loader image and
//! its start (`boot::load`).
//! In the installer the file is a vendor `Scope.upp`, and the original bootloader is told to
//! install it. In the restorer it is a file the way back needs, or a file for the bootloader in
//! place.

use crate::chip::Hardware;
use crate::clock::{Clock, SYSCLK_HZ};
use crate::drive_flash::{BITS_PER_SECOND, SECTOR_SIZE, SpiFlash};
use crate::gpio::{PinMode, PortA};
use crate::ports::PortB;
use crate::power::PowerKey;
use crate::run::Drive;
#[cfg(feature = "restore")]
use boot::restore::{check, host_brought_package, update};
#[cfg(feature = "install")]
use boot::vendor_package::{check, host_brought_package, update};
use boot::{ReadOnly, layout::APP_MAX};
#[cfg(not(feature = "swap"))]
use boot::{
    load::{Load, PACKET_BYTES, Port},
    package::check,
    update::{host_brought_package, update},
};
use drivers::msc::Disk;
use gd32f3::gd32f303 as pac;
#[cfg(not(feature = "swap"))]
use settings::loader_image;
use usb_device::prelude::{StringDescriptors, UsbDeviceBuilder, UsbDeviceState, UsbVidPid};
#[cfg(not(feature = "swap"))]
use usbd_serial::CdcAcmClass;
use usbmsc::subclass::scsi::Scsi;

static USBD: usbd::Peripheral<usbd::ChipHardware> =
    usbd::Peripheral::on_chip(drivers::clock::enable_usb_clock, drivers::clock::usb_startup_delay);

/// The USB product: the app is 0x1235, the RAM loader 0x1236. The installer and the restorer are
/// apps with the drive only.
const PRODUCT_ID: u16 = if cfg!(feature = "swap") { 0x1235 } else { 0x1237 };

/// D+ pull-up switch PB1: high = off, low = attached.
const PULL_UP: u8 = 1;
/// The host has written and then left the drive alone this long: look for a package.
const QUIET_CYCLES: u32 = 3 * SYSCLK_HZ;

// The check of a package reads the file with the drive attached and the bus events not served.
// Two reads of the longest one stay below 1 s on the wire, a pause a PC waits out: the drive stays
// attached, and a file that is no package costs the PC nothing.
const _: () = assert!(2 * 8 * (APP_MAX as u64) < BITS_PER_SECOND as u64);

#[cfg(not(feature = "swap"))]
struct Serial<'a>(CdcAcmClass<'a, usbd::UsbBus<usbd::ChipHardware>>);

#[cfg(not(feature = "swap"))]
impl Port for Serial<'_> {
    fn read(&mut self, packet: &mut [u8; PACKET_BYTES]) -> usize {
        self.0.read_packet(packet).unwrap_or(0)
    }
    fn write(&mut self, packet: &[u8]) -> bool {
        self.0.write_packet(packet).is_ok()
    }
}

/// The RAM the image is linked for.
#[cfg(not(feature = "swap"))]
fn loader_ram() -> &'static mut [u8; loader_image::MAX_LEN] {
    // SAFETY: LINK_ADDR..LINK_ADDR + MAX_LEN is free RAM (link.x asserts that the statics end below
    // it and the stack stays above); called once, by `run`, which never returns.
    unsafe { &mut *(loader_image::LINK_ADDR as *mut [u8; loader_image::MAX_LEN]) }
}

pub fn run(
    mut chip: Hardware,
    flash: Option<SpiFlash>,
    port_a: &PortA,
    port_b: PortB,
    rcu: &pac::RCU,
    clock: Clock,
    block: &mut [u8; SECTOR_SIZE],
) -> ! {
    rcu.apb2en.modify(|_, w| w.pben().set_bit());
    port_b.set_pins(1 << PULL_UP);
    port_b.set_mode(PULL_UP, PinMode::OutputPushPull50MHz);

    // Before the host gets the drive: a package left on it is not one the host brings.
    let mut seen = flash.as_ref().and_then(|flash| {
        check(&mut chip, &mut ReadOnly(Drive { flash, port: port_a }), block).ok()
    });

    let mut transport = [0u8; 512];
    let bus = usbd::UsbBus::new(&USBD);
    let scsi = Scsi::new(&bus, 64, 0, &mut transport[..]);
    let builder = UsbDeviceBuilder::new(&bus, UsbVidPid(0x5345, PRODUCT_ID));
    #[cfg(not(feature = "swap"))]
    let (builder, mut serial, mut load) = (
        builder.composite_with_iads(),
        Serial(CdcAcmClass::new(&bus, PACKET_BYTES as u16)),
        Load::new(loader_ram()),
    );
    let (Ok(mut scsi), Ok(builder)) = (
        scsi,
        builder.strings(&[StringDescriptors::default()
            .manufacturer("Re:OWON")
            .product("HDS307S rescue")
            .serial_number("RESCUE")]),
    ) else {
        cortex_m::peripheral::SCB::sys_reset()
    };
    let mut device = builder.build();
    let mut disk = Disk::new(block);
    let mut key = PowerKey::new();
    let mut written = None;
    cortex_m::asm::delay(SYSCLK_HZ / 10); // the host sees the detach
    port_b.clear_pins(1 << PULL_UP);

    loop {
        // No interrupt: the bus events are latched here and from every flash wait of a sector
        // write.
        let mut service = || {
            clock.kick();
            USBD.on_interrupt();
        };
        service();
        device.poll(&mut [
            &mut scsi,
            #[cfg(not(feature = "swap"))]
            &mut serial.0,
        ]);
        // Not Configured (suspend, bus reset, cable out) inside a command the transport keeps: it
        // fails once, the PC sends the whole command again. `abort` alone forgets the progress, the
        // rest of a WRITE would go to the command's first blocks.
        let configured = device.state() == UsbDeviceState::Configured;
        if configured {
            disk.attached();
        } else {
            disk.unplugged();
            #[cfg(not(feature = "swap"))]
            load.unplugged();
        }
        let mut called = false;
        let _ = scsi.poll_command(|command| {
            called = true;
            disk.handle(command, flash.as_ref(), port_a, &mut service)
        });
        if !called || !configured {
            disk.abort();
        }
        let now = clock.now_cycles();
        key.poll(port_a, now);
        if disk.take_host_write() {
            written = Some(now);
        }
        #[cfg(not(feature = "swap"))]
        if let Some(entry) = load.poll(&mut serial, &mut chip, written.is_none() && !disk.busy()) {
            port_b.set_pins(1 << PULL_UP);
            crate::start::jump_loader(entry);
        }
        let (Some(since), Some(flash)) = (written, flash.as_ref()) else { continue };
        if now.wrapping_sub(since) < QUIET_CYCLES {
            continue;
        }
        let flashed = disk.lend(|block| {
            let mut source = ReadOnly(Drive { flash, port: port_a });
            if !host_brought_package(&mut chip, &mut source, &mut seen, block) {
                return false;
            }
            port_b.set_pins(1 << PULL_UP);
            // After a failed write the restart finds an app that is not valid and tries the file
            // again; the installer and the restorer start from the top.
            let _ = update(&mut chip, &mut source, block);
            true
        });
        match flashed {
            Some(true) => cortex_m::peripheral::SCB::sys_reset(),
            Some(false) => written = None,
            None => {} // a command is running: next pass
        }
    }
}
