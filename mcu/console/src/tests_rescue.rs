//! Host tests of the build without debug-cmds (console/Cargo.toml): the rescue set parses as in the full grammar,
//! every debug command is an unknown command. cargo test -p console --no-default-features --target x86_64-unknown-linux-gnu
extern crate std;
use super::*;

fn no_stat(out: &mut Line) {
    let _ = write!(out, "STAT test\r\n");
}

fn line(c: &mut Console, text: &[u8]) -> Action<'static> {
    for &b in text {
        assert!(
            matches!(c.feed(b, &no_stat), Action::None),
            "byte before the end returned an action"
        );
    }
    c.feed(b'\n', &no_stat)
}

fn is_reply(a: &Action, text: &[u8]) -> bool {
    matches!(a, Action::Reply(l) if l.as_bytes() == text)
}

#[test]
fn rescue_set_parses() {
    let mut c = Console::new();
    assert!(
        matches!(line(&mut c, b"ID?"), Action::Reply(l) if l.as_bytes().starts_with(b"ID Re:OWON HDS307S"))
    );
    assert!(is_reply(&line(&mut c, b"STAT?"), b"STAT test\r\n"));
    assert!(matches!(line(&mut c, b"FLAG?"), Action::Device(DeviceCmd::Flag)));
    assert!(matches!(line(&mut c, b"ARM"), Action::Device(DeviceCmd::Arm(true))));
    assert!(matches!(line(&mut c, b"DISARM"), Action::Device(DeviceCmd::Arm(false))));
    assert!(matches!(line(&mut c, b"REBOOT"), Action::Device(DeviceCmd::Reboot)));
    assert!(matches!(line(&mut c, b"BAT?"), Action::Device(DeviceCmd::Battery)));
    assert!(matches!(line(&mut c, b"UP?"), Action::Device(DeviceCmd::Uptime)));
    assert!(matches!(line(&mut c, b"CRASH?"), Action::Device(DeviceCmd::Crash)));
    assert!(matches!(line(&mut c, b"FPGA?"), Action::Probe(ProbeCmd::FpgaRead)));
    assert!(matches!(line(&mut c, b"S1ID?"), Action::Flash(FlashCmd::Spi1Id)));
    assert!(matches!(line(&mut c, b"S1CRC? 0 100"), Action::Flash(FlashCmd::Spi1Crc(0, 0x100))));
    assert!(matches!(line(&mut c, b"S1E 10000"), Action::Flash(FlashCmd::Spi1Erase(0x10000))));
    assert!(matches!(line(&mut c, b"S1W 0 00ff"), Action::Flash(FlashCmd::Spi1Write(0))));
    assert!(matches!(line(&mut c, b"RELOAD"), Action::Flash(FlashCmd::Reload(false))));
    assert!(matches!(line(&mut c, b"RELOAD B"), Action::Flash(FlashCmd::Reload(true))));
}

#[test]
fn debug_set_is_unknown() {
    let mut c = Console::new();
    for cmd in [
        &b"BAT FORCE 3000"[..],
        b"BAT FORCE OFF",
        b"KEY?",
        b"DMM?",
        b"DMMUI?",
        b"DMMPWR 1",
        b"GENZ 0",
        b"GEN OFF",
        b"GEN?",
        b"GEN MOD?",
        b"GEN TRIG",
        b"BL 500",
        b"DMA?",
        b"REG? 1",
        b"REG 1 2",
        b"DSET 0",
        b"XR 1",
        b"SREAD? 0 0",
        b"LOOP?",
        b"SCREEN 0",
        b"FRAME?",
        b"SHOT? 1",
        b"KEY RUN",
        b"ACQ",
        b"SCAL?",
        b"SHADOW",
        b"RTAKE?",
        b"SHADOWF?",
        b"SCPI *IDN?",
        b"FFT?",
        b"SETUP?",
        b"HANG",
    ] {
        assert!(
            is_reply(&line(&mut c, cmd), b"ERR unknown command\r\n"),
            "{} parsed in the build without debug-cmds",
            core::str::from_utf8(cmd).unwrap()
        );
    }
}
