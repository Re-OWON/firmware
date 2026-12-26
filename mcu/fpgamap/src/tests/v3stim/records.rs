//! Lists of display takes and raw record takes per acquisition setup: time base, depth, peak,
//! position, roll, HiRes and low-pass.
use super::*;
use scope_core::acq::AcqRegs;
use scope_core::setup::AcqMode;
use scope_core::take::record_window;
use scope_core::timebase::Tb;
use std::slice::from_ref;

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    let mut v = display_lists(inst);
    v.extend(raw_lists(inst));
    v.extend([
        ("k2_noarm", apply_without_arm(inst)),
        ("roll", roll(inst)),
        ("deep32", deep32(inst)),
        ("deep64", deep64(inst)),
        ("acq_hires", hires(inst)),
        ("acq_lowpass", lowpass(inst)),
    ]);
    v
}

/// Two display takes per setup.
fn display_lists(inst: &Instrument) -> Vec<List> {
    let (base, single) = (Setup::default(), single());
    // the fw's own PEAK start (Setup peak, AcqDerived::peak_active at 500 us/div 4K), no re-written
    // acq group
    let peak = Setup { mode: scope_core::setup::AcqMode::Peak, ..base };
    assert!(peak.acq().derive().peak_active());
    [
        ("boot", base),
        ("single", single),
        ("zip", Setup { tb: Tb::Ms20, ..base }),
        ("peak", peak),
        ("deep", Setup { depth: Depth::S16K, ..base }),
        ("hpos", Setup { h_pos_ps: i64::MAX / 4, ..base }),
        // truth TRIG row for tb 3: same writes as single, replayed on a fast ramp (`v3stim_lists`)
        ("single_fast", single),
    ]
    .map(|(name, s)| (name, inst.ops(&s, &[disp(&s), disp(&s)])))
    .into()
}

/// Two raw record windows per setup.
fn raw_lists(inst: &Instrument) -> [List; 3] {
    let (part, full) = (record_window(1000), record_window(4000));
    [
        ("record", inst.ops(&Setup::default(), &[part, part])),
        // SINGLE lane time base: fast ramp, ADC b = ramp + 0x40 (`v3stim_lists`)
        ("record_single", inst.ops(&single(), &[part, part])),
        // whole SINGLE record (depth 4000): record start and trigger region in one take
        ("record_single_full", inst.ops(&single(), &[full, full])),
    ]
}

/// System row (register 0x10): APPLY writes (acq group, sample reload x 2) without an ARM: the
/// running records keep the old settings (take 2 = old rate); the next CMD_ARM applies them (take 3
/// = new rate).
fn apply_without_arm(inst: &Instrument) -> Vec<String> {
    let base = Setup::default();
    let rec_w = record_window(1000);
    let b_regs = base.acq().derive().regs;
    let mut k2_w = Rec::default();
    AcqRegs { sample_div: b_regs.sample_div.max(1) * 2, ..b_regs }.write(&mut k2_w);
    let mut k2 = inst.ops(&base, &[rec_w]);
    k2.extend(lines(&k2_w.writes()));
    k2.extend(take(&base, &rec_w));
    k2.push(format!("W {:02x} 0000", crate::regs::addr::CMD_ARM));
    k2.extend(take(&base, &rec_w));
    k2
}

/// Lines of the writes `w`, with a STATUS read right after the RUN write.
fn lines_run_status(w: &[(u8, u16)]) -> Vec<String> {
    let mut v = Vec::new();
    for &(r, x) in w {
        v.extend(lines(&[(r, x)]));
        if r == crate::regs::addr::RUN {
            v.push(format!("R {:02x}", crate::regs::addr::STATUS));
        }
    }
    v
}

/// (truth ROLL): AUTO at 50 ms/div = ROLL 1 from start(). Two takes while the roll record fills
/// (take_len grows); stop() with a STATUS read right after its RUN 0 write (STOPPED at once); two
/// held takes (equal take_len and data); resume() (stop release: a new roll record, take_len small
/// again); ROLL 0 written without an arm or run edge (the FPGA facade holds it back, the running
/// roll record goes on).
fn roll(inst: &Instrument) -> Vec<String> {
    let roll = Setup { tb: scope_core::acq::ROLL_FROM_TB, ..Setup::default() };
    assert!(roll.roll());
    let roll_take = take(&roll, &Window::roll(&roll.acq()));
    let gap = "D 3000".to_string(); // us: >= 15 elements at 50 ms/div (200 us per element)
    // the take after a record start (start(), resume()) waits 10 ms = 50 elements
    let start_gap = "D 10000".to_string();
    let mut rl = inst.ops(&roll, &[]);
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    let mut stop_w = Rec::default();
    crate::start::stop(&mut stop_w, &roll);
    rl.extend(lines_run_status(&stop_w.writes()));
    rl.extend([&roll_take[..], from_ref(&gap), &roll_take].concat());
    let mut resume_w = Rec::default();
    crate::start::resume(&mut resume_w);
    rl.extend(lines(&resume_w.writes()));
    rl.extend([&roll_take[..], from_ref(&start_gap), &roll_take].concat());
    rl.extend([format!("W {:02x} 0000", crate::regs::addr::ROLL), gap.clone()]);
    rl.extend_from_slice(&roll_take);
    rl
}

