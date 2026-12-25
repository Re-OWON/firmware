//! TakeRunner replies: `SHADOW`, `SHADOW LOOP`, `SHADOW DEPTH`, `SHADOW?`, `SHADOWM?`. "TakeRunner"
//! is the MCU's own analysis of a record (spans, measurements, FFT; there is no FPGA trace render
//! or measure engine); the status of the held record's mask / ETS / decode jobs is in `held.rs`.
use super::line;
use super::raw::{self, Rec, words};
use crate::ReplyText;
use core::fmt::{Display, Write};
use fpgamap::glass::Mismatch;
use scope_core::channel::ChannelId;

/// `ERR SHADOW read-out busy` (a CSV / screen read-out owns the FIFO).
pub fn busy() -> impl ReplyText {
    crate::reply_lit(lit!(b"ERR SHADOW read-out busy"))
}

/// `SHADOW started` or `ERR SHADOW <why>`.
pub fn start(r: Result<(), &dyn Display>) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = match r {
            Ok(()) => write!(out, "SHADOW started"),
            Err(e) => write!(out, "ERR SHADOW {e}"),
        };
    })
}

/// `SHADOW LOOP on|off`.
pub fn loop_set(on: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SHADOW LOOP {}", if on { "on" } else { "off" });
    })
}

/// `SHADOW <name> <value>`: a take-run scheduling setting (DEFER, SPREAD, CHAIN).
pub fn setting(name: &str, value: u32) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "SHADOW {name} {value}");
    })
}

/// The counters of `SHADOW LOOP?` (app::take_loop::LoopRunner + the sweep time).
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
pub fn loop_status<'a>(s: &'a LoopStatus<'a>) -> impl ReplyText + 'a {
    raw::rec("SLOOP", move |r| {
        r.ws(&words![s.on, s.runs, s.failed, s.elapsed_ms, s.rate10]);
        r.text(s.last_fail.unwrap_or("-"));
        r.ws(
            &words![s.sweep_us, s.fft, s.gap_max_ms, s.gap_long, s.up, s.drop, s.owed, s.waiting,],
        );
    })
}

/// `ERR SHADOW DEPTH read-out busy`.
pub fn depth_busy() -> impl ReplyText {
    crate::reply_lit(lit!(b"ERR SHADOW DEPTH read-out busy"))
}

/// `SHADOW DEPTH <samples> started <0|1>`.
pub fn depth(samples: u32, acquiring: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SHADOW DEPTH {} started {}", samples, u32::from(acquiring));
    })
}

/// The state lines of `SHADOW?` before a finished run: `idle`, `running`, `waiting`, `stale`, `failed <why>`.
pub fn state<'a>(name: &'a str, why: Option<&'a dyn Display>) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = match why {
            Some(e) => write!(out, "SHADOW {name} {e}"),
            None => write!(out, "SHADOW {name}"),
        };
    })
}

/// The values of a finished run's `SHADOW?` composite compare.
pub struct Compare {
    pub gen: u32,
    pub mode: scope_core::window::Mode,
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
    pub first: Option<Mismatch>,
    pub composed: [u32; 2],
    pub composed_first: Option<Mismatch>,
}

/// `SHADOW gen .. composed .. [cfirst ..]` + the REF tail as the record `%SHCMP <gen> <mode kind 0 Pass 1 Zip 2 Interp> <mode n> <start>
/// <len> <match> <missing x2> <extra x2> <near> <far> <overlay> <timeouts> <first: 0|1 x y got exp> <composed x2> <cfirst: 0|1 x y got exp>` +
/// the tokens `refs` writes (refs::compare_tail).
pub fn compare<'a>(c: &'a Compare, refs: impl FnOnce(&mut Rec) + 'a) -> impl ReplyText + 'a {
    raw::rec("SHCMP", move |r| {
        let (kind, n) = match c.mode {
            scope_core::window::Mode::Pass => (0, 0),
            scope_core::window::Mode::Zip(n) => (1, n),
            scope_core::window::Mode::Interp(n) => (2, n),
        };
        r.ws(&words![
            c.gen,
            kind,
            n,
            c.win_start,
            c.win_len,
            c.matched,
            c.missing[0],
            c.missing[1],
            c.extra[0],
            c.extra[1],
            c.near,
            c.far,
            c.overlay,
            c.timeouts,
        ]);
        r.first4(c.first);
        // MCU-rendered screenshot check: every key pixel vs fpgamap::glass::compose (overlay pixels = `overlay`)
        r.ws(&c.composed);
        r.first4(c.composed_first);
        refs(r);
    })
}

/// `SHADOWM <ch> -`: no finished run of the shown record.
pub fn meas_none(ch: ChannelId) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SHADOWM {} -", ch.index() as u32 + 1);
    })
}

