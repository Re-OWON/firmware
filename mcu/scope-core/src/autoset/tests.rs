//! AUTO on the signals it promises (`TABLE`), each from 10 mV/div, 1 V/div and 10 V/div: what the
//! stats block shows of a signal (docs/developer/37-stats.md) drives `Autoset` to its end, with the
//! waits of the app (`needs_two_blocks`, `counter_wait_ms`, `Autoset::envelope_ms`). Volts are
//! those at the BNC: a tenth of the ones at the tip of a 10X probe.
extern crate std;
use super::*;
use crate::measure::{COUNTER_EMPTY_MS, COUNTER_HOLD_MS, RUN_MEAN_PS};

const MV10: u8 = RANGE_MIN;
const MV20: u8 = 5;
const MV100: u8 = 7;
const MV200: u8 = 8;
const MV500: u8 = 9;
const V1: u8 = 10;
const V2: u8 = 11;
const V5: u8 = 12;
const V10: u8 = RANGE_MAX;
const STARTS: [u8; 3] = [MV10, V1, V10];

/// One level block of the stats block: 8 of its ticks, each as long as the running mean's window.
const BLOCK_MS: i64 = (8 * RUN_MEAN_PS / 1_000_000_000) as i64;
/// A signal with a longer period gives no counter reading.
const LONGEST_PERIOD_MS: i64 = 2 * BLOCK_MS;
/// A long look reads the stats block this often.
const READ_MS: u32 = 100;
/// What the counter reads of noise alone.
const NOISE_MILLI_HZ: u64 = 3_000_000_000;

/// A signal at the BNC: a sine, or a pulse that is high for `duty` percent of its period.
#[derive(Clone, Copy)]
struct Signal {
    pp_mv: i64,
    mid_mv: i64,
    milli_hz: u64,
    duty: Option<i64>,
    /// Height (codes) of the noise at 10, 20 and 50 mV/div; None = the tallest.
    noise: Option<[i32; 3]>,
}

const fn sine(pp_mv: i64, mid_mv: i64, hz: u64) -> Signal {
    Signal { pp_mv, mid_mv, milli_hz: hz * 1000, duty: None, noise: None }
}

/// `sig` on an input with this noise (codes) at 10, 20 and 50 mV/div.
const fn noisy(sig: Signal, noise: [i32; 3]) -> Signal {
    Signal { noise: Some(noise), ..sig }
}

/// From 0 V to `high_mv`.
const fn pulse(high_mv: i64, hz: u64, duty: i64) -> Signal {
    Signal {
        pp_mv: high_mv,
        mid_mv: high_mv / 2,
        milli_hz: hz * 1000,
        duty: Some(duty),
        noise: None,
    }
}

const fn dc(mv: i64) -> Signal {
    Signal { pp_mv: 0, mid_mv: mv, milli_hz: 0, duty: None, noise: None }
}

const OPEN: Signal = dc(0);

impl Signal {
    fn period_ms(self) -> i64 {
        1_000_000_i64.checked_div(self.milli_hz as i64).unwrap_or(0)
    }

    /// The middle (uV) behind `coupling`: AC takes the mean away.
    fn mid_uv(self, coupling: Coupling) -> i64 {
        match (coupling, self.duty) {
            (Coupling::Dc, _) => self.mid_mv * 1000,
            (_, None) => 0,
            (_, Some(duty)) => self.pp_mv * (50 - duty) * 10,
        }
    }

    /// Highest and lowest value from `from_ms` to `to_ms`, uV above the middle.
    fn extremes_uv(self, from_ms: i64, to_ms: i64) -> (i64, i64) {
        let half = self.pp_mv * 500;
        if self.milli_hz == 0 || to_ms - from_ms >= self.period_ms() {
            return (half, -half);
        }
        let at = |ms: i64| {
            let millionths = (ms * self.milli_hz as i64).rem_euclid(1_000_000);
            match self.duty {
                Some(duty) => half * if millionths < duty * 10_000 { 1 } else { -1 },
                None => {
                    (half as f64 * (millionths as f64 * core::f64::consts::TAU / 1e6).sin()) as i64
                }
            }
        };
        (from_ms..to_ms).map(at).fold((-half, half), |(max, min), v| (max.max(v), min.min(v)))
    }

