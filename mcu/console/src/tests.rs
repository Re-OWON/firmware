//! Host tests: cargo test -p console --target x86_64-unknown-linux-gnu
extern crate std;
use super::*;
use scope_core::channel::ChannelId;
use scope_core::fft::{Fft, FftRequest, Mode, Source, Unit, Window};
use scope_core::selfcal::Cell;
use scope_core::take::DeferMode;
use scope_core::take::{FftSize, FftSource, FftTake};
use scope_core::take_loop_args::TakeLoop;
use std::vec::Vec;

fn cause(word: u32) -> std::string::String {
    let mut s = std::string::String::new();
    resetcause::write_cause(&mut s, word).unwrap();
    s
}

/// A `GEN` shape as one number per word (SIN 0, SQU 1, RAMP 2, PULS 3, ARB0.. 4.., BITS0.. 20..,
/// FILE1.. 32..), then symmetry, duty, rise and fall, the default where the shape has none.
/// The load of a `GEN` setting in ohm, 0 = High Z (the number the command line carries).
fn load_ohm(g: &scope_core::gen::Gen) -> u16 {
    match g.load {
        scope_core::gen::Load::HighZ => 0,
        scope_core::gen::Load::Ohm(r) => r,
    }
}

fn shape_row(s: scope_core::gen::Shape) -> (u8, u16, u16, u32, u32) {
    use scope_core::gen::{Arb, Shape};
    match s {
        Shape::Sine => (0, 500, 500, 0, 0),
        Shape::Square { duty } => (1, 500, duty, 0, 0),
        Shape::Ramp { symmetry } => (2, symmetry, 500, 0, 0),
        Shape::Pulse { duty, rise_ns, fall_ns } => (3, 500, duty, rise_ns, fall_ns),
        Shape::Arb(a) => (4 + Arb::ALL.iter().position(|&b| b == a).unwrap() as u8, 500, 500, 0, 0),
        Shape::Bits(p) => (20 + p, 500, 500, 0, 0),
        Shape::File(n) => (31 + n, 500, 500, 0, 0),
        Shape::Dc => panic!("no GEN word gives DC"),
    }
}

#[test]
fn reset_cause_names() {
    assert_eq!(cause(0), "-");
    assert_eq!(cause(1 << 26 | 1 << 29), "pin+fwdgt");
    assert_eq!(cause(1 << 27 | 1 << 26), "por+pin");
    assert_eq!(cause(app::flashwin::POWER_ON_RESET), "por");
    assert_eq!(cause(1 << 28), "sw");
    assert_eq!(cause(1 << 30), "wwdgt");
    assert_eq!(cause(1 << 31), "lp");
    // IRC40K bits and RSTFC are not causes
    assert_eq!(cause(0b11 | 1 << 24), "-");
    assert_eq!(cause(0xFFFF_FFFF), "por+pin+sw+fwdgt+wwdgt+lp");
}

/// Feed one line (terminated by `end`) and return the action of its terminator; bytes before it must return None.
fn line<'c>(c: &'c mut Console, text: &[u8], end: u8) -> Action<'c> {
    for &b in text {
        assert!(matches!(c.feed(b), Action::None), "byte before the end returned an action");
    }
    c.feed(end)
}

impl ReplyText for Action<'_> {
    fn write(self, out: &mut Line) {
        match self {
            Action::Reply(l) => out.say(l),
            _ => panic!("not a reply"),
        }
    }
}

fn reply_text(r: impl ReplyText) -> Vec<u8> {
    let mut l = Line::new();
    l.say(r);
    l.as_bytes().to_vec()
}

/// The FFT view's source number 4 is both channels.
#[test]
fn fft_view_source_4_is_both_channels() {
    let mut c = Console::new();
    for end in *b"\r\n" {
        assert!(matches!(
            line(&mut c, b"FFT 1 HANN 4 0 0 0 N 0 0 0 0 3853", end),
            Action::Keys(KeyCmd::FftView(Fft { source: Source::Both { next_ch2: false }, .. }))
        ));
    }
}

