//! The recorded starts: `TakeRunner::start` from every state an earlier run leaves gives the same
//! bus accesses, the same run and the same kept results as the log below.

use super::*;

impl Log {
    /// One start on a fresh model bus. The text: the result, the bus accesses in their order, what
    /// is kept of the FFT, and the digests of the made run and of the results.
    fn start(&mut self, record: RunRecord, reads: RunReads, ms: u32) {
        let Log { sh, text } = self;
        let mut m = model(&setup());
        m.clear_log();
        let started = sh.start(&mut m, record, reads, ms, Holder::TakeLoop);
        write!(text, "{started:?} bus").unwrap();
        for (op, row, value) in m.log() {
            write!(text, " {op}{row:02x}={value:x}").unwrap();
        }
        assert_eq!(m.pops, 0, "a start pops nothing");
        let slot = |f: &FftState| {
            let what =
                (f.asked.take, f.asked.window, f.view, f.view_marker, f.asked.raw, f.setup, f.gen);
            let kind = if f.kept { "kept" } else { "held" };
            let kind = if f.done { kind } else { "new" };
            (kind, digest(&(what, f.run.spectrum())))
        };
        for (name, f) in [("fft", &sh.res.fft), ("next", &sh.res.fft_next)] {
            if let Some((kind, what)) = f.as_ref().map(slot) {
                write!(text, " {name} {kind} {what:08x}").unwrap();
            }
        }
        let run = sh.run.as_ref().map(|r| {
            let read = (r.part.is_some(), r.align_skip, r.disp.is_some());
            digest(&(r.plan, r.setup, r.win, r.gen, r.deferred, r.at, read))
        });
        let wait = sh.res.fft_wait.map(|w| (w.asked.take, w.asked.window, w.view));
        let flags = (sh.res.next_phase, wait, sh.res.view.restarts(), sh.res.seen_gen);
        let idle = sh.bufs.meas.iter().all(|m| matches!(m, MeasState::Idle));
        let results = (sh.spans(), sh.meas(0), sh.meas(1), sh.res.latest_meas, idle);
        write!(text, "\n  run {:08x}", digest(&(run, sh.outcome, sh.since_ms))).unwrap();
        write!(text, " flags {:08x}", digest(&flags)).unwrap();
        writeln!(text, " results {:08x}", digest(&results)).unwrap();
    }
}

fn held(setup: &Setup, gen: u32) -> RunRecord<'_> {
    let view = RecordView { stopped: true, gen, gain: [1024; 2], split: 0 };
    RunRecord { setup: Some(setup), held: true, view }
}

/// A take-run after `runs` finished runs of `reads`, the FFT view `view` set before.
fn after(s: &Setup, reads: RunReads, runs: usize, view: Option<fft::Fft>) -> Log {
    let mut log = Log::new();
    if let Some(view) = view {
        log.sh.set_fft_view(&view);
    }
    for _ in 0..runs {
        log.run(&mut model(s), Case { s, rec: held(s, LOOP_GEN).view, reads }, None);
    }
    log.text.clear();
    log
}

/// A start over a run that is at each of its steps; the repeats of an entry are counted.
fn starts_over_a_run(s: &Setup, before: usize, reads: RunReads) -> String {
    let (mut text, mut last, mut times) = (String::new(), String::new(), 0);
    let mut done = false;
    for polls in 0.. {
        let mut log = after(s, reads, before, None);
        let record = held(s, LOOP_GEN);
        let mut m = model(s);
        log.sh.start(&mut m, record, reads, 100, Holder::TakeLoop).unwrap();
        for _ in 0..polls {
            if log.sh.compute_pending() && log.sh.fft_pop_waits() {
                log.sh.compute_step(Some(s));
            } else {
                log.sh.poll(&mut m, Some(s), 100, record.view, &mut ());
            }
        }
        done |= !log.sh.active();
        log.start(record, reads, 200);
        if log.text != last || done {
            if times > 0 {
                write!(text, "{times} x {last}").unwrap();
            }
            (last, times) = (log.text, 0);
        }
        times += 1;
        if done {
            write!(text, "ended: {last}").unwrap();
            return text;
        }
    }
    unreachable!()
}