    /// The counter finds both levels in every block and the next edge in time.
    fn countable(self) -> bool {
        let flat_ms = self.duty.map_or(0, |d| self.period_ms() * d.max(100 - d) / 100);
        self.milli_hz != 0 && self.period_ms() <= LONGEST_PERIOD_MS && flat_ms < BLOCK_MS
    }

    /// What channel `ch` shows of it in the level blocks that were the newest finished one at a
    /// time from `from_ms` to `to_ms`.
    fn seen(self, ch: &Channel, from_ms: i64, to_ms: i64) -> Seen {
        let block_end = |ms: i64| ms.div_euclid(BLOCK_MS) * BLOCK_MS;
        let (high, low) = self.extremes_uv(block_end(from_ms) - BLOCK_MS, block_end(to_ms));
        // the floor of a range is the height of its noise + 3
        let slot = range_slot(usize::from(ch.range));
        let tallest = i32::from(FLOOR_CODES[slot]) - 3;
        let noise = self.noise.and_then(|n| n.get(slot).copied()).unwrap_or(tallest);
        let code = |uv: i64| ch.pos + px_at(self.mid_uv(ch.coupling) + uv, ch.range);
        let max = (code(high) + noise / 2).clamp(-120, 119);
        let min = (code(low) - noise / 2).clamp(-120, 119);
        let milli_hz = match code(high) == code(low) {
            true => Some(NOISE_MILLI_HZ),
            false => self.countable().then_some(self.milli_hz),
        };
        let milli_hz = milli_hz.filter(|_| max - min >= COUNTED_CODES);
        Seen { max: max as i8, min: min as i8, milli_hz }
    }
}

/// One press of AUTO `key_ms` after the start of the signals: the end and its time.
fn press(user: &Setup, sig: [Signal; 2], long: bool, key_ms: i64) -> (Setup, Found, u32) {
    let (mut model, mut s) = Autoset::begin(user, long);
    let mut last: [Option<Seen>; 2] = [None; 2];
    let (mut ms, mut changed) = (0, [false; 2]);
    for _ in 0..20 {
        let see = |from_ms: u32, to_ms: u32| {
            let [from_ms, to_ms] = [from_ms, to_ms].map(|t| key_ms + i64::from(t));
            ChannelId::each(|c| {
                let ch = &s.ch[c.index()];
                ch.on.then(|| sig[c.index()].seen(ch, from_ms, to_ms))
            })
        };
        let period_ms = |seen: Option<Seen>| {
            seen.and_then(|s| 1_000_000_u64.checked_div(s.milli_hz?)).unwrap_or(0) as u32
        };
        // the counter reading does not depend on the time of the look
        let now = see(ms, ms);
        let wait_ms = |c: usize| counter_wait_ms(period_ms(last[c]), period_ms(now[c]));
        let envelope_end = model.envelope_ms().map_or(0, |e| ms + e);
        let open = |c: usize| now[c].is_some_and(|n| n.uncounted(s.ch[c].range));
        let counted_ms = |c: usize| if open(c) { COUNTER_EMPTY_MS } else { wait_ms(c) };
        let counted_ms = ms + (0..2).filter(|c| changed[*c]).map(counted_ms).max().unwrap_or(0);
        ms += if changed == [false; 2] { 0 } else { COUNTER_HOLD_MS };
        let from_ms = ms;
        model.watch(&s, see(ms, ms));
        while model.envelope_ms().is_some() && ms < envelope_end {
            ms = (ms + READ_MS).min(envelope_end);
            model.watch(&s, see(ms, ms));
        }
        // the extremes choose the next look, the counter the end
        let (step, seen) = loop {
            let counted = |s: Seen| Seen { milli_hz: s.milli_hz.filter(|_| ms >= counted_ms), ..s };
            let seen = see(from_ms, ms).map(|seen| seen.map(counted));
            let mut next = model;
            let step = next.step(&s, Rail::HIGHEST, seen, ms);
            let until_ms = match &step {
                Step::Again(n) if needs_two_blocks(n, &s, &seen) => from_ms + LEVEL_BLOCK_MS,
                Step::Again(_) => ms,
                Step::Done(..) => counted_ms,
            };
            // the app ends the last look with its time
            let until_ms = until_ms.min(DEADLINE_MS);
            if ms >= until_ms {
                model = next;
                break (step, seen);
            }
            ms = until_ms;
        };
        match step {
            Step::Again(n) => {
                changed = [0, 1].map(|c| n.ch[c] != s.ch[c]);
                (s, last) = (n, seen);
            }
            Step::Done(n, found) => return (n, found, ms),
        }
    }
    panic!("AUTO does not end");
}

