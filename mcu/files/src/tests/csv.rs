//! Host tests of the CSV save (csv::CsvIo): the fpgamap text, an old export replaced, the lend
//! refused / denied, a full drive, and the whole record (K32 / K64, many clusters). The harness is
//! the parent module's (`Ram`, `bus`, `file`, ...).
use super::*;
use scope_core::timebase::Tb;
use scope_core::window::{Mode, Window};

#[test]
fn csv_save_writes_the_fpgamap_text() {
    let setup = Setup::default();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    without(&mut d, "WAVE2.CSV");
    assert!(io.request(&mut b, readout(), &wanted(1, 0, Some(&setup)), &REC, 100).is_none());
    assert_eq!(io.percent(), Some(0));
    let mut rows = Vec::new();
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 110, 10, |io, _| {
        if io.percent().is_some() {
            rows = io.rows().to_vec(); // the last pass of the save sees every row read in
        }
    });
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Wave(1)));
    assert!(!rows.is_empty(), "rows read in");
    let csv = crate::csv_text::Csv { samples: &rows, ..io.text() };
    // the default setup reads a Zip window: one row per (max, min) pair = the pair's mean, rounded
    // half up
    assert_eq!(
        csv.samples,
        &window_rows(&setup)[..],
        "the rows = the window's samples of the record, pair means"
    );
    assert!(csv.len() > 0);
    assert_eq!(file(&mut d, "WAVE2.CSV").unwrap(), text(&csv));
    assert!(d.changed >= 2, "UNIT ATTENTION on open and at the end");
    assert_eq!(io.percent(), None);
}

/// A channel that is cut at the end of its range has no Pk-pk and no average, on the screen and in
/// the header of the file.
#[test]
fn a_cut_channel_has_no_levels_in_the_header() {
    use scope_core::meas_stream::{Rail, SignalLevels};
    let setup = Setup::default();
    let header = |max: i8| {
        let (n, min, top, base) = (1000, -10, 8, -8);
        let levels = SignalLevels {
            n,
            min,
            max,
            top,
            base,
            rest: None,
            sum: 0,
            sq: 0,
            tone: None,
            rail: Rail::HIGHEST,
        };
        let meas = scope_core::measure::Update::of(Some(levels), None, None, Default::default());
        let mut io = CsvIo::new();
        let of = Wanted { meas, ..wanted(1, 0, Some(&setup)) };
        assert!(io.request(&mut bus(), readout(), &of, &REC, 100).is_none());
        (io.text().pkpk_uv.is_some(), io.text().mean_uv.is_some())
    };
    assert_eq!((header(114), header(115)), ((true, true), (false, false)));
}

#[test]
fn csv_save_replaces_an_old_export() {
    let setup = Setup::default();
    let (mut b, mut d) = (bus(), ram());
    for _ in 0..2 {
        let mut io = CsvIo::new();
        assert!(io.request(&mut b, readout(), &wanted(2, 0, Some(&setup)), &REC, 0).is_none());
        let (o, _) = run(&mut io, &mut b, &mut d, &setup, 0, 10, |_, _| {});
        assert_eq!(o.note, FileResult::Saved);
    }
    assert!(file(&mut d, "WAVE3.CSV").is_some());
}

#[test]
fn lend_refused_past_the_deadline_is_busy_and_writes_nothing() {
    let setup = Setup::default();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    let image = d.d.clone();
    d.refuse = true;
    assert!(io.request(&mut b, readout(), &wanted(0, 0, Some(&setup)), &REC, 0).is_none());
    let (o, ms) = run(&mut io, &mut b, &mut d, &setup, 0, 100, |_, _| {});
    assert_eq!(o.note, FileResult::Busy);
    // first pass: rows read in; second pass: the first refused lend (ms 100)
    assert_eq!(ms, 100 + LEND_DEADLINE_MS);
    assert!(d.d == image, "no lend, no write");
}

#[test]
fn lend_refused_mid_file_removes_the_partial_file() {
    let setup = Setup::default();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    without(&mut d, "WAVE4.CSV");
    d.grants = Some(1); // the open; every cluster lend refused
    assert!(io.request(&mut b, readout(), &wanted(3, 0, Some(&setup)), &REC, 0).is_none());
    let mut removing = 0;
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 0, 100, |io, d| {
        if d.grants == Some(0) && io.percent().is_none() {
            // FileSave Remove (the lend deadline passed): the host lets go, the next pass removes
            // the file
            removing += 1;
            assert!(file(d, "WAVE4.CSV").is_some(), "the partial file until the granted lend");
            d.grants = None;
        }
    });
    assert_eq!(removing, 1);
    assert_eq!(o.note, FileResult::Busy);
    assert!(file(&mut d, "WAVE4.CSV").is_none(), "no partial WAVE4.CSV left");
}

