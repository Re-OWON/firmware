//! What a `Key` reads: the window with its pre-roll, or for the event list the written part of the
//! whole record; and which keys are the same job.
use super::key::LIVE_PREROLL;
use super::*;
use crate::acq::Depth;
use crate::decode::list::{Fault, Kind};
use crate::decode::menu::{BAUDS, CAN_RATES, DEFAULT, DecodeItem};
use crate::decode::patterns::{MEANINGS, PATTERNS, Pattern};
use crate::decode::test_support::pops;
use crate::take::{Config, LIVE_DECODE_MAX, Lane, Plan};
use crate::timebase::Tb;

const RATE: u32 = 1_000_000;

fn window_keys() -> Vec<Key> {
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let mut out = Vec::new();
    for mode in [Mode::Pass, Mode::Zip(2), Mode::Zip(32), Mode::Interp(5)] {
        for win_start in [0, 1, 999, 20_000, 65_535] {
            for win_len in [0, 300, 4096] {
                out.push(Key::new(5, on, Window::new(mode, win_start, win_len), RATE));
            }
        }
    }
    out
}

/// Ends of a written part at and around the record's ends, past them and inside.
fn parts(n: u32) -> Vec<(u32, u32)> {
    let at = [0, 1, 2, 20, 3000, n / 2, n - 2, n - 1, n, n + 1, u32::MAX];
    at.into_iter().flat_map(|lo| at.into_iter().map(move |hi| (lo, hi))).collect()
}

/// (first, length) the event list reads of the part `written` of `n` samples. The unwritten tail is
/// held in 16 bits, so a 64K record without a written sample at 0 reads one.
fn list_read(n: u32, written: (u32, u32)) -> (u32, u32) {
    let hi = written.1.min(n);
    let lo = written.0.min(hi);
    (lo, if n - hi == 65_536 { 1 } else { hi - lo })
}

#[test]
fn a_window_key_reads_the_window_and_its_preroll() {
    for held in window_keys() {
        let Reads::Window(win) = held.reads else { panic!("a window key") };
        for live in [false, true] {
            let k = held.with_live(live);
            let start = win.first() as u32;
            let pre = start.min(if live { LIVE_PREROLL } else { 65_535 });
            let span = win.span();
            let len = if span == 0 { 0 } else { pre + span };
            let want = DecodeTake { first: start - pre, len, lane: Lane::channel(false), live };
            assert_eq!(k.take(), want, "{k:?}");
            assert_eq!((k.origin(), k.preroll()), (start, pre), "{k:?}");
            assert_eq!(k.starts_inside(0), start > pre, "{k:?}");
        }
    }
}

#[test]
fn a_list_key_reads_the_written_part() {
    for from in window_keys().into_iter().step_by(7) {
        for depth in Depth::ALL {
            let n = depth.samples();
            for written in parts(n) {
                let k = from.listing_part(depth, written);
                let (first, len) = list_read(n, written);
                assert_eq!(k.len(), len, "{depth:?} {written:?}");
                assert_eq!((k.preroll(), k.starts_inside(0), k.live()), (0, false, false));
                // an empty part is not read
                if len > 0 {
                    let lane = Lane::channel(false);
                    assert_eq!(k.take(), DecodeTake { first, len, lane, live: false });
                    assert_eq!(k.origin(), first, "{depth:?} {written:?}");
                }
            }
            assert_eq!(from.listing(depth), from.listing_part(depth, (0, n)));
        }
        let live = from.with_live(true);
        assert_eq!(live.listing_part(Depth::K8, (5, 90)), live, "RUN: the window's decode");
    }
}

/// The job restarts when the read changes, and only then: the window a list key was made from does
/// not matter.
#[test]
fn list_keys_are_equal_for_the_same_read() {
    let from = window_keys();
    let all: Vec<_> = Depth::ALL
        .into_iter()
        .flat_map(|d| parts(d.samples()).into_iter().map(move |w| (d, w)))
        .filter(|&(d, w)| list_read(d.samples(), w).1 > 0)
        .collect();
    for &(d, w) in &all {
        let k = from[0].listing_part(d, w);
        assert_eq!(k, from[from.len() - 1].listing_part(d, w));
        assert!(!from.contains(&k), "a list key is no window key");
        for &(e, v) in &all {
            let same = (d, list_read(d.samples(), w)) == (e, list_read(e.samples(), v));
            assert_eq!(k == from[0].listing_part(e, v), same, "{d:?} {w:?} / {e:?} {v:?}");
        }
    }
}

