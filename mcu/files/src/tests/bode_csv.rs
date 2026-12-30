//! Host tests of the Bode points export (bode_csv::BodeCsvIo): a 50-point sweep driven through
//! `Sweep::measured` and pushed into the Trend ring as the fw's bode_tick does (fw pass/acq.rs),
//! one gap point; the file against the points.
use super::*;
use crate::bode_csv::BodeCsvIo;
use crate::export::SHORT_ROW;
use scope_core::bode::{self, MAX_GAIN_MDB, Point, Step, Sweep, TREND_KIND};
use scope_core::hold::Hold;
use scope_core::tone::Gain::{self, AtMost, Measured};
use std::string::String;

/// The file of the export.
const NAME: &str = "BODE.CSV";
const HEADER_ROW: usize = "Frequency_Hz,Gain_dB,At_most\r\n".len();
const RATE_MILLI: u64 = 1_000_000_000;

/// The columns of `point` in the Trend ring.
fn plot(hold: &mut Hold, point: &Point) {
    for c in 0..point.cols {
        hold.trend_push(TREND_KIND, bode::ring_word(point.gain), point.first && c == 0);
    }
}

/// Runs a sweep (Start 100 Hz, Stop 100 kHz, `points_opt` = the Points option) to its end: point 10
/// never finds its tone (a gap), point k >= 11 reads -k x 100 mdB, the others +0.5 dB. The ring is
/// filled as fw pass/acq.rs bode_tick does.
fn swept(points_opt: u8, stop_after: Option<u16>) -> (Sweep, Box<Hold>) {
    let mut hold = Box::new(Hold::new());
    hold.set_trend_owner(true);
    let mut sw = Sweep::new();
    sw.start((100, 100_000), points_opt, 5_000_000);
    let mut k = 0u16;
    while sw.active() {
        if stop_after == Some(k) {
            sw.stop();
            break;
        }
        let want = Some(bode::step_of(sw.point_uhz(), RATE_MILLI));
        let (steps, gain) = if k == 10 {
            ([None, None], None)
        } else {
            ([want, want], Some(Measured(if k < 10 { 500 } else { -i32::from(k) * 100 })))
        };
        if let Step::Point { point, .. } = sw.measured(steps, RATE_MILLI, gain) {
            plot(&mut hold, &point);
            k += 1;
        }
    }
    (sw, hold)
}

fn export(io: &mut BodeCsvIo, d: &mut Ram, sw: &Sweep, hold: &Hold, mut ms: u32) -> Outcome {
    for _ in 0..200 {
        if let Some(o) = io.poll(d, hold, sw, ms) {
            return o;
        }
        ms += 1;
    }
    panic!("the export did not end");
}

/// 50 points: header + 50 fixed-width lines, the frequencies rise from 100 Hz to 100 kHz, the gains
/// are the pushed ones (3 decimals), the gap point has an empty gain field.
#[test]
fn export_writes_one_line_per_point_and_an_empty_gain_for_a_gap() {
    let (sw, hold) = swept(0, None);
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&sw, &hold, 100).is_none());
    let o = export(&mut io, &mut d, &sw, &hold, 110);
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Bode));
    let f = file(&mut d, NAME).unwrap();
    assert_eq!(f.len(), HEADER_ROW + 50 * SHORT_ROW);
    let text = std::str::from_utf8(&f).unwrap();
    let lines: Vec<&str> = text.split_inclusive("\r\n").collect();
    assert_eq!(lines.len(), 51);
    assert!(lines[1..].iter().all(|l| l.len() == SHORT_ROW), "fixed width, CRLF ended");
    super::no_blank_at_a_cell_end(lines[0]);
    assert_eq!(lines[0], "Frequency_Hz,Gain_dB,At_most\r\n");
    let rows: Vec<(f64, &str)> = lines[1..]
        .iter()
        .map(|l| {
            let [h, g, ""] = *l.trim_end().split(',').collect::<Vec<_>>() else { panic!("{l}") };
            (h.trim().parse().unwrap(), g.trim())
        })
        .collect();
    assert_eq!(rows[0], (100.0, "0.500"));
    assert!((rows[49].0 - 100_000.0).abs() < 1e-6);
    assert!(rows.windows(2).all(|w| w[0].0 < w[1].0), "frequencies rise");
    assert_eq!(rows[9].1, "0.500");
    assert_eq!(rows[10].1, "", "the gap point: empty gain field");
    assert_eq!(rows[11].1, "-1.100");
    assert_eq!(rows[30].1, "-3.000");
    for l in [lines[1], lines[11], lines[12]] {
        std::eprintln!("BODE.CSV sample: {:?}", l.trim_end());
    }
}

