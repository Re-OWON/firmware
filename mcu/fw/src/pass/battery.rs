//! The battery reading source of every battery rule (the update flag and the menu effects:
//! pass/menu_effects.rs).
use crate::adc;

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
