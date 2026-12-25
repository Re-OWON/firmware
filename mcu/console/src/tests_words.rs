//! Every command word of the grammar: a line that is taken with the action it gives, and the error
//! text of every refused argument. `every_row_is_tested` holds the lists against the grammar rows,
//! so a new command without its lines here fails.
extern crate std;
use super::*;
use Action::{Device, Flash, Probe};
#[cfg(feature = "debug-cmds")]
use Action::{Keys, Loop, Pages, Record, Scpi, Screen, Selfcal, TakeRun};
#[cfg(feature = "debug-cmds")]
use scope_core::channel::ChannelId;
#[cfg(feature = "debug-cmds")]
use scope_core::fft::{Fft, FftRequest, Mode, Source, Unit, Window};
#[cfg(feature = "debug-cmds")]
use scope_core::gen::{Gen, Load, Shape};
#[cfg(feature = "debug-cmds")]
use scope_core::take::DeferMode;
#[cfg(feature = "debug-cmds")]
use scope_core::take::{FftSize, FftSource, FftTake};
#[cfg(feature = "debug-cmds")]
use scope_core::take_loop_args::TakeLoop;

/// A line and the check of its action.
type Taken = (&'static [u8], fn(&Action<'_>) -> bool);
/// A line and its whole reply without the line end.
type Refused = (&'static [u8], &'static [u8]);

