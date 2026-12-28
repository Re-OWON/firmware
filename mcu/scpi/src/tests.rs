//! Host tests: `cargo test -p scpi --target x86_64-unknown-linux-gnu` (mcu/).

use super::*;
use std::string::String;
use std::vec::Vec;

mod garbage_tests;
mod session;

use crate::test_support::Sink;

#[derive(Default)]
struct Dev {
    scale: f64,
    display: bool,
    resets: u32,
    upload: Vec<u8>,
    text: String,
    last_suffix: String,
    count: i32,
    /// SLOW? answers only when set (taken), else suspends.
    ready: bool,
    waits: u32,
}

impl Device for Dev {
    type Run<'v> = Dev;
    type Item = DevItem;
}

enum DevItem {
    Branch(&'static [Node<Dev>]),
    Parent(Handlers<Dev>, &'static [Node<Dev>]),
    Own(Handlers<Dev>),
    /// `SLOW?`, the query that suspends.
    Slow,
}

impl Item<Dev> for DevItem {
    fn children(&self) -> &'static [Node<Dev>] {
        match self {
            DevItem::Branch(children) | DevItem::Parent(_, children) => children,
            DevItem::Own(_) | DevItem::Slow => &[],
        }
    }
    fn has(&self, query: bool) -> bool {
        match self {
            DevItem::Branch(_) => false,
            DevItem::Own(own) | DevItem::Parent(own, _) => own.has(query),
            DevItem::Slow => query,
        }
    }
    fn set(&self, d: &mut Dev, c: &mut Call) -> Result<(), Error> {
        match self {
            DevItem::Own(own) | DevItem::Parent(own, _) => own.set(d, c),
            DevItem::Branch(_) | DevItem::Slow => Err(Error::UNDEFINED_HEADER),
        }
    }
    fn query(&self, d: &mut Dev, c: &mut Call, out: &mut Response) -> Result<(), Stop> {
        match self {
            DevItem::Branch(_) => Err(Error::UNDEFINED_HEADER.into()),
            DevItem::Own(own) | DevItem::Parent(own, _) => own.query(d, c, out),
            DevItem::Slow => get_slow(d, out),
        }
    }
}

impl Common for Dev {
    fn identify(&mut self, out: &mut dyn Write) -> fmt::Result {
        out.write_str("OWON,HDS307S,0,1.0")
    }
    fn reset(&mut self) {
        self.resets += 1;
        self.scale = 1.0;
    }
}

fn set_scale(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    let p = c.params.required()?;
    let Param::Number { value, suffix } = p else { return Err(Error::DATA_TYPE) };
    let value = value.to_f64();
    if !(0.0..=100.0).contains(&value) {
        return Err(Error::DATA_OUT_OF_RANGE);
    }
    d.scale = value;
    d.last_suffix = suffix.into();
    Ok(())
}
fn get_scale(d: &mut Dev, _: &mut Call, out: &mut Response) -> Result<(), Error> {
    write!(out, "{}", d.scale)?;
    Ok(())
}
fn set_disp(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    let on = c.params.boolean()?;
    c.params.done()?;
    d.display = on;
    Ok(())
}
fn get_disp(d: &mut Dev, _: &mut Call, out: &mut Response) -> Result<(), Error> {
    out.write_char(if d.display { '1' } else { '0' })?;
    Ok(())
}
fn set_upload(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.upload = c.params.block()?.into();
    Ok(())
}
fn set_text(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    let p = c.params.required()?;
    let mut buf = [0u8; 32];
    d.text = p.string_into(&mut buf)?.into();
    Ok(())
}
fn set_count(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.count = c.params.integer()?;
    Ok(())
}
fn set_number(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.scale = c.params.number()?.to_f64();
    Ok(())
}
fn set_pct(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.scale = c.params.number_unit("%")?.to_f64();
    Ok(())
}
fn set_ohm(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.scale = c.params.scaled(&["OHM"])?.to_f64();
    Ok(())
}
fn set_depmem(d: &mut Dev, c: &mut Call) -> Result<(), Error> {
    d.count = c.params.choice(&["4K", "40K", "10X", "AUTO"])? as i32;
    Ok(())
}
fn get_wave(_: &mut Dev, _: &mut Call, out: &mut Response) -> Result<(), Error> {
    out.raw();
    out.bytes(&[4, 0, 0, 0])?;
    out.bytes(&[0x80, 0xff, b'\n', 0])
}
fn get_slow(d: &mut Dev, out: &mut Response) -> Result<(), Stop> {
    if !core::mem::take(&mut d.ready) {
        d.waits += 1;
        return Err(Stop::Suspended);
    }
    out.raw();
    Ok(out.bytes(&[2, 0, 0, 0, 7, 9])?)
}
fn get_freq(_: &mut Dev, c: &mut Call, out: &mut Response) -> Result<(), Error> {
    let ch = c.params.choice(&["CH1", "CH2"])?;
    write!(out, "{}", 1000 * (ch + 1))?;
    Ok(())
}

static CH1: [Node<Dev>; 2] = [
    Node {
        keyword: "SCALe",
        item: DevItem::Own(Handlers { set: Some(set_scale), query: Some(get_scale) }),
    },
    Node {
        keyword: "DISPlay",
        item: DevItem::Own(Handlers { set: Some(set_disp), query: Some(get_disp) }),
    },
];
static ERR: [Node<Dev>; 1] = [Node {
    keyword: "NEXT",
    item: DevItem::Own(Handlers { set: None, query: Some(system_error_next::<Dev>) }),
}];
static SYST: [Node<Dev>; 1] = [Node {
    keyword: "ERRor",
    item: DevItem::Parent(Handlers { set: None, query: Some(system_error_next::<Dev>) }, &ERR),
}];
static DATA: [Node<Dev>; 8] = [
    Node { keyword: "NUMBer", item: DevItem::Own(Handlers { set: Some(set_number), query: None }) },
    Node { keyword: "PCT", item: DevItem::Own(Handlers { set: Some(set_pct), query: None }) },
    Node { keyword: "OHM", item: DevItem::Own(Handlers { set: Some(set_ohm), query: None }) },
    Node { keyword: "SLOW", item: DevItem::Slow },
    Node { keyword: "UPLoad", item: DevItem::Own(Handlers { set: Some(set_upload), query: None }) },
    Node { keyword: "COUNt", item: DevItem::Own(Handlers { set: Some(set_count), query: None }) },
    Node { keyword: "DEPMem", item: DevItem::Own(Handlers { set: Some(set_depmem), query: None }) },
    Node { keyword: "WAVE", item: DevItem::Own(Handlers { set: None, query: Some(get_wave) }) },
];
static MEAS: [Node<Dev>; 1] = [Node {
    keyword: "FREQuency",
    item: DevItem::Own(Handlers { set: None, query: Some(get_freq) }),
}];
static DISP: [Node<Dev>; 1] =
    [Node { keyword: "TEXT", item: DevItem::Own(Handlers { set: Some(set_text), query: None }) }];
static TREE: [Node<Dev>; 6] = [
    Node { keyword: "CH1", item: DevItem::Branch(&CH1) },
    Node { keyword: "SYSTem", item: DevItem::Branch(&SYST) },
    Node { keyword: "DATA", item: DevItem::Branch(&DATA) },
    Node { keyword: "MEASurement", item: DevItem::Branch(&MEAS) },
    Node { keyword: "DISPlay", item: DevItem::Branch(&DISP) },
    Node { keyword: "ROOTonly", item: DevItem::Own(Handlers { set: None, query: None }) },
];

struct T {
    s: Scpi<Dev>,
    d: Dev,
}

impl T {
    fn new() -> Self {
        T { s: Scpi::new(&TREE), d: Dev::default() }
    }
    fn run(&mut self, msg: &str) -> String {
        let mut out = Sink::new();
        self.s.execute(Transport::Usbtmc, &mut self.d, msg.as_bytes(), &mut out).unwrap();
        String::from_utf8(out.0).unwrap()
    }
    /// Pops every queued error code.
    fn errors(&mut self) -> Vec<i16> {
        let mut v = Vec::new();
        while !self.s.errors.is_empty() {
            v.push(self.s.errors.pop().error.code());
        }
        v
    }
}

#[test]
fn idn_and_common() {
    let mut t = T::new();
    assert_eq!(t.run("*IDN?"), "OWON,HDS307S,0,1.0\n");
    assert_eq!(t.run("*idn?"), "OWON,HDS307S,0,1.0\n");
    assert_eq!(t.run("*OPC?"), "1\n");
    assert_eq!(t.run("*RST"), "");
    assert_eq!(t.d.resets, 1);
    assert_eq!(t.d.scale, 1.0);
    assert_eq!(t.run("*ESR?"), "128\n", "PON");
    assert_eq!(t.run("*OPC;*ESR?"), "1\n");
    assert_eq!(t.run("*ESR?"), "0\n", "ESR? clears");
    assert!(t.errors().is_empty());
}

#[test]
fn short_long_case() {
    let mut t = T::new();
    for (cmd, v) in
        [(":CH1:SCALe 2", 2.0), (":ch1:scal 3", 3.0), ("CH1:SCALE 4", 4.0), (":Ch1:ScAl 5", 5.0)]
    {
        t.run(cmd);
        assert_eq!(t.d.scale, v, "{cmd}");
    }
    assert_eq!(t.run(":CH1:SCALE?"), "5\n");
    t.run(":CH1:SCA 6");
    assert_eq!(t.errors(), [-113], "neither short nor long form");
    assert_eq!(t.d.scale, 5.0);
}

#[test]
fn compound_paths() {
    let mut t = T::new();
    assert_eq!(t.run(":CH1:SCAL 2;DISP ON;SCAL?;DISP?"), "2;1\n");
    // a common command leaves the path unchanged
    assert_eq!(t.run(":CH1:SCAL 7;*OPC;SCAL?"), "7\n");
    // ':' returns to the root; a relative header after it continues there
    assert_eq!(t.run(":CH1:DISP OFF;:DISP:TEXT 'x';TEXT 'y'"), "");
    assert_eq!(t.d.text, "y");
    assert!(!t.d.display);
    // a new message starts at the root again
    assert_eq!(t.run("SCAL?"), "");
    assert_eq!(t.errors(), [-113]);
    assert_eq!(t.run("*IDN?;:CH1:SCAL?;*OPC?"), "OWON,HDS307S,0,1.0;7;1\n");
}

/// A program sees from the first `*ESR?` that the instrument started since it last looked.
#[test]
fn first_esr_query_reports_power_on() {
    let mut t = T::new();
    assert_eq!(t.run("*ESR?"), "128\n", "PON");
    assert_eq!(t.run("*ESR?"), "0\n", "read once");
    let mut t = T::new();
    t.run("*ESE 128");
    assert_eq!(t.run("*STB?"), "32\n", "ESB: the enabled PON is in the status byte");
    t.run("*RST");
    assert_eq!(t.run("*STB?"), "32\n", "*RST leaves the status registers");
    t.run("*CLS");
    assert_eq!(t.run("*STB?;*ESR?"), "0;0\n");
}

/// The queue holds numbers only; a program reads each with its own text.
#[test]
fn queued_errors_answer_with_their_text() {
    assert_eq!((size_of::<Error>(), size_of::<[Error; 16]>()), (2, 32), "a number, no text");
    let mut t = T::new();
    for (e, want) in [
        (Error::SYNTAX, "-102,\"Syntax error\"\n"),
        (Error::DATA_TYPE, "-104,\"Data type error\"\n"),
        (Error::PARAMETER_NOT_ALLOWED, "-108,\"Parameter not allowed\"\n"),
        (Error::MISSING_PARAMETER, "-109,\"Missing parameter\"\n"),
        (Error::COMMAND_HEADER, "-110,\"Command header error\"\n"),
        (Error::UNDEFINED_HEADER, "-113,\"Undefined header\"\n"),
        (Error::NUMERIC_DATA, "-120,\"Numeric data error\"\n"),
        (Error::STRING_DATA, "-150,\"String data error\"\n"),
        (Error::INVALID_BLOCK_DATA, "-161,\"Invalid block data\"\n"),
        (Error::EXECUTION, "-200,\"Execution error\"\n"),
        (Error::SETTINGS_CONFLICT, "-221,\"Settings conflict\"\n"),
        (Error::DATA_OUT_OF_RANGE, "-222,\"Data out of range\"\n"),
        (Error::TOO_MUCH_DATA, "-223,\"Too much data\"\n"),
        (Error::ILLEGAL_PARAMETER_VALUE, "-224,\"Illegal parameter value\"\n"),
        (Error::DATA_STALE, "-230,\"Data corrupt or stale\"\n"),
        (Error::HARDWARE_MISSING, "-241,\"Hardware missing\"\n"),
        (Error::QUEUE_OVERFLOW, "-350,\"Queue overflow\"\n"),
        (Error::INPUT_BUFFER_OVERRUN, "-363,\"Input buffer overrun\"\n"),
        (Error::QUERY, "-400,\"Query error\"\n"),
        (Error::QUERY_INTERRUPTED, "-410,\"Query INTERRUPTED\"\n"),
        (Error::QUERY_UNTERMINATED, "-420,\"Query UNTERMINATED\"\n"),
    ] {
        t.s.push_error(e);
        assert_eq!(t.run(":SYST:ERR?"), want);
    }
    assert_eq!(t.run(":SYST:ERR?"), "0,\"No error\"\n");
}

#[test]
fn error_queue_and_esr() {
    let mut t = T::new();
    assert_eq!(t.run(":SYST:ERR?"), "0,\"No error\"\n");
    t.run(":FOO:BAR");
    assert_eq!(t.run("*ESR?"), "160\n", "PON, CME");
    assert_eq!(
        t.run(":SYSTem:ERRor:NEXT?;:SYST:ERR?"),
        "-113,\"Undefined header\";0,\"No error\"\n"
    );
    t.run(":CH1:SCAL 1000");
    assert_eq!(t.run("*ESR?"), "16\n", "EXE");
    assert_eq!(t.run(":SYST:ERR?"), "-222,\"Data out of range\"\n");
    t.run("*CLS");
    t.run(":FOO");
    t.run("*CLS");
    assert_eq!(t.run("*ESR?;:SYST:ERR?"), "0;0,\"No error\"\n");
}

#[test]
fn queue_overflow() {
    let mut t = T::new();
    for _ in 0..20 {
        t.run(":FOO");
    }
    let e = t.errors();
    assert_eq!(e.len(), 16);
    assert!(e[..15].iter().all(|c| *c == -113));
    assert_eq!(e[15], -350);
}

#[test]
fn command_error_stops_message_execution_error_does_not() {
    let mut t = T::new();
    assert_eq!(t.run(":FOO;*OPC?"), "", "command error: rest not executed");
    assert_eq!(t.errors(), [-113]);
    assert_eq!(t.run(":CH1:SCAL 1000;*OPC?"), "1\n", "execution error: rest executed");
    assert_eq!(t.errors(), [-222]);
}

#[test]
fn parameter_errors() {
    let mut t = T::new();
    t.run(":CH1:SCAL");
    assert_eq!(t.errors(), [-109]);
    t.run(":CH1:SCAL 1,2");
    assert_eq!(t.errors(), [-108]);
    t.run(":CH1:SCAL \"x\"");
    assert_eq!(t.errors(), [-104]);
    t.run("*IDN? 5");
    assert_eq!(t.errors(), [-108]);
    t.run("*RST 5");
    assert_eq!(t.errors(), [-108]);
    t.run(":CH1:SCAL 1,,2");
    assert_eq!(t.errors(), [-102]);
    t.run(":CH1:SCAL 1,");
    assert_eq!(t.errors(), [-102]);
    t.run(":CH1:SCAL 1 2");
    assert_eq!(t.errors(), [-102]);
    t.run(":CH1:SCAL 1.2.3");
    assert_eq!(t.errors(), [-120]);
    t.run(":CH1:SCAL @");
    assert_eq!(t.errors(), [-102]);
    t.run(":DISP:TEXT \"open");
    assert_eq!(t.errors(), [-150]);
    t.run(":CH1:SCAL? 1");
    assert_eq!(t.errors(), [-108]);
    // syntax is checked before the handler runs: nothing executed
    t.d.scale = 3.0;
    t.run(":CH1:SCAL 9,,");
    assert_eq!(t.d.scale, 3.0);
    assert_eq!(t.errors(), [-102]);
    // no set form / no query form
    t.run(":MEAS:FREQ CH1");
    t.run(":DATA:UPL?");
    t.run(":CH1");
    assert_eq!(t.errors(), [-113, -113, -113]);
    // header syntax
    t.run(":CH1::SCAL 1");
    t.run(":");
    assert_eq!(t.errors(), [-110, -110]);
}

#[test]
fn numbers() {
    let mut t = T::new();
    for (p, v, suf) in [
        ("2", 2.0, ""),
        ("+2.5", 2.5, ""),
        ("-0", 0.0, ""),
        (".5", 0.5, ""),
        ("5.", 5.0, ""),
        ("1.5E1", 15.0, ""),
        ("25e-1", 2.5, ""),
        ("10mV", 10.0, "mV"),
        ("10 MV", 10.0, "MV"),
        ("1e", 1.0, "e"),
        ("3 V/div", 3.0, "V/div"),
        ("60%", 60.0, "%"),
        ("60 %", 60.0, "%"),
        ("#H3F", 63.0, ""),
        ("#h3f", 63.0, ""),
        ("#Q17", 15.0, ""),
        ("#B101", 5.0, ""),
    ] {
        t.d.scale = -1.0;
        let msg = std::format!(":CH1:SCAL {p}");
        t.run(&msg);
        assert_eq!(t.d.scale, v, "{p}");
        assert_eq!(t.d.last_suffix, suf, "{p}");
    }
    assert!(t.errors().is_empty());
    t.run(":CH1:SCAL #HFG");
    t.run(":CH1:SCAL -");
    assert_eq!(t.errors(), [-120, -120]);
}

#[test]
fn dangling_exponent_starts_suffix() {
    let mut t = T::new();
    for (p, v, suf) in [("1EV", 1.0, "EV"), ("2.5e", 2.5, "e")] {
        t.d.scale = -1.0;
        t.run(&std::format!(":CH1:SCAL {p}"));
        assert_eq!(t.d.scale, v, "{p}");
        assert_eq!(t.d.last_suffix, suf, "{p}");
    }
}

#[test]
fn integer_rounding() {
    let mut t = T::new();
    for (p, v) in [("2.5", 3), ("2.4", 2), ("-2.5", -3), ("-2.4", -2), ("7", 7)] {
        t.run(&std::format!(":DATA:COUN {p}"));
        assert_eq!(t.d.count, v, "{p}");
    }
    t.run(":DATA:COUN 1e12");
    assert_eq!(t.errors(), [-222]);
}

#[test]
fn booleans_and_choices() {
    let mut t = T::new();
    for (p, v) in
        [("ON", true), ("off", false), ("1", true), ("0", false), ("0.4", false), ("-1", true)]
    {
        t.run(&std::format!(":CH1:DISP {p}"));
        assert_eq!(t.d.display, v, "{p}");
    }
    t.run(":CH1:DISP MAYBE");
    t.run(":CH1:DISP 'ON'");
    assert_eq!(t.errors(), [-224, -104]);
    assert_eq!(t.run(":MEAS:FREQ? CH2;FREQ? ch1"), "2000;1000\n");
    t.run(":MEAS:FREQ? CH3");
    t.run(":MEAS:FREQ?");
    assert_eq!(t.errors(), [-224, -109]);
}

#[test]
fn strings() {
    let mut t = T::new();
    t.run(":DISP:TEXT \"a\"\"b;c\"");
    assert_eq!(t.d.text, "a\"b;c", "quote doubled, ';' inside a string");
    t.run(":DISP:TEXT 'it''s'");
    assert_eq!(t.d.text, "it's");
    t.run(":DISP:TEXT \"\"");
    assert_eq!(t.d.text, "");
    t.run(":DISP:TEXT \"0123456789012345678901234567890123456789\"");
    assert_eq!(t.errors(), [-150], "longer than the handler buffer");
}

/// A bare '#' is answered with an error: every '#' form must answer here.
#[test]
fn hash_never_hangs() {
    let mut t = T::new();
    t.run(":DATA:UPL #15hello");
    assert_eq!(t.d.upload, b"hello");
    // payload may hold ';', quotes and '#'
    assert_eq!(t.run(":DATA:UPL #16a;'\"#b;*IDN?"), "OWON,HDS307S,0,1.0\n");
    assert_eq!(t.d.upload, b"a;'\"#b");
    t.run(":DATA:UPL #210abcdefghij");
    assert_eq!(t.d.upload, b"abcdefghij");
    t.run(":DATA:UPL #10");
    assert_eq!(t.d.upload, b"");
    assert!(t.errors().is_empty());
    for bad in [
        "#",
        " #",
        "#;*OPC",
        "#0",
        ":DATA:UPL #",
        ":DATA:UPL #0abc",
        ":DATA:UPL #19abc",
        ":DATA:UPL #2x1abc",
        ":DATA:UPL #",
        ":CH1:SCAL #",
        ":CH1:SCAL #H",
        "##",
        "*IDN?#",
    ] {
        let out = t.run(bad);
        assert_eq!(out, "", "{bad}");
        let e = t.errors();
        assert_eq!(e.len(), 1, "{bad}: {e:?}");
        assert!(e[0] <= -100 && e[0] >= -199, "{bad}: {e:?}");
    }
    // and the engine keeps answering afterwards
    assert_eq!(t.run("*IDN?"), "OWON,HDS307S,0,1.0\n");
}

#[test]
fn hash_error_codes() {
    let mut t = T::new();
    for (m, code) in [
        (":DATA:UPL #", -161),
        (":DATA:UPL #0abc", -161),
        (":DATA:UPL #19abc", -161),
        (":CH1:SCAL #H", -120),
        ("#", -110),
        (":DATA:UPL 5", -104),
    ] {
        t.run(m);
        assert_eq!(t.errors(), [code], "{m}");
    }
}

#[test]
fn block_len() {
    assert_eq!(definite_block_len(b"#15hello"), Some(8));
    assert_eq!(definite_block_len(b"#15hello;rest"), Some(8));
    assert_eq!(definite_block_len(b"#15hell"), None);
    assert_eq!(definite_block_len(b"#0"), None);
    assert_eq!(definite_block_len(b"#"), None);
    assert_eq!(definite_block_len(b"#9999999999"), None);
    assert_eq!(definite_block_len(b"#2"), None);
    assert_eq!(definite_block_len(b"x15hello"), None);
}

#[test]
fn whitespace_and_empty() {
    let mut t = T::new();
    assert_eq!(t.run(""), "");
    assert_eq!(t.run("   "), "");
    assert_eq!(t.run(";;"), "");
    assert_eq!(t.run("  *IDN?  ;  :CH1:SCAL   4 ; SCAL? "), "OWON,HDS307S,0,1.0;4\n");
    assert_eq!(t.run(":CH1:SCAL\t5"), "");
    assert_eq!(t.d.scale, 5.0);
    assert!(t.errors().is_empty());
}

/// Transport buffer smaller than the response: execute reports it, the engine state stays sane.
#[test]
fn output_overflow() {
    let mut t = T::new();
    for (msg, cap) in
        [(&b"*IDN?"[..], 4), (b":SYST:ERR?", 4), (b":CH1:SCAL?;SCAL?", 3), (b"*STB?", 1)]
    {
        let mut out = Sink::with_cap(cap);
        assert_eq!(t.s.execute(Transport::Usbtmc, &mut t.d, msg, &mut out), Err(Full), "{msg:?}");
    }
    assert!(t.errors().is_empty(), "overflow is not an SCPI error");
    assert_eq!(t.run("*IDN?"), "OWON,HDS307S,0,1.0\n");
}

#[test]
fn non_ascii_header() {
    let mut t = T::new();
    let mut out = Sink::new();
    t.s.execute(Transport::Usbtmc, &mut t.d, b":CH\xff:SCAL 1", &mut out).unwrap();
    t.s.execute(Transport::Usbtmc, &mut t.d, b"\x00", &mut out).unwrap();
    assert!(out.0.is_empty());
    assert_eq!(t.errors(), [-102, -110]);
}

/// The compound path follows the parsed header even when the handler fails.
#[test]
fn path_set_on_handler_error() {
    let mut t = T::new();
    t.run(":CH1:SCAL 99999;DISP ON");
    assert!(t.d.display, "DISP resolved under CH1");
    assert_eq!(t.errors(), [-222]);
    t.d.display = false;
    // -108 is a command error: the rest of the message does not run (488.2 6.1.6.1.3)
    t.run(":CH1:SCAL 1,2;DISP ON");
    assert!(!t.d.display);
    assert_eq!(t.errors(), [-108]);
}

/// A program that splits the reply at ';' must not take the second answer for the first query's.
#[test]
fn a_failed_query_keeps_its_empty_place_in_the_reply() {
    let mut t = T::new();
    t.d.scale = 7.0;
    assert_eq!(t.run(":MEAS:FREQ? CH3;:CH1:SCAL?"), ";7\n");
    assert_eq!(t.errors(), [-224]);
}

/// Binary replies (length prefix + samples) go out byte-exact, without ';' / '\n'.
#[test]
fn raw_binary_response() {
    let mut t = T::new();
    let mut out = Sink::new();
    t.s.execute(Transport::Usbtmc, &mut t.d, b":DATA:WAVE?", &mut out).unwrap();
    assert_eq!(out.0, [4, 0, 0, 0, 0x80, 0xff, b'\n', 0]);
    let mut out = Sink::new();
    t.s.execute(Transport::Usbtmc, &mut t.d, b"*OPC?;:DATA:WAVE?", &mut out).unwrap();
    assert_eq!(
        out.0,
        [b'1', 4, 0, 0, 0, 0x80, 0xff, b'\n', 0],
        "text then raw: no ';', no final '\\n'"
    );
    let mut out = Sink::new();
    t.s.execute(Transport::Usbtmc, &mut t.d, b":DATA:WAVE?;*OPC?", &mut out).unwrap();
    assert_eq!(out.0, [4, 0, 0, 0, 0x80, 0xff, b'\n', 0, b'1', b'\n'], "raw then text");
}

/// '\n' ends a program message: path back to the root, responses terminated, command-error skip
/// ends.
#[test]
fn newline_terminates_message() {
    let mut t = T::new();
    assert_eq!(t.run(":CH1:SCAL 2\nSCAL?\n*OPC?"), "1\n");
    assert_eq!(t.errors(), [-113], "SCAL? after \\n starts at the root");
    assert_eq!(t.run(":CH1:SCAL?\n:CH1:DISP?\n"), "2\n0\n");
    assert_eq!(t.run(":FOO;*OPC?\n*OPC?"), "1\n", "command error skips to the terminator only");
    assert_eq!(t.errors(), [-113]);
    assert_eq!(t.run(":DISP:TEXT 'a\nb'"), "");
    assert_eq!(t.d.text, "a\nb");
}

/// Trailing whitespace belongs to a block payload at the end of a message.
#[test]
fn block_payload_trailing_whitespace() {
    let mut t = T::new();
    t.run(":DATA:UPL #14ab \n");
    assert_eq!(t.d.upload, b"ab \n");
    t.run(":DATA:UPL #13ab ");
    assert_eq!(t.d.upload, b"ab ");
    assert_eq!(t.run(":DATA:UPL #12\n\n;*OPC?"), "1\n");
    assert_eq!(t.d.upload, b"\n\n");
    assert!(t.errors().is_empty());
}

/// Values with a suffix select a choice by their text.
#[test]
fn choice_by_text() {
    let mut t = T::new();
    for (p, v) in [("4K", 0), ("4k", 0), ("40K", 1), ("10X", 2), ("AUTO", 3), ("auto", 3)] {
        t.run(&std::format!(":DATA:DEPM {p}"));
        assert_eq!(t.d.count, v, "{p}");
    }
    t.run(":DATA:DEPM 8K");
    t.run(":DATA:DEPM '4K'");
    t.run(":DATA:DEPM");
    assert_eq!(t.errors(), [-224, -104, -109]);
}

/// Parameters checked before the action (handlers call done(); common commands always).
#[test]
fn excess_params_do_not_execute() {
    let mut t = T::new();
    t.run("*RST 5");
    assert_eq!(t.d.resets, 0);
    t.run("*CLS 1");
    t.run(":CH1:DISP ON,1");
    assert!(!t.d.display);
    assert_eq!(t.errors(), [-108, -108, -108]);
}

/// 488.2 mandatory common commands + status byte.
#[test]
fn status_byte_and_enables() {
    let mut t = T::new();
    assert_eq!(t.run("*STB?;*ESE?;*SRE?;*TST?"), "0;0;0;0\n");
    t.run(":FOO");
    assert_eq!(t.s.status_byte(false), STB_EAV);
    assert_eq!(t.s.status_byte(true), STB_EAV | STB_MAV);
    t.run("*ESE 32;*SRE 36");
    assert_eq!(t.run("*ESE?;*SRE?"), "32;36\n");
    // ESR CME & ESE -> ESB; ESB|EAV & SRE -> RQS
    assert_eq!(t.run("*STB?"), "100\n");
    t.run("*SRE 255");
    assert_eq!(t.run("*SRE?"), "191\n", "RQS bit not settable");
    t.run("*ESR?");
    assert_eq!(t.s.status_byte(false), STB_EAV | STB_RQS);
    t.run("*CLS");
    assert_eq!(t.s.status_byte(false), 0);
    t.run("*ESE 256");
    t.run("*ESE");
    t.run("*WAI");
    assert_eq!(t.errors(), [-222, -109]);
}

// Own decimal conversion vs core's parse (correctly rounded).
#[test]
fn decimal_value_matches_core() {
    use crate::params::decimal_value;
    use std::format;
    use std::string::ToString;
    let fixed = [
        "0",
        "-0",
        "+1",
        "1.5",
        "0.1",
        "-0.001",
        "1E3",
        "1e-3",
        "2.5E+2",
        ".5",
        "5.",
        "007.250",
        "123456789012345678",
        "1234567890123456789012",
        "0.000000000000000000000123",
        "9007199254740993",
        "1E22",
        "1E23",
        "1E-22",
        "1E-23",
        "4.9E-324",
        "1.7976931348623157E308",
        "1E309",
        "1E-400",
        "3.14159265358979323846",
        "500E-6",
        "1E99999999",
    ];
    let check = |t: &str| {
        let want: f64 = t.parse().unwrap();
        let got = decimal_value(t.as_bytes()).unwrap().0.to_f64();
        if want == 0.0 || want.is_infinite() || got == want {
            assert!(got == want || (want == 0.0 && got.abs() < 1e-300), "{t}: {got:e} vs {want:e}");
        } else {
            let rel = ((got - want) / want).abs();
            assert!(rel < 1e-15, "{t}: {got:e} vs {want:e} rel {rel:e}");
        }
    };
    for t in fixed {
        check(t);
    }
    // fast path: <= 15 digits, |exp| <= 22 -> bit-exact
    let mut x = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..20000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let mant = x % 1_000_000_000_000_000;
        let frac = (x >> 50) as usize % 8;
        let exp = ((x >> 40) % 45) as i32 - 22;
        let ms = mant.to_string();
        let t = if frac > 0 && frac < ms.len() {
            format!("{}.{}E{}", &ms[..ms.len() - frac], &ms[ms.len() - frac..], exp)
        } else {
            format!("{ms}E{exp}")
        };
        let want: f64 = t.parse().unwrap();
        let got = decimal_value(t.as_bytes()).unwrap().0.to_f64();
        let e10 = exp - if frac > 0 && frac < ms.len() { frac as i32 } else { 0 };
        if (-22..=22).contains(&e10) {
            assert_eq!(got.to_bits(), want.to_bits(), "{t}");
        } else {
            assert!(((got - want) / want).abs() < 1e-15 || want == 0.0, "{t}: {got:e} vs {want:e}");
        }
    }
}

