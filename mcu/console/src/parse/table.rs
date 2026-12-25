//! The console grammar: one row per command form (name, key with its argument rule and error text,
//! action), tried in this order, the first match wins. `grammar!` makes of the rows the packed
//! static `GRAMMAR`, which `rows` reads back, and `action`, the match over the row names: a row
//! without an action, or an action without a row, does not compile. The two groups are the builds:
//! `rescue` in every image, `debug` with the feature `debug-cmds` (mcu/console/Cargo.toml).
//! `GRAMMAR` is a named static of `console::parse`, so mcu/fw/memory.x places it in the cold block.
//!
//! Packed row: `kind (2 bits) and key length (6 bits), key`; a non-EXACT row adds `error length,
//! error text`; a NUMBER row adds the inclusive range `lo` (u16 LE), `hi` (24 bit LE).

use super::*;
use fpgamap::image::Target;
#[cfg(feature = "debug-cmds")]
use scope_core::channel::ChannelId;
#[cfg(feature = "debug-cmds")]
use scope_core::take_loop_args::TakeLoop;

/// How a row takes a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Kind {
    /// The line equals the key.
    Exact = 0,
    /// The line starts with the key; the action reads the argument (the rest of the line).
    Rest = 1,
    /// The line starts with the key; the rest is one decimal number in `lo..=hi`.
    Number = 2,
    /// The line equals the key (empty argument) or goes on with a space and the argument.
    Words = 3,
}

/// The kind sits above the key length in the first byte of a packed row.
const KIND_SHIFT: u8 = 6;

/// The matching part of one grammar row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) kind: Kind,
    pub(super) key: &'static [u8],
    /// The error reply (empty for an EXACT row).
    pub(super) err: &'static [u8],
    pub(super) lo: u32,
    pub(super) hi: u32,
}

const fn exact(key: &'static [u8]) -> Row {
    Row { kind: Kind::Exact, key, err: b"", lo: 0, hi: 0 }
}
const fn rest(key: &'static [u8], err: &'static [u8]) -> Row {
    Row { kind: Kind::Rest, key, err, lo: 0, hi: 0 }
}
#[cfg(feature = "debug-cmds")]
const fn number(key: &'static [u8], lo: u32, hi: u32, err: &'static [u8]) -> Row {
    Row { kind: Kind::Number, key, err, lo, hi }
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
    Row { kind: Kind::Words, key, err, lo: 0, hi: 0 }
}

/// Makes `ROWS` and `action` of the rows `NAME: <key and argument rule> => <action>`: the `rescue`
/// rows are in every image, the `debug` rows only with the feature `debug-cmds`. An action sees the
/// two names of the first line; `?` or `return None` in it = the row's error reply.
macro_rules! grammar {
    ($arg:ident, $n:ident;
     rescue { $($rescue:ident: $rescue_row:expr => $rescue_action:expr,)* }
     debug { $($debug:ident: $debug_row:expr => $debug_action:expr,)* }) => {
        const ROWS: &[Row] = &[
            $($rescue_row,)*
            $(#[cfg(feature = "debug-cmds")] $debug_row,)*
        ];

        #[expect(
            non_camel_case_types,
            clippy::upper_case_acronyms,
            reason = "the names are the row names of the table"
        )]
        #[derive(Clone, Copy)]
        pub(super) enum RowName {
            $($rescue,)*
            $(#[cfg(feature = "debug-cmds")] $debug,)*
        }

        /// The index of each named row in `ROWS`: the names are in the order of `ROWS`, so no
        /// table of them is kept.
        mod row_at {
            use super::RowName;
            $(pub(super) const $rescue: usize = RowName::$rescue as usize;)*
            $(
                #[cfg(feature = "debug-cmds")]
                pub(super) const $debug: usize = RowName::$debug as usize;
            )*
        }

        /// Puts the action of row `row` in `out`: `arg` = the line after the key, `n` = the number
        /// of a NUMBER row (in the row's range). None = the row's error reply.
        /// (`out` and not `Option<Action>`: each `?` would write the large result.)
        #[inline(never)]
        #[cfg_attr(
            not(feature = "debug-cmds"),
            expect(unused_variables, reason = "the rescue set has no NUMBER row")
        )]
        pub(super) fn action<'a>(
            row: usize,
            $arg: &'a [u8],
            $n: u32,
            out: &mut Action<'a>,
        ) -> Option<()> {
            *out = match row {
                $(row_at::$rescue => $rescue_action,)*
                $(#[cfg(feature = "debug-cmds")] row_at::$debug => $debug_action,)*
                _ => return None,
            };
            Some(())
        }
    };
}