macro_rules! taken {
    ($($(#[$m:meta])* $line:literal => $pat:pat,)*) => {
        &[$($(#[$m])* ($line, |a| matches!(a, $pat)),)*]
    };
}

fn parse(text: &[u8]) -> Action<'_> {
    parse_line(text)
}

const RESCUE: &[Taken] = taken! {
    b"FLAG?" => Device(DeviceCmd::Flag),
    b"STAT?" => Device(DeviceCmd::Stat),
    b"BAT?" => Device(DeviceCmd::Battery),
    b"UP?" => Device(DeviceCmd::Uptime),
    b"CRASH?" => Device(DeviceCmd::Crash),
    b"ARM" => Device(DeviceCmd::Arm(true)),
    b"DISARM" => Device(DeviceCmd::Arm(false)),
    b"REBOOT" => Device(DeviceCmd::Reboot),
    b"FPGA?" => Probe(ProbeCmd::FpgaRead),
    b"S1ID?" => Flash(FlashCmd::Spi1Id),
    b"RELOAD" => Flash(FlashCmd::Reload(fpgamap::image::Target::A)),
    b"RELOAD A" => Flash(FlashCmd::Reload(fpgamap::image::Target::A)),
    b"RELOAD B" => Flash(FlashCmd::Reload(fpgamap::image::Target::B)),
    b"S1CRC? 1F000 a0" => Flash(FlashCmd::Spi1Crc { addr: 0x1F000, len: 0xA0, expected: None }),
    b"S1CRC? 0 BEE79 6c3cb26c" =>
        Flash(FlashCmd::Spi1Crc { addr: 0, len: 0xBEE79, expected: Some(0x6C3C_B26C) }),
    b"S1E 7ff000" => Flash(FlashCmd::Spi1Erase(0x7F_F000)),
    b"S1W 100 00ffA5" => Flash(FlashCmd::Spi1Write { addr: 0x100, .. }),
};

#[cfg(feature = "debug-cmds")]
const DEVICE_AND_PROBE: &[Taken] = taken! {
    b"BAT FORCE OFF" => Device(DeviceCmd::BatteryForce(None)),
    b"BAT FORCE 1" => Device(DeviceCmd::BatteryForce(Some(1))),
    b"BAT FORCE 5000" => Device(DeviceCmd::BatteryForce(Some(5000))),
    b"KEY?" => Device(DeviceCmd::Keypad),
    b"HANG" => Device(DeviceCmd::Hang),
    b"DMM?" => Device(DeviceCmd::DmmRead),
    b"DMMUI?" => Device(DeviceCmd::DmmUi),
    b"DMMPWR 0" => Device(DeviceCmd::DmmPwr(false)),
    b"DMMPWR 1" => Device(DeviceCmd::DmmPwr(true)),
    b"GENZ -4096" => Device(DeviceCmd::GenTrim(-4096)),
    b"GENZ 12" => Device(DeviceCmd::GenTrim(12)),
    b"GEN OFF" => Device(DeviceCmd::Gen(None)),
    b"GEN?" => Device(DeviceCmd::GenQuery),
    b"GEN MOD?" => Device(DeviceCmd::GenMod(None)),
    b"GEN TRIG" => Device(DeviceCmd::GenTrig),
    b"GEN MOD OFF" => Device(DeviceCmd::GenMod(Some(GenModCmd::Off))),
    b"GEN MOD SWEEP 5000 200 LOG" => Device(DeviceCmd::GenMod(Some(GenModCmd::Sweep {
        stop_hz: 5000, time_ms: 200, log: true,
    }))),
    b"GEN MOD AM 500 10" => Device(DeviceCmd::GenMod(Some(GenModCmd::Am {
        depth_pm: 500, rate_dhz: 10,
    }))),
    b"GEN MOD FM 100 20" => Device(DeviceCmd::GenMod(Some(GenModCmd::Fm {
        dev_hz: 100, rate_dhz: 20,
    }))),
    b"GEN MOD BURST 3 MANUAL" => Device(DeviceCmd::GenMod(Some(GenModCmd::Burst {
        cycles: 3, period_us: None,
    }))),
    b"GEN SIN 1000.5 2000 -100 HZ" => Device(DeviceCmd::Gen(Some(Gen {
        shape: Shape::Sine, f_uhz: 1_000_500_000, ampl_mv: 2000, offset_mv: -100, load: Load::HighZ,
    }))),
    b"GEN PULS 1000 2000 DUTY=250 RISE=10 FALL=20" => Device(DeviceCmd::Gen(Some(Gen {
        shape: Shape::Pulse { duty: 250, rise_ns: 10, fall_ns: 20 },
        f_uhz: 1_000_000_000, ampl_mv: 2000, offset_mv: 0, load: Load::Ohm(50),
    }))),
    b"BL 1000" => Device(DeviceCmd::Backlight(1000)),
    b"SLEEPTEST 600" => Device(DeviceCmd::SleepTest(600)),
    b"DMA?" => Probe(ProbeCmd::DmaRead),
    b"REG? 255" => Probe(ProbeCmd::RegRead(255)),
    b"REG 255 65535" => Probe(ProbeCmd::RegWrite { register: 255, value: 65535 }),
    b"DSET 0" => Probe(ProbeCmd::WriteDset(0)),
    b"DSET 6" => Probe(ProbeCmd::WriteDset(6)),
    b"DSET 10" => Probe(ProbeCmd::WriteDset(10)),
    b"XR 250000" => Probe(ProbeCmd::BusReadTest(250_000)),
};

#[cfg(feature = "debug-cmds")]
const LOOP_AND_SCREEN: &[Taken] = taken! {
    b"LOOP?" => Loop(LoopCmd::Stat),
    b"LOOP BINS?" => Loop(LoopCmd::Bins),
    b"LOOP STEPS?" => Loop(LoopCmd::Steps),
    b"LOOP NS?" => Loop(LoopCmd::Ns),
    b"LOOP SUMS?" => Loop(LoopCmd::Sums),
    b"LOOP STAGES?" => Loop(LoopCmd::Stages),
    b"LOOP SWEEP?" => Loop(LoopCmd::Sweep),
    b"LOOP BANDS?" => Loop(LoopCmd::Bands),
    b"LOOP EV?" => Loop(LoopCmd::Ev),
    b"LOOP READY?" => Loop(LoopCmd::Ready),
    b"LOOP CLEAR" => Loop(LoopCmd::Clear),
    b"XE" => Screen(ScreenCmd::PushFault),
    b"SCREEN 0" => Screen(ScreenCmd::TestScreen(0)),
    b"SCREEN 2" => Screen(ScreenCmd::TestScreen(2)),
    b"NOTE?" => Screen(ScreenCmd::NoteQuery),
    b"FOCUS?" => Screen(ScreenCmd::FocusQuery),
    b"GENUI?" => Screen(ScreenCmd::GenUiQuery),
    b"REF?" => Screen(ScreenCmd::RefQuery),
    b"CALIB?" => Screen(ScreenCmd::CalibQuery),
    b"SHOT?" => Screen(ScreenCmd::Shot(0)),
    b"FRAME?" => Screen(ScreenCmd::Frame),
    b"SCREENSHOT" => Screen(ScreenCmd::Screenshot(ShotTarget::Usb)),
    b"SCREENSHOT FLASH" => Screen(ScreenCmd::Screenshot(ShotTarget::Flash)),
    b"PIX? 76784" => Screen(ScreenCmd::Pixels(76784)),
    b"XW 4 2 99 N" => Screen(ScreenCmd::BusWriteTest(BusWriteTest {
        dset: 4, frames: 2, seed: 99, mode: XwMode::Neighbours,
    })),
    b"SHOT? 10" => Screen(ScreenCmd::Shot(10)),
    b"SCPI *IDN?" => Scpi(b"*IDN?"),
};

#[cfg(feature = "debug-cmds")]
const KEYS_AND_SELFCAL: &[Taken] = taken! {
    b"KEY AUTO" => Keys(KeyCmd::Press(scope_core::key::Key::Auto)),
    b"KEY AUTO HOLD 1" => Keys(KeyCmd::Hold(scope_core::key::Key::Auto, 1)),
    b"KEY AUTO hold 10000" => Keys(KeyCmd::Hold(scope_core::key::Key::Auto, 10000)),
    b"ACQ" => Keys(KeyCmd::Acquire(None)),
    b"ACQ 34" => Keys(KeyCmd::Acquire(Some(34))),
    b"MEAS? 2" => Keys(KeyCmd::Measure(ChannelId::Ch2)),
    b"FFT?" => Keys(KeyCmd::FftQuery),
    b"FFT 0" => Keys(KeyCmd::Fft(false)),
    b"FFT 1" => Keys(KeyCmd::Fft(true)),
    b"FFT 1 FLAT 2 1 3 4095 A 7 0 1 3000 131071" => Keys(KeyCmd::FftView(Fft {
        on: true, window: Window::FlatTop, source: Source::Ch2, zoom: 3, start_bin: 4095,
        mode: Mode::Average, avg_k: 7, unit: Unit::Db, marker: true, ref_code: 3000, gain: 131_071,
        ..
    })),
    b"SETUP?" => Keys(KeyCmd::SetupQuery(SetupPart::User)),
    b"SETUP2?" => Keys(KeyCmd::SetupQuery(SetupPart::Overlay)),
    b"SETUP3?" => Keys(KeyCmd::SetupQuery(SetupPart::Held)),
    b"SETUP ALL?" => Keys(KeyCmd::SetupQuery(SetupPart::All)),
    b"SLOT?" => Keys(KeyCmd::SlotQuery),
    b"SLOT CLR 1" => Keys(KeyCmd::SlotClear(0)),
    b"SLOT CLR 8" => Keys(KeyCmd::SlotClear(7)),
    b"SCAL CLEAR" => Selfcal(SelfcalCmd::Clear),
    b"SCAL?" => Selfcal(SelfcalCmd::Query(None)),
    b"SCAL? 2 mi" => Selfcal(SelfcalCmd::Query(Some(CellQuery { ch: ChannelId::Ch2, cell: scope_core::selfcal::Cell::Mid }))),
    b"SCAL SET 2 15 LO -4096" => Selfcal(SelfcalCmd::Set {
        ch: ChannelId::Ch2, range: 15, end: scope_core::selfcal::Cell::Lo, code: -4096,
    }),
    b"SCAL HALF? 1 4" => Selfcal(SelfcalCmd::HalfProbe { ch: ChannelId::Ch1, range: 4 }),
    b"SCAL HALF? 2 13 sweep" => Selfcal(SelfcalCmd::HalfSweep { ch: ChannelId::Ch2, range: 13 }),
    b"SCAL GAIN 1" => Selfcal(SelfcalCmd::HalfGain { ch: ChannelId::Ch1 }),
    b"SCAL TRIM 2" => Selfcal(SelfcalCmd::HalfTrim { ch: ChannelId::Ch2 }),
    b"FE?" => Selfcal(SelfcalCmd::FeQuery),
    b"PHASE?" => Selfcal(SelfcalCmd::PhaseQuery),
    b"PHASE SCAN" => Selfcal(SelfcalCmd::PhaseScan),
    b"PHASE LOG? 21" => Selfcal(SelfcalCmd::PhaseLog(21)),
    b"PHASE 63" => Selfcal(SelfcalCmd::PhaseSet(63)),
};

#[cfg(feature = "debug-cmds")]
const TAKE_RUN_AND_RECORD: &[Taken] = taken! {
    b"SHADOW" => TakeRun(TakeRunCmd::Start(None)),
    b"SHADOW DEFER 2" => TakeRun(TakeRunCmd::Defer(DeferMode::Overdue)),
    b"SHADOW SPREAD 3000" => TakeRun(TakeRunCmd::Spread(3000)),
    b"SHADOW SPREAD 99999" => TakeRun(TakeRunCmd::Spread(99_999)),
    b"SHADOW CHAIN" => TakeRun(TakeRunCmd::Chain(None)),
    b"SHADOW CHAIN 0" => TakeRun(TakeRunCmd::Chain(Some(false))),
    b"SHADOW CHAIN 1" => TakeRun(TakeRunCmd::Chain(Some(true))),
    b"SHADOW DEPTH 0" => TakeRun(TakeRunCmd::Depth(0)),
    b"SHADOW DEPTH 8192" => TakeRun(TakeRunCmd::Depth(8192)),
    b"SHADOW DEPTH 16384" => TakeRun(TakeRunCmd::Depth(16384)),
    b"SHADOW LOOP 0" => TakeRun(TakeRunCmd::Loop(TakeLoop::Off)),
    b"SHADOW LOOP 1" => TakeRun(TakeRunCmd::Loop(TakeLoop::On(None))),
    b"SHADOW LOOP END" => TakeRun(TakeRunCmd::LoopEnd),
    b"SHADOW LOOP?" => TakeRun(TakeRunCmd::LoopQuery),
    b"DECODE?" => TakeRun(TakeRunCmd::DecodeQuery),
    b"MASK?" => TakeRun(TakeRunCmd::MaskQuery),
    b"ETS?" => TakeRun(TakeRunCmd::EtsQuery),
    b"SHADOW LOOP FFT 8 1 HANN" => TakeRun(TakeRunCmd::Loop(TakeLoop::On(Some(FftRequest {
        take: FftTake { size: FftSize::K8, source: FftSource::Ch1 }, window: Window::Hann, raw: false,
    })))),
    b"SHADOW FFT 16 2 FLAT RAW" => TakeRun(TakeRunCmd::Start(Some(FftRequest {
        take: FftTake { size: FftSize::K16, source: FftSource::Ch2 }, window: Window::FlatTop, raw: true,
    }))),
    b"SHADOW?" => TakeRun(TakeRunCmd::Query),
    b"SHADOWM? 2" => TakeRun(TakeRunCmd::Meas(ChannelId::Ch2)),
    b"SHADOWM? 1 stats 1" => TakeRun(TakeRunCmd::MeasStats { ch: ChannelId::Ch1, page: 1 }),
    b"RDUMP? 1 H" => Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Header }),
    b"RDUMP? 2 W" => Record(RecordCmd::Dump { lane: ChannelId::Ch2, what: Dump::Written }),
    b"RDUMP? 1 R 511" => Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Record(511) }),
    b"RDUMP? 2 D 0" => Record(RecordCmd::Dump { lane: ChannelId::Ch2, what: Dump::Display(0) }),
    b"RTAKE? 1 1" => Record(RecordCmd::Takes { lanes: [true, false], reps: 1 }),
    b"RTAKE? 2 4" => Record(RecordCmd::Takes { lanes: [false, true], reps: 4 }),
    b"RTAKE? 12 2" => Record(RecordCmd::Takes { lanes: [true, true], reps: 2 }),
    b"SREAD? 2047 31" => Flash(FlashCmd::SectorRead { sector: 2047, page: 31 }),
    b"SHADOWF?" => Pages(PageCmd::Spectrum(None)),
    b"SHADOWF? 9" => Pages(PageCmd::Spectrum(Some(9))),
    b"SHADOWS? 29" => Pages(PageCmd::Spans(29)),
    b"SHADOWR? 127" => Pages(PageCmd::Raw(127)),
    b"SHADOWC? 29" => Pages(PageCmd::Seen(29)),
};

