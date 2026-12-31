//! The recorded step log of `TakeRunner::start` and `TakeRunner::poll`: every kind of run on the
//! read-out model gives the same steps, bus accesses, decode pops and results as the log below.

use super::*;
use core::cell::Cell;
use core::fmt::Write;
use scope_core::timebase::Tb;
use std::string::String;

// Its recording has RAW FFT runs, which only the debug commands ask for.
#[cfg(feature = "debug-cmds")]
#[path = "start_log_tests.rs"]
mod start_log;

#[path = "fft_level_tests.rs"]
mod fft_level;

#[path = "pop_log_tests.rs"]
mod pop_log;

std::thread_local! {
    static CLOCK: Cell<u32> = const { Cell::new(0) };
}

/// A cycle counter that advances by one per read, so the log also holds how often it is read.
fn counting_clock() -> u32 {
    CLOCK.with(|c| {
        c.set(c.get() + 1);
        c.get()
    })
}

/// FNV-1a over the debug text of what is written to it.
struct Digest(u32);

impl Write for Digest {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            self.0 = (self.0 ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        Ok(())
    }
}

fn digest(value: &impl core::fmt::Debug) -> u32 {
    let mut d = Digest(0x811c_9dc5);
    write!(d, "{}", recorded_words(std::format!("{value:?}"))).unwrap();
    d.0
}

/// `text` in the words the recorded digests were taken over: the FFT view's unit as the two flags
/// `linear` and `dbv`, a compute step as its number, the held split as `RecSplit(n)` with
/// `i32::MIN` for none, three types of the level measurement and the run's measure copy `RunMeas`
/// under their names of then, the copy with the flag `math`, never set in it, the timing result
/// without its `no_period` field while that is None, the Math result `MathMeas` as its `run` while
/// it has no power values, the trigger without its `other` level while that is Any, and the Setup
/// without its probe ratio while that is one.
fn recorded_words(mut text: std::string::String) -> std::string::String {
    for (unit, linear, dbv) in [("Db", false, false), ("Linear", true, false), ("DbV", false, true)]
    {
        let flag = std::format!(", unit: {unit}, ");
        while let Some(at) = text.find(&flag) {
            let end = at + text[at..].find(" }").expect("the end of the view");
            text.insert_str(end, &std::format!(", dbv: {dbv}"));
            text.replace_range(at..at + flag.len(), &std::format!(", linear: {linear}, "));
        }
    }
    for (name, recorded) in [
        ("SignalLevels", "LevelResult"),
        ("LevelHistogram", "Levels"),
        ("Thresholds", "Levels2"),
        ("RunMeas", "MeasShadow"),
    ] {
        text = text.replace(name, recorded);
    }
    let mut done = 0;
    while let Some(at) = text[done..].find("run_mean: ") {
        done += at + text[done + at..].find(" }").expect("the end of the measure copy");
        text.insert_str(done, ", math: false");
    }
    // the recorded text has no `no_period` field of the timing result; a set one (a PEAK pair read
    // that missed cycles) stays in the text and so in the digest
    text = text.replace(", no_period: None", "");
    text = text.replace(", trig_other_probe: ProbeRatio(0)", "");
    // nor the rail behind a Math result; a set one stays in the digest
    text = text.replace(", at_rail: false", "");
    while let Some(at) = text.find(", variances: [") {
        let end = at + text[at..].find(']').expect("the end of the variances") + 1;
        text.replace_range(at..end, "");
    }
    // it has no power values beside the Math result either; set ones stay in the digest
    while let Some(at) = text.find("MathMeas { run: ") {
        let tail = at + text[at..].find(", power: ").expect("the power values");
        let none = ", power: None }";
        let end = if text[tail..].starts_with(none) { tail + none.len() } else { tail };
        text.replace_range(tail..end, "");
        text.replace_range(at..at + "MathMeas { run: ".len(), "");
    }
    // nor the wanted level of the other channel; a set one stays in the digest
    text = text.replace(", other: Any", "");
    // nor the rail of a record at its highest; an earlier one stays in the digest
    text = text.replace(", rail: Rail(115)", "");
    // nor the rest level of a record without one; a set one stays in the digest
    text = text.replace(", rest: None", "");
    // the split of a record is `RecordView::split`; the recorded Setup text carries "none held"
    text = text.replace("seg_lp: ", &std::format!("rec_split: RecSplit({}), seg_lp: ", i32::MIN));
    for step in scope_core::take::ComputeStep::ALL {
        text = text.replace(
            &std::format!("Loaded {{ step: {step:?} }}"),
            &std::format!("Loaded {{ step: {} }}", step as u8),
        );
    }
    text
}