#[test]
fn every_command_maps_to_its_action() {
    let mut c = Console::new();
    for end in *b"\r\n" {
        assert!(matches!(line(&mut c, b"FLAG?", end), Action::Device(DeviceCmd::Flag)));
        assert!(matches!(line(&mut c, b"FPGA?", end), Action::Probe(ProbeCmd::FpgaRead)));
        assert!(matches!(line(&mut c, b"BAT?", end), Action::Device(DeviceCmd::Battery)));
        assert!(matches!(
            line(&mut c, b"BAT FORCE 3100", end),
            Action::Device(DeviceCmd::BatteryForce(Some(3100)))
        ));
        assert!(matches!(
            line(&mut c, b"BAT FORCE OFF", end),
            Action::Device(DeviceCmd::BatteryForce(None))
        ));
        assert!(matches!(line(&mut c, b"BAT FORCE 0", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"BAT FORCE 9000", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"KEY?", end), Action::Device(DeviceCmd::Keypad)));
        assert!(matches!(line(&mut c, b"DMA?", end), Action::Probe(ProbeCmd::DmaRead)));
        assert!(matches!(line(&mut c, b"UP?", end), Action::Device(DeviceCmd::Uptime)));
        // HANG (cleanup2): exactly the bare word; no argument form, no query form (a typo never starts a hang)
        assert!(matches!(line(&mut c, b"HANG", end), Action::Device(DeviceCmd::Hang)));
        for other in [&b"HANG 5"[..], b"HANG?", b"HANGX", b"hang", b" HANG"] {
            assert!(
                !matches!(line(&mut c, other, end), Action::Device(DeviceCmd::Hang)),
                "{other:?} parsed as HANG"
            );
        }
        assert!(matches!(line(&mut c, b"LOOP?", end), Action::Loop(LoopCmd::Stat)));
        assert!(matches!(line(&mut c, b"LOOP BINS?", end), Action::Loop(LoopCmd::Bins)));
        assert!(matches!(line(&mut c, b"LOOP STEPS?", end), Action::Loop(LoopCmd::Steps)));
        assert!(matches!(line(&mut c, b"LOOP NS?", end), Action::Loop(LoopCmd::Ns)));
        assert!(matches!(
            line(&mut c, b"RDUMP? 1 H", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Header })
        ));
        assert!(matches!(
            line(&mut c, b"RDUMP? 2 W", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch2, what: Dump::Written })
        ));
        assert!(matches!(
            line(&mut c, b"RDUMP? 2 R 127", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch2, what: Dump::Record(127) })
        ));
        assert!(matches!(
            line(&mut c, b"RDUMP? 1 D 0", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Display(0) })
        ));
        // deep-depth pages of a 32K / 64K record (128 codes each); 512 = past the 64K record
        assert!(matches!(
            line(&mut c, b"RDUMP? 1 R 255", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Record(255) })
        ));
        assert!(matches!(
            line(&mut c, b"RDUMP? 1 R 511", end),
            Action::Record(RecordCmd::Dump { lane: ChannelId::Ch1, what: Dump::Record(511) })
        ));
        for bad in [
            &b"RDUMP? 3 H"[..],
            b"RDUMP? 1 R 512",
            b"RDUMP? 1 H 0",
            b"RDUMP? 1 R",
            b"RDUMP? 1 X 0",
            b"RDUMP? 1 D 0 0",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        // SREAD?: sector 0..2047 x page 0..31, read-only
        assert!(matches!(
            line(&mut c, b"SREAD? 0 0", end),
            Action::Flash(FlashCmd::SectorRead { sector: 0, page: 0 })
        ));
        assert!(matches!(
            line(&mut c, b"SREAD? 2047 31", end),
            Action::Flash(FlashCmd::SectorRead { sector: 2047, page: 31 })
        ));
        assert!(matches!(
            line(&mut c, b"SREAD?  12   5", end),
            Action::Flash(FlashCmd::SectorRead { sector: 12, page: 5 })
        ));
        for bad in [
            &b"SREAD? 2048 0"[..],
            b"SREAD? 0 32",
            b"SREAD? 0",
            b"SREAD? 0 0 0",
            b"SREAD? x 0",
            b"SREAD? -1 0",
            b"SREAD? 0 1x",
            b"SREAD? 100000 0",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"LOOP SUMS?", end), Action::Loop(LoopCmd::Sums)));
        assert!(matches!(line(&mut c, b"LOOP STAGES?", end), Action::Loop(LoopCmd::Stages)));
        assert!(matches!(line(&mut c, b"LOOP SWEEP?", end), Action::Loop(LoopCmd::Sweep)));
        assert!(matches!(line(&mut c, b"LOOP BANDS?", end), Action::Loop(LoopCmd::Bands)));
        assert!(matches!(line(&mut c, b"LOOP EV?", end), Action::Loop(LoopCmd::Ev)));
        assert!(matches!(line(&mut c, b"LOOP READY?", end), Action::Loop(LoopCmd::Ready)));
        assert!(matches!(line(&mut c, b"LOOP CLEAR", end), Action::Loop(LoopCmd::Clear)));
        assert!(matches!(line(&mut c, b"ARM", end), Action::Device(DeviceCmd::Arm(true))));
        assert!(matches!(line(&mut c, b"DISARM", end), Action::Device(DeviceCmd::Arm(false))));
        assert!(matches!(line(&mut c, b"REBOOT", end), Action::Device(DeviceCmd::Reboot)));
        assert!(matches!(line(&mut c, b"SHOT?", end), Action::Screen(ScreenCmd::Shot(0))));
        assert!(matches!(line(&mut c, b"SHOT? 10", end), Action::Screen(ScreenCmd::Shot(10))));
        assert!(matches!(line(&mut c, b"FRAME?", end), Action::Screen(ScreenCmd::Frame)));
        assert!(matches!(
            line(&mut c, b"SCREENSHOT", end),
            Action::Screen(ScreenCmd::Screenshot(ShotTarget::Usb))
        ));
        assert!(matches!(
            line(&mut c, b"SCREENSHOT FLASH", end),
            Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash))
        ));
        assert!(matches!(
            line(&mut c, b"PIX? 76784", end),
            Action::Screen(ScreenCmd::Pixels(76784))
        ));
        assert!(matches!(
            line(&mut c, b"BL 1000", end),
            Action::Device(DeviceCmd::Backlight(1000))
        ));
        {
            assert!(matches!(
                line(&mut c, b"SLEEPTEST 15", end),
                Action::Device(DeviceCmd::SleepTest(15))
            ));
            assert!(matches!(
                line(&mut c, b"SLEEPTEST 0", end),
                Action::Device(DeviceCmd::SleepTest(0))
            ));
            assert!(!matches!(line(&mut c, b"SLEEPTEST 601", end), Action::Device(_)));
            assert!(!matches!(line(&mut c, b"SLEEPTEST x", end), Action::Device(_)));
        }
        assert!(matches!(line(&mut c, b"ACQ", end), Action::Keys(KeyCmd::Acquire(None))));
        assert!(matches!(line(&mut c, b"SCAL CLEAR", end), Action::Selfcal(SelfcalCmd::Clear)));
        assert!(matches!(line(&mut c, b"SCAL?", end), Action::Selfcal(SelfcalCmd::Query(None))));
        assert!(matches!(
            line(&mut c, b"SCAL? 1 LO", end),
            Action::Selfcal(SelfcalCmd::Query(Some(CellQuery {
                ch: ChannelId::Ch1,
                cell: Cell::Lo
            })))
        ));
        assert!(matches!(
            line(&mut c, b"SCAL? 2 hi", end),
            Action::Selfcal(SelfcalCmd::Query(Some(CellQuery {
                ch: ChannelId::Ch2,
                cell: Cell::Hi
            })))
        ));
        assert!(matches!(
            line(&mut c, b"SCAL HALF? 1 10", end),
            Action::Selfcal(SelfcalCmd::HalfProbe { ch: ChannelId::Ch1, range: 10 })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL GAIN 1", end),
            Action::Selfcal(SelfcalCmd::HalfGain { ch: ChannelId::Ch1 })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL GAIN 2", end),
            Action::Selfcal(SelfcalCmd::HalfGain { ch: ChannelId::Ch2 })
        ));
        for bad in
            [&b"SCAL GAIN 0"[..], b"SCAL GAIN 3", b"SCAL GAIN", b"SCAL GAIN 1 1", b"SCAL GAIN? 1"]
        {
            assert!(!matches!(line(&mut c, bad, end), Action::Selfcal(_)));
        }
        assert!(matches!(
            line(&mut c, b"SCAL TRIM 1", end),
            Action::Selfcal(SelfcalCmd::HalfTrim { ch: ChannelId::Ch1 })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL TRIM 2", end),
            Action::Selfcal(SelfcalCmd::HalfTrim { ch: ChannelId::Ch2 })
        ));
        for bad in
            [&b"SCAL TRIM 0"[..], b"SCAL TRIM 3", b"SCAL TRIM", b"SCAL TRIM 1 1", b"SCAL TRIM? 1"]
        {
            assert!(!matches!(line(&mut c, bad, end), Action::Selfcal(_)));
        }
        assert!(matches!(
            line(&mut c, b"SCAL HALF? 2 4", end),
            Action::Selfcal(SelfcalCmd::HalfProbe { ch: ChannelId::Ch2, range: 4 })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL HALF? 2 10 SWEEP", end),
            Action::Selfcal(SelfcalCmd::HalfSweep { ch: ChannelId::Ch2, range: 10 })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL HALF? 1 4 sweep", end),
            Action::Selfcal(SelfcalCmd::HalfSweep { ch: ChannelId::Ch1, range: 4 })
        ));
        for bad in [
            &b"SCAL HALF? 2 14"[..],
            b"SCAL HALF? 1 9 SWEEP x",
            b"SCAL HALF? 1 9 SWEEPS",
            b"SCAL HALF? 2 3",
            b"SCAL HALF? 3 9",
            b"SCAL HALF? 1",
            b"SCAL HALF? 1 9 x",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"SCAL? 3 LO", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"SCAL? 1 MID", end), Action::Reply(_)));
        // The 20 MHz limit cell (selfcal::BW_CELL = 2)
        assert!(matches!(
            line(&mut c, b"SCAL? 1 BW", end),
            Action::Selfcal(SelfcalCmd::Query(Some(CellQuery {
                ch: ChannelId::Ch1,
                cell: Cell::Bw
            })))
        ));
        // The ADC halves (selfcal::HALF_CELL = 3): query only
        assert!(matches!(
            line(&mut c, b"SCAL? 2 AD", end),
            Action::Selfcal(SelfcalCmd::Query(Some(CellQuery {
                ch: ChannelId::Ch2,
                cell: Cell::Half
            })))
        ));
        assert!(!matches!(line(&mut c, b"SCAL SET 2 4 AD 1", end), Action::Selfcal(_)));
        assert!(matches!(
            line(&mut c, b"SCAL SET 2 4 bw -3", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch2,
                range: 4,
                end: Cell::Bw,
                code: -3
            })
        ));
        // SCAL SET <1|2> <range> <LO|HI> <code>
        assert!(matches!(
            line(&mut c, b"SCAL SET 1 9 HI -4", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch1,
                range: 9,
                end: Cell::Hi,
                code: -4
            })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL SET 1 9 HI 4", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch1,
                range: 9,
                end: Cell::Hi,
                code: 4
            })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL SET 1 9 HI +4", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch1,
                range: 9,
                end: Cell::Hi,
                code: 4
            })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL SET 2 4 lo 0", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch2,
                range: 4,
                end: Cell::Lo,
                code: 0
            })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL SET 2 15 LO -4096", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch2,
                range: 15,
                end: Cell::Lo,
                code: -4096
            })
        ));
        assert!(matches!(
            line(&mut c, b"SCAL SET 1  9  HI  -0", end),
            Action::Selfcal(SelfcalCmd::Set {
                ch: ChannelId::Ch1,
                range: 9,
                end: Cell::Hi,
                code: 0
            })
        ));
        for bad in [
            &b"SCAL SET"[..],
            b"SCAL SET ",
            b"SCAL SET 1 9 HI",
            b"SCAL SET 3 9 HI 0",
            b"SCAL SET 0 9 HI 0",
            b"SCAL SET 1 16 HI 0",
            b"SCAL SET 1 9 MID 0",
            b"SCAL SET 1 9 1 0",
            b"SCAL SET 1 9 HI 4097",
            b"SCAL SET 1 9 HI -4097",
            b"SCAL SET 1 9 HI -",
            b"SCAL SET 1 9 HI --1",
            b"SCAL SET 1 9 HI 1.5",
            b"SCAL SET 1 9 HI 0 0",
            b"SCAL SET 1 -9 HI 0",
            b"SCAL SET 1 9 HI 99999",
        ] {
            let a = line(&mut c, bad, end);
            assert!(matches!(a, Action::Reply(_)), "{}", core::str::from_utf8(bad).unwrap());
            if bad.starts_with(b"SCAL SET ") {
                assert!(
                    reply_text(a).starts_with(b"ERR SCAL SET"),
                    "{}",
                    core::str::from_utf8(bad).unwrap()
                );
            }
        }
        assert!(matches!(line(&mut c, b"ACQ 16", end), Action::Keys(KeyCmd::Acquire(Some(16)))));
        assert!(matches!(line(&mut c, b"ACQ 35", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"MEAS? 2", end),
            Action::Keys(KeyCmd::Measure(ChannelId::Ch2))
        ));
        assert!(matches!(line(&mut c, b"MEAS? 3", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"MEAS? 0", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"FFT 1", end), Action::Keys(KeyCmd::Fft(true))));
        assert!(matches!(line(&mut c, b"FFT 0", end), Action::Keys(KeyCmd::Fft(false))));
        assert!(
            matches!(line(&mut c, b"FFT?", end), Action::Keys(KeyCmd::FftQuery)),
            "MCU FFT view query (main replies fft_query_reply)"
        );
        let v = Fft {
            on: true,
            window: Window::FlatTop,
            source: Source::Ch2,
            size: scope_core::fft::Size::K4,
            zoom: 3,
            start_bin: 4095,
            mode: Mode::Average,
            avg_k: 7,
            unit: Unit::Db,
            marker: true,
            ref_code: 3000,
            gain: 131071,
            peaks: false,
        };
        assert!(
            matches!(line(&mut c, b"FFT 1 FLAT 2 1 3 4095 A 7 0 1 3000 131071", end), Action::Keys(KeyCmd::FftView(g)) if g == v)
        );
        assert!(
            matches!(
                line(&mut c, b"FFT 1 HANN 3 0 0 0 N 0 0 0 0 3853", end),
                Action::Keys(KeyCmd::FftView(Fft { source: Source::Math, .. }))
            ),
            "source 3 = Math"
        );
        assert!(matches!(
            line(&mut c, b"FFT 1 RECT 1 0 0 0 M 0 1 0 0 0", end),
            Action::Keys(KeyCmd::FftView(Fft {
                window: Window::Rect,
                source: Source::Ch1,
                mode: Mode::MaxHold,
                unit: Unit::Linear,
                marker: false,
                gain: 0,
                ..
            }))
        ));
        // FFT view size: size code 0 = 8K, 4 = 16K (start up to 8191), 5 rejected
        assert!(matches!(
            line(&mut c, b"FFT 1 HANN 1 0 0 0 N 0 0 0 0 3853", end),
            Action::Keys(KeyCmd::FftView(Fft { size: scope_core::fft::Size::K8, .. }))
        ));
        assert!(matches!(
            line(&mut c, b"FFT 1 HANN 1 4 0 8191 N 0 0 0 0 3853", end),
            Action::Keys(KeyCmd::FftView(Fft {
                size: scope_core::fft::Size::K16,
                start_bin: 8191,
                ..
            }))
        ));
        for bad in [
            &b"FFT 1 HANN 1 0 0 0 N 0 0 0 0"[..],
            b"FFT 1 HANN 1 0 0 0 N 0 0 0 0 3853 9",
            b"FFT 1 HANN 5 0 0 0 N 0 0 0 0 3853",
            b"FFT 1 HANN 0 0 0 0 N 0 0 0 0 3853",
            b"FFT 1 HANN 1 5 0 0 N 0 0 0 0 3853",
            b"FFT 1 HANN 1 0 4 0 N 0 0 0 0 3853",
            b"FFT 1 HANN 1 0 0 8192 N 0 0 0 0 3853",
            b"FFT 1 HANN 1 0 0 0 X 0 0 0 0 3853",
            b"FFT 1 HANN 1 0 0 0 N 8 0 0 0 3853",
            b"FFT 1 HANN 1 0 0 0 N 0 2 0 0 3853",
            b"FFT 1 HANN 1 0 0 0 N 0 0 2 0 3853",
            b"FFT 1 HANN 1 0 0 0 N 0 0 0 4096 3853",
            b"FFT 1 HANN 1 0 0 0 N 0 0 0 0 131072",
            b"FFT 1 BLACK 1 0 0 0 N 0 0 0 0 3853",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{}",
                core::str::from_utf8(bad).unwrap()
            );
        }
        assert!(matches!(line(&mut c, b"SHADOW", end), Action::TakeRun(TakeRunCmd::Start(None))));
        assert!(matches!(
            line(&mut c, b"SHADOW DEPTH 16384", end),
            Action::TakeRun(TakeRunCmd::Depth(16384))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW DEPTH 0", end),
            Action::TakeRun(TakeRunCmd::Depth(0))
        ));
        assert!(matches!(line(&mut c, b"SHADOW DEPTH 8000", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"SHADOW DEFER 0", end),
            Action::TakeRun(TakeRunCmd::Defer(DeferMode::Off))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW DEFER 1", end),
            Action::TakeRun(TakeRunCmd::Defer(DeferMode::Wanted))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW DEFER 2", end),
            Action::TakeRun(TakeRunCmd::Defer(DeferMode::Overdue))
        ));
        assert!(matches!(line(&mut c, b"SHADOW DEFER 3", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"SHADOW SPREAD 3000", end),
            Action::TakeRun(TakeRunCmd::Spread(3000))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW SPREAD 12000", end),
            Action::TakeRun(TakeRunCmd::Spread(12000))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW CHAIN", end),
            Action::TakeRun(TakeRunCmd::Chain(None))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW CHAIN 0", end),
            Action::TakeRun(TakeRunCmd::Chain(Some(false)))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW CHAIN 1", end),
            Action::TakeRun(TakeRunCmd::Chain(Some(true)))
        ));
        for bad in [&b"SHADOW CHAIN 2"[..], b"SHADOW CHAIN x", b"SHADOW CHAIN "].into_iter() {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{}",
                core::str::from_utf8(bad).unwrap()
            );
        }
        for bad in [
            &b"SHADOW SPREAD 2999"[..],
            b"SHADOW SPREAD 100000",
            b"SHADOW SPREAD x",
            b"SHADOW SPREAD ",
        ]
        .into_iter()
        {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{}",
                core::str::from_utf8(bad).unwrap()
            );
        }
        assert!(matches!(
            line(&mut c, b"SHADOW FFT 16 2 FLAT", end),
            Action::TakeRun(TakeRunCmd::Start(Some(FftRequest {
                take: FftTake { size: FftSize::K16, source: FftSource::Ch2 },
                window: Window::FlatTop,
                raw: false
            })))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW FFT 8 1 HANN", end),
            Action::TakeRun(TakeRunCmd::Start(Some(FftRequest {
                take: FftTake { size: FftSize::K8, source: FftSource::Ch1 },
                window: Window::Hann,
                raw: false
            })))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW FFT 8 2 RECT RAW", end),
            Action::TakeRun(TakeRunCmd::Start(Some(FftRequest {
                take: FftTake { size: FftSize::K8, source: FftSource::Ch2 },
                window: Window::Rect,
                raw: true
            })))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW LOOP 0", end),
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::Off))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW LOOP 1", end),
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::On(None)))
        ));
        assert!(matches!(
            line(&mut c, b"SHADOW LOOP?", end),
            Action::TakeRun(TakeRunCmd::LoopQuery)
        ));
        assert!(matches!(line(&mut c, b"DECODE?", end), Action::Held(HeldCmd::Decode)));
        assert!(matches!(line(&mut c, b"MASK?", end), Action::Held(HeldCmd::Mask)));
        assert!(matches!(line(&mut c, b"ETS?", end), Action::Held(HeldCmd::Ets)));
        assert!(matches!(
            line(&mut c, b"SHADOW LOOP END", end),
            Action::TakeRun(TakeRunCmd::LoopEnd)
        ));
        assert!(matches!(line(&mut c, b"SHADOW LOOP ENDX", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"SHADOW LOOP FFT 8 1 FLAT", end),
            Action::TakeRun(TakeRunCmd::Loop(TakeLoop::On(Some(FftRequest {
                take: FftTake { size: FftSize::K8, source: FftSource::Ch1 },
                window: Window::FlatTop,
                raw: false
            }))))
        ));
        for bad in [&b"SHADOW LOOP 2"[..], b"SHADOW LOOP FFT 8 1 RECT RAW", b"SHADOW LOOP FFT 8 1"]
        {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"SHADOWR? 63", end), Action::Pages(PageCmd::Raw(63))));
        assert!(matches!(line(&mut c, b"SHADOWR? 127", end), Action::Pages(PageCmd::Raw(127))));
        assert!(matches!(line(&mut c, b"SHADOWR? 128", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"SHADOW FFT 16 1 HANN RAW", end),
            Action::TakeRun(TakeRunCmd::Start(Some(FftRequest {
                take: FftTake { size: FftSize::K16, source: FftSource::Ch1 },
                window: Window::Hann,
                raw: true
            })))
        ));
        for bad in [
            &b"SHADOW FFT 4 1 HANN"[..],
            b"SHADOW FFT 8 3 HANN",
            b"SHADOW FFT 8 1 BLACK",
            b"SHADOW FFT 8 1",
            b"SHADOW FFT 8 1 RECT X",
            b"SHADOW FFT 8 1 HANN RAW X",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"SHADOWF?", end), Action::Pages(PageCmd::Spectrum(None))));
        assert!(matches!(
            line(&mut c, b"SHADOWF? 9", end),
            Action::Pages(PageCmd::Spectrum(Some(9)))
        ));
        assert!(matches!(line(&mut c, b"SHADOWF? 10", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"SHADOWC? 29", end), Action::Pages(PageCmd::Seen(29))));
        assert!(matches!(line(&mut c, b"SHADOWC? 30", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"SHADOWC?", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"RTAKE? 12 4", end),
            Action::Record(RecordCmd::Takes { lanes: [true, true], reps: 4 })
        ));
        assert!(matches!(
            line(&mut c, b"RTAKE? 2 1", end),
            Action::Record(RecordCmd::Takes { lanes: [false, true], reps: 1 })
        ));
        for bad in [&b"RTAKE? 3 1"[..], b"RTAKE? 1 5", b"RTAKE? 1 0", b"RTAKE? 1", b"RTAKE? 1 2 3"]
        {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"FE?", end), Action::Selfcal(SelfcalCmd::FeQuery)));
        for (word, part) in [
            (&b"SETUP?"[..], SetupPart::User),
            (b"SETUP2?", SetupPart::Overlay),
            (b"SETUP3?", SetupPart::Held),
        ] {
            let action = line(&mut c, word, end);
            assert!(matches!(action, Action::Keys(KeyCmd::SetupQuery(p)) if p == part));
        }
        assert!(matches!(line(&mut c, b"SLOT?", end), Action::Keys(KeyCmd::SlotQuery)));
        assert!(matches!(line(&mut c, b"SLOT CLR 8", end), Action::Keys(KeyCmd::SlotClear(7))));
        for bad in [&b"SLOT CLR 0"[..], b"SLOT CLR 9", b"SLOT CLR", b"SLOT CLR x"] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{:?}",
                core::str::from_utf8(bad)
            );
        }
        assert!(matches!(line(&mut c, b"PHASE?", end), Action::Selfcal(SelfcalCmd::PhaseQuery)));
        assert!(matches!(line(&mut c, b"REF?", end), Action::Screen(ScreenCmd::RefQuery)));
        assert!(matches!(line(&mut c, b"CALIB?", end), Action::Screen(ScreenCmd::CalibQuery)));
        assert!(matches!(line(&mut c, b"NOTE?", end), Action::Screen(ScreenCmd::NoteQuery)));
        assert!(!matches!(line(&mut c, b"NOTE", end), Action::Screen(ScreenCmd::NoteQuery)));
        assert!(matches!(line(&mut c, b"FOCUS?", end), Action::Screen(ScreenCmd::FocusQuery)));
        assert!(!matches!(line(&mut c, b"FOCUS", end), Action::Screen(ScreenCmd::FocusQuery)));
        assert!(matches!(line(&mut c, b"GENUI?", end), Action::Screen(ScreenCmd::GenUiQuery)));
        assert!(!matches!(line(&mut c, b"GENUI", end), Action::Screen(ScreenCmd::GenUiQuery)));
        assert!(matches!(line(&mut c, b"REF", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"PHASE SCAN", end), Action::Selfcal(SelfcalCmd::PhaseScan)));
        assert!(matches!(
            line(&mut c, b"PHASE LOG? 3", end),
            Action::Selfcal(SelfcalCmd::PhaseLog(3))
        ));
        assert!(!matches!(
            line(&mut c, b"PHASE LOG? 4", end),
            Action::Selfcal(SelfcalCmd::PhaseLog(_))
        ));
        // PHASE DEFER is gone (an error reply now)
        assert!(matches!(line(&mut c, b"PHASE DEFER 8000", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"PHASE 0", end), Action::Selfcal(SelfcalCmd::PhaseSet(0))));
        assert!(matches!(
            line(&mut c, b"PHASE 63", end),
            Action::Selfcal(SelfcalCmd::PhaseSet(63))
        ));
        assert!(matches!(line(&mut c, b"PHASE 64", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"PHASE x", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"FFT 2", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"REG? 190", end), Action::Probe(ProbeCmd::RegRead(190))));
        assert!(matches!(line(&mut c, b"REG? 256", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"REG 18 1", end),
            Action::Probe(ProbeCmd::RegWrite { register: 18, value: 1 })
        ));
        assert!(matches!(line(&mut c, b"REG 18 65536", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"REG 18", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"GENZ -15", end), Action::Device(DeviceCmd::GenTrim(-15))));
        assert!(matches!(
            line(&mut c, b"GENZ 4096", end),
            Action::Device(DeviceCmd::GenTrim(4096))
        ));
        assert!(matches!(line(&mut c, b"GENZ 0", end), Action::Device(DeviceCmd::GenTrim(0))));
        assert!(matches!(line(&mut c, b"GEN OFF", end), Action::Device(DeviceCmd::Gen(None))));
        assert!(matches!(line(&mut c, b"GEN?", end), Action::Device(DeviceCmd::GenQuery)));
        for bad in [&b"GEN?x"[..], b"GEN? ", b"GEN ?", b"gen?"] {
            assert!(
                !matches!(line(&mut c, bad, end), Action::Device(DeviceCmd::GenQuery)),
                "{}",
                core::str::from_utf8(bad).unwrap()
            );
        }
        let g = |s: &[u8], c: &mut Console| match line(c, s, end) {
            Action::Device(DeviceCmd::Gen(Some(g))) => Some((
                shape_row(g.shape).0,
                (g.f_uhz / 1_000_000) as u32,
                g.ampl_mv,
                g.offset_mv,
                load_ohm(&g),
            )),
            _ => None,
        };
        assert_eq!(g(b"GEN SIN 1000 1000 0 HZ", &mut c), Some((0, 1000, 1000, 0, 0)));
        assert_eq!(g(b"GEN SQU 30000000 500", &mut c), Some((1, 30_000_000, 500, 0, 50)));
        assert_eq!(g(b"GEN PULS 1 20 -250 1000", &mut c), Some((3, 1, 20, -250, 1000)));
        assert_eq!(g(b"GEN RAMP 5 100 7 10000", &mut c), Some((2, 5, 100, 7, 10_000)));
        assert_eq!(g(b"GEN ARB15 5 100", &mut c), Some((19, 5, 100, 0, 50)));
        assert_eq!((g(b"GEN ARB16 5 100", &mut c), g(b"GEN ARB 5 100", &mut c)), (None, None));
        // The file slots FILE1..FILE8 (ARB<n> stays the built-in arb n)
        assert_eq!(g(b"GEN FILE1 5 100", &mut c), Some((32, 5, 100, 0, 50)));
        assert_eq!(g(b"GEN FILE8 1000 3300 0 HZ", &mut c), Some((39, 1000, 3300, 0, 0)));
        for bad in [
            &b"GEN FILE0 5 100"[..],
            b"GEN FILE9 5 100",
            b"GEN FILE 5 100",
            b"GEN FILE-1 5 100",
            b"GEN FILE10 5 100",
            b"GEN FILE1x 5 100",
        ] {
            assert_eq!(g(bad, &mut c), None, "{}", core::str::from_utf8(bad).unwrap());
        }
        // decode test bit patterns (hidden stimulus): BITS<p>, p < PATTERNS.len() = 5
        assert_eq!(g(b"GEN BITS0 100 1000", &mut c), Some((20, 100, 1000, 0, 50)));
        assert_eq!(g(b"GEN BITS4 1000 3300 0 HZ", &mut c), Some((24, 1000, 3300, 0, 0)));
        assert_eq!(
            (
                g(b"GEN BITS5 100 1000", &mut c),
                g(b"GEN BITS 100 1000", &mut c),
                g(b"GEN BITS-1 100 1000", &mut c)
            ),
            (None, None, None)
        );
        // Fractional Hz (<= 6 decimals, micro-Hz) and the shape parameters (SYM / DUTY / RISE / FALL)
        let full = |s: &[u8], c: &mut Console| match line(c, s, end) {
            Action::Device(DeviceCmd::Gen(Some(g))) => Some((
                shape_row(g.shape).0,
                g.f_uhz,
                shape_row(g.shape).1,
                shape_row(g.shape).2,
                shape_row(g.shape).3,
                shape_row(g.shape).4,
                g.offset_mv,
                load_ohm(&g),
            )),
            _ => None,
        };
        assert_eq!(full(b"GEN SIN 1.5 100", &mut c), Some((0, 1_500_000, 500, 500, 0, 0, 0, 50)));
        assert_eq!(
            full(b"GEN SIN 1.000001 100 0 HZ", &mut c),
            Some((0, 1_000_001, 500, 500, 0, 0, 0, 0))
        );
        assert_eq!(
            full(b"GEN SIN 30000000.000000 100", &mut c),
            Some((0, 30_000_000_000_000, 500, 500, 0, 0, 0, 50))
        );
        assert_eq!(
            full(b"GEN SIN 12.34 100", &mut c),
            Some((0, 12_340_000, 500, 500, 0, 0, 0, 50))
        );
        assert_eq!(
            full(b"GEN RAMP 5 100 0 50 SYM=250", &mut c),
            Some((2, 5_000_000, 250, 500, 0, 0, 0, 50))
        );
        assert_eq!(
            full(b"GEN RAMP 5 100 SYM=0", &mut c),
            Some((2, 5_000_000, 0, 500, 0, 0, 0, 50))
        );
        assert_eq!(
            full(b"GEN PULS 1.5 20 -250 HZ DUTY=300 RISE=40 FALL=100", &mut c),
            Some((3, 1_500_000, 500, 300, 40, 100, -250, 0))
        );
        assert_eq!(
            full(b"GEN PULS 1 20 0 50 FALL=7", &mut c),
            Some((3, 1_000_000, 500, 500, 0, 7, 0, 50))
        );
        for bad in [
            &b"GEN SIN 0.999999 1"[..],
            b"GEN SIN 30000000.000001 1",
            b"GEN SIN 1.1234567 1",
            b"GEN SIN 1. 1",
            b"GEN SIN .5 1",
            b"GEN SIN 1.5x 1",
            b"GEN SIN 1,5 1",
            b"GEN SIN -1 1",
            b"GEN SIN 1 1 0 HZ SYM=1",
            b"GEN RAMP 1 1 0 50 DUTY=1",
            b"GEN RAMP 1 1 SYM=1001",
            b"GEN RAMP 1 1 SYM=1 SYM=2",
            b"GEN RAMP 1 1 SYM",
            b"GEN PULS 1 1 DUTY=1001",
            b"GEN PULS 1 1 RISE=1000000001",
            b"GEN PULS 1 1 SYM=1",
            b"GEN PULS 1 1 DUTY=1 0",
            b"GEN PULS 1 1 0 50 HZ",
            b"GEN PULS 1 1 FALL=-1",
            b"GEN SQU 1 1 0 50 DUTY=500",
        ] {
            assert_eq!(full(bad, &mut c), None, "{}", core::str::from_utf8(bad).unwrap());
        }
        for bad in [
            &b"GEN TRI 1 1"[..],
            b"GEN SIN 0 1",
            b"GEN SIN 30000001 1",
            b"GEN SIN 1",
            b"GEN SIN 1 1 0 0",
            b"GEN SIN 1 1 0 HZ x",
            b"GEN SIN 1 20001",
        ] {
            assert_eq!(g(bad, &mut c), None, "{}", core::str::from_utf8(bad).unwrap());
        }
        // GEN MOD / GEN TRIG (integers: AM depth in 0.1 %, rates in 0.1 Hz)
        let m = |s: &[u8], c: &mut Console| match line(c, s, end) {
            Action::Device(DeviceCmd::GenMod(m)) => Some(m),
            _ => None,
        };
        assert_eq!(m(b"GEN MOD?", &mut c), Some(None));
        assert!(matches!(line(&mut c, b"GEN TRIG", end), Action::Device(DeviceCmd::GenTrig)));
        assert_eq!(m(b"GEN MOD OFF", &mut c), Some(Some(GenModCmd::Off)));
        assert_eq!(
            m(b"GEN MOD SWEEP 5000 2500", &mut c),
            Some(Some(GenModCmd::Sweep { stop_hz: 5000, time_ms: 2500, log: false }))
        );
        assert_eq!(
            m(b"GEN MOD SWEEP 30000000 1 LIN", &mut c),
            Some(Some(GenModCmd::Sweep { stop_hz: 30_000_000, time_ms: 1, log: false }))
        );
        assert_eq!(
            m(b"GEN MOD SWEEP 1 100000 LOG", &mut c),
            Some(Some(GenModCmd::Sweep { stop_hz: 1, time_ms: 100_000, log: true }))
        );
        assert_eq!(
            m(b"GEN MOD AM 500 10", &mut c),
            Some(Some(GenModCmd::Am { depth_pm: 500, rate_dhz: 10 }))
        );
        assert_eq!(
            m(b"GEN MOD AM 0 1", &mut c),
            Some(Some(GenModCmd::Am { depth_pm: 0, rate_dhz: 1 }))
        );
        assert_eq!(
            m(b"GEN MOD AM 1000 200000", &mut c),
            Some(Some(GenModCmd::Am { depth_pm: 1000, rate_dhz: 200_000 }))
        );
        assert_eq!(
            m(b"GEN MOD FM 2000 25", &mut c),
            Some(Some(GenModCmd::Fm { dev_hz: 2000, rate_dhz: 25 }))
        );
        assert_eq!(
            m(b"GEN MOD BURST 3 20000", &mut c),
            Some(Some(GenModCmd::Burst { cycles: 3, period_us: Some(20_000) }))
        );
        assert_eq!(
            m(b"GEN MOD BURST 65535 MANUAL", &mut c),
            Some(Some(GenModCmd::Burst { cycles: 65535, period_us: None }))
        );
        for bad in [
            &b"GEN MOD"[..],
            b"GEN MOD ",
            b"GEN MOD ON",
            b"GEN MOD OFF 1",
            b"GEN MOD?x",
            b"GEN MOD SWEEP",
            b"GEN MOD SWEEP 5000",
            b"GEN MOD SWEEP 0 1000",
            b"GEN MOD SWEEP 30000001 1000",
            b"GEN MOD SWEEP 5000 0",
            b"GEN MOD SWEEP 5000 100001",
            b"GEN MOD SWEEP 5000 1000 LOGX",
            b"GEN MOD SWEEP 5000 1000 LIN 1",
            b"GEN MOD AM 1001 10",
            b"GEN MOD AM 500 0",
            b"GEN MOD AM 500 200001",
            b"GEN MOD AM 500",
            b"GEN MOD AM 5.5 10",
            b"GEN MOD AM -1 10",
            b"GEN MOD FM 0 10",
            b"GEN MOD FM 1000",
            b"GEN MOD FM 30000001 10",
            b"GEN MOD FM 1000 0",
            b"GEN MOD BURST 0 100",
            b"GEN MOD BURST 65536 100",
            b"GEN MOD BURST 3",
            b"GEN MOD BURST 3 0",
            b"GEN MOD BURST 3 34359739",
            b"GEN MOD BURST 3 MANUAL 1",
            b"GEN TRIG 1",
        ] {
            assert!(
                matches!(line(&mut c, bad, end), Action::Reply(_)),
                "{}",
                core::str::from_utf8(bad).unwrap()
            );
        }
        assert!(matches!(line(&mut c, b"GENZ 4097", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"GENZ --1", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"GENZ -", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"S1ID?", end), Action::Flash(FlashCmd::Spi1Id)));
        assert!(matches!(
            line(&mut c, b"RELOAD", end),
            Action::Flash(FlashCmd::Reload(fpgamap::image::Target::A))
        ));
        assert!(matches!(
            line(&mut c, b"RELOAD A", end),
            Action::Flash(FlashCmd::Reload(fpgamap::image::Target::A))
        ));
        assert!(matches!(
            line(&mut c, b"RELOAD B", end),
            Action::Flash(FlashCmd::Reload(fpgamap::image::Target::B))
        ));
        assert!(matches!(line(&mut c, b"RELOAD C", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"SLOT", end), Action::Reply(_)), "SLOT retired");
        assert!(matches!(
            line(&mut c, b"S1CRC? 100000 B5425", end),
            Action::Flash(FlashCmd::Spi1Crc { addr: 0x100000, len: 0xB5425, expected: None })
        ));
        assert!(matches!(line(&mut c, b"S1CRC? 100000", end), Action::Reply(_)));
        assert!(matches!(
            line(&mut c, b"S1E 1f0000", end),
            Action::Flash(FlashCmd::Spi1Erase(0x1F0000))
        ));
        assert!(matches!(line(&mut c, b"S1E 123456789", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"S1W 100000 0", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"S1W 100000 zz", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"S1W 100000", end), Action::Reply(_)));
        assert!(matches!(line(&mut c, b"SCREEN 3", end), Action::Screen(ScreenCmd::TestScreen(3))));
        assert!(matches!(
            line(&mut c, b"KEY f4", end),
            Action::Keys(KeyCmd::Press(scope_core::key::Key::F4))
        ));
        assert!(matches!(
            line(&mut c, b"KEY SYSTEM", end),
            Action::Keys(KeyCmd::Press(scope_core::key::Key::System))
        ));
        assert!(matches!(
            line(&mut c, b"KEY RIGHT HOLD 3000", end),
            Action::Keys(KeyCmd::Hold(scope_core::key::Key::Right, 3000))
        ));
        assert!(matches!(
            line(&mut c, b"KEY right hold 10000", end),
            Action::Keys(KeyCmd::Hold(scope_core::key::Key::Right, 10000))
        ));
        assert_eq!(
            reply_text(line(&mut c, b"KEY RIGHT HOLD 10001", end)),
            b"ERR HOLD <1..10000 ms>\r\n"
        );
        assert_eq!(
            reply_text(line(&mut c, b"KEY RIGHT HOLD 0", end)),
            b"ERR HOLD <1..10000 ms>\r\n"
        );
        assert_eq!(reply_text(line(&mut c, b"KEY RIGHT HOLD", end)), b"ERR key name\r\n");
        assert_eq!(
            reply_text(line(&mut c, b"KEY RIGHT HOLD x", end)),
            b"ERR HOLD <1..10000 ms>\r\n"
        );
        assert_eq!(reply_text(line(&mut c, b"KEY F5 HOLD 100", end)), b"ERR key name\r\n");
        assert!(line(&mut c, b"ID?", end).is_reply_starting(b"ID Re:OWON HDS307S "));
        assert!(matches!(line(&mut c, b"STAT?", end), Action::Device(DeviceCmd::Stat)));
    }
    // CR LF: the LF is an empty line = no action
    assert!(matches!(line(&mut c, b"UP?", b'\r'), Action::Device(DeviceCmd::Uptime)));
    assert!(matches!(line(&mut c, b"DMM?", b'\r'), Action::Device(DeviceCmd::DmmRead)));
    assert!(matches!(line(&mut c, b"DMMUI?", b'\r'), Action::Device(DeviceCmd::DmmUi)));
    assert!(!matches!(line(&mut c, b"DMMUI", b'\r'), Action::Device(DeviceCmd::DmmUi)));
    // DMMTX, DMMPAT, S1BUS? and the query form of SHADOW SPREAD had no user and are gone: unknown in every build
    for gone in [
        &b"DMMTX cc"[..],
        b"DMMTX 5",
        b"DMMTX",
        b"DMMPAT 7",
        b"DMMPAT",
        b"S1BUS? 500",
        b"S1BUS?",
        b"SHADOW SPREAD",
    ] {
        assert_eq!(
            reply_text(line(&mut c, gone, b'\r')),
            b"ERR unknown command\r\n",
            "{}",
            core::str::from_utf8(gone).unwrap()
        );
    }
    assert!(matches!(line(&mut c, b"DMMPWR 1", b'\r'), Action::Device(DeviceCmd::DmmPwr(true))));
    assert!(matches!(line(&mut c, b"DMMPWR 0", b'\r'), Action::Device(DeviceCmd::DmmPwr(false))));
    assert!(line(&mut c, b"DMMPWR 2", b'\r').is_reply_starting(b"ERR DMMPWR"));
    assert!(matches!(c.feed(b'\n'), Action::None));
}

