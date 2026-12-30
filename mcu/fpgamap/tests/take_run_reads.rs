//! One run of the take-run step machine (display + measure) on the model of the read-out
//! (fpga_model::Take). The expected numbers come from the samples of the record, not from another
//! reader.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::regs::{self, Bus, addr};
use fpgamap::take_run::{Arena, DecodeSink, Outcome, RunReads, RunRecord, TakeRunBufs, TakeRunner};
use scope_core::acq::Depth;
use scope_core::fft;
use scope_core::readout::{Holder, ReadOut};
use scope_core::record_view::RecordView;
use scope_core::setup::Setup;
use scope_core::spans::EMPTY;
use scope_core::take::{DecodeTake, FftSize, FftSource, FftTake, Lane};
use scope_core::timebase::Tb;

const REC: RecordView =
    RecordView { stopped: true, gen: 7, gain: [1024; 2], split: 0, view: None, view_steps: 0 };

/// The board of this build is the HDS2202: 125 MSa/s at most, so one channel alone is a DUAL record
/// too (no SINGLE, no 64K). Told by the board code, never by the constant the tested code reads.
fn is_hds2202() -> bool {
    regs::image_kind::BOARD_CODE == regs::board::HDS2202_LS
}

/// What a run reads besides the display and the measure.
#[derive(Default)]
struct Extra {
    fft: Option<FftTake>,
    decode: Option<DecodeTake>,
}

/// The samples of the decode read: `ones` of a one-lane read, `pairs` of a two-lane read.
#[derive(Default)]
struct Decoded {
    begun: Vec<DecodeTake>,
    ones: Vec<i8>,
    pairs: Vec<[i8; 2]>,
    skips: Vec<u32>,
}

impl DecodeSink for Decoded {
    fn begin(&mut self, take: DecodeTake, _: u32) {
        self.begun.push(take);
    }
    fn pops(&mut self, pops: &[u16]) {
        self.ones.extend(pops.iter().map(|&p| p as i8));
    }
    fn pairs(&mut self, pairs: &[[u16; 2]]) {
        self.pairs.extend(pairs.iter().map(|&[a, b]| [a as i8, b as i8]));
    }
    fn end(&mut self, skip: u32) {
        self.skips.push(skip);
    }
}

fn run<R>(s: &Setup, b: &mut RegFile<Take>, result: impl FnOnce(&TakeRunner) -> R) -> R {
    run_with(s, b, Extra::default(), &mut (), result)
}

fn run_with<R>(
    s: &Setup,
    b: &mut RegFile<Take>,
    extra: Extra,
    sink: &mut impl DecodeSink,
    result: impl FnOnce(&TakeRunner) -> R,
) -> R {
    let (mut arena, mut bufs, readout) = (
        vec![[0i16; 2]; std::mem::size_of::<Arena>() / 4],
        Box::new(TakeRunBufs::new()),
        ReadOut::new(),
    );
    let arena: &mut Arena = arena.as_mut_slice().try_into().unwrap();
    let mut sh = TakeRunner::new(arena, &mut bufs, &readout, || 0);
    one_run(&mut sh, s, b, extra, sink);
    result(&sh)
}

/// A run of `sh` to its end.
fn one_run(
    sh: &mut TakeRunner,
    s: &Setup,
    b: &mut RegFile<Take>,
    extra: Extra,
    sink: &mut impl DecodeSink,
) {
    let fft = extra.fft.map(|take| fft::FftRequest::new(take, fft::Window::Hann));
    let record = RunRecord { setup: Some(s), view: REC };
    let reads = RunReads { fft, decode: extra.decode, ..Default::default() };
    let carries = sh.start(&mut *b, record, reads, 0, Holder::TakeRun);
    assert_eq!(carries, Ok(fft.is_some()));
    for _ in 0..10_000 {
        if !sh.active() {
            break;
        }
        sh.poll(b, Some(s), 0, REC, sink);
    }
    assert!(matches!(sh.outcome(), Outcome::Spans { .. }), "the run ends with spans");
}