#[test]
fn scaled_applies_suffix_multipliers() {
    let v = |t: &str, units: &[&str]| Params::parse(t.as_bytes()).unwrap().scaled(units);
    let near = |got: Result<Dec, Error>, want: f64| {
        let g = got.unwrap().to_f64();
        assert!(((g - want) / want).abs() < 1e-12, "{g:e} vs {want:e}");
    };
    near(v("1V", &["V"]), 1.0);
    near(v("500mV", &["V"]), 0.5);
    near(v("500MV", &["V"]), 0.5); // 488.2: M = milli
    near(v("2", &["V"]), 2.0);
    near(v("1ms", &["S"]), 1e-3);
    near(v("5ns", &["S"]), 5e-9);
    near(v("200us", &["S"]), 200e-6);
    near(v("1kHz", &["HZ"]), 1e3);
    near(v("1MHz", &["HZ"]), 1e6); // exception: MHZ = mega
    near(v("1MAHZ", &["HZ"]), 1e6);
    near(v("1MOHM", &["OHM"]), 1e6);
    near(v("1Vpp", &["V", "VPP"]), 1.0);
    near(v("10mVpp", &["V", "VPP"]), 10e-3);
    near(v("1m", &["V"]), 1e-3);
    assert_eq!(v("1X", &["V"]), Err(Error::INVALID_SUFFIX));
    assert_eq!(v("ON", &["V"]), Err(Error::DATA_TYPE));
}

