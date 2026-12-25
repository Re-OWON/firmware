//! Console domain handler: SPI0 / SPI1 flash and FPGA reload (cold: memory.x slow block by module pattern).
use crate::console_cmd::probe::image_loaded;
use crate::pass::battery::BatterySource;
use crate::pass::image::reload_image;
use crate::pass::state::{AcqState, FileState, PowerState, Time, UiState, Work};
use crate::pass::take_run::scan_gate_now;
use crate::{Hw, acquire, config_flash, drive_flash, gpio, msc, nor};
use console::{FlashCmd, Line, S1wData};

/// Console lines of the flash chips and the FPGA image: SREAD?, SPI1 id / CRC / bus / erase / write, RELOAD.
#[inline(never)]
pub(super) fn console_flash(
    out: &mut Line,
    cmd: FlashCmd<'_>,
    hw: &mut Hw,
    w: &mut Work<'_>,
    power: &mut PowerState,
) {
    let Work { acq, ui, usb, files, pending } = w;
    match cmd {
        #[cfg(feature = "debug-cmds")]
        // Read-only 128 B of the USB drive flash (host fsck copy over the console)
        FlashCmd::SectorRead { sector, page } => {
            sread_reply(out, &mut usb.disk, hw.flash.as_ref().ok(), &hw.port_a, sector, page);
        }
        FlashCmd::Spi1Id => out.say(console::reply::flash::s1id(hw.spi1.read_id(&hw.gpiob))),
        FlashCmd::Spi1Crc { len, .. } if len > 0x40_0000 => {
            out.say(console::reply_lit(console::lit!(b"ERR len > 400000")));
        }
        // a range that ends past the chip would read wrapped or erased bytes: refused, no CRC
        FlashCmd::Spi1Crc { addr: address, len, .. }
            if address.checked_add(len).is_none_or(|end| end > fpgamap::image::SPI1_SIZE) =>
        {
            out.say(console::reply_lit(console::lit!(b"ERR end > 200000")));
        }
        FlashCmd::Spi1Crc { addr: address, len, expected } => {
            pending.loop_exempt = true; // FWA-31: the chunked read holds its pass (as S1E)
            spi1_crc_reply(out, hw, power, (address, len), expected);
        }
        FlashCmd::Spi1Erase(address) => {
            pending.loop_exempt = true;
            spi1_erase_reply(out, hw, power, address);
        }
        FlashCmd::Spi1Write { addr: address, data } => {
            pending.loop_exempt = true;
            spi1_write_reply(out, hw, power, address, data);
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

/// `S1CRC? <address> <len> [<expected>]`: CRC32 of a SPI1 range; a covering one that is as expected
/// closes the slot-A window.
fn spi1_crc_reply(
    out: &mut Line,
    hw: &mut Hw,
    power: &mut PowerState,
    (address, len): (u32, u32),
    expected: Option<u32>,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let crc = hw.spi1.read_crc32(&hw.gpiob, address, len, &mut kick);
    power.slot_a_window.crc(address, len, crc, expected, || {
        let mut head = [0; fpgamap::image::HEADER_BYTES];
        hw.spi1.read(&hw.gpiob, 0, &mut head);
        fpgamap::image::header_erased(&head)
    });
    out.say(console::reply::flash::s1crc(crc));
}

/// `S1E <address>`: one block erase, gated at the battery floor.
fn spi1_erase_reply(out: &mut Line, hw: &mut Hw, power: &mut PowerState, address: u32) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let floor = app::low_battery::flash_floor(
        BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: power.battery_force }.mv(),
    );
    match floor {
        Err(low) => low_battery_reply(out, "S1E", low),
        // recovery refused (`bus busy`) unless 0x49 == 1 x20 or the floating bus is quiet
        Ok(()) => {
            let r = hw.spi1.erase_block(
                &hw.gpiob,
                address,
                &mut || fpgamap::image::ready_word(&mut hw.fpga),
                &mut kick,
            );
            // recovery an erase that reached the flash opens the slot-A window (refusals before the bus did not)
            if r.as_ref().err().is_none_or(config_flash::Spi1Error::reached_flash) {
                power.slot_a_window.erase(address, hw.uptime.ms32());
            }
            spi1_result_reply(out, "S1E", r);
        }
    }
}

/// `S1W <address> <data>`: one page line of the image write.
/// No battery check here on purpose: the flash tool erases every block of the image first (the
/// image is already invalid then), so a refusal in the middle of programming would only guarantee
/// a broken image, and one unaveraged reading near the floor would fail runs at random. The floor
/// gates S1E.
fn spi1_write_reply(
    out: &mut Line,
    hw: &mut Hw,
    power: &mut PowerState,
    address: u32,
    data: S1wData<'_>,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    // recovery the same bus gate as S1E, per page line
    let r = hw.spi1.program(
        &hw.gpiob,
        address,
        data.decode(&mut [0; console::S1W_MAX]),
        &mut || fpgamap::image::ready_word(&mut hw.fpga),
        &mut kick,
    );
    if r.is_ok() {
        power.slot_a_window.program(hw.uptime.ms32()); // recovery activity keeps the open window alive
    }
    spi1_result_reply(out, "S1W", r);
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
    // the gate first: a refusal writes no register and changes nothing; RELOAD under STOP runs
    // (the reload ends the held record, the restart is running)
    if let Some(busy) = scan_gate_now(app::scangate::ScanEntry::Reload, acq, &mut hw.fpga) {
        return out.say(console::reply::record::err("RELOAD", &super::scan_busy_text(busy)));
    }
    let (reloaded, outcome) = reload_image(hw, acq, ui, files, target);
    out.say(console::reply::screen::reload(match reloaded {
        fpgamap::image::Reloaded::NoTrigger => Err("no trigger"),
        fpgamap::image::Reloaded::Dead => Err("no image answers"),
        fpgamap::image::Reloaded::Loaded => Ok((
            target.name(),
            image_loaded(&fpgamap::image::Loaded::read(&mut hw.fpga)),
            match outcome {
                acquire::Outcome::Started => console::reply::screen::ReloadAcq::Started,
                acquire::Outcome::NoCal => console::reply::screen::ReloadAcq::NoCal,
                acquire::Outcome::NotClean { .. } | acquire::Outcome::ScanDue => {
                    console::reply::screen::ReloadAcq::Refused
                }
            },
        )),
    }));
}

/// S1E / S1W reply: `<cmd> ok` | `<cmd> ERR bus busy...` (recovery, fpgamap::spi1bus::Busy) | `<cmd> ERR <error>`.
// Cold (console path): placed by the module pattern of fw/memory.x.
#[inline(never)]
pub(crate) fn spi1_result_reply(out: &mut Line, cmd: &str, r: Result<(), config_flash::Spi1Error>) {
    use console::reply::flash::{Spi1Result, spi1_result};
    match r {
        Ok(()) => out.say(spi1_result(cmd, Spi1Result::Ok)),
        Err(config_flash::Spi1Error::BusBusy(b)) => {
            out.say(spi1_result(cmd, Spi1Result::BusBusy(&b)));
        }
        Err(config_flash::Spi1Error::Refused) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("Refused", None)));
        }
        Err(config_flash::Spi1Error::NoChip(id)) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("NoChip", Some(id))));
        }
        Err(config_flash::Spi1Error::Nor(nor::NorError::WriteEnable)) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("WriteEnable", None)));
        }
        Err(config_flash::Spi1Error::Nor(nor::NorError::Timeout)) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("Timeout", None)));
        }
    }
}