/// One chosen type's statistics (scope_core::measure::KindStats; raw uV / ps / mHz).
#[derive(Clone, Copy)]
pub struct MeasStatRow {
    pub kind: u8,
    pub cur: Option<i64>,
    pub mean: Option<i64>,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub n: u32,
}

/// `SHADOWM <ch> stats <p> <k>:<cur>/<mean>/<min>/<max>/<n> ... | -` as the record `%SHMS <ch 1-based> <page>` + per row `<kind>
/// <set cur> <cur lo> <cur hi> <mean ..> <min ..> <max ..> <n>` (an i64 = low word, high word).
pub fn meas_stats(ch: ChannelId, page: u8, rows: &[MeasStatRow]) -> impl ReplyText + '_ {
    raw::rec("SHMS", move |r| {
        r.ws(&words![ch.index() as u32 + 1, page]);
        for row in rows {
            r.w(row.kind);
            for v in [row.cur, row.mean, row.min, row.max] {
                r.w(v.is_some());
                r.w64(v.unwrap_or(0) as u64);
            }
            r.w(row.n);
        }
    })
}

/// Level counters of a channel (scope_core::meas_stream::Levels).
pub struct MeasLevels {
    pub n: u32,
    pub min: i8,
    pub max: i8,
    pub top: i8,
    pub base: i8,
    pub sum: i64,
    pub sq: u64,
}

/// Edge-time sums (scope_core::meas_stream::Sums).
pub struct MeasSums {
    pub sum: i64,
    pub count: u32,
}

/// Timing counters (scope_core::meas_stream::TimingResult): high / low / rise / fall in this order.
pub struct MeasTiming {
    pub rising: u32,
    pub first_rise: i64,
    pub last_rise: i64,
    pub sums: [MeasSums; 4],
}

