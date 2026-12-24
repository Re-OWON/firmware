//! Device replies: `FLAG?`, `DMM?`, `DMMUI?`, `UP?`, `CRASH?`, `HANG`, `GENZ`, `BL`, `KEY?`, `BAT`, `BAT FORCE`.
use super::{line, raw};
use crate::{Line, ReplyText};
use core::fmt::Write;

/// The SPI flash part of `STAT?` (fw hw.flash: the chip id, a wrong id, or the init failure).
pub enum SpiState {
    Id(u32),
    WrongId(u32),
    InitFailed,
}

/// The values of `STAT?` (MSC block counts, SPI flash, settings saver).
pub struct Stat {
    pub written: u32,
    pub skipped: u32,
    pub errors: u32,
    pub spi: SpiState,
    /// `settings_io::Opened` variant name (`Opened::name` in the fw).
    pub set: &'static str,
    pub seq: u32,
    pub saves: u32,
    pub save_errors: u32,
    /// PC blocks the SYSTEM/TABLE.BIN guard refused (`msc::Disk::table_refused`).
    pub table_refused: u32,
    /// The guard stopped every PC write until the next attach of the drive.
    pub pc_writes_stopped: bool,
    /// The stale-mount rule (`msc::Disk::mount`, MSC-STALE-FAT): PREVENT / ALLOW MEDIUM REMOVAL commands and USB Suspend entries
    /// counted, the rule's two flags, PC WRITEs refused while stale, the opcode that took the last UNIT ATTENTION (hex).
    pub prevent: u32,
    pub allow: u32,
    pub suspend: u32,
    pub session: bool,
    pub stale: bool,
    pub stale_refused: u32,
    pub ua_opcode: u8,
    /// State of SYSTEM/TABLE.BIN at the start or after a restore (`settings::table::State::name`).
    pub table: &'static str,
}

/// `STAT written <n> skipped <n> errors <n> spi <hex6|err-id-hex6|err-init> set <opened> seq <n> w <n> e <n> table_refused <n> pc_writes_stopped <0|1>
/// prevent <n> allow <n> suspend <n> session <0|1> stale <0|1> refused <n> ua <hex2> table=<equal|differs|missing|no_volume>`, filled into `out` (the `Console::feed` callback; `Console` appends nothing).
pub fn stat(out: &mut Line, s: &Stat) {
    let _ = write!(out, "STAT written {} skipped {} errors {}", s.written, s.skipped, s.errors);
    let _ = match s.spi {
        SpiState::Id(id) => write!(out, " spi {id:06x}"),
        SpiState::WrongId(id) => write!(out, " spi err-id-{id:06x}"),
        SpiState::InitFailed => write!(out, " spi err-init"),
    };
    let _ = write!(
        out,
        " set {} seq {} w {} e {} table_refused {} pc_writes_stopped {} prevent {} allow {} suspend {} session {} stale {} refused {} ua {:02x}",
        s.set,
        s.seq,
        s.saves,
        s.save_errors,
        s.table_refused,
        u8::from(s.pc_writes_stopped),
        s.prevent,
        s.allow,
        s.suspend,
        u8::from(s.session),
        u8::from(s.stale),
        s.stale_refused,
        s.ua_opcode
    );
    // no `write!` and no loop: both would add to the fast flash
    let _ = out.write_str(" table=");
    let _ = out.write_str(s.table);
    let _ = out.write_str("\r\n");
}

/// `FLAG <word 2> CRC <word 0> GATE <word 3>` (status page put_words, hex) as the record `%FLAG <word 2> <word 0> <word 3>`.
pub fn flag(word2: u32, word0: u32, word3: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "FLAG", &[word2, word0, word3])
}

