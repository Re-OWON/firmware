//! The menu's About / Upgrade effects and the update-flag write they use (the battery source:
//! pass/battery.rs).
use crate::msc;
use crate::pass::battery::BatterySource;
use crate::pass::image::about_open;
use crate::pass::state::About;
use crate::status_page::{self, StatusError};
use ui::menu::{FlagError, UpgradeResult};

/// Set the bootloader's update flag with the page copy in the lent MSC block (status_page.rs).
pub(crate) fn set_update_flag(
    disk: &mut msc::Disk,
    armed: bool,
    kick: &mut dyn FnMut(),
) -> Result<(), FlagError> {
    match disk.lend_keep(|block, held| status_page::set_update_flag(block, held, armed, kick)) {
        None => Err(FlagError::DriveBusy),
        Some(result) => result.map_err(|e| match e {
            StatusError::UnknownFlag(_) => FlagError::UnknownFlag,
            StatusError::Program | StatusError::Locked => FlagError::Program,
            StatusError::Verify => FlagError::Verify,
            StatusError::Timeout => FlagError::Timeout,
        }),
    }
}

/// The fw side of the menu's About / Upgrade effects (`ui::menu::effects`).
pub(crate) struct MenuEffects<'a, 'b, B: fpgamap::Bus> {
    pub(crate) disk: &'a mut msc::Disk<'b>,
    pub(crate) kick: &'a mut dyn FnMut(),
    pub(crate) fpga: &'a mut B,
    pub(crate) battery: BatterySource<'a>,
    pub(crate) about: &'a mut About,
    pub(crate) redraw: &'a mut ui::sweep::Redraw,
}

/// `ui::menu::effects` in its own cold function: inlined into `menu_key` it grew that function
/// enough for LLVM to
/// outline other key-path code into core / fpgamap symbols, which memory.x places in the fast-flash
/// hot region
/// (measured: -2.8 KB margin with the call inlined); here it stays out of `menu_key`.
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub(crate) fn menu_effects(
    menu: &mut ui::menu::Menu,
    event: ui::menu::Event,
    fx: &mut MenuEffects<'_, '_, impl fpgamap::Bus>,
) -> Option<UpgradeResult> {
    ui::menu::effects(menu, event, fx)
}

impl<B: fpgamap::Bus> ui::menu::Effects for MenuEffects<'_, '_, B> {
    fn about_open(&mut self) {
        about_open(self.fpga, self.about, self.redraw);
    }
    fn flash_floor(&mut self) -> Result<(), ui::power_floor::Low> {
        app::low_battery::flash_floor(self.battery.mv())
    }
    fn set_update_flag(&mut self, armed: bool) -> Result<(), FlagError> {
        set_update_flag(self.disk, armed, self.kick)
    }
}
