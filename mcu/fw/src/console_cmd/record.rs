//! Console domain handler: record takes and RDUMP? (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::record` (plain values in, text pinned by the host tests there).
use crate::Hw;
use crate::acquire::RecordView;
use crate::pass::state::{AcqState, Pending, Time};
use crate::uptime::Uptime;
use console::reply::record as reply;
use console::{Line, RecordCmd};
use fpgamap::Bus;
use fpgamap::start::Setup;
use fpgamap::take::{self, TakeStats};
use fpgamap::window::{self, Window};

/// Console lines of the held record: re-takes (RTAKE?) and dumps (RDUMP?: header, record and display pages).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_record(
    out: &mut Line,
    cmd: RecordCmd,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    match cmd {
        RecordCmd::RecordTakes { lanes, reps } => record_takes(out, lanes, reps, hw, acq, pending),
        RecordCmd::RecordDump { lane, what } => record_dump(out, lane, what, hw, acq, pending),
    }
}

/// The Console claim of a console read-out (RTAKE / RDUMP / SHADOW DEPTH): a shadow loop run in flight is aborted
/// first (readout table: Console preempts ShadowLoop; the loop starts its next run in the pass the last
/// one ended, so a refusal kept every console read-out busy while the loop ran), not counted (LoopRunner::preempted);
/// Err(the first holder in the way, named in the busy reply: readout::claim_preempting).
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn console_claim(
    fpga: &mut crate::Fpga,
    acq: &mut AcqState,
) -> Result<fpgamap::readout::Claim<'static>, fpgamap::readout::Holder> {
    crate::readout::get().claim_preempting(fpgamap::readout::Holder::Console, |_| {
        acq.shadow.abort(&mut *fpga);
        acq.shadow_loop.preempted();
    })
}

/// RTAKE?: the held record re-taken `reps` times per lane.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn record_takes(
    out: &mut Line,
    lanes: [bool; 2],
    reps: u8,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let held =
        acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
    let mut claim = match console_claim(&mut hw.fpga, acq) {
        Ok(c) => c,
        Err(h) => {
            return out.say(reply::err(
                "RTAKE",
                &format_args!("read-out busy {}", fpgamap::events::BY_NAMES[h as usize]),
            ));
        }
    };
    match acq.app.acq_setup().as_ref() {
        None => out.say(reply::err("RTAKE", &"no acquisition")),
        Some(_) if !held => out.say(reply::err("RTAKE", &"record not held")),
        Some(s) => {
            pending.loop_exempt = true;
            match retake_record(&mut hw.fpga, s, lanes, reps, hw.clock, &mut kick, &mut claim) {
                Err(e) => out.say(reply::err("RTAKE", &e)),
                Ok(t) => out.say(reply::rtake(
                    t.depth,
                    t.reps,
                    t.max_us,
                    &t.lanes.map(|l| {
                        l.map(|(st, same)| reply::TakeLane {
                            n: st.n,
                            crc: st.crc,
                            same,
                            min: st.min,
                            max: st.max,
                            jumps: st.jumps,
                        })
                    }),
                )),
            }
        }
    }
}