/// A run of the log: the take-run, its bus and the text so far.
struct Log {
    sh: TakeRunner<'static>,
    text: String,
}

/// What one run is started with.
#[derive(Clone, Copy)]
struct Case<'a> {
    s: &'a Setup,
    rec: RecordView,
    reads: RunReads,
}

impl<'a> Case<'a> {
    fn of(s: &'a Setup, reads: RunReads) -> Self {
        Case { s, rec: REC, reads }
    }
}

impl Log {
    fn new() -> Self {
        CLOCK.with(|c| c.set(0));
        Log {
            sh: TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), counting_clock),
            text: String::new(),
        }
    }

    /// One run on `m`; `change` = the setup and record view the polls see from poll `n` on.
    /// The text: the outcome, each step tag with its number of polls (`!` = did not advance, `c` =
    /// a compute step), then the digests of the bus accesses, the decode pops and the results.
    fn run(&mut self, m: &mut Model, case: Case, change: Option<(usize, Setup, RecordView)>) {
        let Log { sh, text } = self;
        m.clear_log();
        let published = std::format!("{:?}", sh.res.latest_meas);
        let record = RunRecord { setup: Some(case.s), view: case.rec };
        let carries = sh.start(&mut *m, record, case.reads, 100, Holder::TakeLoop);
        write!(text, "{carries:?}:").unwrap();
        let mut spy = DecodeSpy::default();
        let (mut last, mut times, mut polls) = ((0, ' '), 0, 0);
        let mut run_means = None;
        while sh.active() {
            let (s, rec) = match change {
                Some((n, s, rec)) if polls >= n => (s, rec),
                _ => (*case.s, case.rec),
            };
            let tag = sh.step_tag() as u8;
            let step = if sh.compute_pending() && sh.pop_waits_for_compute() {
                assert!(!sh.poll(m, Some(&s), 100, rec, &mut spy), "a waiting FFT pop advanced");
                sh.compute_step(Some(&s));
                (tag, 'c')
            } else {
                let advanced = sh.poll(m, Some(&s), 100, rec, &mut spy);
                (tag, if advanced { ' ' } else { '!' })
            };
            run_means = sh.run.as_ref().map_or(run_means, |r| r.run_means);
            if step != last {
                push_steps(text, last, times);
                (last, times) = (step, 0);
            }
            (times, polls) = (times + 1, polls + 1);
            assert!(polls < 100_000, "run does not end");
        }
        push_steps(text, last, times);
        match sh.outcome {
            Outcome::Spans { gen, .. } => write!(text, " spans {gen}").unwrap(),
            o => {
                let now = std::format!("{:?}", sh.res.latest_meas);
                assert_eq!(now, published, "{o:?} publishes measure results");
                write!(text, " {o:?}").unwrap();
            }
        }
        let decode = (&spy.begun, spy.ends, &spy.ones, &spy.pairs);
        write!(text, "\n  pops {} bursts {}", m.pops, m.bursts).unwrap();
        write!(text, " bus {:08x} decode {:08x}", digest(&m.log()), digest(&decode)).unwrap();
        self.results(run_means);
    }

    /// The digests of the drawn lanes, the measure results and the FFT. A run that did not finish
    /// has no measure results: the running means it took stand for them.
    fn results(&mut self, run_means: Option<[i8; 2]>) {
        let Log { sh, text } = self;
        let lanes = digest(&(sh.spans(), sh.shown_lane2()));
        // the log digests each slot's ms, u32::MAX = none
        let renewed = sh.res.meas_renewed.map(|t| t.age(0).map_or(u32::MAX, u32::wrapping_neg));
        let [ch1, ch2, math] = [Lane::Ch1, Lane::Ch2, Lane::Math].map(|l| match sh.outcome {
            Outcome::Spans { .. } => sh.meas(l.slot()),
            _ => RunMeas::new(None, run_means.and_then(|m| m.get(l.slot()).copied())),
        });
        let meas = if sh.res.measures_math() {
            digest(&(ch1, ch2, math, renewed))
        } else {
            digest(&(ch1, ch2, &renewed[..2]))
        };
        let clocks = digest(&(sh.meas_split_cycles(), sh.ready_cycles()));
        let fft = digest(&sh.fft().map(|f| f.spectrum()));
        let arena = digest(&sh.arena.as_flattened());
        write!(text, "\n  lanes {lanes:08x} meas {meas:08x} clocks {clocks:08x}").unwrap();
        writeln!(text, " fft {fft:08x} arena {arena:08x}").unwrap();
    }
}