#[test]
fn numeric_arguments_are_range_checked() {
    let mut c = Console::new();
    let screens = ui::screens::ALL.len();
    let last = std::format!("SCREEN {}", screens - 1);
    assert!(
        matches!(line(&mut c, last.as_bytes(), b'\n'), Action::Screen(ScreenCmd::TestScreen(n)) if n == screens - 1)
    );
    let over = std::format!("SCREEN {screens}");
    assert_eq!(reply_text(line(&mut c, over.as_bytes(), b'\n')), b"ERR screen number\r\n");
    assert_eq!(reply_text(line(&mut c, b"SHOT? 11", b'\n')), b"ERR pace 0..10 us\r\n");
    assert_eq!(reply_text(line(&mut c, b"FRAME? x", b'\n')), b"ERR FRAME? takes no argument\r\n");
    assert_eq!(reply_text(line(&mut c, b"FRAME?1", b'\n')), b"ERR FRAME? takes no argument\r\n");
    for bad in [&b"SCREENSHOT USB"[..], b"SCREENSHOT FLASH 1", b"SCREENSHOTFLASH", b"SCREENSHOT "] {
        assert_eq!(
            reply_text(line(&mut c, bad, b'\n')),
            b"ERR SCREENSHOT [FLASH]\r\n",
            "{:?}",
            core::str::from_utf8(bad)
        );
    }
    assert_eq!(reply_text(line(&mut c, b"PIX? 76785", b'\n')), b"ERR pixel 0..76784\r\n");
    assert_eq!(reply_text(line(&mut c, b"BL 1001", b'\n')), b"ERR duty 0..1000\r\n");
    assert_eq!(reply_text(line(&mut c, b"BL x", b'\n')), b"ERR duty 0..1000\r\n");
    assert_eq!(reply_text(line(&mut c, b"KEY F5", b'\n')), b"ERR key name\r\n");
    assert_eq!(reply_text(line(&mut c, b"BL 99999999999", b'\n')), b"ERR duty 0..1000\r\n");
    // the one checked number parser: a value past u32 or a bound the old length cap implied is refused by its caller
    assert_eq!(reply_text(line(&mut c, b"PIX? 4294967295", b'\n')), b"ERR pixel 0..76784\r\n");
    assert_eq!(reply_text(line(&mut c, b"PIX? 4294967296", b'\n')), b"ERR pixel 0..76784\r\n");
    assert_eq!(
        reply_text(line(&mut c, b"SHADOW SPREAD 100000", b'\n')),
        b"ERR SHADOW SPREAD [3000..99999]\r\n"
    );
    assert_eq!(reply_text(line(&mut c, b"SHADOW CHAIN 2", b'\n')), b"ERR SHADOW CHAIN [0|1]\r\n");
    assert_eq!(reply_text(line(&mut c, b"GENZ -4097", b'\n')), b"ERR GENZ <-4096..4096>\r\n");
    assert!(matches!(
        line(&mut c, b"GENZ -4096", b'\n'),
        Action::Device(DeviceCmd::GenTrim(-4096))
    ));
    assert!(matches!(
        line(&mut c, b"SHADOW DEFER 2", b'\n'),
        Action::TakeRun(TakeRunCmd::Defer(DeferMode::Overdue))
    ));
    assert_eq!(reply_text(line(&mut c, b"SHADOW DEFER 3", b'\n')), b"ERR SHADOW DEFER <0|1|2>\r\n");
    assert!(matches!(
        line(&mut c, b"SHADOWM? 2", b'\n'),
        Action::TakeRun(TakeRunCmd::Meas(ChannelId::Ch2))
    ));
    assert!(matches!(
        line(&mut c, b"SHADOWM? 1 stats 1", b'\n'),
        Action::TakeRun(TakeRunCmd::MeasStats { ch: ChannelId::Ch1, page: 1 })
    ));
}