#[test]
fn no_drive_no_data_ch_off_and_busy_claim() {
    let setup = Setup::default();
    let ro = readout();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    d.present = false;
    assert!(io.request(&mut b, ro, &wanted(0, 0, Some(&setup)), &REC, 0).is_none());
    // a second request while one runs: Busy at once, the running save untouched
    let busy = io.request(&mut b, ro, &wanted(5, 0, Some(&setup)), &REC, 5).expect("refused");
    assert_eq!((busy.note, busy.name), (FileResult::Busy, FileName::Wave(5)));
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 10, 10, |_, _| {});
    assert_eq!((o.note, o.name), (FileResult::NoDrive, FileName::Wave(0)));
    // no acquisition setup: No data at once (the claim given back: the next request claims)
    let o = io.request(&mut b, ro, &wanted(0, 0, None), &REC, 0).expect("at once");
    assert_eq!(o.note, FileResult::NoData);
    let mut off = Setup::default();
    off.ch[1].on = false;
    let o = io.request(&mut b, ro, &wanted(0, 1, Some(&off)), &REC, 0).expect("at once");
    assert_eq!(o.note, FileResult::ChannelOff);
    assert!(
        io.request(&mut b, ro, &wanted(0, 0, Some(&setup)), &REC, 0).is_none(),
        "the claim is free again"
    );
}

#[test]
fn a_directory_under_the_name_is_exists() {
    let setup = Setup::default();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    without(&mut d, "WAVE5.CSV");
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    v.mkdir(&mut d, &mut s, "", "WAVE5.CSV").unwrap();
    let changed = d.changed;
    assert!(io.request(&mut b, readout(), &wanted(4, 0, Some(&setup)), &REC, 0).is_none());
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 0, 10, |_, _| {});
    assert_eq!(o.note, FileResult::Exists);
    assert_eq!(d.changed, changed, "nothing written: no UNIT ATTENTION");
}

#[test]
fn a_full_drive_is_full_and_keeps_the_old_export() {
    let setup = Setup::default();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    without(&mut d, "WAVE7.CSV");
    let v = Volume::mount(&mut d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    // fill every free cluster: files of halving length until one cluster does not fit
    let (mut len, mut i) = (16u32 << 20, 0);
    while len >= SECTOR {
        let name = std::format!("FILL{i}.BIN");
        match v.create_len(&mut d, &mut s, "", &name, len) {
            Ok(_) => i += 1,
            Err(_) => len /= 2,
        }
    }
    let image = d.d.clone();
    assert!(io.request(&mut b, readout(), &wanted(6, 0, Some(&setup)), &REC, 0).is_none());
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 0, 10, |_, _| {});
    assert_eq!(o.note, FileResult::Full);
    assert!(d.d == image, "nothing written");
}

fn ramp(n: usize, seed: usize) -> Vec<i8> {
    let mut v: Vec<i8> = (0..n).map(|i| ((i * 7 + seed) % 256) as u8 as i8).collect();
    (v[1], v[n - 2]) = (-128, 127);
    v
}

const STOPPED_REC: RecordView = RecordView::STOPPED;

