//! Host tests of the whole-record CSV save (K32 / K64 held records): the FIFO reads of one save,
//! the file, the drive after it and the percent shown.
use super::*;
use crate::csv_text::Csv;
use fpga_model::{Fmt, Record};
use fpgamap::regs::addr::CMD_RELEASE;
use fpgamap::regs::status::{DONE_ANY, STOPPED};
use scope_core::acq::{AcqMode, Depth};
use scope_core::timebase::Tb;

const HELD: RecordView =
    RecordView { stopped: true, gen: 0, gain: [1024; 2], split: 0, view: None, view_steps: 0 };

/// One held record and what its save must read and write.
struct Held {
    what: &'static str,
    setup: Setup,
    bus: Bus,
    ch: usize,
    /// The row codes of the file: the written samples of the source channel (PEAK: minimum, maximum
    /// of each pair).
    rows: Vec<i8>,
    /// FIFO words that hold the rows.
    words: u32,
}

/// Every code, the two longest ones (-128 and 127) included.
fn ramp(n: usize, seed: usize) -> Vec<i8> {
    (0..n).map(|i| (i * 7 + seed) as u8 as i8).collect()
}

/// Which held record `held` makes: `depth` at timebase `tb` with the channels `on`, read from
/// channel `ch`.
struct HeldSpec {
    what: &'static str,
    depth: Depth,
    tb: Tb,
    on: [bool; 2],
    mode: AcqMode,
    ch: usize,
    /// The record elements that a stop left written (None: all).
    cut: Option<(usize, usize)>,
}

impl HeldSpec {
    fn new(
        what: &'static str,
        depth: Depth,
        tb: Tb,
        on: [bool; 2],
        mode: AcqMode,
        ch: usize,
    ) -> Self {
        Self { what, depth, tb, on, mode, ch, cut: None }
    }

    fn cut(self, cut: (usize, usize)) -> Self {
        Self { cut: Some(cut), ..self }
    }
}

/// The held record of `spec`; `code` = its samples.
fn held(spec: HeldSpec, code: impl Fn(usize) -> i8) -> Held {
    let HeldSpec { what, depth, tb, on, mode, ch, cut } = spec;
    let mut setup = Setup { depth, tb, mode, ..Setup::default() };
    (setup.ch[0].on, setup.ch[1].on) = (on[0], on[1]);
    let acq = setup.acq();
    let regs = acq.derive().regs;
    assert_eq!(
        (acq.depth, acq.derive().peak_active(), regs.single()),
        (depth, mode == AcqMode::Peak, what.ends_with("SINGLE")),
        "{what}"
    );
    let fmt = if acq.derive().peak_active() {
        fpga_model::Fmt::Peak
    } else if regs.single() {
        fpga_model::Fmt::Single
    } else {
        fpga_model::Fmt::Dual
    };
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
    // the record runs over the end of its ring
    let start = fpga_model::Record::capacity(fmt, ring) - 1000;
    let record =
        fpga_model::Record::new(fmt, ring, start, lanes, Some((regs.pre as usize - lo, 0)));
    let mut rows = part(ch).to_vec();
    if single && n / per_elem == fpga_model::Record::capacity(fmt, ring) {
        // a SINGLE window over the whole ring: its last sample would be the oldest one again
        rows.pop();
    }
    let words = if single { rows.len().div_ceil(2) } else { rows.len() } as u32;
    Held {
        what,
        setup,
        bus: fpga_model::RegFile::with(fpga_model::Take::held(vec![record], STOPPED | DONE_ANY)),
        ch,
        rows,
        words,
    }
}

/// The number of records `record` makes.
const RECORDS: usize = 6;

