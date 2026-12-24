//! The whole-record CSV export and the phase scan's read on the model of the read-out
//! (fpga_model::Take). The records and the expected rows are worked out from the record contract:
//! the window counts from the trigger, a FIFO word holds one sample of each channel, in SINGLE two
//! samples of the one channel.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::acq::{Acq, AcqMode, Depth, TIMEBASES};
use fpgamap::csv::{Csv, RecordExport};
use fpgamap::phase::{self, ScanWindow};
use fpgamap::readout::{Holder, ReadOut};
use fpgamap::regs::{self, Bus, addr};
use fpgamap::start::Setup;

/// The first timebase at which `depth` is one deep record (it fills the store).
fn deep(depth: Depth, ch_on: [bool; 2], mode: AcqMode) -> Acq {
    (0..TIMEBASES as u8)
        .map(|tb| Acq { tb, depth, ch_on, mode, split: 0, seg_choice: 0, lp: 0 })
        .find(|a| a.derive().deep() && (!mode.is_peak() || a.derive().peak_active()))
        .expect("a deep record")
}

/// 40 mV per code: code c = c x 0.04 V.
fn header(ch: u8) -> Csv<'static> {
    Csv {
        ch: ch as _,
        freq_milli_hz: None,
        period_ps: None,
        pkpk_uv: None,
        mean_uv: None,
        pos_uv: 0,
        probe: 1,
        amp: false,
        uv_per_code: 40_000,
        interval_ps: 1_000_000,
        samples: &[],
    }
}

/// The export run like the fw: take, READY, clusters, end. Returns the data rows and the bus.
fn export(acq: &Acq, record: Record, ch: usize) -> (Vec<String>, RegFile<Take>) {
    let mut b =
        RegFile::with(Take::held(vec![record], regs::status::STOPPED | regs::status::DONE_ANY));
    let readout = ReadOut::new();
    let mut claim = readout.claim(Holder::Console).unwrap();
    let csv = header(ch as u8);
    let mut x = RecordExport::new(acq, false, ch);
    assert!(x.take(&mut b, &mut claim));
    assert!((0..4).any(|_| x.ready(&mut b, &csv)));
    let max_len = x.max_len(&csv);
    let mut text = Vec::new();
    loop {
        let mut cluster = [0u8; 4096];
        let n = x.fill(&mut b, &csv, &mut cluster);
        text.extend_from_slice(&cluster[..n]);
        if n < cluster.len() {
            break;
        }
    }
    assert_eq!(x.written(), Some(text.len() as u32));
    assert!(text.len() as u32 <= max_len, "the file is opened with {max_len} bytes");
    x.end(&mut b);
    assert_eq!((b.writes_to(addr::CMD_TAKE), b.writes_to(addr::CMD_RELEASE)), (1, 1));
    let text = String::from_utf8(text).unwrap();
    let rows = text
        .split("\r\n")
        .skip_while(|l| !l.starts_with("index,"))
        .skip(1)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();
    (rows, b)
}

fn rows(codes: impl IntoIterator<Item = i8>) -> Vec<String> {
    codes.into_iter().enumerate().map(|(k, c)| format!("{k},{:.2}", f64::from(c) * 0.04)).collect()
}

/// A code that differs between neighbours and between channels (`step` odd).
fn wave(n: usize, step: usize) -> Vec<i8> {
    (0..n).map(|k| ((k * step + k / 256) % 251) as u8 as i8).collect()
}

fn check(what: &str, got: &[String], want: &[String]) {
    assert_eq!(got.len(), want.len(), "{what}: rows");
    if let Some(k) = (0..got.len()).find(|&k| got[k] != want[k]) {
        panic!("{what}: row {k}: {} instead of {}", got[k], want[k]);
    }
}

/// DUAL, 32768 elements round the whole ring from element 5000 on, trigger at N / 2: row k of a channel = its sample k.
#[test]
fn csv_of_each_channel_of_a_dual_record() {
    let a = deep(Depth::K32, [true, true], AcqMode::Sample);
    let (ch1, ch2) = (wave(32768, 3), wave(32768, 7));
    for (ch, want) in [(0, &ch1), (1, &ch2)] {
        let (got, _) =
            export(&a, Record::new(Fmt::Dual, 0, 5000, [&ch1, &ch2], Some((16384, 0))), ch);
        check("DUAL", &got, &rows(want.iter().copied()));
    }
}

