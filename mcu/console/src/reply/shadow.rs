//! Shadow replies: `SHADOW`, `SHADOW LOOP`, `SHADOW DEPTH`, `SHADOW?`, `SHADOWM?`.
use super::{line, raw};
use super::raw::Rec;
use crate::Action;
use core::fmt::{Display, Write};

/// `ERR SHADOW read-out busy` (a CSV / screen read-out owns the FIFO).
pub fn busy() -> Action {
    crate::reply_lit(lit!(b"ERR SHADOW read-out busy"))
}

/// `SHADOW started` or `ERR SHADOW <why>`.
pub fn start(r: Result<(), &dyn Display>) -> Action {
    line(|out| {
        let _ = match r {
            Ok(()) => write!(out, "SHADOW started"),
            Err(e) => write!(out, "ERR SHADOW {}", e),
        };
    })
}

/// `SHADOW LOOP on|off`.
pub fn loop_set(on: bool) -> Action {
    line(|out| {
        let _ = write!(out, "SHADOW LOOP {}", if on { "on" } else { "off" });
    })
}

/// `SHADOW <name> <value>`: a shadow scheduling setting (DEFER, SPREAD, CHAIN).
pub fn setting(name: &str, value: u32) -> Action {
    line(|out| {
        let _ = write!(out, "SHADOW {name} {value}");
    })
}

/// The counters of `SHADOW LOOP?` (app::shadow_loop::LoopRunner + the sweep time).
pub struct LoopStatus<'a> {
    pub on: bool,
    pub runs: u32,
    pub failed: u32,
    pub elapsed_ms: u32,
    pub rate10: u32,
    pub last_fail: Option<&'a str>,
    pub sweep_us: u32,
    pub fft: u32,
    pub gap_max_ms: u32,
    pub gap_long: u32,
    pub up: u32,
    pub drop: u32,
    pub owed: bool,
    pub waiting: u32,
}

/// `SHADOW LOOP on|off runs <n> failed <n> ms <n> rate10 <n> last <why|-> sweep us <n> fft <n> gapmax <n> gap60 <n> up <n> drop <n> owed <0|1> waiting <n>`
/// as the record `%SLOOP <on> <runs> <failed> <ms> <rate10> <last: text, `-` = none> <sweep_us> <fft> <gapmax> <gap60> <up> <drop> <owed> <waiting>`.
pub fn loop_status(s: &LoopStatus) -> Action {
    raw::rec("SLOOP", |r| {
        r.ws(&[u32::from(s.on), s.runs, s.failed, s.elapsed_ms, s.rate10]);
        r.text(s.last_fail.unwrap_or("-"));
        r.ws(&[s.sweep_us, s.fft, s.gap_max_ms, s.gap_long, s.up, s.drop, u32::from(s.owed), s.waiting]);
    })
}

/// `MASK?` as the record `%MASK <mode> <tested> <failed> <onfail stop 1 / count 0>`: `MASK mode <Normal|Average|Envelope|Persist|Mask> tested <n> failed <n> onfail <Count|Stop>` (the
/// counts of the last Mask run, kept after Mask is left; scope-core hold::Hold::mask_counts).
pub fn mask_status(mode: &str, tested: u32, failed: u32, stop: bool) -> Action {
    raw::rec("MASK", |r| {
        r.tok(mode);
        r.ws(&[tested, failed, u32::from(stop)]);
    })
}