/// A held record of `depth` saved as WAVE<number+1>.CSV from channel `ch`: the file =
/// crate::csv_text text of the whole source lane over the save's own header, many clusters.
fn whole_record(depth: scope_core::acq::Depth, tb: Tb, dual: bool, ch: usize, number: u8) {
    use fpgamap::regs::status::{DONE_ANY, STOPPED};
    let mut setup = Setup { depth, tb, ..Setup::default() };
    setup.ch[1].on = dual;
    let n = setup.acq().depth.samples() as usize;
    let (a, b) = (ramp(n, 3), ramp(n, 101));
    // DUAL: the window is the whole ring from element 0 (trigger in the middle); SINGLE: the ring
    // is full, the window one sample shorter, so row k = sample k + lane (lane 0)
    let (fmt, rows, words) =
        if dual { (fpga_model::Fmt::Dual, n, n) } else { (fpga_model::Fmt::Single, n - 1, n / 2) };
    let lane = if ch == 0 { a[..rows].to_vec() } else { b[..rows].to_vec() };
    let record = fpga_model::Record::new(
        fmt,
        0,
        0,
        [&a, if dual { &b } else { &[] }],
        Some((n / 2 / if dual { 1 } else { 2 }, 0)),
    );
    let t = fpga_model::Take::held(vec![record], STOPPED | DONE_ANY);
    let mut bus = fpga_model::RegFile::with(t);
    let name = std::format!("WAVE{}.CSV", number + 1);
    let (mut d, mut io) = (ram(), CsvIo::new());
    without(&mut d, &name);
    assert!(
        io.request(&mut bus, readout(), &wanted(number, ch, Some(&setup)), &STOPPED_REC, 0)
            .is_none()
    );
    let header = io.text();
    let mut ms = 0;
    let o = loop {
        ms += 1;
        assert!(ms < 100_000, "the save never answered");
        if let Some(o) = io.poll(&mut bus, ms, &mut d, Some(&setup), &STOPPED_REC) {
            break o;
        }
    };
    assert_eq!((o.note, o.name), (FileResult::Saved, FileName::Wave(number)));
    let want = text(&crate::csv_text::Csv { samples: &lane, ..header });
    let got = file(&mut d, &name).unwrap();
    assert!(
        want.len() > 8 * SECTOR as usize,
        "{depth:?}: a many-cluster file ({} bytes)",
        want.len()
    );
    assert_eq!(got.len(), want.len(), "{depth:?}: file length = the text of every record sample");
    assert!(got == want, "{depth:?}: the clusters joined are the whole record's csv text");
    assert_eq!(bus.pops, words as u32, "{depth:?}: one pop per sample");
    let w = |reg| bus.writes_to(reg);
    use fpgamap::regs::addr::{CMD_RELEASE, CMD_REWINDOW, CMD_TAKE};
    assert_eq!(
        (w(CMD_TAKE), w(CMD_REWINDOW), w(CMD_RELEASE)),
        (1, 0, 1),
        "{depth:?}: one take, no re-window, one release"
    );
    assert_eq!(io.percent(), None);
    fsck_clean(&name, &d);
}

#[test]
fn csv_k32_held_record_is_saved_whole_over_many_clusters() {
    whole_record(scope_core::acq::Depth::K32, Tb::Us10, true, 1, 0);
}

#[test]
fn csv_k64_held_record_is_saved_whole_over_many_clusters() {
    whole_record(scope_core::acq::Depth::K64, Tb::Us50, false, 0, 1);
}

/// The outcome fields of the CSV save (saved, refused at once, ended without a drive), as in the
/// console SAVE lines (the fw file_lines tests pin the lines of the same fields).
#[test]
fn csv_save_reply_lines_recorded() {
    let setup = Setup::default();
    let ro = readout();
    let (mut b, mut d, mut io) = (bus(), ram(), CsvIo::new());
    without(&mut d, "WAVE2.CSV");
    assert!(io.request(&mut b, ro, &wanted(1, 0, Some(&setup)), &REC, 100).is_none());
    let busy = io.request(&mut b, ro, &wanted(5, 0, Some(&setup)), &REC, 105).expect("refused");
    assert_eq!(save_fields(&busy), "WAVE6.CSV Busy ms 0 bytes 0");
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 110, 10, |_, _| {});
    assert_eq!(save_fields(&o), "WAVE2.CSV Saved ms 30 bytes 3253");
    let o = io.request(&mut b, ro, &wanted(0, 0, None), &REC, 7).expect("at once");
    assert_eq!(save_fields(&o), "WAVE1.CSV No data ms 0 bytes 0");
    let mut off = Setup::default();
    off.ch[1].on = false;
    let o = io.request(&mut b, ro, &wanted(7, 1, Some(&off)), &REC, 9).expect("at once");
    assert_eq!(save_fields(&o), "WAVE8.CSV CH off ms 0 bytes 0");
    d.present = false;
    assert!(io.request(&mut b, ro, &wanted(0, 0, Some(&setup)), &REC, 1000).is_none());
    let (o, _) = run(&mut io, &mut b, &mut d, &setup, 1010, 10, |_, _| {});
    assert_eq!(save_fields(&o), "WAVE1.CSV No drive ms 20 bytes 0");
}

/// One Save CSV at `label` per div in Normal sweep on a model that holds the default setup's
/// record: running or held (the record view says stopped), the finished record unread or none yet.
/// The answer and the ms it took.
fn save_at(label: &str, held: bool, unread: bool) -> (FileResult, u32) {
    save_at_sweep(label, scope_core::acq::Sweep::Normal, held, unread)
}