fn push_steps(text: &mut String, (tag, how): (u8, char), times: usize) {
    if times > 0 {
        if text.len() - text.rfind('\n').map_or(0, |at| at + 1) > 88 {
            text.push_str("\n ");
        }
        write!(text, " {tag}").unwrap();
        if how != ' ' {
            text.push(how);
        }
        write!(text, "x{times}").unwrap();
    }
}

const HANN: fft::Window = fft::Window::Hann;

fn fft_of(size: FftSize, source: scope_core::take::FftSource, raw: bool) -> RunReads {
    RunReads {
        fft: Some(fft::FftRequest { take: FftTake { size, source }, window: HANN, raw }),
        ..Default::default()
    }
}

fn decode_of(lane: Lane) -> RunReads {
    let len = 2 * u32::from(scope_core::take::TIMING_CHUNK_POPS) + 50;
    let decode = Some(scope_core::take::DecodeTake { first: 300, len, lane, live: false });
    RunReads { decode, ..Default::default() }
}

/// One run of `case` on a fresh take-run with the Math option `op`.
fn once(case: Case, op: u8) -> String {
    let mut log = Log::new();
    log.sh.set_math(OpChoice::of(op), [1, 1], op != 0);
    log.sh.set_tone(Some(100_000_000_000));
    log.run(&mut model(case.s), case, None);
    log.text
}

/// `runs` loop runs of one record generation on codes that differ (a running acquisition), each
/// started while the FFT of the one before may be pending.
fn loop_runs(s: &Setup, reads: RunReads, runs: usize) -> String {
    let mut log = Log::new();
    for k in 0..runs {
        let mut m = model(s);
        overlap_record(&mut m, k);
        let rec = RecordView {
            stopped: true,
            shot_hold: false,
            gen: LOOP_GEN,
            gain: [1024; 2],
            rail: scope_core::meas_stream::Rail::HIGHEST,
            hyst: scope_core::acq::Hyst::full(0, true),
            split: 0,
            view: None,
            view_steps: 0,
            other_setup: false,
        };
        log.run(&mut m, Case { s, rec, reads }, None);
    }
    log.text
}

/// Two runs of a running acquisition at the fastest timebase with equivalent-time sampling on.
fn ets_runs(s: &Setup) -> String {
    let s = Setup { tb: Tb::Ns5, ..*s };
    let mut log = Log::new();
    log.sh.set_ets(true);
    for gen in [1, 2] {
        let rec = RecordView {
            stopped: false,
            shot_hold: false,
            gen,
            gain: [1024; 2],
            rail: scope_core::meas_stream::Rail::HIGHEST,
            hyst: scope_core::acq::Hyst::full(0, true),
            split: 0,
            view: None,
            view_steps: 0,
            other_setup: false,
        };
        log.run(&mut model(&s), Case { s: &s, rec, reads: RunReads::default() }, None);
        assert_ne!(log.sh.ets_state(), scope_core::hold::EtsState::Off);
    }
    log.text
}

/// A stopped record of one channel in the interleaved SINGLE layout.
fn single_run() -> String {
    let mut s = Setup { depth: Depth::S8K, ..Setup::default() };
    s.ch[1].on = false;
    s.tb = Tb::ALL
        .into_iter()
        .find(|&tb| Setup { tb, ..s }.acq().derive().regs.single())
        .expect("a timebase with the interleaved layout");
    let acq = s.acq();
    let (n, ch) = (acq.depth.samples() as usize, record(0));
    let (layout, trigger) =
        (acq.derive().regs.ring_log2(), Some((acq.derive().trig_sample as usize / 2, 1)));
    let record =
        fpga_model::Record::new(fpga_model::Fmt::Single, layout, START, [&ch[..n], &[]], trigger);
    let ended = regs::status::STOPPED | regs::status::DONE_ANY;
    let mut m = fpga_model::RegFile::with(fpga_model::Take::held(vec![record], ended));
    let mut log = Log::new();
    log.run(
        &mut m,
        Case::of(&s, fft_of(FftSize::K8, scope_core::take::FftSource::Ch1, false)),
        None,
    );
    log.run(&mut m, Case::of(&s, decode_of(Lane::Ch1)), None);
    log.text
}

