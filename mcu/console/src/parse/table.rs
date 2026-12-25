//! The console grammar: one row per command form (name, key with its argument rule and error text,
//! action), tried in this order, the first match wins. `grammar!` makes of the rows the packed
//! static `GRAMMAR`, which `parse::parse_line` walks, and `action`, the match over the row numbers.
//! A row under `#[cfg]` is in the grammar of that build only (mcu/console/Cargo.toml features).
//! `GRAMMAR` is a named static of `console::parse`, so mcu/fw/memory.x places it in the cold block.
//!
//! Packed row: `kind (2 bits) and key length (6 bits), key`; a non-EXACT row adds `error length,
//! error text`; a NUMBER row adds the inclusive range `lo` (u16 LE), `hi` (24 bit LE).

use super::*;
use fpgamap::image::Target;

/// The line equals the key.
pub(super) const EXACT: u8 = 0;
/// The line starts with the key; the action reads the argument (the rest of the line).
pub(super) const REST: u8 = 1;
/// The line starts with the key; the rest is one decimal number in `lo..=hi`.
pub(super) const NUMBER: u8 = 2;
/// The line equals the key (empty argument) or goes on with a space and the argument.
pub(super) const WORDS: u8 = 3;

/// The kind sits above the key length in the first byte of a packed row.
pub(super) const KIND_SHIFT: u8 = 6;

/// The matching part of one grammar row before packing.
struct Row {
    kind: u8,
    key: &'static [u8],
    err: &'static [u8],
    lo: u32,
    hi: u32,
}

const fn exact(key: &'static [u8]) -> Row {
    Row { kind: EXACT, key, err: b"", lo: 0, hi: 0 }
}
const fn rest(key: &'static [u8], err: &'static [u8]) -> Row {
    Row { kind: REST, key, err, lo: 0, hi: 0 }
}
#[cfg(feature = "debug-cmds")]
const fn number(key: &'static [u8], lo: u32, hi: u32, err: &'static [u8]) -> Row {
    Row { kind: NUMBER, key, err, lo, hi }
}
/// A `number` row whose action takes `n as u8`.
#[cfg(feature = "debug-cmds")]
const fn number_u8(key: &'static [u8], lo: u32, hi: u32, err: &'static [u8]) -> Row {
    assert!(hi <= u8::MAX as u32, "the action would cut the number to 8 bits");
    number(key, lo, hi, err)
}
/// A `number` row whose action takes `n as u16`.
#[cfg(feature = "debug-cmds")]
const fn number_u16(key: &'static [u8], lo: u32, hi: u32, err: &'static [u8]) -> Row {
    assert!(hi <= u16::MAX as u32, "the action would cut the number to 16 bits");
    number(key, lo, hi, err)
}
/// A `number` row that counts from 1; its action takes the index `n as u8 - 1`.
#[cfg(feature = "debug-cmds")]
const fn ordinal(key: &'static [u8], hi: u32, err: &'static [u8]) -> Row {
    number_u8(key, 1, hi, err)
}
#[cfg(feature = "debug-cmds")]
const fn words(key: &'static [u8], err: &'static [u8]) -> Row {
    Row { kind: WORDS, key, err, lo: 0, hi: 0 }
}

