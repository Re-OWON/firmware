//! Host tests of fpgamap: the scan setup of the capture phase and its register writes.
use super::*;

#[test]
fn phase_apply_writes_target_then_strobe() {
    let mut r = Rec::default();
    phase::apply(&mut r, 48);
    assert_eq!(r.writes(), vec![(CAP_PHASE, 0x110), (CMD_CAP_PHASE, 1)]);
}

#[test]
fn phase_scan_setup_flips_at_gnd() {
    // the scan must run where GND flips mid-scale (1 V/div), not in RANGE_MAX; nothing else of the
    // user setup is taken over.
    let mut user = scope_core::start::Setup::default();
    user.ch[1].on = false;
    user.ch[0].range = scope_core::fe::RANGE_MAX;
    user.ch[0].pos = 40;
    user.tb = 3;
    user.sweep = Sweep::Single;
    user.trig_level_px = 17;
    user.mode = scope_core::start::AcqMode::Peak;
    let s = phase::scan_setup(&user);
    assert!(s.ch.iter().all(|c| c.on
        && c.range == 10
        && c.pos == 0
        && c.coupling == scope_core::fe::Coupling::Dc));
    assert_eq!((s.tb, s.sweep, s.trig_level_px), (15, Sweep::Auto, 0));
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
    let mut user = scope_core::start::Setup {
        ch: [ch; 2],
        bw_limit: [false; 2],
        tb: 3,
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
        xy: true,
        mode: scope_core::start::AcqMode::Peak,
        rec_split: Some(77),
        seg_lp: scope_core::start::SegLp::OFF,
    };
    user.seg_lp.set_segments(4);
    user.seg_lp.set_lp(4);
    assert_ne!(user, scope_core::start::Setup::default());
    assert_eq!(phase::scan_setup(&user), phase::scan_setup(&scope_core::start::Setup::default()));
    assert_eq!(phase::scan_setup(&scope_core::start::Setup::default()).bw_limit, [false; 2]);
    user.bw_limit = [true, false];
    assert_eq!(phase::scan_setup(&user).bw_limit, [true, false]);
}
