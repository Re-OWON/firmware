//! Device replies: the reply texts of the `DeviceCmd` commands. The list of commands is the enum
//! `DeviceCmd` (`command.rs`), one list per domain; nothing is repeated here.
use super::line;
use super::raw::{self, words};
use crate::{Line, ReplyText};
use core::fmt::Write;
use scope_core::text::{Signed, write_dec};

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
    /// PC blocks the SYSTEM/TABLE.BIN guard refused (`usb_disk::Disk::table_refused`).
    pub table_refused: u32,
    /// The guard stopped every PC write until the next attach of the drive.
    pub pc_writes_stopped: bool,
    /// The stale-mount rule (`usb_disk::Disk::mount`): its flag, PC WRITEs refused while stale.
    pub stale: bool,
    pub stale_refused: u32,
    /// Frames of the display setup sent after the last image load.
    pub display_frames: u32,
    /// `scope_core::display_id::DisplayKind::name`.
    pub display: &'static str,
    /// State of SYSTEM/TABLE.BIN at the start or after a restore (`settings::table::State::name`).
    pub table: &'static str,
}

/// `STAT written <n> skipped <n> errors <n> spi <hex6|err-id-hex6|err-init> set <opened>`
/// `seq <n> w <n> e <n> table_refused <n> pc_writes_stopped <0|1> stale <0|1> refused <n>`
/// `display_frames <n> table=<equal|differs|missing|no_volume>`
/// `display=<type 1|type 2|U|Z|unknown>`, filled into `out` (no line end is appended).
pub fn stat(out: &mut Line, s: &Stat) {
    let _ = write!(out, "STAT written {} skipped {} errors {}", s.written, s.skipped, s.errors);
    let _ = match s.spi {
        SpiState::Id(id) => write!(out, " spi {id:06x}"),
        SpiState::WrongId(id) => write!(out, " spi err-id-{id:06x}"),
        SpiState::InitFailed => out.put(lit!(b" spi err-init")),
    };
    let _ = write!(
        out,
        " set {} seq {} w {} e {} table_refused {} pc_writes_stopped {} stale {} refused {} \
         display_frames {}",
        s.set,
        s.seq,
        s.saves,
        s.save_errors,
        s.table_refused,
        u32::from(s.pc_writes_stopped),
        u32::from(s.stale),
        s.stale_refused,
        s.display_frames
    );
    // the next lines use no `write!` and no loop: both would add to the fast flash
    let _ = out.write_str(" table=");
    let _ = out.write_str(s.table);
    let _ = out.write_str(" display=");
    let _ = out.write_str(s.display);
    let _ = out.write_str("\r\n");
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
    pub ms: u32,
    pub rx_prio: u8,
    pub rx_overrun: bool,
    /// Bytes written to the chip (plan Key / Tx steps, wrapping; does a key reach the UART). u8 so
    /// the worst-case reply stays within LINE_CAP (a key check reads the step, not the total).
    pub tx_bytes: u8,
}

/// `DMM?`: the link line (ends with ` last` + the newest frame's bytes when the whole reply still
/// fits `LINE_CAP`; the absolute worst case, four 12-byte frames with 10-digit times, does not),
/// then one `F<k> <ms>: <hex bytes>` line per kept raw frame (newest first). Sent as the record
/// `%DMM <open> <power> <link> <busy> <bytes> <frames> <ms> <rxprio> <rxovr> <tx>` then per kept
/// raw frame `<ms> <byte count> <byte>...` (the host decoder prints the lines above, the `last`
/// tail only when the whole reply fits `LINE_CAP`).
pub fn dmm<'a>(d: &'a DmmLink, raw: &'a [(u32, &'a [u8])]) -> impl ReplyText + 'a {
    raw::rec("DMM", move |r| {
        r.ws(&words![d.open, d.power]);
        r.tok(d.link);
        r.ws(&words![d.busy, d.bytes, d.frames, d.ms, d.rx_prio, d.rx_overrun, d.tx_bytes,]);
        for (ms, bytes) in raw {
            r.ws(&[*ms, bytes.len() as u32]);
            for &b in *bytes {
                r.w(b);
            }
        }
    })
}

