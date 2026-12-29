//! The top bar's power symbol: from the battery reading and the external-power pin to what it
//! shows.

/// Power state for the status slot (fw: adc::Reading, refreshed every POWER_POLL_MS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerInput {
    /// Battery charge 0..=4 bars (`battery_bars_poll`: hysteresis, a failed reading keeps them for
    /// `BAR_HOLD_POLLS` polls); None = no reading (ADC error / none yet): dimmed.
    pub battery_bars: Option<u8>,
    /// PB0 low = external (USB/charger) power: USB plug + charging bolt.
    /// HYPOTHESIS: PB0 follows the supply, not the charge state; PB0 still low on a full battery
    /// with the supply plugged in would prove it (high there = a charge status output: the bolt
    /// then means 'charging' and both symbols go out at full).
    pub external: bool,
    /// The low-battery power-off is pending (note before the power drops).
    pub low_battery_off: bool,
}

/// What the top bar's power symbol shows (the `MainView` power fields; the DMM / GEN pages carry it
/// in their views).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PowerShown {
    /// External power from the PB0 pin: USB plug + charging bolt (assumption: see
    /// `PowerInput::external`).
    pub external: bool,
    /// Battery charge 0..=4 bars; None = no reading of the cell (the symbol is dimmed).
    pub battery_bars: Option<u8>,
    /// The battery body is filled red; has priority over `low_battery_warn`.
    pub low_battery_off: bool,
    /// A red '!' in the battery icon at 0 bars: below the lowest bar level `BAR_MV[0]` (3500 mV),
    /// and from 0 bars up to `BAR_MV[0] + BAR_ADD_MV` (3550 mV, the first bar's hysteresis;
    /// measurements may be affected).
    pub low_battery_warn: bool,
}

impl PowerShown {
    /// The symbol of the power state `p` (USB plug and bolt from the external-power pin, bars from
    /// the cell voltage).
    pub fn of(p: PowerInput) -> Self {
        PowerShown {
            external: p.external,
            battery_bars: p.battery_bars,
            low_battery_off: p.low_battery_off,
            low_battery_warn: !p.external && p.battery_bars == Some(0),
        }
    }
}

/// Battery-bar thresholds in mV (Li-ion under load): a bar is shown from its threshold, 0 bars =
/// below the first, near the 3.4 V flash / save minimum. On external power the reading is the
/// charger-held cell, which stays above the top threshold, so the bars show full while plugged in.
pub(super) const BAR_MV: [u32; 4] = [3500, 3700, 3850, 4000];
/// A bar that is not shown yet is added only this far above its threshold (hysteresis: a reading at
/// the edge does not flicker).
pub(super) const BAR_ADD_MV: u32 = 50;
/// A failed reading keeps the last bars for this many polls (6 s at `POWER_POLL_MS`), then the
/// symbol is dimmed.
pub const BAR_HOLD_POLLS: u8 = 3;

/// Battery bars 0..=4 from the cell voltage `mv` and the bars shown before (`prev`): a shown bar
/// stays down to its threshold (3.50 / 3.70 / 3.85 / 4.00 V), a new bar is added at threshold + 50
/// mV; no `prev`: the plain thresholds.
pub fn battery_bars_next(prev: Option<u8>, mv: u32) -> u8 {
    let shown = prev.map(usize::from);
    let plain = BAR_MV
        .iter()
        .enumerate()
        .filter(|&(i, &t)| mv >= t + shown.map_or(0, |p| if i < p { 0 } else { BAR_ADD_MV }));
    plain.count() as u8
}

/// One battery poll: the bars to show from the reading `mv` (None = it failed) and the bars shown
/// now (`prev`).
/// `misses` counts the failed readings in a row.
pub fn battery_bars_poll(prev: Option<u8>, misses: &mut u8, mv: Option<u32>) -> Option<u8> {
    let Some(mv) = mv else {
        *misses = misses.saturating_add(1);
        return if *misses <= BAR_HOLD_POLLS { prev } else { None };
    };
    *misses = 0;
    Some(battery_bars_next(prev, mv))
}