/// Makes `ROWS` and `action` of the rows `NAME: <key and argument rule> => <action>`. An action
/// sees the two names of the first line; `?` or `return None` in it = the row's error reply.
macro_rules! grammar {
    ($arg:ident, $n:ident;
     $($(#[$cfg:meta])* $name:ident: $row:expr => $action:expr,)*) => {
        const ROWS: &[Row] = &[$($(#[$cfg])* $row,)*];

        #[expect(
            non_camel_case_types,
            clippy::upper_case_acronyms,
            reason = "the names are also the match constants of `action`"
        )]
        #[repr(u8)]
        enum RowNumber {
            $($(#[$cfg])* $name,)*
        }

        /// Puts the action of row `row` in `out`: `arg` = the line after the key, `n` = the number
        /// of a NUMBER row (in the row's range). None = the row's error reply.
        /// (`out` and not `Option<Action>`: each `?` would write the large result.)
        #[inline(never)]
        #[cfg_attr(
            not(feature = "debug-cmds"),
            expect(unused_variables, reason = "the rescue set has no NUMBER row")
        )]
        pub(super) fn action(
            row: u8,
            $arg: &[u8],
            $n: u32,
            out: &mut Action,
        ) -> Option<()> {
            $($(#[$cfg])* const $name: u8 = RowNumber::$name as u8;)*
            *out = match row {
                $($(#[$cfg])* $name => $action,)*
                _ => return None,
            };
            Some(())
        }
    };
}

grammar! {
    arg, n;
    // Device (rescue set)
    ID: exact(b"ID?") => Action::Reply(Reply::Id),
    FLAG: exact(b"FLAG?") => Action::Device(DeviceCmd::Flag),
    STAT: exact(b"STAT?") => Action::Device(DeviceCmd::Stat),
    BAT: exact(b"BAT?") => Action::Device(DeviceCmd::Battery),
    UP: exact(b"UP?") => Action::Device(DeviceCmd::Uptime),
    CRASH: exact(b"CRASH?") => Action::Device(DeviceCmd::Crash),
    ARM: exact(b"ARM") => Action::Device(DeviceCmd::Arm(true)),
    DISARM: exact(b"DISARM") => Action::Device(DeviceCmd::Arm(false)),
    REBOOT: exact(b"REBOOT") => Action::Device(DeviceCmd::Reboot),
    // Device (debug set)
    #[cfg(feature = "debug-cmds")]
    BAT_FORCE_OFF: exact(b"BAT FORCE OFF") => Action::Device(DeviceCmd::BatteryForce(None)),
    #[cfg(feature = "debug-cmds")]
    BAT_FORCE: number(b"BAT FORCE ", 1, 5000, b"ERR BAT FORCE <1..5000 mV>|OFF") =>
        Action::Device(DeviceCmd::BatteryForce(Some(n))),
    #[cfg(feature = "debug-cmds")]
    KEYS: exact(b"KEY?") => Action::Device(DeviceCmd::Keypad),
    #[cfg(feature = "debug-cmds")]
    HANG: exact(b"HANG") => Action::Device(DeviceCmd::Hang),
    #[cfg(feature = "debug-cmds")]
    DMM: exact(b"DMM?") => Action::Device(DeviceCmd::DmmRead),
    #[cfg(feature = "debug-cmds")]
    DMMUI: exact(b"DMMUI?") => Action::Device(DeviceCmd::DmmUi),
    #[cfg(feature = "debug-cmds")]
    DMMPWR: number(b"DMMPWR ", 0, 1, b"ERR DMMPWR <0|1>") =>
        Action::Device(DeviceCmd::DmmPwr(n == 1)),
    #[cfg(feature = "debug-cmds")]
    GENZ: rest(b"GENZ ", b"ERR GENZ <-4096..4096>") =>
        Action::Device(DeviceCmd::GenTrim(signed(arg, 4096)? as i16)),
    #[cfg(feature = "debug-cmds")]
    GEN_OFF: exact(b"GEN OFF") => Action::Device(DeviceCmd::Gen(None)),
    #[cfg(feature = "debug-cmds")]
    GEN_Q: exact(b"GEN?") => Action::Device(DeviceCmd::GenQuery),
    #[cfg(feature = "debug-cmds")]
    GEN_MOD_Q: exact(b"GEN MOD?") => Action::Device(DeviceCmd::GenMod(None)),
    #[cfg(feature = "debug-cmds")]
    GEN_TRIG: exact(b"GEN TRIG") => Action::Device(DeviceCmd::GenTrig),
    // `GEN MOD` alone or `GEN MOD <args>` (any other `GEN MOD..` goes on to `GEN `)
    #[cfg(feature = "debug-cmds")]
    GEN_MOD: words(
        b"GEN MOD",
        b"ERR GEN MOD? | GEN MOD OFF | GEN MOD SWEEP <stop Hz> <time ms> [LIN|LOG] | GEN MOD AM \
          <depth 0.1%> <rate 0.1Hz> | GEN MOD FM <dev Hz> <rate 0.1Hz> | GEN MOD BURST <cycles> \
          <period us|MANUAL> | GEN TRIG",
    ) => Action::Device(DeviceCmd::GenMod(Some(gen_mod_cmd(arg)?))),
    #[cfg(feature = "debug-cmds")]
    GEN: rest(
        b"GEN ",
        b"ERR GEN OFF | GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8> <Hz[.dddddd]> <mVpp> [<offset \
          mV> [<ohm>|HZ]] [SYM=<permille>] [DUTY=<permille> RISE=<ns> FALL=<ns>]",
    ) => Action::Device(DeviceCmd::Gen(Some(gen_args(arg)?))),
    #[cfg(feature = "debug-cmds")]
    BL: number_u16(b"BL ", 0, 1000, b"ERR duty 0..1000") =>
        Action::Device(DeviceCmd::Backlight(n as u16)),
    // The sleep-current test for an inline USB meter (app::sleeptest)
    #[cfg(feature = "debug-cmds")]
    SLEEPTEST: number_u16(b"SLEEPTEST ", 0, 600, b"ERR SLEEPTEST <delay s 0..600>") =>
        Action::Device(DeviceCmd::SleepTest(n as u16)),
    // Probe
    FPGA: exact(b"FPGA?") => Action::Probe(ProbeCmd::FpgaRead),
    #[cfg(feature = "debug-cmds")]
    DMA: exact(b"DMA?") => Action::Probe(ProbeCmd::DmaRead),
    #[cfg(feature = "debug-cmds")]
    REG_Q: number_u8(b"REG? ", 0, 255, b"ERR register 0..255") =>
        Action::Probe(ProbeCmd::RegRead(n as u8)),
    #[cfg(feature = "debug-cmds")]
    REG: rest(b"REG ", b"ERR REG <0..255> <0..65535>") => Action::Probe(reg_write(arg)?),
    // DSET takes 0 or 6..=10 (the action refuses 1..=5)
    #[cfg(feature = "debug-cmds")]
    DSET: number_u8(b"DSET ", 0, 10, b"ERR DSET <0|6..10>") =>
        Action::Probe(ProbeCmd::WriteDset((n == 0 || n >= 6).then_some(n as u8)?)),
    #[cfg(feature = "debug-cmds")]
    XR: number(b"XR ", 1, crate::XR_MAX_READS, b"ERR XR <1..250000>") =>
        Action::Probe(ProbeCmd::BusReadTest(n)),
    // Loop
    #[cfg(feature = "debug-cmds")]
    LOOP_STAT: exact(b"LOOP?") => Action::Loop(LoopCmd::Stat),
    #[cfg(feature = "debug-cmds")]
    LOOP_BINS: exact(b"LOOP BINS?") => Action::Loop(LoopCmd::Bins),
    #[cfg(feature = "debug-cmds")]
    LOOP_STEPS: exact(b"LOOP STEPS?") => Action::Loop(LoopCmd::Steps),
    #[cfg(feature = "debug-cmds")]
    LOOP_NS: exact(b"LOOP NS?") => Action::Loop(LoopCmd::Ns),
    #[cfg(feature = "debug-cmds")]
    LOOP_SUMS: exact(b"LOOP SUMS?") => Action::Loop(LoopCmd::Sums),
    #[cfg(feature = "debug-cmds")]
    LOOP_STAGES: exact(b"LOOP STAGES?") => Action::Loop(LoopCmd::Stages),
    #[cfg(feature = "debug-cmds")]
    LOOP_SWEEP: exact(b"LOOP SWEEP?") => Action::Loop(LoopCmd::Sweep),
    #[cfg(feature = "debug-cmds")]
    LOOP_BANDS: exact(b"LOOP BANDS?") => Action::Loop(LoopCmd::Bands),
    #[cfg(feature = "debug-cmds")]
    LOOP_EV: exact(b"LOOP EV?") => Action::Loop(LoopCmd::Ev),
    #[cfg(feature = "debug-cmds")]
    LOOP_READY: exact(b"LOOP READY?") => Action::Loop(LoopCmd::Ready),
    #[cfg(feature = "debug-cmds")]
    LOOP_CLEAR: exact(b"LOOP CLEAR") => Action::Loop(LoopCmd::Clear),
    // Screen
    #[cfg(feature = "debug-cmds")]
    XE: exact(b"XE") => Action::Screen(ScreenCmd::PushFault),
    #[cfg(feature = "debug-cmds")]
    SCREEN: number(b"SCREEN ", 0, ui::screens::ALL.len() as u32 - 1, b"ERR screen number") =>
        Action::Screen(ScreenCmd::TestScreen(n as usize)),
    #[cfg(feature = "debug-cmds")]
    NOTE: exact(b"NOTE?") => Action::Screen(ScreenCmd::NoteQuery),
    #[cfg(feature = "debug-cmds")]
    FOCUS: exact(b"FOCUS?") => Action::Screen(ScreenCmd::FocusQuery),
    #[cfg(feature = "debug-cmds")]
    GENUI: exact(b"GENUI?") => Action::Screen(ScreenCmd::GenUiQuery),
    #[cfg(feature = "debug-cmds")]
    REF: exact(b"REF?") => Action::Screen(ScreenCmd::RefQuery),
    #[cfg(feature = "debug-cmds")]
    CALIB: exact(b"CALIB?") => Action::Screen(ScreenCmd::CalibQuery),
    #[cfg(feature = "debug-cmds")]
    SHOT: exact(b"SHOT?") => Action::Screen(ScreenCmd::Shot(0)),
    #[cfg(feature = "debug-cmds")]
    FRAME: exact(b"FRAME?") => Action::Screen(ScreenCmd::Frame),
    #[cfg(feature = "debug-cmds")]
    SCREENSHOT: exact(b"SCREENSHOT") => Action::Screen(ScreenCmd::Screenshot(ShotTarget::Usb)),
    #[cfg(feature = "debug-cmds")]
    SCREENSHOT_FLASH: exact(b"SCREENSHOT FLASH") =>
        Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash)),
    #[cfg(feature = "debug-cmds")]
    SCREENSHOT_ANY: rest(b"SCREENSHOT", b"ERR SCREENSHOT [FLASH]") => return None,
    #[cfg(feature = "debug-cmds")]
    FRAME_ANY: rest(b"FRAME?", b"ERR FRAME? takes no argument") => return None,
    #[cfg(feature = "debug-cmds")]
    PIX: number(b"PIX? ", 0, (ui::WIDTH * ui::HEIGHT) as u32 - 16, b"ERR pixel 0..76784") =>
        Action::Screen(ScreenCmd::Pixels(n)),
    #[cfg(feature = "debug-cmds")]
    XW: rest(b"XW ", b"ERR XW <dset 4..10> <frames 1..2> [<seed>] [N|D]") =>
        Action::Screen(ScreenCmd::BusWriteTest(bus_write_test(arg)?)),
    #[cfg(feature = "debug-cmds")]
    SHOT_PACE: number(b"SHOT? ", 0, fpgamap::glass::shot_compare::MAX_PACE_US, b"ERR pace 0..10 us") =>
        Action::Screen(ScreenCmd::Shot(n)),
    // Scpi (`SCPI <msg>`: the message is `Console::scpi_message`)
    #[cfg(feature = "debug-cmds")]
    SCPI: rest(b"SCPI ", b"") => Action::Scpi,
    // Keys
    #[cfg(feature = "debug-cmds")]
    KEY: rest(b"KEY ", b"ERR HOLD <1..10000 ms>") => match key_press(arg) {
        Ok(cmd) => Action::Keys(cmd),
        Err(KeyError::Name) => Action::Reply(Reply::Text(lit!(b"ERR key name"))),
        Err(KeyError::Hold) => return None,
    },
    #[cfg(feature = "debug-cmds")]
    ACQ: exact(b"ACQ") => Action::Keys(KeyCmd::Acquire(None)),
    #[cfg(feature = "debug-cmds")]
    ACQ_N: number_u8(b"ACQ ", 0, 34, b"ERR timebase 0..34") =>
        Action::Keys(KeyCmd::Acquire(Some(n as u8))),
    #[cfg(feature = "debug-cmds")]
    MEAS: rest(b"MEAS? ", b"ERR channel 1..2") => Action::Keys(KeyCmd::Measure(channel(arg)?)),
    #[cfg(feature = "debug-cmds")]
    FFT_Q: exact(b"FFT?") => Action::Keys(KeyCmd::FftQuery),
    #[cfg(feature = "debug-cmds")]
    FFT_0: exact(b"FFT 0") => Action::Keys(KeyCmd::Fft(false)),
    #[cfg(feature = "debug-cmds")]
    FFT_1: exact(b"FFT 1") => Action::Keys(KeyCmd::Fft(true)),
    #[cfg(feature = "debug-cmds")]
    FFT_VIEW: rest(
        b"FFT 1 ",
        b"ERR FFT 1 <RECT|HANN|FLAT> <1|2|3> <ss> <zoom> <start> <N|A|M> <k> <lin> <mark> <ref> \
          <gain>",
    ) => Action::Keys(KeyCmd::FftView(fft_view(arg)?)),
    #[cfg(feature = "debug-cmds")]
    SETUP: exact(b"SETUP?") => Action::Keys(KeyCmd::SetupQuery),
    #[cfg(feature = "debug-cmds")]
    SETUP2: exact(b"SETUP2?") => Action::Keys(KeyCmd::Setup2Query),
    #[cfg(feature = "debug-cmds")]
    SETUP3: exact(b"SETUP3?") => Action::Keys(KeyCmd::Setup3Query),
    #[cfg(feature = "debug-cmds")]
    SLOT: exact(b"SLOT?") => Action::Keys(KeyCmd::SlotQuery),
    #[cfg(feature = "debug-cmds")]
    SLOT_CLR: ordinal(b"SLOT CLR ", 8, b"ERR SLOT CLR 1..8") =>
        Action::Keys(KeyCmd::SlotClear(n as u8 - 1)),
    // Selfcal
    #[cfg(feature = "debug-cmds")]
    SCAL_CLEAR: exact(b"SCAL CLEAR") => Action::Selfcal(SelfcalCmd::Clear),
    #[cfg(feature = "debug-cmds")]
    SCAL_Q: exact(b"SCAL?") => Action::Selfcal(SelfcalCmd::Query(None)),
    #[cfg(feature = "debug-cmds")]
    SCAL_Q_CELL: rest(b"SCAL? ", b"ERR SCAL? <1|2> <LO|HI|BW|AD|MI>") =>
        Action::Selfcal(SelfcalCmd::Query(Some(selfcal_query(arg)?))),
    #[cfg(feature = "debug-cmds")]
    SCAL_SET: rest(
        b"SCAL SET ",
        b"ERR SCAL SET <1|2> <range 0..15> <LO|HI|BW|MI> <code -4096..4096>",
    ) => Action::Selfcal(selfcal_set(arg)?),
    #[cfg(feature = "debug-cmds")]
    SCAL_HALF: rest(b"SCAL HALF? ", b"ERR SCAL HALF? <1|2> <range 4..13> [SWEEP]") =>
        Action::Selfcal(half_gain_probe(arg)?),
    #[cfg(feature = "debug-cmds")]
    SCAL_GAIN: ordinal(b"SCAL GAIN ", 2, b"ERR SCAL GAIN <1|2>") =>
        Action::Selfcal(SelfcalCmd::HalfGain { ch: n as u8 - 1 }),
    #[cfg(feature = "debug-cmds")]
    SCAL_TRIM: ordinal(b"SCAL TRIM ", 2, b"ERR SCAL TRIM <1|2>") =>
        Action::Selfcal(SelfcalCmd::HalfTrim { ch: n as u8 - 1 }),
    #[cfg(feature = "debug-cmds")]
    FE: exact(b"FE?") => Action::Selfcal(SelfcalCmd::FeQuery),
    #[cfg(feature = "debug-cmds")]
    PHASE_Q: exact(b"PHASE?") => Action::Selfcal(SelfcalCmd::PhaseQuery),
    #[cfg(feature = "debug-cmds")]
    PHASE_SCAN: exact(b"PHASE SCAN") => Action::Selfcal(SelfcalCmd::PhaseScan),
    #[cfg(feature = "debug-cmds")]
    PHASE_LOG: number_u8(b"PHASE LOG? ", 0, 21, b"ERR page 0..21") =>
        Action::Selfcal(SelfcalCmd::PhaseLog(n as u8)),
    #[cfg(feature = "debug-cmds")]
    PHASE: number_u8(b"PHASE ", 0, 63, b"ERR PHASE <0..63>|SCAN") =>
        Action::Selfcal(SelfcalCmd::PhaseSet(n as u8)),
    // Shadow
    #[cfg(feature = "debug-cmds")]
    SHADOW: exact(b"SHADOW") => Action::Shadow(ShadowCmd::Start(None)),
    #[cfg(feature = "debug-cmds")]
    SHADOW_DEFER: rest(b"SHADOW DEFER", b"ERR SHADOW DEFER <0|1|2>") => match arg {
        [b' ', d] => Action::Shadow(ShadowCmd::Defer(fpgamap::take::DeferMode::of(d.wrapping_sub(b'0'))?)),
        _ => return None,
    },
    #[cfg(feature = "debug-cmds")]
    SHADOW_SPREAD: number(
        b"SHADOW SPREAD ",
        crate::SHADOW_SPREAD_MIN_US, 99_999,
        b"ERR SHADOW SPREAD [3000..99999]",
    ) => Action::Shadow(ShadowCmd::Spread(n)),
    #[cfg(feature = "debug-cmds")]
    SHADOW_CHAIN: exact(b"SHADOW CHAIN") => Action::Shadow(ShadowCmd::Chain(None)),
    #[cfg(feature = "debug-cmds")]
    SHADOW_CHAIN_N: number(b"SHADOW CHAIN ", 0, 1, b"ERR SHADOW CHAIN [0|1]") =>
        Action::Shadow(ShadowCmd::Chain(Some(n == 1))),
    // SHADOW DEPTH takes 0, 8192 or 16384 (the action refuses the rest of the range)
    #[cfg(feature = "debug-cmds")]
    SHADOW_DEPTH: number_u16(b"SHADOW DEPTH ", 0, 16384, b"ERR SHADOW DEPTH <0|8192|16384>") => {
        Action::Shadow(ShadowCmd::Depth((n % 8192 == 0).then_some(n as u16)?))
    },
    #[cfg(feature = "debug-cmds")]
    SHADOW_LOOP_0: exact(b"SHADOW LOOP 0") =>
        Action::Shadow(ShadowCmd::Loop(ShadowLoop::Off)),
    #[cfg(feature = "debug-cmds")]
    SHADOW_LOOP_1: exact(b"SHADOW LOOP 1") =>
        Action::Shadow(ShadowCmd::Loop(ShadowLoop::On(None))),
    #[cfg(feature = "debug-cmds")]
    SHADOW_LOOP_END: exact(b"SHADOW LOOP END") => Action::Shadow(ShadowCmd::LoopEnd),
    #[cfg(feature = "debug-cmds")]
    SHADOW_LOOP_Q: exact(b"SHADOW LOOP?") => Action::Shadow(ShadowCmd::LoopQuery),
    #[cfg(feature = "debug-cmds")]
    DECODE: exact(b"DECODE?") => Action::Shadow(ShadowCmd::DecodeQuery),
    #[cfg(feature = "debug-cmds")]
    MASK: exact(b"MASK?") => Action::Shadow(ShadowCmd::MaskQuery),
    #[cfg(feature = "debug-cmds")]
    ETS: exact(b"ETS?") => Action::Shadow(ShadowCmd::EtsQuery),
    #[cfg(feature = "debug-cmds")]
    SHADOW_LOOP_FFT: rest(
        b"SHADOW LOOP FFT ",
        b"ERR SHADOW LOOP FFT <8|16> <1|2> <RECT|HANN|FLAT>",
    ) => {
        let fft = shadow_fft(arg).filter(|f| !f.raw)?;
        Action::Shadow(ShadowCmd::Loop(ShadowLoop::On(Some(fft))))
    },
    #[cfg(feature = "debug-cmds")]
    SHADOW_FFT: rest(b"SHADOW FFT ", b"ERR SHADOW FFT <8|16> <1|2> <RECT|HANN|FLAT> [RAW]") =>
        Action::Shadow(ShadowCmd::Start(Some(shadow_fft(arg)?))),
    #[cfg(feature = "debug-cmds")]
    SHADOW_Q: exact(b"SHADOW?") => Action::Shadow(ShadowCmd::Query),
    // `SHADOWM? <ch>` / `SHADOWM? <ch> stats <0|1>`; any other argument is an unknown command
    #[cfg(feature = "debug-cmds")]
    SHADOWM: rest(b"SHADOWM? ", b"ERR unknown command") => Action::Shadow(shadow_meas(arg)?),
    // Record
    #[cfg(feature = "debug-cmds")]
    RDUMP: rest(b"RDUMP? ", b"ERR RDUMP? <1|2> H|W|R <p>|D <p>") =>
        Action::Record(record_dump(arg)?),
    #[cfg(feature = "debug-cmds")]
    RTAKE: rest(b"RTAKE? ", b"ERR RTAKE? <1|2|12> <1..4>") => Action::Record(record_takes(arg)?),
    // Flash
    #[cfg(feature = "debug-cmds")]
    SREAD: rest(b"SREAD? ", b"ERR SREAD? <0..2047> <0..31>") => Action::Flash(sector_read(arg)?),
    S1ID: exact(b"S1ID?") => Action::Flash(FlashCmd::Spi1Id),
    RELOAD: exact(b"RELOAD") => Action::Flash(FlashCmd::Reload(Target::A)),
    RELOAD_A: exact(b"RELOAD A") => Action::Flash(FlashCmd::Reload(Target::A)),
    RELOAD_B: exact(b"RELOAD B") => Action::Flash(FlashCmd::Reload(Target::B)),
    S1CRC: rest(b"S1CRC? ", b"ERR S1CRC? <hex addr> <hex len>") => {
        let (addr, len) = two_hex(arg)?;
        Action::Flash(FlashCmd::Spi1Crc { addr, len })
    },
    S1E: rest(b"S1E ", b"ERR S1E <hex addr>") => Action::Flash(FlashCmd::Spi1Erase(hex(arg)?)),
    S1W: rest(b"S1W ", b"ERR S1W <hex addr> <2..256 hex digits>") => Action::Flash(s1w(arg)?),
    // Pages
    #[cfg(feature = "debug-cmds")]
    SHADOWF: exact(b"SHADOWF?") => Action::Pages(PageCmd::Spectrum(None)),
    #[cfg(feature = "debug-cmds")]
    SHADOWF_N: number_u8(b"SHADOWF? ", 0, 9, b"ERR page 0..9") =>
        Action::Pages(PageCmd::Spectrum(Some(n as u8))),
    #[cfg(feature = "debug-cmds")]
    SHADOWS: number_u8(b"SHADOWS? ", 0, 29, b"ERR page 0..29") =>
        Action::Pages(PageCmd::Spans(n as u8)),
    #[cfg(feature = "debug-cmds")]
    SHADOWR: number_u8(b"SHADOWR? ", 0, 127, b"ERR page 0..127") =>
        Action::Pages(PageCmd::Raw(n as u8)),
    #[cfg(feature = "debug-cmds")]
    SHADOWC: number_u8(b"SHADOWC? ", 0, 29, b"ERR page 0..29") =>
        Action::Pages(PageCmd::Seen(n as u8)),
}

/// Packed size of `rows`; a key over 63 or an error over 255 bytes fails the build.
const fn packed_len(rows: &[Row]) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i < rows.len() {
        let r = &rows[i];
        assert!(r.key.len() < 1 << KIND_SHIFT);
        assert!(r.err.len() < 256 && r.lo < 1 << 16 && r.hi < 1 << 24);
        n += 1 + r.key.len();
        if r.kind != EXACT {
            n += 1 + r.err.len();
        }
        if r.kind == NUMBER {
            n += 5;
        }
        i += 1;
    }
    n
}

const fn put(out: &mut [u8], at: usize, s: &[u8]) -> usize {
    let mut i = 0;
    while i < s.len() {
        out[at + i] = s[i];
        i += 1;
    }
    at + s.len()
}

const fn pack<const N: usize>(rows: &[Row]) -> [u8; N] {
    let mut out = [0u8; N];
    let mut at = 0;
    let mut i = 0;
    while i < rows.len() {
        let r = &rows[i];
        at = put(&mut out, at, &[r.kind << KIND_SHIFT | r.key.len() as u8]);
        at = put(&mut out, at, r.key);
        if r.kind != EXACT {
            at = put(&mut out, at, &[r.err.len() as u8]);
            at = put(&mut out, at, r.err);
        }
        if r.kind == NUMBER {
            let (lo, hi) = (r.lo.to_le_bytes(), r.hi.to_le_bytes());
            at = put(&mut out, at, &[lo[0], lo[1], hi[0], hi[1], hi[2]]);
        }
        i += 1;
    }
    assert!(at == N);
    out
}

/// The packed grammar (format: module doc).
pub(crate) static GRAMMAR: [u8; packed_len(ROWS)] = pack(ROWS);

/// Every row of this build as (key, the key is the whole line, error text), for the tests.
#[cfg(test)]
pub(crate) fn grammar_rows() -> impl Iterator<Item = (&'static [u8], bool, &'static [u8])> {
    ROWS.iter().map(|r| (r.key, r.kind == EXACT, r.err))
}

#[cfg(all(test, feature = "debug-cmds"))]
mod tests {
    use super::*;
    extern crate std;
    use std::string::String;
    use std::vec::Vec;

    /// A usage text is typed by hand, the range of its row may come from a constant.
    #[test]
    fn a_usage_text_names_the_limits_of_its_row_and_only_accepted_numbers() {
        for r in ROWS.iter().filter(|r| r.kind == NUMBER) {
            let (key, err) = (String::from_utf8_lossy(r.key), String::from_utf8_lossy(r.err));
            let named: Vec<u32> =
                err.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
            if named.is_empty() {
                assert_eq!(err, "ERR screen number", "{key:?} names no limit");
                continue;
            }
            assert!(named.contains(&r.lo) && named.contains(&r.hi), "{err}: {}..{}", r.lo, r.hi);
            for n in named {
                let taken = parse_line(std::format!("{key}{n}").as_bytes());
                assert!(!matches!(taken, Action::Reply(_)), "{err}: {n} is refused");
            }
        }
    }
}