grammar! {
    arg, n;
    rescue {
        // Device
        ID: exact(b"ID?") => Action::Reply(Reply::Id),
        FLAG: exact(b"FLAG?") => Action::Device(DeviceCmd::Flag),
        STAT: exact(b"STAT?") => Action::Device(DeviceCmd::Stat),
        BAT: exact(b"BAT?") => Action::Device(DeviceCmd::Battery),
        UP: exact(b"UP?") => Action::Device(DeviceCmd::Uptime),
        CRASH: exact(b"CRASH?") => Action::Device(DeviceCmd::Crash),
        ARM: exact(b"ARM") => Action::Device(DeviceCmd::Arm(true)),
        DISARM: exact(b"DISARM") => Action::Device(DeviceCmd::Arm(false)),
        REBOOT: exact(b"REBOOT") => Action::Device(DeviceCmd::Reboot),
        // Probe
        FPGA: exact(b"FPGA?") => Action::Probe(ProbeCmd::FpgaRead),
        // Flash
        S1ID: exact(b"S1ID?") => Action::Flash(FlashCmd::Spi1Id),
        RELOAD: exact(b"RELOAD") => Action::Flash(FlashCmd::Reload(Target::A)),
        RELOAD_A: exact(b"RELOAD A") => Action::Flash(FlashCmd::Reload(Target::A)),
        RELOAD_B: exact(b"RELOAD B") => Action::Flash(FlashCmd::Reload(Target::B)),
        S1CRC: rest(b"S1CRC? ", b"ERR S1CRC? <hex addr> <hex len> [<hex crc>]") => {
            let (addr, len, expected) = crc_range(arg)?;
            Action::Flash(FlashCmd::Spi1Crc { addr, len, expected })
        },
        S1E: rest(b"S1E ", b"ERR S1E <hex addr>") => Action::Flash(FlashCmd::Spi1Erase(hex(arg)?)),
        S1W: rest(b"S1W ", b"ERR S1W <hex addr> <2..256 hex digits>") => Action::Flash(s1w(arg)?),
    }
    debug {
        // Device
        BAT_FORCE_OFF: exact(b"BAT FORCE OFF") => Action::Device(DeviceCmd::BatteryForce(None)),
        BAT_FORCE: number(b"BAT FORCE ", 1, 5000, b"ERR BAT FORCE <1..5000 mV>|OFF") =>
            Action::Device(DeviceCmd::BatteryForce(Some(n))),
        KEYS: exact(b"KEY?") => Action::Device(DeviceCmd::Keypad),
        HANG: exact(b"HANG") => Action::Device(DeviceCmd::Hang),
        DMM: exact(b"DMM?") => Action::Device(DeviceCmd::DmmRead),
        DMMUI: exact(b"DMMUI?") => Action::Device(DeviceCmd::DmmUi),
        DMMPWR: number(b"DMMPWR ", 0, 1, b"ERR DMMPWR <0|1>") =>
            Action::Device(DeviceCmd::DmmPwr(n == 1)),
        GENZ: rest(b"GENZ ", b"ERR GENZ <-4096..4096>") =>
            Action::Device(DeviceCmd::GenTrim(signed(arg, 4096)? as i16)),
        GEN_OFF: exact(b"GEN OFF") => Action::Device(DeviceCmd::Gen(None)),
        GEN_Q: exact(b"GEN?") => Action::Device(DeviceCmd::GenQuery),
        GEN_MOD_Q: exact(b"GEN MOD?") => Action::Device(DeviceCmd::GenMod(None)),
        GEN_TRIG: exact(b"GEN TRIG") => Action::Device(DeviceCmd::GenTrig),
        // `GEN MOD` alone or `GEN MOD <args>` (any other `GEN MOD..` goes on to `GEN `)
        GEN_MOD: words(
            b"GEN MOD",
            b"ERR GEN MOD? | GEN MOD OFF | GEN MOD SWEEP <stop Hz> <time ms> [LIN|LOG] | GEN MOD AM \
              <depth 0.1%> <rate 0.1Hz> | GEN MOD FM <dev Hz> <rate 0.1Hz> | GEN MOD BURST <cycles> \
              <period us|MANUAL> | GEN TRIG",
        ) => Action::Device(DeviceCmd::GenMod(Some(gen_mod_cmd(arg)?))),
        GEN: rest(
            b"GEN ",
            b"ERR GEN OFF | GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8> <Hz[.dddddd]> <mVpp> [<offset \
              mV> [<ohm>|HZ]] [SYM=<permille>] [DUTY=<permille> RISE=<ns> FALL=<ns>]",
        ) => Action::Device(DeviceCmd::Gen(Some(gen_args(arg)?))),
        BL: number_u16(b"BL ", 0, 1000, b"ERR duty 0..1000") =>
            Action::Device(DeviceCmd::Backlight(n as u16)),
        // The sleep-current test for an inline USB meter (app::sleeptest)
        SLEEPTEST: number_u16(b"SLEEPTEST ", 0, 600, b"ERR SLEEPTEST <delay s 0..600>") =>
            Action::Device(DeviceCmd::SleepTest(n as u16)),
        // Probe
        DMA: exact(b"DMA?") => Action::Probe(ProbeCmd::DmaRead),
        REG_Q: number_u8(b"REG? ", 0, 255, b"ERR register 0..255") =>
            Action::Probe(ProbeCmd::RegRead(n as u8)),
        REG: rest(b"REG ", b"ERR REG <0..255> <0..65535>") => Action::Probe(reg_write(arg)?),
        // DSET takes 0 or WRITE_DSET_MIN..=WRITE_DSET_MAX (the action refuses 1..=5);
        // XW takes the same range
        DSET: number_u8(b"DSET ", 0, crate::WRITE_DSET_MAX as u32, b"ERR DSET <0|6..10>") =>
            Action::Probe(ProbeCmd::WriteDset(
                (n == 0 || n >= u32::from(crate::WRITE_DSET_MIN)).then_some(n as u8)?
            )),
        XR: number(b"XR ", 1, crate::XR_MAX_READS, b"ERR XR <1..250000>") =>
            Action::Probe(ProbeCmd::BusReadTest(n)),
        // Loop
        LOOP_STAT: exact(b"LOOP?") => Action::Loop(LoopCmd::Stat),
        LOOP_BINS: exact(b"LOOP BINS?") => Action::Loop(LoopCmd::Bins),
        LOOP_STEPS: exact(b"LOOP STEPS?") => Action::Loop(LoopCmd::Steps),
        LOOP_NS: exact(b"LOOP NS?") => Action::Loop(LoopCmd::Ns),
        LOOP_SUMS: exact(b"LOOP SUMS?") => Action::Loop(LoopCmd::Sums),
        LOOP_STAGES: exact(b"LOOP STAGES?") => Action::Loop(LoopCmd::Stages),
        LOOP_SWEEP: exact(b"LOOP SWEEP?") => Action::Loop(LoopCmd::Sweep),
        LOOP_BANDS: exact(b"LOOP BANDS?") => Action::Loop(LoopCmd::Bands),
        LOOP_EV: exact(b"LOOP EV?") => Action::Loop(LoopCmd::Ev),
        LOOP_READY: exact(b"LOOP READY?") => Action::Loop(LoopCmd::Ready),
        LOOP_CLEAR: exact(b"LOOP CLEAR") => Action::Loop(LoopCmd::Clear),
        // Screen
        XE: exact(b"XE") => Action::Screen(ScreenCmd::PushFault),
        SCREEN: number(b"SCREEN ", 0, ui::screens::ALL.len() as u32 - 1, b"ERR screen number") =>
            Action::Screen(ScreenCmd::TestScreen(n as usize)),
        NOTE: exact(b"NOTE?") => Action::Screen(ScreenCmd::NoteQuery),
        FOCUS: exact(b"FOCUS?") => Action::Screen(ScreenCmd::FocusQuery),
        GENUI: exact(b"GENUI?") => Action::Screen(ScreenCmd::GenUiQuery),
        REF: exact(b"REF?") => Action::Screen(ScreenCmd::RefQuery),
        CALIB: exact(b"CALIB?") => Action::Screen(ScreenCmd::CalibQuery),
        SHOT: exact(b"SHOT?") => Action::Screen(ScreenCmd::Shot(0)),
        FRAME: exact(b"FRAME?") => Action::Screen(ScreenCmd::Frame),
        SCREENSHOT: exact(b"SCREENSHOT") => Action::Screen(ScreenCmd::Screenshot(ShotTarget::Usb)),
        SCREENSHOT_FLASH: exact(b"SCREENSHOT FLASH") =>
            Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash)),
        SCREENSHOT_ANY: rest(b"SCREENSHOT", b"ERR SCREENSHOT [FLASH]") => return None,
        FRAME_ANY: rest(b"FRAME?", b"ERR FRAME? takes no argument") => return None,
        PIX: number(b"PIX? ", 0, (ui::WIDTH * ui::HEIGHT) as u32 - 16, b"ERR pixel 0..76784") =>
            Action::Screen(ScreenCmd::Pixels(n)),
        XW: rest(b"XW ", b"ERR XW <dset 6..10> <frames 1..2> [<seed>] [N|D]") =>
            Action::Screen(ScreenCmd::BusWriteTest(bus_write_test(arg)?)),
        SHOT_PACE: number(b"SHOT? ", 0, fpgamap::glass::shot_compare::MAX_PACE_US, b"ERR pace 0..10 us") =>
            Action::Screen(ScreenCmd::Shot(n)),
        // Scpi
        SCPI: rest(b"SCPI ", b"") => Action::Scpi(arg),
        // Keys
        KEY: rest(b"KEY ", b"ERR HOLD <1..10000 ms>") => match key_press(arg) {
            Ok(cmd) => Action::Keys(cmd),
            Err(KeyError::Name) => Action::Reply(Reply::Text(lit!(b"ERR key name"))),
            Err(KeyError::Hold) => return None,
        },
        ACQ: exact(b"ACQ") => Action::Keys(KeyCmd::Acquire(None)),
        ACQ_N: number_u8(b"ACQ ", 0, 34, b"ERR timebase 0..34") =>
            Action::Keys(KeyCmd::Acquire(Some(n as u8))),
        MEAS: rest(b"MEAS? ", b"ERR channel 1..2") => Action::Keys(KeyCmd::Measure(channel(arg)?)),
        FFT_Q: exact(b"FFT?") => Action::Keys(KeyCmd::FftQuery),
        FFT_0: exact(b"FFT 0") => Action::Keys(KeyCmd::Fft(false)),
        FFT_1: exact(b"FFT 1") => Action::Keys(KeyCmd::Fft(true)),
        FFT_VIEW: rest(
            b"FFT 1 ",
            b"ERR FFT 1 <RECT|HANN|FLAT> <1|2|3|4> <ss> <zoom> <start> <N|A|M> <k> <lin> <mark> <ref> \
              <gain>",
        ) => Action::Keys(KeyCmd::FftView(fft_view(arg)?)),
        SETUP: exact(b"SETUP?") => Action::Keys(KeyCmd::SetupQuery(SetupPart::User)),
        SETUP2: exact(b"SETUP2?") => Action::Keys(KeyCmd::SetupQuery(SetupPart::Overlay)),
        SETUP3: exact(b"SETUP3?") => Action::Keys(KeyCmd::SetupQuery(SetupPart::Held)),
        SETUP_ALL: exact(b"SETUP ALL?") => Action::Keys(KeyCmd::SetupQuery(SetupPart::All)),
        SLOT: exact(b"SLOT?") => Action::Keys(KeyCmd::SlotQuery),
        SLOT_CLR: ordinal(b"SLOT CLR ", 8, b"ERR SLOT CLR 1..8") =>
            Action::Keys(KeyCmd::SlotClear(n as u8 - 1)),
        // Selfcal
        SCAL_CLEAR: exact(b"SCAL CLEAR") => Action::Selfcal(SelfcalCmd::Clear),
        SCAL_Q: exact(b"SCAL?") => Action::Selfcal(SelfcalCmd::Query(None)),
        SCAL_Q_CELL: rest(b"SCAL? ", b"ERR SCAL? <1|2> <LO|HI|BW|AD|MI>") =>
            Action::Selfcal(SelfcalCmd::Query(Some(selfcal_query(arg)?))),
        SCAL_SET: rest(
            b"SCAL SET ",
            b"ERR SCAL SET <1|2> <range 0..15> <LO|HI|BW|MI> <code -4096..4096>",
        ) => Action::Selfcal(selfcal_set(arg)?),
        SCAL_HALF: rest(b"SCAL HALF? ", b"ERR SCAL HALF? <1|2> <range 4..13> [SWEEP]") =>
            Action::Selfcal(half_gain_probe(arg)?),
        SCAL_GAIN: ordinal(b"SCAL GAIN ", 2, b"ERR SCAL GAIN <1|2>") =>
            Action::Selfcal(SelfcalCmd::HalfGain { ch: ChannelId::of(n == 2) }),
        SCAL_TRIM: ordinal(b"SCAL TRIM ", 2, b"ERR SCAL TRIM <1|2>") =>
            Action::Selfcal(SelfcalCmd::HalfTrim { ch: ChannelId::of(n == 2) }),
        FE: exact(b"FE?") => Action::Selfcal(SelfcalCmd::FeQuery),
        PHASE_Q: exact(b"PHASE?") => Action::Selfcal(SelfcalCmd::PhaseQuery),
        PHASE_SCAN: exact(b"PHASE SCAN") => Action::Selfcal(SelfcalCmd::PhaseScan),
        PHASE_LOG: number_u8(b"PHASE LOG? ", 0, PHASE_LOG_PAGES as u32 - 1, b"ERR page 0..3") =>
            Action::Selfcal(SelfcalCmd::PhaseLog(n as u8)),
        PHASE: number_u8(b"PHASE ", 0, 63, b"ERR PHASE <0..63>|SCAN") =>
            Action::Selfcal(SelfcalCmd::PhaseSet(n as u8)),
        // TakeRunner
        SHADOW: exact(b"SHADOW") => Action::TakeRun(TakeRunCmd::Start(None)),
        SHADOW_DEFER: rest(b"SHADOW DEFER", b"ERR SHADOW DEFER <0|1|2>") => match arg {
            [b' ', d] => Action::TakeRun(TakeRunCmd::Defer(scope_core::take::DeferMode::of(d.wrapping_sub(b'0'))?)),
            _ => return None,
        },
        SHADOW_SPREAD: number(
            b"SHADOW SPREAD ",
            crate::TAKE_RUN_SPREAD_MIN_US, 99_999,
            b"ERR SHADOW SPREAD [3000..99999]",
        ) => Action::TakeRun(TakeRunCmd::Spread(n)),
        SHADOW_CHAIN: exact(b"SHADOW CHAIN") => Action::TakeRun(TakeRunCmd::Chain(None)),
        SHADOW_CHAIN_N: number(b"SHADOW CHAIN ", 0, 1, b"ERR SHADOW CHAIN [0|1]") =>
            Action::TakeRun(TakeRunCmd::Chain(Some(n == 1))),
        // SHADOW DEPTH takes 0, 8192 or 16384 (the action refuses the rest of the range)
        SHADOW_DEPTH: number_u16(b"SHADOW DEPTH ", 0, 16384, b"ERR SHADOW DEPTH <0|8192|16384>") => {
            Action::TakeRun(TakeRunCmd::Depth((n % 8192 == 0).then_some(n as u16)?))
        },
        SHADOW_LOOP_0: exact(b"SHADOW LOOP 0") =>
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::Off)),
        SHADOW_LOOP_1: exact(b"SHADOW LOOP 1") =>
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::On(None))),
        SHADOW_LOOP_END: exact(b"SHADOW LOOP END") => Action::TakeRun(TakeRunCmd::LoopEnd),
        SHADOW_LOOP_Q: exact(b"SHADOW LOOP?") => Action::TakeRun(TakeRunCmd::LoopQuery),
        DECODE: exact(b"DECODE?") => Action::Held(HeldCmd::Decode),
        MASK: exact(b"MASK?") => Action::Held(HeldCmd::Mask),
        ETS: exact(b"ETS?") => Action::Held(HeldCmd::Ets),
        SHADOW_LOOP_FFT: rest(
            b"SHADOW LOOP FFT ",
            b"ERR SHADOW LOOP FFT <8|16> <1|2> <RECT|HANN|FLAT>",
        ) => {
            let fft = take_run_fft(arg).filter(|f| !f.raw)?;
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::On(Some(fft))))
        },
        SHADOW_FFT: rest(b"SHADOW FFT ", b"ERR SHADOW FFT <8|16> <1|2> <RECT|HANN|FLAT> [RAW]") =>
            Action::TakeRun(TakeRunCmd::Start(Some(take_run_fft(arg)?))),
        SHADOW_Q: exact(b"SHADOW?") => Action::TakeRun(TakeRunCmd::Query),
        // `SHADOWM? <ch>` / `SHADOWM? <ch> stats <0|1>`; any other argument is an unknown command
        SHADOWM: rest(b"SHADOWM? ", b"ERR unknown command") => Action::TakeRun(take_run_meas(arg)?),
        // Record
        RDUMP: rest(b"RDUMP? ", b"ERR RDUMP? <1|2> H|W|R <p>|D <p>") =>
            Action::Record(record_dump(arg)?),
        RTAKE: rest(b"RTAKE? ", b"ERR RTAKE? <1|2|12> <1..4>") => Action::Record(record_takes(arg)?),
        // Flash
        SREAD: rest(b"SREAD? ", b"ERR SREAD? <0..2047> <0..31>") => Action::Flash(sector_read(arg)?),
        // Pages
        SHADOWF: exact(b"SHADOWF?") => Action::Pages(PageCmd::Spectrum(None)),
        SHADOWF_N: number_u8(b"SHADOWF? ", 0, 9, b"ERR page 0..9") =>
            Action::Pages(PageCmd::Spectrum(Some(n as u8))),
        SHADOWS: number_u8(b"SHADOWS? ", 0, 29, b"ERR page 0..29") =>
            Action::Pages(PageCmd::Spans(n as u8)),
        SHADOWR: number_u8(b"SHADOWR? ", 0, 127, b"ERR page 0..127") =>
            Action::Pages(PageCmd::Raw(n as u8)),
        SHADOWC: number_u8(b"SHADOWC? ", 0, 29, b"ERR page 0..29") =>
            Action::Pages(PageCmd::Seen(n as u8)),
    }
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
        if !matches!(r.kind, Kind::Exact) {
            n += 1 + r.err.len();
        }
        if matches!(r.kind, Kind::Number) {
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
        at = put(&mut out, at, &[(r.kind as u8) << KIND_SHIFT | r.key.len() as u8]);
        at = put(&mut out, at, r.key);
        if !matches!(r.kind, Kind::Exact) {
            at = put(&mut out, at, &[r.err.len() as u8]);
            at = put(&mut out, at, r.err);
        }
        if matches!(r.kind, Kind::Number) {
            let (lo, hi) = (r.lo.to_le_bytes(), r.hi.to_le_bytes());
            at = put(&mut out, at, &[lo[0], lo[1], hi[0], hi[1], hi[2]]);
        }
        i += 1;
    }
    assert!(at == N);
    out
}

