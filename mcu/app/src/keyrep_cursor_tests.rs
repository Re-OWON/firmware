//! The held-key travel of the cursor lines (keyrep Repeater -> ui::cursor::Cursors), moved from
//! ui/src/cursor.rs, assertions unchanged.
use crate::keyrep::{Held, Repeater};
use ui::cursor::{COL_MAX, COL_MIN, Cursors, Kind, PX_PER_DIV, ROW_MAX, ROW_MIN};
use ui::menu::Key;

/// Hold `key` from t = 0 (main loop passes every 3 ms) and return the time at which line A has
/// moved `px` pixels.
fn hold_until(c: &mut Cursors, kind: Kind, key: Key, px: i32) -> u32 {
    let start = c.cols[0] + c.rows[0];
    let mut r = Repeater::new();
    for t in (0..10_000u32).step_by(3) {
        if let Some(p) = r.update(Held::Key(key), t) {
            c.key_repeat(kind, ui::cursor::Active::A, p.key, p.repeat);
        }
        if (c.cols[0] + c.rows[0] - start).abs() >= px {
            return t;
        }
    }
    panic!("travel not reached");
}

/// The limit is 3 s; the step table is held by keyrep.rs `multiplier_follows_the_hold_time`.
#[test]
fn eight_div_of_travel_on_a_held_key_takes_at_most_3_s() {
    // The voltage lines span the 199 rows inside the frame (the whole 8 div screen); time lines
    // have 12 div.
    for (kind, key, from, px) in [
        (Kind::Time, Key::Right, COL_MIN, 8 * PX_PER_DIV),
        (Kind::Volt(scope_core::channel::ChannelId::Ch1), Key::Down, ROW_MIN, ROW_MAX - ROW_MIN),
    ] {
        let mut c = Cursors::default();
        c.cols[0] = from;
        c.rows[0] = from;
        let t = hold_until(&mut c, kind, key, px);
        assert!(t <= 3000, "{kind:?}: 8 div took {t} ms");
    }
    // and back with Left / Up from the far end
    let mut c = Cursors::default();
    c.cols[0] = COL_MAX;
    assert!(hold_until(&mut c, Kind::Time, Key::Left, 8 * PX_PER_DIV) <= 3000);
    let mut c = Cursors::default();
    c.rows[0] = ROW_MAX;
    let up = hold_until(
        &mut c,
        Kind::Volt(scope_core::channel::ChannelId::Ch1),
        Key::Up,
        ROW_MAX - ROW_MIN,
    );
    assert!(up <= 3000, "bottom to top took {up} ms");
}

#[test]
fn one_press_is_one_pixel() {
    let mut c = Cursors::default();
    let (r0, c0) = (c.rows[0], c.cols[0]);
    let mut r = Repeater::new();
    // press and release within the repeat delay, any number of times
    for i in 0..5u32 {
        let t = i * 1000;
        let p = r.update(Held::Key(Key::Down), t).unwrap();
        assert_eq!(p.repeat, 0);
        assert!(c.key_repeat(
            Kind::Volt(scope_core::channel::ChannelId::Ch1),
            ui::cursor::Active::A,
            p.key,
            p.repeat
        ));
        assert_eq!(r.update(Held::Key(Key::Down), t + 400), None);
        assert_eq!(r.update(Held::Idle, t + 450), None);
    }
    assert_eq!(c.rows[0], r0 + 5);
    assert!(c.key_repeat(Kind::Time, ui::cursor::Active::A, Key::Right, 0));
    assert_eq!(c.cols[0], c0 + 1);
}

#[test]
fn release_resets_the_rate() {
    let mut c = Cursors::default();
    let mut r = Repeater::new();
    // hold 2.5 s: x25 reached
    let mut last = 0;
    for t in (0..2500u32).step_by(3) {
        if let Some(p) = r.update(Held::Key(Key::Right), t) {
            last = p.repeat;
            c.key_repeat(Kind::Time, ui::cursor::Active::A, p.key, p.repeat);
        }
    }
    assert!(scope_core::focus::step_mult(last) == 25);
    assert_eq!(r.update(Held::Idle, 2500), None);
    // the next press moves 1 px, the first repeats (500 ms later) again 1 px each
    let before = c.cols[0];
    let p = r.update(Held::Key(Key::Right), 2600).unwrap();
    assert!(c.key_repeat(Kind::Time, ui::cursor::Active::A, p.key, p.repeat));
    assert_eq!(c.cols[0], before + 1);
    let p = r.update(Held::Key(Key::Right), 3100).unwrap();
    assert_eq!(p.repeat, 1);
    assert!(c.key_repeat(Kind::Time, ui::cursor::Active::A, p.key, p.repeat));
    assert_eq!(c.cols[0], before + 2);
}
