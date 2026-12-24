//! Status replies of the jobs on the held record: `MASK?`, `ETS?` and `DECODE?`, as raw records.
use super::raw;
use crate::ReplyText;

/// `MASK?` as the record `%MASK <mode> <tested> <failed> <onfail stop 1 / count 0>`: `MASK mode
/// <Normal|Average|Envelope|Persist|Mask> tested <n> failed <n> onfail <Count|Stop>` (the counts of
/// the last Mask run, kept after Mask is left; scope-core hold::Hold::mask_counts).
pub fn mask_status(mode: &str, tested: u32, failed: u32, stop: bool) -> impl ReplyText + '_ {
    raw::rec("MASK", move |r| {
        r.tok(mode);
        r.ws(&[tested, failed, u32::from(stop)]);
    })
}

/// `ETS?` as the record `%ETS <state> <filled> <total> <fed> <rejected> <hist>...` (one word per
/// entry): `ETS state <off|fill|lock|timeout> bins <filled>/<total> fed <n> rejected <n> hist <h0>
/// .. <h19>` (scope-core hold::Hold::ets_report: the trigger lane's bins, the records fed /
/// rejected since ETS was chosen, the residue histogram skip mod ratio in 20 entries since the last
/// clear).
pub fn ets_status<'a>(
    state: &'a str,
    filled: u16,
    total: u16,
    fed: u32,
    rejected: u32,
    hist: &'a [u16],
) -> impl ReplyText + 'a {
    raw::rec("ETS", move |r| {
        r.tok(state);
        r.ws(&[u32::from(filled), u32::from(total), fed, rejected]);
        for &h in hist {
            r.w(u32::from(h));
        }
    })
}

/// The held-record decode job of `DECODE?` (fw pass::shadow, scope-core decode_job).
pub struct DecodeStatus<'a> {
    pub on: bool,
    pub held: bool,
    pub done: bool,
    /// Entries of the list.
    pub n: u32,
    /// Entries with a parity or framing fault.
    pub err: u32,
    /// The UART / LIN baud, the CAN bit rate, 0 for I2C / SPI (`decode_menu::bus_rate`).
    pub baud: u32,
    /// `decode_menu::input_name`: CH1, CH2, or CH1+CH2 / CH2+CH1 (I2C / SPI).
    pub input: &'a str,
    /// The protocol: only a non-UART one adds `proto <name>` and kind tokens.
    pub proto: fpgamap::decode_menu::Protocol,
    /// The first entries of the list (the reply shows <= 16 UART bytes, <= 8 tokens of another
    /// protocol).
    pub first: &'a [fpgamap::decode_list::Entry],
    /// The job's phase (`idle|range|decode|done`), why it has no key
    /// (`-|off|hold|nosetup|peak|inputoff|rate`).
    pub state: &'a str,
    pub why: &'a str,
    /// Samples fed in this phase / samples of the window.
    pub fed: u32,
    pub span: u32,
    /// Decode reads fed whole (the shadow runs' reads; no own take, so no READY / claim counters).
    pub takes: u32,
    /// Live decodes finished with a list (wrapping), ms since the last (None = none yet: `-`).
    pub live: u32,
    pub age: Option<u32>,
}

