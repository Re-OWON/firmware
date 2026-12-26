//! Console domain handler: record takes and RDUMP? (cold: memory.x slow block by module pattern).
//! The reply text is `console::reply::record` (plain values in, text pinned by the host tests
//! there).
use crate::Hw;
use crate::acquire::RecordView;
use crate::pass::state::{AcqState, Pending, Time};
use crate::uptime::Uptime;
use console::reply::record as reply;
use console::{Line, RecordCmd};
use fpgamap::Bus;
use fpgamap::take;
use fpgamap::window;
use scope_core::channel::ChannelId;
use scope_core::setup::Setup;
use scope_core::window::Window;

/// Console lines of the held record: re-takes (RTAKE?) and dumps (RDUMP?: header, record and
/// display pages).
#[inline(never)]
pub(super) fn console_record(
    out: &mut Line,
    cmd: RecordCmd,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    match cmd {
        RecordCmd::Takes { lanes, reps } => record_takes(out, lanes, reps, hw, acq, pending),
        RecordCmd::Dump { lane, what } => record_dump(out, lane, what, hw, acq, pending),
    }
}

/// The Console claim of a console read-out (RTAKE / RDUMP / SHADOW DEPTH): a take loop run in
/// flight is aborted first (readout table: Console preempts TakeLoop; the loop starts its next run
/// in the pass the last one ended, so a refusal kept every console read-out busy while the loop
/// ran), not counted (LoopRunner::preempted); Err(the first holder in the way, named in the busy
/// reply: readout::claim_preempting).
pub(super) fn console_claim(
    fpga: &mut crate::Fpga,
    acq: &mut AcqState,
) -> Result<scope_core::readout::Claim<'static>, scope_core::readout::Holder> {
    acq.acquire.readout().claim_preempting(scope_core::readout::Holder::Console, |_| {
        acq.take_run.abort(&mut *fpga);
        acq.take_loop.preempted();
    })
}

/// The Console claim for a read-out of the held record (`label` = RTAKE / RDUMP). None = the
/// reply line is written: read-out busy, no acquisition, or the record not held.
fn held_record(
    out: &mut Line,
    label: &'static str,
    fpga: &mut crate::Fpga,
    acq: &mut AcqState,
) -> Option<scope_core::readout::Claim<'static>> {
    let held = acq.app.acq_setup().as_ref().is_some_and(|s| acq.acquire.engine.held(fpga, s));
    let claim = match console_claim(fpga, acq) {
        Ok(c) => c,
        Err(h) => {
            let busy = format_args!("read-out busy {}", fpgamap::events::BY_NAMES[h as usize]);
            out.say(reply::err(label, &busy));
            return None;
        }
    };
    if acq.app.acq_setup().is_none() {
        out.say(reply::err(label, &"no acquisition"));
        None
    } else if !held {
        out.say(reply::err(label, &"record not held"));
        None
    } else {
        Some(claim)
    }
}

