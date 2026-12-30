//! A complete held record of any depth has a spectrum: `TakeRunner` runs from the FFT view to the
//! drawn trace, over records that are shorter than the N of the view.

use super::*;
use scope_core::fft_peaks;

/// A finished run of the take the view `size` gets over a held record of `depth`.
fn held_view(depth: Depth, view: &fft::Fft) -> (Setup, TakeRunner<'static>) {
    let s = Setup { depth, ..setup() };
    assert!(!s.roll());
    let mut m = model(&s);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_fft_view(view);
    let ch_on = [s.ch[0].on, s.ch[1].on];
    let fft = fft::view_take(Some(*view), ch_on, Some(depth.samples()));
    assert!(fft.is_some(), "{depth:?}: the view asks for a take");
    let record = RunRecord { setup: Some(&s), view: REC };
    let reads = RunReads { fft, ..RunReads::default() };
    sh.start(&mut m, record, reads, 0, Holder::TakeLoop).unwrap();
    run(&mut sh, &mut m, &s);
    assert!(matches!(sh.outcome, Outcome::Spans { .. }), "{depth:?}: {:?}", sh.outcome);
    (s, sh)
}

/// The test record is a sine of 97 samples.
const PERIOD: u64 = 97;

fn view_of(size: fft::Size) -> fft::Fft {
    fft::Fft { on: true, size, window: fft::Window::Hann, ..fft::Fft::DEFAULT }
}

/// The run's peak, the trace's peak and the first row of the peak table stand at the tone, as a
/// frequency of the view `v`: within a bin of the 8K take, or of a view whose bins are wider.
fn tone_is_shown(s: &Setup, sh: &TakeRunner, v: &fft::Fft, at: &str) {
    let rate = s.acq().derive().rate_milli_sps();
    let bin = fft::bin_milli_hz(1, rate, v.points().min(8192));
    let near = |milli_hz: u64| milli_hz.abs_diff(rate / PERIOD) <= bin;
    let peak = sh.fft_peak().expect("a finished run");
    assert!(peak.of_view, "{at}: the run is one of the view");
    let traced = sh.fft_traces()[0].peak().expect("a drawn trace");
    assert_eq!((traced.bin, traced.code), (peak.peak.bin, peak.peak.code), "{at}");
    assert!(near(fft::bin_milli_hz(peak.peak.bin, rate, v.points())), "{at}: {:?}", peak.peak);
    // 60 of 128 codes = -6.6 dBFS; Hann reads a tone between two bins up to 1.4 dB lower
    let tenths = fft::code_db_tenths(peak.peak.code);
    assert!((-82..=-62).contains(&tenths), "{at}: {tenths} tenths of a dBFS");
    let (start, stop) = fft::range_milli_hz(v, rate);
    let table = fft_peaks::build(&sh.fft_traces()[0], v, rate);
    let row = table.row(0, start, stop).expect("a peak");
    assert!(near(row.milli_hz), "{at}: {} mHz in the table", row.milli_hz);
}

/// 4000 and 8000 samples in an 8K and a 16K view, at every zoom: the spectrum is there, its tone at
/// the right frequency, and the label has no reason for a missing one.
#[test]
fn a_held_record_of_4000_or_8000_samples_shows_its_spectrum() {
    for depth in [Depth::K4, Depth::K8] {
        for size in [fft::Size::K1, fft::Size::K8, fft::Size::K16] {
            for zoom in 0..=3 {
                let v = fft::Fft { zoom, ..view_of(size) };
                let at = std::format!("{depth:?} {size:?} zoom {zoom}");
                let (s, sh) = held_view(depth, &v);
                assert_eq!(sh.fft().unwrap().summary.take.size, FftSize::K8, "{at}");
                assert!(!sh.fft_lacks_record(&s, &REC), "{at}");
                tone_is_shown(&s, &sh, &v, &at);
            }
        }
    }
}

/// A roll of 8000 samples in flight has no spectrum and the label says so; the same record held has
/// one.
#[test]
fn a_running_roll_of_8000_samples_still_lacks_a_spectrum() {
    let tb = scope_core::timebase::Tb::ALL
        .into_iter()
        .find(|&tb| Setup { tb, depth: Depth::K8, ..setup() }.roll())
        .expect("a roll timebase");
    let s = Setup { tb, depth: Depth::K8, ..setup() };
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.set_fft_view(&view_of(fft::Size::K8));
    assert!(sh.fft_lacks_record(&s, &RecordView { stopped: false, ..REC }));
    assert!(!sh.fft_lacks_record(&s, &REC));
}