/// `DMMUI hold <0|1> note "<text>"`: the DMM screen's hold flag and note line (dmm Session hold /
/// note; empty = no note). A `"` or `\` in the note is written as `\"` / `\\`, so the host parser
/// finds the closing quote; a control character as `?`.
pub fn dmm_ui(hold: bool, note: &str) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "DMMUI hold {} note \"", u32::from(hold));
        for c in note.chars() {
            if c == '"' || c == '\\' {
                let _ = out.write_char('\\');
            }
            // a control character would split the line: the rule of `raw::Rec::text`
            let _ = out.write_char(if c.is_ascii_control() { '?' } else { c });
        }
        let _ = out.write_char('"');
    })
}

/// `UP ms <n> reset <cause> dbg <0|1>` (cause: RCU_RSTSCK word, `resetcause::write_cause`; dbg 1 =
/// a debugger has been seen attached since power-on).
pub fn uptime(ms: u64, reset_flags: u32, debugger_seen: bool) -> impl ReplyText {
    line(move |out| {
        let _ = out.write_str("UP ms ");
        let _ = write_dec(out, ms, 0);
        let _ = out.write_str(" reset ");
        let _ = crate::resetcause::write_cause(out, reset_flags);
        let _ = write!(out, " dbg {}", u32::from(debugger_seen));
    })
}

/// `CRASH none`: no valid crash record.
pub fn crash_none() -> impl ReplyText {
    crate::reply_lit(lit!(b"CRASH none"))
}

/// `CRASH panic [<hex>..]`: the place of the panic, then the calls that led to it, innermost first,
/// as a scan of the stack finds them (`app::crash_record`); a 0 is no call.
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
            let _ = write!(out, "irq {} ", Signed(n));
        }
        let _ = write!(out, "pc {pc:#010x} lr {lr:#010x} cfsr {cfsr:#010x}");
    })
}

/// `HANG` refusal by the debugger state (`attached` = DHCSR C_DEBUGEN, `used` = DBGMCU_CR
/// FWDGT_HOLD); `None` = the hang may run. Asked at the command and again when the spin starts (fw
/// console_cmd/device.rs).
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

/// `GENZ <counts> ref <r>` (`reference` = the 0x56 band ref the trim is set against) or
/// `GENZ <counts> no master`; the record `%GENZ <counts> <has ref> <ref>`.
pub fn gen_trim(counts: i16, reference: Option<u16>) -> impl ReplyText {
    move |out: &mut Line| {
        raw::put_words(out, "GENZ", &words![counts, reference.is_some(), reference.unwrap_or(0),]);
    }
}

/// `BL <duty>` (the duty set).
pub fn backlight(duty: u16) -> impl ReplyText {
    line(move |out| {
        let _ = write!(out, "BL {}", u32::from(duty));
    })
}

