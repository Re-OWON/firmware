//! Rescue mode (variant R): the user drive as USB mass storage, no app needed. The host copies
//! REOWON.UPP onto it; once the drive has been quiet for a moment and holds a good package that is
//! new (`host_brought_package`), the package is flashed and the unit restarts. The copy
//! itself is the only write to the drive.
//! In the installer the file is a vendor `Scope.upp`, and the original bootloader is told to install it. In the restorer it
//! is a file the way back needs, or a file for the bootloader in place.

use crate::chip::Hardware;
use crate::clock::{Clock, SYSCLK_HZ};
use crate::gpio::PortA;
use crate::ports::PortB;
use crate::run::{Drive, PowerKey};
use crate::spi_flash::{SECTOR_SIZE, SpiFlash};
use boot::ReadOnly;
#[cfg(feature = "restore")]
use boot::restore::{check, host_brought_package, update};
#[cfg(feature = "install")]
use boot::vendor_package::{check, host_brought_package, update};
#[cfg(not(feature = "swap"))]
use boot::{
    package::check,
    update::{host_brought_package, update},
};
use drivers::msc::Disk;
use gd32f3::gd32f303 as pac;
use usb_device::prelude::{StringDescriptors, UsbDeviceBuilder, UsbDeviceState, UsbVidPid};
use usbd_storage::subclass::scsi::Scsi;

static USBD: usbd::Peripheral<usbd::Mmio> =
    usbd::Peripheral::new(usbd::Mmio::new(enable_clock, startup_delay));

/// Same prescaler and reset sequence as the app (mcu/fw usb.rs `enable_clock`): 120 MHz / 2.5 = 48 MHz.
fn enable_clock() {
    // SAFETY: single-threaded, no interrupt: nothing else touches the RCU meanwhile.
    let rcu = unsafe { &*pac::RCU::ptr() };
    // SAFETY: 0b10 fits the 2-bit USBDPSC[1:0] field (PLL / 2.5).
    rcu.cfg0.modify(|_, w| unsafe { w.usbdpsc_1_0().bits(0b10).usbdpsc_2().clear_bit() });
    rcu.apb1en.modify(|_, w| w.usbden().set_bit());
    rcu.apb1rst.modify(|_, w| w.usbdrst().set_bit());
    rcu.apb1rst.modify(|_, w| w.usbdrst().clear_bit());
}

fn startup_delay() {
    cortex_m::asm::delay(240);
}

/// D+ pull-up switch PB1: high = off, low = attached.
const PULL_UP: u32 = 1;
const CFG_OUTPUT_PUSH_PULL_50MHZ: u32 = 0b0011;
/// The host has written and then left the drive alone this long: look for a package.
const QUIET_CYCLES: u32 = 3 * SYSCLK_HZ;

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
    port_b.set_pin_config(PULL_UP, CFG_OUTPUT_PUSH_PULL_50MHZ);

    // Before the host gets the drive: a package left on it is not one the host brings.
    let mut seen = flash.as_ref().and_then(|flash| {
        check(&mut chip, &mut ReadOnly(Drive { flash, port: port_a }), block).ok()
    });

    let mut transport = [0u8; 512];
    let bus = usbd::UsbBus::new(&USBD);
    let (Ok(mut scsi), Ok(builder)) = (
        Scsi::new(&bus, 64, 0, &mut transport[..]),
        UsbDeviceBuilder::new(&bus, UsbVidPid(0x5345, 0x1235)).strings(&[
            StringDescriptors::default()
                .manufacturer("Re:OWON")
                .product("HDS307S rescue")
                .serial_number("RESCUE"),
        ]),
    ) else {
        cortex_m::peripheral::SCB::sys_reset()
    };
    let mut device = builder.build();
    let mut toggles = usbd::ToggleReset::new(&USBD);
    let mut disk = Disk::new(block);
    let mut key = PowerKey::new();
    let mut written = None;
    cortex_m::asm::delay(SYSCLK_HZ / 10); // the host sees the detach
    port_b.clear_pins(1 << PULL_UP);

    loop {
        // No interrupt: the bus events are latched here and from every flash wait of a sector write.
        let mut service = || {
            clock.kick();
            USBD.on_interrupt();
        };
        service();
        device.poll(&mut [&mut toggles, &mut scsi]);
        // Not Configured (suspend, bus reset, cable out) inside a command the transport keeps: it fails once, the PC sends
        // the whole command again. `abort` alone forgets the progress, the rest of a WRITE would go to the command's first blocks.
        let configured = device.state() == UsbDeviceState::Configured;
        if configured {
            disk.attached();
        } else {
            disk.unplugged();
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
            // After a failed write the restart finds an app that is not valid and tries the file again;
            // the installer and the restorer start from the top.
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