/// How a row ends.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Fitted, the trigger on this channel, this timebase.
    Signal(ChannelId, Tb),
    /// Fitted in roll.
    NoFrequency,
    /// The Setup of the user.
    Nothing,
}

struct Row {
    name: &'static str,
    /// None = the channel is off.
    sig: [Option<Signal>; 2],
    coupling: Coupling,
    /// Per channel the range at the end, from each of `STARTS`.
    ranges: [[u8; 3]; 2],
    end: End,
}

/// CH1 alone.
const fn one(name: &'static str, sig: Signal, ranges: [u8; 3], end: End) -> Row {
    Row { name, sig: [Some(sig), None], coupling: Coupling::Dc, ranges: [ranges, STARTS], end }
}

const fn on(tb: Tb) -> End {
    End::Signal(ChannelId::Ch1, tb)
}

/// CH1 alone, AC coupling.
const fn ac(row: Row) -> Row {
    Row { coupling: Coupling::Ac, ..row }
}

const fn two(name: &'static str, sig: [Signal; 2], ranges: [[u8; 3]; 2], end: End) -> Row {
    Row { name, sig: [Some(sig[0]), Some(sig[1])], coupling: Coupling::Dc, ranges, end }
}

const CH2_1KHZ: End = End::Signal(ChannelId::Ch2, Tb::Us200);

#[rustfmt::skip]
const TABLE: [Row; 29] = [
    // logic, clock, PWM, serial data
    one("5 V 20 MHz clock, 10X", pulse(500, 20_000_000, 50), [MV200; 3], on(Tb::Ns10)),
    one("5 V PWM 1 kHz 5 %", pulse(5000, 1000, 5), [V2; 3], on(Tb::Us200)),
    one("3.3 V PWM 20 kHz 95 %", pulse(3300, 20_000, 95), [V1; 3], on(Tb::Us10)),
    one("5 V servo 50 Hz 5 %", pulse(5000, 50, 5), [V2; 3], on(Tb::Ms5)),
    one("3.3 V UART, 4000 edges/s", pulse(3300, 4000, 60), [V1; 3], on(Tb::Us50)),
    // the probe compensation output
    one("3.3 V 1 kHz, 10X", pulse(330, 1000, 50), [MV100; 3], on(Tb::Us200)),
    // nothing, or a DC voltage
    one("open input", OPEN, STARTS, End::Nothing),
    ac(one("open input, AC", OPEN, STARTS, End::Nothing)),
    one("1.5 V battery", dc(1500), [MV500; 3], End::NoFrequency),
    one("12 V rail", dc(12_000), [V5; 3], End::NoFrequency),
    ac(one("3.3 V rail, AC", dc(3300), [V2; 3], End::NoFrequency)),
    ac(one("12 V rail, AC", dc(12_000), [V5; 3], End::NoFrequency)),
    // mains
    one("60 Vpp 50 Hz, 10X", sine(6000, 0, 50), [V1, V1, V2], on(Tb::Ms5)),
    one("20 V rectified 100 Hz, 10X", sine(2000, 1000, 100), [MV500; 3], on(Tb::Ms2)),
    // ripple on a rail
    one("5 V rail, 100 mVpp ripple", sine(100, 5000, 100_000), [V2; 3], End::NoFrequency),
    ac(one("50 mVpp ripple 100 kHz, AC", sine(50, 5000, 100_000), [MV10, MV20, MV20], on(Tb::Us2))),
    // car
    one("80 V injector 100 Hz 2 %, 10X", pulse(8000, 100, 2), [V2; 3], on(Tb::Ms2)),
    one("14 V injector 7 Hz 10 %, 10X", pulse(1400, 7, 10), [MV500; 3], on(Tb::Ms50)),
    one("5 V hall sensor 5 Hz", pulse(5000, 5, 50), [V2; 3], on(Tb::Ms50)),
    // audio
    one("20 Vpp 20 Hz", sine(20_000, 0, 20), [V5; 3], on(Tb::Ms10)),
    one("50 mVpp 1 kHz", sine(50, 0, 1000), [MV10, MV20, MV20], on(Tb::Us200)),
    // the lower limits
    one("20 mVpp 1 kHz", sine(20, 0, 1000), [MV10; 3], on(Tb::Us200)),
    one("20 mVpp 50 Hz", sine(20, 0, 50), [MV10; 3], on(Tb::Ms5)),
    one("3.3 V 2 Hz", pulse(3300, 2, 50), [V1; 3], on(Tb::Ms100)),
    // two channels
    two("200 mVpp and 4 Vpp 1 kHz", [sine(200, 0, 1000), sine(4000, 0, 1000)],
        [[MV100; 3], [V2; 3]], on(Tb::Us200)),
    two("5 V rail and 3.3 V 1 kHz", [dc(5000), pulse(3300, 1000, 50)],
        [[V2, V2, V1], [V2; 3]], CH2_1KHZ),
    two("open input and 3.3 V 1 kHz", [OPEN, pulse(3300, 1000, 50)],
        [STARTS, [V2; 3]], CH2_1KHZ),
    // the noise at 50 mV/div makes it look too tall for 10 mV/div
    two("20 mVpp twice", [noisy(sine(20, 0, 1000), [16, 8, 6]); 2],
        [[MV10; 3]; 2], on(Tb::Us200)),
    // 20 mV/div shows it small enough for 10 mV/div, where it is too tall
    two("28 mVpp twice", [noisy(sine(28, 0, 1000), [28, 2, 6]); 2],
        [[MV20; 3]; 2], on(Tb::Us200)),
];