/// `GEN MOD?`: `GEN MOD <OFF|SWEEP|AM|FM|BURST>` then the settings of the active mode (Off: none):
/// SWEEP `stop <Hz> time <ms> <LIN|LOG>`, AM `depth <0.1 %> rate <0.1 Hz>`, FM `dev <Hz> rate <0.1
/// Hz>`, BURST `cycles <n> period <us|MANUAL>`; sent as the record `%GENMOD <mode index 0..4>` +
/// SWEEP `<stop> <time> <log 0|1>`, AM `<depth> <rate>`, FM `<dev> <rate>`, BURST `<cycles> <period
/// us> <manual 0|1>` (the host decoder prints the text form).
pub fn gen_mod(m: &fpgamap::gen_settings::GenMod) -> impl ReplyText + '_ {
    use fpgamap::gen_settings::ModMode;
    raw::rec("GENMOD", move |r| {
        r.ws(&[m.mode() as u32]);
        match m.mode() {
            ModMode::Off => {}
            ModMode::Sweep => r.ws(&[m.f2_hz(), m.sweep_time_ms(), u32::from(m.log())]),
            ModMode::Am => r.ws(&[u32::from(m.depth()), u32::from(m.rate_dhz())]),
            ModMode::Fm => r.ws(&[m.f2_hz(), u32::from(m.rate_dhz())]),
            ModMode::Burst => {
                r.ws(&[u32::from(m.count()), m.burst_period_us(), u32::from(m.manual())]);
            }
        }
    })
}

/// `GEN?`: `GEN shape <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8|BITS0..4> out <on|off> hz <Hz> mvpp <mV>
/// offset <mV> load <ohm|HZ>` then ` sym <permille>` (RAMP) / ` duty <permille> rise <ns> fall
/// <ns>` (PULS); `<Hz>` exact (up to 6 decimals, trailing zeros left out). The values are the
/// arguments of `GEN <shape> <Hz> <mVpp> <offset> <ohm|HZ> [SYM=..] [DUTY=.. RISE=.. FALL=..]`.
/// `BITS<p>` = decode test bit pattern p (the Types UART / LIN / CAN are BITS0 / BITS1 / BITS3;
/// `GEN BITS<p>` sets it back). Sent as the record `%GEN <shape kind 0 SIN 1 SQU 2 RAMP 3 PULS 4
/// ARB 5 FILE 6 BITS 7 DC> <index> <on> <uHz lo hi> <mvpp> <offset> <ohm, 0 = HZ> <sym or duty>
/// <rise ns> <fall ns>` (the host decoder prints the text form).
pub fn gen_query(g: &fpgamap::gen::Gen, on: bool) -> impl ReplyText + '_ {
    use fpgamap::gen::{Arb, Load, Shape};
    raw::rec("GEN", move |r| {
        let (kind, n, a, rise, fall) = match g.shape {
            Shape::Sine => (0, 0, 0, 0, 0),
            Shape::Square { .. } => (1, 0, 0, 0, 0),
            Shape::Ramp { symmetry } => (2, 0, u32::from(symmetry), 0, 0),
            Shape::Pulse { duty, rise_ns, fall_ns } => (3, 0, u32::from(duty), rise_ns, fall_ns),
            Shape::Arb(a) => {
                (4, Arb::ALL.iter().position(|&b| b == a).unwrap_or(0) as u32, 0, 0, 0)
            }
            Shape::File(n) => (5, u32::from(n), 0, 0, 0),
            Shape::Bits(p) => (6, u32::from(p), 0, 0, 0),
            Shape::Dc => (7, 0, 0, 0, 0),
        };
        r.ws(&[kind, n, u32::from(on)]);
        r.w64(g.f_uhz);
        r.ws(&[
            g.ampl_mv,
            g.offset_mv as u32,
            match g.load {
                Load::HighZ => 0,
                Load::Ohm(o) => u32::from(o),
            },
            a,
            rise,
            fall,
        ]);
    })
}

/// The first line of `DMM?`.
pub struct DmmLink {
    pub open: bool,
    pub power: bool,
    /// `dmm::session::Link` variant name (`link_name` in the fw).
    pub link: &'static str,
    pub busy: bool,
    pub bytes: u32,
    pub frames: u32,
    pub start_answers: u32,
    pub ms: u32,
    pub rx_prio: u8,
    pub rx_overrun: bool,
    /// Bytes written to the chip (plan Key / Tx steps, wrapping; does a key reach the UART). u8 so
    /// the worst-case reply stays within LINE_CAP (a key check reads the step, not the total).
    pub tx_bytes: u8,
}