/// `KEY word <hex3> code <n|?> presses <n> last <n>` as the record
/// `%KEYW <word> <has code> <code> <presses> <last>`.
pub fn keys(word: u16, code: Option<u8>, presses: u32, last_code: u8) -> impl ReplyText {
    move |out: &mut Line| {
        raw::put_words(
            out,
            "KEYW",
            &words![word, code.is_some(), code.unwrap_or(0), presses, last_code,],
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

/// `BAT mV <mV> raw <n> vref <n> (<min>..<max>) vdda <mV> ext <0|1>` or `BAT err <error>`: the
/// record `%BAT 1 <mV> <raw> <vref> <min> <max> <vdda> <ext>` or `%BAT 0 <error: text>`.
pub fn battery<'a>(r: Result<Battery, &'static str>) -> impl ReplyText + 'a {
    raw::rec("BAT", move |o| match r {
        Ok(r) => o.ws(&words![
            1,
            r.mv,
            r.raw,
            r.vref,
            r.vref_min,
            r.vref_max,
            r.vdda_mv,
            r.external_power,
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
            stale: false,
            stale_refused: 4,
            display_frames: 46,
            display: "type 1",
            table: "equal",
        };
        assert_eq!(run(&s(SpiState::Id(0xef4018))).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi ef4018 set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 stale 0 refused 4 display_frames 46 table=equal display=type 1\r\n");
        assert_eq!(run(&s(SpiState::WrongId(0x12))).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi err-id-000012 set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 stale 0 refused 4 display_frames 46 table=equal display=type 1\r\n");
        assert_eq!(run(&s(SpiState::InitFailed)).as_bytes(), b"STAT written 3 skipped 4 errors 0 spi err-init set Loaded seq 7 w 2 e 1 table_refused 5 pc_writes_stopped 1 stale 0 refused 4 display_frames 46 table=equal display=type 1\r\n");
        let m = u32::MAX;
        run(&Stat {
            written: m,
            skipped: m,
            errors: m,
            spi: SpiState::WrongId(m),
            set: "OtherVersion",
            seq: m,
            saves: m,
            save_errors: m,
            table_refused: m,
            pc_writes_stopped: true,
            stale: true,
            stale_refused: m,
            display_frames: m,
            display: "type 1",
            table: "no_volume",
        });
    }

    #[test]
    fn short_replies() {
        assert_eq!(text(gen_trim(-5, Some(1234))), "%GENZ -5 1 4d2\r\n");
        assert_eq!(text(gen_trim(i16::MAX, None)), "%GENZ 7fff 0 0\r\n");
        assert_eq!(text(backlight(1000)), "BL 1000\r\n");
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
        assert_eq!(text(dmm_ui(false, "a\r\nb\x7f")), "DMMUI hold 0 note \"a??b?\"\r\n");
        // a quote and a backslash in the note are escaped (the host parser unescapes)
        assert_eq!(text(dmm_ui(true, "a\"b\\c")), "DMMUI hold 1 note \"a\\\"b\\\\c\"\r\n");
        // round trip: the host parser's rule (a backslash takes the next char literally, an
        // unescaped quote ends the note)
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
    fn dmm_text_and_worst_case() {
        let d = DmmLink {
            open: true,
            power: false,
            link: "Up",
            busy: true,
            bytes: 10,
            frames: 2,
            ms: 5000,
            rx_prio: 3,
            rx_overrun: false,
            tx_bytes: 3,
        };
        assert_eq!(
            text(dmm(&d, &[(4990, &[0x55, 0x0a]), (4000, &[])])),
            "%DMM 1 0 Up 1 a 2 1388 3 0 3 137e 2 55 a fa0 0\r\n"
        );
        const PAYLOAD_MAX: usize = 12; // dmm::PAYLOAD_MAX
        let big = [0xffu8; PAYLOAD_MAX];
        let w = DmmLink {
            open: true,
            power: true,
            link: "Starting",
            busy: true,
            bytes: u32::MAX,
            frames: u32::MAX,
            ms: u32::MAX,
            rx_prio: 3,
            rx_overrun: true,
            tx_bytes: u8::MAX,
        };
        // rx_prio = the 2-bit DMA PRIO field (max 3); 4 kept raw frames (dmm_link::RAW_KEEP) of up
        // to dmm::PAYLOAD_MAX bytes
        let frames = [(u32::MAX, &big[..PAYLOAD_MAX]); 4];
        let t = text(dmm(&w, &frames)); // worst case: `last` dropped, the reply still whole
        // the host text keeps no ` last` here (the host decoder's selftest: the whole reply is 5
        // lines)
        assert_eq!(
            t,
            "%DMM 1 1 Starting 1 -1 -1 -1 3 1 ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff -1 c ff ff ff ff ff ff ff ff ff ff ff ff\r\n"
        );
        // real frames (9 bytes, minutes of uptime): `last` on the first line and all four F lines
        let good = [0x31u8, 0, 0x12, 0x0c, 1, 0x20, 0, 0xaa, 0x55];
        let d2 = DmmLink {
            open: true,
            power: true,
            link: "Up",
            busy: false,
            bytes: 123456,
            frames: 4000,
            ms: 600000,
            rx_prio: 3,
            rx_overrun: false,
            tx_bytes: 200,
        };
        let t = text(dmm(&d2, &[(599900, &good[..]); 4]));
        assert_eq!(
            t,
            "%DMM 1 1 Up 0 1e240 fa0 927c0 3 0 c8 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55 9275c 9 31 0 12 c 1 20 0 aa 55\r\n"
        );
    }
}