/// A roll record that just started: no read, and the job says so (done, no page). A 64K record
/// without a written sample (the unwritten tail of 65536 does not fit its 16 bits) reads one
/// sample, which lists nothing: the job ends done, without entries or page.
#[test]
fn a_list_of_an_empty_part_ends_without_a_read() {
    for depth in Depth::ALL {
        let n = depth.samples();
        for at in [0, 1, n / 2, n - 1, n] {
            let k = window_keys()[4].listing_part(depth, (at, at));
            let mut j = DecodeJob::new();
            let take = j.run_take(Some(k), 0, false);
            if (depth, at) == (Depth::K64, 0) {
                let take = take.expect("the one-sample read");
                assert_eq!((take.first, take.len), (0, 1));
                j.run_begin(take, 0);
                j.feed(&[0]);
                j.run_end(0, 0);
                assert_eq!(j.run_take(Some(k), 0, false), None, "one read only");
                assert_eq!((j.entries().0.len(), j.page().is_none()), (0, true));
                assert_eq!((j.phase(), j.page(), j.stats().span), (Phase::Done, None, 1));
                continue;
            }
            assert_eq!(take, None, "{depth:?} at {at}");
            assert_eq!((j.phase(), j.page(), j.stats().span), (Phase::Done, None, 0));
        }
    }
}

/// The setup of a run at 50 us/div with `depth`, CH1 on, decode input CH1.
fn running(depth: Depth) -> Setup {
    let mut s = Setup { tb: Tb::Us50, depth, ..Setup::default() };
    s.ch[0].on = true;
    s
}

/// The record samples [first, end) the take plan reads for the live key `k`.
fn planned(k: Key, s: &Setup) -> (u32, u32) {
    let config = Config {
        display: setup::display_window(s, &RecordView::RUNNING),
        depth: s.depth.samples(),
        ch_on: [true, false],
        measure: false,
        measure_math: false,
        fft: None,
        defer_compute: false,
        arena_busy: false,
        decode: Some(k.take()),
        meas_age: None,
    };
    let plan = Plan::new(config).expect("a plan");
    let first = k.first() + plan.decode_skip();
    (first, first + plan.decode_len())
}

/// While the scope runs, the frames at the trigger are listed under their place in the trace, also
/// at the lengths whose window is longer than a read: a user sees an empty bus row otherwise.
#[test]
fn a_running_record_lists_the_frames_at_the_trigger() {
    // a frame is shorter than `TRIGGER_LEAD` at every rate below
    let baud = BAUDS.iter().position(|&b| b == 460_800).expect("a rate of the menu");
    let on = DecodeItem::Baud.put(DecodeItem::Decode.put(DEFAULT, 1), baud as _);
    for (depth, read) in [
        (Depth::K8, (0, 7750)),
        (Depth::S16K, (3750, 11_942)),
        (Depth::K32, (13_312, 21_504)),
        (Depth::K64, (29_696, 37_888)),
    ] {
        let s = running(depth);
        let k = want(on, false, Some(&s), &RecordView::RUNNING, |_| false).expect("a live key");
        assert_eq!(planned(k, &s), read, "{depth:?}");
        // one byte ends before the trigger sample, the next starts at it
        let (trigger, bit) = (depth.samples() / 2, k.sample_rate() / 460_800);
        let sent = [(trigger - 12 * bit, b'A'), (trigger, b'B')];
        let level = |i: u32| {
            sent.iter().all(|&(at, byte)| match i.checked_sub(at).map(|n| n / bit) {
                Some(0) => false,
                Some(n @ 1..=8) => byte >> (n - 1) & 1 == 1,
                _ => true,
            })
        };
        let rec: Vec<u16> = (0..depth.samples())
            .map(|i| i16::from(if level(i) { 50i8 } else { -50 }) as u16)
            .collect();
        let mut j = DecodeJob::new();
        for ms in [0, LIVE_PERIOD_MS] {
            let take = j.run_take(Some(k), ms, false).expect("a live read");
            j.run_begin(take, 0);
            j.feed(&rec[read.0 as usize..read.1 as usize]);
            j.run_end(ms, 0);
        }
        let got: Vec<_> = j.entries().0.iter().map(|e| (e.start, e.byte())).collect();
        assert_eq!(got, sent.map(|(at, byte)| (at - k.origin(), byte)), "{depth:?}");
        // the part the bus row marks: what is read, less the pre-roll
        let part = (read.0 + k.preroll() - k.origin(), read.1 - k.origin());
        assert_eq!(j.entries().2, (depth != Depth::K8).then_some(part), "{depth:?}");
    }
}