/// Starts that find a finished FFT: each may keep it, defer the next one or drop it.
fn starts_after_an_fft(s: &Setup) -> String {
    let ch1 = fft_of(FftSize::K8, scope_core::take::FftSource::Ch1, false);
    let raw = fft_of(FftSize::K8, scope_core::take::FftSource::Ch1, true);
    let ch2 = fft_of(FftSize::K8, scope_core::take::FftSource::Ch2, false);
    let mut flat = ch1;
    flat.fft = flat.fft.map(|f| fft::FftRequest { window: fft::Window::Rect, ..f });
    let other = Setup { trig_source: s.trig_source.other(), ..*s };
    let defer = RunReads { defer: true, ..ch1 };
    let keep = |r: RunReads| RunReads { may_keep: true, ..r };
    let decode = decode_of(Lane::Ch1).decode;
    let on = fft::Fft { on: true, size: fft::Size::K8, window: HANN, ..fft::Fft::DEFAULT };
    let zoomed = fft::Fft { zoom: 1, ..on };
    let mut text = String::new();
    // finished runs before it: one FFT result; one and a pending deferred one
    for (runs, first) in [(1, ch1), (1, raw), (2, defer)] {
        for (s, gen, reads) in [
            (s, LOOP_GEN, ch1),
            (s, LOOP_GEN, keep(ch1)),
            (s, LOOP_GEN, defer),
            (s, LOOP_GEN, keep(defer)),
            (s, LOOP_GEN, RunReads { decode, ..ch1 }),
            (s, LOOP_GEN, RunReads { decode, ..keep(ch1) }),
            (s, LOOP_GEN, RunReads::default()),
            (s, LOOP_GEN, keep(raw)),
            (s, LOOP_GEN, keep(ch2)),
            (s, LOOP_GEN, keep(flat)),
            (s, LOOP_GEN + 1, keep(defer)),
            (&other, LOOP_GEN, keep(defer)),
        ] {
            let mut log = after(s, first, runs, None);
            log.start(held(s, gen), reads, 5000);
            text += &log.text;
        }
        for (view, reads) in [
            (Some(on), keep(defer)),
            (Some(zoomed), keep(defer)),
            (Some(zoomed), defer),
            (None, keep(defer)),
        ] {
            let mut log = after(s, first, runs, Some(on));
            log.sh.set_fft_view(&view.unwrap_or(fft::Fft::DEFAULT));
            log.start(held(s, LOOP_GEN), reads, 200);
            text += &log.text;
        }
    }
    text
}

/// Starts of a run whose FFT is drawn in a view that fits its take, or does not.
fn starts_with_a_view(s: &Setup) -> String {
    let on = fft::Fft { on: true, size: fft::Size::K8, window: HANN, ..fft::Fft::DEFAULT };
    let reads = fft_of(FftSize::K8, on_source(on.source), false);
    let mut text = String::new();
    for view in [
        on,
        fft::Fft { on: false, ..on },
        fft::Fft { size: fft::Size::K16, ..on },
        fft::Fft { window: fft::Window::Rect, ..on },
        fft::Fft { source: fft::Source::Math, ..on },
    ] {
        let mut log = Log::new();
        log.sh.set_fft_view(&view);
        log.start(held(s, 3), reads, 200);
        text += &log.text;
    }
    text
}

fn on_source(source: fft::Source) -> scope_core::take::FftSource {
    match source {
        fft::Source::Ch2 => scope_core::take::FftSource::Ch2,
        fft::Source::Math => scope_core::take::FftSource::Math,
        _ => scope_core::take::FftSource::Ch1,
    }
}

