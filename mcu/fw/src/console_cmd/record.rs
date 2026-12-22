//! Console domain handler: record takes and RDUMP? (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::record` (plain values in, text pinned by the host tests there).
use crate::acquire::RecordView;
use crate::Hw;
use console::{Action, RecordCmd};
use crate::pass::state::{AcqState, Pending, time};
use fpgamap::shadow::STAGE;
use fpgamap::start::Setup;
use fpgamap::take::{self, TakeStats};
use fpgamap::window::{self, Window};
use fpgamap::{Bus, WriteRegs as _};
use console::reply::record as reply;

/// Console lines of the held record: re-takes (RTAKE?) and dumps (RDUMP?: header, record and display pages).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_record(cmd: RecordCmd, hw: &mut Hw, acq: &mut AcqState, pending: &mut Pending) -> Action {
    match cmd {
        RecordCmd::RecordTakes { lanes, reps } => record_takes(lanes, reps, hw, acq, pending),
        RecordCmd::RecordDump { lane, what } => record_dump(lane, what, hw, acq, pending),
    }
}

/// The Console claim of a console read-out (RTAKE / RDUMP / SHADOW DEPTH): a shadow loop run in flight is aborted
/// first (readout table: Console preempts ShadowLoop; the loop starts its next run in the pass the last
/// one ended, so a refusal kept every console read-out busy while the loop ran), not counted (LoopRunner::preempted);
/// Err(the first holder in the way, named in the busy reply: readout::claim_preempting).
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_claim(fpga: &mut crate::Fpga, acq: &mut AcqState) -> Result<fpgamap::readout::Claim<'static>, fpgamap::readout::Holder> {
    crate::readout::get().claim_preempting(fpgamap::readout::Holder::Console, |_| {
        acq.shadow.abort(&mut *fpga, acq.app.acq_setup().as_ref());
        acq.shadow_loop.preempted();
    })
}

/// RTAKE?: the held record re-taken `reps` times per lane.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn record_takes(lanes: [bool; 2], reps: u8, hw: &mut Hw, acq: &mut AcqState, pending: &mut Pending) -> Action {
    let mut kick = time!(hw).kick();
    let held = acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
    let mut claim = match console_claim(&mut hw.fpga, acq) {
        Ok(c) => c,
        Err(h) => return reply::err("RTAKE", &format_args!("read-out busy {}", fpgamap::events::BY_NAMES[h as usize])),
    };
    match acq.app.acq_setup().as_ref() {
        None => reply::err("RTAKE", &"no acquisition"),
        Some(_) if !held => reply::err("RTAKE", &"record not held"),
        Some(s) => {
            pending.loop_exempt = true;
            match retake_record(&mut hw.fpga, s, lanes, reps, hw.clock, &mut kick, acq.acquire.engine.record(), &mut claim) {
                Err(e) => reply::err("RTAKE", &e),
                Ok(t) => reply::rtake(t.depth, t.reps, t.max_us, &t.lanes.map(|l| {
                    l.map(|(st, same)| reply::TakeLane { n: st.n, crc: st.crc, same, min: st.min, max: st.max, jumps: st.jumps })
                })),
            }
        }
    }
}

/// RDUMP?: header, record or display page of one lane of the held record.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn record_dump(lane: u8, what: console::Dump, hw: &mut Hw, acq: &mut AcqState, pending: &mut Pending) -> Action {
    let mut kick = time!(hw).kick();
    // host test vectors from the held record (a re-take per query; re-takes are identical);
    // the host joins the pages, CRC == the H reply (conservation)
    let held = acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
    let mut claim = match console_claim(&mut hw.fpga, acq) {
        Ok(c) => c,
        Err(h) => return reply::err("RDUMP", &format_args!("read-out busy {}", fpgamap::events::BY_NAMES[h as usize])),
    };
    match acq.app.acq_setup().as_ref() {
        None => reply::err("RDUMP", &"no acquisition"),
        Some(_) if !held => reply::err("RDUMP", &"record not held"),
        Some(s) => {
            pending.loop_exempt = true;
            match what {
                console::Dump::Header => rdump_header(&mut hw.fpga, s, lane, hw.clock, &mut kick, acq.acquire.engine.record(), &mut claim),
                console::Dump::Written => match written_take(&mut hw.fpga, s, hw.clock, &mut kick, acq.acquire.engine.record(), &mut claim) {
                    Err(e) => reply::err("RDUMP", &e),
                    Ok(part) => {
                        let ((lo, hi), (kind, take_len, take_short)) = (part.samples(&s.acq()), match part {
                            take::Partial::Whole => ("whole", 0, 0),
                            take::Partial::Cut { take_len, take_short } => ("cut", take_len, take_short),
                            take::Partial::Roll { take_len } => ("roll", take_len, 0),
                        });
                        reply::dump_written(&reply::DumpWritten { lane, lo, hi, part: kind, take_len, take_short })
                    }
                },
                console::Dump::Record(p) | console::Dump::Display(p) => {
                    let display = matches!(what, console::Dump::Display(_));
                    match dump_take(&mut hw.fpga, s, lane, display, p, hw.clock, &mut kick, acq.acquire.engine.record(), &mut claim) {
                        Err(e) => reply::err("RDUMP", &e),
                        Ok(t) => reply::dump_page(lane, display, p, t.got, t.crc, &t.page[..t.got]),
                    }
                }
            }
        }
    }
}

