//! Host UART decode of a sample record, to compare with another reading of the same codes: the real
//! `scope_core::decode::uart::Uart` (the firmware's byte sampler) on codes read from stdin.
//! `cargo build --target x86_64-unknown-linux-gnu -p scope-core --example uart_dec`, then
//! `uart_dec BAUD BITS(7|8) PARITY(none|even|odd) SAMPLE_RATE < codes.bin`: stdin = one signed ADC
//! code per byte (i8 as u8), stdout = one line per decoded byte `start end byte fault` (fault = the
//! `decode::list::Fault` name, `None` = clean).
use scope_core::decode::level::Range;
use scope_core::decode::uart::{Bits, Config, EntryList, Parity, Uart};
use std::io::{Read, Write};

const USAGE: &str = "usage: uart_dec BAUD BITS(7|8) PARITY(none|even|odd) SAMPLE_RATE < codes.bin";

/// The line settings of the command line `a` (program name first); a word that is none of the
/// listed ones is an error, never another setting.
fn config_of(a: &[String]) -> Result<(u32, Bits, Parity, u32), String> {
    if a.len() != 5 {
        return Err(USAGE.into());
    }
    let baud = a[1].parse().map_err(|_| format!("bad BAUD {:?}: {USAGE}", a[1]))?;
    let bits = match a[2].as_str() {
        "7" => Bits::Seven,
        "8" => Bits::Eight,
        w => return Err(format!("bad BITS {w:?}: {USAGE}")),
    };
    let parity = match a[3].as_str() {
        "none" => Parity::None,
        "even" => Parity::Even,
        "odd" => Parity::Odd,
        w => return Err(format!("bad PARITY {w:?}: {USAGE}")),
    };
    let rate = a[4].parse().map_err(|_| format!("bad SAMPLE_RATE {:?}: {USAGE}", a[4]))?;
    Ok((baud, bits, parity, rate))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (baud, bits, parity, rate) = config_of(&a).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let mut rec = Vec::new();
    std::io::stdin().read_to_end(&mut rec).expect("stdin");
    let mut r = Range::new();
    let pops: Vec<u16> = rec.iter().map(|&c| u16::from(c)).collect();
    r.add_pops(&pops);
    let th = r.threshold().expect("record swing too small");
    let mut u = Uart::new(Config { baud, bits, parity, sample_rate: rate }, th).expect("config");
    let mut list = EntryList::new();
    // chunks of 256, like the decode job feeds them; the list is drained so a long record never
    // fills it
    let mut out = std::io::stdout().lock();
    for ch in pops.chunks(256) {
        u.feed_pops(&mut list, ch);
        for e in list.entries() {
            writeln!(out, "{} {} {} {:?}", e.start, e.end(), e.value, e.fault).unwrap();
        }
        list.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        ["uart_dec"].iter().chain(words).map(|w| w.to_string()).collect()
    }

    #[test]
    fn a_word_that_is_not_listed_is_an_error_not_another_setting() {
        let (baud, bits, parity, rate) = config_of(&args(&["9600", "7", "odd", "76800"])).unwrap();
        assert_eq!((baud, rate), (9600, 76800));
        assert!(matches!((bits, parity), (Bits::Seven, Parity::Odd)));
        assert!(matches!(
            config_of(&args(&["9600", "8", "none", "1"])),
            Ok((_, Bits::Eight, Parity::None, _))
        ));
        for bad in [
            ["9600", "9", "none", "1"],
            ["9600", "8", "evn", "1"],
            ["9600", "8", "None", "1"],
            ["x", "8", "none", "1"],
            ["9600", "8", "none", "x"],
        ] {
            assert!(config_of(&args(&bad)).is_err(), "{bad:?}");
        }
    }
}