/// Starts with a Math option: the filter reads its own window, the measure lanes change, an FFT of
/// Math needs an option.
fn starts_with_math(s: &Setup) -> String {
    let math = fft_of(FftSize::K8, scope_core::take::FftSource::Math, false);
    let mut one = *s;
    one.ch[1].on = false;
    let mut text = String::new();
    for (s, op, measure, reads) in [
        (s, 0, true, math),
        (s, 1, false, math),
        (s, 1, true, RunReads::default()),
        (s, 4, false, RunReads::default()),
        (s, 5 | 2 << 4, true, RunReads::default()),
        (&one, 4, false, RunReads::default()),
    ] {
        let mut log = Log::new();
        log.sh.set_math(OpChoice::of(op), [1, 10], measure);
        log.start(held(s, 3), reads, 200);
        text += &log.text;
    }
    text
}

/// Refused starts over a run and its results, the published measure results of a 16K FFT run at
/// several ages, the compare extents, and a roll in flight, which has no FFT.
fn other_starts(s: &Setup) -> String {
    let ch1 = fft_of(FftSize::K8, scope_core::take::FftSource::Ch1, false);
    let mut text = String::new();
    for (setup, is_held) in [(None, true), (Some(s), false)] {
        let mut log = after(s, ch1, 1, None);
        let record = RunRecord { setup, held: is_held, ..held(s, LOOP_GEN) };
        log.start(record, ch1, 200);
        text += &log.text;
    }
    let mut log = after(s, ch1, 1, None);
    let claim = log.sh.readout.claim(Holder::Screen);
    log.start(held(s, LOOP_GEN), ch1, 200);
    drop(claim);
    text += &log.text;
    let deep = Setup { depth: Depth::S16K, ..*s };
    let k16 = fft_of(FftSize::K16, scope_core::take::FftSource::Ch1, false);
    for ms in [100, 150, 1000, 100_000] {
        let mut log = after(&deep, k16, 2, None);
        log.start(held(&deep, LOOP_GEN), k16, ms);
        text += &log.text;
    }
    let mut log = after(s, RunReads::default(), 1, None);
    assert!(log.sh.compare_bufs(LOOP_GEN).arena.is_ok() && log.sh.seen(LOOP_GEN).is_some());
    log.start(held(s, LOOP_GEN), RunReads::default(), 200);
    assert!(log.sh.seen(LOOP_GEN).is_none());
    text += &log.text;
    let roll = (0..scope_core::acq::TIMEBASES as u8)
        .map(|tb| Setup { tb, ..*s })
        .find(|s| s.roll())
        .expect("a roll timebase");
    for stopped in [true, false] {
        let mut log = Log::new();
        let mut record = held(&roll, LOOP_GEN);
        record.view.stopped = stopped;
        log.start(record, RunReads { decode: decode_of(Lane::Ch1).decode, ..ch1 }, 200);
        text += &log.text;
    }
    text
}

fn all_starts() -> String {
    let s = Setup { trig_source: scope_core::channel::ChannelId::Ch2, ..setup() };
    let ch1 = fft_of(FftSize::K8, scope_core::take::FftSource::Ch1, false);
    let mut text = starts_over_a_run(&s, 0, RunReads::default());
    text += &starts_over_a_run(&s, 0, ch1);
    text += &starts_over_a_run(&s, 2, RunReads { defer: true, ..ch1 });
    text += &starts_after_an_fft(&s);
    text += &starts_with_a_view(&s);
    text += &starts_with_math(&s);
    text + &other_starts(&s)
}

/// What the starts gave when they were recorded. A change of what a start writes, plans or keeps
/// changes its entry: then take over the printed text, after a look at which digest moved.
const RECORDED: &str = r#"1 x Ok(false) bus
  run ceef9aa9 flags 0c545979 results 1bc51648
13 x Ok(false) bus w59=1
  run ceef9aa9 flags 0c545979 results 1bc51648
33 x Ok(false) bus
  run ceef9aa9 flags 0c545979 results 1bc51648
ended: Ok(false) bus
  run 3fe58d83 flags 0c545979 results f73a280b