/// The records a whole-record save reads: 32K and 64K, one and two channels, PEAK, and one cut by a
/// stop.
fn record(i: usize) -> Held {
    let ramp = |i: usize| (i * 7 + 3) as u8 as i8;
    match i {
        0 => held(
            HeldSpec::new("32K dual", Depth::K32, Tb::Us10, [true, true], AcqMode::Sample, 1),
            ramp,
        ),
        1 => held(
            HeldSpec::new(
                "32K one channel",
                Depth::K32,
                Tb::Us50,
                [true, false],
                AcqMode::Sample,
                0,
            ),
            ramp,
        ),
        2 => {
            // the HDS2202 has no SINGLE record: one channel at its highest rate is DUAL there
            let what = if is_hds2202() { "32K one channel, fastest" } else { "32K SINGLE" };
            held(
                HeldSpec::new(what, Depth::K32, Tb::Ns500, [true, false], AcqMode::Sample, 0),
                ramp,
            )
        }
        3 => held(
            HeldSpec::new("64K SINGLE", Depth::K64, Tb::Us50, [false, true], AcqMode::Sample, 1),
            ramp,
        ),
        4 => held(
            HeldSpec::new("32K PEAK", Depth::K32, Tb::Ms1, [true, true], AcqMode::Peak, 0),
            ramp,
        ),
        _ => held(
            HeldSpec::new("32K dual, cut", Depth::K32, Tb::Us10, [true, true], AcqMode::Sample, 0)
                .cut((9_001, 30_000)),
            ramp,
        ),
    }
}

fn records() -> Vec<Held> {
    (0..RECORDS).map(record).collect()
}

impl Held {
    /// The save requested as WAVE1.CSV; returns the header the file gets.
    fn request(&mut self, io: &mut CsvIo) -> Csv<'static> {
        assert!(
            io.request(&mut self.bus, readout(), &wanted(0, self.ch, Some(&self.setup)), &HELD, 0)
                .is_none(),
            "{}",
            self.what
        );
        io.text()
    }

    fn poll(&mut self, io: &mut CsvIo, d: &mut Ram, ms: u32) -> Option<Outcome> {
        io.poll(&mut self.bus, ms, d, Some(&self.setup), &HELD)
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
        assert_eq!(o.note, FileResult::Saved, "{}", r.what);
        assert!(file(&mut d, "WAVE1.CSV").unwrap() == r.want(header), "{}: file text", r.what);
        popped.push((r.what, r.bus.pops));
        written.push((r.what, r.words));
    }
    assert_eq!(popped, written, "FIFO words");
}

/// Where the trigger of a cut one-channel record sits: the FPGA counts the window from there.
#[derive(Clone, Copy, Debug)]
enum Trigger {
    /// The first or the second sample of its element (`lane`).
    Lane(u8),
    /// Stopped before it: the window counts from the end of the record.
    None,
}

/// A 64K one-channel record that a stop cut, saved from an even or an odd sample of its ring. The
/// FIFO pairs the samples from the first one of the window on, not by element
/// (`docs/developer/47-record-contract.md`, Window and FIFO), so row k is the k-th sample of the
/// written part. A trigger may be either sample of its element, so one end sample is left out: the
/// last for the first sample, the first for the second one.
#[test]
fn a_cut_one_channel_record_save_holds_its_samples_from_an_even_or_an_odd_start() {
    const N: usize = 65_536;
    let code = |i: usize| (i * 7 + i / 256) as u8 as i8;
    for cut in [(9_000, 30_000), (9_001, 30_000), (9_002, 29_999), (9_003, 29_999)] {
        for (trigger, skip) in [(Trigger::Lane(0), 0), (Trigger::Lane(1), 1), (Trigger::None, 0)] {
            let what = std::format!("elements {cut:?}, {trigger:?}");
            let one = [false, true];
            let mut r = held(
                HeldSpec::new("64K SINGLE", Depth::K64, Tb::Us50, one, AcqMode::Sample, 1).cut(cut),
                code,
            );
            let record = &mut r.bus.records[0];
            // four samples a store word: the ring starts move the first sample over all of them
            let samples = &(0..N).map(code).collect::<Vec<i8>>()[2 * cut.0..2 * cut.1];
            let first = Record::capacity(Fmt::Single, record.n) - 1_000 + cut.0 % 2;
            let element = r.setup.acq().derive().regs.pre as usize - cut.0;
            *record = Record::new(
                Fmt::Single,
                record.n,
                first,
                [samples, &[]],
                match trigger {
                    Trigger::Lane(lane) => Some((element, lane)),
                    Trigger::None => None,
                },
            );
            let rows = samples.len() - usize::from(matches!(trigger, Trigger::Lane(_)));
            r.rows = samples[skip..skip + rows].to_vec();

            let (mut d, mut io) = (ram(), CsvIo::new());
            let header = r.request(&mut io);
            assert_eq!(r.finish(&mut io, &mut d, 0).note, FileResult::Saved, "{what}");
            let got = std::string::String::from_utf8(file(&mut d, NAME).unwrap()).unwrap();
            assert!(got.as_bytes() == r.want(header), "{what}: file text");
            // the code of every row, read back from its volts: 0.4 V a code
            let read = got.split_once("Voltage(V)\r\n").unwrap().1.lines().map(|row| {
                let volts: f64 = row.split_once(',').unwrap().1.parse().unwrap();
                (volts / 0.4).round() as i8
            });
            assert!(read.eq(r.rows.iter().copied()), "{what}: samples");
            assert_eq!(r.bus.pops as usize, rows.div_ceil(2), "{what}: FIFO words");
        }
    }
}

