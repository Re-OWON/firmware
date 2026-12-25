//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Spi1Flash {
    /// 0x49 == 1 for 20 reads, else a QUIET_MS bus sample must be quiet
    /// (fpgamap::spi1bus::write_gate).
    // Use: console S1E / S1W only.
    #[inline(never)]
    pub(super) fn bus_gate(
        &self,
        gpiob: &PortB,
        ready: &mut dyn FnMut() -> u16,
        kick: &mut dyn FnMut(),
    ) -> Result<(), Spi1Error> {
        spi1bus::write_gate(ready, || self.sample_bus(gpiob, spi1bus::QUIET_MS, kick))
            .map(|_| ())
            .map_err(Spi1Error::BusBusy)
    }

    /// Sample PB12 / PB13 / PB15 for `ms` with PB12-15 as floating inputs (no SPI1 access, nothing
    /// driven), then put the four pins back in the mode they had (between operations: floating; an
    /// operation's `with_bus` sets the SPI alternate function again).
    // Use: console S1E / S1W only.
    #[inline(never)]
    pub fn sample_bus(&self, gpiob: &PortB, ms: u32, kick: &mut dyn FnMut()) -> spi1bus::BusStats {
        use spi1bus::Pin;
        let before = gpiob.high_modes(RELEASED);
        release_pins(gpiob);
        let levels = || {
            let v = gpiob.levels();
            Pin::Cs.level(v & 1 << 12 != 0)
                | Pin::Sck.level(v & 1 << 13 != 0)
                | Pin::Mosi.level(v & 1 << 15 != 0)
        };
        let stats = spi1bus::sample(
            ms,
            crate::clock::CYCLES_PER_MS,
            || self.clock.now_cycles(),
            levels,
            kick,
        );
        gpiob.set_high_modes(before);
        stats
    }
}