/// `DMM?`: the link line (ends with ` last` + the newest frame's bytes when the whole reply still fits `LINE_CAP`; the
/// absolute worst case, four 12-byte frames with 10-digit times, does not), then one `F<k> <ms>: <hex bytes>` line per
/// kept raw frame (newest first).
/// Sent as the record `%DMM <open> <power> <link> <busy> <bytes> <frames> <answers> <ms> <rxprio> <rxovr> <tx>` then per kept raw frame
/// `<ms> <byte count> <byte>...` (the host decoder prints the lines above, the `last` tail only when the whole reply fits `LINE_CAP`).
pub fn dmm<'a>(d: &'a DmmLink, raw: &'a [(u32, &'a [u8])]) -> impl ReplyText + 'a {
    raw::rec("DMM", move |r| {
        r.ws(&[u32::from(d.open), u32::from(d.power)]);
        r.tok(d.link);
        r.ws(&[
            u32::from(d.busy),
            d.bytes,
            d.frames,
            d.start_answers,
            d.ms,
            u32::from(d.rx_prio),
            u32::from(d.rx_overrun),
            u32::from(d.tx_bytes),
        ]);
        for (ms, bytes) in raw {
            r.ws(&[*ms, bytes.len() as u32]);
            for &b in *bytes {
                r.w(u32::from(b));
            }
        }
    })
}

/// `DMMUI hold <0|1> note "<text>"`: the DMM screen's hold flag and note line (dmm Session hold / note; empty = no note). A `"` or `\` in the note is
/// written as `\"` / `\\`, so the host parser finds the closing quote.
pub fn dmm_ui(hold: bool, note: &str) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "DMMUI hold {} note \"", u32::from(hold));
        for c in note.chars() {
            if c == '"' || c == '\\' {
                let _ = out.write_char('\\');
            }
            let _ = out.write_char(c);
        }
        let _ = out.write_char('"');
    })
}

/// `UP ms <n> reset <cause> dbg <0|1>` (cause: RCU_RSTSCK word, `resetcause::write_cause`; dbg 1 =
/// a debugger is or was
/// attached).
pub fn uptime(ms: u64, reset_flags: u32, debugger_seen: bool) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "UP ms {ms} reset ");
        let _ = crate::resetcause::write_cause(out, reset_flags);
        let _ = write!(out, " dbg {}", u32::from(debugger_seen));
    })
}

/// `CRASH none`: no valid crash record.
pub fn crash_none() -> impl ReplyText {
    crate::reply_lit(lit!(b"CRASH none"))
}

/// `CRASH panic [<hex>..]`: the calls that led to the panic, innermost first; a 0 is no call.
pub fn crash_panic(calls: &[u32]) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = out.write_str("CRASH panic");
        for call in calls.iter().filter(|&&call| call != 0) {
            let _ = write!(out, " {call:#010x}");
        }
    })
}

/// `CRASH <kind> [irq <n>] pc <hex> lr <hex> cfsr <hex>`: a fault record (`irq` only for `IRQ?`).
pub fn crash_fault(
    kind: &str,
    irq: Option<i32>,
    pc: u32,
    lr: u32,
    cfsr: u32,
) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "CRASH {kind} ");
        if let Some(n) = irq {
            let _ = write!(out, "irq {n} ");
        }
        let _ = write!(out, "pc {pc:#010x} lr {lr:#010x} cfsr {cfsr:#010x}");
    })
}

/// `HANG` refusal by the debugger state (`attached` = DHCSR C_DEBUGEN, `used` = DBGMCU_CR FWDGT_HOLD); `None` = the
/// hang may run. Asked at the command and again when the spin starts (fw console_cmd/device.rs).
pub fn hang_refusal(attached: bool, used: bool) -> Option<impl ReplyText> {
    if attached {
        Some(crate::reply_lit(lit!(b"ERR HANG debugger attached (C_DEBUGEN)")))
    } else if used {
        Some(crate::reply_lit(lit!(b"ERR HANG debugger used since power-on (FWDGT_HOLD)")))
    } else {
        None
    }
}

