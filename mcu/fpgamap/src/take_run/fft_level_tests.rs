//! The recorded levels of the FFT view: finished runs through `fft_state` and `ViewState::update`
//! give the same peak, trace rows, dBFS levels and peak table as the log below.

use super::*;
use scope_core::fft_mcu::COLUMNS;
use scope_core::fft_peaks;

const RATE_MILLI_SPS: u64 = 1_000_000_000;

/// `amps` = amplitude and period in samples of each tone; a -1..=1 code jitter fills the floor.
fn tones(amps: &[(f64, f64)]) -> Vec<u16> {
    (0..FftSize::K16.n() as usize)
        .map(|n| {
            let tone = |&(amp, period): &(f64, f64)| {
                amp * libm::sin(2.0 * core::f64::consts::PI * n as f64 / period)
            };
            let v = libm::round(amps.iter().map(tone).sum::<f64>()) as i32;
            i16::from((v + (n * 7919 % 3) as i32 - 1).clamp(-128, 127) as i8) as u16
        })
        .collect()
}

/// One finished run of `pops` for the view `cfg`, and its lines.
fn finished(
    cfg: &fft::Fft,
    source: scope_core::take::FftSource,
    pops: &[u16],
) -> (FftState, fft_mcu::Lines) {
    let size = if cfg.size == fft::Size::K16 { FftSize::K16 } else { FftSize::K8 };
    let mut f = fft_state(
        fft::FftRequest::new(FftTake { size, source }, cfg.window),
        Some(*cfg),
        &setup(),
        LOOP_GEN,
    );
    let (a, mut lines) = (arena(), [0; COLUMNS]);
    for read in 0..size.reads() {
        for (i, piece) in pops[..size.n() as usize].chunks(64).enumerate() {
            f.run.load(read, 64 * i, piece, a);
        }
        for step in ComputeStep::ALL {
            f.run.compute(read, step, a, &mut lines);
        }
    }
    (f, lines)
}

fn fnv(values: impl Iterator<Item = i32>) -> u32 {
    values
        .flat_map(i32::to_le_bytes)
        .fold(0x811c_9dc5, |h, b| (h ^ u32::from(b)).wrapping_mul(16_777_619))
}

/// What a reader sees of a trace: the run's peak, the strongest column's dBFS code, how many
/// columns are above the code floor, the digests of all levels and rows, the table's first row and
/// THD.
fn seen(t: &Trace, cfg: &fft::Fft) -> String {
    let level = |c: usize| t.dbfs_code(c);
    let table = fft_peaks::build(t, cfg, RATE_MILLI_SPS);
    let (start, stop) = fft::range_milli_hz(cfg, RATE_MILLI_SPS);
    let rows = (0..fft_peaks::ROWS).map_while(|n| table.row(n, start, stop));
    std::format!(
        "{:?} top {:?} of {} levels {:08x} rows {:08x} table {:?} {:08x} thd {:?}",
        t.peak().map(|p| (p.bin, p.code)),
        (0..COLUMNS).filter_map(level).max(),
        (0..COLUMNS).filter_map(level).count(),
        fnv((0..COLUMNS).map(|c| level(c).unwrap_or(i32::MIN))),
        fnv(t.rows(cfg).iter().map(|&y| i32::from(y))),
        table.row(0, start, stop).map(|p| (p.milli_hz, p.tenth_db)),
        fnv(rows.flat_map(|p| [(p.milli_hz >> 32) as i32, p.milli_hz as i32, p.tenth_db])),
        table.thd_centi(),
    )
}

/// Every size and window, the three trace modes over two runs of different level, a silent record,
/// a zoomed span and the two traces of a CH1+CH2 view.
#[test]
fn view_levels_equal_the_recorded_levels() {
    use fft::{Mode, Size, Source, Window as W};
    let loud = tones(&[(100.0, 40.96), (10.0, 20.48), (3.0, 13.65)]);
    let soft = tones(&[(9.0, 40.96), (30.0, 97.0)]);
    let silent = std::vec![0u16; FftSize::K16.n() as usize];
    let base = fft::Fft { on: true, peaks: true, avg_k: 2, ..fft::Fft::DEFAULT };
    let mut cfgs = Vec::new();
    for size in [Size::K16, Size::K8, Size::K2] {
        for window in [W::Rect, W::Hann, W::FlatTop] {
            cfgs.push(fft::Fft { size, window, ..base });
        }
    }
    cfgs.push(fft::Fft { mode: Mode::Average, ..base });
    cfgs.push(fft::Fft { mode: Mode::MaxHold, unit: fft::Unit::Linear, gain: 3184, ..base });
    cfgs.push(fft::Fft { zoom: 2, start_bin: 300, ..base });
    cfgs.push(fft::Fft { source: Source::Both { next_ch2: false }, ..base });
    let mut log = String::new();
    for cfg in &cfgs {
        let (mut traces, mut view) = ([Trace::new(), Trace::new()], ViewState::new());
        view.set(cfg);
        writeln!(log, "new {}", seen(&traces[0], cfg)).unwrap();
        for (pops, source) in [
            (&loud, scope_core::take::FftSource::Ch1),
            (&soft, scope_core::take::FftSource::Ch2),
            (&silent, scope_core::take::FftSource::Ch1),
        ] {
            let (f, lines) = finished(cfg, source, pops);
            view.update(&mut traces, &lines, cfg, &f);
            let i = view_index(cfg, &f.asked.take);
            writeln!(log, "{i} {}", seen(&traces[i], cfg)).unwrap();
        }
        // a restarted trace keeps no peak and no table
        traces[0].restart();
        writeln!(log, "restart {}", seen(&traces[0], cfg)).unwrap();
    }
    std::println!("{log}");
    assert_eq!(log, include_str!("fft_level_log.txt"));
}