/// Runs that a failed burst ends: burst `n + 1` fails.
fn failed_runs(s: &Setup) -> String {
    let (ch1, math) = (scope_core::take::FftSource::Ch1, scope_core::take::FftSource::Math);
    let mut text = String::new();
    for (n, op, reads) in [
        (0, 0, RunReads::default()),
        (0, 1, RunReads::default()),
        (2, 0, fft_of(FftSize::K8, ch1, false)),
        (40, 1, fft_of(FftSize::K8, ch1, false)),
        (23, 1, fft_of(FftSize::K8, math, false)),
        (1, 0, decode_of(Lane::Ch2)),
        (1, 0, decode_of(Lane::DecodePairs)),
    ] {
        let mut log = Log::new();
        log.sh.set_math(OpChoice::of(op), [1, 1], false);
        let mut m = model(s);
        m.fail_after = Some(n);
        log.run(&mut m, Case::of(s, reads), None);
        text += &log.text;
    }
    text
}

/// Runs whose record or acquisition changes before poll 5.
fn changed_runs(s: &Setup) -> String {
    let mut text = String::new();
    let other = Setup { trig_source: s.trig_source.other(), ..*s };
    for (s2, rec) in [(*s, RecordView { gen: REC.gen + 1, ..REC }), (other, REC)] {
        let mut log = Log::new();
        log.run(&mut model(s), Case::of(s, decode_of(Lane::Ch1)), Some((5, s2, rec)));
        text += &log.text;
    }
    text
}

/// Every kind of run, one entry per run.
fn all_runs() -> String {
    let (ch1, ch2, math) = (
        scope_core::take::FftSource::Ch1,
        scope_core::take::FftSource::Ch2,
        scope_core::take::FftSource::Math,
    );
    let (k8, k16) = (FftSize::K8, FftSize::K16);
    let s = Setup { trig_source: scope_core::channel::ChannelId::Ch2, ..setup() };
    let deep = Setup { depth: Depth::S16K, ..s };
    let mut one = s;
    one.ch[0].on = false;
    let mut text = String::new();
    text += &once(Case::of(&s, RunReads::default()), 0);
    text += &once(Case::of(&one, RunReads::default()), 0);
    text += &once(Case::of(&s, fft_of(k8, ch1, false)), 0);
    #[cfg(feature = "debug-cmds")]
    {
        text += &once(Case::of(&s, fft_of(k8, ch2, true)), 0);
    }
    #[cfg(not(feature = "debug-cmds"))]
    {
        text += RECORDED_RAW_RUN;
    }
    text += &once(Case::of(&deep, fft_of(k16, ch2, false)), 0);
    text += &once(Case::of(&s, RunReads::default()), 1);
    text += &once(Case::of(&s, fft_of(k8, math, false)), 3);
    text += &once(Case::of(&s, decode_of(Lane::Ch2)), 0);
    text += &once(Case::of(&s, decode_of(Lane::DecodePairs)), 1);
    text += &loop_runs(&s, RunReads { defer: true, ..fft_of(k8, ch1, false) }, 4);
    text += &loop_runs(&deep, RunReads { defer: true, ..fft_of(k16, ch1, false) }, 4);
    text += &loop_runs(&s, RunReads { may_keep: true, ..fft_of(k8, ch1, false) }, 4);
    text += &ets_runs(&s);
    if crate::tests::is_hds2202() {
        text += RECORDED_SINGLE_RUNS;
    } else {
        text += &single_run();
    }
    text += &failed_runs(&s);
    text += &changed_runs(&s);
    text
}