/// WAVE1.CSV of a save of `r`, as text.
fn saved(r: &mut Held) -> std::string::String {
    let (mut d, mut io) = (ram(), CsvIo::new());
    r.request(&mut io);
    assert_eq!(r.finish(&mut io, &mut d, 0).note, FileResult::Saved, "{}", r.what);
    std::string::String::from_utf8(file(&mut d, "WAVE1.CSV").unwrap()).unwrap()
}

/// The whole text of a Peak CSV of CH1 at the default 1 V/div with a 10X probe (0.4 V per code):
/// `interval` = its 'Time interval', then the minimum and the maximum of every pair as two rows.
/// Own text, not crate::csv_text.
fn peak_text(interval: &str, pairs: impl Iterator<Item = (i8, i8)>) -> std::string::String {
    let mut want = std::format!(
        "Channel\t\t\t  :,CH1\r\nFrequency\t\t\t  :,?\r\nPeriod \t\t\t  :,?\r\nPK-PK\t\t\t\t  :,?\r\nAverage\t\t\t  :,?\r\n\
         Vertical pos\t\t  :,0.00V\r\nProbe attenuation\t  :,10X\r\nVoltage per ADC value:,0.400000V/A\r\n\
         Time interval\t\t  :,{interval}\r\n\r\nindex,CH1_Voltage(V)\r\n"
    );
    for (i, code) in pairs.flat_map(|(min, max)| [min, max]).enumerate() {
        let tenths = i32::from(code) * 4;
        let sign = if tenths < 0 { "-" } else { "" };
        want += &std::format!("{i},{sign}{}.{}0\r\n", tenths.abs() / 10, tenths.abs() % 10);
    }
    want
}

/// The samples of a PEAK record: pair k = (minimum, maximum), a one-pair glitch of code 100 every
/// 500 pairs.
fn peak_code(i: usize) -> i8 {
    let k = i / 2;
    let max = if k % 500 == 7 { 100 } else { (k % 37) as i8 };
    if i % 2 == 0 { -((k % 23) as i8) - 1 } else { max }
}

/// Peak detect, display window: the record's groups of `ratio` samples come as (maximum, minimum);
/// the file holds the minimum, then the maximum of each, at half the group's time.
#[test]
fn a_peak_window_save_holds_min_and_max_of_every_pair() {
    let mut r = held(
        HeldSpec::new("16K PEAK", Depth::S16K, Tb::Ms1, [true, true], AcqMode::Peak, 0),
        peak_code,
    );
    let win = scope_core::window::take_window(&scope_core::setup::display_window(&r.setup, &HELD));
    let scope_core::window::Mode::Zip(ratio) = win.mode else { panic!("{win:?}") };
    let (first, ratio) = (win.first() as usize, ratio as usize);
    let pairs = (0..win.win_len as usize / 2).map(|g| {
        let group = (first + g * ratio..first + (g + 1) * ratio).map(peak_code);
        (group.clone().min().unwrap(), group.max().unwrap())
    });
    let want = peak_text("20.00uS", pairs);
    assert!(want.contains(",40.00\r\n"), "the glitch is in the window");
    let got = saved(&mut r);
    let at = got.bytes().zip(want.bytes()).position(|(a, b)| a != b);
    assert!(
        got == want,
        "{} bytes, want {}, first difference at {at:?}: {:?}",
        got.len(),
        want.len(),
        &got[at.unwrap_or(0)..][..40]
    );
}