/// A 16K view of a record of 8192 samples shows the spectrum of the 8K take: its bins are rate /
/// 8192 wide, so the peak stands on an even bin of the view, and at every zoom and start the
/// columns, the span and the peak frequency are those of the 8K view.
#[test]
fn a_16k_view_of_8192_samples_shows_the_8k_spectrum() {
    for zoom in 0..=3 {
        for start_bin in [0, 64] {
            let k8 = fft::Fft { zoom, start_bin, ..view_of(fft::Size::K8) };
            let k16 = fft::Fft { start_bin: 2 * start_bin, size: fft::Size::K16, ..k8 };
            let at = std::format!("zoom {zoom} from bin {start_bin}");
            let (s, of_k8) = held_view(Depth::S8K, &k8);
            let (_, of_k16) = held_view(Depth::S8K, &k16);
            let rate = s.acq().derive().rate_milli_sps();
            assert_eq!(fft::range_milli_hz(&k16, rate), fft::range_milli_hz(&k8, rate), "{at}");
            assert_eq!(fft::hz_per_div_milli(&k16, rate), fft::hz_per_div_milli(&k8, rate), "{at}");
            let (a, b) = (of_k8.fft().unwrap(), of_k16.fft().unwrap());
            assert_eq!((a.summary.take, a.cols), (b.summary.take, b.cols), "{at}");
            assert_eq!(b.summary.peak_bin, 2 * a.summary.peak_bin, "{at}");
            assert_eq!(b.summary.peak_code, a.summary.peak_code, "{at}");
            if start_bin == 0 {
                tone_is_shown(&s, &of_k16, &k16, &at);
            }
            let rows = |sh: &TakeRunner, v: &fft::Fft| -> Vec<_> {
                let (start, stop) = fft::range_milli_hz(v, rate);
                let table = fft_peaks::build(&sh.fft_traces()[0], v, rate);
                (0..fft_peaks::ROWS)
                    .map_while(|n| table.row(n, start, stop))
                    .map(|r| (r.milli_hz, r.tenth_db))
                    .collect()
            };
            assert_eq!(rows(&of_k16, &k16), rows(&of_k8, &k8), "{at}");
        }
    }
}

/// A start bin of the 16K view between two bins of the 8K take (one press of the pan key at zoom x8
/// moves 21 bins): the tone is drawn in the column of its frequency, where the peak tick stands,
/// and the peak table gives the frequency of the peak.
#[test]
fn a_16k_view_from_an_odd_bin_draws_the_tone_in_its_column() {
    for depth in [Depth::K4, Depth::K8, Depth::S8K] {
        for zoom in 1..=3 {
            for start_bin in 21..=40 {
                let v = fft::Fft { zoom, start_bin, ..view_of(fft::Size::K16) };
                let at = std::format!("{depth:?} zoom {zoom} from bin {start_bin}");
                let (s, sh) = held_view(depth, &v);
                let trace = &sh.fft_traces()[0];
                let (_, column) = trace.peak_column(&v).expect("a peak in the span");
                let highest = (0..300).max_by_key(|&c| trace.code(c)).unwrap();
                assert_eq!(trace.code(column), trace.code(highest), "{at}: {column}, {highest}");
                let rate = s.acq().derive().rate_milli_sps();
                let (start, stop) = fft::range_milli_hz(&v, rate);
                let row = fft_peaks::build(trace, &v, rate).row(0, start, stop).expect("a peak");
                // the row counts from the start of the span, itself rounded to 1 mHz
                let peak = trace.peak().expect("a peak").milli_hz(rate, v.points());
                assert!(row.milli_hz.abs_diff(peak) <= 1, "{at}: {} {peak}", row.milli_hz);
            }
        }
    }
}

/// `SHADOWF?` names the points of the take beside the peak bin: their quotient times the sample
/// rate is the tone, whatever the depth and the points of the view.
#[test]
fn the_reported_peak_bin_counts_the_points_of_the_take() {
    for depth in [Depth::K4, Depth::K8, Depth::S8K, Depth::S16K] {
        for size in [fft::Size::K8, fft::Size::K16] {
            let (s, sh) = held_view(depth, &view_of(size));
            let latest = sh.latest_fft(Some(&s), REC).expect("a finished run");
            let points = latest.take.size.n();
            let bin = latest.peak_bin_of_take();
            let rate = s.acq().derive().rate_milli_sps();
            let off = fft::bin_milli_hz(bin, rate, points.into()).abs_diff(rate / PERIOD);
            assert!(off <= rate / 8192, "{depth:?} {size:?}: bin {bin} of {points}");
        }
    }
}

/// `SHADOWR?`: the input codes of a short record end with the record; the points after it are 0,
/// not what an earlier run left in the arena.
#[cfg(feature = "debug-cmds")]
#[test]
fn raw_codes_after_a_short_record_are_zero() {
    let s = Setup { depth: Depth::K4, ..setup() };
    let mut m = model(&s);
    let mut sh = TakeRunner::new(arena(), bufs(), scope_core::readout::leaked(), no_cycles);
    sh.arena.as_flattened_mut().fill(77);
    let take = FftTake { size: FftSize::K8, source: scope_core::take::FftSource::Ch1 };
    let fft = Some(fft::FftRequest { raw: true, ..fft::FftRequest::new(take, fft::Window::Hann) });
    let record = RunRecord { setup: Some(&s), view: REC };
    let reads = RunReads { fft, ..RunReads::default() };
    sh.start(&mut m, record, reads, 0, Holder::TakeLoop).unwrap();
    run(&mut sh, &mut m, &s);
    let codes: Vec<i8> = (0..64).flat_map(|p| sh.raw_page(p).expect("a RAW run")).collect();
    assert!(codes[..4000].iter().all(|&c| c != 77) && codes[..4000].iter().any(|&c| c != 0));
    assert!(codes[4000..].iter().all(|&c| c == 0), "after the record: {:?}", &codes[4000..4008]);
}