/// The record `%DECODE <on> <held> <done> <n> <err> <baud> <input> <proto name> <state> <why> <fed>
/// <span> <takes> <live> <age set> <age>` then the entries (UART: one word per byte, <= 16; other
/// protocols: kind | fault << 8 and value per entry, <= 8; the host decoder prints the
/// text: The tail `live <n> age <ms|->` (live decodes finished, ms since the last) follows `takes`.
/// `DECODE on|off held <0|1> done <0|1> n <n> err <n> baud <b> input CH1|CH2 first <hex bytes, up
/// to 16, '-' if none> state idle|range|decode|done why <-|off|hold|nosetup|peak|inputoff> at
/// <fed>/<span> takes <n>` for UART (the host decoder's text). Another
/// protocol adds `proto I2C|SPI|CAN|LIN` after the input and writes `first` as up to 8
/// space-separated kind tokens (`decode_text::entry_token`: tag + hex value, "!" = the entry has a
/// fault), e.g. `... baud 125000 input CH1 proto CAN first ID100 C04 CK1A5F! state done ...`; the
/// input is `CH1+CH2` / `CH2+CH1` (SCL / CLK first) for I2C / SPI, the baud 0 there; `n` and `err`
/// count all entries / faulty ones.
pub fn decode_status<'a>(s: &'a DecodeStatus<'a>) -> impl ReplyText + 'a {
    use fpgamap::decode_menu::Protocol;
    raw::rec("DECODE", move |r| {
        r.ws(&[u32::from(s.on), u32::from(s.held), u32::from(s.done), s.n, s.err, s.baud]);
        r.tok(s.input);
        r.tok(s.proto.name());
        r.tok(s.state);
        r.tok(s.why);
        r.ws(&[s.fed, s.span, s.takes, s.live, u32::from(s.age.is_some()), s.age.unwrap_or(0)]);
        // the entries: a UART byte = one word, another protocol's entry = (kind | fault flag << 8,
        // value)
        if s.proto == Protocol::Uart {
            for e in s.first.iter().take(16) {
                r.w(u32::from(e.byte()));
            }
        } else {
            for e in s.first.iter().take(8) {
                r.ws(&[
                    u32::from(e.kind.wire_code())
                        | u32::from(e.fault != fpgamap::decode_list::Fault::None) << 8,
                    e.value,
                ]);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;
    extern crate std;

    /// The `ETS?` reply carries the state, bins, counts and all 20 histogram entries.
    #[test]
    fn ets_status_text() {
        let hist: [u16; 20] = core::array::from_fn(|i| i as u16 * 3);
        assert_eq!(
            text(ets_status("lock", 150, 150, 812, 9, &hist)),
            "%ETS lock 96 96 32c 9 0 3 6 9 c f 12 15 18 1b 1e 21 24 27 2a 2d 30 33 36 39\r\n"
        );
        assert_eq!(
            text(ets_status("off", 0, 0, 0, 0, &[0; 20])),
            "%ETS off 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n"
        );
    }

    #[test]
    fn mask_status_text() {
        assert_eq!(text(mask_status("Mask", 120, 3, true)), "%MASK Mask 78 3 1\r\n");
        assert_eq!(text(mask_status("Normal", 0, 0, false)), "%MASK Normal 0 0 0\r\n");
    }

    use fpgamap::decode_list::{Entry, Fault, Kind};
    use fpgamap::decode_menu::Protocol;

    fn uart(bytes: &[u8]) -> std::vec::Vec<Entry> {
        bytes.iter().map(|&b| Entry::uart(0, 9, b, Fault::None)).collect()
    }

    #[test]
    fn decode_status_text_and_worst_case() {
        let f = uart(&[0x55, 0x55, 0x0A]);
        let s = DecodeStatus {
            on: true,
            held: true,
            done: true,
            n: 3,
            err: 1,
            baud: 9600,
            input: "CH1",
            proto: Protocol::Uart,
            first: &f,
            state: "done",
            why: "-",
            fed: 8000,
            span: 8000,
            takes: 16,
            live: 5,
            age: Some(40),
        };
        assert_eq!(
            text(decode_status(&s)),
            "%DECODE 1 1 1 3 1 2580 CH1 UART done - 1f40 1f40 10 5 1 28 55 55 a\r\n"
        );
        let none = DecodeStatus {
            on: false,
            held: false,
            done: false,
            n: 0,
            err: 0,
            baud: 115200,
            input: "CH2",
            proto: Protocol::Uart,
            first: &[],
            state: "idle",
            why: "peak",
            fed: 0,
            span: 0,
            takes: 0,
            live: 0,
            age: None,
        };
        assert_eq!(
            text(decode_status(&none)),
            "%DECODE 0 0 0 0 0 1c200 CH2 UART idle peak 0 0 0 0 0 0\r\n"
        );
        let m = u32::MAX;
        let f = uart(&[0xFF; 20]);
        let w = text(decode_status(&DecodeStatus {
            on: true,
            held: true,
            done: true,
            n: m,
            err: m,
            baud: m,
            input: "CH2",
            proto: Protocol::Uart,
            first: &f,
            state: "decode",
            why: "inputoff",
            fed: m,
            span: m,
            takes: m,
            live: m,
            age: Some(m),
        }));
        assert_eq!(
            w,
            "%DECODE 1 1 1 -1 -1 -1 CH2 UART decode inputoff -1 -1 -1 -1 1 -1 \
             ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff\r\n"
        );
    }

    /// The UART record: the text (the unit scripts' regex shape: `DECODE (on|off) held ([01]) done
    /// ([01]) n (\d+) err (\d+) baud (\d+) input (CH[12]) first (-|[0-9A-F]+)(?: state... takes
    /// (\d+))?`) is rebuilt by the host decoder from these tokens.
    #[test]
    fn uart_record_tokens() {
        let f = uart(&[0x41, 0xBE]);
        let t = text(decode_status(&DecodeStatus {
            on: true,
            held: true,
            done: true,
            n: 2,
            err: 0,
            baud: 4800,
            input: "CH2",
            proto: Protocol::Uart,
            first: &f,
            state: "done",
            why: "-",
            fed: 5,
            span: 6,
            takes: 7,
            live: 7,
            age: Some(7),
        }));
        assert_eq!(t, "%DECODE 1 1 1 2 0 12c0 CH2 UART done - 5 6 7 7 1 7 41 be\r\n");
    }

    #[test]
    fn decode_status_names_the_protocol_and_prints_kind_tokens() {
        let en = |k, v, f| Entry::new(k, 0, 9, v, f);
        let st = |proto, input, baud, first: &[Entry]| {
            text(decode_status(&DecodeStatus {
                on: true,
                held: true,
                done: true,
                n: first.len() as u32,
                err: 1,
                baud,
                input,
                proto,
                first,
                state: "done",
                why: "-",
                fed: 100,
                span: 100,
                takes: 1,
                live: 1,
                age: Some(1),
            }))
        };
        let rt = |r: &str| std::format!("{r}\r\n");
        let i2c = [
            en(Kind::Start, 0, Fault::None),
            en(Kind::Address, 0xA0, Fault::None),
            en(Kind::Data, 0xA5, Fault::Nak),
            en(Kind::Stop, 0, Fault::None),
        ];
        assert_eq!(
            st(Protocol::I2c, "CH1+CH2", 0, &i2c),
            rt("%DECODE 1 1 1 4 1 0 CH1+CH2 I2C done - 64 64 1 1 1 1 2 0 1 a0 100 a5 3 0")
        );
        let spi = [en(Kind::Data, 0xA5, Fault::None), en(Kind::Data, 0x3C, Fault::Partial)];
        assert_eq!(
            st(Protocol::Spi, "CH2+CH1", 0, &spi),
            rt("%DECODE 1 1 1 2 1 0 CH2+CH1 SPI done - 64 64 1 1 1 1 0 a5 100 3c")
        );
        let can = [
            en(Kind::Id, 0x100, Fault::None),
            en(Kind::Control, 4, Fault::None),
            en(Kind::Data, 0xA5, Fault::None),
            en(Kind::Check, 0x1A5F, Fault::Crc),
            en(Kind::Ack, 1, Fault::None),
        ];
        assert_eq!(
            st(Protocol::Can, "CH1", 125_000, &can),
            rt("%DECODE 1 1 1 5 1 1e848 CH1 CAN done - 64 64 1 1 1 1 4 100 5 4 0 a5 106 1a5f 9 1")
        );
        let lin = [
            en(Kind::Break, 0, Fault::None),
            en(Kind::Sync, 0x55, Fault::None),
            en(Kind::Id, 0x3C, Fault::None),
            en(Kind::Check, 0x12, Fault::Checksum),
        ];
        assert_eq!(
            st(Protocol::Lin, "CH2", 9600, &lin),
            rt("%DECODE 1 1 1 4 1 2580 CH2 LIN done - 64 64 1 1 1 1 7 0 8 55 4 3c 106 12")
        );
        assert_eq!(
            st(Protocol::Lin, "CH1", 9600, &[]),
            rt("%DECODE 1 1 1 0 1 2580 CH1 LIN done - 64 64 1 1 1 1")
        );
        // worst case: 20 entries -> 8 tokens, every number at u32::MAX: fits the line
        let m = u32::MAX;
        let long = [en(Kind::Id, 0x1FFF_FFFF, Fault::Stuff); 20];
        let w = text(decode_status(&DecodeStatus {
            on: true,
            held: true,
            done: true,
            n: m,
            err: m,
            baud: m,
            input: "CH2+CH1",
            proto: Protocol::Can,
            first: &long,
            state: "decode",
            why: "inputoff",
            fed: m,
            span: m,
            takes: m,
            live: m,
            age: Some(m),
        }));
        assert!(
            w.ends_with(
                " 1 -1 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff \
                 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff\r\n"
            ),
            "{w}"
        );
    }
}
