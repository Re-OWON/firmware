//! The console grammar interpreter: `parse_line` walks the one keyword table (parse/table.rs, first match
//! wins), reads a numeric argument of a DEC row itself and hands the command code to `build`, one arm per code.
//! The command forms and replies are documented on the `Action` variants in lib.rs.

use super::args::*;
use super::*;

mod table;
#[cfg(test)]
pub(crate) use table::grammar_rows;
use table::*;

/// The word after the arguments of `SCAL HALF?` that asks for the sweep.
#[cfg(feature = "debug-deep")]
const SWEEP_WORD: &[u8] = b"SWEEP";

/// What `build` made of a matched row.
enum Step {
    /// `out` holds the action.
    Done,
    /// The row's error reply.
    Refuse,
    /// Not this row after all: the next rows are tried.
    Next,
}

/// One complete console line (not empty) -> its action: the first table row that takes the line, else `ERR unknown command`.
#[inline(never)]
pub(crate) fn parse_line(line: &[u8], stat: &dyn Fn(&mut Line)) -> Action {
    let g: &[u8] = &GRAMMAR;
    let mut at = 0;
    while at < g.len() {
        let (kind, code, klen) = (g[at], g[at + 1], usize::from(g[at + 2]));
        let key = &g[at + 3..at + 3 + klen];
        at += 3 + klen;
        let mut err: &[u8] = &[];
        let mut range = (0, 0);
        if kind != EXACT {
            let elen = usize::from(g[at]);
            err = &g[at + 1..at + 1 + elen];
            at += 1 + elen;
            if kind == DEC {
                range = (
                    u32::from_le_bytes([g[at], g[at + 1], 0, 0]),
                    u32::from_le_bytes([g[at + 2], g[at + 3], g[at + 4], 0]),
                );
                at += 5;
            }
        }
        if !(if kind == EXACT { line == key } else { line.starts_with(key) }) {
            continue;
        }
        let arg = &line[klen..];
        let mut n = 0;
        if kind == ERR {
            return reply_lit(err);
        }
        if kind == DEC {
            match dec(arg) {
                Some(v) if v >= range.0 && v <= range.1 => n = v,
                _ => return reply_lit(err),
            }
        }
        let mut out = Action::None;
        match build(code, arg, n, stat, &mut out) {
            Step::Done => return out,
            Step::Refuse => return reply_lit(err),
            Step::Next => {}
        }
    }
    err_unknown_command()
}