/// The packed grammar (format: module doc).
static GRAMMAR: [u8; packed_len(ROWS)] = pack(ROWS);

/// Reads the rows of `GRAMMAR` back, each with its name: the inverse of `pack`.
pub(super) struct Rows {
    left: &'static [u8],
    at: usize,
}

/// The rows of this build in their order.
pub(super) fn rows() -> Rows {
    Rows { left: &GRAMMAR, at: 0 }
}

impl Rows {
    /// The next `n` packed bytes (`pack` wrote them all: a short rest is a broken `GRAMMAR`).
    fn take(&mut self, n: usize) -> &'static [u8] {
        let (taken, left) = self.left.split_at(n);
        self.left = left;
        taken
    }
}

impl Iterator for Rows {
    type Item = (usize, Row);
    fn next(&mut self) -> Option<(usize, Row)> {
        if self.at == ROWS.len() {
            return None;
        }
        let name = self.at;
        self.at += 1;
        let head = self.take(1)[0];
        let kind = match head >> KIND_SHIFT {
            0 => Kind::Exact,
            1 => Kind::Rest,
            2 => Kind::Number,
            _ => Kind::Words,
        };
        let key = self.take(usize::from(head & ((1 << KIND_SHIFT) - 1)));
        let mut row = Row { kind, key, err: &[], lo: 0, hi: 0 };
        if kind != Kind::Exact {
            let len = usize::from(self.take(1)[0]);
            row.err = self.take(len);
        }
        if kind == Kind::Number {
            let r = self.take(5);
            row.lo = u32::from_le_bytes([r[0], r[1], 0, 0]);
            row.hi = u32::from_le_bytes([r[2], r[3], r[4], 0]);
        }
        Some((name, row))
    }
}