/// A bare `A` / `MA` is the ampere (milliampere), so a list without it refuses the suffix instead
/// of reading atto / mega.
#[test]
fn scaled_refuses_the_ampere_where_it_is_no_unit() {
    let v = |t: &str, units: &[&str]| Params::parse(t.as_bytes()).unwrap().scaled(units);
    for t in ["1A", "1a", "1MA", "1mA"] {
        assert_eq!(v(t, &["V"]), Err(Error::INVALID_SUFFIX), "{t}");
        assert!(v(t, &["A"]).is_ok(), "{t}");
    }
    assert_eq!(v("1A", &["A"]).unwrap().to_f64(), 1.0);
    assert!((v("1mA", &["A"]).unwrap().to_f64() - 1e-3).abs() < 1e-15);
    assert!(v("1A", &[]).is_ok(), "no unit expected: the multiplier alone");
}

/// A suspending handler stops the message at its unit; resume re-runs that unit with the earlier
/// responses kept, the relative header base restored and the later units run once.
#[test]
fn suspend_resume_keeps_order_and_base() {
    let mut t = T::new();
    let mut out = Sink::new();
    let msg = b":CH1:SCAL?;:DATA:SLOW?;WAVE?;:CH1:SCAL 3;SCAL?";
    assert_eq!(t.s.execute(Transport::Usbtmc, &mut t.d, msg, &mut out), Ok(Run::Suspended));
    assert!(t.s.owner().is_some());
    assert_eq!((t.d.waits, t.d.scale), (1, 0.0));
    let before = out.0.clone();
    // the answer of `:CH1:SCAL?` is written before the suspension
    assert_eq!(before, b"0");
    // not ready yet: suspends again, nothing written
    assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Ok(Run::Suspended));
    assert_eq!((t.d.waits, out.0.len()), (2, before.len()));
    t.d.ready = true;
    assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Ok(Run::Complete));
    assert!(!t.s.owner().is_some());
    assert_eq!((t.d.waits, t.d.scale), (2, 3.0));
    let mut want = before.clone();
    want.extend_from_slice(&[2, 0, 0, 0, 7, 9, 4, 0, 0, 0, 0x80, 0xff, b'\n', 0]);
    // relative header SCAL? after :CH1:SCAL 3 -> CH1 base; text after raw: no ';'
    want.extend_from_slice(b"3\n");
    assert_eq!(out.0, want);
    assert_eq!(t.errors(), Vec::<i16>::new());
    // the same unit again in a new message suspends again (get_slow took `ready` of the device)
    let mut out = Sink::new();
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"DATA:SLOW?", &mut out),
        Ok(Run::Suspended)
    );
}