/// Peak detect, whole record: every sample of the record is a row (minimum first, as the record
/// holds them) at the record's sample interval.
#[test]
fn a_peak_whole_record_save_holds_min_and_max_of_every_pair() {
    let mut r = held(
        HeldSpec::new("32K PEAK", Depth::K32, Tb::Ms1, [true, true], AcqMode::Peak, 0),
        peak_code,
    );
    let want = peak_text("400.00nS", (0..16_384).map(|k| (peak_code(2 * k), peak_code(2 * k + 1))));
    let got = saved(&mut r);
    let at = got.bytes().zip(want.bytes()).position(|(a, b)| a != b);
    assert!(
        got == want,
        "{} bytes, want {}, first difference at {at:?}: {:?}",
        got.len(),
        want.len(),
        &got[at.unwrap_or(0)..][..40]
    );
}

const NAME: &str = "WAVE1.CSV";

/// What WAVE1.CSV is on the drive before the save.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Older {
    None,
    /// Far more clusters than the save's bound.
    Longer,
    Shorter,
    /// As many clusters as the bound: the save reuses the chain.
    SameClusters,
}

const OLDER: [Older; 4] = [Older::None, Older::Longer, Older::Shorter, Older::SameClusters];

impl Older {
    fn clusters(self, bound: u32) -> u32 {
        match self {
            Older::None => 0,
            Older::Longer => 1_100,
            Older::Shorter => 3,
            Older::SameClusters => bound.div_ceil(SECTOR),
        }
    }

    /// The save frees a chain of the older file in a lend of its own.
    fn is_freed(self) -> bool {
        matches!(self, Older::Longer | Older::Shorter)
    }
}

fn old_file(d: &mut Ram, older: Older, bound: u32) {
    if older != Older::None {
        let v = Volume::mount(d).unwrap();
        v.create_len(d, &mut [0u8; fat::SECTOR], "", NAME, older.clusters(bound) * SECTOR).unwrap();
    }
}

/// The FAT12 entry of cluster `c` (the drive's one FAT, `testdata/drive.rs`).
fn fat_next(d: &Ram, c: u16) -> u16 {
    let at = 0x40000 + c as usize * 3 / 2;
    let v = u16::from_le_bytes([d.d[at], d.d[at + 1]]);
    if c & 1 == 1 { v >> 4 } else { v & 0xFFF }
}

/// The clusters of the chain that starts at `first`.
fn chain_len(d: &Ram, first: u16) -> u32 {
    let (mut c, mut n) = (first, 0);
    while c < 0xFF8 {
        assert!(c >= 2 && n < 4096, "broken chain at cluster {c}");
        (c, n) = (fat_next(d, c), n + 1);
    }
    n
}

fn free_clusters(d: &mut Ram) -> u32 {
    let v = Volume::mount(d).unwrap();
    (2..v.clusters + 2).filter(|&c| fat_next(d, c as u16) == 0).count() as u32
}

/// The file size the save of record `i` opens its file with (the bound of its length): read after
/// the open lend, the save then runs into refused lends and ends.
fn bound_of(i: usize) -> u32 {
    let (mut r, mut d) = (record(i), ram());
    d.grants = Some(1);
    let mut bound = None;
    run_save(&mut r, &mut d, |pass, io, d, _| {
        if d.grants == Some(0) && bound.is_none() {
            let v = Volume::mount(d).unwrap();
            bound = v.lookup(d, NAME).unwrap().map(|e| e.size);
        }
        if io.percent().is_none() {
            d.grants = None; // the removal of the partial file
        }
        (pass as u32 * 1_000 + 1, HELD)
    });
    bound.expect("the file is opened")
}

/// What `run_save` returns.
struct Saved {
    outcome: Outcome,
    passes: usize,
    header: Csv<'static>,
}

/// One save of `r` onto `d`: pass `n` is polled with the ms and record view `script` gives it,
/// until the save answers.
fn run_save(
    r: &mut Held,
    d: &mut Ram,
    mut script: impl FnMut(usize, &CsvIo, &mut Ram, &Bus) -> (u32, RecordView),
) -> Saved {
    let mut io = CsvIo::new();
    let header = r.request(&mut io);
    for pass in 0..200_000 {
        let (ms, view) = script(pass, &io, d, &r.bus);
        if let Some(outcome) = io.poll(&mut r.bus, ms, d, Some(&r.setup), &view) {
            assert!(io.idle() && io.percent().is_none(), "{}: idle after the outcome", r.what);
            return Saved { outcome, passes: pass + 1, header };
        }
    }
    panic!("{}: the save never answered", r.what);
}

