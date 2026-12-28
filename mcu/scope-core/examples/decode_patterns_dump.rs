//! Prints the test patterns `scope_core::decode::patterns::PATTERNS` and their meanings as JSON,
//! for a check outside Rust. Run in `mcu/`: `cargo run -q --target x86_64-unknown-linux-gnu -p
//! scope-core --example decode_patterns_dump`. "levels" = the line level of each bit ("1" = high);
//! CAN: high = dominant (logical 0), idle = low.

use scope_core::decode::patterns::{MEANINGS, PATTERNS, Protocol};

fn main() {
    println!("[");
    for (n, (p, m)) in PATTERNS.iter().zip(&MEANINGS).enumerate() {
        let levels: String =
            (0..p.nbits as usize).map(|i| if p.level(i) { '1' } else { '0' }).collect();
        let proto = match p.protocol {
            Protocol::Uart => "uart",
            Protocol::Lin => "lin",
            Protocol::Can => "can",
        };
        let data: Vec<String> = m.data.iter().map(|b| b.to_string()).collect();
        println!(
            "  {{\"index\": {n}, \"name\": \"{}\", \"protocol\": \"{proto}\", \"bit_rate\": {}, \"nbits\": {}, \"table_hz\": {}, \"start_bit\": {}, \"dominant_high\": {}, \"lin_enhanced\": {}, \"data\": [{}], \"id\": {}, \"pid\": {}, \"dlc\": {}, \"checksum\": {}, \"checksum_ok\": {}, \"crc\": {}, \"crc_ok\": {}, \"stuff_bits\": {}, \"levels\": \"{levels}\"}}{}",
            m.name,
            p.bit_rate,
            p.nbits,
            p.table_hz(),
            m.start_bit,
            p.protocol == Protocol::Can,
            p.protocol == Protocol::Lin,
            data.join(", "),
            m.id,
            m.pid,
            m.dlc,
            m.checksum,
            m.checksum_ok,
            m.crc,
            m.crc_ok,
            m.stuff_bits,
            if n + 1 < PATTERNS.len() { "," } else { "" }
        );
    }
    println!("]");
}
