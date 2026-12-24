//! Host tests of the whole-record CSV save (K32 / K64 held records): the FIFO reads of one save, the file, the drive
//! after it and the percent shown.
use super::*;
use fpgamap::acq::{AcqMode, Depth};
use fpgamap::csv::Csv;
use fpgamap::regs::status::{DONE_ANY, STOPPED};

const HELD: RecordView = RecordView { stopped: true, gen: 0, gain: [1024; 2] };

/// One held record and what its save must read and write.
struct Held {
    what: &'static str,
    setup: Setup,
    bus: Bus,
    ch: usize,
    /// The row codes of the file: the written samples of the source channel (PEAK: the mean of each pair).
    rows: Vec<i8>,
    /// FIFO words that hold the rows.
    words: u32,
}

/// Every code, the two longest ones (-128 and 127) included.
fn ramp(n: usize, seed: usize) -> Vec<i8> {
    (0..n).map(|i| (i * 7 + seed) as u8 as i8).collect()
}

/// The held record of `depth` at timebase `tb` with the channels `on`, read from channel `ch`; `code` = its samples;
/// `cut` = the record elements that a stop left written (None: all).
fn held(what: &'static str, depth: Depth, tb: u8, on: [bool; 2], mode: AcqMode, ch: usize, code: impl Fn(usize) -> i8, cut: Option<(usize, usize)>) -> Held {
    let mut setup = Setup { depth, tb: tb.into(), mode, ..Setup::default() };
    (setup.ch[0].on, setup.ch[1].on) = (on[0], on[1]);
    let acq = setup.acq();
    let regs = acq.regs();
    assert_eq!((acq.depth, acq.peak_active(), regs.single()), (depth, mode == AcqMode::Peak, what.ends_with("SINGLE")), "{what}");
    let fmt = if acq.peak_active() { fpga_model::Fmt::Peak } else if regs.single() { fpga_model::Fmt::Single } else { fpga_model::Fmt::Dual };
    let per_elem = fmt.per_elem();
    let n = depth.samples() as usize;
    let (lo, hi) = cut.unwrap_or((0, n / per_elem));
    let source: Vec<i8> = (0..n).map(code).collect();
    let other = ramp(n, 101);
    let ch_samples = |c: usize| if c == ch { &source } else { &other };
    let part = |c: usize| &ch_samples(c)[lo * per_elem..hi * per_elem];
    let single = fmt == fpga_model::Fmt::Single;
    let lanes = if single { [part(ch), &[][..]] } else { [part(0), part(1)] };
    let ring = regs.ring_log2();
    let start = fpga_model::Record::capacity(fmt, ring) - 1000; // the record runs over the end of its ring
    let record = fpga_model::Record::new(fmt, ring, start, lanes, Some((regs.pre as usize - lo, 0)));
    let mut rows = part(ch).to_vec();
    if single && n / per_elem == fpga_model::Record::capacity(fmt, ring) {
        rows.pop(); // a SINGLE window over the whole ring: its last sample would be the oldest one again
    }
    if acq.peak_active() {
        rows = rows.chunks(2).map(|p| (p[0] as i16 + p[1] as i16 + 1).div_euclid(2) as i8).collect();
    }
    let words = if single { rows.len().div_ceil(2) } else { rows.len() * if acq.peak_active() { 2 } else { 1 } } as u32;
    Held { what, setup, bus: fpga_model::RegFile::with(fpga_model::Take::held(vec![record], STOPPED | DONE_ANY)), ch, rows, words }
}

/// The records a whole-record save reads: 32K and 64K, one and two channels, PEAK, and one cut by a stop.
fn records() -> Vec<Held> {
    let ramp = |i: usize| (i * 7 + 3) as u8 as i8;
    vec![
        held("32K dual", Depth::K32, 10, [true, true], AcqMode::Sample, 1, ramp, None),
        held("32K one channel", Depth::K32, 12, [true, false], AcqMode::Sample, 0, ramp, None),
        held("32K SINGLE", Depth::K32, 6, [true, false], AcqMode::Sample, 0, ramp, None),
        held("64K SINGLE", Depth::K64, 12, [false, true], AcqMode::Sample, 1, ramp, None),
        held("32K PEAK", Depth::K32, 16, [true, true], AcqMode::Peak, 0, ramp, None),
        held("32K dual, cut", Depth::K32, 10, [true, true], AcqMode::Sample, 0, ramp, Some((9_001, 30_000))),
    ]
}

impl Held {
    /// The save requested as WAVE1.CSV; returns the header the file gets.
    fn request(&mut self, io: &mut CsvIo) -> Csv<'static> {
        assert!(io.request(&mut self.bus, readout(), 0, self.ch, 10, Some(&self.setup), None, 0, HELD).is_none(), "{}", self.what);
        io.text()
    }

    fn poll(&mut self, io: &mut CsvIo, d: &mut Ram, ms: u32) -> Option<Outcome> {
        io.poll(&mut self.bus, ms, d, Some(&self.setup), HELD)
    }

    /// Polls once a millisecond from `ms` to the end of the save.
    fn finish(&mut self, io: &mut CsvIo, d: &mut Ram, ms: u32) -> Outcome {
        (ms + 1..ms + 50_000).find_map(|ms| self.poll(io, d, ms)).expect("the save never answered")
    }

    /// The file text: the header over every row.
    fn want(&self, header: Csv<'static>) -> Vec<u8> {
        text(&Csv { samples: &self.rows, ..header })
    }
}

/// A save pops every written sample of its record once, and nothing else.
#[test]
fn a_whole_record_save_pops_each_written_sample_once() {
    let (mut popped, mut written) = (vec![], vec![]);
    for mut r in records() {
        let (mut d, mut io) = (ram(), CsvIo::new());
        let header = r.request(&mut io);
        let o = r.finish(&mut io, &mut d, 0);
        assert_eq!(o.note, "Saved", "{}", r.what);
        assert!(file(&mut d, "WAVE1.CSV").unwrap() == r.want(header), "{}: file text", r.what);
        popped.push((r.what, r.bus.pops));
        written.push((r.what, r.words));
    }
    assert_eq!(popped, written, "FIFO words");
}