/// The RDUMP header line (record and display dump of page 0: depth, display window, both CRCs). Own frame: the two
/// RecordDump results stay out of record_dump's.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn rdump_header(fpga: &mut crate::Fpga, s: &fpgamap::start::Setup, lane: u8, clock: crate::clock::Clock, kick: &mut dyn FnMut(), rec: crate::acquire::RecordView, claim: &mut fpgamap::readout::Claim<'_>) -> Action {
    match (dump_take(fpga, s, lane, false, 0, clock, kick, rec, &mut *claim), dump_take(fpga, s, lane, true, 0, clock, kick, rec, &mut *claim)) {
        (Ok(r), Ok(d)) => {
            let (mode, k) = match d.shown.mode {
                fpgamap::window::Mode::Pass => ("pass", 1),
                fpgamap::window::Mode::Zip(z) => ("zip", z),
                fpgamap::window::Mode::Interp(i) => ("interp", i),
            };
            reply::dump_header(&reply::DumpHeader {
                lane, depth: r.depth, mode, factor: k, win_start: d.shown.win_start, win_len: d.shown.win_len,
                rec_n: r.n, rec_crc: r.crc, disp_n: d.n, disp_crc: d.crc,
            })
        }
        (Err(e), _) | (_, Err(e)) => reply::err("RDUMP", &e),
    }
}

/// `RDUMP? <lane> W`: one take of the record window (as `dump_take` R) to READY, its written part (`take::read_part`:
/// TAKE_LEN / TAKE_SHORT, read before the release), then the display window back. A deep record cut by a stop request
/// (of a stopped deep record) is written only in `Partial::samples`; the R pages outside it are stale store bytes
/// (a unit checker once judged such a tail as a sample skip).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn written_take(fpga: &mut impl Bus, setup: &Setup, clock: crate::clock::Clock, kick: &mut dyn FnMut(), rec: RecordView, claim: &mut fpgamap::readout::Claim<'_>) -> Result<take::Partial, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.acq();
    window::write_own(bus, &take::record_window(acq.depth.samples()));
    let t0 = clock.now_cycles();
    window::take(bus, claim);
    let result = wait_ready(bus, clock, kick, t0, acq.ready_deadline_ms()).map(|()| take::read_part(bus, &acq, setup.roll()));
    window::release(bus);
    window::write_own(bus, &fpgamap::start::display_window(setup, &rec)); // the display window the fw wrote (as dump_take)
    kick();
    result
}

/// Wait for the take's READY (`window::ready`) with the kick; Err past `deadline_ms` (the caller releases the take).
#[cfg_attr(target_os = "none", optimize(size))]
fn wait_ready(bus: &mut impl Bus, clock: crate::clock::Clock, kick: &mut dyn FnMut(), t0: u32, deadline_ms: u32) -> Result<(), &'static str> {
    while !window::ready(bus) {
        kick();
        if clock.us_since(t0) >= deadline_ms * 1000 {
            return Err("READY timeout");
        }
    }
    Ok(())
}

/// Drain `count` codes of one lane's FIFO in STAGE-sized pieces, each handed to `each`.
#[cfg_attr(target_os = "none", optimize(size))]
fn drain_lane(bus: &mut impl Bus, fifo: fpgamap::regs::Fifo, count: usize, mut each: impl FnMut(&[u16])) {
    let mut stage = [0u16; STAGE];
    let mut left = count;
    while left > 0 {
        let n = left.min(STAGE);
        for p in &mut stage[..n] {
            *p = bus.pop(fifo);
        }
        each(&stage[..n]);
        left -= n;
    }
}

