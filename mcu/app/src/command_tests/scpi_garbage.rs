//! Random-input test: the real SCPI tree on random messages built from its own keywords, run the
//! way the fw runs a message (facts, execute, suspensions, `apply_ops`) on one unit that lives
//! through all rounds. Never a panic; a message ends within a bounded number of resumes; the ops it
//! queued apply.
use super::*;
use crate::scpi_tree::{Need, ScreenRead};
use scpi::{Item, Node};

#[path = "../../../testdata/garbage.rs"]
mod garbage;

/// Every keyword path of the tree (the keywords of a node and of all its ancestors) and every
/// single keyword.
fn paths(
    nodes: &'static [Node<Instrument>],
    prefix: &mut Vec<&'static str>,
    out: &mut Vec<Vec<&'static str>>,
) {
    for n in nodes {
        prefix.push(n.keyword);
        out.push(prefix.clone());
        paths(n.item.children(), prefix, out);
        prefix.pop();
    }
}

/// A keyword as sent: long form, short form (the leading capitals), any letter case.
fn keyword(rng: &mut garbage::Lcg, k: &str) -> String {
    let short_len = k.find(|c: char| c.is_ascii_lowercase()).unwrap_or(k.len());
    let s = if rng.chance(2) { &k[..short_len.max(1)] } else { k };
    match rng.below(4) {
        0 => s.to_ascii_lowercase(),
        1 => s.to_ascii_uppercase(),
        _ => s.into(),
    }
}

/// Numbers at and past the limits an argument can have: 0, signs, the integer widths, the decades a
/// unit spans, the f64 range, and text that is no number.
const NUMBERS: &[&str] = &[
    "0",
    "-0",
    "1",
    "-1",
    "2",
    "3",
    "7",
    "8",
    "9",
    "15",
    "16",
    "31",
    "32",
    "63",
    "64",
    "127",
    "128",
    "255",
    "256",
    "1000",
    "1023",
    "1024",
    "4095",
    "4096",
    "32767",
    "32768",
    "65535",
    "65536",
    "8191",
    "8192",
    "16383",
    "16384",
    "1048576",
    "2147483647",
    "2147483648",
    "-2147483648",
    "-2147483649",
    "4294967295",
    "4294967296",
    "9007199254740993",
    "18446744073709551616",
    "1e-12",
    "1e-9",
    "1e-6",
    "1e-3",
    "0.001",
    "0.5",
    "1e3",
    "1e6",
    "1e9",
    "1e12",
    "1e15",
    "1e30",
    "1e100",
    "1e308",
    "1.7976931348623157e308",
    "1e309",
    "-1e309",
    "4.9e-324",
    "1e-400",
    "NAN",
    "INF",
    "-INF",
    "+.",
    ".",
    "-",
    "+",
    "e",
    "1e",
    "1e+",
    "1.2.3",
    "0x10",
    "1,5",
    "--1",
    "00000000000000000000000001",
    "1e99999999999",
];
const UNITS: &[&str] = &[
    "", "", "", "V", "mV", "uV", "KV", "S", "s", "ms", "us", "ns", "ps", "Hz", "KHz", "MHz", "GHz",
    "%", "DEG", "X", "K", "M", "dB",
];
const CHOICES: &[&str] = &[
    "ON", "OFF", "AUTO", "NORMal", "SINGle", "AC", "DC", "GND", "RISE", "FALL", "SINE", "SQUare",
    "RAMP", "PULSe", "DC", "1X", "10X", "100X", "1000X", "20M", "FULL", "SAMPle", "PEAK",
    "AVERage", "OSC", "DMM", "AG", "CH1", "CH2", "EXT", "1K", "4K", "8K", "16K", "32K", "64K",
    "RUN", "STOP", "SCOPe", "NEXT", "ALL", "MAX", "MIN", "DEF",
];

/// Values inside the usual limits, so that a share of the sets is accepted and reaches the
/// handlers' state.
const PLAUSIBLE: &[&str] = &[
    "0", "1", "2", "5", "10", "50", "100", "0.5", "200mV", "1V", "2V", "10us", "1ms", "500us",
    "100Hz", "1KHz", "10%", "-1", "-0.5", "3",
];

fn number(rng: &mut garbage::Lcg) -> String {
    if rng.chance(2) {
        return (*rng.pick(PLAUSIBLE)).into();
    }
    let n = if rng.chance(6) {
        std::format!("{}", i64::from(rng.u32() as i32) * i64::from(rng.below(1 << 20)))
    } else {
        (*rng.pick(NUMBERS)).into()
    };
    std::format!("{n}{}", rng.pick(UNITS))
}