const RESCUE_REFUSED: &[Refused] = &[
    (b"NOPE", b"ERR unknown command"),
    (b"id?", b"ERR unknown command"),
    (b"ID? ", b"ERR unknown command"),
    (b"RELOAD C", b"ERR unknown command"),
    (b"S1CRC? 100", b"ERR S1CRC? <hex addr> <hex len> [<hex crc>]"),
    (b"S1CRC? 0 100 ", b"ERR S1CRC? <hex addr> <hex len> [<hex crc>]"),
    (b"S1CRC? 0 100 1 2", b"ERR S1CRC? <hex addr> <hex len> [<hex crc>]"),
    (b"S1CRC? 0 100 123456789", b"ERR S1CRC? <hex addr> <hex len> [<hex crc>]"),
    (b"S1E xyz", b"ERR S1E <hex addr>"),
    (b"S1E ", b"ERR S1E <hex addr>"),
    (b"S1W 100", b"ERR S1W <hex addr> <2..256 hex digits>"),
    (b"S1W 100 ", b"ERR S1W <hex addr> <2..256 hex digits>"),
    (b"S1W 100 123", b"ERR S1W <hex addr> <2..256 hex digits>"),
    (b"S1W 100 zz", b"ERR S1W <hex addr> <2..256 hex digits>"),
];

