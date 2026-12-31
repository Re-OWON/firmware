//! Host tests of fpgamap: the scan setup of the capture phase and its register writes.
use super::*;
use scope_core::timebase::Tb;

#[test]
fn phase_apply_writes_target_then_strobe() {
    let mut r = Rec::default();
    phase::apply(&mut r, 48);
    // a board without a phase stepper gets no write
    let rows = regs::PHASE_STEPPER.map(|(target, walk)| [(target.addr(), 0x110), (walk.addr(), 1)]);
    assert_eq!(r.writes(), rows.as_ref().map_or(&[][..], |rows| rows));
}

#[test]
fn phase_scan_setup_flips_at_gnd() {
    // the scan must run where GND flips mid-scale (1 V/div), not in RANGE_MAX; nothing else of the
    // user setup is taken over.
    let mut user = scope_core::setup::Setup::default();
    user.ch[1].on = false;
    user.ch[0].range = scope_core::fe::RANGE_MAX;
    user.ch[0].pos = 40;
    user.tb = Tb::Ns50;
    user.sweep = Sweep::Single;
    user.trig_level_px = 17;
    user.mode = scope_core::setup::AcqMode::Peak;
    let s = phase::scan_setup(&user);
    assert!(s.ch.iter().all(|c| c.on
        && c.range == 10
        && c.pos == 0
        && c.coupling == scope_core::fe::Coupling::Dc));
    assert_eq!((s.tb, s.sweep, s.trig_level_px), (Tb::Us500, Sweep::Auto, 0));
    assert!(
        !s.mode.is_peak() && !s.acq().derive().peak_active(),
        "the scan reads Sample records, not the user's Peak"
    );
}

/// The scan setup is the default one (one Auto record at GND, no segments, no low-pass, edge
/// trigger without holdoff, CH1 source) whatever the user setup; only the bandwidth limit is the
/// user's (the scan calibrates through that front end path, `ScanHost::cal(bw_limit)`).
#[test]
fn phase_scan_setup_ignores_every_user_field_but_the_bandwidth_limit() {
    use scope_core::acq::{Depth, Slope, TrigKind, TrigQual};
    let ch = scope_core::fe::Channel {
        on: false,
        coupling: scope_core::fe::Coupling::Ac,
        range: 3,
        pos: -40,
        invert: true,
    };
    let mut user = scope_core::setup::Setup {
        ch: [ch; 2],
        bw_limit: [false; 2],
        tb: Tb::Ns50,
        depth: Depth::K8,
        trig_source: scope_core::channel::ChannelId::Ch2,
        slope: Slope::Falling,
        sweep: Sweep::Single,
        trig_level_px: -17,
        h_pos_ps: 123_000_000,
        trig_ac: true,
        trig_qual: TrigQual {
            kind: TrigKind::Timeout,
            shorter: true,
            time: 5,
            band: 2,
            holdoff: 9,
            ..TrigQual::default()
        },
        trig_decode: scope_core::decode::menu::PackedOptions::ZERO,
        trig_other_probe: scope_core::user::ProbeRatio::ONE,
        xy: true,
        mode: scope_core::setup::AcqMode::Peak,
        seg_lp: scope_core::setup::SegLp::OFF,
    };
    user.seg_lp.set_segments(4);
    user.seg_lp.set_lp(4);
    assert_ne!(user, scope_core::setup::Setup::default());
    assert_eq!(phase::scan_setup(&user), phase::scan_setup(&scope_core::setup::Setup::default()));
    assert_eq!(phase::scan_setup(&scope_core::setup::Setup::default()).bw_limit, [false; 2]);
    user.bw_limit = [true, false];
    assert_eq!(phase::scan_setup(&user).bw_limit, [true, false]);
}

/// Every DAC code the centring writes stays a code of the offset DAC, for the extreme legal
/// calibration rows at SCAN_RANGE: both orders of the end points down to a span of 1, the Self-cal
/// correction (`selfcal::corrected`) of each end, the 20 MHz cell and the centre at its limit in
/// either sign, the longest trim (CENTRE_STEPS steps of CENTRE_STEP_MILLI, no direction change)
/// either way. With the correction, the 20 MHz cell and the centre cell all at their top limit the
/// centre stays at least 0.26 spans of the end points below the DAC's largest code; the trim of 4
/// trace codes moves it 0.027 spans. So the clamp of `Offsets::trimmed` to the u16 is never reached
/// and no word leaves the DAC.
#[test]
fn centre_trim_stays_within_the_offset_dac() {
    use scope_core::channel::ChannelId;
    use scope_core::fe::{Cal, POS_SPAN, front_end};
    use scope_core::selfcal::{Cell, CellAt, ZERO, corr_limit_codes, corrected, with_cell};
    let r = usize::from(phase::SCAN_RANGE);
    let mut scan = phase::scan_setup(&scope_core::setup::Setup::default());
    scan.bw_limit = [true; 2];
    // the largest word the front end writes: an end point far past the DAC period at the top
    // position (`front_end` clamps to the period)
    let mut past = Cal::parse(crate::test_record::TABLE).unwrap();
    past.dac_hi = [[u16::MAX; 16]; 2];
    let mut top = scan.ch;
    top.iter_mut().for_each(|c| c.pos = POS_SPAN);
    let dac_max = u32::from(front_end(&past, &top).offset[0]);
    let ends = [0u16, 1, 100, 15000, 29800, 29900, 29990, 29995, 29998, 29999, 30000];
    let longest = (phase::CENTRE_STEPS as i32) * phase::CENTRE_STEP_MILLI;
    let (mut worst, mut lowest, mut cases) = (0u32, 0i32, 0);
    for lo in ends {
        for hi in ends.into_iter().filter(|&hi| hi != lo) {
            let mut master = Cal::parse(crate::test_record::TABLE).unwrap();
            for c in 0..2 {
                master.dac_lo[c][r] = lo;
                master.dac_hi[c][r] = hi;
            }
            let span = i32::from(hi) - i32::from(lo);
            for signs in 0..16u32 {
                let mut corr = ZERO;
                for (bit, cell) in [Cell::Lo, Cell::Hi, Cell::Bw, Cell::Mid].into_iter().enumerate()
                {
                    let mut limit = corr_limit_codes(span);
                    if cell == Cell::Mid {
                        limit = limit.min(i64::from(i8::MAX));
                    }
                    let code = if signs >> bit & 1 == 1 { -limit } else { limit } as i16;
                    for ch in [ChannelId::Ch1, ChannelId::Ch2] {
                        let at = CellAt { ch, range: r as u8, cell };
                        corr = with_cell(&master, &corr, at, code).unwrap();
                    }
                }
                for cal in [master.clone(), corrected(&master, &corr, [true; 2])] {
                    let ofs = phase::scan_offsets(&cal, &scan);
                    for c in 0..2 {
                        for trim in [-longest, 0, longest] {
                            worst = worst.max(u32::from(
                                ofs.trimmed(ChannelId::from_index(c).unwrap(), trim),
                            ));
                            // the sum `trimmed` clamps: a clamp at 0 shows only here
                            let sum = i32::from(ofs.dac[c])
                                + trim * ofs.span[c] / (2 * scope_core::fe::POS_SPAN * 1000);
                            lowest = lowest.min(sum);
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 10_000);
    assert!(lowest >= 0, "a trimmed offset {lowest} below the DAC's code 0 (cut by the clamp)");
    assert!(worst <= dac_max, "a trimmed offset {worst} above the DAC's largest code {dac_max}");
}
