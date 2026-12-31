//! Host run of any bus decoder on a sample record, for a comparison with another decoder.
//! `cargo build --target x86_64-unknown-linux-gnu -p scope-core --example decode_oracle`, then
//! `decode_oracle PROTOCOL SAMPLE_RATE BIT_RATE PARITY [OPTION ...] < codes.bin`. stdin = one
//! signed ADC code per byte (i2c and spi: lane A and lane B in turn); BIT_RATE is 0 for a protocol
//! without one. OPTION: `seven` (uart), `swapped` (i2c, spi), `falling` and `lsb` (spi).
//! stdout = one line per entry `start end kind value fault` (value in hex, the names of
//! `decode::list`). The entries come in pages, as the event list reads them.
use scope_core::decode::can::Can;
use scope_core::decode::dali::Dali;
use scope_core::decode::dmx::Dmx;
use scope_core::decode::i2c::I2c;
use scope_core::decode::level::{Range, Threshold};
use scope_core::decode::lin::Lin;
use scope_core::decode::list::{EntryList, MAX_ENTRIES};
use scope_core::decode::menu::{
    BAUDS, CAN_RATES, DEFAULT, DecodeOptions, Protocol, SpiEdge, SpiOrder, with_protocol,
};
use scope_core::decode::modbus::Modbus;
use scope_core::decode::nec::Nec;
use scope_core::decode::onewire::OneWire;
use scope_core::decode::spi::Spi;
use scope_core::decode::uart::{Bits, Config, Parity, Uart};
use scope_core::decode::ws2812::Ws2812;
use std::io::{Read, Write};

const USAGE: &str = "usage: decode_oracle uart|i2c|spi|can|lin|dmx|onewire|nec|modbus|ws2812|dali \
                     SAMPLE_RATE BIT_RATE none|even|odd [seven|swapped|falling|lsb ...] \
                     < codes.bin";

/// The settings of one run.
struct Setup {
    /// The menu options; the bit rate is not in them.
    options: DecodeOptions,
    rate: u32,
    bit_rate: u32,
}

fn setup_of(words: &[String]) -> Option<Setup> {
    let [protocol, rate, bit_rate, parity, more @ ..] = words else { return None };
    let protocol = match protocol.as_str() {
        "uart" => Protocol::Uart,
        "i2c" => Protocol::I2c,
        "spi" => Protocol::Spi,
        "can" => Protocol::Can,
        "lin" => Protocol::Lin,
        "dmx" => Protocol::Dmx,
        "onewire" => Protocol::OneWire,
        "nec" => Protocol::Nec,
        "modbus" => Protocol::Modbus,
        "ws2812" => Protocol::Ws2812,
        "dali" => Protocol::Dali,
        _ => return None,
    };
    let parity = match parity.as_str() {
        "none" => Parity::None,
        "even" => Parity::Even,
        "odd" => Parity::Odd,
        _ => return None,
    };
    let mut options = DecodeOptions { parity, ..with_protocol(DEFAULT, protocol) };
    for word in more {
        match (word.as_str(), protocol) {
            ("seven", Protocol::Uart) => options.bits = Bits::Seven,
            ("swapped", Protocol::I2c | Protocol::Spi) => options.lanes_swapped = true,
            ("falling", Protocol::Spi) => options.spi_edge = SpiEdge::Falling,
            ("lsb", Protocol::Spi) => options.spi_order = SpiOrder::LsbFirst,
            _ => return None,
        }
    }
    Some(Setup { options, rate: rate.parse().ok()?, bit_rate: bit_rate.parse().ok()? })
}

/// The menu options with the bit rate of the run, for the decoders that read it there.
fn options(s: &Setup, rates: &[u32]) -> DecodeOptions {
    let baud = rates.iter().position(|&r| r == s.bit_rate).expect("BIT_RATE is not in the menu");
    DecodeOptions { baud: baud as u8, ..s.options }
}

/// One decode of the whole record into `list`.
fn decode(s: &Setup, lanes: &[Vec<u16>], th: &[Threshold], list: &mut EntryList) {
    let parts = || lanes[0].chunks(256);
    let pairs =
        || -> Vec<[u16; 2]> { lanes[0].iter().zip(&lanes[1]).map(|(&a, &b)| [a, b]).collect() };
    let bad = "SAMPLE_RATE does not fit the decoder";
    match s.options.protocol {
        Protocol::Uart => {
            let cfg = Config {
                baud: s.bit_rate,
                bits: s.options.bits,
                parity: s.options.parity,
                sample_rate: s.rate,
            };
            let mut d = Uart::new(cfg, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
        }
        Protocol::I2c => {
            let mut d = I2c::new(s.options, [th[0], th[1]]);
            pairs().chunks(256).for_each(|p| d.feed_pairs(list, p));
            d.finish(list);
        }
        Protocol::Spi => {
            let mut d = Spi::new(s.options, [th[0], th[1]]);
            pairs().chunks(256).for_each(|p| d.feed_pairs(list, p));
        }
        Protocol::Can => {
            let mut d = Can::new(options(s, &CAN_RATES), s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
        }
        Protocol::Lin => {
            let mut d = Lin::new(options(s, &BAUDS[..8]), s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
            d.finish(list);
        }
        Protocol::Dmx => {
            let mut d = Dmx::new(s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
        }
        Protocol::OneWire => {
            let mut d = OneWire::new(s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
        }
        Protocol::Nec => {
            let mut d = Nec::new(s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
        }
        Protocol::Modbus => {
            let mut d = Modbus::new(s.bit_rate, s.options.parity, s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
            d.finish(list);
        }
        Protocol::Ws2812 => {
            let mut d = Ws2812::new(s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
            d.finish(list);
        }
        Protocol::Dali => {
            let mut d = Dali::new(s.rate, th[0]).expect(bad);
            parts().for_each(|p| d.feed_pops(list, p));
            d.finish(list);
        }
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let Some(s) = setup_of(&words) else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let mut codes = Vec::new();
    std::io::stdin().read_to_end(&mut codes).expect("stdin");
    let step = if s.options.protocol.two_lanes() { 2 } else { 1 };
    let lanes: Vec<Vec<u16>> = (0..step)
        .map(|lane| codes.iter().skip(lane).step_by(step).map(|&c| u16::from(c)).collect())
        .collect();
    let th: Vec<Threshold> = lanes
        .iter()
        .map(|lane| {
            let mut r = Range::new();
            r.add_pops(lane);
            r.threshold().expect("a lane without levels")
        })
        .collect();
    let mut list = EntryList::new();
    let mut out = std::io::stdout().lock();
    for page in 0..=u8::MAX {
        list.clear_paged(Some(page));
        decode(&s, &lanes, &th, &mut list);
        for e in list.entries() {
            let (kind, fault) = (e.kind, e.fault);
            writeln!(out, "{} {} {kind:?} {:X} {fault:?}", e.start, e.end(), e.value).unwrap();
        }
        if usize::from(list.seen()) <= (usize::from(page) + 1) * MAX_ENTRIES {
            break;
        }
    }
}