/// RDUMP?: header, record or display page of one lane of the held record.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn record_dump(
    out: &mut Line,
    lane: u8,
    what: console::Dump,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    // host test vectors from the held record (a re-take per query; re-takes are identical);
    // the host joins the pages, CRC == the H reply (conservation)
    let held =
        acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(&mut hw.fpga, s));
    let mut claim = match console_claim(&mut hw.fpga, acq) {
        Ok(c) => c,
        Err(h) => {
            return out.say(reply::err(
                "RDUMP",
                &format_args!("read-out busy {}", fpgamap::events::BY_NAMES[h as usize]),
            ));
        }
    };
    match acq.app.acq_setup().as_ref() {
        None => out.say(reply::err("RDUMP", &"no acquisition")),
        Some(_) if !held => out.say(reply::err("RDUMP", &"record not held")),
        Some(s) => {
            pending.loop_exempt = true;
            match what {
                console::Dump::Header => match rdump_header(
                    &mut hw.fpga,
                    s,
                    lane,
                    hw.clock,
                    &mut kick,
                    acq.acquire.engine.record(),
                    &mut claim,
                ) {
                    Ok(h) => out.say(reply::dump_header(&h)),
                    Err(e) => out.say(reply::err("RDUMP", &e)),
                },
                console::Dump::Written => {
                    match written_take(&mut hw.fpga, s, hw.clock, &mut kick, &mut claim) {
                        Err(e) => out.say(reply::err("RDUMP", &e)),
                        Ok(part) => {
                            let ((lo, hi), kind) = (
                                part.samples(&s.acq()),
                                match part {
                                    take::Partial::Whole => "whole",
                                    take::Partial::Cut { .. } => "cut",
                                    take::Partial::Roll { .. } => "roll",
                                },
                            );
                            out.say(reply::dump_written(&reply::DumpWritten {
                                lane,
                                lo,
                                hi,
                                part: kind,
                            }));
                        }
                    }
                }
                console::Dump::Record(p) | console::Dump::Display(p) => {
                    let display = matches!(what, console::Dump::Display(_));
                    match dump_take(
                        &mut hw.fpga,
                        s,
                        lane,
                        display,
                        p,
                        hw.clock,
                        &mut kick,
                        acq.acquire.engine.record(),
                        &mut claim,
                    ) {
                        Err(e) => out.say(reply::err("RDUMP", &e)),
                        Ok(t) => out.say(reply::dump_page(
                            lane,
                            display,
                            p,
                            t.got,
                            t.crc,
                            &t.page[..t.got],
                        )),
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
fn rdump_header(
    fpga: &mut crate::Fpga,
    s: &fpgamap::start::Setup,
    lane: u8,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    rec: crate::acquire::RecordView,
    claim: &mut fpgamap::readout::Claim<'_>,
) -> Result<reply::DumpHeader<'static>, &'static str> {
    match (
        dump_take(fpga, s, lane, false, 0, clock, kick, rec, &mut *claim),
        dump_take(fpga, s, lane, true, 0, clock, kick, rec, &mut *claim),
    ) {
        (Ok(r), Ok(d)) => {
            let (mode, k) = match d.shown.mode {
                fpgamap::window::Mode::Pass => ("pass", 1),
                fpgamap::window::Mode::Zip(z) => ("zip", z),
                fpgamap::window::Mode::Interp(i) => ("interp", i),
            };
            Ok(reply::DumpHeader {
                lane,
                depth: r.depth,
                mode,
                factor: k,
                win_start: d.shown.win_start,
                win_len: d.shown.win_len,
                rec_n: r.n,
                rec_crc: r.crc,
                disp_n: d.n,
                disp_crc: d.crc,
            })
        }
        (Err(e), _) | (_, Err(e)) => Err(e),
    }
}

/// `RDUMP? <lane> W`: one take of the record window (as `dump_take` R) to READY, its written part (`take::placed_part`:
/// TAKE_LEN / TAKE_START / TAKE_REF, read before the release). A deep record cut by a stop request (of a stopped deep
/// record) is written only in `Partial::samples`; the R pages outside it are stale store bytes (a unit checker once
/// judged such a tail as a sample skip).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn written_take(
    fpga: &mut impl Bus,
    setup: &Setup,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut fpgamap::readout::Claim<'_>,
) -> Result<take::Partial, &'static str> {
    let bus = &mut *fpga;
    let result = take_ready(
        bus,
        setup,
        &take::record_window(setup.acq().depth.samples()),
        clock,
        kick,
        claim,
    );
    window::release(bus);
    kick();
    result
}

/// One take of `win`, placed at `Setup::place`, to READY, and the written part of the record. A record with no trigger
/// has its window placed again from the end (`take::placed_part`): READY once more. Err past the READY deadline; the
/// caller releases the take.
#[cfg_attr(target_os = "none", optimize(size))]
fn take_ready(
    bus: &mut impl Bus,
    setup: &Setup,
    win: &Window,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut fpgamap::readout::Claim<'_>,
) -> Result<take::Partial, &'static str> {
    let (acq, roll) = (setup.acq(), setup.roll());
    let mut at = setup.place();
    window::write(bus, win, at);
    let waited = Uptime::new(clock.now_cycles());
    window::take(bus, claim);
    loop {
        wait_ready(bus, clock, kick, &waited, acq.ready_deadline_ms())?;
        if let Some(part) = take::placed_part(bus, &acq, roll, win, &mut at) {
            return Ok(part);
        }
    }
}

/// Wait for the take's READY (`window::ready`) with the kick; Err past `deadline_ms` (the caller releases the take).
/// `waited` counts from the take in 64 bit: the deadline can be 60 s, the cycle counter wraps every 35.8 s.
#[cfg_attr(target_os = "none", optimize(size))]
fn wait_ready(
    bus: &mut impl Bus,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    waited: &Uptime,
    deadline_ms: u32,
) -> Result<(), &'static str> {
    while !window::ready(bus) {
        kick();
        waited.update(clock.now_cycles());
        if waited.ms() >= u64::from(deadline_ms) {
            return Err("READY timeout");
        }
    }
    Ok(())
}

/// Pop `count` points of a READY take (`window::pop_points`: SINGLE = `single`), `each` gets (CH1, CH2) of every point.
/// In pieces of 32768 points (an even count keeps a SINGLE word whole), as the take is longer than one `u16` count.
#[cfg_attr(target_os = "none", optimize(size))]
fn drain_points(bus: &mut impl Bus, single: bool, count: usize, mut each: impl FnMut([i8; 2])) {
    let mut left = count;
    while left > 0 {
        let n = left.min(32768);
        window::pop_points(bus, single, n as u16, &mut each);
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
/// else the record window (full depth from the record start). Keeps codes
/// DUMP_PAGE * page.. of it.
#[cfg_attr(target_os = "none", optimize(size))]
fn dump_take(
    fpga: &mut impl Bus,
    setup: &Setup,
    lane: u8,
    display: bool,
    page: u16,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    rec: RecordView,
    claim: &mut fpgamap::readout::Claim<'_>,
) -> Result<RecordDump, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.acq();
    let shown = fpgamap::start::display_window(setup, &rec);
    let win = if display { shown } else { take::record_window(acq.depth.samples()) };
    // The points to drain: the depth, not the window row, which holds at most 0xFFFF (one short of a 64K record).
    let points = if display { shown.win_len as usize } else { acq.depth.samples() as usize };
    let result = take_ready(bus, setup, &win, clock, kick, claim);
    let mut out = RecordDump {
        depth: acq.depth.samples(),
        shown,
        n: 0,
        crc: 0,
        page: [0; console::DUMP_PAGE],
        got: 0,
    };
    if result.is_ok() {
        let first = page as usize * console::DUMP_PAGE;
        let ch = lane as usize & 1;
        let mut st = TakeStats::new();
        drain_points(bus, setup.place().single, points, |lanes| {
            let i = st.n as usize;
            if i >= first && i < first + console::DUMP_PAGE {
                out.page[i - first] = lanes[ch];
                out.got += 1;
            }
            st.add(&[u16::from(lanes[ch] as u8)]);
        });
        (out.n, out.crc) = (st.n, st.crc);
    }
    window::release(bus);
    kick();
    result.map(|_| out)
}

/// `RTAKE?` result (test rows 1 to 3 of the take plan): per lane the stats of take 0 and how many
/// takes had its CRC + count.
pub(super) struct RecordTakes {
    pub(super) depth: u32,
    pub(super) reps: u8,
    /// Longest take, TAKE write to release (us).
    pub(super) max_us: u32,
    pub(super) lanes: [Option<(TakeStats, u8)>; 2],
}

/// Test rows 1 to 3: `reps` plain takes of the whole held record (take::record_window(depth)), the
/// lanes in `lanes` drained in one pass (a FIFO word holds both channels; every take writes its
/// own window, so no display window is written back). Blocking (a test command, the caller marks
/// the pass exempt); the caller checks held / no shadow / no other read-out.
#[cfg_attr(target_os = "none", optimize(size))]
fn retake_record(
    fpga: &mut impl Bus,
    setup: &Setup,
    lanes: [bool; 2],
    reps: u8,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut fpgamap::readout::Claim<'_>,
) -> Result<RecordTakes, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.acq();
    let depth = acq.depth.samples(); // samples, not the 0x1A word (64K = word 0, deep-depth)
    let mut out = RecordTakes { depth, reps, max_us: 0, lanes: [None; 2] };
    let mut result = Ok(());
    let single = setup.place().single;
    for r in 0..reps {
        let t0 = clock.now_cycles();
        if let Err(e) = take_ready(bus, setup, &take::record_window(depth), clock, kick, claim) {
            result = Err(e);
            window::release(bus);
            break;
        }
        // one pass over the FIFO: a word holds both channels (SINGLE: two points of the one), `lanes` picks the ones kept
        let mut st = [TakeStats::new(); 2];
        drain_points(bus, single, depth as usize, |points| {
            for (ch, on) in lanes.iter().enumerate() {
                if *on {
                    st[ch].add(&[u16::from(points[ch] as u8)]);
                }
            }
        });
        for (ch, on) in lanes.iter().enumerate() {
            if !on {
                continue;
            }
            match &mut out.lanes[ch] {
                None if r == 0 => out.lanes[ch] = Some((st[ch], 1)),
                Some((first, same)) if first.crc == st[ch].crc && first.n == st[ch].n => *same += 1,
                _ => {}
            }
        }
        window::release(bus);
        out.max_us = out.max_us.max(clock.us_since(t0));
        kick();
    }
    result.map(|()| out)
}