/// `HANG no kick <HANG_MS> ms`: the hang is accepted (sent before the spin starts).
pub fn hang_started() -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "HANG no kick {} ms", crate::HANG_MS);
    })
}

/// `HANG SURVIVED`: the spin ran its whole bound without a watchdog reset (FWDGT not running).
pub fn hang_survived() -> impl ReplyText {
    crate::reply_lit(lit!(b"HANG SURVIVED"))
}

/// `GENZ <counts> ref <r>` (`reference` = the 0x56 band ref the trim was set against) or `GENZ <counts> no master`; the record
/// `%GENZ <counts> <has ref> <ref>`.
pub fn gen_trim(counts: i16, reference: Option<u16>) -> impl ReplyText {
    move |out: &mut Line| {
        raw::put_words(
            out,
            "GENZ",
            &[
                i32::from(counts) as u32,
                u32::from(reference.is_some()),
                u32::from(reference.unwrap_or(0)),
            ],
        );
    }
}

/// `BL <duty>` (the duty set).
pub fn backlight(duty: u16) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "BL {}", u32::from(duty));
    })
}

/// `SLEEPTEST <delay s>` (the test is armed).
pub fn sleeptest(delay_s: u16) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "SLEEPTEST {}", u32::from(delay_s));
    })
}

/// `KEY word <hex3> code <n|?> presses <n> last <n>` as the record `%KEYW <word> <has code> <code> <presses> <last>`.
pub fn keys(word: u16, code: Option<u8>, presses: u32, last_code: u8) -> impl ReplyText {
    move |out: &mut Line| {
        raw::put_words(
            out,
            "KEYW",
            &[
                u32::from(word),
                u32::from(code.is_some()),
                u32::from(code.unwrap_or(0)),
                presses,
                u32::from(last_code),
            ],
        );
    }
}

/// `BAT FORCE <mV>` (0 = the ADC again).
pub fn battery_force(forced_mv: Option<u32>) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "BAT FORCE {}", forced_mv.unwrap_or(0));
    })
}

/// One battery ADC reading (fw adc::Reading).
pub struct Battery {
    pub mv: u32,
    pub raw: u32,
    pub vref: u32,
    pub vref_min: u32,
    pub vref_max: u32,
    pub vdda_mv: u32,
    pub external_power: bool,
}

