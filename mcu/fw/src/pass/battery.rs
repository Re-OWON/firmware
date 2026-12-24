//! Battery rules and the update flag: the reading source, the update-flag write, the menu's About / Upgrade effects.
use crate::pass::image::about_open;
use crate::pass::state::About;
use crate::{adc, msc, status_page};

/// The battery reading of every battery rule (2 s poll + low-battery power-off, Save -> File, Upgrade arm, S1E): the
/// ADC with the console `BAT FORCE` value applied, so each refusal can be tested on the unit. `BAT?` reads the ADC
/// itself (raw diagnosis, force not applied). Passed by value, not as a closure: two `&dyn Fn` captures at the
/// `menu_key` calls cost ~560 B of the main loop (fast-flash region).
#[derive(Clone, Copy)]
pub(crate) struct BatterySource<'a> {
    pub(crate) adc: &'a Result<adc::BatteryAdc, adc::AdcError>,
    /// PB0 (external power sense) for `BatteryAdc::read`
    pub(crate) gpiob: &'a crate::ports::PortB,
    /// console `BAT FORCE <mV>` (None = the ADC)
    pub(crate) force: Option<u32>,
}

impl BatterySource<'_> {
    /// The same source with the console's `BAT FORCE` value.
    pub(crate) fn forced(self, force: Option<u32>) -> Self {
        Self { force, ..self }
    }
    /// (mV, external power); None = no ADC reading and no force.
    // Cold (2 s poll, key and console paths): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
    #[inline(never)]
    pub(crate) fn reading(self) -> Option<(u32, bool)> {
        match self.adc.as_ref().map(|adc| adc.read(self.gpiob)) {
            Ok(Ok(r)) => Some((self.force.unwrap_or(r.battery_mv), r.external_power)),
            _ => self.force.map(|mv| (mv, false)),
        }
    }

    /// The reading in mV (the flash floor's input).
    pub(crate) fn mv(self) -> Option<u32> {
        self.reading().map(|(mv, _)| mv)
    }
}

/// Set the bootloader's update flag with the page copy in the lent MSC block (status_page.rs). Err =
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

/// `ui::menu::effects` in its own cold function: inlined into `menu_key` it grew that function enough for LLVM to
/// outline other key-path code into core / fpgamap symbols, which memory.x places in the fast-flash hot region
/// (measured: -2.8 KB margin with the call inlined); here it stays out of `menu_key`.
// Cold (key path): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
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
    fn battery_mv(&mut self) -> Option<u32> {
        self.battery.mv()
    }
    fn set_update_flag(&mut self, armed: bool) -> Result<(), &'static str> {
        set_update_flag(self.disk, armed, self.kick)
    }
}
