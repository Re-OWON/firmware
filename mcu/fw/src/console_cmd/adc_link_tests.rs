//! The firmware of a link board (`docs/developer/50-lvds-board.md`) from its start on: the
//! fw's own passes over the model of the link to the ADC. A user would meet a fault here as a trace
//! that shows no samples, as a dead scope without a word, or as a record in STOP that is gone.
//! Run: `HDS_BOARD=hds2102_ls cargo test -p hds307s-fw adc_link -- --ignored`, and with hds2202_ls.
use super::capture_list::Capture;
use super::host_harness::{AdcLink, Harness, PASS_MS, drive_with};
use app::command::Command;
use fpga_model::adc_link::{Adc, LinkModel};
use fpgamap::adc_side::lvds::{STARTS_MAX, UP_GOOD_MS};
use fpgamap::regs::MAP_REV_V3;
use fpgamap::regs::image_kind::BOARD_CODE;
use fpgamap::regs::link_rows::link_status;
use scope_core::spans::EMPTY;
use std::format;

/// The board of the build is the one of the model.
fn boot(adc: Adc) -> Harness {
    assert_ne!(BOARD_CODE, 0, "build with HDS_BOARD=hds2102_ls");
    let mut h = Harness::boot_changed(drive_with(&[]), None, MAP_REV_V3, |hw| {
        let fpga = hw.fpga.ungated();
        fpga.2 = Some(Capture::new());
        fpga.3 = Some(AdcLink::new(adc));
    });
    h.attach();
    h
}

fn link(h: &mut Harness) -> &mut LinkModel {
    &mut h.s.hw.fpga.ungated().3.as_mut().expect("the board of the harness").model
}

fn up(h: &Harness) -> bool {
    use fpgamap::adc_side::AdcSide;
    h.s.acq.acquire.fw.adc.down().is_none()
}

/// The glass shows a trace.
fn trace(h: &Harness) -> bool {
    h.s.acq.take_run.shown_spans().iter().flatten().any(|&span| span != EMPTY)
}

/// The scope acquires and draws.
fn runs(h: &Harness) -> bool {
    up(h) && h.s.acq.app.acq_setup().is_some() && trace(h)
}

/// Neither an acquisition nor a trace.
fn dark(h: &Harness) -> bool {
    !up(h) && h.s.acq.app.acq_setup().is_none() && !trace(h)
}

/// A start of the ADC with all its pauses.
const START_MS: u32 = 3_000;
/// `STARTS_MAX` starts whose lanes are out of step; longer, and a user takes the scope for dead.
/// The note comes after 6073 ms on hds2102_ls and after 6273 ms on hds2202_ls, which sends the words
/// of its clock chip before the starts.
const ALL_STARTS_MS: u32 = 6_300;

/// Passes until `there`, at most `limit_ms`.
fn until(h: &mut Harness, limit_ms: u32, there: impl Fn(&Harness) -> bool) {
    let end_ms = h.ms + limit_ms;
    while !there(h) {
        assert!(h.ms < end_ms, "not there after {limit_ms} ms");
        h.passes(1);
    }
}

const NO_NOTE: &str = "NOTE - -\r\n";
const NO_CLOCK: &str = "NOTE - ADC sends no clock\r\n";
const OUT_OF_STEP: &str = "NOTE - ADC data out of step\r\n";
const CANCELLED: &str = "NOTE Cancel Self-cal cancelled\r\n";
const KEEPS_FAILING: &str = "NOTE - ADC link keeps failing\r\n";

/// A scope that runs on a good link, without a note.
fn running() -> Harness {
    let mut h = boot(Adc::Good);
    h.line("KEY F1"); // the note about the drive of the harness goes
    until(&mut h, START_MS, runs);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
    h
}

/// The link is lost and the main pass has seen it.
fn lose(h: &mut Harness) {
    link(h).lost = link_status::SLIP;
    h.passes(1);
    assert!(!up(h));
}

#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn the_scope_runs_by_itself_once_the_link_is_up() {
    let mut h = boot(Adc::Good);
    h.line("KEY F1");
    while !up(&h) {
        assert!(dark(&h), "at {} ms", h.ms);
        assert_eq!(h.line("NOTE?"), NO_NOTE);
        assert!(h.ms < START_MS, "the link does not come up");
    }
    until(&mut h, 200, runs);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
    assert_eq!(link(&mut h).pattern, [false; 2]);
}

