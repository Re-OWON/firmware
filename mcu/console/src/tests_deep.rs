//! Host tests of the default build (debug-cmds on, debug-deep off: console/Cargo.toml): every command of the deep tail
//! is refused with an `ERR` line (the unknown-command reply, or the usage reply of the kept command whose prefix it
//! shares: `PHASE LOG? 0` -> `ERR PHASE ..`, `SCREENSHOT FLASH` -> `ERR SCREENSHOT takes no argument`), and the kept
//! neighbours of each still parse. cargo test -p console --target x86_64-unknown-linux-gnu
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
        &b"KEY?"[..], b"DMMTX 55", b"DMMPAT 1", b"GEN TRIG", b"BL 500", b"DSET 0", b"XR 1", b"LOOP BANDS?", b"SHOT? 1",
        b"SCREENSHOT FLASH", b"SCAL CLEAR", b"PHASE LOG? 0", b"SHADOW DEFER 0", b"SHADOW SPREAD", b"SHADOW SPREAD 5000",
        b"SHADOW CHAIN", b"SHADOW CHAIN 1", b"S1BUS? 10",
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
    assert!(matches!(line(&mut c, b"PHASE 5"), Action::Selfcal(SelfcalCmd::PhaseSet(5))));
    assert!(matches!(line(&mut c, b"PHASE SCAN"), Action::Selfcal(SelfcalCmd::PhaseScan)));
    assert!(matches!(line(&mut c, b"SCAL?"), Action::Selfcal(SelfcalCmd::SelfCalQuery(None))));
    assert!(matches!(line(&mut c, b"LOOP SWEEP?"), Action::Loop(LoopCmd::LoopSweep)));
    assert!(matches!(line(&mut c, b"DMM?"), Action::Device(DeviceCmd::DmmRead)));
    assert!(matches!(line(&mut c, b"DMMPWR 1"), Action::Device(DeviceCmd::DmmPwr(true))));
    assert!(matches!(line(&mut c, b"GEN?"), Action::Device(DeviceCmd::GenQuery)));
    assert!(matches!(line(&mut c, b"REG? 1"), Action::Probe(ProbeCmd::RegRead(1))));
    assert!(matches!(line(&mut c, b"DMA?"), Action::Probe(ProbeCmd::DmaRead)));
    assert!(matches!(line(&mut c, b"S1ID?"), Action::Flash(FlashCmd::Spi1Id)));
    assert!(matches!(line(&mut c, b"SREAD? 0 0"), Action::Flash(FlashCmd::SectorRead { sector: 0, page: 0 })));
}