/// A read of a part of the window that has no swing: the rest can have a signal, so a user who sees
/// the bursts on the screen must not be told "No signal".
#[test]
fn a_flat_part_of_a_running_record_is_not_called_flat() {
    let on = DecodeItem::Decode.put(DEFAULT, 1);
    let s = running(Depth::K64);
    let k = want(on, false, Some(&s), &RecordView::RUNNING, |_| false).expect("a live key");
    let mut j = DecodeJob::new();
    let take = j.run_take(Some(k), 0, false).expect("a live read");
    j.run_begin(take, 0);
    j.feed(&[50; LIVE_DECODE_MAX as usize]);
    j.run_end(0, 0);
    assert_eq!((j.phase(), j.idle()), (Phase::Done, None));
}

/// A read around the trigger stays inside the window; without the trigger in the window it lies at
/// the window's start, and a held key reads the whole window.
#[test]
fn the_read_around_the_trigger_stays_in_the_window() {
    let s = running(Depth::K32);
    let window = Window::new(Mode::Pass, 1384, 30_000);
    let held = Key::new(5, DecodeItem::Decode.put(DEFAULT, 1), window, RATE);
    let live = held.with_live(true);
    let from_start = (360, 8552);
    for (trigger, read) in [
        (-1, from_start),
        (1383, from_start),
        (1384, from_start),
        (1384 + 2048, from_start),
        (1384 + 2049, (361, 8553)),
        (31_383, (23_192, 31_384)),
        (31_384, from_start),
    ] {
        assert_eq!(planned(live.around(trigger), &s), read, "trigger {trigger}");
        assert_eq!(held.around(trigger), held);
    }
}

/// The entries (kind, window sample, value) a run with a serial trigger lists of one `pattern` at
/// `rate` bit/s whose bit `at` / 2 lies on the trigger sample; the line rests before and after it.
fn listed_with_a_serial_trigger(
    (depth, tb): (Depth, Tb),
    (protocol, rates): (Protocol, &[u32]),
    rate: u32,
    (pattern, half_bit): (&Pattern, u32),
) -> (Key, Vec<(Kind, u32, u32)>) {
    let rate_item = rates.iter().position(|&r| r == rate).expect("a rate of the menu");
    let options = DecodeItem::Decode.put(DEFAULT, 1 + protocol as u8);
    let options = DecodeItem::Baud.put(options, rate_item as u8);
    let mut s = Setup { tb, trig_decode: PackedOptions::new(options), ..running(depth) };
    s.trig_qual.kind = TrigKind::Serial;
    let k = want(options, false, Some(&s), &RecordView::RUNNING, |_| false).expect("a live key");
    let (sps, trigger) = (u64::from(k.sample_rate()), depth.samples() / 2);
    let start = trigger - (u64::from(half_bit) * sps / u64::from(2 * rate)) as u32;
    let level = |i: u32| {
        let bit = i.checked_sub(start).map_or(0, |n| u64::from(n) * u64::from(rate) / sps);
        pattern.level(bit.min(u64::from(pattern.nbits) - 1) as usize)
    };
    let (first, end) = planned(k, &s);
    assert_eq!(end - first, LIVE_DECODE_MAX);
    let rec: Vec<u16> =
        (first..end).map(|i| i16::from(if level(i) { 50i8 } else { -50 }) as u16).collect();
    let mut j = DecodeJob::new();
    for ms in [0, LIVE_PERIOD_MS] {
        let take = j.run_take(Some(k), ms, false).expect("a live read");
        j.run_begin(take, 0);
        j.feed(&rec);
        j.run_end(ms, 0);
    }
    (k, j.entries().0.iter().map(|e| (e.kind, e.start, e.value)).collect())
}