#[test]
fn unknown_and_overlong_lines_are_refused_and_the_next_line_parses() {
    let mut c = Console::new();
    assert!(line(&mut c, b"NOPE", b'\n').is_reply_starting(b"ERR"));
    let long = [b'A'; LINE_MAX + 5];
    assert_eq!(reply_text(line(&mut c, &long, b'\n')), b"ERR line too long\r\n");
    assert!(matches!(line(&mut c, b"UP?", b'\n'), Action::Device(DeviceCmd::Uptime)));
}

#[test]
fn scpi_line_carries_its_message() {
    let mut c = Console::new();
    assert!(matches!(line(&mut c, b"SCPI *IDN?", b'\n'), Action::Scpi(b"*IDN?")));
}

#[test]
fn a_waiting_scpi_message_ends_with_the_next_byte_line_or_terminal() {
    let mut c = Console::new();
    assert_eq!(c.waiting_message(), None);
    line(&mut c, b"SCPI *IDN?", b'\r');
    assert_eq!(c.waiting_message(), Some(&b"*IDN?"[..]));
    c.feed(b'S');
    assert_eq!(c.waiting_message(), None);
    line(&mut c, b"CPI :A?", b'\n');
    assert_eq!(c.waiting_message(), Some(&b":A?"[..]));
    c.feed(b'\n');
    assert_eq!(c.waiting_message(), None);
    line(&mut c, b"SCPI :B?", b'\n');
    assert!(c.link(true));
    assert_eq!(c.waiting_message(), None);
}