#[cfg(feature = "debug-cmds")]
const GEN_ERR: &[u8] = b"ERR GEN OFF | GEN <SIN|SQU|RAMP|PULS|ARB0..15|FILE1..8> \
<Hz[.dddddd]> <mVpp> [<offset mV> [<ohm>|HZ]] [SYM=<permille>] \
[DUTY=<permille> RISE=<ns> FALL=<ns>]";
#[cfg(feature = "debug-cmds")]
const GEN_MOD_ERR: &[u8] = b"ERR GEN MOD? | GEN MOD OFF | \
GEN MOD SWEEP <stop Hz> <time ms> [LIN|LOG] | GEN MOD AM <depth 0.1%> <rate 0.1Hz> | \
GEN MOD FM <dev Hz> <rate 0.1Hz> | GEN MOD BURST <cycles> <period us|MANUAL> | GEN TRIG";

#[cfg(feature = "debug-cmds")]
const DEBUG_REFUSED: &[Refused] = &[
    (b"BAT FORCE 0", b"ERR BAT FORCE <1..5000 mV>|OFF"),
    (b"BAT FORCE 5001", b"ERR BAT FORCE <1..5000 mV>|OFF"),
    (b"DMMPWR 2", b"ERR DMMPWR <0|1>"),
    (b"GENZ 4097", b"ERR GENZ <-4096..4096>"),
    (b"GEN MOD", GEN_MOD_ERR),
    (b"GEN MOD ", GEN_MOD_ERR),
    (b"GEN MOD XX", GEN_MOD_ERR),
    (b"GEN MODX", GEN_ERR),
    (b"GEN MOD?X", GEN_ERR),
    (b"GEN SIN", GEN_ERR),
    (b"SLEEPTEST 601", b"ERR SLEEPTEST <delay s 0..600>"),
    (b"REG? 256", b"ERR register 0..255"),
    (b"REG 1", b"ERR REG <0..255> <0..65535>"),
    (b"REG 256 1", b"ERR REG <0..255> <0..65535>"),
    (b"REG 1 65536", b"ERR REG <0..255> <0..65535>"),
    (b"DSET 5", b"ERR DSET <0|6..10>"),
    (b"DSET 11", b"ERR DSET <0|6..10>"),
    (b"XR 0", b"ERR XR <1..250000>"),
    (b"XR 250001", b"ERR XR <1..250000>"),
    (b"SCREEN 200", b"ERR screen number"),
    (b"SCREENSHOT X", b"ERR SCREENSHOT [FLASH]"),
    (b"FRAME? 1", b"ERR FRAME? takes no argument"),
    (b"PIX? 76785", b"ERR pixel 0..76784"),
    (b"XW 3 1", b"ERR XW <dset 4..10> <frames 1..2> [<seed>] [N|D]"),
    (b"KEY NOPE", b"ERR key name"),
    (b"KEY NOPE HOLD 5", b"ERR key name"),
    (b"KEY AUTO HOLD 0", b"ERR HOLD <1..10000 ms>"),
    (b"KEY AUTO HOLD 10001", b"ERR HOLD <1..10000 ms>"),
    (b"KEY AUTO HOLD x", b"ERR HOLD <1..10000 ms>"),
    (b"ACQ 35", b"ERR timebase 0..34"),
    (b"MEAS? 3", b"ERR channel 1..2"),
    (
        b"FFT 1 HANN",
        b"ERR FFT 1 <RECT|HANN|FLAT> <1|2|3> <ss> <zoom> <start> <N|A|M> <k> <lin> <mark> <ref> \
<gain>",
    ),
    (b"SLOT CLR 0", b"ERR SLOT CLR 1..8"),
    (b"SLOT CLR 9", b"ERR SLOT CLR 1..8"),
    (b"SCAL? 3 LO", b"ERR SCAL? <1|2> <LO|HI|BW|AD|MI>"),
    (b"SCAL SET 1 9 AD 1", b"ERR SCAL SET <1|2> <range 0..15> <LO|HI|BW|MI> <code -4096..4096>"),
    (b"SCAL GAIN 3", b"ERR SCAL GAIN <1|2>"),
    (b"SCAL TRIM 0", b"ERR SCAL TRIM <1|2>"),
    (b"PHASE LOG? 22", b"ERR page 0..21"),
    (b"PHASE 64", b"ERR PHASE <0..63>|SCAN"),
    (b"SHADOW DEPTH 4096", b"ERR SHADOW DEPTH <0|8192|16384>"),
    (b"SHADOW DEPTH 24576", b"ERR SHADOW DEPTH <0|8192|16384>"),
    (b"SHADOW FFT 4 1 HANN", b"ERR SHADOW FFT <8|16> <1|2> <RECT|HANN|FLAT> [RAW]"),
    (b"SHADOWM? 3", b"ERR unknown command"),
    (b"SHADOWM? 1 stats 2", b"ERR unknown command"),
    (b"SHADOWM? 1 stats 1 1", b"ERR unknown command"),
    (b"RDUMP? 1 R 512", b"ERR RDUMP? <1|2> H|W|R <p>|D <p>"),
    (b"RDUMP? 1 H 0", b"ERR RDUMP? <1|2> H|W|R <p>|D <p>"),
    (b"RTAKE? 1 5", b"ERR RTAKE? <1|2|12> <1..4>"),
    (b"SREAD? 2048 0", b"ERR SREAD? <0..2047> <0..31>"),
    (b"SHADOWF? 10", b"ERR page 0..9"),
    (b"SHADOWS? 30", b"ERR page 0..29"),
    (b"SHADOWR? 128", b"ERR page 0..127"),
    (b"SHADOWC? 30", b"ERR page 0..29"),
    (b"BL 1001", b"ERR duty 0..1000"),
    (b"SHOT? 11", b"ERR pace 0..10 us"),
    (b"SCAL HALF? 1 3", b"ERR SCAL HALF? <1|2> <range 4..13> [SWEEP]"),
    (b"SCAL HALF? 1 4 SWEEP 1", b"ERR SCAL HALF? <1|2> <range 4..13> [SWEEP]"),
    (b"SHADOW DEFER", b"ERR SHADOW DEFER <0|1|2>"),
    (b"SHADOW DEFER 3", b"ERR SHADOW DEFER <0|1|2>"),
    (b"SHADOW SPREAD 2999", b"ERR SHADOW SPREAD [3000..99999]"),
    (b"SHADOW CHAIN 2", b"ERR SHADOW CHAIN [0|1]"),
    (b"SHADOW LOOP FFT 8 1 HANN RAW", b"ERR SHADOW LOOP FFT <8|16> <1|2> <RECT|HANN|FLAT>"),
];