/// Device clear drops a suspended message; resume then completes with nothing written.
#[test]
fn device_clear_drops_suspension() {
    let mut t = T::new();
    let mut out = Sink::new();
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b":DATA:SLOW?;:CH1:SCAL 5", &mut out),
        Ok(Run::Suspended)
    );
    t.s.device_clear();
    assert!(!t.s.owner().is_some());
    t.d.ready = true;
    assert_eq!(t.s.resume(&mut t.d, b":DATA:SLOW?;:CH1:SCAL 5", &mut out), Ok(Run::Complete));
    assert_eq!((out.0.len(), t.d.scale), (0, 0.0));
}

// Dec::ratio against host u128 division (exact rational rounded half away from zero), and the order
// of Dec against the rational order.
#[test]
fn dec_ratio_and_order_exact() {
    // 1.234567 div at 1000 s/div in ps, and the same over a V/div of 10^11
    let long = Dec { neg: false, mant: 1_234_567, exp: -6 };
    let ps = Scale { num: 1_000_000_000_000_000, ..Scale::ONE };
    assert_eq!(long.ratio(ps, i64::MAX as u64), 1_234_567_000_000_000);
    assert_eq!(long.ratio(Scale { num: 25, pow10: 6, den: 100_000_000_000 }, 1 << 20), 0);
    assert_eq!(long.ratio(Scale { num: 25, pow10: 16, den: 100_000_000_000 }, 1 << 30), 3_086_418);
    let mut x = 0x1234_5678_9abc_def1u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..200_000 {
        let digits = 1 + (next() % 19) as u32;
        let mant = next() % 10u64.pow(digits);
        let neg = next() & 1 == 1;
        let exp = (next() % 30) as i32 - 24;
        let k = (next() % 7) as i32 - 3;
        // the app's scales: a short number with trailing zeros (a 1-2-5 table, a probe factor)
        let num = (1 + next() % 100) * 10u64.pow((next() % 8) as u32);
        let den = (1 + next() % 1000) * 10u64.pow((next() % 8) as u32);
        let cap = [1u64, 100, 1 << 32, 9_000_000_000_000_000_000 >> 20][(next() % 4) as usize];
        let d = Dec { neg, mant, exp };
        let e = exp + k;
        let (n, dd) = if e >= 0 {
            (u128::from(mant) * u128::from(num) * 10u128.pow(e as u32), u128::from(den))
        } else {
            (u128::from(mant) * u128::from(num), u128::from(den) * 10u128.pow((-e) as u32))
        };
        let q = ((2 * n + dd) / (2 * dd)).min(u128::from(cap)) as i64;
        let got = d.ratio(Scale { num, pow10: k, den }, cap);
        let want = if neg { -q } else { q };
        // exact up to 17 digits, a longer mantissa may miss a half count in its last digits
        let slack = u64::from(digits > 17);
        assert!(got.abs_diff(want) <= slack, "{d:?} x {num} e{k} / {den} cap {cap}: {got} {want}");
        // order against a second value with nearby exponent
        let o = Dec {
            neg: next() & 1 == 1,
            mant: next() % 10u64.pow(1 + (next() % 19) as u32),
            exp: exp + (next() % 5) as i32 - 2,
        };
        let base = d.exp.min(o.exp);
        let val = |v: Dec| -> i128 {
            let m = i128::from(v.mant) * 10i128.pow((v.exp - base) as u32);
            if v.neg { -m } else { m }
        };
        assert_eq!(d.cmp(&o), val(d).cmp(&val(o)), "{d:?} vs {o:?}");
    }
}