/// What the runs gave when they were recorded. A change of what a run reads, draws or measures
/// changes its entry: then take over the printed text, after a look at which digest moved.
const RECORDED: &str = "\
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 7
  pops 8792 bursts 64 bus f159ed33 decode 33925304
  lanes 46df14cb meas 025b711d clocks bdb81f24 fft 304ff7fb arena 8993ccb6
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x4 5x1 9x16 7!x1 spans 7
  pops 8792 bursts 64 bus f159ed33 decode 33925304
  lanes c29806eb meas 5fbb1a16 clocks a167a69f fft 304ff7fb arena 4a7fb80e
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x4 5x1 9x16 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 7!x1 spans 7
  pops 8792 bursts 64 bus f159ed33 decode 33925304
  lanes 46df14cb meas c219496d clocks e14306b3 fft 4be1f580 arena 9671a3cf
Ok(true): 2x1 3x1 4x1 2x1 3x1 8x4 2x1 3x1 9x16 2x1 3x1 4x4 10x1 11x1 12x1 13x1 14x1 15x1 16x1
  17x1 5x1 7!x1 spans 7
  pops 25176 bursts 192 bus 67f19ebf decode 33925304
  lanes 46df14cb meas c219496d clocks 7cc86127 fft 304ff7fb arena f0c19f17
Ok(true): 2x1 3x1 4x1 2x1 3x1 8x8 2x1 3x1 9x32 2x1 3x1 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1
  17x1 2x1 3x1 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 5x1 7!x1 spans 7
  pops 66136 bursts 512 bus b14ee851 decode 33925304
  lanes 1b6b9d23 meas 0e8f130d clocks e4850765 fft 1a3728d2 arena e5a5a39b
Ok(false): 2x1 3x1 4x2 2x1 3x1 8x4 9x16 2x1 3x1 8x8 5x1 9x32 7!x1 spans 7
  pops 16984 bursts 151 bus fa7bc995 decode 33925304
  lanes 3660390b meas c158fec8 clocks e0e23c23 fft 304ff7fb arena 8993ccb6
Ok(true): 2x1 3x1 4x2 2x1 3x1 8x4 2x1 3x1 9x16 2x1 3x1 4x4 10x1 11x1 12x1 13x1 14x1 15x1 16x1
  17x1 5x1 7!x1 spans 7
  pops 25176 bursts 215 bus 67f19ebf decode 33925304
  lanes 3ea007ac meas f79e20ef clocks 7cc86127 fft 996eb1e6 arena 7dba9e46
Ok(false): 2x1 3x1 4x1 2x1 3x1 20x3 2x1 3x1 8x8 5x1 9x32 7!x1 spans 7
  pops 9866 bursts 73 bus 5267e0c8 decode e3efabbd
  lanes 46df14cb meas 025b711d clocks b0c030e0 fft 304ff7fb arena 8993ccb6
Ok(false): 2x1 3x1 4x2 2x1 3x1 20x3 2x1 3x1 8x4 9x16 2x1 3x1 8x8 5x1 9x32 7!x1 spans 7
  pops 18058 bursts 160 bus 0791cb2a decode bb972e47
  lanes 3660390b meas c158fec8 clocks 2b8bcb8f fft 304ff7fb arena 8993ccb6
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x4 5x1 9x16 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 7!x1 spans 5
  pops 8792 bursts 64 bus f159ed33 decode 33925304
  lanes 46df14cb meas 1711de4a clocks e14306b3 fft 4be1f580 arena 9671a3cf
Ok(true): 2x1 3x1 4x1 2x1 3x1 8x4 2x1 3x1 9x16 2x1 3x1 4x4 5x1 7!x1 spans 5
  pops 25176 bursts 192 bus b8f18bc3 decode 33925304
  lanes e011549f meas 29028605 clocks c1b7c767 fft 4be1f580 arena 3983e467
Ok(true): 2x1 3x1 4x1 2x1 3x1 4cx8 4x4 5x1 7!x1 spans 5
  pops 8792 bursts 64 bus 76b2f2fc decode 33925304
  lanes 39f2ee64 meas 29028605 clocks 3a36d007 fft cfa2b087 arena 4643dc01
Ok(true): 2x1 3x1 4x1 2x1 3x1 4cx8 4x4 5x1 7!x1 spans 5
  pops 8792 bursts 64 bus 88f4e7a8 decode 33925304
  lanes d9c1c057 meas 29028605 clocks 6a068ad7 fft cc14af9b arena 97fe8e3a
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 2x1 3x1 9x32 2x1
  3x1 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 5x1 7!x1 spans 5
  pops 49752 bursts 384 bus 5cfbcd1b decode 33925304
  lanes 46df14cb meas 84019faa clocks 0aaef03d fft c5022140 arena b1ce579c