#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn an_adc_without_a_clock_is_told_and_run_tells_it_again() {
    let mut h = boot(Adc::NoClock);
    h.passes(START_MS / PASS_MS);
    assert_eq!(h.line("NOTE?"), NO_CLOCK);
    h.line("KEY F1");
    assert_eq!(h.line("NOTE?"), NO_NOTE);
    assert!(dark(&h));
    h.line("KEY RUNSTOP");
    assert_eq!(h.line("NOTE?"), NO_CLOCK);
    assert!(dark(&h));
}

/// A user who has mended the ADC presses RUN, without a power cycle.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn run_without_a_record_starts_the_link_again() {
    let mut h = boot(Adc::NoClock);
    h.passes(START_MS / PASS_MS);
    link(&mut h).adc = Adc::Good;
    h.passes(START_MS / PASS_MS);
    assert!(dark(&h));
    h.line("KEY RUNSTOP");
    until(&mut h, START_MS, runs);
}

/// The record a user stopped to look at outlives the link and every RUN; RUN says why nothing runs
/// and starts the link again, and with a good ADC the next RUN runs.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_loss_in_stop_leaves_the_record_and_run_starts_the_link_again() {
    let mut h = running();
    h.line("KEY RUNSTOP");
    let held = *h.s.acq.take_run.shown_spans();
    let is_held =
        |h: &Harness| h.s.acq.app.acq_setup().is_some() && *h.s.acq.take_run.shown_spans() == held;
    link(&mut h).adc = Adc::NoClock;
    lose(&mut h);
    h.passes(START_MS / PASS_MS);
    assert!(is_held(&h));
    assert_eq!(h.line("NOTE?"), NO_NOTE);
    h.line("KEY RUNSTOP");
    assert_eq!(h.line("NOTE?"), NO_CLOCK);
    h.passes(START_MS / PASS_MS);
    assert!(is_held(&h) && !up(&h));
    link(&mut h).adc = Adc::Good;
    h.line("KEY RUNSTOP");
    assert_eq!(h.line("NOTE?"), NO_CLOCK);
    until(&mut h, START_MS, up);
    h.passes(50);
    assert!(is_held(&h));
    let records = h.s.acq.acquire.engine.record().gen;
    h.line("KEY RUNSTOP");
    h.passes(50);
    assert!(runs(&h) && h.s.acq.acquire.engine.record().gen != records);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
}

/// The link comes back while the scope is stopped: nothing changes until RUN, which runs.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_loss_in_stop_that_mends_itself_is_not_seen() {
    let mut h = running();
    h.line("KEY RUNSTOP");
    let held = *h.s.acq.take_run.shown_spans();
    lose(&mut h);
    until(&mut h, START_MS, |h| {
        assert!(h.s.acq.app.acq_setup().is_some() && *h.s.acq.take_run.shown_spans() == held);
        up(h)
    });
    h.passes(50);
    assert!(*h.s.acq.take_run.shown_spans() == held);
    let records = h.s.acq.acquire.engine.record().gen;
    h.line("KEY RUNSTOP");
    h.passes(50);
    assert!(runs(&h) && h.s.acq.acquire.engine.record().gen != records);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
}

#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_late_loss_while_running_takes_the_trace_until_the_link_is_back() {
    let mut h = running();
    h.passes(UP_GOOD_MS / PASS_MS);
    lose(&mut h);
    h.passes(2);
    assert!(dark(&h));
    assert_eq!(h.line("NOTE?"), NO_NOTE);
    until(&mut h, START_MS, runs);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
}

#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn without_a_good_delay_a_note_comes_after_every_delay_and_keys_work_meanwhile() {
    let mut h = boot(Adc::DelayWindow { good: 0 });
    h.line("KEY F1");
    let mut note = h.line("NOTE?");
    while note == NO_NOTE {
        assert!(dark(&h) && h.ms < ALL_STARTS_MS, "no note after {} ms", h.ms);
        // a key takes the note away: none in the last start
        if link(&mut h).releases < STARTS_MAX {
            let menu = h.line("SETUP2?");
            h.line("KEY CH1");
            assert_ne!(h.line("SETUP2?"), menu, "the key at {} ms does nothing", h.ms);
        }
        note = h.line("NOTE?");
    }
    assert_eq!(note, OUT_OF_STEP);
    h.passes(START_MS / PASS_MS);
    assert!(dark(&h) && link(&mut h).releases == STARTS_MAX);
    assert!(h.line("FPGA?").ends_with("\r\nFPGA ADC delay 0\r\n"));
}