/// The whole BODE.CSV of a sweep stopped after 7 points: a gap is an empty gain field, a point
/// below the floor its bound with `<` in the last field (without it the bound reads as a measured
/// gain), the gains outside the plot's range (-56 .. +16 dB) are written as measured; the plot
/// shows them at its edges and nothing in the columns of the gap.
#[test]
fn every_gain_is_written_a_bound_is_marked_and_only_a_gap_is_empty() {
    let gains = [
        Some(Measured(-60_000)),
        Some(Measured(-73_250)),
        None,
        Some(Measured(34_125)),
        Some(AtMost(-41_584)),
        Some(Measured(20_000)),
        Some(Measured(-59_999)),
    ];
    let mut hold = Box::new(Hold::new());
    hold.set_trend_owner(true);
    let mut sw = Sweep::new();
    sw.start((100, 100_000), 0, 0); // 50 points
    for gain in gains {
        let want = Some(bode::step_of(sw.point_uhz(), RATE_MILLI));
        let steps = if gain.is_some() { [want, want] } else { [None, None] };
        let point = (0..bode::GIVE_UP).find_map(|_| match sw.measured(steps, RATE_MILLI, gain) {
            Step::Point { point, .. } => Some(point),
            Step::Wait => None,
        });
        let point = point.expect("a point or a gap");
        plot(&mut hold, &point);
    }
    hold.set_trend_range(Some(bode::PLOT_MDB));
    sw.stop();
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&sw, &hold, 0).is_none());
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 1).note, FileResult::Saved);
    // 30 columns and CRLF a line; Hz = 100 x 1000^(k / 49), cut to mHz
    let want = "\
Frequency_Hz,Gain_dB,At_most\r
     100.000,  -60.000,       \r
     115.139,  -73.250,       \r
     132.571,,                \r
     152.641,   34.125,       \r
     175.751,  -41.584,<      \r
     202.358,   20.000,       \r
     232.995,  -59.999,       \r
";
    assert_eq!(std::str::from_utf8(&file(&mut d, NAME).unwrap()).unwrap(), want);
    // the plot: 6 columns a point from the left edge, the rows of the gains clamped to the plot's
    // range
    let mut lane = [scope_core::spans::Span { top: 0, bottom: 0 }; scope_core::spans::SPAN_COLS];
    hold.draw_trend(&mut lane);
    let rows: Vec<Option<i8>> = lane[..6 * gains.len()]
        .chunks(6)
        .map(|point| (!point.iter().all(|s| s.is_empty())).then_some(point[1].top))
        .collect();
    assert_eq!(rows, [Some(-90), Some(-90), None, Some(90), Some(-54), Some(90), Some(-90)]);
}