/// RTAKE?: the held record re-taken `reps` times per lane.
#[inline(never)]
fn record_takes(
    out: &mut Line,
    lanes: [bool; 2],
    reps: u8,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    let Some(mut claim) = held_record(out, "RTAKE", &mut hw.fpga, acq) else {
        return;
    };
    match acq.app.acq_setup().as_ref() {
        None => {} // held_record answered
        Some(s) => {
            pending.loop_exempt = true;
            let rec = acq.acquire.engine.record();
            match retake_record(
                &mut hw.fpga,
                (s, &rec),
                lanes,
                reps,
                hw.clock,
                &mut kick,
                &mut claim,
            ) {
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
fn record_dump(
    out: &mut Line,
    lane: ChannelId,
    what: console::Dump,
    hw: &mut Hw,
    acq: &mut AcqState,
    pending: &mut Pending,
) {
    let mut kick = Time::new(hw.clock, &hw.uptime).kick();
    // host test vectors from the held record (a re-take per query; re-takes are identical);
    // the host joins the pages, the CRC of all == the H reply (conservation)
    let Some(mut claim) = held_record(out, "RDUMP", &mut hw.fpga, acq) else {
        return;
    };
    match acq.app.acq_setup().as_ref() {
        None => {} // held_record answered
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
                    let rec = acq.acquire.engine.record();
                    match written_take(&mut hw.fpga, (s, &rec), hw.clock, &mut kick, &mut claim) {
                        Err(e) => out.say(reply::err("RDUMP", &e)),
                        Ok(part) => {
                            let (scope_core::window::Samples { lo, hi }, kind) = (
                                part.samples(&s.record_acq(rec.split)),
                                match part {
                                    scope_core::setup::Partial::Whole => "whole",
                                    scope_core::setup::Partial::Cut { .. } => "cut",
                                    scope_core::setup::Partial::Roll { .. } => "roll",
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
                        DumpPart { lane, display, page: Some(p) },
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

/// The RDUMP header line (record and display dump of page 0: depth, display window, both CRCs). Own
/// frame: the two RecordDump results stay out of record_dump's.
#[inline(never)]
fn rdump_header(
    fpga: &mut crate::Fpga,
    s: &scope_core::setup::Setup,
    lane: ChannelId,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    rec: crate::acquire::RecordView,
    claim: &mut scope_core::readout::Claim<'_>,
) -> Result<reply::DumpHeader<'static>, &'static str> {
    match (
        dump_take(
            fpga,
            s,
            DumpPart { lane, display: false, page: None },
            clock,
            kick,
            rec,
            &mut *claim,
        ),
        dump_take(
            fpga,
            s,
            DumpPart { lane, display: true, page: None },
            clock,
            kick,
            rec,
            &mut *claim,
        ),
    ) {
        (Ok(r), Ok(d)) => {
            let (mode, k) = match d.shown.mode {
                scope_core::window::Mode::Pass => ("pass", 1),
                scope_core::window::Mode::Zip(z) => ("zip", z),
                scope_core::window::Mode::Interp(i) => ("interp", i),
            };
            Ok(reply::DumpHeader {
                lane,
                depth: r.depth,
                mode,
                factor: k,
                win_start: d.shown.first(),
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

/// `RDUMP? <lane> W`: one take of the record window (as `dump_take` R) to READY, its written part
/// (`take::placed_part`: TAKE_LEN / TAKE_START / TAKE_REF, read before the release). A deep record
/// cut by a stop request (of a stopped deep record) is written only in `Partial::samples`; the R
/// pages outside it are stale store bytes (a unit checker once judged such a tail as a sample
/// skip).
#[inline(never)]
fn written_take(
    fpga: &mut impl Bus,
    (setup, rec): (&Setup, &RecordView),
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut scope_core::readout::Claim<'_>,
) -> Result<scope_core::setup::Partial, &'static str> {
    let bus = &mut *fpga;
    let result = take_ready(
        bus,
        (setup, rec),
        &scope_core::take::record_window(setup.record_acq(rec.split).depth.samples()),
        clock,
        kick,
        claim,
    );
    window::release(bus, claim);
    kick();
    result
}

/// One take of `win`, placed at `Setup::place`, to READY, and the written part of the record. A
/// record with no trigger has its window placed again from the end (`take::placed_part`): READY
/// once more. Err past the READY deadline; the caller releases the take.
fn take_ready(
    bus: &mut impl Bus,
    (setup, rec): (&Setup, &RecordView),
    win: &Window,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut scope_core::readout::Claim<'_>,
) -> Result<scope_core::setup::Partial, &'static str> {
    let (acq, roll) = (setup.record_acq(rec.split), setup.roll());
    let mut at = setup.place(rec);
    window::write(bus, win, at);
    let waited = Uptime::new(clock.now_cycles());
    window::take(bus, claim);
    loop {
        wait_ready(bus, clock, kick, &waited, acq.ready_deadline_ms(), claim)?;
        if let Some(part) = take::placed_part(bus, &acq, roll, win, &mut at, claim) {
            return Ok(part);
        }
    }
}

/// Wait for the take's READY (`window::ready`) with the kick; Err past `deadline_ms` (the caller
/// releases the take). `waited` counts from the take in 64 bit: the deadline can be 60 s, the cycle
/// counter wraps every 35.8 s.
fn wait_ready(
    bus: &mut impl Bus,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    waited: &Uptime,
    deadline_ms: u32,
    claim: &scope_core::readout::Claim<'_>,
) -> Result<(), &'static str> {
    while !window::ready(bus, claim) {
        kick();
        waited.update(clock.now_cycles());
        if waited.ms() >= u64::from(deadline_ms) {
            return Err("READY timeout");
        }
    }
    Ok(())
}

/// Pop `count` points of a READY take (`window::pop_points`: SINGLE = `single`), `each` gets (CH1,
/// CH2) of every point. In pieces of 32768 points (an even count keeps a SINGLE word whole), as the
/// take is longer than one `u16` count.
fn drain_points(bus: &mut impl Bus, single: bool, count: usize, mut each: impl FnMut([i8; 2])) {
    let mut left = count;
    while left > 0 {
        let n = left.min(32768);
        window::pop_points(bus, single, n as u16, &mut each);
        left -= n;
    }
}

/// Test rows (console `RTAKE?`): one lane's pops of a plain record take, as codes
/// (meas_stream::code): count, CRC-32 of the code bytes (zlib), range, and the steps
/// |c[n] - c[n-1]| > JUMP_CODES (a generator ramp: one per period wrap; any other = a broken
/// record).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TakeStats {
    pub(super) n: u32,
    pub(super) crc: u32,
    pub(super) min: i8,
    pub(super) max: i8,
    pub(super) jumps: u32,
    last: Option<i8>,
}

/// Step between two consecutive codes counted as a jump by TakeStats.
const JUMP_CODES: i16 = 8;

impl TakeStats {
    pub(super) const fn new() -> Self {
        TakeStats { n: 0, crc: 0, min: i8::MAX, max: i8::MIN, jumps: 0, last: None }
    }

    pub(super) fn add(&mut self, pops: &[u16]) {
        for &p in pops {
            let c = scope_core::meas_stream::code(p);
            self.crc = scope_core::crc::crc32(self.crc, &[c as u8]);
            self.min = self.min.min(c);
            self.max = self.max.max(c);
            if let Some(l) = self.last {
                self.jumps += u32::from((i16::from(c) - i16::from(l)).abs() > JUMP_CODES);
            }
            self.last = Some(c);
            self.n += 1;
        }
    }
}

/// One `RDUMP?` take (host test vectors): `n` codes of one lane and their CRC (TakeStats); with a
/// page those of the page alone.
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

/// What `dump_take` takes: one lane; `display` = the display window (Window::at, the take-run's
/// display pops), else the record window (full depth from the record start); keeps codes
/// DUMP_PAGE * page.. of it (`page` None: the count and CRC only, the header's).
#[derive(Clone, Copy)]
struct DumpPart {
    lane: ChannelId,
    display: bool,
    page: Option<u16>,
}

/// A take of the held record as `part` says; a page of the record is a take of that page alone,
/// past the end none.
fn dump_take(
    fpga: &mut impl Bus,
    setup: &Setup,
    part: DumpPart,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    rec: RecordView,
    claim: &mut scope_core::readout::Claim<'_>,
) -> Result<RecordDump, &'static str> {
    let DumpPart { lane, display, page } = part;
    let bus = &mut *fpga;
    let acq = setup.record_acq(rec.split);
    let shown = scope_core::setup::display_window(setup, &rec);
    let depth = acq.depth.samples();
    let page_start = page.map(|p| u32::from(p) * console::DUMP_PAGE as u32);
    // The points to drain: the depth, not the window row, which holds at most 0xFFFF (one short of
    // a 64K record); `first` = the place of the page in them.
    let (win, points, first) = match page_start {
        _ if display => (shown, u32::from(shown.win_len), page_start),
        None => (scope_core::take::record_window(depth), depth, None),
        Some(start) => {
            let n = depth.saturating_sub(start).min(console::DUMP_PAGE as u32);
            (scope_core::take::part_window(start, n), n, Some(0))
        }
    };
    let mut out = RecordDump { depth, shown, n: 0, crc: 0, page: [0; console::DUMP_PAGE], got: 0 };
    if points == 0 {
        return Ok(out);
    }
    let result = take_ready(bus, (setup, &rec), &win, clock, kick, claim);
    if result.is_ok() {
        let ch = lane.index();
        let mut st = TakeStats::new();
        let mut i = 0u32;
        drain_points(bus, setup.place(&rec).single(), points as usize, |lanes| {
            let at = i;
            i += 1;
            if let Some(first) = first {
                let Some(slot) = at.checked_sub(first).and_then(|k| out.page.get_mut(k as usize))
                else {
                    return;
                };
                *slot = lanes[ch];
                out.got += 1;
            }
            st.add(&[u16::from(lanes[ch] as u8)]);
        });
        (out.n, out.crc) = (st.n, st.crc);
    }
    window::release(bus, claim);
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

/// Test rows 1 to 3: `reps` plain takes of the whole held record
/// (scope_core::take::record_window(depth)), the lanes in `lanes` drained in one pass (a FIFO word
/// holds both channels; every take writes its own window, so no display window is written back).
/// Blocking (a test command, the caller marks the pass exempt); the caller checks held / no
/// take-run / no other read-out.
fn retake_record(
    fpga: &mut impl Bus,
    (setup, rec): (&Setup, &RecordView),
    lanes: [bool; 2],
    reps: u8,
    clock: crate::clock::Clock,
    kick: &mut dyn FnMut(),
    claim: &mut scope_core::readout::Claim<'_>,
) -> Result<RecordTakes, &'static str> {
    let bus = &mut *fpga;
    let acq = setup.record_acq(rec.split);
    let depth = acq.depth.samples(); // samples, not the 0x1A word (64K = word 0, deep-depth)
    let mut out = RecordTakes { depth, reps, max_us: 0, lanes: [None; 2] };
    let mut result = Ok(());
    let single = setup.place(rec).single();
    for r in 0..reps {
        let t0 = clock.now_cycles();
        if let Err(e) = take_ready(
            bus,
            (setup, rec),
            &scope_core::take::record_window(depth),
            clock,
            kick,
            claim,
        ) {
            result = Err(e);
            window::release(bus, claim);
            break;
        }
        // one pass over the FIFO: a word holds both channels (SINGLE: two points of the one),
        // `lanes` picks the ones kept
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
        window::release(bus, claim);
        out.max_us = out.max_us.max(clock.us_since(t0));
        kick();
    }
    result.map(|()| out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ramp -128..127 twice (one wrap), popped sign-extended in two chunks: n, CRC = zlib of the
    /// code bytes in one go, range, 1 jump; a flipped sample changes the CRC and adds 2 jumps.
    #[test]
    fn take_stats_ramp() {
        let codes: std::vec::Vec<i8> =
            (0..512).map(|i| (i % 256) as u8 as i8).map(|c| c.wrapping_sub(-128i8)).collect();
        let pops: std::vec::Vec<u16> = codes.iter().map(|&c| i16::from(c) as u16).collect();
        let mut t = TakeStats::new();
        t.add(&pops[..100]);
        t.add(&pops[100..]);
        let bytes: std::vec::Vec<u8> = codes.iter().map(|&c| c as u8).collect();
        assert_eq!(
            (t.n, t.crc, t.min, t.max, t.jumps),
            (512, scope_core::crc::crc32(0, &bytes), -128, 127, 1)
        );
        let mut bad = pops.clone();
        bad[300] = 0x0040;
        let mut u = TakeStats::new();
        u.add(&bad);
        assert_ne!(u.crc, t.crc);
        assert_eq!(u.jumps, 3);
    }

    /// A record page is a take of its own codes, with their count and CRC; the pages join to the
    /// record of the header, and a page past the end is empty.
    #[test]
    fn a_record_page_pops_only_its_codes() {
        use fpga_model::{Fmt, Record, RegFile, Take};
        use fpgamap::regs::{addr, status};
        use scope_core::readout::{Holder, ReadOut};
        use std::vec::Vec;
        const PAGE: usize = console::DUMP_PAGE;
        let setup = Setup { depth: scope_core::acq::Depth::S8K, ..Setup::default() };
        let lanes = [3, 7].map(|step| -> Vec<i8> {
            (0..8192).map(|k| ((k * step + k / 256) % 251) as u8 as i8).collect()
        });
        let readout = ReadOut::new();
        let mut claim = readout.claim(Holder::Console).unwrap();
        let record = Record::new(Fmt::Dual, 0, 5000, [&lanes[0], &lanes[1]], Some((4096, 0)));
        let held = Take::held(std::vec![record], status::STOPPED | status::DONE_ANY);
        let mut bus = RegFile::with(held);
        let mut dump = |lane: usize, page| {
            bus.clear_log();
            let clock = crate::clock::host::clock();
            let view = RecordView::RUNNING;
            let d = dump_take(
                &mut bus,
                &setup,
                DumpPart { lane: ChannelId::of(lane == 1), display: false, page },
                clock,
                &mut || {},
                view,
                &mut claim,
            );
            (d.unwrap(), bus.reads_of(addr::RECORD_FIFO))
        };
        for (lane, codes) in lanes.iter().enumerate() {
            let crc = |part: &[i8]| {
                scope_core::crc::crc32(0, &part.iter().map(|&c| c as u8).collect::<Vec<_>>())
            };
            let (header, _) = dump(lane, None);
            assert_eq!((header.n, header.crc), (8192, crc(codes)));
            for (p, want) in codes.chunks(PAGE).enumerate() {
                let (d, pops) = dump(lane, Some(p as u16));
                assert_eq!((&d.page[..d.got], d.crc, pops), (want, crc(want), PAGE), "page {p}");
            }
            let (past, pops) = dump(lane, Some(64));
            assert_eq!((past.got, past.crc, pops), (0, 0, 0));
        }
    }
}
