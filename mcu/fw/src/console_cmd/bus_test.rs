//! Console XW: the bus write timing test (`WriteDset` over random overlay codes, read back at the
//! normal timing) and its reply (cold: memory.x slow block by module pattern).
use crate::console_cmd::screen::finish_running_sweep;
use crate::pass::state::{AcqState, FileState, PowerState, Time, UiState};
use crate::{Hw, console_cmd, display, dma, shot_compare};
use console::Line;
use console::reply::screen as reply;
use ui::BandFrame;

/// XW: the bus write test on the v3 image after the running sweep ends; the reply lists its
/// counters.
#[inline(never)]
pub(super) fn bus_write_test_cmd(
    out: &mut Line,
    t: &console::BusWriteTest,
    hw: &mut Hw,
    acq: &mut AcqState,
    ui: &mut UiState,
    power: &PowerState,
    files: &mut FileState,
) {
    let image = fpgamap::image::Loaded::read(&mut hw.fpga);
    if let Err(refusal) = console::ReadBack::BusWriteTest.check_image(&image) {
        out.say(refusal);
    } else {
        // A running sweep ends first (as SHOT?), so the test frames start at band 0 and the
        // redraw afterwards restores the screen from band 0.
        finish_running_sweep(hw, acq, ui, power, files);
        let time = Time::new(hw.clock, &hw.uptime);
        let r = bus_write_test(time, &mut hw.fpga, &mut hw.dma, ui.frame, t);
        ui.redraw.request();
        let p = &r.pairs;
        out.say(reply::xw(&reply::XwReport {
            dset: t.dset,
            regs: r.regs,
            frames: t.frames,
            words: r.words,
            bad_frames: r.bad_frames,
            mismatched: r.mismatched,
            timeouts: r.timeouts,
            shift_prev: r.shift_prev,
            shift_next: r.shift_next,
            upload_cycles: r.upload_cycles,
            dma: (t.mode == console::XwMode::Dma).then_some((
                r.push_errors,
                reply::XwPairs {
                    count: p.count,
                    zero: p.zero,
                    q_min: p.q_min,
                    q_max: p.q_max,
                    ticks_min: p.ticks_min,
                    ticks_max: p.ticks_max,
                },
            )),
            first: r.first,
        }));
    }
}

/// Result of one `XW` command (bus write timing test).
pub(crate) struct BusWriteResult {
    /// (SNCTL0, SNWTCFG0) read back while the test timing was set.
    pub(crate) regs: (u32, u32),
    pub(crate) words: u32,
    pub(crate) bad_frames: u32,
    pub(crate) mismatched: u32,
    pub(crate) timeouts: u32,
    /// CPU cycles of the band uploads alone (all frames, not `frame.begin` / the draw): the
    /// knob's effect on the bus.
    pub(crate) upload_cycles: u32,
    pub(crate) shift_prev: u32,
    pub(crate) shift_next: u32,
    /// First failing frame: (frame, x, y, read colour, expected colour).
    pub(crate) first: Option<reply::XwFirst>,
    /// XwMode::Dma: failed band pushes and the 32-bit pair reads made while the pushes ran.
    pub(crate) push_errors: u32,
    pub(crate) pairs: PairReads,
}

/// X2 gate 'parallel pair-read loop (0 torn pairs)': CH1 frequency events/ticks (32-bit snapshot
/// pairs, high word first) read while a band push runs. With a steady generator signal ticks /
/// events (= clocks per period) is constant up to the counter quantisation. The pair is read by
/// stats_regs::read_stats (a window end between events and ticks = retry), so a q outlier left
/// = a 32-bit value torn across two snapshots (only when the high word differs between the two
/// snapshots; ticks_max >= 0x10000 shows the high word is in play). The host judges q_min/q_max.
#[derive(Default)]
pub(crate) struct PairReads {
    pub(crate) count: u32,
    /// Pairs with events = 0 (no q).
    pub(crate) zero: u32,
    pub(crate) q_min: u32,
    pub(crate) q_max: u32,
    pub(crate) ticks_min: u32,
    pub(crate) ticks_max: u32,
}

impl PairReads {
    pub(crate) fn read(&mut self, fpga: &mut impl fpgamap::Bus) {
        // the product read (interface v3: snapshot strobe, then the CH1 rows), so the gate judges
        // what MEAS uses
        fpgamap::stats_regs::snap_stats(&mut *fpga);
        let scope_core::measure::StatsRaw { events, ticks } =
            fpgamap::stats_regs::read_stats(&mut *fpga, 0);
        if self.count == 0 {
            (self.q_min, self.ticks_min) = (u32::MAX, u32::MAX);
        }
        self.count += 1;
        self.ticks_min = self.ticks_min.min(ticks);
        self.ticks_max = self.ticks_max.max(ticks);
        if events == 0 {
            self.zero += 1;
            return;
        }
        let q = ticks / events;
        self.q_min = self.q_min.min(q);
        self.q_max = self.q_max.max(q);
    }
}

/// Single-bit neighbours of the overlay data register 0x01 that a write leaves without effect in
/// interface v3 (0x00/0x09 not mapped, 0x05 = image_kind, read-only; 0x03 = overlay_ptr is a real
/// register, so it is not one of them): a mis-decoded address adds or drops an overlay word = a
/// pixel shift in the read-back.
pub(crate) const XW_NEIGHBOURS: [u8; 3] = [0x00, 0x05, 0x09];

