//! The runtime choices of `UserSettings` that no record stores (Show, Math, Invert, Trend, Hold,
//! Segments, Bode, ...) through their public accessors: each setter changes its own choice only,
//! and the digest over random changes moves if any stored choice, clamp or `*RST` rule does.
use crate::user::{SETTINGS, Setting, UserSettings};

/// Every readable choice; the menu values behind them.
fn read(u: &UserSettings) -> ([u8; 17], [u8; SETTINGS]) {
    let flags = [
        u.show(),
        u.math(),
        u.math_cutoff(),
        u8::from(u.decode_list()),
        u.invert(crate::channel::ChannelId::Ch1),
        u.invert(crate::channel::ChannelId::Ch2),
        u8::from(u.trend()),
        u.seg_choice(),
        u.bode(0),
        u.bode(1),
        u.bode(2),
        u8::from(u.bode_running()),
        u8::from(u.log_running()),
        u8::from(u.table_restore()),
        u8::from(u.on_fail_stop()),
        u.hold(),
        u.math_packed(),
    ];
    (flags, u.values())
}

/// Setter `k` with `v`. The first `FLAG_SETTERS` have their index in `read`.
fn write(u: &mut UserSettings, k: usize, v: u8) {
    let on = v & 1 == 1;
    match k {
        0 => u.set_show(v),
        1 => u.set_math(v),
        2 => u.set_math_cutoff(v),
        3 => u.set_decode_list(on),
        4 | 5 => u.set_invert(crate::channel::ChannelId::BOTH[k - 4], on),
        6 => u.set_trend(on),
        7 => u.set_seg_choice(v),
        8..=10 => u.set_bode(k - 8, v),
        11 => u.set_bode_running(on),
        12 => u.set_log_running(on),
        13 => u.set_table_restore(on),
        14 => u.set_on_fail_stop(on),
        15 => u.set_hold(v),
        16 => u.set(Setting::Acquisition, v % 4),
        17 => u.set(Setting::MeasureOn, v % 2),
        _ if v == 0 => u.reset(),
        _ => {}
    }
}

const FLAG_SETTERS: usize = 16;

#[test]
fn power_on_choices() {
    let u = UserSettings::new();
    // Bode: 100 Hz, 100 kHz, 100 points
    assert_eq!(read(&u).0, [0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 1, 0, 0, 0, 0, 0, 0]);
}

/// The other choices are at their highest option while each one is stepped.
#[test]
fn a_setter_changes_its_own_choice_only() {
    let mut full = UserSettings::new();
    full.set(Setting::Ch2Switch, 1); // with channel 2 on, Trend and Mask exclude each other
    (0..FLAG_SETTERS).for_each(|k| {
        let top = [3, 5, 4, 1, 1, 1, 1, 4, 4, 5, 3, 1, 1, 1, 1, 4][k];
        write(&mut full, k, top);
        assert_eq!(read(&full).0[k], top, "choice {k} takes its last option");
    });
    let (before, stored) = (read(&full).0, read(&full).1);
    for k in 0..FLAG_SETTERS {
        let mut u = full;
        write(&mut u, k, 0);
        let (after, now) = read(&u);
        // the stored settings: only the one this setter owns may move (Show = MeasureOn)
        for (s, (a, b)) in now.iter().zip(&stored).enumerate() {
            if !(k == 0 && s == Setting::MeasureOn as usize) {
                assert_eq!(a, b, "setter {k} changed stored setting {s}");
            }
        }
        for (i, (a, b)) in after.iter().zip(&before).enumerate() {
            // the last entry is made of Math and its cutoff
            if i < FLAG_SETTERS && i != k {
                assert_eq!(a, b, "setter {k} changed choice {i}");
            }
        }
        assert_eq!(after[k], 0, "setter {k}");
        assert_ne!(u, full, "choice {k} is part of the comparison");
    }
}

/// `*RST` keeps what its owner ends: the data log, the Bode sweep and the Restore offer.
#[test]
fn reset_keeps_the_running_owners_only() {
    let mut u = UserSettings::new();
    (0..FLAG_SETTERS).for_each(|k| write(&mut u, k, 3));
    u.reset();
    assert_eq!(read(&u).0, [0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 1, 1, 1, 1, 0, 0, 0]);
}

#[test]
fn random_changes_give_the_recorded_choices() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let (mut u, mut digest) = (UserSettings::new(), 0xCBF2_9CE4_8422_2325u64);
    for _ in 0..200_000 {
        let (r, before) = (rnd(), u);
        // mostly small options, one in eight any byte: the clamps
        let v = if r >> 40 & 7 == 0 { (r >> 32) as u8 } else { (r >> 32) as u8 % 8 };
        write(&mut u, (r % 19) as usize, v);
        let (flags, values) = read(&u);
        // the recorded digest is of the values before the measures mask's upper bits
        assert_eq!(values[Setting::MeasuresHigh as usize], 0, "no setter here chooses a type");
        let recorded = values.into_iter().take(Setting::MeasuresHigh as usize);
        for b in flags.into_iter().chain(recorded).chain([u8::from(u == before)]) {
            digest = (digest ^ u64::from(b)).wrapping_mul(0x100_0000_01B3);
        }
    }
    assert_eq!(digest, 0x4ACB_7B17_4720_DCEF, "{digest:#018X}");
}