/// `save_at` in the sweep `sweep` (Auto rolls from `ROLL_FROM_TB` on).
fn save_at_sweep(
    label: &str,
    sweep: scope_core::acq::Sweep,
    held: bool,
    unread: bool,
) -> (FileResult, u32) {
    let setup = Setup {
        tb: Tb::ALL.into_iter().find(|t| t.label() == label).unwrap(),
        sweep,
        ..Setup::default()
    };
    let acq = Setup::default().acq();
    let record = fpga_model::Record::new(
        fpga_model::Fmt::Dual,
        acq.derive().regs.ring_log2(),
        0,
        [&codes(), &codes()],
        Some((acq.derive().trig_sample as usize, 0)),
    );
    let mut take = fpga_model::Take::running();
    if unread {
        take.finish(record);
    }
    let mut b = fpga_model::RegFile::with(take);
    let rec = RecordView { stopped: held, ..REC };
    let (mut d, mut io) = (ram(), CsvIo::new());
    assert!(io.request(&mut b, readout(), &wanted(2, 0, Some(&setup)), &rec, 0).is_none());
    for ms in (0..).step_by(100).take(10_000) {
        if let Some(o) = io.poll(&mut b, ms, &mut d, Some(&setup), &rec) {
            return (o.note, ms);
        }
    }
    panic!("the save never answered");
}

/// A running record whose time is over the READY cap (10 s/div Normal: 160 s): a save waits
/// `READY_BASE_MS` for a finished record and ends StopFirst when none comes, instead of waiting out
/// the cap and ending NoData.
#[test]
fn a_running_slow_record_without_a_finished_one_ends_stop_first_after_the_base() {
    let (note, ms) = save_at("10s", false, false);
    assert_eq!(note, FileResult::StopFirst, "after {ms} ms");
    assert!(
        (scope_core::acq::READY_BASE_MS..scope_core::acq::READY_BASE_MS + 500).contains(&ms),
        "{ms} ms"
    );
}

#[test]
fn a_running_slow_record_with_a_finished_one_is_saved_at_once() {
    let (note, ms) = save_at("10s", false, true);
    assert_eq!(note, FileResult::Saved);
    assert!(ms < scope_core::acq::READY_BASE_MS, "{ms} ms");
}

#[test]
fn a_held_slow_record_is_saved_at_once() {
    let (note, ms) = save_at("10s", true, true);
    assert_eq!(note, FileResult::Saved);
    assert!(ms < scope_core::acq::READY_BASE_MS, "{ms} ms");
}

/// Below the cap the wait stays 3 s + one record time and the end stays NoData (5 ms/div).
#[test]
fn a_running_fast_record_without_a_finished_one_still_waits_its_deadline_and_ends_no_data() {
    let tb = Tb::Ms5;
    let deadline = Setup { tb, ..Setup::default() }.acq().ready_deadline_ms();
    assert_eq!(deadline, 3_000 + 80, "3 s and one 80 ms record");
    let (note, ms) = save_at("5.0ms", false, false);
    assert_eq!(note, FileResult::NoData);
    assert!((deadline..deadline + 500).contains(&ms), "{ms} ms of {deadline}");
    assert_eq!(save_at("5.0ms", false, true).0, FileResult::Saved);
}

#[test]
fn a_held_slow_record_without_a_finished_one_ends_no_data_at_its_deadline() {
    let (note, ms) = save_at("10s", true, false);
    assert_eq!(note, FileResult::NoData, "after {ms} ms");
    assert!(ms > scope_core::acq::READY_MAX_MS - 500, "{ms} ms");
}

/// A rolling record is not asked to stop first: with no finished record the save waits out the
/// deadline like a fast record does.
#[test]
fn a_rolling_slow_record_without_a_finished_one_ends_no_data_at_its_deadline() {
    let (note, ms) = save_at_sweep("10s", scope_core::acq::Sweep::Auto, false, false);
    assert_eq!(note, FileResult::NoData, "after {ms} ms");
    assert!(ms > scope_core::acq::READY_MAX_MS - 500, "{ms} ms");
}