/// The action of grammar row `code`: `arg` = the line after the key (empty for an EXACT row), `n` = the number of a
/// DEC row (in the row's range).
#[inline(never)]
#[cfg_attr(not(feature = "debug-cmds"), allow(unused_variables))] // `n`: the rescue set has no DEC row
fn build(code: u8, arg: &[u8], n: u32, stat: &dyn Fn(&mut Line), out: &mut Action) -> Step {
    *out = match code {
        ID => Action::reply_with(|l| {
            let _ = l
                .put(lit!(b"ID Re:OWON HDS307S "))
                .and_then(|()| l.write_str(VERSION))
                .and_then(|()| l.put(lit!(b"\r\n")));
        }),
        STAT => Action::reply_with(|l| stat(l)),
        FLAG => Action::Device(DeviceCmd::Flag),
        BAT => Action::Device(DeviceCmd::Battery),
        UP => Action::Device(DeviceCmd::Uptime),
        CRASH => Action::Device(DeviceCmd::Crash),
        ARM => Action::Device(DeviceCmd::Arm(true)),
        DISARM => Action::Device(DeviceCmd::Arm(false)),
        REBOOT => Action::Device(DeviceCmd::Reboot),
        FPGA => Action::Probe(ProbeCmd::FpgaRead),
        S1ID => Action::Flash(FlashCmd::Spi1Id),
        RELOAD_A => Action::Flash(FlashCmd::Reload(false)),
        RELOAD_B => Action::Flash(FlashCmd::Reload(true)),
        S1CRC => match two_hex(arg) {
            Some((a, len)) => Action::Flash(FlashCmd::Spi1Crc(a, len)),
            None => return Step::Refuse,
        },
        S1E => match hex(arg) {
            Some(a) => Action::Flash(FlashCmd::Spi1Erase(a)),
            None => return Step::Refuse,
        },
        S1W => {
            let Some(i) = arg.iter().position(|&b| b == b' ') else { return Step::Refuse };
            let data = &arg[i + 1..];
            match hex(&arg[..i]) {
                Some(a)
                    if !data.is_empty()
                        && data.len() % 2 == 0
                        && data.len() <= 2 * S1W_MAX
                        && data.iter().all(u8::is_ascii_hexdigit) =>
                {
                    Action::Flash(FlashCmd::Spi1Write(a))
                }
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-deep")]
        BAT_FORCE_OFF => Action::Device(DeviceCmd::BatteryForce(None)),
        #[cfg(feature = "debug-cmds")]
        BAT_FORCE => Action::Device(DeviceCmd::BatteryForce(Some(n))),
        #[cfg(feature = "debug-cmds")]
        HANG => Action::Device(DeviceCmd::Hang),
        #[cfg(feature = "debug-cmds")]
        DMM => Action::Device(DeviceCmd::DmmRead),
        #[cfg(feature = "debug-cmds")]
        DMMUI => Action::Device(DeviceCmd::DmmUi),
        #[cfg(feature = "debug-cmds")]
        DMMPWR => Action::Device(DeviceCmd::DmmPwr(n == 1)),
        #[cfg(feature = "debug-cmds")]
        GENZ => match signed(arg, 4096) {
            Some(v) => Action::Device(DeviceCmd::GenTrim(v as i16)),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        GEN_OFF => Action::Device(DeviceCmd::Gen(None)),
        #[cfg(feature = "debug-cmds")]
        GEN_Q => Action::Device(DeviceCmd::GenQuery),
        #[cfg(feature = "debug-cmds")]
        GEN_MOD_Q => Action::Device(DeviceCmd::GenMod(None)),
        #[cfg(feature = "debug-cmds")]
        GEN_MOD => match arg {
            [] | [b' ', ..] => match gen_mod_cmd(arg.get(1..).unwrap_or(&[])) {
                Some(m) => Action::Device(DeviceCmd::GenMod(Some(m))),
                None => return Step::Refuse,
            },
            _ => return Step::Next,
        },
        #[cfg(feature = "debug-cmds")]
        GEN => match gen_args(arg) {
            Some(g) => Action::Device(DeviceCmd::Gen(Some(g))),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-deep")]
        DMA => Action::Probe(ProbeCmd::DmaRead),
        #[cfg(feature = "debug-cmds")]
        REG_Q => Action::Probe(ProbeCmd::RegRead(n as u8)),
        #[cfg(feature = "debug-cmds")]
        REG => {
            let mut w = Words::strict(arg);
            match (w.next().and_then(dec), w.tail().and_then(dec)) {
                (Some(r), Some(v)) if r < 256 && v < 65536 => {
                    Action::Probe(ProbeCmd::RegWrite(r as u8, v as u16))
                }
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        LOOP_STAT => Action::Loop(LoopCmd::LoopStat),
        #[cfg(feature = "debug-deep")]
        LOOP_BINS => Action::Loop(LoopCmd::LoopBins),
        #[cfg(feature = "debug-cmds")]
        LOOP_STEPS => Action::Loop(LoopCmd::LoopSteps),
        #[cfg(feature = "debug-cmds")]
        LOOP_NS => Action::Loop(LoopCmd::LoopNs),
        #[cfg(feature = "debug-deep")]
        LOOP_SUMS => Action::Loop(LoopCmd::LoopSums),
        #[cfg(feature = "debug-deep")]
        LOOP_STAGES => Action::Loop(LoopCmd::LoopStages),
        #[cfg(feature = "debug-cmds")]
        LOOP_SWEEP => Action::Loop(LoopCmd::LoopSweep),
        #[cfg(feature = "debug-deep")]
        LOOP_EV => Action::Loop(LoopCmd::LoopEv),
        #[cfg(feature = "debug-deep")]
        LOOP_READY => Action::Loop(LoopCmd::LoopReady),
        #[cfg(feature = "debug-cmds")]
        LOOP_CLEAR => Action::Loop(LoopCmd::LoopClear),
        #[cfg(feature = "debug-cmds")]
        XE => Action::Screen(ScreenCmd::PushFault),
        #[cfg(feature = "debug-cmds")]
        SCREEN => Action::Screen(ScreenCmd::Screen(n as usize)),
        #[cfg(feature = "debug-cmds")]
        NOTE => Action::Screen(ScreenCmd::NoteQuery),
        #[cfg(feature = "debug-cmds")]
        FOCUS => Action::Screen(ScreenCmd::FocusQuery),
        #[cfg(feature = "debug-cmds")]
        GENUI => Action::Screen(ScreenCmd::GenUiQuery),
        #[cfg(feature = "debug-cmds")]
        REF => Action::Screen(ScreenCmd::RefQuery),
        #[cfg(feature = "debug-cmds")]
        CALIB => Action::Screen(ScreenCmd::CalibQuery),
        #[cfg(feature = "debug-cmds")]
        SHOT => Action::Screen(ScreenCmd::Shot(0)),
        #[cfg(feature = "debug-cmds")]
        FRAME => Action::Screen(ScreenCmd::Frame),
        #[cfg(feature = "debug-cmds")]
        SCREENSHOT => Action::Screen(ScreenCmd::Screenshot(ShotTarget::Usb)),
        #[cfg(feature = "debug-cmds")]
        PIX => Action::Screen(ScreenCmd::Pixels(n)),
        #[cfg(feature = "debug-cmds")]
        XW => match bus_write_test(arg) {
            Some(t) => Action::Screen(ScreenCmd::BusWriteTest(t)),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        SCPI => Action::Scpi(ScpiCmd::Line),
        #[cfg(feature = "debug-cmds")]
        KEY => {
            // `KEY <name> HOLD <ms>`: key name and 1..=10000 ms, else an error reply
            let (name, hold) = match hold_split(arg) {
                Some((name, ms)) => (name, Some(ms)),
                None => (arg, None),
            };
            match (scope_core::key::Key::from_name(name), hold.map(dec)) {
                (None, _) => reply_lit(lit!(b"ERR key name")),
                (Some(k), None) => Action::Keys(KeyCmd::Key(k)),
                (Some(k), Some(Some(ms @ 1..=10000))) => Action::Keys(KeyCmd::KeyHold(k, ms)),
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        ACQ => Action::Keys(KeyCmd::Acquire(None)),
        #[cfg(feature = "debug-cmds")]
        ACQ_N => Action::Keys(KeyCmd::Acquire(Some(n as u8))),
        #[cfg(feature = "debug-cmds")]
        MEAS => match channel(arg) {
            Some(c) => Action::Keys(KeyCmd::Measure(c)),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        FFT_Q => Action::Keys(KeyCmd::FftQuery),
        #[cfg(feature = "debug-cmds")]
        FFT_0 => Action::Keys(KeyCmd::Fft(false)),
        #[cfg(feature = "debug-cmds")]
        FFT_1 => Action::Keys(KeyCmd::Fft(true)),
        #[cfg(feature = "debug-cmds")]
        FFT_VIEW => match fft_view(arg) {
            Some(v) => Action::Keys(KeyCmd::FftView(v)),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        SETUP => Action::Keys(KeyCmd::SetupQuery),
        #[cfg(feature = "debug-cmds")]
        SETUP2 => Action::Keys(KeyCmd::Setup2Query),
        #[cfg(feature = "debug-cmds")]
        SETUP3 => Action::Keys(KeyCmd::Setup3Query),
        #[cfg(feature = "debug-cmds")]
        SLOT => Action::Keys(KeyCmd::SlotQuery),
        #[cfg(feature = "debug-cmds")]
        SLOT_CLR => Action::Keys(KeyCmd::SlotClear(n as u8 - 1)),
        #[cfg(feature = "debug-cmds")]
        SCAL_Q => Action::Selfcal(SelfcalCmd::SelfCalQuery(None)),
        #[cfg(feature = "debug-cmds")]
        SCAL_Q_CELL => {
            let mut w = Words::strict(arg);
            match (w.next().and_then(channel), w.tail().and_then(selfcal_cell)) {
                (Some(c), Some(end)) => Action::Selfcal(SelfcalCmd::SelfCalQuery(Some((c, end)))),
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        SCAL_SET => match selfcal_set(arg) {
            Some(a) => a,
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        SCAL_GAIN => Action::Selfcal(SelfcalCmd::HalfGain { ch: n as u8 - 1 }),
        #[cfg(feature = "debug-cmds")]
        SCAL_TRIM => Action::Selfcal(SelfcalCmd::HalfTrim { ch: n as u8 - 1 }),
        #[cfg(feature = "debug-deep")]
        SCAL_HALF => {
            let mut w = Words::strict(arg);
            match (
                w.next().and_then(channel),
                w.num(u32::from(scope_core::fe::RANGE_MIN), u32::from(scope_core::fe::RANGE_MAX)),
            ) {
                (Some(ch), Some(range)) => match w.next() {
                    None => Action::Selfcal(SelfcalCmd::HalfProbe { ch, range: range as u8 }),
                    Some(t) if t.eq_ignore_ascii_case(SWEEP_WORD) && w.end() => {
                        Action::Selfcal(SelfcalCmd::HalfSweep { ch, range: range as u8 })
                    }
                    _ => return Step::Refuse,
                },
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        FE => Action::Selfcal(SelfcalCmd::FeQuery),
        #[cfg(feature = "debug-cmds")]
        PHASE_Q => Action::Selfcal(SelfcalCmd::PhaseQuery),
        #[cfg(feature = "debug-cmds")]
        PHASE_SCAN => Action::Selfcal(SelfcalCmd::PhaseScan),
        #[cfg(feature = "debug-cmds")]
        PHASE => Action::Selfcal(SelfcalCmd::PhaseSet(n as u8)),
        #[cfg(feature = "debug-cmds")]
        SHADOW => Action::Shadow(ShadowCmd::ShadowStart(None)),
        #[cfg(feature = "debug-cmds")]
        SHADOW_DEPTH if n % 8192 == 0 => Action::Shadow(ShadowCmd::ShadowDepth(n as u16)),
        #[cfg(feature = "debug-cmds")]
        SHADOW_DEPTH => return Step::Refuse,
        #[cfg(feature = "debug-cmds")]
        SHADOW_LOOP_0 => Action::Shadow(ShadowCmd::ShadowLoop(ShadowLoop::Off)),
        #[cfg(feature = "debug-cmds")]
        SHADOW_LOOP_1 => Action::Shadow(ShadowCmd::ShadowLoop(ShadowLoop::On(None))),
        #[cfg(feature = "debug-deep")]
        SHADOW_LOOP_END => Action::Shadow(ShadowCmd::ShadowLoopEnd),
        #[cfg(feature = "debug-cmds")]
        SHADOW_LOOP_Q => Action::Shadow(ShadowCmd::ShadowLoopQuery),
        #[cfg(feature = "debug-cmds")]
        DECODE => Action::Shadow(ShadowCmd::DecodeQuery),
        #[cfg(feature = "debug-cmds")]
        MASK => Action::Shadow(ShadowCmd::MaskQuery),
        #[cfg(feature = "debug-deep")]
        ETS => Action::Shadow(ShadowCmd::EtsQuery),
        #[cfg(feature = "debug-deep")]
        SHADOW_LOOP_FFT => match shadow_fft(arg) {
            Some(f) if !f.raw => Action::Shadow(ShadowCmd::ShadowLoop(ShadowLoop::On(Some(f)))),
            _ => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        SHADOW_FFT => match shadow_fft(arg) {
            Some(f) => Action::Shadow(ShadowCmd::ShadowStart(Some(f))),
            None => return Step::Refuse,
        },
        #[cfg(feature = "debug-cmds")]
        SHADOW_Q => Action::Shadow(ShadowCmd::ShadowQuery),
        #[cfg(feature = "debug-cmds")]
        SHADOWM => {
            let mut w = Words::strict(arg);
            match (w.next().and_then(channel), w.next(), w.next(), w.next()) {
                (Some(c), None, ..) => Action::Shadow(ShadowCmd::ShadowMeas(c)),
                (Some(c), Some(st), Some([p @ (b'0' | b'1')]), None) if st == lit!(b"stats") => {
                    Action::Shadow(ShadowCmd::ShadowMeasStats(c, p - b'0'))
                }
                _ => return Step::Next,
            }
        }
        #[cfg(feature = "debug-cmds")]
        RDUMP => {
            let mut it = Words::loose(arg);
            let lane = it.next().and_then(channel);
            let what = match (it.next(), it.next().map(dec)) {
                (Some(h), None) if h == lit!(b"H") => Some(Dump::Header),
                (Some(w), None) if w == lit!(b"W") => Some(Dump::Written),
                (Some(r), Some(Some(p @ 0..=DUMP_PAGES_MAX))) if r == lit!(b"R") => {
                    Some(Dump::Record(p as u16))
                }
                (Some(d), Some(Some(p @ 0..=DUMP_PAGES_MAX))) if d == lit!(b"D") => {
                    Some(Dump::Display(p as u16))
                }
                _ => None,
            };
            match (lane, what, it.end()) {
                (Some(lane), Some(what), true) => {
                    Action::Record(RecordCmd::RecordDump { lane, what })
                }
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        RTAKE => {
            let mut it = Words::loose(arg);
            let lanes = match it.next() {
                Some(l) if l == lit!(b"1") => Some([true, false]),
                Some(l) if l == lit!(b"2") => Some([false, true]),
                Some(l) if l == lit!(b"12") => Some([true, true]),
                _ => None,
            };
            let reps = it.next().and_then(dec);
            match (lanes, reps, it.end()) {
                (Some(lanes), Some(r @ 1..=4), true) => {
                    Action::Record(RecordCmd::RecordTakes { lanes, reps: r as u8 })
                }
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        SREAD => {
            let mut it = Words::loose(arg);
            let sector = it.next().and_then(dec);
            let page = it.next().and_then(dec);
            match (sector, page, it.end()) {
                (Some(s), Some(p), true) if s < SREAD_SECTORS && p < SREAD_PAGES => {
                    Action::Flash(FlashCmd::SectorRead { sector: s as u16, page: p as u8 })
                }
                _ => return Step::Refuse,
            }
        }
        #[cfg(feature = "debug-cmds")]
        SHADOWF => Action::Pages(PageCmd::ShadowFft(None)),
        #[cfg(feature = "debug-cmds")]
        SHADOWF_N => Action::Pages(PageCmd::ShadowFft(Some(n as u8))),
        #[cfg(feature = "debug-cmds")]
        SHADOWS => Action::Pages(PageCmd::ShadowSpans(n as u8)),
        #[cfg(feature = "debug-cmds")]
        SHADOWR => Action::Pages(PageCmd::ShadowRaw(n as u8)),
        #[cfg(feature = "debug-cmds")]
        SHADOWC => Action::Pages(PageCmd::ShadowSeen(n as u8)),
        #[cfg(feature = "debug-deep")]
        KEYS => Action::Device(DeviceCmd::Keys),
        #[cfg(feature = "debug-deep")]
        GEN_TRIG => Action::Device(DeviceCmd::GenTrig),
        #[cfg(feature = "debug-deep")]
        BL => Action::Device(DeviceCmd::Backlight(n as u16)),
        #[cfg(feature = "debug-cmds")]
        SLEEPTEST => Action::Device(DeviceCmd::SleepTest(n as u16)),
        #[cfg(feature = "debug-cmds")]
        DSET if n == 0 || n >= 6 => Action::Probe(ProbeCmd::WriteDset(n as u8)),
        #[cfg(feature = "debug-cmds")]
        DSET => return Step::Refuse,
        #[cfg(feature = "debug-cmds")]
        XR => Action::Probe(ProbeCmd::BusReadTest(n)),
        #[cfg(feature = "debug-deep")]
        LOOP_BANDS => Action::Loop(LoopCmd::LoopBands),
        #[cfg(feature = "debug-cmds")]
        SCREENSHOT_FLASH => Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash)),
        #[cfg(feature = "debug-deep")]
        SHOT_PACE => Action::Screen(ScreenCmd::Shot(n)),
        #[cfg(feature = "debug-deep")]
        SCAL_CLEAR => Action::Selfcal(SelfcalCmd::SelfCalClear),
        #[cfg(feature = "debug-cmds")]
        PHASE_LOG => Action::Selfcal(SelfcalCmd::PhaseLog(n as u8)),
        #[cfg(feature = "debug-deep")]
        SHADOW_DEFER => match arg {
            [b' ', d @ b'0'..=b'2'] => Action::Shadow(ShadowCmd::ShadowDefer(d - b'0')),
            _ => return Step::Refuse,
        },
        #[cfg(feature = "debug-deep")]
        SHADOW_SPREAD => Action::Shadow(ShadowCmd::ShadowSpread(n)),
        #[cfg(feature = "debug-deep")]
        SHADOW_CHAIN => Action::Shadow(ShadowCmd::ShadowChain(None)),
        #[cfg(feature = "debug-deep")]
        SHADOW_CHAIN_N => Action::Shadow(ShadowCmd::ShadowChain(Some(n == 1))),
        _ => return Step::Next,
    };
    Step::Done
}

/// `KEY <name> HOLD <ms>` -> (name, ms text); `rest` = the line after `KEY `.
pub(crate) fn hold_split(rest: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = rest.windows(6).position(|w| {
        w[0] == b' ' && w[1..5].eq_ignore_ascii_case(lit!(b"HOLD")) && w[5] == b' '
    })?;
    Some((&rest[..at], &rest[at + 6..]))
}

/// `ERR line too long` (the line overflowed the buffer); here so its literal is a `parse` named static (cold).
pub(crate) fn err_line_too_long() -> Action {
    reply_lit(lit!(b"ERR line too long"))
}

/// `ERR unknown command` (no grammar row took the line).
pub(crate) fn err_unknown_command() -> Action {
    reply_lit(lit!(b"ERR unknown command"))
}

/// `reply` for a `lit!` byte literal: the same reply line (the text, then "\r\n"; a cut line ends with CUT_TAIL).
pub fn reply_lit(text: &[u8]) -> Action {
    Action::reply_with(|out| {
        let _ = out.put(text).and_then(|()| out.put(lit!(b"\r\n")));
    })
}