/// The user's Setup of `row`, with a trigger, a timebase and a position AUTO has to replace.
fn user(row: &Row, range: u8) -> Setup {
    let mut s =
        Setup { tb: Tb::Us20, slope: Slope::Falling, sweep: Sweep::Normal, ..Setup::default() };
    s.h_pos_ps = 1_000_000;
    for (ch, sig) in s.ch.iter_mut().zip(row.sig) {
        (ch.range, ch.pos, ch.coupling, ch.on) = (range, 10, row.coupling, sig.is_some());
    }
    s
}

/// The keys of a row: at different places in the signal and in the level block.
fn keys_ms() -> impl Iterator<Item = i64> {
    (0..12).map(|k| 10_000 + 137 * k)
}

impl Row {
    /// The time AUTO may take: 3 s, and 5 s from a range far off, below 20 Hz, up to 50 mVpp and
    /// for a voltage behind AC coupling.
    fn limit_ms(&self, start: u8) -> u32 {
        let difficult = |s: &Signal| s.period_ms() > 50 || (1..=50).contains(&s.pp_mv);
        let behind_ac = self.coupling == Coupling::Ac && self.end == End::NoFrequency;
        let hard = start != V1 || behind_ac || self.sig.iter().flatten().any(difficult);
        if hard { DEADLINE_MS } else { 3000 }
    }

    /// Where the middle of channel `c` is at the end `s`, px above the screen centre.
    fn mid_px(&self, s: &Setup, c: usize) -> i32 {
        let sig = self.sig[c].unwrap_or(OPEN);
        s.ch[c].pos + px_at(sig.mid_uv(s.ch[c].coupling), s.ch[c].range)
    }

