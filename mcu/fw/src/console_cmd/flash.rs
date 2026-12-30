//! Console domain handler: SPI0 / SPI1 flash and FPGA reload (cold: mcu/README.md, flash
//! placement).
use crate::console_cmd::probe::image_loaded;
use crate::pass::image::reload_image;
use crate::pass::state::{AcqState, FileState, Time, UiState, Work};
use crate::pass::take_run::scan_gate_now;
use crate::{Hw, acquire, drive_flash, gpio};
use console::{FlashCmd, Line};

/// Console lines of the flash chips and the FPGA image: SREAD?, SPI1 id / CRC, RELOAD.
#[inline(never)]
pub(super) fn console_flash(out: &mut Line, cmd: FlashCmd, hw: &mut Hw, w: &mut Work<'_>) {
    let Work { acq, ui, usb, files, pending } = w;
    match cmd {
        #[cfg(feature = "debug-cmds")]
        // Read-only 128 B of the USB drive flash (host fsck copy over the console)
        FlashCmd::SectorRead { sector, page } => {
            sread_reply(out, &mut usb.disk, hw.flash.as_ref().ok(), &hw.port_a, sector, page);
        }
        // not configured yet (or again): the FPGA may drive the bus of its flash, the pins stay
        // released
        FlashCmd::Spi1Id | FlashCmd::Spi1Crc { .. }
            if !fpgamap::image::read_ready(&mut hw.fpga) =>
        {
            out.say(console::reply_lit(console::lit!(b"ERR no image answers")));
        }
        FlashCmd::Spi1Id => out.say(console::reply::flash::s1id(hw.spi1.read_id(&hw.gpiob))),
        FlashCmd::Spi1Crc { len, .. } if len > 0x40_0000 => {
            out.say(console::reply_lit(console::lit!(b"ERR len > 400000")));
        }
        // a range that ends past the chip would read wrapped or erased bytes: refused, no CRC
        FlashCmd::Spi1Crc { addr: address, len }
            if address.checked_add(len).is_none_or(|end| end > fpgamap::image::SPI1_SIZE) =>
        {
            out.say(console::reply_lit(console::lit!(b"ERR end > 200000")));
        }
        FlashCmd::Spi1Crc { addr: address, len } => {
            pending.loop_exempt = true; // the chunked read holds its pass
            let mut kick = Time::new(hw.clock, &hw.uptime).kick();
            let crc = hw.spi1.read_crc32(&hw.gpiob, address, len, &mut kick);
            out.say(console::reply::flash::s1crc(crc));
        }
        FlashCmd::Reload(target) => {
            pending.loop_exempt = true;
            reload_reply(out, hw, acq, ui, files, target);
        }
        // no parser of this build makes these (console/Cargo.toml)
        #[cfg(not(feature = "debug-cmds"))]
        FlashCmd::SectorRead { .. } => {}
    }
}

/// `RELOAD [B]`: the FPGA image from SPI1 slot A / B, then the acquisition restart.
fn reload_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    target: fpgamap::image::Target,
) {
    use fpgamap::image::{NotLoadable, Reloaded, Target};
    // the gate first: a refusal writes no register and changes nothing; RELOAD under STOP runs (the
    // reload ends the held record, the restart is running)
    if let Some(busy) = scan_gate_now(app::scangate::ScanEntry::Reload, acq, &mut hw.fpga) {
        return out.say(console::reply::record::err("RELOAD", &super::scan_busy_text(busy)));
    }
    out.say(console::reply::screen::reload(match reload_image(hw, acq, ui, files, target) {
        Err(why) => Err(match (target, why) {
            (Target::A, NotLoadable::Empty) => "slot A empty",
            (Target::A, NotLoadable::Incomplete) => "slot A incomplete",
            (Target::B, NotLoadable::Empty) => "slot B empty",
            (Target::B, NotLoadable::Incomplete) => "slot B incomplete",
        }),
        Ok((Reloaded::NoTrigger, _)) => Err("no trigger"),
        Ok((Reloaded::Dead, _)) => Err("no image answers"),
        Ok((Reloaded::Loaded, outcome)) => Ok((
            target.name(),
            image_loaded(&fpgamap::image::Loaded::read(&mut hw.fpga)),
            match outcome {
                acquire::Outcome::Started => console::reply::screen::ReloadAcq::Started,
                acquire::Outcome::NoCal => console::reply::screen::ReloadAcq::NoCal,
                acquire::Outcome::NotClean { .. }
                | acquire::Outcome::ScanDue
                | acquire::Outcome::AdcDown(_) => console::reply::screen::ReloadAcq::Refused,
            },
        )),
    }));
}

const _: () = assert!(
    console::SREAD_SECTORS as usize * drive_flash::SECTOR_SIZE == drive_flash::CAPACITY as usize
);

/// `SREAD? <sector> <page>` reply: 128 B of the SPI0 flash read through the msc block lend (refused
/// while a drive transfer runs or the drive is off),
/// `SREAD s <sector> p <page> n 128 <hex> crc <crc32 of the 128 B>`. Read only.
#[inline(never)]
pub(crate) fn sread_reply(
    out: &mut Line,
    disk: &mut usb_disk::Disk,
    flash: Option<&drive_flash::SpiFlash>,
    port: &gpio::PortA,
    sector: u16,
    page: u8,
) {
    use console::reply::flash::{Sread, sread};
    let address = u32::from(sector) * drive_flash::SECTOR_SIZE as u32
        + u32::from(page) * console::SREAD_PAGE as u32;
    match flash {
        None => out.say(sread(Sread::NoFlash)),
        Some(flash) => match disk.lend().map(|block| {
            let data = &mut block[..console::SREAD_PAGE];
            flash.read(port, address, data).map(|()| {
                out.say(sread(Sread::Page { sector, page, data, crc: crc32::crc32(0, data) }));
            })
        }) {
            None => out.say(sread(Sread::DriveBusy)),
            Some(Err(_)) => out.say(sread(Sread::ReadFailed)),
            Some(Ok(r)) => r,
        },
    }
}

/// The console refusal of a flash write below the floor:
/// `[<command> ]ERR low battery <mV> mV < <floor>` or `[<command> ]ERR battery unreadable`.
// cold (console path): mcu/README.md, flash placement
#[inline(never)]
pub(crate) fn low_battery_reply(out: &mut Line, command: &str, low: app::low_battery::Low) {
    use console::reply::flash::LowBattery;
    out.say(console::reply::flash::low_battery(
        command,
        match low {
            app::low_battery::Low::Below(mv) => {
                LowBattery::Below { mv, floor_mv: app::low_battery::FLASH_MIN_READING_MV }
            }
            app::low_battery::Low::NoReading => LowBattery::NoReading,
        },
    ));
}
