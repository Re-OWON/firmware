//! Host tests of fpgamap: capture phase search over the clean zones, the glitch limit.
use super::*;

// ---- capture phase (phase.rs) ----

#[test]
fn phase_encode_shorter_walk() {
    use phase::encode;
    assert_eq!(
        [encode(0), encode(16), encode(32), encode(33), encode(48), encode(63), encode(64)],
        [0, 16, 32, 0x11F, 0x110, 0x101, 0]
    );
}

/// A scan where the phases of `a` glitch on lane a (CH1) alone and those of `b` on lane b (CH2)
/// alone (a phase in both: both).
fn zones(a: impl Fn(u8) -> bool, b: impl Fn(u8) -> bool) -> impl FnMut(u8) -> [bool; 2] {
    move |p| [a(p), b(p)]
}

/// Phases 60..63, 0 (lane a) shifted by `k`.
fn a_zone(k: u8) -> impl Fn(u8) -> bool {
    move |p| matches!((p + phase::PERIOD - k) % phase::PERIOD, 60..=63 | 0)
}

#[test]
fn phase_search_unit_eye() {
    // device eye scan: CH1 fails -4..0 (= 60..64), CH2 fails at 32 -> runs 1..31 (after lane a's
    // zone) and 33..59
    // -> centre of 1..31.
    let mut order = Vec::new();
    let mut bad = zones(a_zone(0), |p| p == 32);
    let got = phase::search(|p| {
        order.push(p);
        bad(p)
    });
    assert_eq!(got, phase::Scan::Centre(16));
    assert_eq!(order, (0..phase::PERIOD).collect::<Vec<_>>());
}

#[test]
fn phase_search_takes_the_run_after_lane_a_when_it_is_the_shorter() {
    // lane b's zone at 28: runs 1..27 (27 steps, starts after lane a's zone) and 29..59 (31 steps):
    // the shorter is the
    // pairing window (unit: lane a 60..0, lane b near 32; the longest-run rule took the other
    // window: stored 46)
    assert_eq!(phase::search(zones(a_zone(0), |p| p == 28)), phase::Scan::Centre(14));
    // ... and the same with the zone of lane b widened to 3 phases
    assert_eq!(
        phase::search(zones(a_zone(0), |p| (27..=29).contains(&p))),
        phase::Scan::Centre(13)
    );
}

#[test]
fn phase_search_zones_at_every_offset() {
    // both zones shifted by every offset 0..63 (they wrap at 63 / 0): 27 against 31 steps and 31
    // against 27 steps
    for k in 0..phase::PERIOD {
        let sh = |z: u8| (z + k) % phase::PERIOD;
        for (b_at, want) in [(28u8, 14u8), (32, 16), (36, 18)] {
            let got = phase::search(zones(a_zone(k), |p| p == sh(b_at)));
            assert_eq!(got, phase::Scan::Centre(sh(want)), "offset {k}, lane b at {b_at}");
        }
    }
}

#[test]
fn phase_search_names_a_lane_from_one_zone() {
    for k in 0..phase::PERIOD {
        let sh = |z: u8| (z + k) % phase::PERIOD;
        // only lane a's zone visible: the run after it (1..59 = 59 steps), centre 30
        assert_eq!(
            phase::search(zones(a_zone(k), |_| false)),
            phase::Scan::Centre(sh(30)),
            "a only, offset {k}"
        );
        // only lane b's zone visible (at 20, 1 phase wide): the run that ends at it (21..19
        // wrapped, 63 steps), the
        // run is the only one; centre = start 21 + 31
        assert_eq!(
            phase::search(zones(|_| false, |p| p == sh(20))),
            phase::Scan::Centre(sh(52)),
            "b only, offset {k}"
        );
    }
    // lane b only with two zones: the longer run that ends at a zone of lane b (zones 10 and 40:
    // runs 11..39, 41..9)
    assert_eq!(phase::search(zones(|_| false, |p| p == 10 || p == 40)), phase::Scan::Centre(57));
}