/// A setup with the channels `on` whose record is neither a roll nor deep: the first timebase with
/// a record of the format DUAL or SINGLE and no peak detection.
fn setup(depth: Depth, on: [bool; 2], single: bool) -> Setup {
    let at = |tb: Tb| {
        let mut s = Setup {
            depth,
            tb,
            trig_source: scope_core::channel::ChannelId::of(!on[0]),
            ..Setup::default()
        };
        (s.ch[0].on, s.ch[1].on) = (on[0], on[1]);
        s
    };
    Tb::ALL
        .into_iter()
        .map(at)
        .find(|s| {
            s.acq().derive().regs.single() == single
                && !s.acq().roll(s.sweep, s.xy)
                && !s.acq().derive().deep()
        })
        .expect("a setup")
}

/// A code 0 .. 20 above `low` (a multiplicative hash of the index, no short period: a window or
/// pair stride of 2 .. 21 samples cannot hide behind a repeating cycle), with one lowest code at
/// the first and one highest at the last sample.
fn wave(n: usize, low: i8) -> Vec<i8> {
    let mut x: Vec<i8> = (0..n)
        .map(|k| low + 10 + (((k as u32).wrapping_mul(2_654_435_761) >> 16) % 21) as i8)
        .collect();
    (x[0], x[n - 1]) = (low, low + 50);
    x
}

/// DUAL: both channels are measured over the whole record in one pass, whatever window the rows
/// held before.
#[test]
fn dual_run_measures_every_sample_of_both_channels() {
    let s = setup(Depth::S8K, [true, true], false);
    let a = s.acq();
    let n = a.depth.samples() as usize;
    let ch = [wave(n, -80), wave(n, 10)];
    let record = Record::new(
        Fmt::Dual,
        a.derive().regs.ring_log2(),
        100,
        [&ch[0], &ch[1]],
        Some((a.derive().trig_sample as usize, 0)),
    );
    let mut b =
        RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
    b.set(regs::WIN_OFFSET, 123);
    b.set(regs::WIN_WORDS, 7);
    b.set(regs::ZIP_M1, 40);
    run(&s, &mut b, |sh| {
        for (c, low) in [(0, -80i8), (1, 10)] {
            let l = sh.meas(c).levels.expect("levels");
            assert_eq!((l.n, l.min, l.max), (n as u32, low, low + 50), "channel {c}");
            assert!(sh.spans()[c].iter().all(|s| *s != EMPTY), "lane {c} is drawn");
        }
    });
    assert_eq!(
        (b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_RELEASE), b.burst_pops),
        (1, 1, n)
    );
}

/// SINGLE: a word holds two samples of the one channel, so the measure read of n samples pops n / 2
/// words. The HDS2202 has the one channel in a DUAL record: n words, and the samples of the channel
/// that is off (codes 10 .. 60) are not measured.
#[test]
fn single_run_measures_the_one_channel() {
    for on in [[true, false], [false, true]] {
        let single = !is_hds2202();
        let s = setup(Depth::S8K, on, single);
        let a = s.acq();
        let n = a.depth.samples() as usize;
        let c = usize::from(on[1]);
        let mut ch = [wave(n, 10), wave(n, 10)];
        ch[c] = wave(n, -80);
        let (ring, t) = (a.derive().regs.ring_log2(), a.derive().trig_sample as usize);
        // lane 0: the trigger element holds the trigger sample first, the record begins at sample 0
        // of the window
        let record = if single {
            Record::new(Fmt::Single, ring, 100, [&ch[c], &[]], Some((t / 2, 0)))
        } else {
            Record::new(Fmt::Dual, ring, 100, [&ch[0], &ch[1]], Some((t, 0)))
        };
        let mut b =
            RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
        run(&s, &mut b, |sh| {
            let l = sh.meas(c).levels.expect("levels");
            assert_eq!((l.n, l.min, l.max), (n as u32, -80, -30));
            assert!(sh.meas(1 - c).levels.is_none(), "the other channel is off");
            assert!(sh.spans()[c].iter().all(|s| *s != EMPTY));
            assert!(sh.spans()[1 - c].iter().all(|s| *s == EMPTY));
        });
        assert_eq!(b.burst_pops, if single { n / 2 } else { n });
    }
}

/// `cycles` periods in 8192 samples, half of full scale.
fn tone(n: usize, cycles: usize) -> Vec<i8> {
    (0..n)
        .map(|k| {
            (64.0 * (std::f64::consts::TAU * (k * cycles) as f64 / 8192.0).sin()).round() as i8
        })
        .collect()
}