/// A pass a millisecond apart, the record held.
fn plain(pass: usize) -> (u32, RecordView) {
    (pass as u32 + 1, HELD)
}

/// A save with nothing in its way: what its passes and lends are.
struct Course {
    passes: usize,
    lends: u32,
    /// The pass of the first lend (the file is opened in it).
    first_lend: usize,
    /// Sector writes of the last pass.
    last_pass_writes: u32,
    want: Vec<u8>,
    bound: u32,
}

fn course(i: usize, older: Older) -> Course {
    let bound = bound_of(i);
    let (mut r, mut d) = (record(i), ram());
    old_file(&mut d, older, bound);
    const LENDS: u32 = 1_000_000;
    d.grants = Some(LENDS);
    let (mut first_lend, mut writes) = (None, vec![]);
    let s = run_save(&mut r, &mut d, |pass, _, d, _| {
        if first_lend.is_none() && d.grants != Some(LENDS) {
            first_lend = Some(pass - 1);
        }
        writes.push(d.writes);
        plain(pass)
    });
    assert_eq!(s.outcome.note, FileResult::Saved, "{}", r.what);
    let want = r.want(s.header);
    assert!((want.len() as u32) < bound, "{}: the file is cut in Close", r.what);
    let course = Course {
        passes: s.passes,
        lends: LENDS - d.grants.unwrap(),
        first_lend: first_lend.unwrap(),
        last_pass_writes: d.writes - writes[s.passes - 1],
        want,
        bound,
    };
    let (file, close) = (course.want.len().div_ceil(SECTOR as usize) as u32, 1);
    assert_eq!(
        course.lends,
        1 + u32::from(older.is_freed()) + file + close,
        "{} {older:?}: lends",
        r.what
    );
    course
}

/// The passes an early end is tried at: the first ones, the open and the two passes after it (Free
/// or Write), a third, half, the last three.
fn grid(c: &Course) -> Vec<usize> {
    let n = c.passes;
    let f = c.first_lend;
    let mut at: Vec<usize> = [0, 1, 2, f, f + 1, f + 2, n / 3, n / 2, n - 3, n - 2, n - 1].into();
    at.sort_unstable();
    at.dedup();
    at
}

/// The file `r` saved: its size, its chain, its text and the drive around it.
fn assert_saved(
    r: &Held,
    d: &mut Ram,
    o: &Outcome,
    want: &[u8],
    free_before: u32,
    older_clusters: u32,
) {
    let what = std::format!("{}: {o:?}", r.what);
    assert_eq!(o.note, FileResult::Saved, "{what}");
    assert!(
        matches!(o.tail, crate::SaveTail::Bytes(n) if n as usize == want.len()),
        "{what}: tail"
    );
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, NAME).unwrap().expect("the file");
    assert_eq!(e.size as usize, want.len(), "{what}: entry size = text length");
    let clusters = want.len().div_ceil(SECTOR as usize) as u32;
    assert_eq!(chain_len(d, e.cluster), clusters, "{what}: chain = ceil(size / 4096)");
    assert_eq!(
        free_clusters(d) + clusters,
        free_before + older_clusters,
        "{what}: no lost cluster"
    );
    assert!(file(d, NAME).unwrap() == want, "{what}: file text");
    fsck_clean(&what, d);
}

/// The save ended early: no WAVE1.CSV (the older one replaced is gone too), its clusters free, the
/// take released once.
fn assert_removed(
    r: &Held,
    d: &mut Ram,
    o: &Outcome,
    note: FileResult,
    free_before: u32,
    older_clusters: u32,
) {
    let what = std::format!("{}: {o:?}", r.what);
    assert_eq!(o.note, note, "{what}");
    assert!(file(d, NAME).is_none(), "{what}: no file");
    assert_eq!(free_clusters(d), free_before + older_clusters, "{what}: its clusters are free");
    assert_eq!(r.bus.writes_to(CMD_RELEASE), 1, "{what}: one release");
    fsck_clean(&what, d);
}

