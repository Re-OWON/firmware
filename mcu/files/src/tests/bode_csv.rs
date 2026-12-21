//! Host tests of the Bode points export (bode_csv::BodeCsvIo): a 50-point sweep driven through `Sweep::measured` and
//! pushed into the Trend ring as the fw's bode_tick does (fw pass/acq.rs), one gap point; the file against the points.
use super::*;
use crate::bode_csv::{BodeCsvIo, NAME, ROW};
use fpgamap::bode::{self, Step, Sweep, TREND_KIND};
use fpgamap::hold::Hold;

const RATE_MILLI: u64 = 1_000_000_000;

/// Runs a sweep (Start 100 Hz, Stop 100 kHz, `points_opt` = the Points option) to its end: point 10 never finds its tone
/// (a gap), point k >= 11 reads -k x 100 mdB, the others +0.5 dB. The ring is filled as fw pass/acq.rs bode_tick does.
fn swept(points_opt: u8, stop_after: Option<u16>) -> (Sweep, Box<Hold>) {
    let mut hold = Box::new(Hold::new());
    hold.set_trend_owner(true);
    let mut sw = Sweep::new();
    assert!(sw.start([1, 2, points_opt], 5_000_000).is_some());
    let mut k = 0u16;
    while sw.active() {
        if stop_after == Some(k) {
            sw.stop();
            break;
        }
        let want = Some(bode::step_of(sw.point_uhz(), RATE_MILLI));
        let (steps, gain) = if k == 10 { ([None, None], None) } else { ([want, want], Some(if k < 10 { 500 } else { -(k as i32) * 100 })) };
        if let Step::Point { point, .. } = sw.measured(steps, RATE_MILLI, gain) {
            for c in 0..point.cols {
                hold.trend_push(TREND_KIND, point.value, point.first && c == 0);
            }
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

/// 50 points: header + 50 fixed-width lines, the frequencies rise from 100 Hz to 100 kHz, the gains are the pushed ones
/// (3 decimals), the gap point has an empty gain field.
#[test]
fn export_writes_one_line_per_point_and_an_empty_gain_for_a_gap() {
    let (sw, hold) = swept(0, None);
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    without(&mut d, NAME);
    assert!(io.request(&sw, &hold, 100).is_none());
    let o = export(&mut io, &mut d, &sw, &hold, 110);
    assert_eq!((o.note, o.name), ("Saved", NAME));
    let f = file(&mut d, NAME).unwrap();
    assert_eq!(f.len(), 51 * ROW);
    let text = std::str::from_utf8(&f).unwrap();
    let lines: Vec<&str> = text.split_inclusive("\r\n").collect();
    assert_eq!(lines.len(), 51);
    assert!(lines.iter().all(|l| l.len() == ROW), "fixed width, CRLF ended");
    assert_eq!(lines[0].trim_end(), "Frequency_Hz,Gain_dB");
    let rows: Vec<(f64, &str)> = lines[1..].iter().map(|l| { let (h, g) = l.trim_end().split_once(',').unwrap(); (h.trim().parse().unwrap(), g.trim()) }).collect();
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

/// A stopped sweep exports the points it has; 300 points = 301 lines (several clusters); no sweep / a running one /
/// a new Go during the export end with "No data"; a second request while it runs is "Busy".
#[test]
fn partial_sweeps_refusals_and_a_restart_during_the_export() {
    let (mut d, mut io) = (ram(), BodeCsvIo::new());
    let (sw, hold) = swept(0, Some(20));
    assert_eq!(sw.done_points(), 20);
    assert!(io.request(&sw, &hold, 0).is_none());
    assert_eq!(io.request(&sw, &hold, 1).unwrap().note, "Busy");
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 5).note, "Saved");
    assert_eq!(file(&mut d, NAME).unwrap().len(), 21 * ROW);
    let (sw, hold) = swept(3, None);
    assert!(io.request(&sw, &hold, 100).is_none());
    assert_eq!(export(&mut io, &mut d, &sw, &hold, 110).note, "Saved");
    assert_eq!(file(&mut d, NAME).unwrap().len(), 301 * ROW);
    assert!(std::str::from_utf8(&file(&mut d, NAME).unwrap()).unwrap().lines().last().unwrap().starts_with("  100000.000,"));
    // no sweep yet / running
    let (none, h0) = (Sweep::new(), Box::new(Hold::new()));
    assert_eq!(io.request(&none, &h0, 200).unwrap().note, "No data");
    let mut running = Sweep::new();
    running.start([1, 2, 0], 0);
    assert_eq!(io.request(&running, &hold, 201).unwrap().note, "No data");
    // a new Go while the export runs
    assert!(io.request(&sw, &hold, 300).is_none());
    assert!(io.poll(&mut d, &hold, &sw, 301).is_none());
    assert_eq!(export(&mut io, &mut d, &running, &hold, 302).note, "No data");
    assert!(io.idle() && io.percent().is_none());
}