/// The samples of the held K4 record `ramp` in the file saved with `setup` and the view `rec`, as
/// (first, one past the last). The record is written nowhere else in its ring.
fn saved_samples(setup: &Setup, rec: &RecordView) -> (i32, i32) {
    use fpgamap::regs::status::{DONE_ANY, STOPPED};
    let acq = setup.record_acq(rec.split);
    let d = acq.derive();
    let record = ramp(acq.depth.samples() as usize, 3);
    let trigger = d.trig_sample as usize;
    // on the HDS2202 one channel makes a DUAL record too
    let (fmt, other, trigger) = if setup.ch[1].on || is_hds2202() {
        (fpga_model::Fmt::Dual, &record[..], (trigger, 0))
    } else {
        (fpga_model::Fmt::Single, &[][..], (trigger / 2, (trigger % 2) as u8))
    };
    let held = fpga_model::Record::new(fmt, d.regs.ring_log2(), 0, [&record, other], Some(trigger));
    let mut bus = fpga_model::RegFile::with(fpga_model::Take::held(vec![held], STOPPED | DONE_ANY));
    let (mut d, mut io, mut rows) = (ram(), CsvIo::new(), Vec::new());
    assert!(io.request(&mut bus, readout(), &wanted(0, 0, Some(setup)), rec, 0).is_none());
    let header = io.text();
    let answer = (1..1000).find_map(|ms| {
        if io.percent().is_some() {
            rows = io.rows().to_vec();
        }
        io.poll(&mut bus, ms, &mut d, Some(setup), rec)
    });
    assert_eq!(answer.expect("an answer").note, FileResult::Saved);
    let csv = crate::csv_text::Csv { samples: &rows, ..header };
    assert_eq!(file(&mut d, "WAVE1.CSV").unwrap(), text(&csv));
    let near = scope_core::setup::display_window(setup, rec).first();
    let first = (near - 20).max(0) as usize;
    let at = (first..first + 40).find(|&at| record[at..].starts_with(&rows));
    let at = at.unwrap_or_else(|| panic!("{setup:?} {rec:?}: a row is no sample of the record"));
    (at as i32, (at + rows.len()) as i32)
}

/// A user stops, zooms in, pans to an end of the record and saves: the file must hold every sample
/// that lies inside the picture, wherever the trigger alignment places the trace, and no sample
/// that is not of the record.
#[test]
fn a_held_zoomed_record_is_saved_with_every_sample_of_its_picture() {
    use scope_core::trig_align::{HeldTrace, SPARE, nominal_skip};
    let mut cases = 0;
    let mut missing = Vec::new();
    for dual in [true, false] {
        let mut setup = Setup { tb: Tb::Us1, ..Setup::default() };
        setup.ch[1].on = dual;
        let acq = setup.record_acq(0);
        let depth = acq.depth.samples() as i32;
        for tb in Tb::ALL.into_iter().filter(|&tb| Window::view_fits(&acq, tb)) {
            let (last, first) = Window::pan_range_ps(&acq, tb);
            for h_pos_ps in [first, 0, last] {
                let setup = Setup { h_pos_ps, ..setup };
                let rec = RecordView { view: Some(tb), ..STOPPED_REC };
                let win = scope_core::setup::display_window(&setup, &rec);
                let Mode::Interp(ratio) = win.mode else { continue };
                cases += 1;
                let (from, to) = saved_samples(&setup, &rec);
                let written = scope_core::window::Samples::whole(depth as u32);
                let (r, points) = (i32::from(ratio), i32::from(win.win_len));
                // the samples between the first and the last point of the trace of a crossing
                let drawn = |found: u16| {
                    let end = Window::pan_end(&acq, tb, h_pos_ps);
                    let mut trace = HeldTrace { crossing: None, end };
                    let skip = i32::from(trace.skip(found, &win, &acq, written, ratio));
                    let before = win.first() - i32::from(SPARE);
                    let a = before + (skip + r - 1).div_euclid(r);
                    let b = before + (skip + points - 1).div_euclid(r) + 1;
                    (a.max(0), b.min(depth))
                };
                let nominal = drawn(nominal_skip(&win, ratio));
                let any = (0..=2 * SPARE * ratio).map(drawn);
                let (a, b) = any.reduce(|x, y| (x.0.min(y.0), x.1.max(y.1))).unwrap();
                if a < from || b > to {
                    missing.push(std::format!(
                        "dual {dual} {} h_pos {h_pos_ps} ps: file {from}..{to}, picture \
                         {nominal:?} without a crossing, {a}..{b} over all crossings",
                        tb.label()
                    ));
                }
            }
        }
    }
    assert!(cases >= 12, "{cases} zoomed pictures");
    assert!(missing.is_empty(), "of {cases}:\n{}", missing.join("\n"));
}