/// One `RDUMP?` take (host test vectors): `n` codes of one lane, their CRC (TakeStats), the requested page.
#[derive(Clone, Copy, Debug)]
pub(super) struct RecordDump {
    /// Record depth (acq regs) and the display window (Window::at), for the `H` reply.
    pub(super) depth: u32,
    pub(super) shown: Window,
    pub(super) n: u32,
    pub(super) crc: u32,
    pub(super) page: [i8; console::DUMP_PAGE],
    pub(super) got: usize,
}

/// A take of the held record on one lane: `display` = the display window (Window::at, the shadow's display pops),
/// else the record window (full depth from the record start; Measure = its first MEASURE_MAX_POPS). Keeps codes
/// DUMP_PAGE * page.. of it; the display window is written back after.
#[cfg_attr(target_os = "none", optimize(size))]
fn dump_take(fpga: &mut impl Bus, setup: &Setup, lane: u8, display: bool, page: u16, clock: crate::clock::Clock, kick: &mut dyn FnMut(), rec: RecordView, claim: &mut fpgamap::readout::Claim<'_>) -> Result<RecordDump, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.acq();
    let shown = fpgamap::start::display_window(setup, &rec);
    let win = if display { shown } else { take::record_window(acq.depth.samples()) };
    window::write_own(bus, &win); // the window itself: `win.win_len` pops are drained below
    let t0 = clock.now_cycles();
    window::take(bus, claim);
    let result = wait_ready(bus, clock, kick, t0, acq.ready_deadline_ms());
    let mut out = RecordDump { depth: acq.depth.samples(), shown, n: 0, crc: 0, page: [0; console::DUMP_PAGE], got: 0 };
    if result.is_ok() {
        let first = page as usize * console::DUMP_PAGE;
        let mut st = TakeStats::new();
        drain_lane(bus, window::lane_fifo(lane as usize), win.win_len as usize, |stage| {
            for (j, &p) in stage.iter().enumerate() {
                let i = st.n as usize + j;
                if i >= first && i < first + console::DUMP_PAGE {
                    out.page[i - first] = fpgamap::meas_stream::code(p);
                    out.got += 1;
                }
            }
            st.add(stage);
        });
        (out.n, out.crc) = (st.n, st.crc);
    }
    window::release(bus);
    window::write_own(bus, &shown); // the display window the fw wrote (as retake_record B2)
    kick();
    result.map(|()| out)
}

/// `RTAKE?` result (test rows T1-T3, ../docs/30-take-plan section 5): per lane the stats of take 0 and how many takes had its CRC + count.
pub(super) struct RecordTakes {
    pub(super) depth: u32,
    pub(super) reps: u8,
    /// Longest take, TAKE write to release (us).
    pub(super) max_us: u32,
    pub(super) lanes: [Option<(TakeStats, u8)>; 2],
}

/// T1-T3: `reps` plain takes of the whole held record (take::record_window(depth)), the lanes in `lanes` drained one
/// after the other (T3: lane A fully while lane B waits), then the display window back. Blocking (a test command, the
/// caller marks the pass exempt); the caller checks held / no shadow / no other read-out.
#[cfg_attr(target_os = "none", optimize(size))]
fn retake_record(fpga: &mut impl Bus, setup: &Setup, lanes: [bool; 2], reps: u8, clock: crate::clock::Clock, kick: &mut dyn FnMut(), rec: RecordView, claim: &mut fpgamap::readout::Claim<'_>) -> Result<RecordTakes, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.acq();
    let depth = acq.depth.samples(); // samples, not the 0x1A word (64K = word 0, deep-depth)
    let mut out = RecordTakes { depth, reps, max_us: 0, lanes: [None; 2] };
    let mut result = Ok(());
    for r in 0..reps {
        take::record_window(depth).write(bus);
        let t0 = clock.now_cycles();
        window::take(bus, claim);
        if let Err(e) = wait_ready(bus, clock, kick, t0, acq.ready_deadline_ms()) {
            result = Err(e);
            window::release(bus);
            break;
        }
        for (ch, on) in lanes.iter().enumerate() {
            if !on {
                continue;
            }
            let mut st = TakeStats::new();
            drain_lane(bus, window::lane_fifo(ch), depth as usize, |stage| st.add(stage));
            match &mut out.lanes[ch] {
                None if r == 0 => out.lanes[ch] = Some((st, 1)),
                Some((first, same)) if first.crc == st.crc && first.n == st.n => *same += 1,
                _ => {}
            }
        }
        window::release(bus);
        out.max_us = out.max_us.max(clock.us_since(t0));
        kick();
    }
    window::write_own(bus, &fpgamap::start::display_window(setup, &rec)); // B2: the display window the fw wrote (panned records too)
    result.map(|()| out)
}
