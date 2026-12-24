//! Host tests of the build with debug-cmds and without debug-deep (console/Cargo.toml): every command of the deep tail
//! is refused with an `ERR` line (the unknown-command reply, or the usage reply of the kept command whose prefix it
//! shares: `BAT FORCE OFF` -> `ERR BAT FORCE ..`), and the kept neighbours of each still parse.
//! cargo test -p console --target x86_64-unknown-linux-gnu --no-default-features --features debug-cmds
extern crate std;
use super::*;

fn no_stat(out: &mut Line) {
    let _ = write!(out, "STAT test\r\n");
}

fn line(c: &mut Console, text: &[u8]) -> Action {
    for &b in text {
        assert!(matches!(c.feed(b, &no_stat), Action::None), "byte before the end returned an action");
    }
    c.feed(b'\n', &no_stat)
}

#[test]
fn deep_set_is_refused() {
    let mut c = Console::new();
    for cmd in [
        &b"KEY?"[..], b"GEN TRIG", b"BL 500", b"DMA?", b"BAT FORCE OFF", b"LOOP BINS?", b"LOOP SUMS?",
        b"LOOP STAGES?", b"LOOP BANDS?", b"LOOP EV?", b"LOOP READY?", b"SHOT? 1", b"SCAL CLEAR", b"SCAL HALF? 1 10",
        b"SHADOW DEFER 0", b"SHADOW SPREAD 5000", b"SHADOW CHAIN", b"SHADOW CHAIN 1", b"SHADOW LOOP END",
        b"SHADOW LOOP FFT 8 1 FLAT", b"ETS?",
    ] {
        assert!(matches!(line(&mut c, cmd), Action::Reply(l) if l.as_bytes().starts_with(b"ERR ")),
                "{} parsed in the build without debug-deep", core::str::from_utf8(cmd).unwrap());
    }
}

#[test]
fn deep_neighbours_parse() {
    let mut c = Console::new();
    assert!(matches!(line(&mut c, b"SHOT?"), Action::Screen(ScreenCmd::Shot(0))));
    assert!(matches!(line(&mut c, b"SCREENSHOT"), Action::Screen(ScreenCmd::Screenshot(ShotTarget::Usb))));
    assert!(matches!(line(&mut c, b"SCREENSHOT FLASH"), Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash))));
    assert!(matches!(line(&mut c, b"PHASE 5"), Action::Selfcal(SelfcalCmd::PhaseSet(5))));
    assert!(matches!(line(&mut c, b"PHASE SCAN"), Action::Selfcal(SelfcalCmd::PhaseScan)));
    assert!(matches!(line(&mut c, b"PHASE LOG? 0"), Action::Selfcal(SelfcalCmd::PhaseLog(0))));
    assert!(matches!(line(&mut c, b"SCAL?"), Action::Selfcal(SelfcalCmd::SelfCalQuery(None))));
    assert!(matches!(line(&mut c, b"SCAL TRIM 1"), Action::Selfcal(SelfcalCmd::HalfTrim { ch: 0 })));
    assert!(matches!(line(&mut c, b"LOOP?"), Action::Loop(LoopCmd::LoopStat)));
    assert!(matches!(line(&mut c, b"LOOP SWEEP?"), Action::Loop(LoopCmd::LoopSweep)));
    assert!(matches!(line(&mut c, b"LOOP CLEAR"), Action::Loop(LoopCmd::LoopClear)));
    assert!(matches!(line(&mut c, b"DMM?"), Action::Device(DeviceCmd::DmmRead)));
    assert!(matches!(line(&mut c, b"DMMPWR 1"), Action::Device(DeviceCmd::DmmPwr(true))));
    assert!(matches!(line(&mut c, b"SLEEPTEST 5"), Action::Device(DeviceCmd::SleepTest(5))));
    assert!(matches!(line(&mut c, b"GEN?"), Action::Device(DeviceCmd::GenQuery)));
    assert!(matches!(line(&mut c, b"BAT FORCE 3100"), Action::Device(DeviceCmd::BatteryForce(Some(3100)))));
    assert!(matches!(line(&mut c, b"REG? 1"), Action::Probe(ProbeCmd::RegRead(1))));
    assert!(matches!(line(&mut c, b"DSET 0"), Action::Probe(ProbeCmd::WriteDset(0))));
    assert!(matches!(line(&mut c, b"XR 1"), Action::Probe(ProbeCmd::BusReadTest(1))));
    assert!(matches!(line(&mut c, b"SHADOW LOOP 1"), Action::Shadow(ShadowCmd::ShadowLoop(ShadowLoop::On(None)))));
    assert!(matches!(line(&mut c, b"SHADOW FFT 8 1 FLAT"), Action::Shadow(ShadowCmd::ShadowStart(Some(_)))));
    assert!(matches!(line(&mut c, b"MASK?"), Action::Shadow(ShadowCmd::MaskQuery)));
    assert!(matches!(line(&mut c, b"S1ID?"), Action::Flash(FlashCmd::Spi1Id)));
    assert!(matches!(line(&mut c, b"SREAD? 0 0"), Action::Flash(FlashCmd::SectorRead { sector: 0, page: 0 })));
}