trait ReplyStart {
    #[expect(
        clippy::wrong_self_convention,
        reason = "the test-only helper trait is a predicate on the reply bytes and consumes the reference it is implemented for; it is not a std conversion method"
    )]
    fn is_reply_starting(self, prefix: &[u8]) -> bool;
}

impl ReplyStart for Action<'_> {
    fn is_reply_starting(self, prefix: &[u8]) -> bool {
        matches!(self, Action::Reply(l) if l.as_bytes().starts_with(prefix))
    }
}

#[test]
fn s1w_payload_decodes_a_half_page_and_refuses_more() {
    let mut c = Console::new();
    let mut text = b"S1W 1000ff ".to_vec();
    let want: Vec<u8> = (0..S1W_MAX as u8).map(|b| b.wrapping_mul(2).wrapping_add(0x81)).collect();
    for b in &want {
        text.extend_from_slice(std::format!("{b:02X}").as_bytes());
    }
    let written = |a: Action<'_>| match a {
        Action::Flash(FlashCmd::Spi1Write { addr, data }) => {
            (addr, data.decode(&mut [0; S1W_MAX]).to_vec())
        }
        _ => panic!("not an S1W"),
    };
    assert_eq!(written(line(&mut c, &text, b'\n')), (0x1000FF, want));
    // One byte more than S1W_MAX: refused, not truncated.
    text.extend_from_slice(b"00");
    assert!(line(&mut c, &text, b'\n').is_reply_starting(b"ERR S1W"));
    assert_eq!(written(line(&mut c, b"S1W 10 a5", b'\r')), (0x10, std::vec![0xA5]));
}