/// The FFT of one channel sees that channel only: its tone sits in the bin of its periods, 6 dB
/// below full scale (two octaves of power, 64 codes each), whether the FIFO word holds two channels
/// or two samples.
#[test]
fn fft_run_finds_the_tone_of_its_channel() {
    let one = !is_hds2202(); // the format of one channel alone: SINGLE
    for (on, single, source, bin) in [
        ([true, true], false, FftSource::Ch1, 300),
        ([true, true], false, FftSource::Ch2, 1700),
        ([true, false], one, FftSource::Ch1, 300),
        ([false, true], one, FftSource::Ch2, 1700),
    ] {
        let s = setup(Depth::S8K, on, single);
        let a = s.acq();
        assert_eq!(a.depth.samples(), 8192);
        let ch = [tone(8192, 300), tone(8192, 1700)];
        let t = a.derive().trig_sample as usize;
        let record = if single {
            Record::new(
                Fmt::Single,
                a.derive().regs.ring_log2(),
                100,
                [&ch[usize::from(on[1])], &[]],
                Some((t / 2, 0)),
            )
        } else {
            Record::new(Fmt::Dual, a.derive().regs.ring_log2(), 100, [&ch[0], &ch[1]], Some((t, 0)))
        };
        let mut b =
            RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
        let extra = Extra { fft: Some(FftTake { size: FftSize::K8, source }), decode: None };
        run_with(&s, &mut b, extra, &mut (), |sh| {
            {
                let f = sh.fft();
                let p = f.expect("a spectrum").summary;
                assert_eq!(p.peak_bin, bin, "{on:?} {source:?}");
                // the level map of the view (fft_mcu, "FPGA units"): 1920 + 128 log2(0.5) for the
                // Hann window at 0 dBFS
                assert!(
                    (p.peak_code - (1920 - 128) + 128).abs() <= 3,
                    "{on:?} {source:?}: level {}",
                    p.peak_code
                );
            }
        });
        assert_eq!(b.writes_to(addr::CMD_RELEASE), 1);
    }
}

/// The FIFO words of one run with the 16K FFT, both channels on, whichever channel the FFT takes:
/// one word per point and read, a read of one channel costs no second read for the other.
#[test]
fn fft_16k_run_reads_each_point_once_per_read() {
    for (source, bin) in [(FftSource::Ch1, 600), (FftSource::Ch2, 3400)] {
        let s = setup(Depth::S16K, [true, true], false);
        let a = s.acq();
        assert_eq!(a.depth.samples(), 16384);
        let ch = [tone(16384, 300), tone(16384, 1700)];
        let record = Record::new(
            Fmt::Dual,
            a.derive().regs.ring_log2(),
            100,
            [&ch[0], &ch[1]],
            Some((a.derive().trig_sample as usize, 0)),
        );
        let mut b =
            RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
        let extra = Extra { fft: Some(FftTake { size: FftSize::K16, source }), decode: None };
        run_with(&s, &mut b, extra, &mut (), |sh| {
            assert_eq!(sh.fft().expect("a spectrum").summary.peak_bin, bin, "{source:?}");
        });
        // the record twice for the FFT, then the measure of CH1, the channel this run renews: its
        // timing, and its levels unless the FFT pops of CH1 carry them (the CH1 source: 3 passes;
        // the CH2 source: 4, and no pass of CH2 beyond the two of the FFT)
        let passes = 2 + 1 + usize::from(source != FftSource::Ch1);
        assert_eq!((b.burst_pops, b.writes_to(addr::CMD_TAKE)), (passes * 16384, 1), "{source:?}");
    }
}

/// A horizontal position beyond both ends of a record: `FAR` is clamped to its first samples,
/// `-FAR` to its last.
const FAR: i64 = 1_000_000_000_000_000;

/// The 16K FFT take of `held_64k`.
const FFT_16K: Extra =
    Extra { fft: Some(FftTake { size: FftSize::K16, source: FftSource::Ch1 }), decode: None };

/// A held 64K record of 600 periods in 16384 samples in its first half and 1200 in its second, with
/// the display window at `h_pos_ps`.
fn held_64k(h_pos_ps: i64) -> (Setup, RegFile<Take>) {
    let s = Tb::ALL
        .into_iter()
        .map(|tb| {
            let mut s = Setup { depth: Depth::K64, tb, h_pos_ps, ..Setup::default() };
            (s.ch[0].on, s.ch[1].on) = (true, false);
            s
        })
        .find(|s| {
            let r = s.acq().derive().regs;
            r.single() && !r.mode.is_peak() && !s.roll()
        })
        .expect("a setup");
    let a = s.record_acq(REC.split);
    let mut x = tone(65536, 300);
    x[32768..].copy_from_slice(&tone(32768, 600));
    let d = a.derive();
    let trigger = Some((d.trig_sample as usize / 2, 0));
    let record = Record::new(Fmt::Single, d.regs.ring_log2(), 100, [&x, &[]], trigger);
    let take = Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY);
    (s, RegFile::with(take))
}