/// A phase bad on both lanes next to a zone of one lane: the run named by the lane's zone is taken
/// at every offset,
/// not the longer run 29..59 (31 steps; the other pairing window of CH1 and CH2, 8 ns apart).
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at \
        this place; an alias used once only adds an indirection"
)]
fn phase_search_both_lane_phases_beside_a_one_lane_zone() {
    // (lane a bad, lane b bad) per phase of the unshifted scene; every other phase is clean
    let scenes: [(&str, fn(u8) -> [bool; 2]); 4] = [
        ("a alone 60..0, both at 28", |p| match p {
            60..=63 | 0 => [true, false],
            28 => [true, true],
            _ => [false; 2],
        }),
        ("both 60..0, b alone at 28", |p| match p {
            60..=63 | 0 => [true, true],
            28 => [false, true],
            _ => [false; 2],
        }),
        ("a alone 60..63, both at 0, b alone at 28", |p| match p {
            60..=63 => [true, false],
            0 => [true, true],
            28 => [false, true],
            _ => [false; 2],
        }),
        ("both 60..0, both at 28, b alone at 29", |p| match p {
            60..=63 | 0 | 28 => [true, true],
            29 => [false, true],
            _ => [false; 2],
        }),
    ];
    for (name, scene) in scenes {
        for k in 0..phase::PERIOD {
            // the scene rotated forward by k: phase p shows the unshifted phase p - k
            let got = phase::search(|p| scene((p + phase::PERIOD - k) % phase::PERIOD));
            assert_eq!(got, phase::Scan::Centre((14 + k) % phase::PERIOD), "{name}, offset {k}");
        }
    }
}

#[test]
fn phase_search_without_a_named_lane_takes_the_longest_run() {
    // every bad phase bad on both lanes, or none bad: today's rule
    // run 33..31 wraps through 0
    assert_eq!(phase::search(|p| [p == 32; 2]), phase::Scan::Centre(0));
    // run 21..9 (53 long)
    assert_eq!(phase::search(|p| [(10..=20).contains(&p); 2]), phase::Scan::Centre(47));
    assert_eq!(phase::search(|p| [p >= 60 || p == 0 || p == 32; 2]), phase::Scan::Centre(16));
    assert_eq!(phase::search(|p| [!(p == 5); 2]), phase::Scan::Centre(5));
    assert_eq!(phase::search(|p| [!(p == 63 || p == 0 || p == 1); 2]), phase::Scan::Centre(0));
    // lane a's zone shares its phases with lane b's: no phase of lane a alone, none of lane b alone
    assert_eq!(phase::search(|p| [matches!(p, 60..=63 | 0 | 32); 2]), phase::Scan::Centre(16));
}

#[test]
fn phase_search_all_or_none_clean() {
    assert_eq!(phase::search(|_| [true; 2]), phase::Scan::NoClean);
    assert_eq!(phase::search(|_| [false; 2]), phase::Scan::AllClean);
}

#[test]
fn phase_glitch_limit() {
    // signed bytes: 12 and -12 inside, 13 / -13 / -128 outside; unit codes ff88 (lo -120), 0076,
    // 2c00 (hi 44)
    assert_eq!(phase::glitches([0x0000, 0xfffe, 0x0c0c, 0xf4f4]), 0);
    assert_eq!(phase::glitches([0x0d00, 0x00f3, 0x8000]), 3);
    assert_eq!(phase::glitches([0xff88, 0x0076, 0x2c00, 0xffff]), 3);
    // the same limits by name: `LIMIT` and -`LIMIT` are inside, one more either way is a glitch
    let word = |low: i8, high: i8| u16::from(low as u8) | u16::from(high as u8) << 8;
    let limit = phase::LIMIT;
    assert_eq!(phase::glitches([word(limit, -limit), word(-limit, limit)]), 0);
    assert_eq!(phase::glitches([word(limit + 1, 0), word(0, -limit - 1), word(i8::MIN, 0)]), 3);
}