Ok(true): 2x1 3x1 4x1 2x1 3x1 8x8 2x1 3x1 9x32 2x1 3x1 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1
  17x1 2x1 3x1 4x8 5x1 7!x1 spans 5
  pops 66136 bursts 512 bus cf42e955 decode 33925304
  lanes e011549f meas 136d92de clocks 35cdfc77 fft c5022140 arena 0903c378
Ok(true): 2x1 3x1 4x1 2x1 3x1 4cx8 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 2x1 3x1 4x8
  5x1 7!x1 spans 5
  pops 33368 bursts 256 bus e92c426a decode 33925304
  lanes 39f2ee64 meas 136d92de clocks f33f3a4b fft 29ad5c02 arena a2036204
Ok(true): 2x1 3x1 4x1 2x1 3x1 4cx8 4x8 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 2x1 3x1 4x8
  5x1 7!x1 spans 5
  pops 33368 bursts 256 bus 6b312425 decode 33925304
  lanes d9c1c057 meas 136d92de clocks baa32463 fft f39b122d arena 317a9ec9
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x4 5x1 9x16 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 7!x1 spans 5
  pops 8792 bursts 64 bus f159ed33 decode 33925304
  lanes 46df14cb meas 1711de4a clocks e14306b3 fft 4be1f580 arena 9671a3cf
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 5
  pops 8792 bursts 64 bus d6835d37 decode 33925304
  lanes e011549f meas dbe5dc73 clocks 9694a56c fft 4be1f580 arena 3b92bb65
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 5
  pops 8792 bursts 64 bus 76b2f2fc decode 33925304
  lanes 39f2ee64 meas 508181c4 clocks 2008880b fft 4be1f580 arena 0b21c577
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 5
  pops 8792 bursts 64 bus 88f4e7a8 decode 33925304
  lanes d9c1c057 meas df3a9c52 clocks e62608e6 fft 4be1f580 arena f7329761
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 1
  pops 8215 bursts 64 bus e1182f9e decode 33925304
  lanes 1b5e5a28 meas 29028605 clocks bdb81f24 fft 304ff7fb arena 8993ccb6
Ok(false): 2x1 3x1 4x1 2x1 3x1 8x8 5x1 9x32 7!x1 spans 2
  pops 8215 bursts 64 bus e1182f9e decode 33925304
  lanes 1b5e5a28 meas 29028605 clocks 46a48e0b fft 304ff7fb arena 8993ccb6
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x4 5x1 9x16 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 7!x1 spans 7
  pops 4111 bursts 32 bus fb4354a7 decode 33925304
  lanes f28f6cfb meas 06c5074d clocks e14306b3 fft 4b21e997 arena 30a9c623
Ok(false): 2x1 3x1 4x1 2x1 3x1 20x3 2x1 3x1 8x4 5x1 9x16 7!x1 spans 7
  pops 8759 bursts 69 bus 2f000e64 decode a656f000
  lanes f28f6cfb meas 06c5074d clocks 972c0317 fft 304ff7fb arena 52fbff36
