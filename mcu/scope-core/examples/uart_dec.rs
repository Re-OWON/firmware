//! Host UART decode of a sample record, for the self-test of the UART CSV unit script: the real
//! `scope_core::decode_uart::Uart` (the firmware's byte sampler) on codes read from stdin.
//! `cargo build --target x86_64-unknown-linux-gnu -p scope-core --example uart_dec`, then
//! `uart_dec BAUD BITS(7|8) PARITY(none|even|odd) SAMPLE_RATE < codes.bin`: stdin = one signed ADC code per byte (i8 as u8),
//! stdout = one line per decoded byte `start end byte fault` (fault = the `decode_list::Fault` name, `None` = clean).
use scope_core::decode_level::Range;
use scope_core::decode_uart::{Bits, Config, EntryList, Parity, Uart};
use std::io::{Read, Write};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 5 {
        eprintln!("usage: uart_dec BAUD BITS(7|8) PARITY(none|even|odd) SAMPLE_RATE < codes.bin");
        std::process::exit(2);
    }
    let baud: u32 = a[1].parse().expect("baud");
    let bits = if a[2] == "7" { Bits::Seven } else { Bits::Eight };
    let parity = match a[3].as_str() {
        "even" => Parity::Even,
        "odd" => Parity::Odd,
        _ => Parity::None,
    };
    let rate: u32 = a[4].parse().expect("sample rate");
    let mut rec = Vec::new();
    std::io::stdin().read_to_end(&mut rec).expect("stdin");
    let mut r = Range::new();
    let pops: Vec<u16> = rec.iter().map(|&c| u16::from(c)).collect();
    r.add_pops(&pops);
    let th = r.threshold().expect("record swing too small");
    let mut u = Uart::new(Config { baud, bits, parity, sample_rate: rate }, th).expect("config");
    let mut list = EntryList::new();
    // chunks of 256, like the decode job feeds them; the list is drained so a long record never fills it
    let mut out = std::io::stdout().lock();
    for ch in pops.chunks(256) {
        u.feed_pops(&mut list, ch);
        for e in list.entries() {
            writeln!(out, "{} {} {} {:?}", e.start, e.end(), e.value, e.fault).unwrap();
        }
        list.clear();
    }
}
