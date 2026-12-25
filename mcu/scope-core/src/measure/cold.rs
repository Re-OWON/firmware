//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The value of a two-channel kind (`Kind::is_pair`) from both channels' updates of one record
/// (their tone bins, tone.rs): Gain = CH2 / CH1 with each channel's V/div x `probe`, Phase, Delay
/// at the bins' tone. None = a channel off or without a bin, or not a pair kind.
// Use: once per readout refresh.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn pair_value(
    meas: &[Option<Update>; 2],
    setup: &crate::setup::Setup,
    probe: [Probe; 2],
    k: Kind,
) -> Option<Value> {
    let bin = |c: usize| meas[c].filter(|_| setup.ch[c].on).and_then(|u| u.levels.tone);
    let (a, b) = (bin(0), bin(1));
    match k {
        Kind::Gain => {
            let scale = [0, 1].map(|c| {
                u64::from(crate::fe::vdiv_uv(setup.ch[c].range)) * u64::from(probe[c].factor())
            });
            Some(Value::MilliDb(i64::from(crate::tone::gain_mdb(a, b, scale)?)))
        }
        Kind::Phase => Some(Value::MilliDeg(i64::from(crate::tone::phase_mdeg(a, b)?))),
        Kind::Delay => {
            // the tone back from the bin's phase step: f = step rate / 2^32 (uHz)
            let (step, rate_uhz) =
                (u64::from(a?.step.get()), setup.acq().derive().rate_milli_sps() * 1000);
            let f_uhz = ((step * (rate_uhz >> 20)) >> 12) + ((step * (rate_uhz & 0xF_FFFF)) >> 32);
            Some(Value::SignedPs(crate::tone::delay_ps(a, b, f_uhz)?))
        }
        _ => None,
    }
}

impl Update {
    /// Mean in milli-codes relative to the GND marker `pos` (px = codes): the take mean, bounded
    /// by the running mean when the record has a period. The record is decimated from the same
    /// clock as a phase-locked input (e.g. the own generator): a period of a whole number of
    /// samples puts the edges at one fixed phase in every record, so the exact take sum is off by
    /// (duty step) x pkpk (20 kHz square at 500 kSa/s: 13 / 12 samples, +4.8 codes, aliasing) and
    /// no averaging helps. The running mean sums every full-rate sample, so the true mean lies in
    /// [rm, rm + 1) codes (rm = floor of the FPGA's 8.8 mean, also below 0; test
    /// run_mean_floor_matches_clamp_window), widened by run_mean_margin_milli. No period (DC, no
    /// edges) or no running mean = the take mean as is (no such bias without edges).
    // Use: once per measure tick and reader.
    #[inline(never)]
    pub fn mean_gnd_milli_code(&self, setup: &crate::setup::Setup, ch: ChannelId) -> i32 {
        self.mean_milli_code_at(setup.acq().derive().rate_milli_sps(), setup.ch[ch.index()].pos)
    }
}