1 x Ok(true) bus fft new 3bd21983
  run 909853a4 flags 0c545979 results 1bc51648
9 x Ok(true) bus w59=1 fft new 3bd21983
  run 909853a4 flags 0c545979 results 1bc51648
25 x Ok(true) bus fft new 3bd21983
  run 909853a4 flags 0c545979 results 1bc51648
ended: Ok(true) bus fft new 3bd21983
  run 2e8fd485 flags 0c545979 results fd8fac62
1 x Ok(true) bus fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 29a4da81 results 85cd4f3a
5 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 29a4da81 results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 445b0358 results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags cf6cdfab results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 07a1da52 results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 37b2221d results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags b342f074 results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags dc506fd7 results 85cd4f3a
1 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 5484df8e results 85cd4f3a
5 x Ok(true) bus w59=1 fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 0c545979 results 85cd4f3a
1 x Ok(true) bus fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 0c545979 results 85cd4f3a
ended: Ok(true) bus fft kept 4fe9e57f next new 3bd21983
  run 20bc3893 flags 29a4da81 results 85cd4f3a
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(false) bus fft kept 4fe9e57f
  run 3c3b41b9 flags 0c545979 results fd8fac62
Ok(true) bus fft kept 4fe9e57f next new 3bd21983
  run 9ac09407 flags 0c545979 results fd8fac62
Ok(false) bus fft kept 4fe9e57f
  run 3c3b41b9 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(false) bus fft kept 4fe9e57f
  run 82a2fe4d flags 0c545979 results fd8fac62
Ok(false) bus
  run 3c3b41b9 flags 0c545979 results fd8fac62
Ok(true) bus fft new a1c679be
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 43a69a1a
  run 68ed7ea2 flags 0c545979 results fd8fac62
Ok(true) bus fft new c9f606c2
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 6cd190da
  run 440d02cd flags 0c545979 results fd8fac62
Ok(false) bus fft kept 8b926890
  run 6990760f flags 0c545979 results 648e4bdb
Ok(false) bus fft kept 77a256cf
  run 8bbaa455 flags 0c545979 results 14c96312
Ok(true) bus fft new 9145f99c
  run 2e8fd485 flags e743e5ce results 14c96312
Ok(true) bus fft new 9145f99c
  run 2e8fd485 flags e743e5ce results 14c96312
Ok(true) bus fft new 3bd21983
  run 2e8fd485 flags 0c545979 results 14c96312
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run edce34c7 flags 0c545979 results fd8fac62
Ok(false) bus
  run 3c3b41b9 flags 0c545979 results fd8fac62
Ok(true) bus fft new a1c679be
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 43a69a1a
  run 68ed7ea2 flags 0c545979 results fd8fac62
Ok(true) bus fft new c9f606c2
  run edce34c7 flags 0c545979 results fd8fac62
Ok(true) bus fft new 6cd190da
  run 440d02cd flags 0c545979 results fd8fac62
Ok(true) bus fft new 859ed988
  run 2e2a9aa2 flags 0c545979 results 648e4bdb
Ok(true) bus fft new 701170b3
  run 2e8fd485 flags e743e5ce results fd8fac62
Ok(true) bus fft new 9145f99c
  run 2e8fd485 flags e743e5ce results fd8fac62
Ok(true) bus fft new 9145f99c
  run 2e8fd485 flags e743e5ce results fd8fac62
Ok(true) bus fft new 3bd21983
  run 2e8fd485 flags 0c545979 results fd8fac62
Ok(true) bus fft new 3bd21983
  run 91cf20be flags c15c08fa results 85cd4f3a
Ok(false) bus fft kept 4fe9e57f
  run c97365a7 flags c15c08fa results 85cd4f3a
Ok(true) bus fft kept 4fe9e57f next new 3bd21983
  run 65b6c437 flags 29a4da81 results 85cd4f3a
