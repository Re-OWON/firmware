//! Random-input test: each protocol decoder (decode::uart / i2c / spi / can / lin / dmx / onewire /
//! nec / modbus / ws2812 / dali, built as decode::job::Decoder::new builds them) on
//! random records: random options, sample rate, thresholds and chunking, records of random runs
//! (idle, bit-like, long) and pure noise. Never a panic, the list never passes MAX_ENTRIES, every
//! entry renders in every format.
use crate::decode::can::Can;
use crate::decode::dali::Dali;
use crate::decode::dmx::Dmx;
use crate::decode::i2c::I2c;
use crate::decode::level::Threshold;
use crate::decode::lin::Lin;
use crate::decode::list::{EntryList, Kind, MAX_ENTRIES};
use crate::decode::modbus::Modbus;
use crate::decode::nec::Nec;
use crate::decode::onewire::OneWire;
use crate::decode::spi::Spi;
use crate::decode::uart::Uart;
use crate::decode::ws2812::Ws2812;
use crate::decode::{
    self,
    menu::{DecodeOptions, Format, LedType, Protocol},
};

#[path = "../../../testdata/garbage.rs"]
pub(crate) mod garbage;

const RATES: &[u32] = &[
    0,
    1_000,
    100_000,
    1_000_000,
    2_500_000,
    10_000_000,
    100_000_000,
    250_000_000,
    1_000_000_000,
    u32::MAX,
];

fn level(b: bool) -> u16 {
    i16::from(if b { 50i8 } else { -50 }) as u16
}

/// One lane: runs of one level, the run lengths scaled by `scale`; sometimes pure noise.
fn lane(rng: &mut garbage::Lcg, n: usize, scale: u32) -> Vec<u16> {
    let mut v = Vec::with_capacity(n);
    let noise = rng.chance(6);
    let mut hi = rng.chance(2);
    while v.len() < n {
        if noise {
            v.push(rng.u16());
            continue;
        }
        let mult = 1 + rng.below(16);
        let run = 1 + rng.below(1 + mult * scale) as usize;
        for _ in 0..run.min(n - v.len()) {
            v.push(level(hi));
        }
        hi = !hi;
    }
    v
}

/// One lane with the timing of an LED strip at `rate` samples/s: runs of up to 1.5 us, one in 100
/// up to 150 us (a reset), so that whole LEDs come out.
fn strip_lane(rng: &mut garbage::Lcg, n: usize, rate: u32) -> Vec<u16> {
    let samples_per_us = (rate / 1_000_000).max(1);
    let mut v = Vec::with_capacity(n);
    let mut hi = false;
    while v.len() < n {
        let longest_us = if rng.chance(100) { 100 } else { 1 };
        let run = 1 + rng.below(longest_us * samples_per_us * 3 / 2) as usize;
        v.resize((v.len() + run).min(n), level(hi));
        hi = !hi;
    }
    v
}

fn threshold(rng: &mut garbage::Lcg) -> Threshold {
    match rng.below(4) {
        0 => Threshold { lo2: rng.u16() as i16, hi2: rng.u16() as i16 },
        _ => Threshold { lo2: -20, hi2: 20 },
    }
}

fn render(list: &EntryList) {
    assert!(list.entries().len() <= MAX_ENTRIES, "{} entries", list.entries().len());
    let mut s = String::new();
    for e in list.entries() {
        for f in [Format::Hex, Format::Ascii, Format::Dec] {
            s.clear();
            decode::text::entry_text(&mut s, e, f).unwrap();
            assert!(s.len() < 64, "entry text {s:?}");
            s.clear();
            decode::text::entry_token(&mut s, e).unwrap();
        }
    }
}

/// `n` samples of one lane in random chunks.
fn feed_pops(rng: &mut garbage::Lcg, rec: &[u16], mut each: impl FnMut(&[u16])) {
    let mut rest = rec;
    let mut steps = garbage::Budget::new(rec.len() as u32 + 1);
    while !rest.is_empty() {
        steps.tick();
        let n = (1 + rng.below(1100) as usize).min(rest.len());
        each(&rest[..n]);
        rest = &rest[n..];
    }
}