Ok(false): 2x1 3x1 4x1 2x1 3x1 8!x1 5x1 7!x1 Failed(\"measure DMA pop error\")
  pops 600 bursts 1 bus dabf7f50 decode 33925304
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
Ok(false): 2x1 3x1 4!x1 5x1 7!x1 Failed(\"display DMA pop error\")
  pops 0 bursts 1 bus 4d0997c8 decode 33925304
  lanes 91db688e meas 7c4a185a clocks 556372b0 fft 304ff7fb arena 04324fa1
Ok(true): 2x1 3x1 4x1 2x1 3x1 4!x1 5x1 7!x1 Failed(\"FFT DMA pop error\")
  pops 856 bursts 3 bus a90a285e decode 33925304
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena a53ad360
Ok(true): 2x1 3x1 4x2 2x1 3x1 4x1 4!x1 5x1 7!x1 Failed(\"FFT DMA pop error\")
  pops 2776 bursts 41 bus ff7caf83 decode 33925304
  lanes 3660390b meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 3fffe592
Ok(true): 2x1 3x1 4x2 2x1 3x1 8!x1 5x1 7!x1 Failed(\"measure DMA pop error\")
  pops 600 bursts 24 bus dabf7f50 decode 33925304
  lanes 3660390b meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
Ok(false): 2x1 3x1 4x1 2x1 3x1 20!x1 5x1 7!x1 Failed(\"decode DMA pop error\")
  pops 728 bursts 2 bus c82bca1b decode 851e1ecb
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
Ok(false): 2x1 3x1 4x1 2x1 3x1 20!x1 5x1 7!x1 Failed(\"decode DMA pop error\")
  pops 728 bursts 2 bus c82bca1b decode 851e1ecb
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
Ok(false): 2x1 3x1 4x1 2x1 3x1 20x1 7!x1 Failed(\"record changed\")
  pops 600 bursts 0 bus b9a9849f decode 33925304
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
Ok(false): 2x1 3x1 4x1 2x1 3x1 20x1 7!x1 Failed(\"acquisition changed\")
  pops 600 bursts 0 bus b9a9849f decode 33925304
  lanes 46df14cb meas 7c4a185a clocks e14306b3 fft 304ff7fb arena 04324fa1
";

/// The entry of the RAW FFT run in `RECORDED`: a build without the debug commands has no such run,
/// `all_runs` puts the text in its place.
#[cfg(not(feature = "debug-cmds"))]
const RECORDED_RAW_RUN: &str = "\
Ok(true): 2x1 3x1 4x1 2x1 3x1 8x4 2x1 3x1 9x16 2x1 3x1 4x4 10x1 11x1 12x1 13x1 14x1 15x1 16x1
  17x1 5x1 7!x1 spans 7
  pops 25176 bursts 192 bus 67f19ebf decode 33925304
  lanes 46df14cb meas c219496d clocks 7cc86127 fft 304ff7fb arena f0c19f17
";

/// The entries of `single_run` in `RECORDED`: the HDS2202 has no SINGLE record, `all_runs` puts the
/// text in their place.
const RECORDED_SINGLE_RUNS: &str = "\
Ok(true): 2x1 3x1 4x1 2x1 3x1 4x4 5x1 9x16 10x1 11x1 12x1 13x1 14x1 15x1 16x1 17x1 7!x1 spans 7
  pops 4111 bursts 32 bus fb4354a7 decode 33925304
  lanes f28f6cfb meas 06c5074d clocks e14306b3 fft 4b21e997 arena 30a9c623
Ok(false): 2x1 3x1 4x1 2x1 3x1 20x3 2x1 3x1 8x4 5x1 9x16 7!x1 spans 7
  pops 8759 bursts 69 bus 2f000e64 decode a656f000
  lanes f28f6cfb meas 06c5074d clocks 972c0317 fft 304ff7fb arena 52fbff36
";

#[test]
fn runs_repeat_the_recorded_steps_and_results() {
    let text = all_runs();
    for (k, (now, recorded)) in text.lines().zip(RECORDED.lines()).enumerate() {
        assert_eq!(now, recorded, "line {k} of\n{text}");
    }
    assert_eq!(text.lines().count(), RECORDED.lines().count(), "\n{text}");
}

/// A run that cannot be made is refused with its reason, and nothing runs.
#[test]
fn a_run_without_its_record_is_refused() {
    let s = setup();
    let mut one = s;
    one.ch[1].on = false;
    let k16 = fft_of(FftSize::K16, scope_core::take::FftSource::Ch1, false);
    let ch2 = fft_of(FftSize::K8, scope_core::take::FftSource::Ch2, false);
    for (setup, reads, why) in [
        (None, RunReads::default(), "no acquisition"),
        (Some(&s), k16, "record shorter than the FFT"),
        (Some(&one), ch2, "FFT source channel off"),
    ] {
        let mut log = Log::new();
        let mut m = model(&s);
        m.clear_log();
        let started =
            log.sh.start(&mut m, RunRecord { setup, view: REC }, reads, 0, Holder::TakeRun);
        assert_eq!(started, Err(why));
        assert!(!log.sh.active() && log.sh.outcome == Outcome::Idle && m.log().is_empty());
        assert!(log.sh.readout.claim(Holder::TakeRun).is_some(), "the claim is free again");
    }
}