/// (truth DEEP): K32 dual (one ring, the whole store), one display take, then one raw record take
/// of 2048 pops centred on element 16384 (a continuous ramp across it, rate per the reload; the
/// record centre = the trigger element).
fn deep32(inst: &Instrument) -> Vec<String> {
    let k32 = Setup { depth: Depth::K32, ..Setup::default() };
    let d32 = inst
        .ops(&k32, &[disp(&k32), Window::new(scope_core::window::Mode::Pass, 16384 - 1024, 2048)]);
    // PRE 16384 + the trigger element + POST 16383 = 32768 elements, RING_LOG2 0; the raw window
    // from trigger - 1024
    for want in ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 50 fc00", "T 2048"] {
        assert!(d32.iter().any(|l| l == want), "K32 list: {want}");
    }
    d32
}

/// (truth DEEP): K64 = CH1 only at 1 ms/div = 5 MSa/s packed SINGLE (reload 24) over the whole
/// store; one display take, then one raw record take of 2048 samples centred on sample 32768
/// (element 16384) = the record centre = the trigger element; two samples in a FIFO word.
fn deep64(inst: &Instrument) -> Vec<String> {
    let k64 = Setup { depth: Depth::K64, tb: Tb::Ms1, ..single() };
    let d64 = inst
        .ops(&k64, &[disp(&k64), Window::new(scope_core::window::Mode::Pass, 32768 - 1024, 2048)]);
    for want in
        ["W 16 4000", "W 18 3fff", "W 1b 0000", "W 22 0001", "W 20 0018", "W 50 fc00", "T 1024"]
    {
        assert!(d64.iter().any(|l| l == want), "K64 list: {want}");
    }
    d64
}

/// Two K4 DUAL raw record windows on '# ramp sh 0' (one code per clock, the sawtooth wraps every
/// 256 clocks), so the mean of the last 2^k clocks and the two boxcars differ from the plain sample
/// in every code (truth HIRES / LOWPASS). `want` = the acquisition mode row.
fn filter_list(inst: &Instrument, s: &Setup, want: &str) -> Vec<String> {
    let t = s.acq().derive().trig_sample;
    let pass = Window::new(Mode::Pass, t - 500, 1000);
    let v = inst.ops(s, &[pass, pass]);
    assert!(
        v.iter().any(|l| l == want),
        "{want}: {:?}",
        v.iter().filter(|l| l.starts_with("W 23")).collect::<Vec<_>>()
    );
    v
}

/// `s` at the fastest DUAL time base whose sample interval `fits`.
fn dual_tb(s: Setup, fits: impl Fn(u32) -> bool) -> Setup {
    Tb::ALL
        .into_iter()
        .map(|tb| Setup { tb, ..s })
        .find(|s| {
            let a = s.acq();
            Fmt::of(&a) == Fmt::Dual && !s.roll() && fits(a.derive().regs.sample_div)
        })
        .expect("a DUAL time base")
}

/// HiRes at an odd interval of 2^4 clocks or more (the elements walk over all ramp phases).
fn hires(inst: &Instrument) -> Vec<String> {
    let hires = dual_tb(
        Setup { mode: AcqMode::HiRes, sweep: Sweep::Normal, ..k4(Setup::default()) },
        |i| i % 2 == 1 && (16..256).contains(&i),
    );
    let k_hires = hires.acq().derive().regs.sample_div.ilog2();
    filter_list(inst, &hires, &format!("W 23 {:04x}", k_hires << 1))
}

/// Low-pass k 4: reload 0, falling edge = the smeared wrap: trigger and record both see the
/// filtered samples.
fn lowpass(inst: &Instrument) -> Vec<String> {
    let mut lp = k4(falling());
    lp.seg_lp.set_lp(4);
    filter_list(inst, &dual_tb(lp, |i| i <= 1), "W 23 0080")
}