#[test]
fn cut_reply_still_ends_the_line() {
    // SCAL? idle with a long trace: the last "\r\n" did not fit, the host waited for a line end
    let mut l = Line::new();
    assert!(write!(l, "{}", "x".repeat(LINE_CAP - 2)).is_ok() && !l.is_cut());
    assert!(write!(l, " 75106").is_err() && l.is_cut());
    assert!(write!(l, "\r\n").is_err());
    let b = l.as_bytes();
    assert_eq!(b.len(), LINE_CAP);
    assert!(b.ends_with(b"x~\r\n"));
    // a cut with room left keeps all written content
    let mut r = Line::new();
    assert!(
        write!(r, "{}", "z".repeat(100)).is_ok() && write!(r, "{}", "w".repeat(LINE_CAP)).is_err()
    );
    assert_eq!(r.as_bytes().len(), 100 + CUT_TAIL.len());
    // an exact fit is not cut
    let mut f = Line::new();
    assert!(write!(f, "{}\r\n", "y".repeat(LINE_CAP - 2)).is_ok() && !f.is_cut());
    assert_eq!(f.as_bytes().len(), LINE_CAP);
}

#[test]
fn xw_args() {
    let mut c = Console::new();
    let ok = |c: &mut Console, l: &[u8]| match line(c, l, b'\n') {
        Action::Screen(ScreenCmd::BusWriteTest(t)) => (t.dset, t.frames, t.seed, t.mode),
        a => panic!("{:?}", core::str::from_utf8(l).map(|_| matches!(a, Action::None))),
    };
    assert_eq!(ok(&mut c, b"XW 6 2"), (6, 2, 1, XwMode::Plain));
    assert_eq!(ok(&mut c, b"XW 7 1 77"), (7, 1, 77, XwMode::Plain));
    assert_eq!(ok(&mut c, b"XW 10 2 77 N"), (10, 2, 77, XwMode::Neighbours));
    assert_eq!(ok(&mut c, b"XW 6 2 77 D"), (6, 2, 77, XwMode::Dma));
    assert_eq!(ok(&mut c, b"XW 8 1 D"), (8, 1, 1, XwMode::Dma));
    assert!(matches!(line(&mut c, b"XE", b'\n'), Action::Screen(ScreenCmd::PushFault)));
    assert_eq!(ok(&mut c, b"XW 9 1 N"), (9, 1, 1, XwMode::Neighbours));
    // the settings below the write floor of DSET are no test setting either: the frames would run
    // at the floor
    for bad in [
        &b"XW 3 1"[..],
        b"XW 4 1",
        b"XW 5 1 N",
        b"XW 11 1",
        b"XW 6 0",
        b"XW 6 3",
        b"XW 6",
        b"XW 6 1 1 2",
        b"XW 6 1 N 5",
        b"XW 6 1 1 N N",
        b"XW 6 1 x",
        b"XW 6 1 N D",
        b"XW 6 1 D 5",
    ] {
        assert_eq!(
            reply_text(line(&mut c, bad, b'\n')),
            b"ERR XW <dset 6..10> <frames 1..2> [<seed>] [N|D]\r\n",
            "{:?}",
            core::str::from_utf8(bad)
        );
    }
}

/// The FPGA register file shared by reference (fpga-model Shared): the writes in order (the read-back registers
/// 0x60-0x65 of fpgamap::glass::readback); reads return 0.
type RecBus = fpga_model::Shared<()>;

/// The fw order of a read-back command (main.rs Shot / Pixels / XW arms, screenshot()): the busy check first, the
/// read-back (modelled by one 0x60 strobe) only when `ReadBack::admit` lets it run.
fn dispatch(
    c: &mut Console,
    text: &[u8],
    save: &fpgamap::glass::shot::Shot,
    bus: &RecBus,
) -> Option<Vec<u8>> {
    let a = line(c, text, b'\n');
    let Action::Screen(cmd) = a else { panic!("{text:?} is no screen command") };
    let ro = scope_core::readout::ReadOut::new();
    let _save = save.active().then(|| ro.claim(scope_core::readout::Holder::Shot).unwrap());
    let admitted = ReadBack::of(&cmd).unwrap().admit(&matching_image(), &ro);
    match admitted {
        Err(busy) => Some(reply_text(busy)),
        Ok(_) => {
            fpgamap::Bus::strobe_word(&mut { bus }, fpgamap::regs::SHOT_STROBE, 1);
            None
        }
    }
}

/// The state of an FPGA that runs this app's image.
fn matching_image() -> fpgamap::image::Loaded {
    let fpgamap::image::ImageId { id, map_rev: rev } = fpgamap::image::EXPECTED;
    let kind = Some(fpgamap::regs::image_kind::PRODUCT);
    fpgamap::image::Loaded::judge(1, id, Some((rev, 0)), kind)
}

/// 0x60 (read-back strobe) writes so far.
fn strobes(bus: &RecBus) -> usize {
    bus.borrow().writes().iter().filter(|w| w.0 == fpgamap::regs::addr::SHOT_STROBE).count()
}

#[test]
fn shot_busy_refuses_every_readback_while_a_flash_save_runs() {
    let mut c = Console::new();
    let bus = RecBus::with(());
    let mut save = fpgamap::glass::shot::Shot::new();
    save.start(0); // SCREENSHOT FLASH / Save > File > Image running until its last cluster
    assert!(save.active());
    assert_eq!(strobes(&bus), 0);
    for (cmd, busy) in [
        (&b"SCREENSHOT"[..], &b"ERR SCREENSHOT busy\r\n"[..]),
        (b"SCREENSHOT FLASH", b"ERR SCREENSHOT busy\r\n"),
        (b"SHOT?", b"ERR SHOT? busy\r\n"),
        (b"SHOT? 5", b"ERR SHOT? busy\r\n"),
        (b"PIX? 100", b"ERR PIX? busy\r\n"),
        (b"XW 6 1", b"ERR XW busy\r\n"),
        (b"FRAME?", b"ERR FRAME? busy\r\n"),
        (b"SCREEN 1", b"ERR SCREEN busy\r\n"),
    ] {
        assert_eq!(
            dispatch(&mut c, cmd, &save, &bus).as_deref(),
            Some(busy),
            "{:?}",
            core::str::from_utf8(cmd)
        );
    }
    assert_eq!(strobes(&bus), 0, "no 0x60 strobe while the save runs");
    // other commands are not gated
    let Action::Screen(note) = line(&mut c, b"NOTE?", b'\n') else { panic!() };
    assert!(ReadBack::of(&note).is_none());
    // the save ended: SCREENSHOT runs its own read-back
    save.abort();
    assert!(!save.active());
    assert_eq!(dispatch(&mut c, b"SCREENSHOT", &save, &bus), None);
    assert_eq!(strobes(&bus), 1);
    assert_eq!(dispatch(&mut c, b"XW 6 1", &save, &bus), None);
    assert_eq!(strobes(&bus), 2, "XW runs once the save has ended");
}