/// Every row of this build as (key, the key is the whole line, error text), for the tests.
#[cfg(test)]
pub(crate) fn grammar_rows() -> impl Iterator<Item = (&'static [u8], bool, &'static [u8])> {
    ROWS.iter().map(|r| (r.key, r.kind == Kind::Exact, r.err))
}

#[cfg(test)]
#[test]
fn the_packed_grammar_reads_back_every_row() {
    assert!(rows().map(|(_, row)| row).eq(ROWS.iter().copied()));
    assert_eq!(rows().map(|(name, _)| name).last(), Some(ROWS.len() - 1));
}

/// The command forms of the table in mcu/console/README.md (the code spans of its first column).
#[cfg(test)]
fn readme_commands() -> impl Iterator<Item = &'static str> {
    let mut sections = include_str!("../../README.md").split("\n## ");
    let table = sections.find(|s| s.starts_with("Commands and replies")).expect("its section");
    let first = table.lines().filter_map(|l| l.strip_prefix("| `")?.split("` | ").next());
    first.flat_map(|cell| cell.split("`, `"))
}

#[cfg(test)]
#[test]
fn every_grammar_row_is_in_the_readme_table() {
    for r in ROWS {
        let key = core::str::from_utf8(r.key).expect("a key is ASCII").trim_end();
        // an exact row is a whole form of the table, a row with arguments the start of one
        let exact = r.kind == Kind::Exact;
        let listed = |c: &str| if exact { c == key } else { c.starts_with(key) };
        assert!(readme_commands().any(listed), "{key} is not in the table");
    }
}