/// The report of a tester names the delay his image needs.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_delay_found_later_gives_a_trace_and_is_told() {
    for (delay, starts) in [(0, 1), (3, 7), (7, 8)] {
        let mut h = boot(Adc::DelayWindow { good: 1 << delay });
        until(&mut h, ALL_STARTS_MS, runs);
        assert_eq!(link(&mut h).releases, starts);
        let answer = h.line("FPGA?");
        assert!(answer.ends_with(&format!("\r\nFPGA ADC delay {delay}\r\n")));
        assert_eq!(answer.lines().count(), 2, "{answer:?}");
    }
}

/// Left out after its loss, the one good delay of an image would leave the user without a trace.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn the_only_good_delay_is_tried_again_after_an_early_loss() {
    let mut h = boot(Adc::DelayWindow { good: 1 << 0 });
    h.line("KEY F1");
    until(&mut h, START_MS, runs);
    lose(&mut h);
    until(&mut h, ALL_STARTS_MS, runs);
    assert_eq!((link(&mut h).releases, h.line("NOTE?").as_str()), (STARTS_MAX, NO_NOTE));
    assert!(h.line("FPGA?").ends_with("\r\nFPGA ADC delay 0\r\n"));
}

#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn early_losses_end_in_a_note() {
    let mut h = running();
    for _ in 1..STARTS_MAX {
        lose(&mut h);
        assert_eq!(h.line("NOTE?"), NO_NOTE);
        until(&mut h, START_MS, runs);
    }
    lose(&mut h);
    assert_eq!(h.line("NOTE?"), KEEPS_FAILING);
    h.passes(START_MS / PASS_MS);
    assert!(dark(&h) && link(&mut h).releases == STARTS_MAX);
}

/// Values measured without samples must not become the calibration.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_loss_during_self_cal_cancels_it_and_stores_nothing() {
    let mut h = running();
    let stored = h.s.files.saver.saved.selfcal;
    let ms = h.ms;
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    assert!(app.selfcal_begin(&mut ports, ms).is_ok());
    h.passes(20);
    assert!(h.s.acq.app.selfcal().active());
    lose(&mut h);
    assert!(!h.s.acq.app.selfcal().active());
    assert_eq!(h.line("NOTE?"), CANCELLED);
    until(&mut h, START_MS, runs);
    h.passes(300);
    assert!(h.s.files.saver.saved.selfcal == stored && !h.s.acq.app.selfcal().active());
}

/// One ADC half samples a channel alone: a gain out of the noise, stored as the ratio of the
/// halves, would draw a flat line as a zigzag, now and after every start.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn the_gain_of_the_adc_halves_is_not_measured() {
    use scope_core::gen_settings::Field;
    let mut h = running();
    let ms = h.ms;
    h.s.files.saver.update(ms, |s| s.half_gain = [16_094, 0]);
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    let mut sine = *app.gen_settings();
    sine.on = true;
    sine.set(Field::Freq, scope_core::half_gain::TONE_UHZ as i64);
    assert_eq!(app.apply(Command::Gen(sine), &mut ports), Ok(true));
    let before = (h.s.files.saver.saved, h.s.acq.acquire.correction());
    for ch2 in ["ON", "OFF"] {
        h.line(&format!(":CH2:DISP {ch2}"));
        until(&mut h, 500, runs);
        for ch in 1..=2 {
            let reply = h.line(&format!("SCAL GAIN {ch}"));
            assert_eq!(reply, "ERR SCAL GAIN: one ADC half per channel, nothing to match\r\n");
            assert!(!h.s.acq.app.selfcal().active() && runs(&h));
        }
    }
    let after = (h.s.files.saver.saved, h.s.acq.acquire.correction());
    assert!(after.0.half_gain == before.0.half_gain && after.0.selfcal == before.0.selfcal);
    assert!(after.1 == before.1);
}

/// A new FPGA image leaves the ADC without power and clock: it must be started again.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn a_reload_starts_the_link_again() {
    let mut h = running();
    drivers::nor_host::HostSpi::Configuration.load(crate::start_image_tests::slot_a(1));
    h.line("RELOAD");
    assert_eq!(h.s.hw.fpga.ungated().1.loads, 1);
    assert!(dark(&h));
    until(&mut h, START_MS, runs);
    assert_eq!(link(&mut h).releases, 2);
    assert_eq!(h.line("NOTE?"), NO_NOTE);
}