/// A held record longer than the FFT, moved on the screen: the spectrum is the one of the part
/// shown, up to both ends of the record.
#[test]
fn fft_of_a_held_64k_record_is_that_of_the_part_on_the_screen() {
    let peak = |h_pos_ps| {
        let (s, mut b) = held_64k(h_pos_ps);
        run_with(&s, &mut b, FFT_16K, &mut (), |sh| sh.fft().expect("a spectrum").summary.peak_bin)
    };
    assert_eq!((peak(FAR), peak(-FAR)), (600, 1200));
}

/// Average and Max hold of a held record start anew on another part of it: the spectrum shown is
/// that of the part on the screen, without the line of the part before.
#[test]
fn average_and_max_hold_of_a_held_record_start_anew_on_another_part() {
    let shown = |mode, positions: &[i64]| {
        let (mut arena, mut bufs, readout) =
            (Box::new([[0i16; 2]; 4096]), Box::new(TakeRunBufs::new()), ReadOut::new());
        let mut sh = TakeRunner::new(&mut arena, &mut bufs, &readout, || 0);
        let size = fft::Size::K16;
        sh.set_fft_view(&fft::Fft { on: true, size, mode, avg_k: 2, ..fft::Fft::DEFAULT });
        for &h_pos_ps in positions {
            let (s, mut b) = held_64k(h_pos_ps);
            one_run(&mut sh, &s, &mut b, FFT_16K, &mut ());
        }
        std::array::from_fn::<i32, 300, _>(|c| sh.fft_traces()[0].code(c))
    };
    for mode in [fft::Mode::Average, fft::Mode::MaxHold] {
        assert_ne!(shown(mode, &[FAR]), shown(mode, &[-FAR]), "{mode:?}");
        assert_eq!(shown(mode, &[FAR, -FAR]), shown(mode, &[-FAR]), "{mode:?}");
    }
}

/// The decode read of 1737 samples from sample 301: of both channels as pairs, of one of two
/// channels, and of a SINGLE record, where the read begins on the second sample of an element and
/// spans several bursts.
#[test]
fn decode_read_feeds_the_samples_in_order() {
    let (first, len) = (301usize, 1737usize);
    let one = !is_hds2202(); // the format of one channel alone: SINGLE
    for (on, single, lane) in [
        ([true, true], false, Lane::DecodePairs),
        ([true, true], false, Lane::Ch1),
        ([true, true], false, Lane::Ch2),
        ([true, false], one, Lane::Ch1),
        ([false, true], one, Lane::Ch2),
    ] {
        let s = setup(Depth::S8K, on, single);
        let a = s.acq();
        let (n, t) = (a.depth.samples() as usize, a.derive().trig_sample as usize);
        let ch = [wave(n, -80), wave(n, 10)];
        let record = if single {
            Record::new(
                Fmt::Single,
                a.derive().regs.ring_log2(),
                100,
                [&ch[lane.slot()], &[]],
                Some((t / 2, 0)),
            )
        } else {
            Record::new(Fmt::Dual, a.derive().regs.ring_log2(), 100, [&ch[0], &ch[1]], Some((t, 0)))
        };
        let mut b =
            RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
        let take = DecodeTake { first: first as u32, len: len as u32, lane, live: false };
        let mut got = Decoded::default();
        run_with(&s, &mut b, Extra { fft: None, decode: Some(take) }, &mut got, |_| ());
        assert_eq!((&got.begun[..], &got.skips[..]), (&[take][..], &[0][..]));
        let of = |c: usize| &ch[c][first..first + len];
        if lane == Lane::DecodePairs {
            assert!(got.ones.is_empty());
            assert!(got.pairs.iter().copied().eq(of(0).iter().zip(of(1)).map(|(&p, &q)| [p, q])));
        } else {
            assert!(got.pairs.is_empty());
            assert!(got.ones == of(lane.slot()), "{on:?} {lane:?}");
        }
    }
}