/// Two spellings of one number are equal, and the operators order as the numbers do.
#[test]
fn dec_compares_by_value() {
    let dec = |neg, mant, exp| Dec { neg, mant, exp };
    assert_eq!(dec(false, 1, 1), dec(false, 10, 0));
    assert_eq!(dec(true, 0, 3), Dec::int(0), "-0");
    assert_ne!(dec(true, 1, 0), dec(false, 1, 0));
    assert!(dec(true, 2, 0) < dec(true, 15, -1) && Dec::int(5) >= dec(false, 50, -1));
}

/// A suffix on a plain number, integer or boolean is -138, another unit than the item's is -131;
/// both change nothing (`LOAD 1k` is not 1 ohm).
#[test]
fn suffix_on_plain_items_is_an_error() {
    let mut t = T::new();
    t.d.scale = 5.0;
    t.d.count = 5;
    t.d.display = false;
    for (m, code) in [
        (":DATA:NUMB 1k", -138),
        (":DATA:NUMB 3 V", -138),
        (":DATA:COUN 1k", -138),
        (":CH1:DISP 1k", -138),
        (":DATA:PCT 5k", -131),
        (":DATA:PCT 5V", -131),
    ] {
        t.run(m);
        assert_eq!(t.errors(), [code], "{m}");
    }
    assert_eq!((t.d.scale, t.d.count, t.d.display), (5.0, 5, false));
    t.run("*ESE 1k");
    assert_eq!(t.errors(), [-138]);
    assert_eq!(t.run("*ESE?"), "0\n");
    // the plain forms still work
    t.run(":DATA:NUMB 1.5");
    assert_eq!(t.d.scale, 1.5);
    t.run(":DATA:COUN 7;:CH1:DISP 1");
    assert_eq!((t.d.count, t.d.display), (7, true));
    assert!(t.errors().is_empty());
    // a unit item names its unit: `%` (also spaced and lower case), nothing else, no multiplier
    for (p, v) in [("60%", 60.0), ("60 %", 60.0), ("60", 60.0)] {
        t.run(&std::format!(":DATA:PCT {p}"));
        assert_eq!(t.d.scale, v, "{p}");
    }
    assert!(t.errors().is_empty());
    // scaled with a unit table: LOAD-style ohm values
    for (p, v) in [
        ("1k", 1000.0),
        ("1kOHM", 1000.0),
        ("50", 50.0),
        ("2 MOHM", 2e6),
        ("1 OHM", 1.0),
        ("1m", 0.001),
    ] {
        t.run(&std::format!(":DATA:OHM {p}"));
        assert_eq!(t.d.scale, v, "{p}");
    }
    assert!(t.errors().is_empty());
    t.run(":DATA:OHM 1V");
    assert_eq!(t.errors(), [-131]);
}
/// IEEE 488.2 7.7.2.1: whitespace may precede the exponent `E`: `1 E3` = 1000 in every numeric
/// item.
#[test]
fn space_before_exponent() {
    let mut t = T::new();
    t.run(":CH1:SCAL 1 E1");
    assert_eq!((t.d.scale, t.d.last_suffix.as_str()), (10.0, ""));
    for m in [
        ":DATA:NUMB 1 E3",
        ":DATA:NUMB 1  e+3",
        ":DATA:PCT 1 E3",
        ":DATA:OHM 1 E3",
        ":DATA:OHM 1 E3 OHM",
    ] {
        t.d.scale = -1.0;
        t.run(m);
        assert_eq!(t.d.scale, 1000.0, "{m}");
    }
    t.run(":DATA:COUN 1 E3");
    assert_eq!(t.d.count, 1000);
    t.d.display = true;
    t.run(":CH1:DISP 0 E3");
    assert!(!t.d.display);
    assert!(t.errors().is_empty());
    // an E that is no exponent stays a suffix
    for (p, suf) in [("1 EX", "EX"), ("1 E", "E"), ("1 EV", "EV")] {
        t.run(&std::format!(":CH1:SCAL {p}"));
        assert_eq!((t.d.scale, t.d.last_suffix.as_str()), (1.0, suf), "{p}");
    }
}