#[test]
fn xw_and_dset_take_the_same_write_setups() {
    let mut c = Console::new();
    let (lo, hi) = (crate::WRITE_DSET_MIN, crate::WRITE_DSET_MAX);
    for d in 1..=hi + 1 {
        let mut xw = Line::new();
        let mut dset = Line::new();
        write!(xw, "XW {d} 1").unwrap();
        write!(dset, "DSET {d}").unwrap();
        let xw = matches!(
            line(&mut c, xw.as_bytes(), b'\n'),
            Action::Screen(ScreenCmd::BusWriteTest(_))
        );
        let dset =
            matches!(line(&mut c, dset.as_bytes(), b'\n'), Action::Probe(ProbeCmd::WriteDset(_)));
        let taken = (lo..=hi).contains(&d);
        assert_eq!((xw, dset), (taken, taken), "setup {d}");
    }
    let mut range = Line::new();
    write!(range, "{lo}..{hi}").unwrap();
    let range = core::str::from_utf8(range.as_bytes()).unwrap();
    for bad in [&b"XW 99 1"[..], b"DSET 99"] {
        let usage = reply_text(line(&mut c, bad, b'\n'));
        assert!(core::str::from_utf8(&usage).unwrap().contains(range), "{usage:?}");
    }
}

#[test]
fn fft_query_reply_prints_the_label_values() {
    use scope_core::fft::{Fft, Peak};
    // 250 kSa/s (acq::Acq K4 tb 16 one channel), N 8192, zoom 2, peak bin 100 at -64 (one octave = -3.0 dB)
    // the console-only 8K view
    let f = Fft { on: true, zoom: 2, size: scope_core::fft::Size::K8, ..Fft::default() };
    let l = ui::fft_label::FftLabel::new(&f, 250_000_000, Some(Peak { bin: 100, code: -64 }));
    let a = fft_query_reply(l.as_ref());
    assert_eq!(
        reply_text(a),
        b"FFT hz_per_div 2604.167 start_hz 0.000 stop_hz 31250.000 peak_hz 3051.758 peak_db -3.0\r\n"
    );
    assert_eq!(reply_text(fft_query_reply(None)), b"FFT off\r\n");
    let none = ui::fft_label::FftLabel::new(&f, 250_000_000, None);
    assert!(reply_text(fft_query_reply(none.as_ref())).ends_with(b"peak_hz - peak_db -\r\n"));
}

#[test]
fn dset_xr_args() {
    let mut c = Console::new();
    for (l, d) in [(&b"DSET 0"[..], 0u8), (b"DSET 6", 6), (b"DSET 10", 10)] {
        assert!(matches!(line(&mut c, l, b'\n'), Action::Probe(ProbeCmd::WriteDset(x)) if x == d));
    }
    for bad in [&b"DSET 5"[..], b"DSET 11", b"DSET x"] {
        assert_eq!(reply_text(line(&mut c, bad, b'\n')), b"ERR DSET <0|6..10>\r\n");
    }
    assert!(matches!(
        line(&mut c, b"XR 250000", b'\n'),
        Action::Probe(ProbeCmd::BusReadTest(250_000))
    ));
    assert!(matches!(line(&mut c, b"XR 1", b'\n'), Action::Probe(ProbeCmd::BusReadTest(1))));
    for bad in [&b"XR 0"[..], b"XR 250001"] {
        assert_eq!(reply_text(line(&mut c, bad, b'\n')), b"ERR XR <1..250000>\r\n");
    }
    for bare in [&b"DSET"[..], b"XR"] {
        assert_eq!(reply_text(line(&mut c, bare, b'\n')), b"ERR unknown command\r\n");
    }
    let mut x = Line::new();
    assert!(
        write!(
            x,
            "XR n {} wrong {} be {:04x} b06 {:04x} us {} bus {:08x}/{:08x} first {} {:04x}\r\n",
            250_000u32,
            250_000u32,
            0xffffu16,
            0xffffu16,
            4_000_000_000u32,
            u32::MAX,
            u32::MAX,
            249_999u32,
            0xffffu16
        )
        .is_ok()
    );
}

/// The fw `screenshot` gate (fw/src/console_cmd/screen.rs) asks the arbiter's `Shot` holder and
/// `refusing(Shot)`. A CSV save holds `Csv`: `Shot` refuses it (readout::rule), so the flash target is busy, the USB target
/// (console read-back only, no Shot claim) is not.
#[test]
fn screenshot_usb_runs_during_a_csv_save_flash_is_busy() {
    use scope_core::readout::{Holder, ReadOut};
    let ro = ReadOut::new();
    let usb = ReadBack::Screenshot(ShotTarget::Usb);
    let flash = ReadBack::Screenshot(ShotTarget::Flash);
    let gate = |r: &ReadBack| r.admit(&matching_image(), &ro).err();
    assert!(gate(&usb).is_none() && gate(&flash).is_none(), "idle");
    let csv = ro.claim(Holder::Csv).unwrap();
    assert!(ro.refusing(Holder::Shot).is_some(), "the table: a CSV save refuses a Shot claim");
    assert!(gate(&usb).is_none(), "SCREENSHOT (USB) during a CSV save runs");
    assert_eq!(reply_text(gate(&flash).unwrap()), b"ERR SCREENSHOT busy\r\n");
    drop(csv);
    // a flash screenshot save holds Shot: both targets are busy
    let _shot = ro.claim(Holder::Shot).unwrap();
    assert_eq!(reply_text(gate(&usb).unwrap()), b"ERR SCREENSHOT busy\r\n");
    assert_eq!(reply_text(gate(&flash).unwrap()), b"ERR SCREENSHOT busy\r\n");
}

/// C28-7: a SCREENSHOT FLASH request the save refused after the gate let it through answers the gate's own busy line.
#[test]
fn screenshot_flash_refused_request_replies_the_gate_busy_line() {
    let flash = ReadBack::Screenshot(ShotTarget::Flash);
    assert_eq!(reply_text(Refusal::Busy(flash)), b"ERR SCREENSHOT busy\r\n");
    let ro = scope_core::readout::ReadOut::new();
    let _save = ro.claim(scope_core::readout::Holder::Shot).unwrap();
    assert_eq!(flash.admit(&matching_image(), &ro).err(), Some(Refusal::Busy(flash)));
}

/// A screenshot of a glass that a failed band push left part old (`SweepEnd::Cut`) is refused with
/// a line that says so, not the busy line: nothing is busy.
#[test]
fn screenshot_of_a_cut_glass_replies_that_the_screen_is_not_complete() {
    for target in [ShotTarget::Usb, ShotTarget::Flash] {
        assert_eq!(
            reply_text(Refusal::GlassCut(ReadBack::Screenshot(target))),
            b"ERR SCREENSHOT screen not complete, retry\r\n"
        );
    }
}

/// SHOT?, PIX? and SCREENSHOT on an image whose state is not Match (another id or map_rev, a missing or unknown image kind, no
/// ready word) answer at once with the XW wording and the image read; on the matching image they run, and the other
/// screen commands are never refused by it.
#[test]
fn screenshot_commands_are_refused_on_an_image_that_is_not_match() {
    use fpgamap::{
        image::{EXPECTED, ImageId, Loaded},
        regs::image_kind,
    };
    let mut c = Console::new();
    let image = |ready, id, map_rev, kind| Loaded::judge(ready, id, Some((map_rev, 0)), kind);
    let shot = |c: &mut Console, text: &[u8]| match line(c, text, b'\n') {
        Action::Screen(cmd) => cmd,
        _ => panic!("{text:?} is no screen command"),
    };
    let refusal = |cmd: &ScreenCmd, image: &Loaded| {
        let ro = scope_core::readout::ReadOut::new();
        ReadBack::of(cmd).unwrap().admit(image, &ro).err()
    };
    let ImageId { id, map_rev: rev } = EXPECTED;
    let ok = image(1, id, rev, Some(image_kind::PRODUCT));
    let wrong = [
        (
            image(1, id, rev, Some(4)),
            std::format!(
                "ERR SHOT? needs the fpga image 53c4 map_rev {rev}, read 53c4 map_rev {rev}\r\n"
            ),
        ),
        (
            image(1, id, rev, None),
            std::format!(
                "ERR SHOT? needs the fpga image 53c4 map_rev {rev}, read 53c4 map_rev {rev}\r\n"
            ),
        ),
        (
            image(1, 0x53c3, 0, None),
            std::format!(
                "ERR SHOT? needs the fpga image 53c4 map_rev {rev}, read 53c3 map_rev 0\r\n"
            ),
        ),
        (
            image(0, 0xffff, 0, None),
            std::format!(
                "ERR SHOT? needs the fpga image 53c4 map_rev {rev}, read ffff map_rev 0\r\n"
            ),
        ),
    ];
    for (word, text) in
        [("SHOT?", &b"SHOT?"[..]), ("PIX?", b"PIX? 100"), ("SCREENSHOT", b"SCREENSHOT")]
    {
        let cmd = shot(&mut c, text);
        assert!(refusal(&cmd, &ok).is_none(), "{word} on the matching image");
        for (bad, want) in &wrong {
            let got =
                reply_text(refusal(&cmd, bad).unwrap_or_else(|| panic!("{word} on {bad:?} ran")));
            assert_eq!(got, want.replace("SHOT?", word).as_bytes(), "{word}");
        }
    }
    for text in [&b"SCREEN 1"[..], b"FRAME?", b"XW 6 1"] {
        let cmd = shot(&mut c, text);
        assert!(refusal(&cmd, &wrong[2].0).is_none(), "{text:?} has its own gate");
    }
}