/// The drive as the save found it, and the take released once.
fn assert_untouched(r: &Held, d: &Ram, o: &Outcome, note: FileResult, before: &[u8]) {
    let what = std::format!("{}: {o:?}", r.what);
    assert_eq!(o.note, note, "{what}");
    assert!(d.d == before, "{what}: the image is unchanged");
    assert_eq!(r.bus.writes_to(CMD_RELEASE), 1, "{what}: one release");
}

/// After a save the entry size is the text length, the chain ceil(size / 4096) clusters and the
/// drive clean, with no older file, a longer one, a shorter one and one of the bound's cluster
/// count.
#[test]
fn a_whole_record_save_leaves_the_file_of_its_text_length_and_a_clean_drive() {
    for i in 0..RECORDS {
        for older in OLDER {
            let bound = bound_of(i);
            let (mut r, mut d) = (record(i), ram());
            old_file(&mut d, older, bound);
            let free_before = free_clusters(&mut d);
            let s = run_save(&mut r, &mut d, |pass, _, _, _| plain(pass));
            let want = r.want(s.header);
            assert_saved(&r, &mut d, &s.outcome, &want, free_before, older.clusters(bound));
            assert_eq!(r.bus.writes_to(CMD_RELEASE), 1, "{} {older:?}", r.what);
        }
    }
}

/// The record changes (or the save runs past its deadline) from pass `m` on: the save ends at once,
/// except in Close, where its take is released and the finished file stays.
fn early_end(late: impl Fn() -> RecordView, past: u32, note: FileResult) {
    for i in 0..RECORDS {
        for older in OLDER {
            let c = course(i, older);
            for m in grid(&c) {
                let (mut r, mut d) = (record(i), ram());
                old_file(&mut d, older, c.bound);
                let (before, free_before) = (d.d.clone(), free_clusters(&mut d));
                let old_clusters = older.clusters(c.bound);
                let s = run_save(&mut r, &mut d, |pass, _, _, _| {
                    if pass >= m { (past + pass as u32 + 1, late()) } else { plain(pass) }
                });
                let what = std::format!("{} {older:?} from pass {m} of {}", r.what, c.passes);
                assert_eq!(
                    s.passes,
                    if m == c.passes - 1 { c.passes } else { m + 1 },
                    "{what}: ends in that pass"
                );
                if m == c.passes - 1 {
                    assert_saved(&r, &mut d, &s.outcome, &c.want, free_before, old_clusters);
                    assert_eq!(r.bus.writes_to(CMD_RELEASE), 1, "{what}: one release");
                } else if m <= c.first_lend {
                    assert_untouched(&r, &d, &s.outcome, note, &before);
                } else {
                    assert_removed(&r, &mut d, &s.outcome, note, free_before, old_clusters);
                }
            }
        }
    }
}

#[test]
fn a_changed_record_ends_the_save_with_no_file_in_every_step_but_close() {
    early_end(|| RecordView { gen: 1, ..HELD }, 0, FileResult::NoData);
}

#[test]
fn a_save_past_its_deadline_ends_busy_with_no_file_in_every_step_but_close() {
    early_end(|| HELD, crate::SAVE_DEADLINE_MS, FileResult::Busy);
}

/// A RUN press (the record is not held, a new generation) in Close leaves the finished file.
#[test]
fn a_run_press_in_close_leaves_the_finished_file() {
    for i in 0..RECORDS {
        let c = course(i, Older::Shorter);
        let (mut r, mut d) = (record(i), ram());
        old_file(&mut d, Older::Shorter, c.bound);
        let free_before = free_clusters(&mut d);
        let running = RecordView { stopped: false, gen: 1, ..HELD };
        let s = run_save(&mut r, &mut d, |pass, _, _, _| {
            (pass as u32 + 1, if pass + 1 == c.passes { running } else { HELD })
        });
        assert_saved(
            &r,
            &mut d,
            &s.outcome,
            &c.want,
            free_before,
            Older::Shorter.clusters(c.bound),
        );
        assert_eq!(r.bus.writes_to(CMD_RELEASE), 1, "{}", r.what);
    }
}