Ok(false) bus fft kept 4fe9e57f next new 3bd21983
  run ae933502 flags c15c08fa results 85cd4f3a
Ok(true) bus fft new 3bd21983
  run 91cf20be flags c15c08fa results 85cd4f3a
Ok(false) bus fft kept 4fe9e57f
  run 2731d171 flags c15c08fa results 85cd4f3a
Ok(false) bus
  run c97365a7 flags c15c08fa results 85cd4f3a
Ok(true) bus fft new a1c679be
  run 91cf20be flags c15c08fa results 85cd4f3a
Ok(true) bus fft new 43a69a1a
  run 26c25295 flags c15c08fa results 85cd4f3a
Ok(true) bus fft new c9f606c2
  run 91cf20be flags c15c08fa results 85cd4f3a
Ok(true) bus fft new 6cd190da
  run 440d02cd flags c15c08fa results 85cd4f3a
Ok(false) bus fft kept 8b926890 next new 859ed988
  run dba45b9d flags c15c08fa results 82488e0f
Ok(false) bus fft kept 77a256cf next new 701170b3
  run a0f3feba flags c15c08fa results 160cf26a
Ok(true) bus fft new 9145f99c
  run aa98a183 flags a775d827 results 160cf26a
Ok(true) bus fft new 9145f99c
  run aa98a183 flags a775d827 results 160cf26a
Ok(true) bus fft new 3bd21983
  run aa98a183 flags c15c08fa results 160cf26a
Ok(true) bus fft new cb5ee1f5
  run 378ba5b2 flags e743e5ce results 1bc51648
Ok(true) bus fft new 598d1bc5
  run 378ba5b2 flags 0c545979 results 1bc51648
Ok(true) bus fft new 598d1bc5
  run 378ba5b2 flags e743e5ce results 1bc51648
Ok(true) bus fft new 598d1bc5
  run 378ba5b2 flags e743e5ce results 1bc51648
Ok(true) bus fft new 598d1bc5
  run 378ba5b2 flags e743e5ce results 1bc51648
Ok(false) bus
  run ac791f4a flags 0c545979 results 1bc51648
Ok(true) bus fft new bdedba7d
  run ef3c9897 flags 0c545979 results 1bc51648
Ok(false) bus
  run 86e284de flags 0c545979 results 1bc51648
Ok(false) bus
  run 15c5f6d8 flags 0c545979 results 1bc51648
Ok(false) bus
  run b5a6a9e6 flags 0c545979 results 1bc51648
Ok(false) bus
  run 847c9146 flags 0c545979 results 1bc51648
Err("no acquisition") bus
  run c175a5b9 flags 0c545979 results fd8fac62
Err("record not held (STOP or a finished Single first)") bus
  run c175a5b9 flags 0c545979 results fd8fac62
Err("read-out busy") bus fft held 4fe9e57f
  run 710b77c9 flags 0c545979 results 11568d74
Ok(true) bus fft new 38ac6d83
  run 9654fedd flags 0c545979 results 8f5d43a5
Ok(true) bus fft new 38ac6d83
  run f7c3cf63 flags 0c545979 results 8f5d43a5
Ok(true) bus fft new 38ac6d83
  run 3d1297ae flags 0c545979 results 8f5d43a5
Ok(true) bus fft new 38ac6d83
  run 54188ebf flags 0c545979 results 8f5d43a5
Ok(false) bus
  run 3fe58d83 flags 0c545979 results f73a280b
Ok(true) bus fft new e7600bde
  run 2542e19f flags 0c545979 results 1bc51648
Ok(false) bus
  run 99942bdc flags 0c545979 results 1bc51648
"#;

#[test]
fn starts_repeat_the_recorded_accesses_and_runs() {
    let text = all_starts();
    for (k, (now, recorded)) in text.lines().zip(RECORDED.lines()).enumerate() {
        assert_eq!(now, recorded, "line {k} of\n{text}");
    }
    assert_eq!(text.lines().count(), RECORDED.lines().count(), "\n{text}");
}