/// Each range of a channel has its own trim in the ADC: with the one of another range, or of the
/// other channel, the scope shows a wrong voltage.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn the_adc_has_the_trim_of_the_range_each_channel_shows() {
    use crate::acquire::generator::{MADE_UP_MASTER, MASTER};
    use scope_core::fe::{RANGE_INDICES, gain_cells};
    const FIRST_CELL: usize = 0x46A - scope_core::fe::MASTER_SHIFT;
    let mut record = *MADE_UP_MASTER;
    for (trim, cell) in (0u16..).zip(record[FIRST_CELL..][..4 * RANGE_INDICES].chunks_mut(2)) {
        cell.copy_from_slice(&(3 * trim).to_le_bytes());
    }
    MASTER.with(|m| m.set(Box::leak(Box::new(record))));

    /// The trims that went out since the last call, by the first gain word of each half.
    fn sent(h: &mut Harness) -> Vec<(char, u16)> {
        let log = std::mem::take(&mut link(h).log);
        let first_word = |&(_, word): &(char, u32)| word >> 16 == 0x02;
        log.into_iter().filter(first_word).map(|(half, word)| (half, word as u16 & 0x7F)).collect()
    }
    let cells = |h: &Harness| {
        let setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
        gain_cells(&record, [setup.ch[0].range, setup.ch[1].range])
    };

    let mut h = running();
    let [ch1, ch2] = cells(&h);
    assert!(sent(&mut h).ends_with(&[('6', ch1), ('5', ch2)]));
    h.line(":CH1:SCAL 200mV");
    h.passes(200 / PASS_MS);
    let [ch1_now, ch2_now] = cells(&h);
    assert!(ch1_now != ch1 && ch2_now == ch2);
    assert_eq!(sent(&mut h), [('6', ch1_now)]);
    h.line(":CH2:SCAL 5V");
    h.passes(200 / PASS_MS);
    assert_ne!(cells(&h)[1], ch2);
    assert_eq!(sent(&mut h), [('5', cells(&h)[1])]);
    h.line(":CH2:DISP OFF");
    h.passes(200 / PASS_MS);
    assert_eq!(sent(&mut h), []);
    assert!(runs(&h));
}

/// One channel on samples twice as fast as two, up to 250 MSa/s, and the FPGA is told so: else the
/// time axis is wrong by a factor of 2, or the trace is a mix of both inputs. A board without
/// interleave has 125 MSa/s for both and no record of 64K samples.
#[test]
#[ignore = "needs HDS_BOARD=hds2102_ls"]
fn one_channel_on_runs_at_the_highest_rate_of_the_board_and_two_at_125_msa() {
    use fpgamap::regs::{addr, board::HDS2202_LS};
    let interleave = BOARD_CODE != HDS2202_LS;
    let one = if interleave { (1, "250MSa/s") } else { (0, "125MSa/s") };
    let mut h = running();
    h.line(":HOR:SCAL 1us");
    for (on, (interleave, rate)) in
        [(["ON", "OFF"], one), (["OFF", "ON"], one), (["ON", "ON"], (0, "125MSa/s"))]
    {
        h.line(&format!(":CH1:DISP {}", on[0]));
        h.line(&format!(":CH2:DISP {}", on[1]));
        h.line(&format!(":CH1:DISP {}", on[0])); // the last channel on stays on
        until(&mut h, 500, runs);
        let setup = h.s.acq.app.acq_setup().expect("the acquisition runs");
        let derived = setup.acq().derive();
        let rows = h.s.hw.fpga.ungated().0.written();
        let row = |reg| rows.get(reg).expect("a start writes this row");
        assert_eq!(setup.ch.map(|ch| ch.on), on.map(|on| on == "ON"));
        assert_eq!(row(addr::INTERLEAVE), interleave, "{on:?}");
        // 12 divisions of 1 us
        let on_screen = 12 * derived.rate_milli_sps() / 1_000_000_000;
        assert_eq!(on_screen, if interleave == 1 { 3000 } else { 1500 }, "{on:?}");
        assert!(u64::from(derived.regs.samples) >= on_screen, "{on:?}");
        assert_eq!((row(addr::PRE), row(addr::POST)), (derived.regs.pre, derived.regs.post));
        let head = h.line(":DATA:WAVE:SCREEN:HEAD?");
        assert!(head.contains(&format!("\"SAMPLERATE\":\"{rate}\"")), "{on:?}: {head}");
    }
    h.line(":CH2:DISP OFF");
    h.line(":ACQ:DEPM 64K");
    assert_eq!(h.line(":ACQ:DEPM?").contains("64K"), interleave);
}
