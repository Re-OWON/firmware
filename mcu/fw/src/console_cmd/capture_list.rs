//! The bus accesses of the fw with a running capture, as a register list for the replay on the
//! co-simulation model (list ops: `fpga/common/verify/README.md`, "List ops"): `write_capture_list`
//! runs boot, the set-up and the passes on the harness, whose take rows answer from `Capture`. A
//! read decides nothing in the replay: a status poll stays one read, and before the first word of a
//! window the list waits for take_ready of the replayed FPGA (`Q`), because its record ends at
//! another moment than the one here.
use super::host_harness::{Harness, drive_with};
use crate::clock::{self, CYCLES_PER_MS};
use fpga_model::{Answers, Behaviour, Fmt, Record, RegFile, Take, Written};
use fpgamap::regs::{addr, status};
use std::{format, string::String, vec::Vec};

const CYCLES_PER_US: u32 = CYCLES_PER_MS / 1000;
/// Core clock period of the FPGA, the unit of the sample interval rows.
const CORE_NS: u64 = 8;
/// The generator signal of the records (`SIGNAL_LINE`).
pub(crate) const SIGNAL_HZ: f64 = 1000.0;
pub(crate) const SIGNAL_LINE: &str = ":FUNC SIN;:FUNC:LOAD 50;FREQ 1000;AMPL 2;OFFS 0;:CHAN ON";
pub(crate) const TIME_BASE_LINE: &str = ":HORizontal:SCALe 1ms";
/// Peak of the records in codes.
const PEAK_CODES: f64 = 40.0;
/// Main passes with the capture running.
const PASSES: usize = 200;
/// Steps of the passes in ms, in turn: 2.33 ms on average, the scope's 20 s / 8671 passes.
pub(crate) const STEPS_MS: [u32; 3] = [2, 2, 3];
/// Bus time of one access in the replay (`cs_read`, `cs_write`).
const ACCESS_NS: u64 = 100;
/// Longest wait for take_ready in the replay: above the auto timeout of 0.54 s.
const READY_MAX_US: u32 = 1_500_000;

/// A capture that runs behind the harness FPGA: a record of the generator signal ends each time its
/// samples have had their time, or when the test says so (`by_hand`); the length and the interval
/// are the rows the fw wrote.
pub(crate) struct Capture {
    take: Take,
    by_hand: bool,
    started: u32,
    seen: u32,
    /// (accesses before it, us of fw time that passed there).
    waits: Vec<(usize, u32)>,
}

/// Elements and sample interval of the record the written rows ask for, None before they are there
/// or while no record can run.
fn asked(w: &Written) -> Option<(usize, usize, u64)> {
    if w.get(addr::RUN) == Some(0) || w.or(addr::STOP_REQ, 0) & 1 == 1 {
        return None;
    }
    let (pre, post) = (w.get(addr::PRE)? as usize, w.get(addr::POST)? as usize);
    let reload = u64::from(w.get(addr::SAMPLE_RELOAD_LO)?)
        | u64::from(w.or(addr::SAMPLE_RELOAD_HI, 0)) << 16;
    Some((pre, pre + 1 + post, (reload + 1) * CORE_NS))
}

/// The record that ends now: `codes` = CH1 and CH2 at a time in s from the trigger.
fn record(w: &Written, codes: impl Fn(f64) -> [i8; 2]) -> Option<Record> {
    let (pre, wanted, interval_ns) = asked(w)?;
    let fmt = match (w.or(addr::PEAK, 0) & 1, w.or(addr::INTERLEAVE, 0) & 1) {
        (1, _) => Fmt::Peak,
        (_, 1) => Fmt::Single,
        _ => Fmt::Dual,
    };
    let n = w.get(addr::RING_LOG2)? as u8;
    let length = wanted.min(Record::capacity(fmt, n));
    let per = fmt.per_elem();
    let trigger = pre.min(length - 1);
    let (ch1, ch2): (Vec<i8>, Vec<i8>) = (0..length * per)
        .map(|k| codes((k as f64 - (trigger * per) as f64) * interval_ns as f64 * 1e-9).into())
        .unzip();
    Some(Record::new(fmt, n, 0, [&ch1, &ch2], Some((trigger, 0))))
}

fn sine(t: f64) -> i8 {
    (PEAK_CODES * (core::f64::consts::TAU * SIGNAL_HZ * t).sin()).round() as i8
}

impl Capture {
    pub(crate) fn new() -> Self {
        let now = clock::host::peek();
        let take = Take::running();
        Capture { take, by_hand: false, started: now, seen: now, waits: Vec::new() }
    }

    /// Without a record until `finish`: a Normal sweep before its trigger.
    pub(crate) fn by_hand() -> Self {
        Capture { by_hand: true, ..Self::new() }
    }

    /// A record of the signals `codes` (time in s from the trigger -> CH1 and CH2) ends.
    pub(crate) fn finish(&mut self, bus: &RegFile<Answers>, codes: impl Fn(f64) -> [i8; 2]) {
        self.take.status |= status::DONE_ANY;
        self.take.finish(record(bus.written(), codes).expect("a capture runs"));
    }