const _: () = assert!(
    console::SREAD_SECTORS as usize * drive_flash::SECTOR_SIZE == drive_flash::CAPACITY as usize
);

/// `SREAD? <sector> <page>` reply: 128 B of the SPI0 flash read through the msc block lend (refused while
/// a drive transfer runs or the drive is off), `SREAD s <sector> p <page> n 128 <hex> crc <crc32 of the 128 B>`. Read only.
#[inline(never)]
pub(crate) fn sread_reply(
    out: &mut Line,
    disk: &mut msc::Disk,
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
        Some(flash) => match disk.lend(|block| {
            let data = &mut block[..console::SREAD_PAGE];
            flash.read(port, address, data).map(|()| {
                out.say(sread(Sread::Page {
                    sector,
                    page,
                    data,
                    crc: scope_core::crc::crc32(0, data),
                }));
            })
        }) {
            None => out.say(sread(Sread::DriveBusy)),
            Some(Err(_)) => out.say(sread(Sread::ReadFailed)),
            Some(Ok(r)) => r,
        },
    }
}

/// The console refusal of a flash write below the floor: `[<command> ]ERR low battery <mV> mV < <floor>` or
/// `[<command> ]ERR battery unreadable`.
// Cold (console path): placed by the module pattern of fw/memory.x.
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