/// `BAT mV <mV> raw <n> vref <n> (<min>..<max>) vdda <mV> ext <0|1>` or `BAT err <error>`: the record `%BAT 1 <mV> <raw> <vref> <min> <max>
/// <vdda> <ext>` or `%BAT 0 <error: text>`.
pub fn battery<'a>(r: Result<Battery, &'static str>) -> impl ReplyText + 'a {
    raw::rec("BAT", move |o| match r {
        Ok(r) => o.ws(&[
            1,
            r.mv,
            r.raw,
            r.vref,
            r.vref_min,
            r.vref_max,
            r.vdda_mv,
            u32::from(r.external_power),
        ]),
        Err(e) => {
            o.w(0);
            o.text(e);
        }
    })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    #[test]
    fn stat_texts_and_worst_case() {
        let run = |s: &Stat| {
            let mut l = Line::new();
            stat(&mut l, s);
            assert!(!l.is_cut());
            assert!(l.as_bytes().len() <= crate::LINE_CAP);
            l
        };
        let s = |spi| Stat {
            written: 3,
            skipped: 4,
            errors: 0,
            spi,
            set: "Loaded",
            seq: 7,
            saves: 2,
            save_errors: 1,
            table_refused: 5,
            pc_writes_stopped: true,
            prevent: 1,
            allow: 2,
            suspend: 3,
            session: true,
            stale: false,
            stale_refused: 4,
            ua_opcode: 0x28,
            table: "equal",
        };
        assert_eq!(run(&s(SpiState::Id(0xef4018))).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi ef4018 set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 prevent 1 allow 2 suspend 3 session 1 stale 0 refused 4 ua 28 table=equal\r\n");
        assert_eq!(run(&s(SpiState::WrongId(0x12))).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi err-id-000012 set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 prevent 1 allow 2 suspend 3 session 1 stale 0 refused 4 ua 28 table=equal\r\n");
        assert_eq!(run(&s(SpiState::InitFailed)).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi err-init set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 prevent 1 allow 2 suspend 3 session 1 stale 0 refused 4 ua 28 table=equal\r\n");
        let m = u32::MAX;
        run(&Stat {
            written: m,
            skipped: m,
            errors: m,
            spi: SpiState::WrongId(m),
            set: "Defaults",
            seq: m,
            saves: m,
            save_errors: m,
            table_refused: m,
            pc_writes_stopped: true,
            prevent: m,
            allow: m,
            suspend: m,
            session: true,
            stale: true,
            stale_refused: m,
            ua_opcode: 0xFF,
            table: "no_volume",
        });
    }

    #[test]
    fn short_replies() {
        assert_eq!(text(flag(1, 0xdead_beef, 0x80)), "%FLAG 1 -21524111 80\r\n");
        assert_eq!(text(gen_trim(-5, Some(1234))), "%GENZ -5 1 4d2\r\n");
        assert_eq!(text(gen_trim(i16::MAX, None)), "%GENZ 7fff 0 0\r\n");
        assert_eq!(text(backlight(1000)), "BL 1000\r\n");
        assert_eq!(text(sleeptest(15)), "SLEEPTEST 15\r\n");
        assert_eq!(text(keys(0x1ff, Some(12), 3, 9)), "%KEYW 1ff 1 c 3 9\r\n");
        assert_eq!(text(keys(0x1ff, None, u32::MAX, 255)), "%KEYW 1ff 0 0 -1 ff\r\n");
        assert_eq!(text(battery_force(Some(3300))), "BAT FORCE 3300\r\n");
        assert_eq!(text(battery_force(None)), "BAT FORCE 0\r\n");
    }

    #[test]
    fn crash_text() {
        assert_eq!(text(crash_none()), "CRASH none\r\n");
        assert_eq!(
            text(crash_panic(&[0x0801_0000, 0x0802_0002, 0, 0, 0])),
            "CRASH panic 0x08010000 0x08020002\r\n"
        );
        assert_eq!(text(crash_panic(&[0; 5])), "CRASH panic\r\n");
        assert_eq!(
            text(crash_fault("HFLT", None, 0x0800_1234, 0x0800_2001, 0x82)),
            "CRASH HFLT pc 0x08001234 lr 0x08002001 cfsr 0x00000082\r\n"
        );
        assert_eq!(
            text(crash_fault("IRQ?", Some(-1), 0, 0, 0)),
            "CRASH IRQ? irq -1 pc 0x00000000 lr 0x00000000 cfsr 0x00000000\r\n"
        );
    }

    /// Record -> reply line per kind, as the fw handler does it (`crash_reply`).
    #[test]
    fn crash_record_to_line() {
        use app::crash_record::*;
        let st = FaultStatus { cfsr: 0x82, hfsr: 0x4000_0000, icsr: 3, mmfar: 0x2000_0100 };
        let reply = |r: &FaultRecord| {
            let crash = crash_of(r);
            move |out: &mut Line| match crash {
                Crash::None => out.say(crash_none()),
                Crash::Panic { calls } => out.say(crash_panic(&calls)),
                Crash::Fault { kind, pc, lr, cfsr, irq } => {
                    out.say(crash_fault(kind, irq, pc, lr, cfsr));
                }
            }
        };
        let calls = [0x0801_0000, 0x0802_0000, 0x0803_0000, 0x0804_0000, 0x0805_0000];
        assert_eq!(
            text(reply(&panic_record(calls, 0x2000_1000, st))),
            "CRASH panic 0x08010000 0x08020000 0x08030000 0x08040000 0x08050000\r\n"
        );
        assert_eq!(
            text(reply(&frame_record(
                KIND_HARDFAULT,
                [0x0800_1234, 0x0800_2001, 0x6100_0000],
                0x2000_05a0,
                st
            ))),
            "CRASH HFLT pc 0x08001234 lr 0x08002001 cfsr 0x00000082\r\n"
        );
        assert_eq!(
            text(reply(&plain_record(KIND_UNHANDLED_IRQ, 5, 0x2000_1000, st))),
            "CRASH IRQ? irq 5 pc 0x00000000 lr 0x00000000 cfsr 0x00000082\r\n"
        );
        let junk = 0xdead_beef;
        let status = FaultStatus { cfsr: junk, hfsr: junk, icsr: junk, mmfar: junk };
        let random =
            FaultRecord { kind: junk, pc: junk, lr: junk, xpsr: junk, status, frame_sp: junk };
        assert_eq!(text(reply(&random)), "CRASH none\r\n");
    }

    #[test]
    fn dmm_ui_text() {
        assert_eq!(text(dmm_ui(false, "")), "DMMUI hold 0 note \"\"\r\n");
        assert_eq!(
            text(dmm_ui(true, "Range not reached")),
            "DMMUI hold 1 note \"Range not reached\"\r\n"
        );
        // a quote and a backslash in the note are escaped (host parser train2_unit dmm_ui_state unescapes)
        assert_eq!(text(dmm_ui(true, "a\"b\\c")), "DMMUI hold 1 note \"a\\\"b\\\\c\"\r\n");
        // round trip: the host parser's rule (a backslash takes the next char literally, an unescaped quote ends the note)
        let note = "say \"hi\" \\ then \\\"x\\\\";
        let reply = text(dmm_ui(false, note));
        let body =
            reply.strip_prefix("DMMUI hold 0 note \"").unwrap().strip_suffix("\"\r\n").unwrap();
        let (mut back, mut n, mut chars) = ([0u8; 64], 0, body.chars());
        while let Some(c) = chars.next() {
            assert_ne!(c, '"', "an unescaped quote inside the note: {reply}");
            back[n] = if c == '\\' { chars.next().unwrap() } else { c } as u8;
            n += 1;
        }
        assert_eq!(&back[..n], note.as_bytes());
    }

    #[test]
    fn uptime_text() {
        assert_eq!(text(uptime(12345, 0, false)), "UP ms 12345 reset - dbg 0\r\n");
        assert_eq!(text(uptime(812, 1 << 29, true)), "UP ms 812 reset fwdgt dbg 1\r\n");
        text(uptime(u64::MAX, u32::MAX, true));
    }

    #[test]
    fn hang_text_and_refusal() {
        assert_eq!(text(hang_started()), "HANG no kick 25000 ms\r\n");
        assert_eq!(text(hang_survived()), "HANG SURVIVED\r\n");
        assert!(hang_refusal(false, false).is_none());
        assert_eq!(
            text(hang_refusal(true, false).unwrap()),
            "ERR HANG debugger attached (C_DEBUGEN)\r\n"
        );
        assert_eq!(
            text(hang_refusal(false, true).unwrap()),
            "ERR HANG debugger used since power-on (FWDGT_HOLD)\r\n"
        );
        // attached wins: the stronger state is named
        assert_eq!(
            text(hang_refusal(true, true).unwrap()),
            "ERR HANG debugger attached (C_DEBUGEN)\r\n"
        );
    }

    #[test]
    fn battery_text() {
        let r = Battery {
            mv: 3900,
            raw: 2100,
            vref: 1500,
            vref_min: 1490,
            vref_max: 1510,
            vdda_mv: 3300,
            external_power: true,
        };
        assert_eq!(text(battery(Ok(r))), "%BAT 1 f3c 834 5dc 5d2 5e6 ce4 1\r\n");
        assert_eq!(text(battery(Err("Up"))), "%BAT 0 2 Up\r\n");
        let w = Battery {
            mv: u32::MAX,
            raw: u32::MAX,
            vref: u32::MAX,
            vref_min: u32::MAX,
            vref_max: u32::MAX,
            vdda_mv: u32::MAX,
            external_power: true,
        };
        text(battery(Ok(w)));
    }

    #[test]
    fn gen_query_text() {
        use fpgamap::gen::{Arb, Gen, Load, Shape};
        let g =
            |shape, f_uhz, ampl_mv, offset_mv, load| Gen { shape, f_uhz, ampl_mv, offset_mv, load };
        assert_eq!(
            text(gen_query(&g(Shape::Sine, 1_000_000_000, 1000, 0, Load::HighZ), false)),
            "%GEN 0 0 0 3b9aca00 0 3e8 0 0 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(
                &g(
                    Shape::Pulse { duty: 500, rise_ns: 0, fall_ns: 0 },
                    1_500_000,
                    20_000,
                    -250,
                    Load::Ohm(50)
                ),
                true
            )),
            "%GEN 3 0 1 16e360 0 4e20 -fa 32 1f4 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(
                &g(Shape::Arb(Arb::ALL[9]), 30_000_000_000_000, 1, 20_000, Load::Ohm(10_000)),
                true
            )),
            "%GEN 4 9 1 -14a82000 1b48 1 4e20 2710 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(&g(Shape::File(8), 5_000_000, 100, 0, Load::Ohm(50)), false)),
            "%GEN 5 8 0 4c4b40 0 64 0 32 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(
                &g(Shape::Square { duty: 500 }, 5_000_000, 100, 0, Load::Ohm(50)),
                true
            )),
            "%GEN 1 0 1 4c4b40 0 64 0 32 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(
                &g(Shape::Ramp { symmetry: 500 }, 5_000_000, 100, 0, Load::Ohm(50)),
                true
            )),
            "%GEN 2 0 1 4c4b40 0 64 0 32 1f4 0 0\r\n"
        );
        // fractional Hz exact (6 decimals, trailing zeros left out), the pulse parameters, the ramp symmetry
        assert_eq!(
            text(gen_query(
                &g(Shape::Ramp { symmetry: 250 }, 1_000_001, 100, 0, Load::HighZ),
                true
            )),
            "%GEN 2 0 1 f4241 0 64 0 0 fa 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(&g(Shape::Sine, 12_340_000, 100, 0, Load::HighZ), true)),
            "%GEN 0 0 1 bc4b20 0 64 0 0 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(&g(Shape::Sine, 30_000_000_000_001, 100, 0, Load::HighZ), true)),
            "%GEN 0 0 1 -14a81fff 1b48 64 0 0 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(
                &g(
                    Shape::Pulse { duty: 300, rise_ns: 40, fall_ns: 100 },
                    1_000_000,
                    20,
                    0,
                    Load::HighZ
                ),
                false
            )),
            "%GEN 3 0 0 f4240 0 14 0 0 12c 28 64\r\n"
        );
        // BITS<p> (decode test pattern p; Types UART / LIN / CAN = BITS0 / BITS1 / BITS3) reads back as BITS<p>
        assert_eq!(
            text(gen_query(&g(Shape::Bits(2), 1_000_000, 20, 0, Load::HighZ), true)),
            "%GEN 6 2 1 f4240 0 14 0 0 0 0 0\r\n"
        );
        assert_eq!(
            text(gen_query(&g(Shape::Bits(0), 9_600_000_000, 3300, 0, Load::HighZ), true)),
            "%GEN 6 0 1 3c346000 2 ce4 0 0 0 0 0\r\n"
        );
        // worst case fits one line (LINE_CAP, no cut tail)
        let w = g(
            Shape::Pulse { duty: 1000, rise_ns: u32::MAX, fall_ns: u32::MAX },
            30_000_000_999_999,
            u32::MAX,
            i32::MIN,
            Load::Ohm(u16::MAX),
        );
        assert!(!text(gen_query(&w, true)).contains('~'));
    }

    #[test]
    fn gen_mod_text_and_worst_case() {
        use fpgamap::gen_settings::{GenMod, ModMode};
        let mut m = GenMod::new();
        assert_eq!(text(gen_mod(&m)), "%GENMOD 0\r\n");
        m.set_mode(ModMode::Sweep);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 1 2710 3e8 0\r\n");
        m.set_log(true);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 1 2710 3e8 1\r\n");
        m.set_mode(ModMode::Am);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 2 1f4 a\r\n");
        m.set_mode(ModMode::Fm);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 3 2710 a\r\n");
        m.set_mode(ModMode::Burst);
        m.set_count(5, 1_000_000_000);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 4 5 f4240 0\r\n");
        m.set_manual(true);
        assert_eq!(text(gen_mod(&m)), "%GENMOD 4 5 f4240 1\r\n");
        // worst case: the widest values the clamping setters let into the fields
        let mut w = GenMod::new();
        w.set_depth(u32::MAX);
        w.set_count(u32::MAX, u64::MAX);
        w.set_f2_hz(u32::MAX);
        w.set_rate_dhz(u32::MAX);
        w.set_sweep_time_ms(u32::MAX);
        w.set_burst_period_us(u32::MAX, 0);
        // four words of any value: the mode and at most three fields, whatever the setters allow
        // (a word is signed hex: 0x8000_0000 is the longest)
        let room = text(raw::rec("GENMOD", |r| r.ws(&[1 << 31; 4]))).len();
        assert_eq!(room, "%GENMOD".len() + 4 * " -80000000".len() + "\r\n".len());
        assert!(room < crate::LINE_CAP);
        for mode in [ModMode::Off, ModMode::Sweep, ModMode::Am, ModMode::Fm, ModMode::Burst] {
            w.set_mode(mode);
            let t = text(gen_mod(&w));
            assert!(t.len() <= room && t.ends_with("\r\n") && !t.contains('~'), "{t}");
        }
    }

    #[test]
    fn dmm_text_and_worst_case() {
        let d = DmmLink {
            open: true,
            power: false,
            link: "Up",
            busy: true,
            bytes: 10,
            frames: 2,
            start_answers: 1,
            ms: 5000,
            rx_prio: 3,
            rx_overrun: false,
            tx_bytes: 3,
        };
        assert_eq!(
            text(dmm(&d, &[(4990, &[0x55, 0x0a]), (4000, &[])])),
            "%DMM 1 0 Up 1 a 2 1 1388 3 0 3 137e 2 55 a fa0 0\r\n"
        );
        const PAYLOAD_MAX: usize = 12; // dmm::PAYLOAD_MAX
        let big = [0xffu8; PAYLOAD_MAX];
        let w = DmmLink {
            open: true,
            power: true,
            link: "Up",
            busy: true,
            bytes: u32::MAX,
            frames: u32::MAX,
            start_answers: u32::MAX,
            ms: u32::MAX,
            rx_prio: 3,
            rx_overrun: true,
            tx_bytes: u8::MAX,
        };
        // rx_prio = the 2-bit DMA PRIO field (max 3); 4 kept raw frames (dmm_link::RAW_KEEP) of up to dmm::PAYLOAD_MAX bytes
        let frames = [(u32::MAX, &big[..PAYLOAD_MAX]); 4];
        let t = text(dmm(&w, &frames)); // worst case: `last` dropped, the reply still whole
        assert_eq!(
            t,
            "%DMM 1 1 Up 1 -1 -1 -1 -1 3 1 ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff\r\n"
        ); // the host text keeps no ` last` here (the host decoder's selftest: the whole reply is 5 lines)
        // real frames (9 bytes, minutes of uptime): `last` on the first line and all four F lines
        let good = [0x31u8, 0, 0x12, 0x0c, 1, 0x20, 0, 0xaa, 0x55];
        let d2 = DmmLink {
            open: true,
            power: true,
            link: "Up",
            busy: false,
            bytes: 123456,
            frames: 4000,
            start_answers: 0,
            ms: 600000,
            rx_prio: 3,
            rx_overrun: false,
            tx_bytes: 200,
        };
        let t = text(dmm(&d2, &[(599900, &good[..]); 4]));
        assert_eq!(
            t,
            "%DMM 1 1 Up 0 1e240 fa0 0 927c0 3 0 c8 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55\r\n"
        );
    }
}