/// The longest rows: eight digits of Hz (up to the highest frequency of a sweep) and the largest
/// gains of both signs the ring can hold. No digit of them is cut.
#[test]
fn the_longest_frequency_and_gain_of_either_sign_are_written_whole() {
    const RATE: u64 = 250_000_000_000;
    const GAINS: [(Gain, &str); 2] =
        [(AtMost(-MAX_GAIN_MDB), "-1073741.823,<"), (Measured(MAX_GAIN_MDB), "1073741.823,")];
    let mut hold = Box::new(Hold::new());
    hold.set_trend_owner(true);
    let mut sw = Sweep::new();
    sw.start((10_000_000, bode::MAX_HZ), 0, 0); // 50 points
    let mut want = String::from("Frequency_Hz,Gain_dB,At_most\r\n");
    let mut longest = 0;
    for k in 0..50 {
        let (gain, text) = GAINS[(k + 1) % 2];
        let milli = sw.point_uhz() / 1000;
        let row = std::format!("{}.{:03},{text}", milli / 1000, milli % 1000);
        longest = longest.max(row.len());
        want += &std::format!("{row:<30}\r\n");
        let steps = [Some(bode::step_of(sw.point_uhz(), RATE)); 2];
        let point = (0..bode::GIVE_UP).find_map(|_| match sw.measured(steps, RATE, Some(gain)) {
            Step::Point { point, .. } => Some(point),
            Step::Wait => None,
        });
        let point = point.expect("a point");
        plot(&mut hold, &point);
    }
    assert!(want.ends_with("\r\n25000000.000,-1073741.823,<   \r\n"), "{want}");
    assert_eq!(longest, 27, "of the 30 bytes before CRLF");
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&sw, &hold, 0).is_none());
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 1).note, FileResult::Saved);
    assert_eq!(String::from_utf8(file(&mut d, NAME).unwrap()).unwrap(), want);
}

/// A stopped sweep exports the points it has; 300 points = 301 lines (several clusters); no sweep /
/// a running one / a new Go during the export end with "No data"; a second request while it runs is
/// "Busy".
#[test]
fn partial_sweeps_refusals_and_a_restart_during_the_export() {
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    let (sw, hold) = swept(0, Some(20));
    assert_eq!(sw.done_points(), 20);
    assert!(io.request(&sw, &hold, 0).is_none());
    assert_eq!(io.request(&sw, &hold, 1).unwrap().note, FileResult::Busy);
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 5).note, FileResult::Saved);
    assert_eq!(file(&mut d, NAME).unwrap().len(), HEADER_ROW + 20 * SHORT_ROW);
    let (sw, hold) = swept(3, None);
    assert!(io.request(&sw, &hold, 100).is_none());
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 110).note, FileResult::Saved);
    assert_eq!(file(&mut d, NAME).unwrap().len(), HEADER_ROW + 300 * SHORT_ROW);
    assert!(
        std::str::from_utf8(&file(&mut d, NAME).unwrap())
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .starts_with("  100000.000,")
    );
    // no sweep yet / running
    let (none, h0) = (Sweep::new(), Box::new(Hold::new()));
    assert_eq!(io.request(&none, &h0, 200).unwrap().note, FileResult::NoData);
    let mut running = Sweep::new();
    running.start((100, 100_000), 0, 0);
    assert_eq!(io.request(&running, &hold, 201).unwrap().note, FileResult::NoData);
    // a new Go while the export runs
    assert!(io.request(&sw, &hold, 300).is_none());
    assert!(io.poll(&mut d, &hold, &sw, 301).is_none());
    assert_eq!(export(&mut io, &mut d, &running, &hold, 302).note, FileResult::NoData);
    assert!(io.idle() && io.percent().is_none());
}

/// The BODE.CSV export of 301 points (3 clusters) replacing an earlier 21-point export (1 cluster =
/// a new chain, `old` freed in the Free step), `passes` passes in (1 = the next one is Free, 2 =
/// the first Write), then the USB host changes the drive (`host`, given the first cluster of
/// `old`): the next pass must end with "Error" and write nothing: the image is byte-equal to what
/// the host left.
fn host_changes_mid_save(passes: usize, host: impl FnOnce(&mut Ram, u16)) {
    let (sw0, hold0) = swept(0, Some(20));
    let (sw, hold) = swept(3, None);
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&sw0, &hold0, 0).is_none());
    assert_eq!(export(&mut io, &mut d, &sw0, &hold0, 1).note, FileResult::Saved);
    let old = Volume::mount(&mut d).unwrap().lookup(&mut d, NAME).unwrap().unwrap().cluster;
    assert!(io.request(&sw, &hold, 100).is_none());
    for k in 0..passes {
        assert!(io.poll(&mut d, &hold, &sw, 101 + k as u32).is_none());
    }
    host(&mut d, old);
    let image = d.d.clone();
    let o = export(&mut io, &mut d, &sw, &hold, 200);
    assert_eq!((o.note, o.name), (FileResult::WriteError, FileName::Bode));
    assert!(io.idle());
    assert!(d.d == image, "the save wrote to the host's drive");
}