/// `#0` and a cut block: -161 once, nothing of the rest of the transfer runs (a '\n' in the payload
/// is payload), the next message works.
#[test]
fn bad_block_swallows_the_rest_of_the_message() {
    let mut t = T::new();
    for m in [
        ":DATA:UPL #0abc\n:CH1:SCAL 7\n:CH1:SCAL 8",
        ":DATA:UPL #299abc\n:CH1:SCAL 7",
        ":DATA:UPL #\n:CH1:SCAL 7",
        ":DATA:UPL #;:CH1:SCAL 7\n:CH1:SCAL 8",
        ":DATA:UPL #3\n:CH1:SCAL 7",
    ] {
        t.d.scale = 0.0;
        assert_eq!(t.run(m), "", "{m}");
        assert_eq!(t.errors(), [-161], "{m}");
        assert_eq!(t.d.scale, 0.0, "{m}");
        t.run(":CH1:SCAL 3");
        assert_eq!(t.d.scale, 3.0, "next message after {m}");
        assert!(t.errors().is_empty());
    }
    // non-decimal numeric data and complete blocks are no bad blocks
    t.run(":CH1:SCAL #H10\n:DATA:COUN 2");
    assert_eq!((t.d.scale, t.d.count), (16.0, 2));
    assert!(t.errors().is_empty());
}