/// `ETS?` as the record `%ETS <state> <filled> <total> <fed> <rejected> <hist>...` (one word per entry): `ETS state <off|fill|lock|timeout> bins <filled>/<total> fed <n> rejected <n> hist <h0> .. <h19>` (scope-core
/// hold::Hold::ets_report: the trigger lane's bins, the records fed / rejected since ETS was chosen, the residue
/// histogram skip mod ratio in 20 entries since the last clear; F5-ETS review D9).
pub fn ets_status(state: &str, filled: u16, total: u16, fed: u32, rejected: u32, hist: &[u16]) -> Action {
    raw::rec("ETS", |r| {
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
    /// The first entries of the list (the reply shows <= 16 UART bytes, <= 8 tokens of another protocol).
    pub first: &'a [fpgamap::decode_list::Entry],
    /// The job's phase (`idle|range|decode|done`), why it has no key (`-|off|hold|nosetup|peak|inputoff|rate`).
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

/// The record `%DECODE <on> <held> <done> <n> <err> <baud> <input> <proto name> <state> <why> <fed> <span> <takes> <live> <age set> <age>` then the
/// entries (UART: one word per byte, <= 16; other protocols: kind | fault << 8 and value per entry, <= 8; the host
/// (rawrec.py) prints the former text:
/// The tail `live <n> age <ms|->` (live decodes finished, ms since the last) follows `takes`.
/// `DECODE on|off held <0|1> done <0|1> n <n> err <n> baud <b> input CH1|CH2 first <hex bytes, up to 16, '-' if none> state idle|range|decode|done why <-|off|hold|nosetup|peak|inputoff> at <fed>/<span> takes <n> nready <n> busy <n>`
/// for UART (the unit scripts' b6_block regex). Another protocol adds `proto I2C|SPI|CAN|LIN` after the
/// input and writes `first` as up to 8 space-separated kind tokens (`decode_menu::entry_token`: tag + hex value, "!" =
/// the entry has a fault), e.g. `... baud 125000 input CH1 proto CAN first ID100 C04 CK1A5F! state done ...`; the input is
/// `CH1+CH2` / `CH2+CH1` (SCL / CLK first) for I2C / SPI, the baud 0 there; `n` and `err` count all entries / faulty ones.
pub fn decode_status(s: &DecodeStatus) -> Action {
    use fpgamap::decode_menu::Protocol;
    raw::rec("DECODE", |r| {
        r.ws(&[u32::from(s.on), u32::from(s.held), u32::from(s.done), s.n, s.err, s.baud]);
        r.tok(s.input);
        r.tok(s.proto.name());
        r.tok(s.state);
        r.tok(s.why);
        r.ws(&[s.fed, s.span, s.takes, s.live, u32::from(s.age.is_some()), s.age.unwrap_or(0)]);
        // the entries: a UART byte = one word, another protocol's entry = (kind | fault flag << 8, value)
        if s.proto == Protocol::Uart {
            for e in s.first.iter().take(16) {
                r.w(u32::from(e.byte()));
            }
        } else {
            for e in s.first.iter().take(8) {
                r.ws(&[e.kind as u32 | u32::from(e.fault != fpgamap::decode_list::Fault::None) << 8, e.value]);
            }
        }
    })
}

/// `ERR SHADOW DEPTH read-out busy`.
pub fn depth_busy() -> Action {
    crate::reply_lit(lit!(b"ERR SHADOW DEPTH read-out busy"))
}

/// `SHADOW DEPTH <samples> started <0|1>`.
pub fn depth(samples: u32, acquiring: bool) -> Action {
    line(|out| {
        let _ = write!(out, "SHADOW DEPTH {} started {}", samples, u32::from(acquiring));
    })
}

/// The state lines of `SHADOW?` before a finished run: `idle`, `running`, `waiting`, `stale`, `failed <why>`.
pub fn state(name: &str, why: Option<&dyn Display>) -> Action {
    line(|out| {
        let _ = match why {
            Some(e) => write!(out, "SHADOW {} {}", name, e),
            None => write!(out, "SHADOW {}", name),
        };
    })
}

/// The values of a finished run's `SHADOW?` composite compare.
pub struct Compare {
    pub gen: u32,
    pub mode: fpgamap::window::Mode,
    pub win_start: i32,
    pub win_len: u16,
    pub matched: u32,
    pub missing: [u32; 2],
    pub extra: [u32; 2],
    pub near: u32,
    pub far: u32,
    /// Overlay pixels not equal / FIFO ready timeouts of the read-back (ShotCompare).
    pub overlay: u32,
    pub timeouts: u32,
    /// x, y, got, expected of the first trace mismatch.
    pub first: Option<(u16, u16, u16, u16)>,
    pub composed: [u32; 2],
    pub composed_first: Option<(u16, u16, u16, u16)>,
}

/// `SHADOW gen .. composed .. [cfirst ..]` + the REF tail as the record `%SHCMP <gen> <mode kind 0 Pass 1 Zip 2 Interp> <mode n> <start>
/// <len> <match> <missing x2> <extra x2> <near> <far> <overlay> <timeouts> <first: 0|1 x y got exp> <composed x2> <cfirst: 0|1 x y got exp>` +
/// the tokens `refs` writes (refs::compare_tail).
#[cfg_attr(target_os = "none", optimize(size))] // FB2-D3: slow zone = cold, size
pub fn compare(c: &Compare, refs: impl FnOnce(&mut Rec)) -> Action {
    raw::rec("SHCMP", |r| {
        let (kind, n) = match c.mode {
            fpgamap::window::Mode::Pass => (0, 0),
            fpgamap::window::Mode::Zip(n) => (1, n),
            fpgamap::window::Mode::Interp(n) => (2, n),
        };
        r.ws(&[c.gen, kind, u32::from(n), c.win_start as u32, u32::from(c.win_len), c.matched, c.missing[0], c.missing[1], c.extra[0], c.extra[1],
               c.near, c.far, c.overlay, c.timeouts]);
        r.first4(c.first);
        // MCU-rendered screenshot check: every key pixel vs fpgamap::glass::compose (overlay pixels = `overlay`)
        r.ws(&c.composed);
        r.first4(c.composed_first);
        refs(r);
    })
}

/// `SHADOWM <ch> -`: no finished run of the shown record.
pub fn meas_none(ch: u8) -> Action {
    line(|out| {
        let _ = write!(out, "SHADOWM {} -", u32::from(ch) + 1);
    })
}

/// One chosen type's statistics (fpgamap::measure::KindStats; raw uV / ps / mHz).
#[derive(Clone, Copy)]
pub struct MeasStatRow {
    pub kind: u8,
    pub cur: Option<i64>,
    pub mean: Option<i64>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub n: u32,
}

/// `SHADOWM <ch> stats <p> <k>:<cur>/<mean>/<min>/<max>/<n> ... | -` (ch 0-based) as the record `%SHMS <ch 1-based> <page>` + per row `<kind>
/// <set cur> <cur lo> <cur hi> <mean ..> <min ..> <max ..> <n>` (an i64 = low word, high word).
pub fn meas_stats(ch: u8, page: u8, rows: &[MeasStatRow]) -> Action {
    raw::rec("SHMS", |r| {
        r.ws(&[u32::from(ch) + 1, u32::from(page)]);
        for row in rows {
            r.w(u32::from(row.kind));
            for v in [row.cur, row.mean, row.min, row.max] {
                r.w(u32::from(v.is_some()));
                r.w64(v.unwrap_or(0) as u64);
            }
            r.w(row.n);
        }
    })
}

/// Level counters of a channel (fpgamap::meas_stream::Levels).
pub struct MeasLevels {
    pub n: u32,
    pub min: i8,
    pub max: i8,
    pub top: i8,
    pub base: i8,
    pub sum: i64,
    pub sq: u64,
}

/// Edge-time sums (fpgamap::meas_stream::Sums).
pub struct MeasSums {
    pub sum: i64,
    pub count: u32,
}

/// Timing counters (fpgamap::meas_stream::TimingResult): high / low / rise / fall in this order.
pub struct MeasTiming {
    pub rising: u32,
    pub first_rise: i64,
    pub last_rise: i64,
    pub sums: [MeasSums; 4],
}

/// `SHADOWM <ch> gen <g> n .. | levels - ; edges .. | timing -` (ch 0-based) as the record `%SHM <ch 1-based> <gen>` + `0` | `1 <n> <min>
/// <max> <top> <base> <sum: lo hi> <sq: lo hi>` + `0` | `1 <rising> <first lo hi> <last lo hi>` + high / low / rt / ft `<sum lo hi> <count>`.
pub fn meas(ch: u8, gen: u32, levels: Option<MeasLevels>, timing: Option<MeasTiming>) -> Action {
    raw::rec("SHM", |r| {
        r.ws(&[u32::from(ch) + 1, gen]);
        match levels {
            Some(l) => {
                r.ws(&[1, l.n, i32::from(l.min) as u32, i32::from(l.max) as u32, i32::from(l.top) as u32, i32::from(l.base) as u32]);
                r.w64(l.sum as u64);
                r.w64(l.sq);
            }
            None => r.w(0),
        }
        match timing {
            Some(t) => {
                r.ws(&[1, t.rising]);
                r.w64(t.first_rise as u64);
                r.w64(t.last_rise as u64);
                for v in &t.sums {
                    r.w64(v.sum as u64);
                    r.w(v.count);
                }
            }
            None => r.w(0),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;
    extern crate std;

    /// F5-ETS D9: the `ETS?` reply carries the state, bins, counts and all 20 histogram entries.
    #[test]
    fn ets_status_text() {
        let hist: [u16; 20] = core::array::from_fn(|i| i as u16 * 3);
        assert_eq!(text(ets_status("lock", 150, 150, 812, 9, &hist)),
                   "%ETS lock 96 96 32c 9 0 3 6 9 c f 12 15 18 1b 1e 21 24 27 2a 2d 30 33 36 39\r\n");
        assert_eq!(text(ets_status("off", 0, 0, 0, 0, &[0; 20])), "%ETS off 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\r\n");
    }

    #[test]
    fn mask_status_text() {
        assert_eq!(text(mask_status("Mask", 120, 3, true)), "%MASK Mask 78 3 1\r\n");
        assert_eq!(text(mask_status("Normal", 0, 0, false)), "%MASK Normal 0 0 0\r\n");
    }

    #[test]
    fn setting_and_loop_status_texts() {
        assert_eq!(text(setting("DEFER", 1)), "SHADOW DEFER 1\r\n");
        assert_eq!(text(setting("SPREAD", u32::MAX)), "SHADOW SPREAD 4294967295\r\n");
        let s = LoopStatus { on: true, runs: 10, failed: 1, elapsed_ms: 500, rate10: 200, last_fail: None, sweep_us: 1234, fft: 5,
                             gap_max_ms: 70, gap_long: 2, up: 9, drop: 1, owed: true, waiting: 3 };
        assert_eq!(text(loop_status(&s)), "%SLOOP 1 a 1 1f4 c8 1 - 4d2 5 46 2 9 1 1 3\r\n");
        let m = u32::MAX;
        assert_eq!(text(loop_status(&LoopStatus { on: false, runs: m, failed: m, elapsed_ms: m, rate10: m, last_fail: Some("record too short"), sweep_us: m,
                                                  fft: m, gap_max_ms: m, gap_long: m, up: m, drop: m, owed: true, waiting: m })),
                   "%SLOOP 0 -1 -1 -1 -1 10 record too short -1 -1 -1 -1 -1 -1 1 -1\r\n");
    }

    use fpgamap::decode_list::{Entry, Fault, Kind};
    use fpgamap::decode_menu::Protocol;

    fn uart(bytes: &[u8]) -> std::vec::Vec<Entry> {
        bytes.iter().map(|&b| Entry::uart(0, 9, b, Fault::None)).collect()
    }

    #[test]
    fn decode_status_text_and_worst_case() {
        let f = uart(&[0x55, 0x55, 0x0A]);
        let s = DecodeStatus { on: true, held: true, done: true, n: 3, err: 1, baud: 9600, input: "CH1", proto: Protocol::Uart, first: &f,
                                 state: "done", why: "-", fed: 8000, span: 8000, takes: 16, live: 5, age: Some(40) };
        assert_eq!(text(decode_status(&s)), "%DECODE 1 1 1 3 1 2580 CH1 UART done - 1f40 1f40 10 5 1 28 55 55 a\r\n");
        let none = DecodeStatus { on: false, held: false, done: false, n: 0, err: 0, baud: 115200, input: "CH2", proto: Protocol::Uart, first: &[],
                                    state: "idle", why: "peak", fed: 0, span: 0, takes: 0, live: 0, age: None };
        assert_eq!(text(decode_status(&none)), "%DECODE 0 0 0 0 0 1c200 CH2 UART idle peak 0 0 0 0 0 0\r\n");
        let m = u32::MAX;
        let f = uart(&[0xFF; 20]);
        let w = text(decode_status(&DecodeStatus { on: true, held: true, done: true, n: m, err: m, baud: m, input: "CH2", proto: Protocol::Uart, first: &f,
                                                 state: "decode", why: "inputoff", fed: m, span: m, takes: m, live: m, age: Some(m) }));
        assert_eq!(w, "%DECODE 1 1 1 -1 -1 -1 CH2 UART decode inputoff -1 -1 -1 -1 1 -1 ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff ff\r\n");
    }

    /// The UART record: the former text (the unit scripts' regex shape work/main/b6_block.py: `DECODE (on|off) held ([01]) done ([01]) n (\d+)
    /// err (\d+) baud (\d+) input (CH[12]) first (-|[0-9A-F]+)(?: state... takes (\d+))?`) is rebuilt by rawrec.py from these tokens.
    #[test]
    fn uart_record_tokens() {
        let f = uart(&[0x41, 0xBE]);
        let t = text(decode_status(&DecodeStatus { on: true, held: true, done: true, n: 2, err: 0, baud: 4800, input: "CH2", proto: Protocol::Uart,
                                                     first: &f, state: "done", why: "-", fed: 5, span: 6, takes: 7, live: 7, age: Some(7) }));
        assert_eq!(t, "%DECODE 1 1 1 2 0 12c0 CH2 UART done - 5 6 7 7 1 7 41 be\r\n");
    }

    #[test]
    fn decode_status_names_the_protocol_and_prints_kind_tokens() {
        let en = |k, v, f| Entry::new(k, 0, 9, v, f);
        let st = |proto, input, baud, first: &[Entry]| {
            text(decode_status(&DecodeStatus { on: true, held: true, done: true, n: first.len() as u32, err: 1, baud, input, proto, first,
                                                 state: "done", why: "-", fed: 100, span: 100, takes: 1, live: 1, age: Some(1) }))
        };
        let rt = |r: &str| std::format!("{r}\r\n");
        let i2c = [en(Kind::Start, 0, Fault::None), en(Kind::Address, 0xA0, Fault::None), en(Kind::Data, 0xA5, Fault::Nak), en(Kind::Stop, 0, Fault::None)];
        assert_eq!(st(Protocol::I2c, "CH1+CH2", 0, &i2c), rt("%DECODE 1 1 1 4 1 0 CH1+CH2 I2C done - 64 64 1 1 1 1 2 0 1 a0 100 a5 3 0"));
        let spi = [en(Kind::Data, 0xA5, Fault::None), en(Kind::Data, 0x3C, Fault::Partial)];
        assert_eq!(st(Protocol::Spi, "CH2+CH1", 0, &spi), rt("%DECODE 1 1 1 2 1 0 CH2+CH1 SPI done - 64 64 1 1 1 1 0 a5 100 3c"));
        let can = [en(Kind::Id, 0x100, Fault::None), en(Kind::Control, 4, Fault::None), en(Kind::Data, 0xA5, Fault::None), en(Kind::Check, 0x1A5F, Fault::Crc), en(Kind::Ack, 1, Fault::None)];
        assert_eq!(st(Protocol::Can, "CH1", 125_000, &can), rt("%DECODE 1 1 1 5 1 1e848 CH1 CAN done - 64 64 1 1 1 1 4 100 5 4 0 a5 106 1a5f 9 1"));
        let lin = [en(Kind::Break, 0, Fault::None), en(Kind::Sync, 0x55, Fault::None), en(Kind::Id, 0x3C, Fault::None), en(Kind::Check, 0x12, Fault::Checksum)];
        assert_eq!(st(Protocol::Lin, "CH2", 9600, &lin), rt("%DECODE 1 1 1 4 1 2580 CH2 LIN done - 64 64 1 1 1 1 7 0 8 55 4 3c 106 12"));
        assert_eq!(st(Protocol::Lin, "CH1", 9600, &[]), rt("%DECODE 1 1 1 0 1 2580 CH1 LIN done - 64 64 1 1 1 1"));
        // worst case: 20 entries -> 8 tokens, every number at u32::MAX: fits the line
        let m = u32::MAX;
        let long = [en(Kind::Id, 0x1FFF_FFFF, Fault::Stuff); 20];
        let w = text(decode_status(&DecodeStatus { on: true, held: true, done: true, n: m, err: m, baud: m, input: "CH2+CH1", proto: Protocol::Can, first: &long,
                                                     state: "decode", why: "inputoff", fed: m, span: m, takes: m, live: m, age: Some(m) }));
        assert!(w.ends_with(" 1 -1 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff 104 1fffffff\r\n"), "{w}");
    }

    #[test]
    fn short_texts() {
        assert_eq!(text(busy()), "ERR SHADOW read-out busy\r\n");
        assert_eq!(text(start(Ok(()))), "SHADOW started\r\n");
        assert_eq!(text(start(Err(&"no record"))), "ERR SHADOW no record\r\n");
        assert_eq!(text(loop_set(true)), "SHADOW LOOP on\r\n");
        assert_eq!(text(loop_set(false)), "SHADOW LOOP off\r\n");
        assert_eq!(text(depth_busy()), "ERR SHADOW DEPTH read-out busy\r\n");
        assert_eq!(text(depth(16384, true)), "SHADOW DEPTH 16384 started 1\r\n");
        assert_eq!(text(state("idle", None)), "SHADOW idle\r\n");
        assert_eq!(text(state("failed", Some(&"timeout"))), "SHADOW failed timeout\r\n");
        assert_eq!(text(meas_none(1)), "SHADOWM 2 -\r\n");
    }

    #[test]
    fn compare_text_and_worst_case() {
        let mut c = Compare { gen: 7, mode: fpgamap::window::Mode::Zip(3), win_start: -5, win_len: 600, matched: 1, missing: [2, 3], extra: [4, 5], near: 6, far: 7,
                              overlay: 8, timeouts: 9, first: None, composed: [10, 11], composed_first: None };
        assert_eq!(text(compare(&c, |r| r.ws(&[1, 3]))), "%SHCMP 7 1 3 -5 258 1 2 3 4 5 6 7 8 9 0 0 0 0 0 a b 0 0 0 0 0 1 3\r\n");
        c.first = Some((1, 2, 0xf800, 0x07e0));
        c.composed_first = Some((3, 4, 0x0001, 0xffff));
        assert_eq!(text(compare(&c, |r| r.w(0))), "%SHCMP 7 1 3 -5 258 1 2 3 4 5 6 7 8 9 1 1 2 f800 7e0 a b 1 3 4 1 ffff 0\r\n");
        let m = u32::MAX;
        let w = Compare { gen: m, mode: fpgamap::window::Mode::Interp(u16::MAX), win_start: i32::MIN, win_len: u16::MAX, matched: m, missing: [m; 2], extra: [m; 2], near: m, far: m,
                          overlay: m, timeouts: m, first: Some((u16::MAX, u16::MAX, u16::MAX, u16::MAX)), composed: [m; 2],
                          composed_first: Some((u16::MAX, u16::MAX, u16::MAX, u16::MAX)) };
        assert_eq!(text(compare(&w, |r| crate::reply::refs::compare_tail(r, 1, Err("ref slot 3 not stored")))), "%SHCMP -1 2 ffff -80000000 ffff -1 -1 -1 -1 -1 -1 -1 -1 -1 1 ffff ffff ffff ffff -1 -1 1 ffff ffff ffff ffff 2 15 ref slot 3 not stored\r\n");
        assert_eq!(text(compare(&Compare { gen: 5, mode: fpgamap::window::Mode::Pass, win_start: 0, win_len: 1, matched: 0, missing: [0; 2], extra: [0; 2], near: 0,
                                           far: 0, overlay: 0, timeouts: 0, first: None, composed: [0; 2], composed_first: None },
                                |r| crate::reply::refs::compare_tail(r, 1, Err("drive busy")))), "%SHCMP 5 0 0 0 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 2 a drive busy\r\n");
    }

    #[test]
    fn meas_text_and_worst_case() {
        let l = MeasLevels { n: 100, min: -128, max: 127, top: 100, base: -100, sum: -5, sq: 99 };
        let t = MeasTiming { rising: 3, first_rise: 10, last_rise: 200,
                             sums: [MeasSums { sum: 1, count: 2 }, MeasSums { sum: 3, count: 4 }, MeasSums { sum: 5, count: 6 }, MeasSums { sum: 7, count: 8 }] };
        assert_eq!(text(meas(0, 5, Some(l), Some(t))),
                   "%SHM 1 5 1 64 -80 7f 64 -64 -5 -1 63 0 1 3 a 0 c8 0 1 0 2 3 0 4 5 0 6 7 0 8\r\n");
        assert_eq!(text(meas(1, 0, None, None)), "%SHM 2 0 0 0\r\n");
        assert_eq!(text(meas_stats(1, 1, &[])), "%SHMS 2 1\r\n");
        let r = |kind, cur| MeasStatRow { kind, cur, mean: Some(-5), min: Some(i64::MIN), max: Some(i64::MAX), n: u32::MAX };
        assert_eq!(text(meas_stats(0, 0, &[MeasStatRow { kind: 0, cur: Some(1000), mean: None, min: None, max: None, n: 0 }, r(6, None)])),
                   "%SHMS 1 0 0 1 3e8 0 0 0 0 0 0 0 0 0 0 0 6 0 0 0 1 -5 -1 1 0 -80000000 1 -1 7fffffff -1\r\n");
        text(meas_stats(0, 0, &[r(6, Some(i64::MIN)), r(7, Some(i64::MIN)), r(8, Some(i64::MIN))])); // the worst page fits LINE_CAP
        let w = MeasLevels { n: u32::MAX, min: i8::MIN, max: i8::MIN, top: i8::MIN, base: i8::MIN, sum: i64::MIN, sq: u64::MAX };
        let s = || MeasSums { sum: i64::MIN, count: u32::MAX };
        let t = MeasTiming { rising: u32::MAX, first_rise: i64::MIN, last_rise: i64::MIN, sums: [s(), s(), s(), s()] };
        text(meas(1, u32::MAX, Some(w), Some(t)));
    }
}
