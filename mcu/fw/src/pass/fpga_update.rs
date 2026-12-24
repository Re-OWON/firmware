//! The end of an update at start (`files::package::finish_update`) on the scope's hardware: the
//! configuration flash, the battery floor, the page on the screen. It runs before USB attaches and
//! before the main loop, so neither the host, the console, the power key nor the auto power-off can
//! reach a half-written slot; the watchdog is served by the kick.
use crate::pass::battery::{BatterySource, set_update_flag};
use crate::pass::state::{PowerState, Store, Time, UiState};
use crate::spi1_flash::Spi1Error;
use crate::{Hw, clock, msc, status_page};
use app::flashwin::last_image_runs;
use files::fpga_update::{ConfigFlash, Step, Update, WriteError};
use files::package::{Finish, finish_update};
use fpgamap::image::read_ready;
use ui::update_page::Page;

/// The page stays this long before the power hold is released, and the power has as long to go.
const DONE_MS: u32 = 3000;
/// The page changes in steps of this many percent: a sweep takes longer than the sector it reports.
const PERCENT_STEP: u32 = 5;

struct Board<'a> {
    fpga: &'a mut crate::Fpga,
    #[cfg_attr(test, allow(dead_code))] // host: no double (LCD band upload over DMA)
    dma: &'a mut crate::dma::Dma,
    spi1: &'a crate::spi1_flash::Spi1Flash,
    gpiob: &'a crate::ports::PortB,
    battery: BatterySource<'a>,
    #[cfg_attr(test, allow(dead_code))]
    ui: &'a mut UiState,
    clock: clock::Clock,
    kick: &'a mut dyn FnMut(),
    shown: Option<Page>,
}

impl Board<'_> {
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    fn page(&mut self, page: Page) {
        if self.shown.replace(page) == Some(page) {
            return;
        }
        #[cfg(not(test))]
        {
            let mut redraw = ui::sweep::Redraw::default();
            redraw.request();
            let io = crate::pass::screen::BandHw {
                fpga: &mut *self.fpga,
                dma: &mut *self.dma,
                clock: self.clock,
            };
            crate::pass::screen::sweep_finish(
                &mut self.ui.sweep,
                &mut redraw,
                self.ui.frame,
                &mut |f| ui::update_page::draw(f, page),
                io,
                crate::display::BACKLIGHT_MAX / 2,
            );
        }
        (self.kick)();
    }

    fn wait(&mut self, ms: u32) {
        for _ in 0..ms {
            cortex_m::asm::delay(clock::CYCLES_PER_MS);
            (self.kick)();
        }
    }
}

fn result(done: Result<(), Spi1Error>) -> Result<(), WriteError> {
    done.map_err(|e| match e {
        Spi1Error::Refused | Spi1Error::NoChip(_) | Spi1Error::BusBusy(_) => WriteError::NotStarted,
        Spi1Error::WriteEnable | Spi1Error::Timeout => WriteError::Failed,
    })
}

impl ConfigFlash for Board<'_> {
    fn crc(&mut self, address: u32, len: u32) -> u32 {
        self.spi1.read_crc32(self.gpiob, address, len, self.kick)
    }
    fn read(&mut self, address: u32, buf: &mut [u8]) {
        self.spi1.read(self.gpiob, address, buf);
    }
    fn erase(&mut self, address: u32) -> Result<(), WriteError> {
        result(self.spi1.erase_block(self.gpiob, address, &mut || read_ready(self.fpga), self.kick))
    }
    fn program(&mut self, address: u32, data: &[u8]) -> Result<(), WriteError> {
        result(self.spi1.program(
            self.gpiob,
            address,
            data,
            &mut || read_ready(self.fpga),
            self.kick,
        ))
    }
    fn battery_ok(&mut self) -> bool {
        let BatterySource { adc, gpiob, force } = self.battery;
        app::low_battery::flash_floor(BatterySource { adc, gpiob, force }.mv()).is_ok()
    }
    fn show(&mut self, step: Step, percent: u32) {
        let percent = percent / PERCENT_STEP * PERCENT_STEP;
        self.page(match step {
            Step::CheckFile => Page::CheckFile(percent),
            Step::WriteB => Page::WriteSpare(percent),
            Step::WriteA => Page::WriteMain(percent),
        });
    }
}

/// Write the FPGA part of the update file when this app came from it. After a write the scope
/// switches off, because power-on loads the new image; it returns when the power stays or nothing
/// was written. The result is for `report`; true = the update flag was still armed: the bootloader
/// disarms it after an update, so it refused the file or found none. It is disarmed here, else every
/// later start would check the same file again.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn finish(
    hw: &mut Hw,
    ui: &mut UiState,
    disk: &mut msc::Disk<'static>,
) -> (Finish, bool) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let armed = status_page::flag() == status_page::Flag::Armed;
    if armed {
        // a flag that stays armed only repeats the check and the note at the next start
        let _ = set_update_flag(disk, false, &mut kick);
    }
    let mut drive_kick = Time::new(hw.clock, &hw.uptime).kick();
    let mut board = Board {
        fpga: &mut hw.fpga,
        dma: &mut hw.dma,
        spi1: &hw.spi1,
        gpiob: &hw.gpiob,
        battery: BatterySource { adc: &hw.battery, gpiob: &hw.gpiob, force: None },
        ui,
        clock: hw.clock,
        kick: &mut kick,
        shown: None,
    };
    let done = finish_update(
        &mut Store::new(&hw.flash, &hw.port_a).drive(&mut drive_kick, disk),
        status_page::app_record(),
        &mut board,
    );
    if done == Finish::Ours(Update::Written) {
        board.page(Page::Done);
        board.wait(DONE_MS);
        hw.port_a.release_power_hold();
        board.wait(DONE_MS);
    }
    (done, armed)
}

/// The note of `finish`. With slot A open after a restart the power key and the auto power-off are
/// refused, without a time limit, until the slot is repaired (`app::flashwin`): the power KEY then restarts the unit
/// (the update step runs again), the auto power-off stays refused. The running FPGA is the way to repair it. After a power-on they work (`last_image_runs`). The low-battery switch-off
/// is not refused.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(crate) fn report(
    (done, armed): (Finish, bool),
    hw: &mut Hw,
    ui: &mut UiState,
    power: &mut PowerState,
) {
    use ui::note::FpgaUpdate;
    let why = match done {
        Finish::Absent if armed => FpgaUpdate::NoFile,
        Finish::Kept if armed => FpgaUpdate::Refused,
        Finish::Absent | Finish::Kept | Finish::Busy | Finish::Ours(Update::Equal) => return,
        Finish::Ours(Update::Written) => FpgaUpdate::Written,
        Finish::Ours(Update::WrongImage) => FpgaUpdate::OtherApp,
        Finish::Ours(Update::Damaged) => FpgaUpdate::Damaged,
        Finish::Ours(Update::BatteryLow) => FpgaUpdate::BatteryLow,
        Finish::Ours(Update::Failed) => FpgaUpdate::NotWritten,
        Finish::Ours(Update::SlotAOpen) => {
            let last_runs = last_image_runs(hw.reset_flags, read_ready(&mut hw.fpga) == 1);
            power.slot_a_window.image_missing(last_runs);
            if last_runs { FpgaUpdate::Broken } else { FpgaUpdate::Missing }
        }
    };
    ui.note.fpga_update(hw.uptime.ms32(), why);
}