/// With trigger Type Serial the byte that triggered is listed at its place while the scope runs: a
/// user who waits for a byte of a slow line sees an empty bus row otherwise. At 64K and 1 ms/div a
/// 9600 Bd byte and the idle time before it are longer than a read: not listed.
#[test]
fn a_running_record_lists_the_byte_of_a_serial_trigger() {
    // one idle bit, the byte 0xA7, idle; the trigger lies in the middle of the stop bit
    let mut byte = Pattern { nbits: 12, levels: [0; 16], ..PATTERNS[0] };
    byte.levels[..2].copy_from_slice(&(1u16 | 0xA7 << 2 | 3 << 10).to_le_bytes());
    let trigger_half_bit = 2 * 10 + 1;
    for (depth, rate, is_listed) in
        [(Depth::K32, 9600, true), (Depth::K64, 19_200, true), (Depth::K64, 9600, false)]
    {
        let (k, got) = listed_with_a_serial_trigger(
            (depth, Tb::Ms1),
            (Protocol::Uart, &BAUDS),
            rate,
            (&byte, trigger_half_bit),
        );
        // the start bit's edge is 9.5 bits before the trigger
        let edge = depth.samples() / 2 - k.origin() - k.sample_rate() * 19 / (2 * rate);
        let values: Vec<_> = got.iter().map(|&(kind, _, value)| (kind, value)).collect();
        assert_eq!(values, [(Kind::Data, 0xA7)][..usize::from(is_listed)], "{depth:?} {rate}");
        for (_, start, _) in got {
            assert!(start.abs_diff(edge) <= 1, "{depth:?} {rate}: {start}, sent at {edge}");
        }
    }
}

/// LIN and CAN trigger behind the identifier, so the rest of the frame lies after the trigger: at
/// 64K the frame is listed whole, with its checksum. The longer lead of a UART byte would cut both.
#[test]
fn a_running_record_lists_the_lin_or_can_frame_of_a_serial_trigger() {
    let (lin, can) = ((Protocol::Lin, &BAUDS[..8]), (Protocol::Can, &CAN_RATES[..]));
    // LIN: 6 idle bits, break 13, delimiter 1, sync 10, identifier 9.5. CAN: 8 idle bits, 19 bits
    // up to the DLC and 2 stuff bits, the last one's middle
    let (lin_at, can_at) = (2 * (6 + 13 + 1 + 10) + 19, 2 * (8 + 20) + 1);
    for (bus, tb, rate, p, half_bit) in
        [(lin, Tb::Us500, 115_200, 1, lin_at), (can, Tb::Us200, 250_000, 3, can_at)]
    {
        let sent = (&PATTERNS[p], half_bit);
        let (_, got) = listed_with_a_serial_trigger((Depth::K64, tb), bus, rate, sent);
        let what = format!("{:?} {rate} at {tb:?}: {got:?}", bus.0);
        let of = |want: Kind| got.iter().filter(move |e| e.0 == want).map(|e| e.2);
        assert!(of(Kind::Id).eq([u32::from(MEANINGS[p].id)]), "{what}");
        let data = MEANINGS[p].data.iter().map(|&b| u32::from(b));
        assert!(of(Kind::Data).eq(data) && of(Kind::Check).count() == 1, "{what}");
    }
}

/// Sample at which the live read of a 32K record starts, with the trigger in its middle.
const K32_READ_START: u32 = 13_312;

/// What the bus row lists of `protocol` in a 32K record `wave(samples/s)` of [CH1, CH2]: (while the
/// scope runs, after Run/Stop).
fn listed_running_and_held(
    tb: Tb,
    protocol: Protocol,
    wave: impl Fn(u32) -> Vec<[u16; 2]>,
) -> [Vec<(Kind, u32, Fault)>; 2] {
    let options = DecodeItem::Decode.put(DEFAULT, 1 + protocol as u8);
    let mut s = Setup { tb, ..running(Depth::K32) };
    s.ch[1].on = true;
    [false, true].map(|held| {
        let k = want(options, false, Some(&s), &RecordView::RUNNING, |_| held).expect("a key");
        let rec = wave(k.sample_rate());
        let mut j = DecodeJob::new();
        for ms in [0, LIVE_PERIOD_MS] {
            let take = j.run_take(Some(k), ms, false).expect("a read");
            assert_eq!(take.first, if held { 0 } else { K32_READ_START });
            let len = if held { take.len } else { take.len.min(LIVE_DECODE_MAX) };
            let read = &rec[take.first as usize..(take.first + len) as usize];
            j.run_begin(take, 0);
            match take.lane {
                Lane::DecodePairs => j.feed_pairs(read),
                _ => j.feed(&read.iter().map(|p| p[0]).collect::<Vec<_>>()),
            }
            j.run_end(ms, 0);
        }
        j.entries().0.iter().map(|e| (e.kind, e.value, e.fault)).collect()
    })
}

