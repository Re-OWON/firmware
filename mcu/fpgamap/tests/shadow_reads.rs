//! One run of the shadow step machine (display + measure) on the model of the read-out (fpga_model::Take). The expected
//! numbers come from the samples of the record (docs/47 section 7.3), not from another reader.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::acq::{Depth, TIMEBASES};
use fpgamap::readout::{Holder, ReadOut};
use fpgamap::regs::{self, addr, Bus};
use fpgamap::shadow::{Outcome, RecordView, Shadow, ShadowBufs, Arena};
use fpgamap::spans::EMPTY;
use fpgamap::start::Setup;

const REC: RecordView = RecordView { stopped: true, gen: 7 };

fn run<R>(s: &Setup, b: &mut RegFile<Take>, result: impl FnOnce(&Shadow) -> R) -> R {
    let (mut arena, mut bufs, readout) = (vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4], Box::new(ShadowBufs::new()), ReadOut::new());
    let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
    let mut sh = Shadow::new(arena, &mut bufs, &readout, || 0);
    sh.start(&mut *b, Some(s), true, 0, None, false, false, REC, Holder::Shadow, None).expect("a free read-out");
    for _ in 0..10_000 {
        if !sh.active() {
            break;
        }
        sh.poll(b, Some(s), 0, REC, &mut ());
    }
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "the run ends with spans");
    result(&sh)
}

/// A setup with the channels `on` whose record is neither a roll nor deep: the first timebase with a record of the
/// format DUAL or SINGLE and no peak detection.
fn setup(depth: Depth, on: [bool; 2], single: bool) -> Setup {
    let at = |tb: u8| {
        let mut s = Setup { depth, tb, trig_source: !on[0] as u8, ..Setup::default() };
        (s.ch[0].on, s.ch[1].on) = (on[0], on[1]);
        s
    };
    (0..TIMEBASES as u8).map(at).find(|s| s.acq().regs().single() == single && !s.acq().roll(s.sweep, s.xy) && !s.acq().deep()).expect("a setup")
}

/// A code 0 .. 20 above `low`, with one lowest code at the first and one highest at the last sample.
fn wave(n: usize, low: i8) -> Vec<i8> {
    let mut x: Vec<i8> = (0..n).map(|k| low + 10 + ((k * 7) % 21) as i8).collect();
    (x[0], x[n - 1]) = (low, low + 50);
    x
}

/// DUAL: both channels are measured over the whole record in one pass, whatever window the rows held before.
#[test]
fn dual_run_measures_every_sample_of_both_channels() {
    let s = setup(Depth::S8K, [true, true], false);
    let a = s.acq();
    let n = a.depth.samples() as usize;
    let ch = [wave(n, -80), wave(n, 10)];
    let record = Record::new(Fmt::Dual, a.regs().ring_log2(), 100, [&ch[0], &ch[1]], Some((a.trig_sample() as usize, 0)));
    let mut b = RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
    (b.set(regs::WIN_OFFSET, 123), b.set(regs::WIN_WORDS, 7), b.set(regs::ZIP_M1, 40));
    run(&s, &mut b, |sh| {
        for (c, low) in [(0, -80i8), (1, 10)] {
            let l = sh.meas(c).levels.expect("levels");
            assert_eq!((l.n, l.min, l.max), (n as u32, low, low + 50), "channel {c}");
            assert!(sh.spans()[c].iter().all(|s| *s != EMPTY), "lane {c} is drawn");
        }
    });
    assert_eq!((b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_RELEASE), b.burst_pops), (1, 1, n));
}

/// SINGLE: a word holds two samples of the one channel, so the measure read of n samples pops n / 2 words.
#[test]
fn single_run_measures_the_one_channel() {
    for on in [[true, false], [false, true]] {
        let s = setup(Depth::S8K, on, true);
        let a = s.acq();
        let n = a.depth.samples() as usize;
        let x = wave(n, -80);
        // lane 0: the trigger element holds the trigger sample first, the record begins at sample 0 of the window
        let record = Record::new(Fmt::Single, a.regs().ring_log2(), 100, [&x, &[]], Some((a.trig_sample() as usize / 2, 0)));
        let mut b = RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
        let c = on[1] as usize;
        run(&s, &mut b, |sh| {
            let l = sh.meas(c).levels.expect("levels");
            assert_eq!((l.n, l.min, l.max), (n as u32, -80, -30));
            assert!(sh.meas(1 - c).levels.is_none(), "the other channel is off");
            assert!(sh.spans()[c].iter().all(|s| *s != EMPTY));
            assert!(sh.spans()[1 - c].iter().all(|s| *s == EMPTY));
        });
        assert_eq!(b.burst_pops, n / 2);
    }
}
