//! Console domain handler: SPI0 / SPI1 flash and FPGA reload (cold: memory.x slow block by module pattern).
use crate::console_cmd::probe::image_loaded;
use crate::pass::acq::image_loaded_start;
use crate::pass::battery::BatterySource;
use crate::pass::image::{image_features, load_image};
use crate::pass::selfcal::selfcal_cancel;
use crate::pass::shadow::{scan_gate_now, scan_preempt};
use crate::pass::state::{AcqState, FileState, PowerState, Time, UiState, UsbState, Work};
use crate::{Hw, acquire, fpga_reload, gpio, msc, spi_flash, spi1_flash};
use console::{FlashCmd, Line};

/// What follows the reload sequence: the image that answers is read, which sets the write gate of the bus, and the
/// state that lives in the FPGA is written again. On an image that is not this fw's the bus drops every write but those of
/// the image message (`fpgamap::image::Gated`), so nothing here and no job that was running needs its own check.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn after_reload(
    fpga: &mut crate::Fpga,
    dmm: &mut crate::dmm_link::DmmLink,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    reloaded: fpgamap::image::Reloaded,
    ms: u32,
) -> acquire::Outcome {
    let fresh = reloaded == fpgamap::image::Reloaded::Loaded;
    if fresh {
        load_image(&mut ui.image, &mut ui.redraw, fpga); // image state once per image load
        image_features(acq);
        // fresh REF layer, generator off (a fresh configuration = output on): image_loaded_start below
        // new configuration: power-up phase; the stored phase after its check
        acq.acquire.engine.forget_phase();
        // the chip lost its power with the image: an open DMM starts again with the function and range it had (the
        // image is not this fw's: the gate drops the power write, the DMM stays as it is)
        let restart = if dmm.is_open() && acquire::scope_image(fpga) {
            ui.dmm_ui.restart_after_reload()
        } else {
            None
        };
        dmm.image_loaded(fpga, restart, ms);
        // a running arbitrary-wave file load ends like an abort (the table restarts with the image)
        crate::pass::files::arb_reload_end(fpga, acq, ui, files, ms);
    } else if reloaded == fpgamap::image::Reloaded::Dead {
        load_image(&mut ui.image, &mut ui.redraw, fpga); // missing (no image answers until a power cycle)
    }
    // Every register may be at its power-up value: palette + overlay, then the acquisition (the
    // same image after NoTrigger restarts as it was; nothing starts on a dead FPGA).
    ui.redraw.request();
    image_loaded_start(acq, &mut files.ref_io, fpga, fresh)
}

/// The one reload of the running app: ends what runs on the loaded image, loads the image of `target` through its trigger
/// (offset 0, or slot B), then `after_reload`. The caller asked `scan_gate_now` first and marks the pass exempt. At most
/// fpgamap::image::RETURN_MS, with a watchdog kick every millisecond.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn reload_image(
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    target: fpgamap::image::Target,
) -> (fpgamap::image::Reloaded, acquire::Outcome) {
    // the shadow run ends before acq_setup is replaced by the restart below (its restore needs the setup and the old image)
    scan_preempt(&mut hw.fpga, &mut acq.shadow, &mut acq.shadow_loop);
    // The loaded image is unknown until Loaded + a started acquisition: no measure-window access.
    selfcal_cancel(&mut hw.fpga, acq, ui, &files.saver.saved.selfcal); // before the restart
    // a sleep-current test ends on the image it runs on (its row goes back to 0, "ABORTED")
    if ui.sleeptest.active() {
        crate::pass::timers::sleeptest_pass(ui, hw.uptime.ms() as u32, &mut hw.fpga, true);
    }
    // the last measure results and a running autoset go with the image (after_reload)
    let reloaded = fpga_reload::reload(
        &mut hw.fpga,
        &hw.gpiob,
        &mut hw.dma,
        target,
        &mut Time::new(hw.clock, &hw.uptime).kick(),
    );
    let outcome =
        after_reload(&mut hw.fpga, &mut hw.dmm, acq, ui, files, reloaded, hw.uptime.ms() as u32);
    (reloaded, outcome)
}