fn argument(rng: &mut garbage::Lcg, words: &[&'static str]) -> String {
    match rng.below(10) {
        0..=3 => number(rng),
        4 | 5 => {
            let k = *rng.pick(CHOICES);
            keyword(rng, k)
        }
        6 => {
            let k = *rng.pick(words);
            keyword(rng, k)
        }
        7 => {
            // block data: right and wrong length digits, cut data
            let data = rng.below(40) as usize;
            let digits = rng.below(11);
            let len = match rng.below(3) {
                0 => data as u64,
                1 => data as u64 + u64::from(rng.below(100)),
                _ => u64::from(rng.u32()),
            };
            let mut s = std::format!("#{digits}");
            if digits > 0 {
                s.push_str(&std::format!("{len:0w$}", w = digits as usize));
            }
            for _ in 0..data.min(rng.below(40) as usize) {
                s.push((b'a' + rng.below(26) as u8) as char);
            }
            s
        }
        8 => {
            let n = rng.below(20) as usize;
            std::format!("\"{}\"", String::from_utf8_lossy(&rng.bytes(n)).replace('"', ""))
        }
        _ => std::format!("'{}'", rng.pick(&["", "a b", "x", "1", "%d"])),
    }
}

/// One message: 1..6 units `;`-joined, each a tree path (absolute or relative) with `?` or
/// arguments.
fn message(rng: &mut garbage::Lcg, all: &[Vec<&'static str>], words: &[&'static str]) -> Vec<u8> {
    if rng.chance(12) {
        let n = rng.below(97) as usize;
        return rng.bytes(n);
    }
    let mut m = String::new();
    for u in 0..1 + rng.below(6) {
        if u > 0 {
            m.push(';');
        }
        match rng.below(14) {
            0 => m.push_str(rng.pick(&[
                "*IDN?", "*RST", "*CLS", "*ESR?", "*STB?", "*ESE 255", "*SRE 255", "*ESE?", "*OPC",
                "*OPC?", "*WAI", "*TRG", "*TST?",
            ])),
            _ => {
                let p = rng.pick(all);
                let from = if rng.chance(6) { rng.below(p.len() as u32) as usize } else { 0 };
                if from == 0 && !(u > 0 && rng.chance(3)) {
                    m.push(':');
                }
                for (j, k) in p[from..].iter().enumerate() {
                    if j > 0 {
                        m.push(':');
                    }
                    m.push_str(&keyword(rng, k));
                }
                match rng.below(5) {
                    0 | 1 => m.push('?'),
                    _ => {
                        if rng.chance(8) {
                            m.push('?');
                        }
                        for a in 0..rng.below(4) {
                            m.push_str(if a == 0 {
                                " "
                            } else {
                                rng.pick(&[",", ", ", " ,", ";"])
                            });
                            m.push_str(&argument(rng, words));
                        }
                    }
                }
            }
        }
    }
    let mut b = m.into_bytes();
    if !b.is_empty() && rng.chance(5) {
        let i = rng.below(b.len() as u32) as usize;
        b[i] = rng.byte();
    }
    if !b.is_empty() && rng.chance(5) {
        let n = rng.below(b.len() as u32 + 1) as usize;
        b.truncate(n);
    }
    b
}

/// Prints the message of a round that panics.
struct ShowOnPanic<'a>(&'a [u8]);

impl Drop for ShowOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            std::eprintln!("message: {:?}", String::from_utf8_lossy(self.0));
        }
    }
}

/// What a round reached, to show the test goes past the parser into the handlers and the apply.
#[derive(Default, Debug)]
struct Reached {
    /// Messages that completed with a reply.
    answered: u32,
    /// Messages that queued ops (a set the tree accepted).
    queued: u32,
    /// Messages after which `apply_ops` ran with ops.
    applied: u32,
    suspensions: u32,
    /// Messages whose output overflowed the sink.
    overflowed: u32,
}