/// `SHADOWM <ch> gen <g> n .. | levels - ; edges .. | timing -` as the record `%SHM <ch 1-based> <gen>` + `0` | `1 <n> <min>
/// <max> <top> <base> <sum: lo hi> <sq: lo hi>` + `0` | `1 <rising> <first lo hi> <last lo hi>` + high / low / rt / ft `<sum lo hi> <count>`.
pub fn meas(
    ch: ChannelId,
    gen: u32,
    levels: Option<MeasLevels>,
    timing: Option<MeasTiming>,
) -> impl ReplyText {
    raw::rec("SHM", move |r| {
        r.ws(&[ch.index() as u32 + 1, gen]);
        match levels {
            Some(l) => {
                r.ws(&words![1, l.n, l.min, l.max, l.top, l.base,]);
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

    #[test]
    fn setting_and_loop_status_texts() {
        assert_eq!(text(setting("DEFER", 1)), "SHADOW DEFER 1\r\n");
        assert_eq!(text(setting("SPREAD", u32::MAX)), "SHADOW SPREAD 4294967295\r\n");
        let s = LoopStatus {
            on: true,
            runs: 10,
            failed: 1,
            elapsed_ms: 500,
            rate10: 200,
            last_fail: None,
            sweep_us: 1234,
            fft: 5,
            gap_max_ms: 70,
            gap_long: 2,
            up: 9,
            drop: 1,
            owed: true,
            waiting: 3,
        };
        assert_eq!(text(loop_status(&s)), "%SLOOP 1 a 1 1f4 c8 1 - 4d2 5 46 2 9 1 1 3\r\n");
        let m = u32::MAX;
        assert_eq!(
            text(loop_status(&LoopStatus {
                on: false,
                runs: m,
                failed: m,
                elapsed_ms: m,
                rate10: m,
                last_fail: Some("record too short"),
                sweep_us: m,
                fft: m,
                gap_max_ms: m,
                gap_long: m,
                up: m,
                drop: m,
                owed: true,
                waiting: m
            })),
            "%SLOOP 0 -1 -1 -1 -1 10 record too short -1 -1 -1 -1 -1 -1 1 -1\r\n"
        );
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
        assert_eq!(text(meas_none(ChannelId::Ch2)), "SHADOWM 2 -\r\n");
    }

    #[test]
    fn compare_text_and_worst_case() {
        let mut c = Compare {
            gen: 7,
            mode: scope_core::window::Mode::Zip(3),
            win_start: -5,
            win_len: 600,
            matched: 1,
            missing: [2, 3],
            extra: [4, 5],
            near: 6,
            far: 7,
            overlay: 8,
            timeouts: 9,
            first: None,
            composed: [10, 11],
            composed_first: None,
        };
        assert_eq!(
            text(compare(&c, |r| r.ws(&[1, 3]))),
            "%SHCMP 7 1 3 -5 258 1 2 3 4 5 6 7 8 9 0 0 0 0 0 a b 0 0 0 0 0 1 3\r\n"
        );
        c.first = Some(Mismatch { x: 1, y: 2, got: 0xf800, expected: 0x07e0 });
        c.composed_first = Some(Mismatch { x: 3, y: 4, got: 0x0001, expected: 0xffff });
        assert_eq!(
            text(compare(&c, |r| r.w(0))),
            "%SHCMP 7 1 3 -5 258 1 2 3 4 5 6 7 8 9 1 1 2 f800 7e0 a b 1 3 4 1 ffff 0\r\n"
        );
        let m = u32::MAX;
        let w = Compare {
            gen: m,
            mode: scope_core::window::Mode::Interp(u16::MAX),
            win_start: i32::MIN,
            win_len: u16::MAX,
            matched: m,
            missing: [m; 2],
            extra: [m; 2],
            near: m,
            far: m,
            overlay: m,
            timeouts: m,
            first: Some(Mismatch { x: u16::MAX, y: u16::MAX, got: u16::MAX, expected: u16::MAX }),
            composed: [m; 2],
            composed_first: Some(Mismatch {
                x: u16::MAX,
                y: u16::MAX,
                got: u16::MAX,
                expected: u16::MAX,
            }),
        };
        assert_eq!(
            text(compare(&w, |r| crate::reply::refs::compare_tail(
                r,
                1,
                Err("ref slot 3 not stored")
            ))),
            "%SHCMP -1 2 ffff -80000000 ffff -1 -1 -1 -1 -1 -1 -1 -1 -1 1 ffff ffff ffff ffff -1 -1 1 ffff ffff ffff ffff 2 15 ref slot 3 not stored\r\n"
        );
        assert_eq!(
            text(compare(
                &Compare {
                    gen: 5,
                    mode: scope_core::window::Mode::Pass,
                    win_start: 0,
                    win_len: 1,
                    matched: 0,
                    missing: [0; 2],
                    extra: [0; 2],
                    near: 0,
                    far: 0,
                    overlay: 0,
                    timeouts: 0,
                    first: None,
                    composed: [0; 2],
                    composed_first: None
                },
                |r| crate::reply::refs::compare_tail(r, 1, Err("drive busy"))
            )),
            "%SHCMP 5 0 0 0 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 2 a drive busy\r\n"
        );
    }

    #[test]
    fn meas_text_and_worst_case() {
        let l = MeasLevels { n: 100, min: -128, max: 127, top: 100, base: -100, sum: -5, sq: 99 };
        let t = MeasTiming {
            rising: 3,
            first_rise: 10,
            last_rise: 200,
            sums: [
                MeasSums { sum: 1, count: 2 },
                MeasSums { sum: 3, count: 4 },
                MeasSums { sum: 5, count: 6 },
                MeasSums { sum: 7, count: 8 },
            ],
        };
        assert_eq!(
            text(meas(ChannelId::Ch1, 5, Some(l), Some(t))),
            "%SHM 1 5 1 64 -80 7f 64 -64 -5 -1 63 0 1 3 a 0 c8 0 1 0 2 3 0 4 5 0 6 7 0 8\r\n"
        );
        assert_eq!(text(meas(ChannelId::Ch2, 0, None, None)), "%SHM 2 0 0 0\r\n");
        assert_eq!(text(meas_stats(ChannelId::Ch2, 1, &[])), "%SHMS 2 1\r\n");
        let r = |kind, cur| MeasStatRow {
            kind,
            cur,
            mean: Some(-5),
            min: Some(i64::MIN),
            max: Some(i64::MAX),
            n: u32::MAX,
        };
        assert_eq!(
            text(meas_stats(
                ChannelId::Ch1,
                0,
                &[
                    MeasStatRow {
                        kind: 0,
                        cur: Some(1000),
                        mean: None,
                        min: None,
                        max: None,
                        n: 0
                    },
                    r(6, None)
                ]
            )),
            "%SHMS 1 0 0 1 3e8 0 0 0 0 0 0 0 0 0 0 0 6 0 0 0 1 -5 -1 1 0 -80000000 1 -1 7fffffff -1\r\n"
        );
        text(meas_stats(
            ChannelId::Ch1,
            0,
            &[r(6, Some(i64::MIN)), r(7, Some(i64::MIN)), r(8, Some(i64::MIN))],
        )); // the worst page fits LINE_CAP
        let w = MeasLevels {
            n: u32::MAX,
            min: i8::MIN,
            max: i8::MIN,
            top: i8::MIN,
            base: i8::MIN,
            sum: i64::MIN,
            sq: u64::MAX,
        };
        let s = || MeasSums { sum: i64::MIN, count: u32::MAX };
        let t = MeasTiming {
            rising: u32::MAX,
            first_rise: i64::MIN,
            last_rise: i64::MIN,
            sums: [s(), s(), s(), s()],
        };
        text(meas(ChannelId::Ch2, u32::MAX, Some(w), Some(t)));
    }
}