    /// Before an access: the fw time since the last one, and the record that ended in it.
    pub(crate) fn pass_time(&mut self, bus: &RegFile<Answers>) {
        let now = clock::host::peek();
        let us = now.wrapping_sub(self.seen) / CYCLES_PER_US;
        if us > 0 {
            self.waits.push((bus.log().len(), us));
            self.seen = now;
        }
        let Some((_, elements, interval_ns)) = asked(bus.written()) else { return };
        let ran_us = u64::from(now.wrapping_sub(self.started) / CYCLES_PER_US);
        if !self.by_hand && ran_us * 1000 >= elements as u64 * interval_ns {
            self.finish(bus, |t| [sine(t); 2]);
            self.started = now;
        }
    }

    pub(crate) fn write(&mut self, reg: u8, value: u16, bus: &RegFile<Answers>) {
        self.take.write(reg, value, bus.written());
        // `stopped` of docs/developer/47-record-contract.md; `asked` ends the record in flight
        if reg == addr::STOP_REQ && value & 1 == 1 {
            self.take.status |= status::STOPPED;
        }
        if reg == addr::CMD_ARM {
            self.started = self.seen;
        }
    }

    pub(crate) fn read(&mut self, reg: u8, bus: &RegFile<Answers>) -> Option<u16> {
        self.take.read(reg, bus.written())
    }
}

/// The log as list lines; `marks` = (accesses before it, name).
fn lines(fpga: &RegFile<Answers>, waits: &[(usize, u32)], marks: &[(usize, &str)]) -> Vec<String> {
    let log = fpga.log();
    let (mut out, mut waits, mut marks) =
        (Vec::new(), waits.iter().peekable(), marks.iter().peekable());
    let (mut bus_ns, mut placed, mut i) = (0u64, false, 0);
    loop {
        while let Some((_, name)) = marks.next_if(|m| m.0 <= i) {
            out.push(format!("M {name}"));
        }
        while let Some((_, us)) = waits.next_if(|w| w.0 <= i) {
            // the accesses since the last wait had their share of the time
            let ns = u64::from(*us) * 1000;
            if ns > bus_ns {
                out.push(format!("D {:.1}", (ns - bus_ns) as f64 / 1000.0));
            }
            bus_ns = bus_ns.saturating_sub(ns);
        }
        let Some(&(kind, reg, value)) = log.get(i) else { return out };
        let mut n = 1;
        if kind == 'w' {
            out.push(format!("W {reg:02x} {value:04x}"));
            placed &= reg != addr::CMD_TAKE && reg != addr::CMD_REWINDOW;
        } else if reg == addr::RECORD_FIFO {
            if !placed {
                out.push(format!(
                    "Q {:02x} {:04x} {READY_MAX_US}",
                    addr::STATUS,
                    status::TAKE_READY
                ));
                placed = true;
            }
            let end = waits.peek().map_or(log.len(), |w| w.0.min(log.len()));
            n = log[i..end.max(i + 1)].iter().take_while(|a| (a.0, a.1) == ('r', reg)).count();
            out.push(format!("N {reg:02x} {n}"));
        } else {
            out.push(format!("R {reg:02x}"));
        }
        bus_ns += n as u64 * ACCESS_NS;
        i += n;
    }
}

/// Writes the list to the file `CAPTURE_LIST` names: boot, 1 ms/div and the generator on (looped to
/// both inputs in the replay), then `PASSES` main passes between the marks `live` and `end`.
#[test]
#[ignore = "writes the list of the co-simulation speed measurement"]
fn write_capture_list() {
    let path = std::env::var("CAPTURE_LIST").expect("CAPTURE_LIST=<file to write>");
    let mut h = Harness::boot_changed(drive_with(&[]), None, fpgamap::regs::MAP_REV_V3, |hw| {
        hw.fpga.ungated().2 = Some(Capture::new());
    });
    h.attach();
    let replies = [SIGNAL_LINE, TIME_BASE_LINE, ":HORizontal:SCALe?"].map(|l| h.line(l));
    let live = h.s.hw.fpga.ungated().0.log().len();
    for step in STEPS_MS.into_iter().cycle().take(PASSES) {
        h.pass_after(step);
    }
    let fpga = h.s.hw.fpga.ungated();
    let log = fpga.0.log();
    let takes = log[live..].iter().filter(|a| (a.0, a.1) == ('w', addr::CMD_TAKE)).count();
    let pops = log[live..].iter().filter(|a| (a.0, a.1) == ('r', addr::RECORD_FIFO)).count();
    let head = format!(
        "# capture list of fw/src/console_cmd/capture_list.rs: boot, {SIGNAL_LINE}, {TIME_BASE_LINE}, \
         {PASSES} passes\n# pass time 2.33 ms = 20 s / 8671 passes, the scope's LOOP? 20 s after LOOP CLEAR\n\
         # live part: {} accesses, {takes} takes, {pops} FIFO words\nA loop\n",
        log.len() - live
    );
    let list = lines(
        &fpga.0,
        &fpga.2.as_ref().unwrap().waits,
        &[(0, "start"), (live, "live"), (log.len(), "end")],
    );
    std::println!("{replies:?}\n{head}{} lines", list.len());
    assert!(takes > 10 && pops > 0, "the capture runs: {takes} takes, {pops} words");
    std::fs::write(path, head + &list.join("\n") + "\n").unwrap();
}