/// A part taken back leaves the reply unchanged, the owed ';' included; a counted block carries its
/// length.
#[test]
fn response_takes_a_part_back_and_counts_a_block() {
    let mut sink = Sink::with_cap(12);
    let mut out = Response {
        out: &mut sink,
        last_text: false,
        answered: false,
        separator_due: false,
        raw: false,
        failed: false,
        wrote: false,
    };
    out.begin();
    out.write_str("ab").unwrap();
    out.end();
    out.begin();
    let before = out.mark();
    assert!(out.write_str("cd").and_then(|()| out.write_str("0123456789")).is_err());
    out.rollback(before);
    out.write_str("ef").unwrap();
    out.end();
    out.begin();
    out.counted(|out| out.bytes(&[7, 8, 9])).unwrap();
    assert_eq!(out.room(), 0);
    assert_eq!(sink.0, b"ab;ef\x03\0\0\0\x07\x08\x09");
}

/// A length of 0 in front of the bytes of a failed body would shift every answer after it.
#[test]
fn a_counted_response_whose_body_fails_leaves_no_byte() {
    let mut sink = Sink::new();
    let mut out = Response {
        out: &mut sink,
        last_text: false,
        answered: false,
        separator_due: false,
        raw: false,
        failed: false,
        wrote: false,
    };
    out.begin();
    out.write_str("ab").unwrap();
    out.end();
    out.begin();
    let failed = out.counted(|out| out.bytes(&[7, 8]).and(Err(Error::DATA_STALE)));
    assert_eq!(failed, Err(Error::DATA_STALE));
    out.end();
    out.begin();
    out.write_str("cd").unwrap();
    out.end();
    assert_eq!(sink.0, b"ab;cd");
}