/// One message the way the fw runs it: facts, execute, the suspensions the fw resumes (screen
/// read-out, decode page, drained reply), then the ops of the message into the App (`apply_ops`)
/// and what the main loop derives from the menu (`menu_choices`, `apply_menu`). Not covered: the
/// register writes the engine model does not log, the REF store (`menu_synced` is a stub), the fw's
/// burst trigger, self-cal start, DMM plan and redraw after the ops (fw pass/scpi_link.rs).
fn run_message(u: &mut Unit, rng: &mut garbage::Lcg, msg: &[u8], reached: &mut Reached) {
    let mut facts = u.sync();
    facts.screen_available = rng.chance(4) || facts.screen_available;
    facts.stopped = rng.chance(3);
    facts.fft.on = rng.chance(5);
    facts.screen_len = rng.below(facts.screen_len as u32 + 1) as usize;
    facts.seg = SegFacts {
        count: rng.below(256) as u8,
        index: rng.below(256) as u8,
        time_clocks: u64::from(rng.u32()) * u64::from(rng.u32()),
    };
    let mut out = if rng.chance(6) { Sink::with_cap(rng.below(300) as usize) } else { Sink::new() };
    let mut steps = garbage::Budget::new(40);
    let mut run = u.scpi.execute(
        Transport::Usbtmc,
        &mut Remote::new(&mut u.i, &u.app, &facts),
        msg,
        &mut out,
    );
    while run == Ok(Run::Suspended) {
        steps.tick();
        reached.suspensions += 1;
        let need = u.i.suspended.start(0);
        let read = if let Some(Need::Page { .. } | Need::Room { .. }) = need {
            if matches!(need, Some(Need::Room { .. })) {
                out.0.clear();
            }
            assert!(u.i.suspended.poll(0, true));
            ScreenRead::Idle
        } else if need.is_some() {
            match rng.below(3) {
                0 => ScreenRead::NoRecord,
                1 => ScreenRead::Idle,
                _ => {
                    let codes: Vec<i8> = (0..rng.below(facts.screen_len as u32 + 1))
                        .map(|_| rng.byte() as i8)
                        .collect();
                    let r = u.scpi.resume(
                        &mut Remote::resumed(&mut u.i, &u.app, &facts, ScreenRead::Ready(&codes)),
                        msg,
                        &mut out,
                    );
                    run = r;
                    continue;
                }
            }
        } else {
            // a suspension that names no need: the fw resumes it at its deadline
            ScreenRead::NoRecord
        };
        run = u.scpi.resume(&mut Remote::resumed(&mut u.i, &u.app, &facts, read), msg, &mut out);
    }
    match run {
        Ok(_) => reached.answered += u32::from(!out.0.is_empty()),
        Err(_) => {
            // the transport drops the partial reply and the message
            reached.overflowed += 1;
            u.scpi.device_clear();
        }
    }
    if u.i.has_pending() {
        reached.queued += 1;
        let _ = crate::scpi_link::apply_ops(
            &mut u.app,
            &mut u.engine,
            &mut u.menu,
            &mut u.i,
            |_| ui::refs::RefMenuWrite { display: 0 },
            rng.u32(),
        );
        // applied = the ops left the queue (read from the instrument)
        reached.applied += u32::from(!u.i.has_pending());
    }
    let mut user = *u.app.user;
    apply_menu(&mut user, &menu_choices(&u.app.settings, &u.engine), NO_MEANS, None);
}

/// 10 x the shared round count: a round is one message and runs in microseconds.
const ROUNDS: u32 = 10 * garbage::ROUNDS;

#[test]
fn real_tree_survives_random_messages() {
    let mut all = Vec::new();
    paths(&TREE, &mut Vec::new(), &mut all);
    let mut words: Vec<&'static str> = all.iter().map(|p| *p.last().unwrap()).collect();
    words.sort_unstable();
    words.dedup();
    let mut u = Unit::boot();
    let mut reached = Reached::default();
    garbage::run("real scpi tree", 0x5C91_7001, ROUNDS, |rng, round| {
        let msg = message(rng, &all, &words);
        let _show = ShowOnPanic(&msg);
        run_message(&mut u, rng, &msg, &mut reached);
        if round % 16 == 0 {
            // the error queue drains: a bounded number of entries
            let mut steps = garbage::Budget::new(64);
            loop {
                steps.tick();
                let mut out = Sink::new();
                let facts = u.sync();
                let _ = u.scpi.execute(
                    Transport::Usbtmc,
                    &mut Remote::new(&mut u.i, &u.app, &facts),
                    b":SYSTem:ERRor?",
                    &mut out,
                );
                if out.0.starts_with(b"0,") {
                    break;
                }
            }
        }
    });
    std::eprintln!("real scpi tree: {reached:?}");
    // past the parser: handlers answered, sets queued ops and the ops applied; suspensions resumed;
    // sinks overflowed
    assert!(reached.answered > 200, "{reached:?}");
    assert!(reached.queued > 100, "{reached:?}");
    assert_eq!(reached.queued, reached.applied);
    assert!(reached.suspensions > 0, "{reached:?}");
    assert!(reached.overflowed > 0, "{reached:?}");
    // still serving a good message afterwards
    u.scpi.device_clear();
    assert_eq!(u.scpi(":CH1:PROBe 1X;:CH1:PROBe?"), "1X");
}

/// A huge generator value clamps: a pulse width of more than a period is the largest duty, an
/// offset past the room is the largest offset (round-seeds 0x742b3405 and 0xe7d0134d of
/// `real_tree_survives_random_messages`, messages `:func:WIDT 273848469157800` and
/// `:FUNCtion:OFFSet 1e100`).
#[test]
fn gen_value_overflows() {
    let mut u = Unit::boot();
    let _ = u.scpi(":FUNCtion PULS");
    let _ = u.scpi(":FUNCtion:WIDTh 273848469157800");
    assert_eq!(u.scpi(":FUNCtion:DTYCycle?"), "999.000");
    let _ = u.scpi(":FUNCtion:OFFSet 1e100");
    // the offset sits at the room the amplitude leaves: the high level is at the peak, the same as
    // a value just past it
    let (high, offset) = (u.scpi(":FUNCtion:HIGHt?"), u.scpi(":FUNCtion:OFFSet?"));
    let _ = u.scpi(":FUNCtion:OFFSet 5");
    assert_eq!((u.scpi(":FUNCtion:HIGHt?"), u.scpi(":FUNCtion:OFFSet?")), (high, offset));
    let _ = u.scpi(":FUNCtion:OFFSet -1e100");
    assert_eq!(u.scpi(":FUNCtion:AMPLitude?"), "1.000000e+00");
    assert_eq!(u.scpi(":FUNCtion:HIGHt?"), "-2.500000e-01");
}
