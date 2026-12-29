//! Lists of rows that one fpgamap function reads or drives: the bus log of the function the fw uses
//! for them is the list. Default ramp (sh 11) unless `v3stim_lists` gives a '# ramp' header.
use super::*;
use scope_core::record_view::RecordView;
use scope_core::timebase::Tb;

/// The register file the fw functions run on.
type FwRegs = RegFile<(Answers, Otherwise)>;

/// The bus accesses of `f` as lines (a write = W, a read = R). An events poll
/// (`events::EventCounts::poll`) reads the answer `regs::events::ALL` (every bit may be set), so
/// the generated clear write covers each bit the FPGA could have set: the next poll sees only
/// events of the steps in between. A taken record is the one of row_take_short: from ring element
/// 0, its trigger element 16384, stopped 53 ms = 26500 elements of 2 us after its start.
pub(super) fn calls(f: impl FnOnce(&mut FwRegs)) -> Vec<String> {
    let answers = [
        (EVENTS, crate::regs::events::ALL),
        (TAKE_LEN, 26500),
        (TAKE_START, 0),
        (TAKE_REF, regs::take_ref::TAKE_TRIGGERED | 16384),
    ];
    let mut b = RegFile::with((Answers::new(&answers), Otherwise(0)));
    f(&mut b);
    b.log()
        .iter()
        .map(
            |&(op, r, x)| {
                if op == 'w' { format!("W {r:02x} {x:04x}") } else { format!("R {r:02x}") }
            },
        )
        .collect()
}

fn poll(b: &mut FwRegs) {
    crate::events::EventCounts::new().poll(b, &scope_core::readout::ReadOut::new());
}

/// The rows of the display window of `s` and its take.
fn claim_take(b: &mut FwRegs, s: &Setup) {
    window::write(b, &disp(s), s.place(&started(s)));
    crate::window::take(b, &mut test_claim(Scan));
}

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    vec![
        ("row_status_events", status_events(inst)),
        ("row_trig_mean", trig_mean(inst)),
        ("row_cmd_force", cmd_force(inst)),
        ("row_ref_ptr", ref_ptr()),
        ("row_span3", span3()),
        ("row_stats", stats(inst)),
        ("row_take_short", take_short(inst)),
    ]
}

/// STATUS 0x0E [1] done_any / [2] trig_seen (`window::ready` reads the whole word), events 0x0F [0]
/// record done (poll 1 after the take), [3] fifo underrun (poll 2 = none before, poll 3 after one
/// pop past the release).
fn status_events(inst: &Instrument) -> Vec<String> {
    let base = Setup::default();
    let mut se = inst.ops(&base, &[disp(&base)]);
    se.extend(calls(|b| {
        crate::window::ready(b, &test_claim(Scan));
        poll(b);
        poll(b);
        b.pop(crate::regs::RECORD_FIFO);
        poll(b);
    }));
    se
}

/// trig_mean 0x3D/0x3E (`Acquire::read_trig_means`) after two blocks (2^22 clocks = 33.6 ms
/// each, trigger mean_bits; each block has a mean of its own in the 0.4 s after the front-end
/// write) and trig_seen (`Acquire::read_trig_state`).
fn trig_mean(inst: &Instrument) -> Vec<String> {
    let mut tm = inst.ops(&Setup::default(), &[]);
    tm.push("D 80000".into());
    tm.extend(calls(|b| {
        let mut a = crate::acquire::Acquire::new();
        a.read_trig_means(b);
        a.read_trig_state(b);
    }));
    tm
}

/// Flat input, no edge ('# ramp on 0'): Normal at tb 3; STATUS before the force (no record;
/// trig_seen = 1 inside the power-up timeout, trigger trig_seen), the take run's one take
/// (`window::take`, taken before the record it reads), `start::force` (0x30), STATUS after
/// (done_any), then the pops of that pending take ('P'). A run-mode take answers only a record DONE
/// after it (the record contract, NEXT: a take after the forced record waits for a second trigger,
/// none on a flat input).
fn cmd_force(inst: &Instrument) -> Vec<String> {
    let normal = Setup { sweep: Sweep::Normal, ..single() };
    let mut cf = inst.ops(&normal, &[]);
    cf.push("D 2000".into());
    cf.extend(calls(|b| {
        crate::window::ready(b, &test_claim(Scan));
        claim_take(b, &normal);
        crate::start::force(b);
    }));
    cf.push("D 2000".into());
    cf.extend(calls(|b| {
        crate::window::ready(b, &test_claim(Scan));
    }));
    cf.push(format!("P {}", words(&normal, &disp(&normal))));
    cf
}

/// `refwave::upload` of slot 3 (span_ptr lane 6, 300 words: the port wraps to lane 3, no overrun),
/// events poll; then a span_ptr beyond the lane (lane 6 column 300, the register map event [4]
/// stream overrun) and a poll.
fn ref_ptr() -> Vec<String> {
    calls(|b| {
        crate::refwave::upload(b, 0, 3, (0..300u16).map(|i| i << 8 | (255 - i % 256)));
        poll(b);
        b.set_ptr(crate::regs::SPAN_PTR, 6 << 9 | 300);
        poll(b);
    })
}