/// A running scope whose read starts between two slots of a 1-Wire byte lists the transfer after
/// the next reset only: the slots before it have no known place in a byte, and the user would read
/// bytes that were never sent.
#[test]
fn a_running_record_lists_no_shifted_onewire_byte() {
    let low_high = |low: u32, high: u32| [(false, low * 1000), (true, high * 1000)];
    let slots = |byte: u8| {
        (0..8)
            .flat_map(move |k| if byte >> k & 1 == 1 { low_high(6, 69) } else { low_high(60, 15) })
    };
    let transfer = |bytes: &[u8]| -> Vec<(bool, u32)> {
        let reset = [low_high(500, 30), low_high(120, 300)].into_iter().flatten();
        reset.chain(bytes.iter().flat_map(|&b| slots(b))).collect()
    };
    let (first, second) = ([0xCC, 0xBE, 0x50, 0x05, 0x4B, 0x46, 0x7F, 0xFF, 0x0C], [0xCC, 0x44]);
    let [running, held] = listed_running_and_held(Tb::Ms2, Protocol::OneWire, |rate| {
        let sample = 1_000_000_000 / rate;
        // the read starts 5 us before the fourth slot of 0x05, more than its pre-roll after the
        // reset
        let sent: u32 = transfer(&first[..3]).iter().map(|r| r.1).sum::<u32>() + 3 * 75_000;
        let mut runs = vec![(true, K32_READ_START * sample + 5000 - sent)];
        runs.extend(transfer(&first));
        runs.push((true, 200_000));
        runs.extend(transfer(&second));
        runs.push((true, 40_000_000));
        pops(&runs, sample).into_iter().map(|p| [p, p]).collect()
    });
    let listed = |bytes: &[u8]| {
        let data = bytes[1..].iter().map(|&b| (Kind::Data, u32::from(b), Fault::None));
        [(Kind::Reset, 1, Fault::None), (Kind::RomCommand, u32::from(bytes[0]), Fault::None)]
            .into_iter()
            .chain(data)
            .collect::<Vec<_>>()
    };
    assert_eq!(held, [listed(&first), listed(&second)].concat());
    assert_eq!(running, listed(&second));
}

/// A running scope whose read starts inside an SPI burst lists the words after the next pause of
/// the clock only, the first one whole: the bits before it have no known place in a word. A read
/// that starts in a pause, or at the last bit before one, lists the burst after it.
#[test]
fn a_running_record_lists_no_shifted_spi_word() {
    const BIT: u32 = 20;
    let (first, second) = ([0x35u8; 16], [0xA5u8, 0x3C, 0x01]);
    for bits_after_the_start in [0, 1, 85] {
        let [running, held] = listed_running_and_held(Tb::Us50, Protocol::Spi, |_| {
            let burst = |bytes: &[u8]| {
                let bits = bytes.iter().flat_map(|&b| (0..8).rev().map(move |k| b >> k & 1 == 1));
                let bits = bits.flat_map(|bit| (0..BIT).map(move |i| [i >= BIT / 2, bit]));
                bits.collect::<Vec<_>>()
            };
            let end = K32_READ_START + 5 + bits_after_the_start * BIT;
            let mut line = vec![[false; 2]; (end - 8 * BIT * first.len() as u32) as usize];
            line.extend(burst(&first));
            line.extend([[false; 2]; 1200]);
            line.extend(burst(&second));
            line.resize(Depth::K32.samples() as usize, [false; 2]);
            let code = |high: bool| i16::from(if high { 50i8 } else { -50 }) as u16;
            line.into_iter().map(|levels| levels.map(code)).collect()
        });
        let listed = |bytes: &[u8]| -> Vec<_> {
            bytes.iter().map(|&b| (Kind::Data, u32::from(b), Fault::None)).collect()
        };
        assert_eq!(held, [listed(&first), listed(&second)].concat(), "{bits_after_the_start}");
        assert_eq!(running, listed(&second), "{bits_after_the_start}");
    }
}