/// SINGLE, 65536 samples = the whole ring, trigger element 16384: the trigger is sample 32768 + lane and the window starts
/// 32768 samples before it, so row k = sample k + lane. One row less than samples: with lane 1 the last one would be the
/// oldest sample again. A cluster ends anywhere in a row, so a word is split between two clusters many times.
#[test]
fn csv_of_a_single_record() {
    for (ch_on, ch) in [([true, false], 0), ([false, true], 1)] {
        let a = deep(Depth::K64, ch_on, AcqMode::Sample);
        let x = wave(65536, 5);
        for lane in [0u8, 1] {
            let (got, _) =
                export(&a, Record::new(Fmt::Single, 0, 777, [&x, &[]], Some((16384, lane))), ch);
            check("SINGLE", &got, &rows(x[lane as usize..][..65535].iter().copied()));
        }
    }
}

/// PEAK, 16384 elements of (min, max) per channel: two rows for each pair, the minimum first.
#[test]
fn csv_of_a_peak_record() {
    let a = deep(Depth::K32, [true, true], AcqMode::Peak);
    let pairs = |low: i8| -> Vec<i8> {
        (0..16384).flat_map(|k| [low + (k % 50) as i8, low + (k % 50) as i8 + 3]).collect()
    };
    let (ch1, ch2) = (pairs(-60), pairs(20));
    for (ch, want) in [(0, &ch1), (1, &ch2)] {
        let (got, _) = export(&a, Record::new(Fmt::Peak, 0, 9, [&ch1, &ch2], Some((8192, 0))), ch);
        check("PEAK", &got, &rows(want.iter().copied()));
    }
}

/// Stopped before the trigger: the file holds the samples that were written, from the oldest one on. The window is placed a
/// second time (from the end of the record), then a third time on the written part; the record is taken once.
#[test]
fn csv_of_a_record_without_a_trigger() {
    let a = deep(Depth::K32, [true, true], AcqMode::Sample);
    let (ch1, ch2) = (wave(10001, 3), wave(10001, 7));
    let (got, b) = export(&a, Record::new(Fmt::Dual, 0, 30000, [&ch1, &ch2], None), 1);
    check("DUAL cut", &got, &rows(ch2.iter().copied()));
    assert_eq!(b.writes_to(addr::CMD_REWINDOW), 2);
    let a = deep(Depth::K64, [true, false], AcqMode::Sample);
    let x = wave(10002, 5);
    let (got, _) = export(&a, Record::new(Fmt::Single, 0, 31000, [&x, &[]], None), 0);
    check("SINGLE cut", &got, &rows(x.iter().copied()));
}

/// The scan reads 512 points of its own window, whatever window was written before (a pan, another reader). The window is
/// ZIP, 300 (max, min) pairs over the screen with the trigger at pair 150 (the user's h_pos does not move it: the scan setup is the default one).
/// The read ends after pair 256. CH1 flips between 0 and -1, so each minimum is negative: 256. CH2 is 0 but for one sample
/// of -100 at the trigger (inside: one negative, one glitch) and one at the end of the record (outside).
#[test]
fn phase_scan_reads_its_own_window() {
    for h_pos_ps in [0i64, 500_000_000] {
        let scan = phase::scan_setup(&Setup { h_pos_ps, ..Setup::default() });
        let acq = scan.acq();
        let n = acq.depth.samples() as usize;
        let ch1: Vec<i8> = (0..n).map(|k| -((k % 2) as i8)).collect();
        let mut ch2 = vec![0i8; n];
        (ch2[acq.derive().trig_sample as usize], ch2[n - 1]) = (-100, -100);
        let record = Record::new(
            Fmt::Dual,
            acq.derive().regs.ring_log2(),
            100,
            [&ch1, &ch2],
            Some((acq.derive().trig_sample as usize, 0)),
        );
        let mut b = RegFile::with(Take::held(vec![record], 0));
        b.set(regs::WIN_OFFSET, 123);
        b.set(regs::WIN_WORDS, 7);
        b.set(regs::ZIP_M1, 0);
        let readout = ReadOut::new();
        let mut claim = readout.claim(Holder::Scan).unwrap();
        let got = phase::measure(&mut b, &mut claim, &ScanWindow::of(&scan), 5, || {});
        assert_eq!(
            got,
            Some(phase::Record { lane_glitches: [0, 1], negative: [256, 1] }),
            "h_pos {h_pos_ps}"
        );
        assert_eq!(b.reads_of(addr::RECORD_FIFO), 512);
        assert_eq!(b.ops().last(), Some(&('w', addr::CMD_RELEASE)));
    }
}