/// Console lines of the flash chips and the FPGA image: SREAD?, SPI1 id / CRC / bus / erase / write, RELOAD.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_flash(
    out: &mut Line,
    cmd: FlashCmd,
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
        FlashCmd::Spi1Crc(_, len) if len > 0x40_0000 => {
            out.say(console::reply_lit(console::lit!(b"ERR len > 400000")));
        }
        FlashCmd::Spi1Crc(address, len) => spi1_crc_reply(out, hw, power, address, len),
        FlashCmd::Spi1Erase(address) => {
            pending.loop_exempt = true;
            spi1_erase_reply(out, hw, power, address);
        }
        FlashCmd::Spi1Write(address) => {
            pending.loop_exempt = true;
            spi1_write_reply(out, hw, usb, power, address);
        }
        FlashCmd::Reload(slot_b) => {
            pending.loop_exempt = true;
            reload_reply(out, hw, acq, ui, files, slot_b);
        }
        #[cfg(not(feature = "debug-cmds"))]
        _ => {} // the debug set (debug-cmds): never parsed in this build (console/Cargo.toml)
    }
}

/// `S1C <address> <len>`: CRC32 of a SPI1 range; the covering CRC closes the recovery slot-A window.
#[cfg_attr(target_os = "none", optimize(size))]
fn spi1_crc_reply(out: &mut Line, hw: &mut Hw, power: &mut PowerState, address: u32, len: u32) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let crc = hw.spi1.read_crc32(&hw.gpiob, address, len, &mut kick);
    // recovery the covering CRC closes the slot-A window when the slot has its header
    power.slot_a_window.crc(address, len, || {
        let mut head = [0; fpgamap::image::HEADER_BYTES];
        hw.spi1.read(&hw.gpiob, 0, &mut head);
        fpgamap::image::header_erased(&head)
    });
    out.say(console::reply::flash::s1crc(crc));
}

/// `S1E <address>`: one block erase, gated at the battery floor.
#[cfg_attr(target_os = "none", optimize(size))]
fn spi1_erase_reply(out: &mut Line, hw: &mut Hw, power: &mut PowerState, address: u32) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let floor = app::low_battery::flash_floor(
        BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: power.battery_force }.mv(),
    );
    match floor {
        Err(low) => low_battery_reply(out, "S1E ", low),
        // recovery refused (`bus busy`) unless 0x49 == 1 x20 or the floating bus is quiet
        Ok(()) => {
            let r = hw.spi1.erase_block(
                &hw.gpiob,
                address,
                &mut || fpgamap::image::read_ready(&mut hw.fpga),
                &mut kick,
            );
            // recovery an erase that reached the flash opens the slot-A window (refusals before the bus did not)
            if !matches!(
                r,
                Err(spi1_flash::Spi1Error::Refused
                    | spi1_flash::Spi1Error::NoChip(_)
                    | spi1_flash::Spi1Error::BusBusy(_))
            ) {
                power.slot_a_window.erase(address, hw.uptime.ms() as u32);
            }
            spi1_result_reply(out, "S1E", r);
        }
    }
}

/// `S1W <address>`: one page line of the image write.
/// No battery check here on purpose: the flash tool erases every block of the image first (the
/// image is already invalid then), so a refusal in the middle of programming would only guarantee
/// a broken image, and one unaveraged reading near the floor would fail runs at random. The floor
/// gates S1E.
#[cfg_attr(target_os = "none", optimize(size))]
fn spi1_write_reply(
    out: &mut Line,
    hw: &mut Hw,
    usb: &mut UsbState,
    power: &mut PowerState,
    address: u32,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let mut data = [0u8; console::S1W_MAX];
    let n = usb.console.payload(&mut data);
    // recovery the same bus gate as S1E, per page line
    let r = hw.spi1.program(
        &hw.gpiob,
        address,
        &data[..n],
        &mut || fpgamap::image::read_ready(&mut hw.fpga),
        &mut kick,
    );
    if r.is_ok() {
        power.slot_a_window.program(hw.uptime.ms() as u32); // recovery activity keeps the open window alive
    }
    spi1_result_reply(out, "S1W", r);
}