/// MSC transfers refuse every lend from the `n`-th on, for `LEND_DEADLINE_MS`: the save ends Busy
/// and its partly written file is removed once the drive lends again.
#[test]
fn a_lend_refused_for_its_deadline_ends_busy_with_no_file_in_every_step() {
    for i in 0..RECORDS {
        for older in [Older::None, Older::Shorter, Older::SameClusters] {
            let c = course(i, older);
            let mut tries = vec![0, 1, 2, c.lends / 2, c.lends - 2, c.lends - 1];
            tries.dedup();
            for n in tries {
                let (mut r, mut d) = (record(i), ram());
                old_file(&mut d, older, c.bound);
                let (before, free_before) = (d.d.clone(), free_clusters(&mut d));
                d.grants = Some(n);
                let s = run_save(&mut r, &mut d, |pass, io, d, _| {
                    if io.percent().is_none() {
                        d.grants = None; // the removal of the partial file is one lend of its own
                    }
                    (pass as u32 * 100 + 1, HELD)
                });
                let what =
                    std::format!("{} {older:?} refused from lend {n} of {}", r.what, c.lends);
                if n == 0 {
                    assert_untouched(&r, &d, &s.outcome, FileResult::Busy, &before);
                } else {
                    assert_removed(
                        &r,
                        &mut d,
                        &s.outcome,
                        FileResult::Busy,
                        free_before,
                        older.clusters(c.bound),
                    );
                }
                assert!(file(&mut d, NAME).is_none() == (n != 0 || older == Older::None), "{what}");
            }
        }
    }
}

/// A sector write fails inside the cut (its directory write, its FAT write): the save ends Error
/// with no file.
#[test]
fn a_write_error_in_the_cut_ends_the_save_with_no_file() {
    for i in 0..RECORDS {
        let c = course(i, Older::None);
        assert!(
            c.last_pass_writes >= 2,
            "{}: the cut writes the directory and the FAT",
            record(i).what
        );
        for k in 0..c.last_pass_writes {
            let (mut r, mut d) = (record(i), ram());
            let free_before = free_clusters(&mut d);
            let s = run_save(&mut r, &mut d, |pass, _, d, _| {
                if pass + 1 == c.passes {
                    d.fail_after = Some(k);
                }
                plain(pass)
            });
            assert_removed(&r, &mut d, &s.outcome, FileResult::WriteError, free_before, 0);
        }
    }
}

/// Fewer free clusters than the bound (and more than the file needs): the save ends Full and the
/// image is unchanged.
#[test]
fn a_drive_too_full_for_the_bound_ends_full_with_the_image_unchanged() {
    for i in 0..RECORDS {
        for older in [Older::None, Older::Shorter] {
            let c = course(i, older);
            let (mut r, mut d) = (record(i), ram());
            old_file(&mut d, older, c.bound);
            let (file_clusters, bound_clusters) =
                (c.want.len().div_ceil(SECTOR as usize) as u32, c.bound.div_ceil(SECTOR));
            assert!(
                file_clusters < bound_clusters,
                "{}: the bound is more clusters than the file",
                r.what
            );
            let left = bound_clusters - 1;
            let v = Volume::mount(&mut d).unwrap();
            let fill = (free_clusters(&mut d) - left) * SECTOR;
            v.create_len(&mut d, &mut [0u8; fat::SECTOR], "", "FILL.BIN", fill).unwrap();
            assert_eq!(free_clusters(&mut d), left);
            let before = d.d.clone();
            let s = run_save(&mut r, &mut d, |pass, _, _, _| plain(pass));
            assert_untouched(&r, &d, &s.outcome, FileResult::Full, &before);
        }
    }
}

/// The percent shown never falls, never passes 100, starts at 0 and is 100 in the last pass.
#[test]
fn the_percent_of_a_whole_record_save_never_falls_and_ends_at_100() {
    for i in 0..RECORDS {
        let (mut r, mut d) = (record(i), ram());
        let mut shown = vec![];
        run_save(&mut r, &mut d, |pass, io, _, _| {
            shown.push(io.percent());
            plain(pass)
        });
        let shown: Vec<u8> =
            shown.into_iter().map(|p| p.expect("a save in flight shows a percent")).collect();
        assert_eq!(shown[0], 0, "{}", r.what);
        assert!(shown.windows(2).all(|w| w[0] <= w[1]), "{}: never falls", r.what);
        assert!(shown.iter().all(|&p| p <= 100), "{}: never passes 100", r.what);
        assert_eq!(*shown.last().unwrap(), 100, "{}: the last pass starts at 100", r.what);
    }
}