const TAKEN: &[&[Taken]] = &[
    RESCUE,
    #[cfg(feature = "debug-cmds")]
    DEVICE_AND_PROBE,
    #[cfg(feature = "debug-cmds")]
    LOOP_AND_SCREEN,
    #[cfg(feature = "debug-cmds")]
    KEYS_AND_SELFCAL,
    #[cfg(feature = "debug-cmds")]
    TAKE_RUN_AND_RECORD,
];
const REFUSED: &[&[Refused]] = &[
    RESCUE_REFUSED,
    #[cfg(feature = "debug-cmds")]
    DEBUG_REFUSED,
];

/// The words whose action is the reply itself.
const REPLIES: &[Refused] =
    &[(b"ID?", concat!("ID Re:OWON HDS307S ", env!("CARGO_PKG_VERSION")).as_bytes())];

fn text(line: impl AsRef<[u8]>) -> std::string::String {
    std::string::String::from_utf8_lossy(line.as_ref()).into_owned()
}

#[test]
fn every_word_gives_its_action() {
    for (line, is_wanted) in TAKEN.iter().copied().flatten() {
        assert!(is_wanted(&parse(line)), "{}", text(line));
    }
}

#[test]
fn every_wrong_argument_gives_its_error_text() {
    for (line, want) in REFUSED.iter().copied().flatten().chain(REPLIES) {
        let Action::Reply(got) = parse(line) else { panic!("{}: no reply", text(line)) };
        assert_eq!(text(got.as_bytes()), text(want) + "\r\n", "{}", text(line));
    }
}

/// Each grammar row has a line that it takes (a row that only refuses: none) and, with an error
/// text, a line that gets this text.
#[test]
fn every_row_is_tested() {
    let taken = || TAKEN.iter().copied().flatten().map(|t| t.0).chain(REPLIES.iter().map(|r| r.0));
    for (key, whole_line, err) in grammar_rows() {
        let refuses_only = matches!(key, b"SCREENSHOT" | b"FRAME?") && !whole_line;
        assert!(
            refuses_only || taken().any(|l| if whole_line { l == key } else { l.starts_with(key) }),
            "no line for {}",
            text(key)
        );
        assert!(
            err.is_empty()
                || REFUSED.iter().copied().flatten().any(|r| r.0.starts_with(key) && r.1 == err),
            "no refused line for {}",
            text(key)
        );
    }
}
