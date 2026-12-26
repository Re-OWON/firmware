//! Lists of the generator (truth gen_rows GENTABLE / GENBURST / GENMANUAL / GENNOISE): the
//! arbitrary-wave file upload and the modulation modes. 'S n gap_ns' = n DAC samples (replay
//! probe1) every gap_ns.
use super::fw_calls::calls;
use super::*;
use scope_core::gen::Gen;
use scope_core::gen_settings::{GenMod, ModMode};

/// The generator setting that plays the uploaded table once per `cycle_clocks` DAC clocks (125
/// MHz).
pub(super) fn table_gen(cycle_clocks: u64) -> Gen {
    Gen {
        shape: scope_core::gen::Shape::File(1),
        f_uhz: 125_000_000_000_000 / cycle_clocks,
        ampl_mv: 2000,
        ..Gen::default()
    }
}

impl Instrument {
    /// The arbitrary-wave file upload (`gen::Upload` start / sample / finish, the files::arb path)
    /// of a table with `level(i)` on sample i, played with the setting `g`.
    pub(super) fn upload(&self, g: &Gen, level: impl Fn(usize) -> u16) -> Vec<String> {
        let mut v = calls(|b| {
            let mut u = crate::gen::Upload::new();
            u.start(b);
            for i in 0..scope_core::gen::TABLE_LEN {
                u.sample(b, i, level(i));
            }
            u.finish(b, &self.gen_cal, g, true, &mut crate::gen::Applied::default());
        });
        v.push("D 2".into()); // us: the settings applied and the phase restarted
        v
    }

    /// The upload of an 8-level staircase (level j = 1000 + 2000 j on the 1024 table samples from
    /// 1024 j: each level step is a clean jump, so the DAC plays exact plateaus; point 0 = the
    /// lowest level, distinct from every other one and from the mid code).
    fn staircase(&self) -> Vec<String> {
        self.upload(&staircase_gen(), |i| 1000 + 2000 * (i / 1024) as u16)
    }
}

/// 125 MHz / 128: phase step 2^33 exactly, 128 DAC clocks per cycle, 16 per level.
fn staircase_gen() -> Gen {
    let g = table_gen(128);
    assert_eq!(scope_core::gen::phase_step(g.f_uhz), 1 << 33, "128 DAC clocks per cycle");
    g
}

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    vec![
        ("row_gen_table", table(inst)),
        ("row_gen_burst", burst(inst)),
        ("row_gen_manual", manual(inst)),
        ("row_gen_noise", noise(inst)),
    ]
}

/// Plain playback (gen_mode power-up 0), 2.4 cycles at every DAC clock.
fn table(inst: &Instrument) -> Vec<String> {
    let mut gtab = inst.staircase();
    gtab.push("S 300 8".into());
    gtab
}

/// Burst, count 3, period 5 us = 625 DAC clocks (> burst_min_clocks 385).
fn burst_mod(g: &Gen) -> GenMod {
    let mut m_auto = GenMod::new();
    m_auto.set_mode(ModMode::Burst);
    m_auto.set_count(3, g.f_uhz);
    m_auto.set_burst_period_us(5, g.f_uhz);
    assert_eq!(scope_core::gen_mod::burst_min_clocks(3, g.f_uhz), 385);
    m_auto
}

/// `gen::mod_hw` with `burst_mod`: 3 cycles (384 clocks) from phase 0 then idle at the point-0
/// level, repeating every 625 clocks (the first about one period after the gen_mode write); sampled
/// from 2 us after it for 20.8 us = 3 complete bursts.
fn burst(inst: &Instrument) -> Vec<String> {
    let g = staircase_gen();
    let m_auto = burst_mod(&g);
    let mut gb = inst.staircase();
    gb.extend(calls(|b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_auto, &mut crate::gen::Applied::default()),
            scope_core::gen_mod::GEN_MODE_BURST
        );
    }));
    gb.push("D 2".into()); // us: the burst rows applied, the gate idle before the first sample
    gb.push("S 2600 8".into());
    gb
}

/// `burst` with the manual start (gen_mode [1]): no burst in 6.4 us (> one period: no automatic
/// start), then two `gen::mod_trigger` burst commands (one burst each, nothing more within 8 us).
fn manual(inst: &Instrument) -> Vec<String> {
    let g = staircase_gen();
    let mut m_man = burst_mod(&g);
    m_man.set_manual(true);
    let mut gm = inst.staircase();
    gm.extend(calls(|b| {
        assert_eq!(crate::gen::mod_hw(b, Some(&g), &m_man, &mut crate::gen::Applied::default()), 3);
    }));
    gm.push("D 2".into());
    gm.push("S 800 8".into());
    gm.extend(calls(|b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    gm.extend(calls(|b| assert!(crate::gen::mod_trigger(b, &m_man))));
    gm.push("S 1000 8".into());
    gm
}

/// Plain playback of the staircase with noise level 6 (`gen::mod_hw`, mode Off): the noise of +-255
/// codes stays inside half a level step.
fn noise(inst: &Instrument) -> Vec<String> {
    let g = staircase_gen();
    let mut m_noise = GenMod::new();
    m_noise.set_noise(6);
    let mut gn = inst.staircase();
    gn.extend(calls(|b| {
        assert_eq!(
            crate::gen::mod_hw(b, Some(&g), &m_noise, &mut crate::gen::Applied::default()),
            6 << 2
        );
    }));
    gn.push("D 2".into());
    gn.push("S 2560 8".into());
    gn
}