#[test]
fn garbage_decoders() {
    // ROUNDS per protocol; `built` = rounds whose config the decoder accepted: [uart, i2c, spi,
    // can, lin, dmx, onewire, nec, modbus, ws2812, dali]
    let mut built = [0u32; 11];
    let mut rgbw_leds = 0;
    for (k, &p) in Protocol::ALL.iter().enumerate() {
        garbage::run("decoders", 0xDEC0_0001 + k as u32, garbage::ROUNDS, |rng, _| {
            let o: DecodeOptions = decode::menu::with_protocol(DecodeOptions::unpack(rng.u16()), p);
            assert_eq!(o.protocol, p);
            let rate =
                if rng.chance(3) { *rng.pick(RATES) } else { 1_000_000 * (1 + rng.below(250)) };
            let th = [threshold(rng), threshold(rng)];
            let n = rng.below(20_000) as usize;
            let scale = *rng.pick(&[1, 2, 10, 100, 1000, 5000]);
            let mut list = EntryList::new();
            match o.protocol {
                Protocol::Uart => {
                    if let Ok(mut d) = Uart::new(decode::menu::config(o, rate), th[0]) {
                        built[0] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::I2c => {
                    let mut d = I2c::new(o, th);
                    built[1] += 1;
                    two_lane(rng, n, scale, &mut list, |l, c| d.feed_pairs(l, c));
                }
                Protocol::Spi => {
                    let mut d = Spi::new(o, th);
                    built[2] += 1;
                    two_lane(rng, n, scale, &mut list, |l, c| d.feed_pairs(l, c));
                }
                Protocol::Can => {
                    if let Ok(mut d) = Can::new(o, rate, th[0]) {
                        built[3] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::Lin => {
                    if let Ok(mut d) = Lin::new(o, rate, th[0]) {
                        built[4] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::Dmx => {
                    if let Ok(mut d) = Dmx::new(rate, th[0]) {
                        built[5] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::OneWire => {
                    if let Ok(mut d) = OneWire::new(rate, th[0]) {
                        built[6] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::Nec => {
                    if let Ok(mut d) = Nec::new(rate, th[0]) {
                        built[7] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                    }
                }
                Protocol::Modbus => {
                    let c = decode::menu::config(o, rate);
                    if let Ok(mut d) = Modbus::new(c.baud, c.parity, rate, th[0]) {
                        built[8] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                        d.finish(&mut list);
                    }
                }
                Protocol::Ws2812 => {
                    if let Ok(d) = Ws2812::new(rate, th[0]) {
                        built[9] += 1;
                        let mut d = d.with_led(*rng.pick(&[LedType::Rgb, LedType::Rgbw]));
                        let rec = if rng.chance(2) {
                            lane(rng, n, scale)
                        } else {
                            strip_lane(rng, n, rate)
                        };
                        feed_pops(rng, &rec, |c| d.feed_pops(&mut list, c));
                        d.finish(&mut list);
                        let rgbw = list.entries().iter().filter(|e| e.kind == Kind::LedRgbw);
                        rgbw_leds += rgbw.count();
                    }
                }
                Protocol::Dali => {
                    if let Ok(mut d) = Dali::new(rate, th[0]) {
                        built[10] += 1;
                        one_lane(rng, n, scale, |c| d.feed_pops(&mut list, c));
                        d.finish(&mut list);
                    }
                }
            }
            render(&list);
        });
    }
    std::eprintln!(
        "garbage test: decoders built per protocol [uart i2c spi can lin dmx 1wire nec modbus \
         ws2812 dali]: {built:?}, RGBW LEDs: {rgbw_leds}"
    );
    assert!(built.iter().all(|&b| b > 0), "a protocol never ran: {built:?}");
    assert!(rgbw_leds > 0, "no record held a whole RGBW LED");
}

fn one_lane(rng: &mut garbage::Lcg, n: usize, scale: u32, each: impl FnMut(&[u16])) {
    let rec = lane(rng, n, scale);
    feed_pops(rng, &rec, each);
}

fn two_lane(
    rng: &mut garbage::Lcg,
    n: usize,
    scale: u32,
    list: &mut EntryList,
    mut each: impl FnMut(&mut EntryList, &[[u16; 2]]),
) {
    let (a, b) = (lane(rng, n, scale), lane(rng, n, scale));
    let pairs: Vec<[u16; 2]> = a.iter().zip(&b).map(|(&a, &b)| [a, b]).collect();
    let mut rest = &pairs[..];
    let mut steps = garbage::Budget::new(n as u32 + 1);
    while !rest.is_empty() {
        steps.tick();
        let k = (1 + rng.below(600) as usize).min(rest.len());
        each(list, &rest[..k]);
        rest = &rest[k..];
    }
}