/// `RELOAD [B]`: the FPGA image from SPI1 slot A / B, then the acquisition restart.
#[cfg_attr(target_os = "none", optimize(size))]
fn reload_reply(
    out: &mut Line,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    files: &mut FileState,
    slot_b: bool,
) {
    // the gate first: a refusal writes no register and changes nothing; RELOAD under STOP runs
    // (the reload ends the held record, the restart is running)
    if let app::scangate::ScanGate::Refuse(why) = scan_gate_now(
        app::scangate::ScanEntry::Reload,
        acq.app.acq_setup(),
        acq.acquire.engine.record(),
        &mut hw.fpga,
    ) {
        return out.say(console::reply(why));
    }
    let target = if slot_b { fpgamap::image::Target::B } else { fpgamap::image::Target::A };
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
                acquire::Outcome::NotClean(..) => console::reply::screen::ReloadAcq::Refused,
            },
        )),
    }));
}

/// S1E / S1W reply: `<cmd> ok` | `<cmd> ERR bus busy...` (recovery, fpgamap::spi1bus::Busy) | `<cmd> ERR <error>`.
// Cold (console path): own section.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn spi1_result_reply(out: &mut Line, cmd: &str, r: Result<(), spi1_flash::Spi1Error>) {
    use console::reply::flash::{Spi1Result, spi1_result};
    match r {
        Ok(()) => out.say(spi1_result(cmd, Spi1Result::Ok)),
        Err(spi1_flash::Spi1Error::BusBusy(b)) => {
            out.say(spi1_result(cmd, Spi1Result::BusBusy(&b)));
        }
        Err(spi1_flash::Spi1Error::Refused) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("Refused", None)));
        }
        Err(spi1_flash::Spi1Error::NoChip(id)) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("NoChip", Some(id))));
        }
        Err(spi1_flash::Spi1Error::WriteEnable) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("WriteEnable", None)));
        }
        Err(spi1_flash::Spi1Error::Timeout) => {
            out.say(spi1_result(cmd, Spi1Result::Failed("Timeout", None)));
        }
    }
}

const _: () = assert!(
    console::SREAD_SECTORS as usize * spi_flash::SECTOR_SIZE == spi_flash::CAPACITY as usize
);

/// `SREAD? <sector> <page>` reply: 128 B of the SPI0 flash read through the msc block lend (refused while
/// a drive transfer runs or the drive is off), `SREAD s <sector> p <page> n 128 <hex> crc <crc32 of the 128 B>`. Read only.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn sread_reply(
    out: &mut Line,
    disk: &mut msc::Disk,
    flash: Option<&spi_flash::SpiFlash>,
    port: &gpio::PortA,
    sector: u16,
    page: u8,
) {
    use console::reply::flash::{Sread, sread};
    let address = u32::from(sector) * spi_flash::SECTOR_SIZE as u32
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
                    crc: fpgamap::crc::crc32(0, data),
                }));
            })
        }) {
            None => out.say(sread(Sread::DriveBusy)),
            Some(Err(_)) => out.say(sread(Sread::ReadFailed)),
            Some(Ok(r)) => r,
        },
    }
}

/// The console refusal of a flash write below the floor: `<prefix>ERR low battery <mV> mV < <floor>` or
/// `<prefix>ERR battery unreadable`.
// Cold (console path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn low_battery_reply(out: &mut Line, prefix: &str, low: app::low_battery::Low) {
    use console::reply::flash::LowBattery;
    out.say(console::reply::flash::low_battery(
        prefix,
        match low {
            app::low_battery::Low::Below(mv) => {
                LowBattery::Below { mv, floor_mv: app::low_battery::FLASH_MIN_READING_MV }
            }
            app::low_battery::Low::NoReading => LowBattery::NoReading,
        },
    ));
}