/// The host's own file `name` of `len` bytes (a plain file, content = `fill`).
fn host_file(d: &mut Ram, name: &str, len: u32, fill: u8) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    without(d, name);
    let e = v.create_len(d, &mut s, "", name, len).unwrap();
    for c in 0..len.div_ceil(SECTOR) {
        v.write_block(d, "", &e, c, &[fill; fat::SECTOR]).unwrap();
    }
}

/// A write that fails because the host changed the drive removes only this save's own file:
/// the host replaced BODE.CSV (a file of its own under the name stays), or reformatted and wrote a
/// BODE.CSV (same).
#[test]
fn a_failed_write_never_removes_the_hosts_file() {
    host_changes_mid_save(2, |d, _| host_file(d, NAME, 5_000, 0xA5));
    host_changes_mid_save(2, |d, _| {
        d.d = crate::test_drive::drive();
        host_file(d, NAME, 9_000, 0x5A);
    });
}

/// In the Free step `old` is freed only while this save's file is still on the drive. The host
/// reformatted (the same geometry) and its files took the clusters of `old`; the host deleted the
/// file and wrote its own BODE.CSV; the host replaced the file with one that reuses its slot. No
/// live cluster is freed, nothing is written.
#[test]
fn the_free_step_frees_no_live_cluster_after_a_host_change() {
    host_changes_mid_save(1, |d, old| {
        d.d = crate::test_drive::drive();
        host_file(d, "HOST.BIN", 8 * SECTOR, 0x3C);
        let v = Volume::mount(d).unwrap();
        let host = v.lookup(d, "HOST.BIN").unwrap().unwrap();
        assert!((host.cluster..host.cluster + 8).contains(&old), "the host file holds `old`");
    });
    host_changes_mid_save(1, |d, _| host_file(d, NAME, 5_000, 0xA5));
    host_changes_mid_save(1, |d, _| {
        d.d = crate::test_drive::drive();
        host_file(d, NAME, 9_000, 0x5A);
    });
}

/// A refused request (an export runs: "Busy") leaves the running export as it was: its start time
/// (the save deadline and the outcome's ms), its lend deadline, its name and step.
#[test]
fn a_refused_request_leaves_the_running_export_as_it_was() {
    let (sw, hold) = swept(3, None);
    // the lend deadline: refused lends since ms 110; the second request at 2_000 must not restart
    // it
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    d.refuse = true;
    assert!(io.request(&sw, &hold, 100).is_none());
    assert!(io.poll(&mut d, &hold, &sw, 110).is_none());
    let r = io.request(&sw, &hold, 2_000).unwrap();
    assert_eq!((r.note, r.name, r.ms), (FileResult::Busy, FileName::Bode, 0));
    assert!(io.poll(&mut d, &hold, &sw, 3_109).is_none());
    let o = io.poll(&mut d, &hold, &sw, 110 + LEND_DEADLINE_MS).unwrap();
    assert_eq!(
        (o.note, o.name, o.ms),
        (FileResult::Busy, FileName::Bode, 110 + LEND_DEADLINE_MS - 100),
        "the first request's start time"
    );
    // the save deadline: a request just before it must not restart it
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    assert!(io.request(&sw, &hold, 100).is_none());
    assert!(io.poll(&mut d, &hold, &sw, 101).is_none());
    assert!(io.poll(&mut d, &hold, &sw, 102).is_none());
    let late = 100 + crate::SAVE_DEADLINE_MS;
    assert_eq!(io.request(&sw, &hold, late - 1).unwrap().note, FileResult::Busy);
    assert!(!io.idle());
    let o = io.poll(&mut d, &hold, &sw, late).expect("the save deadline of the first request");
    assert_eq!((o.note, o.ms), (FileResult::Busy, crate::SAVE_DEADLINE_MS));
    assert!(io.idle());
}