    fn check(&self, start_no: usize, key_ms: i64, long: bool) -> u32 {
        let start = STARTS[start_no];
        let u = user(self, start);
        let sig = self.sig.map(|s| s.unwrap_or(OPEN));
        let (s, found, ms) = press(&u, sig, long, key_ms);
        let at = std::format!("{} from range {start}, key at {key_ms}: {ms} ms", self.name);
        assert!(ms <= self.limit_ms(start), "{at}");
        assert_eq!(s.ch.map(|c| c.range), self.ranges.map(|r| r[start_no]), "{at}");
        if self.end == End::Nothing {
            assert!(found == Found::Nothing && s == u, "{at} {found:?}");
            return ms;
        }
        for ch in [ChannelId::Ch1, ChannelId::Ch2].into_iter().filter(|ch| s.ch[ch.index()].on) {
            let off_px = self.mid_px(&s, ch.index()) - Place::of(ch, self.sig[1].is_some()).px;
            assert!(off_px.abs() <= 2, "{at} {ch:?} {off_px} px");
        }
        let coupling = if self.end == End::NoFrequency { Coupling::Dc } else { self.coupling };
        assert_eq!(s.ch[0].coupling, coupling, "{at}");
        assert_eq!(s.sweep, Sweep::Auto, "{at}");
        let End::Signal(source, tb) = self.end else {
            assert_eq!((found, s.tb), (Found::NoFrequency, ROLL_TB), "{at}");
            return ms;
        };
        assert_eq!((found, s.trig_source, s.tb), (Found::Signal, source, tb), "{at}");
        assert_eq!((s.slope, s.h_pos_ps), (Slope::Rising, 0), "{at}");
        let level_px = s.trig_level_px + s.ch[source.index()].pos;
        assert!((level_px - self.mid_px(&s, source.index())).abs() <= 2, "{at} level {level_px}");
        ms
    }
}

/// Fault: a signal people measure ends off screen, too small, untriggered or in a timebase that
/// does not show it, or AUTO takes longer than it says.
#[test]
fn auto_fits_the_signals_it_promises_from_near_and_far_ranges() {
    for row in &TABLE {
        let longest_ms = [0, 1, 2].map(|start| keys_ms().map(|k| row.check(start, k, false)).max());
        std::println!("{}: {:?} ms", row.name, longest_ms.map(Option::unwrap_or_default));
    }
}

/// Fault: a signal above GND that is too tall for the largest range ends with the trigger level at
/// GND, where it never crosses: the picture runs through. Of the second one, 36 to 52 V, position 0
/// has only the lowest 4 V on screen; the end of the position span has all of it.
#[test]
fn a_signal_too_tall_for_the_largest_range_gets_a_level_it_crosses() {
    for (sig, pos) in [(pulse(48_000, 1000, 50), 0), (sine(16_000, 44_000, 1000), -POS_SPAN)] {
        let u = user(&one("", sig, STARTS, on(Tb::Us200)), V10);
        let (s, found, _) = press(&u, [sig, OPEN], false, 10_000);
        assert_eq!((found, s.ch[0].range, s.ch[0].pos), (Found::Signal, V10, pos));
        let [low_px, high_px] =
            [-500, 500].map(|k| pos + px_at(sig.mid_mv * 1000 + sig.pp_mv * k, V10));
        let level_px = pos + s.trig_level_px;
        assert!(low_px < level_px && level_px < high_px, "{low_px} < {level_px} < {high_px}");
        assert!(level_px <= LEVEL_SPAN_PX, "{level_px}");
        assert!(pos == 0 || high_px <= LEVEL_SPAN_PX, "{high_px}");
    }
}

/// Fault: one level block shows only the upper part of a slow signal from near GND to 60 V, and
/// AUTO ends at -3 divisions or at 0, depending on when the key came.
#[test]
fn a_slow_signal_from_ground_up_stays_at_position_zero() {
    let sig = Signal { milli_hz: 2500, ..sine(57_000, 31_500, 1) };
    for (start, key_ms) in STARTS.into_iter().flat_map(|r| keys_ms().map(move |k| (r, k))) {
        let u = user(&one("", sig, STARTS, on(Tb::Ms100)), start);
        for long in [false, true] {
            let (s, found, ms) = press(&u, [sig, OPEN], long, key_ms);
            let at = std::format!("range {start}, key at {key_ms}, {long}: {ms} ms");
            assert_eq!((found, s.ch[0].range, s.ch[0].pos), (Found::Signal, V10, 0), "{at}");
            assert!(ms <= DEADLINE_MS, "{at}");
        }
    }
}