/// SHOT? / PIX? / XW claim `Holder::Shot` of the read-out arbiter, so every holder the table lets
/// refuse `Shot` (readout::rule: a Shot save, a CSV save) answers the busy reply, and none of the others does. Derived
/// from the table: a new refuser row is covered without a change here.
#[test]
fn readback_commands_are_refused_by_every_holder_that_refuses_shot() {
    use scope_core::readout::{HOLDERS, Holder, ReadOut, Rule, rule};
    let mut c = Console::new();
    let cmds = [
        (&b"SHOT?"[..], &b"ERR SHOT? busy\r\n"[..]),
        (b"SHOT? 5", b"ERR SHOT? busy\r\n"),
        (b"PIX? 100", b"ERR PIX? busy\r\n"),
        (b"XW 6 1", b"ERR XW busy\r\n"),
    ];
    fn readback_claim<'a>(
        cmd: &ScreenCmd,
        ro: &'a ReadOut,
    ) -> Result<Option<scope_core::readout::Claim<'a>>, Refusal> {
        ReadBack::of(cmd).unwrap().admit(&matching_image(), ro)
    }
    let mut refusers = 0;
    for held in HOLDERS {
        let ro = ReadOut::new();
        let _holding = ro.claim(held).unwrap();
        for (text, busy) in cmds.into_iter() {
            let a = line(&mut c, text, b'\n');
            let Action::Screen(cmd) = a else { panic!("{text:?} is no screen command") };
            match readback_claim(&cmd, &ro) {
                Err(reply) => {
                    assert_eq!(
                        rule(Holder::Shot, held),
                        Rule::Refuse,
                        "{held:?} refused {text:?} without a table row"
                    );
                    assert_eq!(reply_text(reply), busy);
                }
                Ok(claim) => {
                    assert_ne!(
                        rule(Holder::Shot, held),
                        Rule::Refuse,
                        "{held:?} holds and {text:?} ran"
                    );
                    assert_eq!(claim.as_ref().map(|c| c.holder()), Some(Holder::Shot));
                }
            }
        }
        refusers += usize::from(rule(Holder::Shot, held) == Rule::Refuse);
    }
    assert_eq!(refusers, 2, "the table: Shot is refused by Shot and Csv");
    // the claim is held for the handler only: released on drop, the next command runs; the others claim nothing
    let ro = ReadOut::new();
    let Action::Screen(shot) = line(&mut c, b"SHOT?", b'\n') else { panic!() };
    drop(readback_claim(&shot, &ro).ok().unwrap());
    assert!(!ro.is_held(Holder::Shot), "released with the handler");
    let held = readback_claim(&shot, &ro).ok().unwrap();
    assert!(readback_claim(&shot, &ro).is_err(), "a second read-back while one runs is busy");
    drop(held);
    // SCREEN n and FRAME? upload bands: they take the claim too, so a flash screenshot save (and a CSV save) refuses them
    for text in [&b"FRAME?"[..], b"SCREEN 1"] {
        let Action::Screen(upload) = line(&mut c, text, b'\n') else { panic!() };
        let held = readback_claim(&upload, &ro).ok().unwrap();
        assert!(held.is_some(), "{text:?} claims Shot");
        assert!(readback_claim(&shot, &ro).is_err(), "SHOT? while {text:?} runs is busy");
        drop(held);
        let save = ro.claim(Holder::Shot).unwrap();
        assert!(readback_claim(&upload, &ro).is_err(), "{text:?} while a Shot save runs is busy");
        drop(save);
    }
    // SHADOW? after finished spans: the wrong image is refused, a Shot holder makes it busy, else it claims Shot
    let take_run = |image: &fpgamap::image::Loaded| ReadBack::TakeRunCompare.admit(image, &ro);
    let refused = take_run(&fpgamap::image::Loaded::NONE).err().unwrap();
    assert!(reply_text(refused).starts_with(b"ERR SHADOW? needs the fpga image"));
    let save = ro.claim(Holder::Shot).unwrap();
    let busy = take_run(&matching_image()).err().unwrap();
    assert_eq!(reply_text(busy), b"ERR SHADOW? busy\r\n");
    drop(save);
    assert!(take_run(&matching_image()).unwrap().is_some());
    let Action::Screen(shotscreen) = line(&mut c, b"SCREENSHOT", b'\n') else { panic!() };
    assert!(
        matches!(readback_claim(&shotscreen, &ro), Ok(None)),
        "SCREENSHOT runs without a claim of the gate"
    );
}

/// Cold-literal guard: `reply(&str)` stays public for the fw and reply modules, but a string literal in
/// parse.rs / args.rs is anonymous rodata under fat LTO and would land in the fast flash zone unnoticed.
/// Every literal there must sit in `lit!(b"..")` (named static, cold via memory.x) or in a `static`/`const` item line (named).
#[test]
fn parse_and_args_literals_are_all_lit() {
    for (name, src) in
        [("parse.rs", include_str!("parse.rs")), ("args.rs", include_str!("args.rs"))]
    {
        // Line comments out, char literals ('"') out.
        let code: std::string::String = src
            .lines()
            .map(|l| l.split("//").next().unwrap().replace("'\"'", ""))
            .collect::<Vec<_>>()
            .join("\n");
        // Every `lit!(b"..")` (it may span lines) out, its line breaks kept so a hit reports the right line.
        let mut rest = code.clone();
        while let Some(i) = rest.find("lit!(b\"") {
            let j = rest[i + 7..].find('"').expect("unterminated lit!") + i + 7;
            let breaks = "\n".repeat(rest[i..=j].matches('\n').count());
            rest.replace_range(i..=j, &breaks);
        }
        for (n, l) in rest.lines().enumerate() {
            let item = l.trim_start().trim_start_matches("pub(crate) ").trim_start_matches("pub ");
            // an attribute (`#[cfg(feature = "debug-cmds")]`, or the `reason` line of a multi-line
            // `#[expect(..)]`) is no rodata
            let named = item.starts_with("static ")
                || item.starts_with("const ")
                || item.starts_with("#[")
                || item.starts_with("reason = \"");
            assert!(
                named || !l.contains('"'),
                "{name}:{}: bare string literal outside lit! (use lit!/reply_lit): {}",
                n + 1,
                l.trim()
            );
        }
    }
}

/// A fixed-text reply outside parse.rs / args.rs is `reply_lit(lit!(b".."))`, never `reply("..")` (anonymous rodata in the
/// fast flash zone). `reply(&str)` stays for built text. The fw console_cmd files are read from the sibling crate.
#[test]
fn fixed_text_replies_are_lit() {
    let files = [
        ("lib.rs", include_str!("lib.rs")),
        ("reply/bus.rs", include_str!("reply/bus.rs")),
        ("reply/device.rs", include_str!("reply/device.rs")),
        ("reply/flash.rs", include_str!("reply/flash.rs")),
        ("reply/keys.rs", include_str!("reply/keys.rs")),
        ("reply/loop_stat.rs", include_str!("reply/loop_stat.rs")),
        ("reply/pages.rs", include_str!("reply/pages.rs")),
        ("reply/record.rs", include_str!("reply/record.rs")),
        ("reply/refs.rs", include_str!("reply/refs.rs")),
        ("reply/save.rs", include_str!("reply/save.rs")),
        ("reply/screen.rs", include_str!("reply/screen.rs")),
        ("reply/selfcal.rs", include_str!("reply/selfcal.rs")),
        ("reply/take_run.rs", include_str!("reply/take_run.rs")),
        ("fw console_cmd/device.rs", include_str!("../../fw/src/console_cmd/device.rs")),
        ("fw console_cmd/dset.rs", include_str!("../../fw/src/console_cmd/dset.rs")),
        ("fw console_cmd/flash.rs", include_str!("../../fw/src/console_cmd/flash.rs")),
        ("fw console_cmd/keys.rs", include_str!("../../fw/src/console_cmd/keys.rs")),
        ("fw console_cmd/loop_stat.rs", include_str!("../../fw/src/console_cmd/loop_stat.rs")),
        ("fw console_cmd/mod.rs", include_str!("../../fw/src/console_cmd/mod.rs")),
        ("fw console_cmd/pages.rs", include_str!("../../fw/src/console_cmd/pages.rs")),
        ("fw console_cmd/probe.rs", include_str!("../../fw/src/console_cmd/probe.rs")),
        ("fw console_cmd/record.rs", include_str!("../../fw/src/console_cmd/record.rs")),
        ("fw console_cmd/scpi.rs", include_str!("../../fw/src/console_cmd/scpi.rs")),
        ("fw console_cmd/screen.rs", include_str!("../../fw/src/console_cmd/screen.rs")),
        ("fw console_cmd/selfcal.rs", include_str!("../../fw/src/console_cmd/selfcal.rs")),
        ("fw console_cmd/take_run.rs", include_str!("../../fw/src/console_cmd/take_run.rs")),
    ];
    for (name, src) in files {
        for (n, l) in src.lines().enumerate() {
            let code = l.split("//").next().unwrap();
            let bare = code
                .match_indices("reply(\"")
                .any(|(i, _)| !code[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_'));
            assert!(
                !bare,
                "{name}:{}: reply(\"..\") with a bare literal (use reply_lit(lit!(b\"..\"))): {}",
                n + 1,
                l.trim()
            );
        }
    }
}

/// The first-match edges of the grammar: a `GEN MOD..` that is no `GEN MOD` form goes on to `GEN `,
/// a
/// bad `SHADOWM?` is an unknown command, the two-part `REG` / `SCAL?` arguments keep their unsplit
/// tail, double spaces stay empty words where they were.
#[test]
fn table_first_match_edges() {
    let mut c = Console::new();
    let mut text =
        |l: &[u8]| std::string::String::from_utf8(reply_text(line(&mut c, l, b'\n'))).unwrap();
    assert!(text(b"GEN MODX").starts_with("ERR GEN OFF | GEN <SIN"));
    assert!(text(b"GEN MOD XX").starts_with("ERR GEN MOD? | GEN MOD OFF"));
    assert!(text(b"GEN MOD").starts_with("ERR GEN MOD? | GEN MOD OFF"));
    assert!(text(b"GEN SIN  1000 2000").starts_with("ERR GEN OFF | GEN <SIN"));
    assert_eq!(text(b"SHADOWM? 3"), "ERR unknown command\r\n");
    assert_eq!(text(b"SHADOWM? 1 stats 2"), "ERR unknown command\r\n");
    assert_eq!(text(b"REG 1 2 3"), "ERR REG <0..255> <0..65535>\r\n");
    assert_eq!(text(b"SCAL? 1 LO X"), "ERR SCAL? <1|2> <LO|HI|BW|AD|MI>\r\n");
    assert_eq!(text(b"FRAME?X"), "ERR FRAME? takes no argument\r\n");
    assert_eq!(text(b"S1E 12345678X"), "ERR S1E <hex addr>\r\n");
    assert_eq!(text(b"SHADOW DEPTH 8193"), "ERR SHADOW DEPTH <0|8192|16384>\r\n");
    assert_eq!(text(b"BAT FORCE 0"), "ERR BAT FORCE <1..5000 mV>|OFF\r\n");
    assert_eq!(text(b"KEY NOPE"), "ERR key name\r\n");
}