#[cfg(all(test, feature = "debug-cmds"))]
mod tests {
    #[test]
    fn every_command_of_the_readme_table_has_a_grammar_row() {
        assert!(readme_commands().count() > 80);
        for c in readme_commands() {
            let takes = |r: &&Row| match r.kind {
                Kind::Exact => c.as_bytes() == r.key,
                // an argument row does not take a word that has an exact row of its own
                // (`GEN TRIG`)
                _ => c
                    .as_bytes()
                    .strip_prefix(r.key)
                    .is_some_and(|arg| !arg.first().is_some_and(u8::is_ascii_uppercase)),
            };
            // rows that only refuse a wrong argument
            let any_form = |r: &Row| [&b"SCREENSHOT"[..], b"FRAME?"].contains(&r.key);
            let row = ROWS.iter().filter(|r| r.kind == Kind::Exact || !any_form(r)).find(takes);
            assert!(row.is_some(), "no row takes {c}");
        }
    }

    use super::*;
    extern crate std;
    use std::string::String;
    use std::vec::Vec;

    /// A usage text is typed by hand, the range of its row may come from a constant.
    #[test]
    fn a_usage_text_names_the_limits_of_its_row_and_only_accepted_numbers() {
        for r in ROWS.iter().filter(|r| r.kind == Kind::Number) {
            let (key, err) = (String::from_utf8_lossy(r.key), String::from_utf8_lossy(r.err));
            let named: Vec<u32> =
                err.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
            if named.is_empty() {
                assert_eq!(err, "ERR screen number", "{key:?} names no limit");
                continue;
            }
            assert!(named.contains(&r.lo) && named.contains(&r.hi), "{err}: {}..{}", r.lo, r.hi);
            for n in named {
                let line = std::format!("{key}{n}");
                let taken = parse_line(line.as_bytes());
                assert!(!matches!(taken, Action::Reply(_)), "{err}: {n} is refused");
            }
        }
    }
}