/// Fault: with both channels on, the look at -3 divisions falls between two pulses of 10 to 50 V,
/// and AUTO ends with the low level at +2 divisions and the pulses off the screen.
#[test]
fn a_slow_pulse_that_a_later_look_misses_stays_on_screen() {
    for (mv, start_pos) in [10_000, -10_000].into_iter().flat_map(|mv| [(mv, 0), (mv, 75)]) {
        let sig = Signal {
            pp_mv: 40_000,
            mid_mv: 3 * mv,
            milli_hz: 2500,
            duty: Some(if mv > 0 { 5 } else { 95 }),
            noise: None,
        };
        for key_ms in keys_ms() {
            let mut u = user(&two("", [sig, OPEN], [STARTS; 2], End::NoFrequency), V10);
            u.ch[0].pos = start_pos * mv.signum() as i32;
            let (s, _, ms) = press(&u, [sig, OPEN], false, key_ms);
            let ch = s.ch[0];
            let far_px = ch.pos + px_at(5 * mv * 1000, ch.range);
            let at = std::format!("{mv} mV from {start_pos} px, key at {key_ms}: {ms} ms, {ch:?}");
            // a press all of whose looks fall between two pulses fits the low level alone
            assert!(ch.range < V10 || far_px.abs() <= LEVEL_SPAN_PX, "{at} {far_px} px");
            assert!(ms <= DEADLINE_MS, "{at}");
        }
    }
}

/// Fault: a slow +-60 V square, of which each look shows one half, sends the trace up and down
/// until the time of AUTO is over, and it ends on the side of the last look.
#[test]
fn a_signal_seen_on_both_sides_of_ground_goes_back_to_position_zero_for_good() {
    let line = |code: i8| [Some(Seen { max: code, min: code, milli_hz: None }), None];
    let mut u = user(&one("", OPEN, STARTS, End::Nothing), V10);
    u.ch[0].pos = 0;
    let (mut model, at_0) = Autoset::begin(&u, false);
    let Step::Again(down) = model.step(&at_0, Rail::HIGHEST, line(119), 0) else { panic!() };
    assert_eq!(down.ch[0].pos, -POS_SPAN);
    let Step::Again(back) = model.step(&down, Rail::HIGHEST, line(-120), 810) else { panic!() };
    assert_eq!(back.ch[0].pos, 0);
    let Step::Done(end, _) = model.step(&back, Rail::HIGHEST, line(119), 1620) else { panic!() };
    assert_eq!(end.ch[0].pos, 0);
}

/// Fault: the ripple of a 48 V supply, wholly above the screen of the largest range at position 0,
/// or below it, ends without a trace and without a trigger.
#[test]
fn a_signal_wholly_above_or_below_the_largest_range_ends_on_screen() {
    for (start, mid_mv) in STARTS.into_iter().flat_map(|r| [(r, 44_500), (r, -44_500)]) {
        let sig = sine(7000, mid_mv, 1000);
        let u = user(&one("", sig, STARTS, on(Tb::Us200)), start);
        let (s, found, ms) = press(&u, [sig, OPEN], false, 10_000);
        let ch = s.ch[0];
        let [low_px, high_px] =
            [-500, 500].map(|k| ch.pos + px_at(sig.mid_mv * 1000 + sig.pp_mv * k, ch.range));
        let level_px = ch.pos + s.trig_level_px;
        let at =
            std::format!("{mid_mv} mV from range {start}: {low_px} < {level_px} < {high_px} px");
        assert_eq!((found, ch.range, ch.coupling), (Found::Signal, V10, Coupling::Dc), "{at}");
        assert!(-LEVEL_SPAN_PX <= low_px && high_px <= LEVEL_SPAN_PX, "{at}");
        assert!(low_px < level_px && level_px < high_px && ms <= DEADLINE_MS, "{at}, {ms} ms");
    }
}

/// Fault: AUTO again on a signal that came after an end without one searches with looks of 2 s and
/// ends without its frequency.
#[test]
fn the_second_press_fits_a_signal_with_a_frequency_as_the_first() {
    for row in TABLE.iter().filter(|row| matches!(row.end, End::Signal(..))) {
        let longest_ms = [0, 1, 2].map(|start| keys_ms().map(|k| row.check(start, k, true)).max());
        std::println!("{}: {:?} ms", row.name, longest_ms.map(Option::unwrap_or_default));
    }
}

