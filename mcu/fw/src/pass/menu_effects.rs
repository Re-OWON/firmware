//! The menu's About / Upgrade effects and the update-flag write they use (the battery source:
//! pass/battery.rs).
use crate::pass::battery::BatterySource;
use crate::pass::image::about_open;
use crate::pass::state::About;
use crate::{msc, status_page};

/// Set the bootloader's update flag with the page copy in the lent MSC block (status_page.rs). Err
/// =
/// the reply text with a leading space (the KEY reply appends it; the console trims it).
pub(crate) fn set_update_flag(
    disk: &mut msc::Disk,
    armed: bool,
    kick: &mut dyn FnMut(),
) -> Result<(), &'static str> {
    match disk.lend_keep(|block, held| status_page::set_update_flag(block, held, armed, kick)) {
        None => Err(" ERR mass storage transfer in progress, try again"),
        Some(Ok(())) => Ok(()),
        Some(Err(status_page::StatusError::UnknownFlag(_))) => {
            Err(" ERR flag word not 0/1/erased, nothing written")
        }
        Some(Err(status_page::StatusError::Program | status_page::StatusError::Locked)) => {
            Err(" ERR program (USB drive off until a write succeeds)")
        }
        Some(Err(status_page::StatusError::Verify)) => {
            Err(" ERR verify (USB drive off until a write succeeds)")
        }
        Some(Err(status_page::StatusError::Timeout)) => {
            Err(" ERR flash busy timeout (USB drive off until a write succeeds)")
        }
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
) -> &'static str {
    ui::menu::effects(menu, event, fx)
}

impl<B: fpgamap::Bus> ui::menu::Effects for MenuEffects<'_, '_, B> {
    fn about_open(&mut self) {
        about_open(self.fpga, self.about, self.redraw);
    }
    fn flash_floor(&mut self) -> Result<(), ui::power_floor::Low> {
        app::low_battery::flash_floor(self.battery.mv())
    }
    fn set_update_flag(&mut self, armed: bool) -> Result<(), &'static str> {
        set_update_flag(self.disk, armed, self.kick)
    }
}