// FWA-52: no neighbour row takes a write in the register map (regs::ROW_KIND, regmap_v3): a later
// map that gives one of them a writable row stops the build here, not as a wrong XW result.
const _: () = {
    let mut i = 0;
    while i < XW_NEIGHBOURS.len() {
        let row = XW_NEIGHBOURS[i];
        match fpgamap::regs::ROW_KIND[row as usize] {
            None | Some((_, fpgamap::regs::Kind::Read)) => {}
            _ => panic!("XW_NEIGHBOURS: a row of the map takes a write"),
        }
        let mut k = 0;
        while k < fpgamap::regs::KEYED_WRITES.len() {
            assert!(fpgamap::regs::KEYED_WRITES[k].0 != row, "XW_NEIGHBOURS: a keyed write row");
            k += 1;
        }
        i += 1;
    }
};

/// Fills the band with the xorshift32 codes of (seed, frame `n`, band).
fn draw_random_codes(f: &mut ui::Frame, seed: u32, n: u8) {
    let mut x = seed ^ (u32::from(n) << 24) ^ ((f.band() as u32 + 1).wrapping_mul(0x9E37_79B9));
    for y in f.y0()..f.y0() + ui::BAND_ROWS {
        for px in 0..ui::WIDTH {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            f.set(px, y, ui::Code::new(x as u8));
        }
    }
}

/// Per frame, random overlay codes (xorshift32 per (seed, frame, band), so the compare re-renders
/// the same pixels) uploaded at `t.dset`, then read back by shot_compare::capture_compare at
/// the normal write timing; ends on the normal timing.
// Cold (setting change / SCPI / test path): own section, kept out of the fast-flash hot patterns
// (see fw/memory.x).
pub(crate) fn bus_write_test(
    mut time: Time<'_>,
    fpga: &mut impl fpgamap::Bus,
    dma: &mut dma::Dma,
    frame: &mut ui::Frame,
    t: &console::BusWriteTest,
) -> BusWriteResult {
    let clock = time.clock;
    let mut r = BusWriteResult {
        regs: (0, 0),
        words: 0,
        bad_frames: 0,
        mismatched: 0,
        timeouts: 0,
        upload_cycles: 0,
        shift_prev: 0,
        shift_next: 0,
        first: None,
        push_errors: 0,
        pairs: PairReads::default(),
    };
    for n in 0..t.frames {
        let mut draw = |f: &mut ui::Frame| draw_random_codes(f, t.seed, n);
        {
            // the guard holds the bus at the test timing for the upload; its drop restores the
            // normal timing before the compare
            let mut dset = console_cmd::dset::WriteDset::new(&mut *fpga, &mut *dma, t.dset);
            r.regs = dset.regs;
            let (fpga, dma) = dset.bus();
            let t0 = clock.now_cycles();
            let mut drawn = 0u32; // cycles of `frame.begin` + draw: not write timing (FWA-53)
            for b in 0..ui::BANDS {
                let t1 = clock.now_cycles();
                frame.begin(b);
                draw(frame);
                drawn = drawn.wrapping_add(clock.now_cycles().wrapping_sub(t1));
                match t.mode {
                    console::XwMode::Plain => {
                        r.words += display::upload_band(&mut *fpga, frame) as u32;
                        continue;
                    }
                    console::XwMode::Dma => {
                        display::begin_band(&mut *fpga, b);
                        let pushed = dma.push_while(&mut *fpga, frame.as_bytes(), |dma, fpga| {
                            // Bounded: one pair round ~1 us, 10_000 rounds cap the wait at ~10
                            // ms;
                            // the push has its own bound.
                            for _ in 0..10_000 {
                                if dma.transfer_ended() {
                                    break;
                                }
                                r.pairs.read(fpga);
                            }
                        });
                        if pushed.is_err() {
                            r.push_errors += 1;
                        }
                        r.words += ui::BAND_WORDS as u32;
                        continue;
                    }
                    console::XwMode::Neighbours => {}
                }
                display::begin_band(&mut *fpga, b);
                for (i, word) in frame.words().enumerate() {
                    fpga.push(fpgamap::regs::OVERLAY_DATA, word);
                    fpga.write_raw(XW_NEIGHBOURS[i % XW_NEIGHBOURS.len()], !word);
                    r.words += 2;
                }
            }
            let spent = clock.now_cycles().wrapping_sub(t0);
            r.upload_cycles = r.upload_cycles.wrapping_add(spent.wrapping_sub(drawn));
        }
        let c = shot_compare::capture_compare(&mut *fpga, frame, &mut draw, &mut time, 0, None);
        time.kick()();
        if c.mismatched != 0 || !c.complete {
            r.bad_frames += 1;
            if r.first.is_none() {
                r.first = c.first.map(|at| reply::XwFirst { frame: n, at });
            }
        }
        r.mismatched += c.mismatched as u32;
        r.timeouts += u32::from(!c.complete);
        r.shift_prev += c.shift_prev as u32;
        r.shift_next += c.shift_next as u32;
    }
    r
}