/// The second press after a first one from `start`, with `sig` slower than the counter reads: a
/// fitted height in roll, all of it on screen.
fn check_second_press(name: &str, sig: Signal, start: u8) {
    let row = one("", sig, STARTS, End::NoFrequency);
    for key_ms in keys_ms() {
        let (first, found, first_ms) = press(&user(&row, start), [sig, OPEN], false, key_ms);
        assert!(found != Found::Signal && first_ms <= DEADLINE_MS, "{name} {found:?} {first_ms}");
        let (s, found, ms) = press(&first, [sig, OPEN], true, key_ms + 9000);
        let at = std::format!("{name} from range {start}, key at {key_ms}: {ms} ms, {:?}", s.ch[0]);
        assert!(ms <= DEADLINE_MS, "{at}");
        assert_eq!((found, s.tb), (Found::NoFrequency, ROLL_TB), "{at}");
        let half_px = px_at(sig.pp_mv * 500, s.ch[0].range);
        // 4 divisions each side of the centre, the signal at least 1.6 tall
        assert!(row.mid_px(&s, 0).abs() + half_px <= 4 * PX_PER_DIV, "{at}");
        assert!(2 * half_px >= 40, "{at}");
    }
}

/// Fault: a signal below 2 Hz has part of its height off screen after the second press.
#[test]
fn the_second_press_shows_the_whole_height_of_one_hertz() {
    for start in STARTS {
        check_second_press("3.3 V 1 Hz", pulse(3300, 1, 50), start);
        check_second_press("2 Vpp 1 Hz", sine(2000, 0, 1), start);
        check_second_press("20 mVpp 1 Hz", sine(20, 0, 1), start);
    }
    check_second_press("12 V 1 Hz", pulse(12_000, 1, 50), V1);
    check_second_press("12 V 1 Hz", pulse(12_000, 1, 50), V10);
}

/// Fault: 12 V at 1 Hz is cut off at the top after both presses. The first press can fall into the
/// low half of the period and end at 10 mV/div with nothing; the second has the time of two looks.
#[test]
fn the_second_press_shows_the_whole_height_of_twelve_volts_from_ten_millivolts() {
    check_second_press("12 V 1 Hz", pulse(12_000, 1, 50), MV10);
}

/// Fault: the second press on an open input changes the Setup or takes more than 5 s.
#[test]
fn the_second_press_on_an_open_input_ends_with_the_setup_of_the_user() {
    for start in STARTS {
        let u = user(&one("", OPEN, STARTS, End::Nothing), start);
        let (s, found, ms) = press(&u, [OPEN; 2], true, 0);
        assert!(s == u && found == Found::Nothing && ms <= DEADLINE_MS, "{start} {found:?} {ms}");
    }
}

/// Fault: two ranges that each send the look to the other make AUTO run until its time is over.
#[test]
fn a_range_shown_too_small_is_not_tried_again() {
    let line = |code: i8| [Some(Seen { max: code, min: code, milli_hz: None }), None];
    let mut u = user(&one("", OPEN, STARTS, End::Nothing), V2);
    u.ch[0].pos = 0;
    let (mut model, at_2v) = Autoset::begin(&u, false);
    // 37 px off GND at 2 V/div: 74 px at 1 V/div, inside the position span
    let Step::Again(at_1v) = model.step(&at_2v, Rail::HIGHEST, line(37), 0) else { panic!() };
    assert_eq!((at_1v.ch[0].range, at_1v.ch[0].pos), (V1, -74));
    // 1 V/div shows it 76 px off GND: outside
    let Step::Again(back) = model.step(&at_1v, Rail::HIGHEST, line(2), 700) else { panic!() };
    assert_eq!(back.ch[0].range, V2);
    let Step::Done(end, _) = model.step(&back, Rail::HIGHEST, line(0), 1400) else { panic!() };
    assert_eq!(end.ch[0].range, V2);
}