/// One word per lane at column 150 via span_ptr {lane [11:9], column [8:0]} + span_data {top,
/// bottom}, cmd_span_swap, wait for a frame start, an events read, span_ptr lane 7 (an absent lane
/// = stream overrun) and a second read (truth SPAN3EVENT).
fn span3() -> Vec<String> {
    use crate::regs::addr;
    let word = |top: i8, bottom: i8| u16::from(top as u8) << 8 | u16::from(bottom as u8);
    let mut v: Vec<String> = Vec::new();
    for (lane, top, bottom) in [(0u16, 60i8, 50i8), (1, 30, 10), (2, 40, 20)] {
        v.push(format!("W {:02x} {:04x}", addr::SPAN_PTR, lane << 9 | 150));
        v.push(format!("W {:02x} {:04x}", addr::SPAN_DATA, word(top, bottom)));
    }
    v.extend([
        format!("W {:02x} 0001", addr::CMD_SPAN_SWAP),
        "D 17000".into(),
        format!("R {:02x}", addr::EVENTS),
        format!("W {:02x} {:04x}", addr::SPAN_PTR, 7u16 << 9),
        "D 5".into(),
        format!("R {:02x}", addr::EVENTS),
    ]);
    v
}

/// `stats_regs` snap + read of both channels (fw measure path) on the DUAL ramp, from the second
/// counter window (302-369 ms) after the first edge levels (7 ticks = 235 ms from power-up): the
/// levels load in the middle of a rise of this ramp (code 0), which is not counted, so the first
/// window holds one event less.
fn stats(inst: &Instrument) -> Vec<String> {
    let mut st = inst.ops(&Setup::default(), &[]);
    st.push("D 400000".into());
    st.extend(calls(|b| {
        crate::stats_regs::snap_stats(b);
        crate::stats_regs::read_stats(b, scope_core::channel::ChannelId::Ch1);
        crate::stats_regs::read_stats(b, scope_core::channel::ChannelId::Ch2);
    }));
    st
}

/// (truth TAKESHORT; the register map 0x14 stop_req, 0x5C take_start, 0x5D take_ref): K32 DUAL deep
/// record at tb 18 (500 kSa/s: pre / post 16384 / 16383 elements = 32.8 ms each, the ramp sh 11
/// crosses the level once per 4.2 ms) stopped by `start::stop` 53 ms after the start's arm, i.e.
/// after its trigger (<= 32.8 + 4.2 ms) and about half-way through its post part: the recorder ends
/// it as DONE as far as written. The fw's held screen read-out: `window::take`,
/// `start::screen_part` (TAKE_REF 0x5D, TAKE_LEN 0x5A, TAKE_START 0x5C) inside the claim, then the
/// pops ('P'). Then `start::resume` and the next (complete) record the same way: PRE + 1 + POST
/// elements.
fn take_short(inst: &Instrument) -> Vec<String> {
    let cut = Setup { depth: Depth::K32, tb: Tb::Ms5, ..Setup::default() };
    assert!(cut.acq().derive().deep() && !cut.roll(), "a non-roll deep record");
    let held =
        RecordView { stopped: true, gen: 0, gain: [1024; 2], split: 0, view: None, view_steps: 0 };
    let mut ts = inst.ops(&cut, &[]);
    ts.push("D 53000".into());
    let stop_ops = calls(|b| crate::start::stop(b, &cut));
    assert_eq!(
        stop_ops[0],
        format!("W {:02x} 0001", crate::regs::addr::STOP_REQ),
        "deep: STOP_REQ 1 first (start::stop)"
    );
    ts.extend(stop_ops);
    ts.push("D 100".into());
    ts.extend(calls(|b| claim_take(b, &cut)));
    ts.push("D 2000".into());
    ts.extend(calls(|b| {
        assert!(
            crate::start::screen_part(
                b,
                &cut,
                &held,
                &mut cut.place(&crate::tests::started(&cut)),
                &mut test_claim(Scan)
            )
            .is_some(),
            "stopped after its trigger"
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    ts.extend(calls(|b| {
        crate::start::resume(b);
        claim_take(b, &cut);
    }));
    ts.push("D 100000".into());
    ts.extend(calls(|b| {
        let (run, claim) = (RecordView::RUNNING, &mut test_claim(Scan));
        assert!(
            crate::start::screen_part(
                b,
                &cut,
                &run,
                &mut cut.place(&crate::tests::started(&cut)),
                claim
            )
            .is_some()
        );
    }));
    ts.push(format!("P {}", words(&cut, &disp(&cut))));
    let cut_reads: Vec<&String> = ts.iter().filter(|l| l.starts_with("R ")).collect();
    assert_eq!(
        cut_reads,
        ["R 5d", "R 5a", "R 5c", "R 5d", "R 5a", "R 5c"],
        "TAKE_REF, TAKE_LEN, TAKE_START per record"
    );
    ts
}
