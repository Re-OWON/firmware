//! Host tests of the build without debug-cmds (console/Cargo.toml): the rescue set parses as in the
//! full grammar, every debug command is an unknown command. cargo test -p console
//! --no-default-features --target x86_64-unknown-linux-gnu
extern crate std;
use super::*;

fn line<'c>(c: &'c mut Console, text: &[u8]) -> Action<'c> {
    for &b in text {
        assert!(matches!(c.feed(b), Action::None), "byte before the end returned an action");
    }
    c.feed(b'\n')
}

fn is_reply(a: &Action<'_>, text: &[u8]) -> bool {
    matches!(a, Action::Reply(l) if l.as_bytes() == text)
}

#[test]
fn rescue_set_parses() {
    let mut c = Console::new();
    assert!(
        matches!(line(&mut c, b"ID?"), Action::Reply(l) if l.as_bytes().starts_with(b"ID Re:OWON HDS307S"))
    );
    assert!(matches!(line(&mut c, b"STAT?"), Action::Device(DeviceCmd::Stat)));
    assert!(matches!(line(&mut c, b"FLAG?"), Action::Device(DeviceCmd::Flag)));
    assert!(matches!(line(&mut c, b"ARM"), Action::Device(DeviceCmd::Arm(true))));
    assert!(matches!(line(&mut c, b"DISARM"), Action::Device(DeviceCmd::Arm(false))));
    assert!(matches!(line(&mut c, b"REBOOT"), Action::Device(DeviceCmd::Reboot)));
    assert!(matches!(line(&mut c, b"BAT?"), Action::Device(DeviceCmd::Battery)));
    assert!(matches!(line(&mut c, b"UP?"), Action::Device(DeviceCmd::Uptime)));
    assert!(matches!(line(&mut c, b"CRASH?"), Action::Device(DeviceCmd::Crash)));
    assert!(matches!(line(&mut c, b"FPGA?"), Action::Probe(ProbeCmd::FpgaRead)));
    assert!(matches!(line(&mut c, b"S1ID?"), Action::Flash(FlashCmd::Spi1Id)));
    assert!(matches!(
        line(&mut c, b"S1CRC? 0 100"),
        Action::Flash(FlashCmd::Spi1Crc { addr: 0, len: 0x100, expected: None })
    ));
    assert!(matches!(line(&mut c, b"S1E 10000"), Action::Flash(FlashCmd::Spi1Erase(0x10000))));
    // S1W: the address and every data byte reach the command (hex, 2 digits per byte)
    let Action::Flash(FlashCmd::Spi1Write { addr, data }) = line(&mut c, b"S1W 10 00ff7a") else {
        panic!("S1W is not a flash write");
    };
    let mut out = [0u8; S1W_MAX];
    assert_eq!((addr, data.decode(&mut out)), (0x10, &[0x00, 0xff, 0x7a][..]));
    assert!(matches!(
        line(&mut c, b"RELOAD"),
        Action::Flash(FlashCmd::Reload(fpgamap::image::Target::A))
    ));
    assert!(matches!(
        line(&mut c, b"RELOAD B"),
        Action::Flash(FlashCmd::Reload(fpgamap::image::Target::B))
    ));
}

/// The grammar of this build holds exactly the rescue rows (parse/table.rs `rescue`): a debug
/// row moved into that group (one the list in `debug_set_is_unknown` does not name) shows here.
#[test]
fn the_grammar_holds_only_the_rescue_rows() {
    let keys: std::vec::Vec<&[u8]> = parse::grammar_rows().map(|(key, _, _)| key).collect();
    let rescue: [&[u8]; 21] = [
        b"ID?",
        b"FLAG?",
        b"STAT?",
        b"BAT?",
        b"UP?",
        b"CRASH?",
        b"ARM",
        b"DISARM",
        b"REBOOT",
        b"FPGA?",
        b"S1ID?",
        b"RELOAD",
        b"RELOAD A",
        b"RELOAD B",
        b"S1CRC? ",
        b"S1E ",
        b"S1W ",
        b"RAMLOADGO",
        b"RAMLOADX",
        b"RAMLOADW ",
        b"RAMLOAD ",
    ];
    assert_eq!(keys, rescue);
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
        b"REG? 1",
        b"REG 1 2",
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