/// 488.2 MAV: the answers of the same message in front of `*STB?` wait in the output queue.
#[test]
fn stb_query_shows_mav_behind_another_answer() {
    let mut t = T::new();
    t.run("*CLS");
    assert_eq!(t.run("*STB?"), "0\n");
    assert_eq!(t.run("*ESE?;*STB?"), "0;16\n");
}

/// A binary answer in front of `*STB?` waits in the output queue like a text answer.
#[test]
fn stb_query_shows_mav_behind_a_binary_answer() {
    let mut t = T::new();
    t.run("*CLS");
    let mut out = Sink::new();
    t.s.execute(Transport::Usbtmc, &mut t.d, b":DATA:WAVE?;*STB?", &mut out).unwrap();
    assert_eq!(out.0, [4, 0, 0, 0, 0x80, 0xff, b'\n', 0, b'1', b'6', b'\n']);
}

#[test]
fn an_unknown_common_command_with_a_parameter_is_an_undefined_header() {
    let mut t = T::new();
    t.errors();
    for message in ["*FOO 1", "*FOO? 1", "*IDN 1"] {
        t.run(message);
        assert_eq!(t.errors(), [-113], "{message}");
    }
    t.run("*IDN? 1");
    assert_eq!(t.errors(), [-108]);
}
